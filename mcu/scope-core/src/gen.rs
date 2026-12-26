//! Signal generator output model: a setting gives the shape table (`point`), the gain and the band
//! words that `fpgamap::gen` writes. The modulation is in `gen_mod`.
//!
//! Every shape is a table of 8192 samples at full scale (0..=16383), so `GEN_GAIN` alone sets the
//! amplitude, around mid-scale 8192. The FPGA plays 1024 of its points, interpolated; a clean jump
//! is marked at its point, so the edges of square and pulse stay sharp.
//! Amplitude and offset are set at the load (High Z or 1 to 10k ohm); the record's points are
//! open-circuit mV, V_oc = V_load (R + 50) / R (`Load::open_circuit`).

use crate::{decode, num::cold::div_round, wave_math};

/// Table length (upload words); the FPGA stores 8191 of them (the 8192nd write is not stored).
pub const TABLE_LEN: usize = 8192;
/// Full-scale sample (14 bit).
pub const FULL: u16 = 0x3FFF;
/// Mid-scale sample (gain formula centre).
pub const MID: u16 = 0x2000;
/// DAC / phase clock (clk_dac125).
pub const DAC_HZ: u64 = 125_000_000;
/// Band PWM period in core clocks, the same value as in the FPGA image:
/// the compare values GEN_BAND_WORD and GEN_BAND_REF stay below it.
pub const BAND_PWM_PERIOD: u16 = 12500;
/// Source impedance of the output (ohm).
pub const SOURCE_OHM: u32 = 50;
/// Period (ns) x frequency (uHz) of every wave: 1e9 ns x 1e6 uHz = 1e15.
pub const NS_X_UHZ: u64 = 1_000_000_000_000_000;
/// Frequency limits (uHz): 0.1 Hz .. 30 MHz (sine; other shapes lower, `Shape::max_uhz`).
pub const MIN_UHZ: u64 = 100_000;
pub const MAX_UHZ: u64 = 30_000_000_000_000;

// Record offsets. TABLE.BIN is the generator calibration file of the original firmware's file
// format, which a host exchanges with the unit; the internal master copy starts at 0x1F0
// (fe::MASTER_SHIFT).
const OFS_FLAT_MODE: usize = 0x26E;
const OFS_FLAT_CORR: usize = 0x3DC;
const OFS_BANDS: usize = 0x65A;
const OFS_BAND_WORD: usize = 0x65C;
const OFS_POINTS: usize = 0x666;
const OFS_LINE: usize = 0x690;
const MAX_BANDS: usize = 5;
/// Flatness knots in Hz, ascending; in the record the correction at 30 MHz stands first
/// (`GenCal::parse`).
static FLAT_HZ: [u32; 7] =
    [1_000_000, 5_000_000, 10_000_000, 15_000_000, 20_000_000, 25_000_000, 30_000_000];

/// One amplitude band: analog range word + two (open-circuit mVpp, gain word) points.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Band {
    pub word: u16,
    pub lo_mv: u16,
    pub lo_gain: u16,
    pub hi_mv: u16,
    pub hi_gain: u16,
}

/// Generator calibration from the settings/calibration record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GenCal {
    pub bands: [Band; MAX_BANDS],
    pub n_bands: usize,
    /// 1: gain x (1 + corr / 10000); 0: gain + corr x (A - 500) / 1500 above 500 mV.
    pub flat_mode: u16,
    /// Flatness correction at FLAT_HZ (already in ascending frequency order).
    pub flat: [i16; 7],
    /// Offset line: open-circuit mV x0 -> code y0, x1 -> y1 (record F0, F4, F8, FC).
    pub line: [i32; 4],
}

/// Flatness correction at f from the 7 knots (piecewise linear between them, held outside).
#[cfg_attr(target_os = "none", optimize(size))] // off the hot path: size
fn flat_corr_of(flat: &[i16; 7], f_uhz: u64) -> i32 {
    #[cfg(test)]
    crate::num::div_hit(1);
    let f_hz = f_uhz / 1_000_000;
    if f_hz <= u64::from(FLAT_HZ[0]) {
        return i32::from(flat[0]);
    }
    for k in 1..FLAT_HZ.len() {
        if f_hz <= u64::from(FLAT_HZ[k]) {
            let (x0, x1) = (i64::from(FLAT_HZ[k - 1]), i64::from(FLAT_HZ[k]));
            let (y0, y1) = (i64::from(flat[k - 1]), i64::from(flat[k]));
            #[cfg(test)]
            crate::num::div_hit(1);
            return (y0 + (y1 - y0) * (f_hz as i64 - x0) / (x1 - x0)) as i32;
        }
    }
    i32::from(flat[FLAT_HZ.len() - 1])
}

/// Gain for an open-circuit amplitude on a band line with the flatness correction `corr`, not yet clamped to the word.
#[cfg_attr(target_os = "none", optimize(size))] // off the hot path: size
pub(crate) fn band_gain(b: &Band, flat_mode: u16, corr: i32, a_mv: u32) -> i64 {
    let (x0, y0) = (i64::from(b.lo_mv), i64::from(b.lo_gain));
    let (x1, y1) = (i64::from(b.hi_mv), i64::from(b.hi_gain));
    let (a, corr) = (i64::from(a_mv), i64::from(corr));
    let mut g = y0 + div_round((y1 - y0) * (a - x0), x1 - x0);
    if flat_mode == 1 {
        g = div_round(g * (10_000 + corr), 10_000);
    } else if a > 500 {
        g += div_round(corr * (a - 500), 1500);
    }
    g
}

/// What of the record limits the amplitude by frequency: the top band line and the flatness (the gain word clamps
/// there first), with the band scales of the noise label. Small, so the generator settings can
/// carry it (`GenCal::flat_limit`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlatLimit {
    top: Band,
    flat_mode: u16,
    flat: [i16; 7],
    /// Per band: last amplitude (mVpp) << 16 | open-circuit uV per DAC code (`Band::uv_per_code`):
    /// what the GEN screen's Noise row converts the noise codes with (`GenSettings::noise_uvpp`).
    /// The entries past the record's bands repeat the top band's.
    band_uv: [u32; MAX_BANDS],
}

/// Open-circuit uV per DAC code of the two bands when no record is loaded (the sample record's band 0 / top band).
pub(crate) const UV_CODE_DEFAULT: [u16; 2] = [60, 369];
/// First amplitude (mVpp, open circuit) of the top band when no record is loaded.
pub(crate) const TOP_LO_MV_DEFAULT: u16 = 501;

impl Band {
    /// Open-circuit uV per DAC code on this band: the table full scale (16384 codes) x gain / 65536 spans the band's
    /// amplitude, so one code = 4 x hi_mv / hi_gain mV (4000 x hi_mv / hi_gain uV).
    #[inline(never)]
    pub fn uv_per_code(&self) -> u16 {
        (4000 * u32::from(self.hi_mv) + u32::from(self.hi_gain) / 2)
            .checked_div(u32::from(self.hi_gain))
            .unwrap_or(0)
            .min(u32::from(u16::MAX)) as u16
    }
}

/// The generator noise (gen_mode noise_lvl `k` 1..=7) peak-to-peak in DAC codes x 128: +-510 x 2^(k-7) codes
/// = 1020 x 2^k / 128 (four summed LFSR slices, saturating: the bound the sum can reach).
pub const fn noise_codes_x128(k: u8) -> u32 {
    if k == 0 || k > 7 { 0 } else { 1020 << k }
}

/// The noise of level `k` in uV peak-to-peak at the load `load`: `noise_codes_x128` x the open-circuit uV per code
/// (`uv_code`), then the load divider R / (R + 50) (High Z: open circuit). The open-circuit product stays in u32
/// (255 << 7 x 65535 < 2^32: the codes are a multiple of 4, so the x4 / 128 cancels to x1 / 32 exactly).
pub fn noise_uv_at_load(k: u8, uv_code: u16, load: Load) -> u32 {
    let oc = (noise_codes_x128(k) >> 2) * u32::from(uv_code) / 32;
    match load {
        Load::HighZ => oc,
        Load::Ohm(r) => {
            let r = u64::from(r.clamp(1, 10_000));
            ((u64::from(oc) * r + (r + u64::from(SOURCE_OHM)) / 2) / (r + u64::from(SOURCE_OHM)))
                as u32
        }
    }
}

/// The noise label of level `k` for a setup (`GenSettings::noise_uvpp`): the uV per code of the band the amplitude
/// `at_load_mv` (mVpp at the load) uses (the record's, else the sample record's), at `load`.
pub(crate) fn noise_uvpp(cal: Option<&FlatLimit>, load: Load, at_load_mv: i64, k: u8) -> u32 {
    let oc = load.open_circuit(at_load_mv).max(0) as u32;
    let uv = match cal {
        Some(c) => c.uv_code_for(oc),
        None => UV_CODE_DEFAULT[usize::from(oc >= u32::from(TOP_LO_MV_DEFAULT))],
    };
    noise_uv_at_load(k, uv, load)
}

impl FlatLimit {
    /// Open-circuit uV per DAC code of the band an open-circuit amplitude `oc_mv` is put out on
    /// (the rule of `GenCal::band`).
    pub fn uv_code_for(&self, oc_mv: u32) -> u16 {
        let b = self.band_uv.iter().find(|&&b| oc_mv <= b >> 16);
        *b.unwrap_or(&self.band_uv[MAX_BANDS - 1]) as u16
    }

    /// Largest open-circuit amplitude (mVpp) the record's bands cover (`GenCal::max_mv`).
    pub fn max_mv(&self) -> u32 {
        u32::from(self.top.hi_mv)
    }

    /// Largest open-circuit amplitude (mVpp) at f whose gain still fits the 16-bit word without the clamp, at most
    /// `max_mv`: = `max_mv` where the flatness never overflows. The gain grows with the amplitude, so a bisection
    /// within the top band finds the edge (a record whose top band already overflows at its lower end gives that end).
    pub fn max_mv_at(&self, f_uhz: u64) -> u32 {
        self.max_mv_for_corr(flat_corr_of(&self.flat, f_uhz))
    }

    /// Largest amplitude whose gain fits at every frequency of lo..=hi (uHz), so one constant amplitude serves a sweep or
    /// an FM range: the minimum of `max_mv_at` over the range. The correction is piecewise linear between the FLAT_HZ
    /// knots and the gain grows with it, so the minimum limit lies at the largest correction, which is at an end of
    /// the range or at a knot inside it: the ends plus the knots between are enough.
    pub fn max_mv_in(&self, lo_uhz: u64, hi_uhz: u64) -> u32 {
        let (lo, hi) = (lo_uhz.min(hi_uhz), lo_uhz.max(hi_uhz));
        let mut corr = flat_corr_of(&self.flat, lo).max(flat_corr_of(&self.flat, hi));
        for k in 0..FLAT_HZ.len() {
            let f = u64::from(FLAT_HZ[k]) * 1_000_000;
            if f > lo && f < hi {
                corr = corr.max(i32::from(self.flat[k]));
            }
        }
        self.max_mv_for_corr(corr)
    }

    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn max_mv_for_corr(&self, corr: i32) -> u32 {
        let fits = |a: u32| band_gain(&self.top, self.flat_mode, corr, a) <= 0xFFFF;
        let top = self.max_mv();
        if fits(top) {
            return top;
        }
        let (mut ok, mut bad) = (u32::from(self.top.lo_mv).min(top), top);
        while bad - ok > 1 {
            let mid = (ok + bad) / 2;
            if fits(mid) {
                ok = mid;
            } else {
                bad = mid;
            }
        }
        ok.max(1)
    }
}

impl GenCal {
    /// Parse a TABLE.BIN-layout record; None if too short or the band table, its gain words or the offset line are unusable (erased or damaged record).
    pub fn parse(rec: &[u8]) -> Option<GenCal> {
        GenCal::parse_shifted(rec, 0)
    }

    /// Parse the internal-flash master record (fe::MASTER_ADDR).
    pub fn parse_master(rec: &[u8]) -> Option<GenCal> {
        GenCal::parse_shifted(rec, crate::fe::MASTER_SHIFT)
    }

    fn parse_shifted(rec: &[u8], shift: usize) -> Option<GenCal> {
        if rec.len() + shift < OFS_LINE + 16 {
            return None;
        }
        let u = |o: usize| u16::from_le_bytes([rec[o - shift], rec[o - shift + 1]]);
        let i = |o: usize| {
            i32::from_le_bytes([
                rec[o - shift],
                rec[o - shift + 1],
                rec[o - shift + 2],
                rec[o - shift + 3],
            ])
        };
        let n_bands = usize::from(u(OFS_BANDS));
        if n_bands == 0 || n_bands > MAX_BANDS {
            return None;
        }
        let mut bands = [Band::default(); MAX_BANDS];
        let mut below = Band::default();
        for (k, b) in bands.iter_mut().enumerate().take(n_bands) {
            let p = OFS_POINTS + 8 * k;
            *b = Band {
                word: u(OFS_BAND_WORD + 2 * k),
                lo_mv: u(p),
                lo_gain: u(p + 2),
                hi_mv: u(p + 4),
                hi_gain: u(p + 6),
            };
            // A gain word of 0 gives no output and 0xFFFF is the erased value (and the clamp of `gain`): neither is a
            // calibration point of a band line. The gain rises with the amplitude, and both ends of
            // the bands rise from band to band (`band` takes the first one that reaches).
            if b.hi_mv <= b.lo_mv
                || b.hi_gain <= b.lo_gain
                || (b.lo_mv <= below.lo_mv || b.hi_mv <= below.hi_mv) && k > 0
                || b.word >= BAND_PWM_PERIOD
                || [b.lo_gain, b.hi_gain].iter().any(|g| matches!(g, 0 | 0xFFFF))
            {
                return None;
            }
            below = *b;
        }
        let c = |k: usize| u(OFS_FLAT_CORR + 2 * k) as i16;
        let line = [i(OFS_LINE), i(OFS_LINE + 4), i(OFS_LINE + 8), i(OFS_LINE + 12)];
        // The offset line's band refs (line[1], line[3]) are PWM high counts of the period `BAND_PWM_PERIOD`.
        if line[2] == line[0]
            || u(OFS_FLAT_MODE) > 1
            || [line[1], line[3]].iter().any(|y| !(0..i32::from(BAND_PWM_PERIOD)).contains(y))
        {
            return None;
        }
        Some(GenCal {
            bands,
            n_bands,
            flat_mode: u(OFS_FLAT_MODE),
            flat: [c(1), c(2), c(3), c(4), c(5), c(6), c(0)],
            line,
        })
    }

    /// Largest open-circuit amplitude (mVpp) the bands cover.
    pub fn max_mv(&self) -> u32 {
        u32::from(self.bands[self.n_bands - 1].hi_mv)
    }

    /// Band index for an open-circuit amplitude: the first band whose top point reaches it.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn band(&self, a_mv: u32) -> usize {
        (0..self.n_bands)
            .find(|&k| a_mv <= u32::from(self.bands[k].hi_mv))
            .unwrap_or(self.n_bands - 1)
    }

    /// Flatness correction at f (piecewise linear between the knots, held outside).
    pub fn flat_corr(&self, f_uhz: u64) -> i32 {
        flat_corr_of(&self.flat, f_uhz)
    }

    /// Gain word for an open-circuit amplitude at f (band line, then flatness), clamped to 16 bit.
    pub fn gain(&self, a_mv: u32, f_uhz: u64) -> u16 {
        band_gain(&self.bands[self.band(a_mv)], self.flat_mode, self.flat_corr(f_uhz), a_mv)
            .clamp(0, 0xFFFF) as u16
    }

    /// The part of the record that limits the amplitude by frequency (a small `Copy` value for the settings).
    pub fn flat_limit(&self) -> FlatLimit {
        FlatLimit {
            top: self.bands[self.n_bands - 1],
            flat_mode: self.flat_mode,
            flat: self.flat,
            band_uv: core::array::from_fn(|k| {
                let b = &self.bands[k.min(self.n_bands - 1)];
                u32::from(b.hi_mv) << 16 | u32::from(b.uv_per_code())
            }),
        }
    }

    /// Largest open-circuit amplitude (mVpp) at f whose gain fits the 16-bit word without the clamp (the output then
    /// is the set amplitude), at most `max_mv`; see `FlatLimit::max_mv_at`.
    pub fn max_mv_at(&self, f_uhz: u64) -> u32 {
        self.flat_limit().max_mv_at(f_uhz)
    }

    /// The offset line moved by `counts` band-ref codes at every offset (zero trim, the same counts as
    /// fe::GenOff::trimmed so gen on at 0 mV = gen off).
    pub fn trimmed(mut self, counts: i32) -> GenCal {
        self.line[1] += counts;
        self.line[3] += counts;
        self
    }

    /// GEN_BAND_REF code for an open-circuit offset (record line), clamped to the PWM range.
    pub fn offset_code(&self, o_mv: i32) -> u16 {
        let [x0, y0, x1, y1] = self.line.map(i64::from);
        let y = y0 + div_round((i64::from(o_mv) - x0) * (y1 - y0), x1 - x0);
        y.clamp(0, i64::from(BAND_PWM_PERIOD) - 1) as u16
    }
}

/// Output load the user's amplitude / offset refer to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Load {
    HighZ,
    /// 1..=10000 ohm.
    Ohm(u16),
}

impl Default for Load {
    fn default() -> Self {
        Load::Ohm(50)
    }
}

impl Load {
    /// The resistance the divider is worked out for.
    fn ohms(r: u16) -> u32 {
        u32::from(r.clamp(1, 10_000))
    }

    /// Open-circuit value for a value at the load (V_oc = V_load (R + 50) / R).
    pub fn open_circuit(self, v: i64) -> i64 {
        match self {
            Load::HighZ => v,
            Load::Ohm(r) => {
                let r = i64::from(Load::ohms(r));
                div_round(v * (r + i64::from(SOURCE_OHM)), r)
            }
        }
    }

    /// The other direction, for a limit `oc_mv` of at most 65535 mV (the product fits 32 bits):
    /// the largest whole value at the load whose `open_circuit` value is inside it (rounded down).
    pub fn at_load_max(self, oc_mv: u32) -> u32 {
        match self {
            Load::HighZ => oc_mv,
            Load::Ohm(r) => {
                let r = Load::ohms(r);
                oc_mv * r / (r + SOURCE_OHM)
            }
        }
    }
}

/// Waveform shape (parameters in permille of the period, edge times in ns).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Sine,
    /// Duty = high time share.
    Square {
        duty: u16,
    },
    /// Symmetry = rising time share.
    Ramp {
        symmetry: u16,
    },
    /// Duty = width at 50 % share; rise / fall = 0..100 % edge times.
    Pulse {
        duty: u16,
        rise_ns: u32,
        fall_ns: u32,
    },
    /// Built-in arbitrary shape (5 MHz).
    Arb(Arb),
    /// Decode test stimulus: bit pattern p of `scope_core::decode::patterns::PATTERNS` (table word
    /// i = level of bit floor(i x nbits / 8192): FULL high, 0 low). Patterns 0, 1, 3 (UART, LIN
    /// good, CAN good) are the GEN Types UART / LIN / CAN (and `:FUNCtion` UART / LIN / CAN); all
    /// five play through the console `GEN BITS<p>`. Not in the saved setup.
    Bits(u8),
    /// The arbitrary-wave file slot n (1..=8, ARB<n>.CSV): the table comes from the file (files::arb), never from
    /// `sample` / `apply` (`sample` gives 0, `apply` is never called with it).
    File(u8),
    /// DC: a constant table at mid-scale, so the output is the offset alone (amplitude and frequency have no effect).
    Dc,
}

impl Shape {
    /// The file slot (1..=8) of a `Shape::File`.
    pub const fn file_slot(self) -> Option<u8> {
        match self {
            Shape::File(n) => Some(n),
            _ => None,
        }
    }

    /// Highest frequency of the shape (uHz; spec: sine 30 MHz, square 6, ramp 1, pulse 5).
    pub fn max_uhz(self) -> u64 {
        match self {
            Shape::Sine | Shape::Dc => MAX_UHZ,
            Shape::Square { .. } => 6_000_000_000_000,
            Shape::Ramp { .. } => 1_000_000_000_000,
            Shape::Pulse { .. } | Shape::Arb(_) | Shape::Bits(_) | Shape::File(_) => {
                5_000_000_000_000
            }
        }
    }
}

/// User-level generator setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gen {
    pub shape: Shape,
    pub f_uhz: u64,
    /// Amplitude at the load (mVpp).
    pub ampl_mv: u32,
    /// Offset at the load (mV).
    pub offset_mv: i32,
    pub load: Load,
}

impl Gen {
    /// The frequency (uHz) held inside the shape's range. Out of line: `regs` runs on a generator
    /// change only, and an inlined copy brings the limits of `max_uhz` along.
    #[inline(never)]
    pub fn f_clamped(&self) -> u64 {
        self.f_uhz.clamp(MIN_UHZ, self.shape.max_uhz())
    }
}

impl Default for Gen {
    fn default() -> Self {
        Gen {
            shape: Shape::Sine,
            f_uhz: 1_000_000_000,
            ampl_mv: 1000,
            offset_mv: 0,
            load: Load::default(),
        }
    }
}

/// Register values for one setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GenRegs {
    pub band_word: u16,
    pub band_ref: u16,
    pub gain: u16,
    /// 40-bit phase step per DAC clock (interface v3 0x84-0x86, hi = [7:0]).
    pub phase: u64,
}

/// Width in bits of the phase accumulator of the FPGA generator (step registers 0x84 to 0x86).
pub const PHASE_BITS: u32 = 40;

/// 125 MHz x 1e6 uHz = 2^12 x 5^15: the phase step is round(f x 2^28 / 5^15).
const PHASE_DEN5: u64 = 30_517_578_125;
const _: () = assert!(PHASE_DEN5 << 12 == DAC_HZ * 1_000_000 && PHASE_BITS == 40);

/// Phase step per DAC clock for f (uHz): round(f x 2^PHASE_BITS / 125 MHz).
// Out of line, u64 only (the earlier u128 divide was about 650 B per copy; mod_step calls this up to 9 times).
#[inline(never)]
pub fn phase_step(f_uhz: u64) -> u64 {
    // f x 2^28 / D = (q D + r) 2^28 / D: q = f / D, then (r 2^28 + D / 2) / D with r < D < 2^35 (fits u64)
    #[cfg(test)]
    crate::num::div_hit(2);
    let (q, r) = (f_uhz / PHASE_DEN5, f_uhz % PHASE_DEN5);
    (q << 28) + ((r << 28) + PHASE_DEN5 / 2) / PHASE_DEN5
}

/// Register values for a setting (frequency clamped to the shape's range, amplitude to the record's).
// Cold (setting change / SCPI / test path): it lies in the slow flash, kept out of the fast-flash hot patterns (see fw/memory.x).
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn regs(cal: &GenCal, g: &Gen) -> GenRegs {
    let f = g.f_clamped();
    let a = amp_oc(cal, g);
    let o = g
        .load
        .open_circuit(i64::from(g.offset_mv))
        .clamp(-i64::from(i32::MAX), i64::from(i32::MAX)) as i32;
    GenRegs {
        band_word: cal.bands[cal.band(a)].word,
        band_ref: cal.offset_code(o),
        gain: cal.gain(a, f),
        phase: phase_step(f),
    }
}

/// Table sample i (0..TABLE_LEN) of a shape at f (f only for pulse edge times); phase 0 = start of the period.
/// One sample; a caller taking many of one (shape, f) builds a `Sampler` once instead.
pub fn sample(shape: Shape, f_uhz: u64, i: usize) -> u16 {
    Sampler::new(shape, f_uhz).at(i)
}

/// The samples of one (shape, f): the per-table constants (the Pulse edge lengths and fall start)
/// computed once by `new`, then `at(i)` per sample (the GEN preview takes 300 of one setting per band).
#[derive(Clone, Copy, Debug)]
pub struct Sampler {
    shape: Shape,
    /// Pulse only (0 otherwise): rise / fall edge length in samples and the first sample of the fall edge.
    rise: u32,
    fall: u32,
    fall_start: u32,
}

/// Length of an edge of `ns` in table samples (t x f x TABLE_LEN), at most half the table.
#[inline(never)]
fn edge_samples(ns: u32, f_uhz: u64) -> u32 {
    // ns x f x TABLE_LEN / 1e15 = ns x f / (4 x 5^15); a product past u64 is far beyond the cut
    const DEN: u64 = 4 * PHASE_DEN5;
    const _: () = assert!(DEN * TABLE_LEN as u64 == NS_X_UHZ);
    const CUT: u32 = TABLE_LEN as u32 / 2;
    u64::from(ns).checked_mul(f_uhz).map_or(CUT, |x| (x / DEN).min(u64::from(CUT)) as u32)
}

impl Sampler {
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn new(shape: Shape, f_uhz: u64) -> Sampler {
        let n = TABLE_LEN as u32;
        let (rise, fall, fall_start) = match shape {
            Shape::Pulse { duty, rise_ns, fall_ns } => {
                // The 50 % points are `width` apart (rise starts at 0).
                let (er, ef) = (edge_samples(rise_ns, f_uhz), edge_samples(fall_ns, f_uhz));
                let width = share(duty);
                (er, ef, (width + er / 2).saturating_sub(ef / 2).max(er).min(n - ef))
            }
            _ => (0, 0, 0),
        };
        Sampler { shape, rise, fall, fall_start }
    }

    /// Table sample i (wraps at TABLE_LEN).
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn at(&self, i: usize) -> u16 {
        let n = TABLE_LEN as u32;
        let i = (i % TABLE_LEN) as u32;
        match self.shape {
            Shape::Sine => {
                // Quarter wave in f32 (the M4F FPU is single precision; f64 would be soft float), mirrored: exact symmetry.
                let q = n / 4;
                let (k, j) = (i / q, i % q);
                let j = if k % 2 == 1 { q - j } else { j };
                let x = wave_math::sin(core::f32::consts::FRAC_PI_2 * j as f32 / q as f32);
                let m = (f32::from(MID - 1) * x + 0.5) as u16;
                if k < 2 { MID + m } else { MID - m }
            }
            Shape::Square { duty } => {
                if i < share(duty) {
                    FULL
                } else {
                    0
                }
            }
            Shape::Ramp { symmetry } => {
                let r = share(symmetry);
                // i < r makes r > 0; the else branch has r < n (r == n leaves no i past it)
                let v = if i < r {
                    i * u32::from(FULL) / r
                } else {
                    (n - i) * u32::from(FULL) / (n - r)
                };
                v.min(u32::from(FULL)) as u16
            }
            Shape::Pulse { .. } => {
                let (er, ef, fall_start) = (self.rise, self.fall, self.fall_start);
                // only called with k < len (the branch below tests it), so len > 0
                let ramp = |k: u32, len: u32| (k * u32::from(FULL) / len).min(u32::from(FULL));
                (if i < er {
                    ramp(i, er)
                } else if i < fall_start {
                    u32::from(FULL)
                } else if i < fall_start + ef {
                    u32::from(FULL) - ramp(i - fall_start, ef)
                } else {
                    0
                }) as u16
            }
            Shape::Arb(a) => {
                (a.level(i as f32 / n as f32).clamp(0.0, 1.0) * f32::from(FULL) + 0.5) as u16
            }
            // the table of a file slot is loaded from the file (files::arb), never rendered here
            Shape::File(_) => 0,
            Shape::Dc => MID,
            Shape::Bits(p) => {
                // an index past the table plays pattern 0 (the console refuses it first)
                let pat =
                    &decode::patterns::PATTERNS[usize::from(p) % decode::patterns::PATTERNS.len()];
                if pat.table_level(i as usize) { FULL } else { 0 }
            }
        }
    }
}

/// `permille` (clamped to 1000) of the table length in samples (duty / symmetry / width).
fn share(permille: u16) -> u32 {
    u32::from(permille.min(1000)) * TABLE_LEN as u32 / 1000
}

/// ln(`FULL`) and ln(20) in f32, the values `libm::logf` gives (test `ln_constants_match_libm`):
/// the curves take them per sample.
const LN_FULL: f32 = 9.7039995;
const LN_20: f32 = 2.9957323;

/// Built-in arbitrary shapes in menu order: formulas in f32, fitted to tables recorded on the
/// device (host test `arb_formulas_match_recorded_tables`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arb {
    /// sin(90 x) growing as e^(4 (x - 1)) around mid-scale.
    AmpAlt,
    /// AmpAlt mirrored in time (decaying).
    AttAlt,
    /// 8 levels down, 1/8 period each.
    StairDn,
    /// 8 levels up then down, 1/16 period each.
    StairUd,
    /// 8 levels up, 1/8 period each.
    StairUp,
    /// Bessel J1(16.384 x).
    BesselJ,
    /// Bessel Y1(0.234 + 16.384 x) (the pole at 0 sets the low end).
    BesselY,
    /// sin(pi u) / (pi u), u = 40 (x - 1/2).
    Sinc,
    /// (16383^(1 - x) - 1) / 16382.
    ExpFall,
    /// (16383^x - 1) / 16382.
    ExpRise,
    /// e^(-12.5 (x - 1/2)^2).
    Gauss,
    /// Haversine (1 - cos 2 pi x) / 2.
    HSine,
    /// ln(1 + 19 x) / ln 20.
    Log,
    /// 1 / (1 + ((x - 1/2) / 0.02)^2).
    Lorentz,
    /// The same curve as `Log`.
    Ln,
    /// (2 x - 1)^2.
    X2,
}

impl Arb {
    pub const ALL: [Arb; 16] = [
        Arb::AmpAlt,
        Arb::AttAlt,
        Arb::StairDn,
        Arb::StairUd,
        Arb::StairUp,
        Arb::BesselJ,
        Arb::BesselY,
        Arb::Sinc,
        Arb::ExpFall,
        Arb::ExpRise,
        Arb::Gauss,
        Arb::HSine,
        Arb::Log,
        Arb::Lorentz,
        Arb::Ln,
        Arb::X2,
    ];

    /// Position in `ALL` (the declaration order).
    pub fn index(self) -> u8 {
        self as u8
    }

    /// Menu label.
    pub fn name(self) -> &'static str {
        match self {
            Arb::AmpAlt => "AmpALT",
            Arb::AttAlt => "AttALT",
            Arb::StairDn => "StairDn",
            Arb::StairUd => "StairUD",
            Arb::StairUp => "StairUp",
            Arb::BesselJ => "Besselj",
            Arb::BesselY => "Bessely",
            Arb::Sinc => "Sinc",
            Arb::ExpFall => "ExpFall",
            Arb::ExpRise => "ExpRise",
            Arb::Gauss => "Gauss",
            Arb::HSine => "HSine",
            Arb::Log => "Log",
            Arb::Lorentz => "Lorentz",
            Arb::Ln => "ln",
            Arb::X2 => "ARB_X2",
        }
    }

    /// Level 0..1 at x = phase share 0..1.
    pub fn level(self, x: f32) -> f32 {
        use core::f32::consts::PI;
        const BESSEL_SPAN: f32 = 16.384; // 500 samples per unit
        const J1_MIN: f32 = -0.346_126_2; // J1(5.3314)
        const J1_MAX: f32 = 0.581_87; // J1(1.8412)
        const Y1_X0: f32 = 0.234;
        const Y1_LO: f32 = -2.873_225_5; // Y1(Y1_X0), hoisted out of the per-sample path (test y1_lo_matches)
        const Y1_MAX: f32 = 0.416_73; // Y1(3.6830)
        const SINC_MIN: f32 = -0.217_23; // sinc at u = 1.4303
        let stair = |k: u32| k as f32 / 7.0;
        match self {
            Arb::AmpAlt => (1.0 + wave_math::sin(90.0 * x) * libm::expf(4.0 * (x - 1.0))) / 2.0,
            Arb::AttAlt => Arb::AmpAlt.level(1.0 - x),
            Arb::StairUp => stair(((x * 8.0) as u32).min(7)),
            Arb::StairDn => stair(7 - ((x * 8.0) as u32).min(7)),
            Arb::StairUd => {
                let k = ((x * 16.0) as u32).min(15);
                stair(if k < 8 { k } else { 15 - k })
            }
            Arb::BesselJ => (wave_math::bessel_j1(BESSEL_SPAN * x) - J1_MIN) / (J1_MAX - J1_MIN),
            Arb::BesselY => {
                (wave_math::bessel_y1(Y1_X0 + BESSEL_SPAN * x) - Y1_LO) / (Y1_MAX - Y1_LO)
            }
            Arb::Sinc => {
                let u = PI * 40.0 * (x - 0.5);
                let v = if u.abs() < 1e-6 { 1.0 } else { wave_math::sin(u) / u };
                (v - SINC_MIN) / (1.0 - SINC_MIN)
            }
            Arb::ExpFall => Arb::ExpRise.level(1.0 - x),
            Arb::ExpRise => (libm::expf(x * LN_FULL) - 1.0) / f32::from(FULL - 1),
            Arb::Gauss => libm::expf(-12.5 * (x - 0.5) * (x - 0.5)),
            Arb::HSine => (1.0 - wave_math::cos(2.0 * PI * x)) / 2.0,
            // The menu lists the curve twice (Log and ln): both play log(1 + 19 x) / log(20).
            Arb::Log | Arb::Ln => libm::logf(1.0 + 19.0 * x) / LN_20,
            Arb::Lorentz => {
                let u = (x - 0.5) / 0.02;
                1.0 / (1.0 + u * u)
            }
            Arb::X2 => (2.0 * x - 1.0) * (2.0 * x - 1.0),
        }
    }
}

/// `b` plays the table of `a` (same shape; a pulse's edge lengths depend on the frequency).
pub fn same_table(a: &Gen, b: &Gen) -> bool {
    a.shape == b.shape && (!matches!(a.shape, Shape::Pulse { .. }) || a.f_uhz == b.f_uhz)
}

/// Open-circuit amplitude (mV) of the setting as `regs` uses it (the carrier only; `gen_mod::mod_step` for a running mode).
fn amp_oc(cal: &GenCal, g: &Gen) -> u32 {
    g.load.open_circuit(i64::from(g.ampl_mv)).clamp(1, i64::from(cal.max_mv_at(g.f_clamped())))
        as u32
}

/// Columns of the GEN screen's file preview: one period of the preview area (half its 300 px).
pub const PREVIEW_COLS: usize = 150;

/// The file table as the GEN screen draws it, `PREVIEW_COLS` samples of the TABLE_LEN (column c = the
/// first sample at or after c x TABLE_LEN / PREVIEW_COLS) cut to 8 bits, and the file slot (1..=8) they came from
/// (0 = none: no table loaded). The loader feeds it with the samples it feeds `Upload` (no table in RAM otherwise).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TablePreview {
    slot: u8,
    next: u8,
    cols: [u8; PREVIEW_COLS],
}

impl TablePreview {
    pub const fn new() -> TablePreview {
        TablePreview { slot: 0, next: 0, cols: [0; PREVIEW_COLS] }
    }

    /// A load starts, or ends without a table: nothing to draw.
    pub fn clear(&mut self) {
        *self = TablePreview::new();
    }

    /// Table sample `i` = `v` (callers feed i = 0..TABLE_LEN in order).
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn sample(&mut self, i: usize, v: u16) {
        let c = usize::from(self.next);
        if c < PREVIEW_COLS && c * TABLE_LEN <= i * PREVIEW_COLS {
            self.cols[c] = (v.min(FULL) >> 6) as u8;
            self.next += 1;
        }
    }

    /// All samples fed: the table of file slot `slot` is loaded.
    pub fn done(&mut self, slot: u8) {
        self.slot = slot;
    }

    /// The file slot the columns came from; 0 = none.
    pub fn slot(&self) -> u8 {
        self.slot
    }

    /// Column `c` (0..PREVIEW_COLS) 0..=255 (the sample >> 6; the table's full scale = 255).
    pub fn col(&self, c: usize) -> u8 {
        self.cols[c % PREVIEW_COLS]
    }
}

impl Default for TablePreview {
    fn default() -> Self {
        TablePreview::new()
    }
}

/// Table points the FPGA plays (the uploaded table): every 8th sample, 1024 uniform
/// segments, the last one interpolating to point 0 (the periodic signal).
pub const POINTS: usize = TABLE_LEN / 8;

/// Clean-jump rule: a segment has a clean jump when exactly one step is >= JUMP_BIG codes and every
/// other step is < JUMP_QUIET. A fall counts one code less, the one's-complement magnitude: the DAC
/// stream depends on it.
pub const JUMP_BIG: i32 = 64;
pub const JUMP_QUIET: i32 = 16;

/// Point k (= sample 8k) and its gen_jump value (0x89, written just before the point's gen_data): [3] clean jump,
/// [2:0] the jump's step position 0..7 in the segment ENDING at point k (k = 0: the last segment, point 1023 -> 0).
/// `s(i)` = table sample i, i < TABLE_LEN (no table in RAM: 9 samples per point).
pub fn point(s: impl Fn(usize) -> u16, k: usize) -> (u16, u8) {
    let start = (k + POINTS - 1) % POINTS * 8;
    let (mut big, mut mid, mut pos) = (0u8, false, 0u8);
    let mut prev = s(start);
    for j in 1..=8 {
        let cur = s((start + j) % TABLE_LEN);
        let d = i32::from(cur) - i32::from(prev);
        let mag = if d < 0 { -d - 1 } else { d };
        if mag >= JUMP_BIG {
            if big == 0 {
                pos = (j - 1) as u8;
            }
            big = big.saturating_add(1);
        } else if mag >= JUMP_QUIET {
            mid = true;
        }
        prev = cur;
    }
    (prev, if big == 1 && !mid { 8 | pos } else { 0 })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::test_record::{TABLE, device_table};
    use recorded::recorded;

    pub(crate) fn cal() -> GenCal {
        GenCal::parse(TABLE).unwrap()
    }

    /// The generator part of the instrument's own record, for the tests marked `#[recorded]`.
    pub(crate) fn device_cal() -> GenCal {
        GenCal::parse(&device_table()).unwrap()
    }

    /// The largest level at a load stays inside the open-circuit limit: the exact bound in volts at
    /// the load times (R + 50), for every load and limit.
    #[test]
    fn largest_level_at_the_load_stays_inside_the_open_circuit_limit() {
        for ohm in [1, 50, 75, 600, 10_000] {
            for oc in [1, 999, 5000, 5001, u32::from(u16::MAX)] {
                let (load, oc) = (Load::Ohm(ohm), i64::from(oc));
                let v = i64::from(load.at_load_max(oc as u32));
                // exact bounds in volts at the load times (R + 50): v fits, v + 1 does not
                let (r, sum) = (i64::from(ohm), i64::from(ohm) + 50);
                assert!(load.open_circuit(v) <= oc && v * sum <= oc * r && (v + 1) * sum > oc * r);
            }
        }
        assert_eq!(Load::HighZ.at_load_max(4999), 4999);
    }

    /// An erased or damaged record is refused, by `parse` and by `parse_master`: all 0xFF, all 0x00,
    /// a band gain word of 0 or 0xFFFF, the offset line outside the PWM period; the made-up record
    /// parses.
    #[test]
    fn damaged_record_is_refused() {
        let set = |t: &mut [u8], at: usize, v: u16| t[at..at + 2].copy_from_slice(&v.to_le_bytes());
        let mut bad: Vec<(&str, Vec<u8>)> =
            vec![("all 0xFF", vec![0xFF; TABLE.len()]), ("all 0x00", vec![0; TABLE.len()])];
        for (what, ofs, v) in [
            ("band 0 lo_gain 0", OFS_POINTS + 2, 0),
            ("band 0 hi_gain 0xFFFF", OFS_POINTS + 6, 0xFFFF),
            ("band 1 hi_gain 0", OFS_POINTS + 8 + 6, 0),
            ("band 1 lo_gain 0xFFFF", OFS_POINTS + 8 + 2, 0xFFFF),
            ("band 0 gain falls", OFS_POINTS + 6, 1339),
            ("band 1 gain flat", OFS_POINTS + 8 + 6, 5440),
            ("band 0 ends at the end of band 1", OFS_POINTS + 4, 5000),
            ("band 1 starts at the start of band 0", OFS_POINTS + 8, 20),
            ("flat_mode 2 (neither 0 nor 1)", OFS_FLAT_MODE, 2),
        ] {
            let mut t = TABLE.to_vec();
            set(&mut t, ofs, v);
            bad.push((what, t));
        }
        for (what, ofs, v) in [
            ("line y0 = -1", OFS_LINE + 4, -1i32),
            ("line y1 = period", OFS_LINE + 12, i32::from(BAND_PWM_PERIOD)),
        ] {
            let mut t = TABLE.to_vec();
            t[ofs..ofs + 4].copy_from_slice(&v.to_le_bytes());
            bad.push((what, t));
        }
        for (what, t) in &bad {
            assert_eq!(GenCal::parse(t), None, "parse: {what}");
            assert_eq!(
                GenCal::parse_master(&t[crate::fe::MASTER_SHIFT..]),
                None,
                "parse_master: {what}"
            );
        }
        assert!(GenCal::parse(TABLE).is_some());
        let mut t = TABLE.to_vec();
        t[OFS_LINE + 4..OFS_LINE + 8]
            .copy_from_slice(&(i32::from(BAND_PWM_PERIOD) - 1).to_le_bytes());
        set(&mut t, OFS_POINTS + 2, 1);
        set(&mut t, OFS_POINTS + 6, 0xFFFE);
        assert!(GenCal::parse(&t).is_some(), "the word's own limits parse");
    }

    /// The noise label takes its scale from the band the amplitude is put out on, also between
    /// two bands that do not meet.
    #[test]
    fn the_noise_scale_is_the_one_of_the_band_in_use() {
        let band = |lo_mv, hi_mv, hi_gain| Band { word: 1, lo_mv, lo_gain: 100, hi_mv, hi_gain };
        let mut c = cal();
        c.bands[..2].copy_from_slice(&[band(20, 200, 40_000), band(210, 5000, 42_000)]);
        for n in 1..=2 {
            c.n_bands = n;
            for a in [10, 200, 201, 209, 210, 5000] {
                let want = c.bands[c.band(a)].uv_per_code();
                assert_eq!(c.flat_limit().uv_code_for(a), want, "{n} bands, {a} mV");
            }
        }
    }

    /// SCB-64: a record with 3 to 5 bands (`parse_shifted` takes them): every band keeps its own
    /// scale in the label.
    #[test]
    fn the_noise_scale_follows_every_band_of_a_longer_record() {
        let band = |lo_mv, hi_mv, hi_gain| Band { word: 1, lo_mv, lo_gain: 100, hi_mv, hi_gain };
        let mut c = cal();
        c.bands = [
            band(20, 200, 40_000),
            band(201, 500, 41_000),
            band(501, 1500, 42_000),
            band(1501, 3000, 43_000),
            band(3001, 5000, 44_000),
        ];
        for n in 3..=MAX_BANDS {
            c.n_bands = n;
            for a in [10, 200, 201, 500, 501, 1500, 1501, 3000, 3001, 5000, 6000] {
                let want = c.bands[c.band(a)].uv_per_code();
                assert_eq!(c.flat_limit().uv_code_for(a), want, "{n} bands, {a} mV");
            }
        }
    }

    #[recorded("testdata/TABLE.BIN")]
    #[test]
    fn instruments_record_is_accepted() {
        assert!(GenCal::parse(&device_table()).is_some());
    }

    /// The made-up record (testdata/record.rs) through every step from the bytes to the registers. The expected values are
    /// worked out from the numbers of that file: two bands 20 mV..500 mV = 1340..33300 and 501 mV..5 V = 5440..54200,
    /// flatness 0, 80, 300, 600, 1000, 1500, 2200 (1 / 10000) at 1, 5, 10 .. 30 MHz, offset line -1 V = 8500, 1 V = 5100.
    #[test]
    fn made_up_record() {
        let c = cal();
        assert_eq!(c.n_bands, 2);
        assert_eq!(
            c.bands[0],
            Band { word: 8500, lo_mv: 20, lo_gain: 1340, hi_mv: 500, hi_gain: 33_300 }
        );
        assert_eq!(
            c.bands[1],
            Band { word: 2700, lo_mv: 501, lo_gain: 5440, hi_mv: 5000, hi_gain: 54_200 }
        );
        assert_eq!((c.flat_mode, c.flat), (1, [0, 80, 300, 600, 1000, 1500, 2200]));
        assert_eq!((c.line, c.max_mv()), ([-1000, 8500, 1000, 5100], 5000));
        assert_eq!(GenCal::parse_master(&TABLE[crate::fe::MASTER_SHIFT..]), Some(c));
        assert_eq!(GenCal::parse(&TABLE[..OFS_LINE]), None);

        let mhz = |f: u64| f * 1_000_000_000_000;
        // band line at 1 Hz (flatness 0): 5440 + 499 x 48760 / 4499 = 10848.1; 1340 - 10 x 31960 / 480 = 674.2
        assert_eq!(
            [20, 500, 501, 5000, 1000, 10].map(|a| c.gain(a, 1_000_000)),
            [1340, 33_300, 5440, 54_200, 10_848, 674]
        );
        // flatness: the points, half way between two of them, held above 30 MHz
        assert_eq!(
            [mhz(1), mhz(5), mhz(3), mhz(30), mhz(40), 27_500_000_000_000].map(|f| c.flat_corr(f)),
            [0, 80, 40, 2200, 2200, 1850]
        );
        // mode 1, x 1.22: 54200 x 1.22 = 66124 does not fit the word; 10848 x 1.22 = 13234.6
        assert_eq!((c.gain(5000, mhz(30)), c.gain(1000, mhz(30))), (0xFFFF, 13_235));
        // 4955 mV: 53712 x 1.22 = 65528.6 fits, 4956 mV: 53723 x 1.22 = 65542.1 does not
        assert_eq!(c.max_mv_at(mhz(30)), 4955);
        // mode 0: + 2200 x 500 / 1500 = 733.3 at 1000 mV, no correction up to 500 mV (1340 + 380 x 31960 / 480 = 26641.7)
        let c0 = GenCal { flat_mode: 0, ..c };
        assert_eq!((c0.gain(1000, mhz(30)), c0.gain(400, mhz(30))), (10_848 + 733, 26_642));

        // offset: -1.7 codes per mV; the zero trim moves every offset by the same codes
        assert_eq!([-1000, 0, 1000].map(|o| c.offset_code(o)), [8500, 6800, 5100]);
        assert_eq!([-1000, 0, 1000].map(|o| c.trimmed(-15).offset_code(o)), [8485, 6785, 5085]);
        assert_eq!((c.offset_code(-100_000), c.offset_code(100_000)), (BAND_PWM_PERIOD - 1, 0));

        // sine 1 kHz (2^40 / 125000 = 8796093.02), 1 Vpp High Z; 3 Vpp at 50 ohm = the 5 V end; 0 = the low band
        let g = Gen { load: Load::HighZ, ..Gen::default() };
        assert_eq!(
            regs(&c, &g),
            GenRegs { band_word: 2700, band_ref: 6800, gain: 10_848, phase: 8_796_093 }
        );
        assert_eq!(regs(&c, &Gen { ampl_mv: 3000, ..Gen::default() }).gain, 54_200);
        assert_eq!(regs(&c, &Gen { ampl_mv: 0, ..Gen::default() }).band_word, 8500);
    }

    #[recorded("testdata/TABLE.BIN")]
    #[test]
    fn record_values() {
        let c = device_cal();
        assert_eq!(c.n_bands, 2);
        assert_eq!(
            c.bands[0],
            Band { word: 0x2134, lo_mv: 20, lo_gain: 1337, hi_mv: 500, hi_gain: 33246 }
        );
        assert_eq!(
            c.bands[1],
            Band { word: 0x0A8C, lo_mv: 501, lo_gain: 5437, hi_mv: 5000, hi_gain: 54227 }
        );
        assert_eq!((c.flat_mode, c.flat), (1, [0, 72, 281, 602, 1019, 1531, 2210]));
        assert_eq!(c.line, [-1000, 8477, 1000, 5087]);
        assert_eq!(c.max_mv(), 5000);
        // Master copy = the same fields 0x1F0 lower.
        let table = device_table();
        assert_eq!(GenCal::parse_master(&table[crate::fe::MASTER_SHIFT..]), Some(c));
        assert_eq!(GenCal::parse(&table[..OFS_LINE]), None);
    }

    /// The noise label scale: uV per code of the sample record's bands (4000 x hi_mv / hi_gain), the codes of each level
    /// (+-510 x 2^(k-7)), the load divider.
    #[test]
    fn noise_scale_codes_and_load() {
        let c = cal();
        assert_eq!(
            (c.bands[0].uv_per_code(), c.bands[1].uv_per_code()),
            (UV_CODE_DEFAULT[0], UV_CODE_DEFAULT[1])
        );
        let l = c.flat_limit();
        assert_eq!((l.uv_code_for(500), l.uv_code_for(501)), (60, 369));
        assert_eq!(
            (0..=8).map(noise_codes_x128).collect::<std::vec::Vec<_>>(),
            [0, 2040, 4080, 8160, 16320, 32640, 65280, 130560, 0]
        );
        // level 7 at 369 uV / code: 1020 codes = 376 mV open circuit; High Z the same, 50 ohm half, 150 ohm 3/4
        assert_eq!(noise_uv_at_load(7, 369, Load::HighZ), 376_380);
        assert_eq!(noise_uv_at_load(7, 369, Load::Ohm(50)), 188_190);
        assert_eq!(noise_uv_at_load(7, 369, Load::Ohm(150)), 282_285);
        assert_eq!(noise_uv_at_load(0, 369, Load::HighZ), 0);
    }

    #[recorded("testdata/TABLE.BIN")]
    #[test]
    fn band_gain_interpolation() {
        let c = device_cal();
        let low = 1_000_000; // 1 Hz: flatness 0
        assert_eq!((c.band(500), c.band(501), c.band(9999)), (0, 1, 1));
        assert_eq!(
            (c.gain(20, low), c.gain(500, low), c.gain(501, low), c.gain(5000, low)),
            (1337, 33246, 5437, 54227)
        );
        // 1000 mV: 5437 + 499 x 48790 / 4499 = 10848.4 -> 10848.
        assert_eq!(c.gain(1000, low), 10848);
        assert_eq!(c.gain(10, low), 672); // band 0 line extended below its first point (intercept ~0)
    }

    #[recorded("testdata/TABLE.BIN")]
    #[test]
    fn flatness() {
        let c = device_cal();
        assert_eq!(
            (
                c.flat_corr(1_000_000),
                c.flat_corr(1_000_000_000_000),
                c.flat_corr(5_000_000_000_000)
            ),
            (0, 0, 72)
        );
        assert_eq!(c.flat_corr(3_000_000_000_000), 36);
        assert_eq!(
            (c.flat_corr(30_000_000_000_000), c.flat_corr(40_000_000_000_000)),
            (2210, 2210)
        );
        assert_eq!(c.flat_corr(27_500_000_000_000), (1531 + 2210) / 2);
        // mode 1: x (1 + corr / 10000): 54227 x 1.221 = 66211 -> clamped.
        assert_eq!(c.gain(5000, 30_000_000_000_000), 0xFFFF);
        assert_eq!(c.gain(1000, 30_000_000_000_000), 13245); // 10848 x 1.221 = 13245.4
        let mut c0 = c;
        c0.flat_mode = 0;
        assert_eq!(c0.gain(1000, 30_000_000_000_000), 10848 + 737); // 2210 x 500 / 1500
        assert_eq!(c0.gain(400, 30_000_000_000_000), c.gain(400, 1_000_000)); // no correction at <= 500 mV
    }

    #[test]
    #[expect(
        clippy::absurd_extreme_comparisons,
        unused_comparisons,
        reason = "c.gain returns the 16-bit gain word, so its half of the line is true by type; it states the field width next to the untyped first operand (band_gain returns i64)"
    )]
    fn max_mv_at_frequency() {
        let c = cal();
        let f = |mhz: u64| mhz * 1_000_000_000_000;
        // 1 kHz: the flatness is 0, the record's top gain fits: the limit is the record's.
        assert_eq!(c.max_mv_at(1_000_000_000), c.max_mv());
        for mhz in [25, 30, 40, 50] {
            let m = c.max_mv_at(f(mhz));
            // 25 MHz: the top gain x the flatness factor still fits (made-up record: 54200 x 1.15 = 62330; the instrument's: 54227 x 1.1531 = 62530; the limit stays the record's); from 30 MHz on it overflows.
            assert_eq!(m < c.max_mv(), mhz >= 30, "{mhz} MHz");
            let raw = |a| band_gain(&c.bands[1], c.flat_mode, c.flat_corr(f(mhz)), a);
            assert!(raw(m) <= 0xFFFF && c.gain(m, f(mhz)) <= 0xFFFF, "{mhz} MHz fits");
            assert!(m == c.max_mv() || raw(m + 1) > 0xFFFF, "{mhz} MHz is the edge");
            println!("max_mv_at {mhz} MHz = {m}");
        }
        // amp_oc follows: 5 Vpp asked at 30 MHz into High Z is cut to the frequency's limit.
        let g = Gen {
            shape: Shape::Sine,
            f_uhz: f(30),
            ampl_mv: 5000,
            offset_mv: 0,
            load: Load::HighZ,
        };
        assert_eq!(amp_oc(&c, &g), c.max_mv_at(f(30)));
        assert_eq!(amp_oc(&c, &Gen { f_uhz: 1_000_000_000, ..g }), 5000);
        // A ramp stops at 1 MHz: one asked at 30 MHz has the amplitude 1 MHz allows.
        let ramp = Gen { shape: Shape::Ramp { symmetry: 500 }, ..g };
        assert_eq!(regs(&c, &ramp), regs(&c, &Gen { f_uhz: f(1), ..ramp }));
    }

    #[recorded("testdata/TABLE.BIN")]
    #[test]
    fn offset_line_and_clamp() {
        let c = device_cal();
        assert_eq!(
            (c.offset_code(-1000), c.offset_code(1000), c.offset_code(0)),
            (8477, 5087, 6782)
        );
        let gen_off = crate::fe::Cal::parse(&device_table()).unwrap().gen_off;
        assert_eq!(c.offset_code(0), gen_off.band_ref); // = gen-off value 0x1A7E
        assert_eq!((c.offset_code(-100_000), c.offset_code(100_000)), (BAND_PWM_PERIOD - 1, 0));
        // the zero trim moves every offset by the same codes, gen on at 0 mV = the trimmed gen-off value.
        let t = c.trimmed(-15);
        assert_eq!(
            (t.offset_code(-1000), t.offset_code(0), t.offset_code(1000)),
            (8462, 6767, 5072)
        );
        let off = gen_off.trimmed(-15);
        assert_eq!(t.offset_code(0), off.band_ref);
    }

    #[recorded("testdata/TABLE.BIN")]
    #[test]
    fn load_and_regs() {
        let c = device_cal();
        assert_eq!(
            (
                Load::HighZ.open_circuit(1000),
                Load::Ohm(50).open_circuit(1000),
                Load::Ohm(1).open_circuit(10)
            ),
            (1000, 2000, 510)
        );
        // Unit check setting: sine 1 kHz 1 Vpp High Z.
        let g = Gen { load: Load::HighZ, ..Gen::default() };
        let r = regs(&c, &g);
        assert_eq!(r, GenRegs { band_word: 0x0A8C, band_ref: 6782, gain: 10848, phase: 8_796_093 });
        // Default 50 ohm: 1 Vpp at the load = 2 Vpp open circuit; 3 Vpp at 50 ohm clamps to 5000 mV.
        assert_eq!(regs(&c, &Gen::default()).gain, c.gain(2000, 1_000_000_000));
        assert_eq!(regs(&c, &Gen { ampl_mv: 3000, ..Gen::default() }).gain, 54227);
        assert_eq!(regs(&c, &Gen { ampl_mv: 0, ..Gen::default() }).band_word, 0x2134);
    }

    #[test]
    fn phase() {
        assert_eq!(phase_step(125_000_000_000_000), 1 << 40);
        assert_eq!(phase_step(1_000_000_000), 8_796_093); // 2^40 / 125000 = 8796093.022
        assert_eq!(phase_step(100_000), 880); // 0.1 Hz: 879.6
        let c = cal();
        let sq =
            Gen { shape: Shape::Square { duty: 500 }, f_uhz: 10_000_000_000_000, ..Gen::default() };
        assert_eq!(regs(&c, &sq).phase, phase_step(6_000_000_000_000)); // clamped to the square limit
        assert_eq!(regs(&c, &Gen { f_uhz: 1, ..Gen::default() }).phase, phase_step(MIN_UHZ));
    }

    #[test]
    fn tables() {
        let s = |shape, i| sample(shape, 1_000_000_000, i);
        // Sine: mid-scale at 0, peaks at 1/4 and 3/4, symmetric about MID.
        assert_eq!(
            (s(Shape::Sine, 0), s(Shape::Sine, 2048), s(Shape::Sine, 6144), s(Shape::Sine, 4096)),
            (MID, FULL, 1, MID)
        );
        for i in 1..TABLE_LEN / 2 {
            assert_eq!(
                u32::from(s(Shape::Sine, i)) + u32::from(s(Shape::Sine, TABLE_LEN - i)),
                2 * u32::from(MID),
                "i={i}"
            );
        }
        for i in 0..TABLE_LEN {
            let exact = f64::from(MID)
                + f64::from(MID - 1)
                    * (2.0 * std::f64::consts::PI * i as f64 / TABLE_LEN as f64).sin();
            assert!((f64::from(s(Shape::Sine, i)) - exact).abs() <= 0.5 + 1e-3, "i={i}");
        }
        assert!(
            (0..TABLE_LEN).all(|i| s(Shape::Dc, i) == MID),
            "DC: constant mid-scale (the output is the offset)"
        );
        let sq = Shape::Square { duty: 250 };
        assert_eq!((s(sq, 0), s(sq, 2047), s(sq, 2048), s(sq, 8191)), (FULL, FULL, 0, 0));
        let ramp = Shape::Ramp { symmetry: 500 };
        assert_eq!((s(ramp, 0), s(ramp, 4096), s(ramp, 8191), s(ramp, 2048)), (0, FULL, 3, 8191));
        assert_eq!(
            (s(Shape::Ramp { symmetry: 1000 }, 8191), s(Shape::Ramp { symmetry: 0 }, 0)),
            (16381, FULL)
        );
        // Pulse 1 kHz, 25 % duty, 100 us edges = 819 samples: rise 0..819, 50 % points 2048 apart.
        let p = Shape::Pulse { duty: 250, rise_ns: 100_000, fall_ns: 100_000 };
        assert_eq!(
            (s(p, 0), s(p, 819), s(p, 2047), s(p, 2048 + 819), s(p, 8000)),
            (0, FULL, FULL, 0, 0)
        );
        let half = |v: u16| v >= MID;
        let hi = (0..TABLE_LEN).filter(|&i| half(s(p, i))).count();
        assert!((2047..=2049).contains(&hi), "{hi}");
        // Zero edges = sharp, same as square.
        let p0 = Shape::Pulse { duty: 250, rise_ns: 0, fall_ns: 0 };
        assert!((0..TABLE_LEN).all(|i| s(p0, i) == s(sq, i)));
        // Every table stays 14 bit.
        for shape in
            [Shape::Sine, sq, ramp, p, Shape::Pulse { duty: 1000, rise_ns: 10_000_000, fall_ns: 0 }]
        {
            assert!((0..TABLE_LEN).all(|i| s(shape, i) <= FULL));
        }
    }

    /// The bit pattern shape: table word i = level of bit floor(i x nbits / 8192), FULL high / 0 low, every pattern.
    #[test]
    fn bits_tables() {
        for (p, (pat, pm)) in
            decode::patterns::PATTERNS.iter().zip(&decode::patterns::MEANINGS).enumerate()
        {
            let mut edges = 0;
            for i in 0..TABLE_LEN {
                let want = pat.level(i * usize::from(pat.nbits) / TABLE_LEN);
                assert_eq!(
                    sample(Shape::Bits(p as u8), 100_000_000, i),
                    if want { FULL } else { 0 },
                    "{} word {i}",
                    pm.name
                );
                edges += usize::from(
                    i > 0
                        && sample(Shape::Bits(p as u8), 0, i)
                            != sample(Shape::Bits(p as u8), 0, i - 1),
                );
            }
            assert!(edges >= 10, "{} has {edges} edges", pm.name);
        }
        // CAN pattern 3: idle low, SOF (bit 8) high from word 525
        assert_eq!((sample(Shape::Bits(3), 0, 524), sample(Shape::Bits(3), 0, 525)), (0, FULL));
    }

    /// Arb::level BesselY: the hoisted Y1_LO equals Y1(0.234), so x = 0 maps to level 0.
    #[test]
    fn y1_lo_matches() {
        assert!((wave_math::bessel_y1(0.234) + 2.873_225_5).abs() < 1e-6);
        assert!(Arb::BesselY.level(0.0).abs() < 1e-6);
    }

    /// `Arb::index` is the position in `Arb::ALL`.
    #[test]
    fn arb_index_is_the_position_in_all() {
        for (i, a) in Arb::ALL.iter().enumerate() {
            assert_eq!(usize::from(a.index()), i);
        }
    }

    /// The 16 arbitrary shapes at 9 to 17 table samples each, against values worked out apart from the code under test:
    /// the closed formulas of the `Arb` doc comments evaluated in double precision by a separate script (Bessel J1 / Y1 by
    /// their power series, the normalizing extrema searched numerically), never the output of
    /// `sample`, never a recorded table. A pair is (table sample i of 8192, DAC code 0..=16383 =
    /// floor(level x 16383 + 1/2)). The code runs the
    /// level in f32, so the pairs agree within 1 code (about 0.006 % of full scale). The staircases are tested on both
    /// sides of each step (i = 1023 / 1024 ...).
    #[test]
    fn arb_shapes_at_known_points() {
        #[rustfmt::skip]
        let points: [(Arb, &[(usize, u16)]); 16] = [
        (Arb::AmpAlt, &[(0, 8192), (512, 8074), (1024, 7952), (1536, 7899), (2048, 7993), (2560, 8269), (3072, 8677), (3584, 9050), (4096, 9135), (4608, 8692), (5120, 7654), (5632, 6273), (6144, 5181), (6656, 5238), (7168, 7155), (7680, 10955), (8191, 15551)]),
        (Arb::AttAlt, &[(0, 15515), (512, 10955), (1024, 7155), (1536, 5238), (2048, 5181), (2560, 6273), (3072, 7654), (3584, 8692), (4096, 9135), (4608, 9050), (5120, 8677), (5632, 8269), (6144, 7993), (6656, 7899), (7168, 7952), (7680, 8074), (8191, 8193)]),
        (Arb::StairDn, &[(0, 16383), (1023, 16383), (1024, 14043), (2047, 14043), (2048, 11702), (4095, 9362), (4096, 7021), (6143, 4681), (6144, 2340), (7167, 2340), (7168, 0), (8191, 0)]),
        (Arb::StairUd, &[(0, 0), (511, 0), (512, 2340), (1023, 2340), (1024, 4681), (3583, 14043), (3584, 16383), (4095, 16383), (4096, 16383), (4607, 16383), (4608, 14043), (7679, 2340), (7680, 0), (8191, 0)]),
        (Arb::StairUp, &[(0, 0), (1023, 0), (1024, 2340), (2047, 2340), (2048, 4681), (4095, 7021), (4096, 9362), (6143, 11702), (6144, 14043), (7167, 14043), (7168, 16383), (8191, 16383)]),
        (Arb::BesselJ, &[(0, 6111), (100, 7867), (300, 11172), (600, 14908), (900, 16377), (1500, 12096), (2500, 327), (3500, 6028), (4500, 10441), (5500, 2990), (6500, 4869), (7500, 9732), (8191, 6418)]),
        (Arb::BesselY, &[(0, 0), (1, 112), (50, 3928), (200, 8321), (500, 11340), (800, 13295), (1100, 14887), (1500, 16185), (2500, 14643), (4000, 13819), (5500, 14891), (7000, 13660), (8191, 15273)]),
        (Arb::Sinc, &[(0, 2924), (2000, 3205), (3000, 2209), (3900, 3526), (4000, 12019), (4096, 16383), (4300, 2977), (4500, 2737), (4800, 1701), (5000, 3859), (5400, 3539), (6000, 2554), (7000, 3085), (8191, 2921)]),
        (Arb::ExpFall, &[(0, 16383), (512, 8932), (1024, 4870), (1536, 2655), (2048, 1447), (2560, 789), (3072, 430), (3584, 234), (4096, 127), (4608, 69), (5120, 37), (5632, 20), (6144, 10), (6656, 5), (7168, 2), (7680, 1), (8191, 0)]),
        (Arb::ExpRise, &[(0, 0), (512, 1), (1024, 2), (1536, 5), (2048, 10), (2560, 20), (3072, 37), (3584, 69), (4096, 127), (4608, 234), (5120, 430), (5632, 789), (6144, 1447), (6656, 2655), (7168, 4870), (7680, 8932), (8191, 16364)]),
        (Arb::Gauss, &[(0, 720), (1024, 2825), (2048, 7501), (3072, 13476), (3584, 15602), (4096, 16383), (4608, 15602), (5120, 13476), (6144, 7501), (7168, 2825), (8191, 721)]),
        (Arb::HSine, &[(0, 0), (512, 624), (1024, 2399), (2048, 8191), (3072, 13984), (4096, 16383), (5120, 13984), (6144, 8192), (7168, 2399), (7680, 624), (8191, 0)]),
        (Arb::Log, &[(0, 0), (1, 13), (64, 757), (256, 2549), (512, 4281), (1024, 6652), (2048, 9566), (3072, 11457), (4096, 12859), (5120, 13974), (6144, 14900), (7168, 15692), (8191, 16382)]),
        (Arb::Lorentz, &[(0, 26), (2048, 104), (3584, 1522), (3900, 6739), (4000, 12196), (4050, 15186), (4096, 16383), (4150, 14778), (4200, 11678), (4300, 6424), (4600, 1566), (5000, 521), (6144, 104), (8191, 26)]),
        (Arb::Ln, &[(0, 0), (1, 13), (64, 757), (256, 2549), (512, 4281), (1024, 6652), (2048, 9566), (3072, 11457), (4096, 12859), (5120, 13974), (6144, 14900), (7168, 15692), (8191, 16382)]),
        (Arb::X2, &[(0, 16383), (512, 12543), (1024, 9215), (2048, 4096), (3072, 1024), (3840, 64), (4096, 0), (4352, 64), (5120, 1024), (6144, 4096), (7168, 9215), (8191, 16375)]),
        ];
        for (arb, pairs) in points {
            let tol = 1;
            for &(i, code) in pairs {
                let got = sample(Shape::Arb(arb), 1_000_000, i);
                assert!(
                    got.abs_diff(code) <= tol,
                    "{} sample {i}: {got}, worked out {code} (DAC codes, tolerance {tol})",
                    arb.name()
                );
            }
        }
    }

    /// The formulas against the recorded tables, both min-max normalized: the RMS difference in %
    /// of full scale is within the limit of each shape.
    #[recorded("../../work/testdata/awgu/")]
    #[test]
    fn arb_formulas_match_recorded_tables() {
        let files = [
            ("02_arb_ampalt", Arb::AmpAlt, 1.0),
            ("03_arb_attalt", Arb::AttAlt, 1.0),
            ("14_arb_stairdn", Arb::StairDn, 1.0),
            ("15_arb_stairud", Arb::StairUd, 1.0),
            ("16_arb_stairup", Arb::StairUp, 1.0),
            ("04_arb_besselj", Arb::BesselJ, 1.0),
            ("05_arb_bessely", Arb::BesselY, 2.0),
            ("13_arb_sinc", Arb::Sinc, 1.0),
            ("06_arb_expfall", Arb::ExpFall, 1.0),
            ("07_arb_exprise", Arb::ExpRise, 1.0),
            ("08_arb_gauss", Arb::Gauss, 1.0),
            ("09_arb_hsine", Arb::HSine, 1.0),
            ("11_arb_log", Arb::Log, 1.0),
            ("12_arb_lorentz", Arb::Lorentz, 1.0),
            ("17_arb_x2", Arb::Ln, 1.0),
            ("10_arb_idx15", Arb::X2, 1.0),
        ];
        let norm = |t: &[f64]| {
            let (lo, hi) = t.iter().fold((f64::MAX, f64::MIN), |(a, b), &v| (a.min(v), b.max(v)));
            t.iter().map(|v| (v - lo) / (hi - lo)).collect::<std::vec::Vec<f64>>()
        };
        for (file, arb, rms_max) in files {
            let path = std::format!(
                "{}/../../../work/testdata/awgu/tab_{file}.hex",
                env!("CARGO_MANIFEST_DIR")
            );
            let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
            let recorded_table: std::vec::Vec<f64> = text
                .lines()
                .filter(|l| !l.is_empty() && !l.starts_with("//"))
                .map(|l| f64::from(u16::from_str_radix(l, 16).unwrap()))
                .collect();
            assert_eq!(recorded_table.len(), TABLE_LEN, "{file}");
            let own: std::vec::Vec<f64> =
                (0..TABLE_LEN).map(|i| f64::from(sample(Shape::Arb(arb), 1_000_000, i))).collect();
            assert!(own.iter().all(|&v| v <= f64::from(FULL)));
            let (a, b) = (norm(&recorded_table), norm(&own));
            let d: std::vec::Vec<f64> =
                a.iter().zip(&b).map(|(x, y)| (x - y).abs() * 100.0).collect();
            let rms = (d.iter().map(|v| v * v).sum::<f64>() / d.len() as f64).sqrt();
            let worst = d.iter().cloned().fold(0.0, f64::max);
            std::println!("{:8} {file:16} rms {rms:.2} % worst {worst:.1} %", arb.name());
            assert!(rms <= rms_max, "{} rms {rms:.2} %", arb.name());
        }
    }

    /// The log curves take ln(FULL) and ln(20) as constants: they equal what `libm::logf` gives.
    #[test]
    fn ln_constants_match_libm() {
        assert_eq!(LN_FULL.to_bits(), libm::logf(f32::from(FULL)).to_bits());
        assert_eq!(LN_20.to_bits(), libm::logf(20.0).to_bits());
    }

    /// The pulse edge length in table samples equals the wide-integer formula for edges and
    /// frequencies across the range, including products beyond u64.
    #[test]
    fn edge_samples_match_u128() {
        let wide = |ns: u32, f: u64| {
            let n = TABLE_LEN as u128;
            (u128::from(ns) * u128::from(f) * n / 1_000_000_000_000_000).min(n / 2) as u32
        };
        for ns in [0, 1, 5, 8, 1000, 123_456, 1_000_000, 1_000_000_000, u32::MAX] {
            for f in [0, 1, 100_000, 999_999, 1_000_000_000, 5_000_000_000_000, MAX_UHZ, u64::MAX] {
                assert_eq!(edge_samples(ns, f), wide(ns, f), "ns={ns} f={f}");
            }
        }
    }

    /// The u64 phase step equals the u128 round(f x 2^40 / 125e12) over the generator range and beyond.
    #[test]
    fn phase_step_matches_u128() {
        let wide = |f: u64| {
            let den = u128::from(DAC_HZ) * 1_000_000;
            ((u128::from(f) << PHASE_BITS) + den / 2) / den
        };
        let mut f = 1u64;
        while f < MAX_UHZ * 4 {
            for x in [f - 1, f, f + 1, f * 3 / 2, f + PHASE_DEN5 / 2, f + PHASE_DEN5 / 2 + 1] {
                assert_eq!(u128::from(phase_step(x)), wide(x), "f={x}");
            }
            f = f * 7 / 5 + 13;
        }
        for x in [0, MIN_UHZ, MAX_UHZ, PHASE_DEN5 - 1, PHASE_DEN5, 3 * PHASE_DEN5 + PHASE_DEN5 / 2]
        {
            assert_eq!(u128::from(phase_step(x)), wide(x), "f={x}");
        }
    }

    /// A second, register-level form of the clean-jump rule, the reference for `point`: 8192 upload
    /// pairs (the last address repeats sample 8190), 15-bit step, one's-complement magnitude, 2-bit
    /// saturating count; one word per point.
    fn capture_v2(s: impl Fn(usize) -> u16) -> (std::vec::Vec<(u16, u8)>, (u16, u8)) {
        let mut out = std::vec![(0u16, 0u8); POINTS];
        let mut last = (0u16, 0u8);
        let (mut prev, mut count, mut rough, mut jpos) = (s(TABLE_LEN - 2), 0u8, false, 0u8);
        for a in 0..TABLE_LEN {
            let data = s(a.min(TABLE_LEN - 2));
            let step = (i32::from(data) - i32::from(prev)) & 0x7FFF;
            let mag = (step & 0x3FFF) ^ if step & 0x4000 != 0 { 0x3FFF } else { 0 };
            let offset = (a & 7) as u8;
            let big = mag >= 64;
            let mid = mag >= 16 && !big;
            let count_next = if count & 2 != 0 { count } else { count + u8::from(big) };
            let pos_next = if big && count == 0 { offset.wrapping_sub(1) & 7 } else { jpos };
            let clean = count_next == 1 && !(rough || mid);
            if a == TABLE_LEN - 1 {
                last = (data, if clean { 8 | pos_next } else { 0 });
            }
            if offset == 0 {
                out[a >> 3] = (data, if clean { 8 | pos_next } else { 0 });
                count = 0;
                rough = false;
            } else {
                count = count_next;
                jpos = pos_next;
                rough |= mid;
            }
            prev = data;
        }
        (out, last)
    }

    /// gen_core Source playback at table address a = 8 i + f: lower point i, upper = i + 1 (earlier capture point 1023: the address-8191
    /// word, weight f / 6 up to f = 6; interface v3: point 0, f / 8); clean jump: lower while f <= pos, then upper;
    /// lower +- round_half_up(|diff| x weight / 2^16) (falling: (Q + 2^15 - 1) >> 16).
    fn play(lower: (u16, u8), upper: (u16, u8), f: u32, earlier_last: bool) -> u16 {
        let weight: u64 = if upper.1 & 8 != 0 {
            if f <= u32::from(upper.1 & 7) { 0 } else { 1 << 16 }
        } else if earlier_last {
            if f < 6 { u64::from(f) * ((65536 + 3) / 6) } else { 1 << 16 }
        } else {
            u64::from(f) << 13
        };
        let (lo, up) = (i64::from(lower.0), i64::from(upper.0));
        let q = (up - lo).unsigned_abs() * weight;
        if up >= lo {
            (lo + ((q + (1 << 15)) >> 16) as i64) as u16
        } else {
            (lo - ((q + (1 << 15) - 1) >> 16) as i64) as u16
        }
    }

    #[test]
    #[expect(
        clippy::needless_range_loop,
        reason = "the index is also a value here (sample number, address, step), so an iterator over the slice would hide the pairing the loop states"
    )]
    fn points_match_earlier_capture() {
        let mut shapes = std::vec![Shape::Sine];
        for d in [1, 100, 333, 500, 999] {
            shapes.push(Shape::Square { duty: d });
            shapes.push(Shape::Ramp { symmetry: d });
        }
        for (d, r, f) in [(500, 0, 0), (200, 50, 50), (500, 1000, 20), (900, 5, 400)] {
            shapes.push(Shape::Pulse { duty: d, rise_ns: r, fall_ns: f });
        }
        shapes.extend(Arb::ALL.iter().map(|&a| Shape::Arb(a)));
        shapes.extend((0..decode::patterns::PATTERNS.len() as u8).map(Shape::Bits));
        let mut jumps = 0;
        for &shape in &shapes {
            for f_uhz in [1_000_000, 1_000_000_000, 100_000_000_000] {
                let s = |i| sample(shape, f_uhz, i);
                let (v2, earlier_last) = capture_v2(s);
                let v3: std::vec::Vec<_> = (0..POINTS).map(|k| point(s, k)).collect();
                for a in 0..TABLE_LEN {
                    // same DAC stream except the last segment (CHANGE)
                    let (i, f) = (a >> 3, (a & 7) as u32);
                    let o2 = play(
                        v2[i],
                        if i == POINTS - 1 { earlier_last } else { v2[i + 1] },
                        f,
                        i == POINTS - 1,
                    );
                    let o3 = play(v3[i], v3[(i + 1) % POINTS], f, false);
                    if a < TABLE_LEN - 8 {
                        assert_eq!(o3, o2, "{shape:?} f={f_uhz} a={a}");
                    }
                }
                for k in 0..POINTS {
                    let p = point(s, k);
                    assert_eq!(p.0, sample(shape, f_uhz, 8 * k), "{shape:?} k={k}");
                    if k > 0 {
                        // earlier capture point 0 = the stale segment before the upload; its last segment = the CHANGE
                        assert_eq!(p, v2[k], "{shape:?} f={f_uhz} k={k}");
                    }
                    jumps += usize::from(p.1 != 0);
                }
            }
        }
        assert!(jumps > 0);
        // square: its 2 edges (one of them the wrap 1023 -> 0 at duty 500) are clean jumps
        let sq = |i| sample(Shape::Square { duty: 500 }, 1_000_000, i);
        assert_eq!((0..POINTS).filter(|&k| point(sq, k).1 != 0).count(), 2);
        // the wrap 1023 -> 0 of point 0, which the earlier capture does not hold (k = 0 above)
        assert_eq!(point(sq, 0), (FULL, 8 | 7));
    }
}
