//! Front-end model: the settings of both channels and the calibration record (`Cal`) give the
//! front-end register values (`front_end`). Pure arithmetic, without a temperature drift term.
//!
//! The offset DAC code runs linearly from `dac_lo` at -POS_SPAN to `dac_hi` at +POS_SPAN.
//! With one channel on, both ADC groups sample it and take its coupling code and marker row; the
//! other group's gain and trim come from `Cal::halves`, or from the record's skew and trims.
//! Otherwise each group has its own channel's values; with GND coupling its gain is 1.0.

use crate::channel::ChannelId;
use crate::gen::{OFS_BAND_WORD_1, offset_line};

/// Screen pixels per vertical division.
pub const PX_PER_DIV: i32 = 25;

/// Position range end: pos in [-POS_SPAN, POS_SPAN] maps the offset DAC lo..hi (3 divisions).
pub const POS_SPAN: i32 = 3 * PX_PER_DIV;

/// Ranges on the HDS307S: 4 = 10 mV/div .. 13 = 10 V/div (calibration entries exist only for
/// these).
pub const RANGE_MIN: u8 = 4;

pub const RANGE_MAX: u8 = 13;

/// Number of ranges RANGE_MIN..=RANGE_MAX.
pub const RANGES: usize = (RANGE_MAX - RANGE_MIN + 1) as usize;

/// Entries of a table indexed by the range itself, as the calibration record stores them; only
/// RANGE_MIN..=RANGE_MAX are ranges of the device.
pub const RANGE_INDICES: usize = 16;

mod cold;

/// The index of `range` in a table of RANGES entries (first entry = RANGE_MIN); past the end of the
/// table for an index that is no range.
pub const fn range_slot(range: usize) -> usize {
    range.wrapping_sub(RANGE_MIN as usize)
}

/// V/div in uV per range index.
pub const VDIV_UV: [u32; RANGE_INDICES] = [
    5_000, 5_000, 5_000, 5_000, 10_000, 20_000, 50_000, 100_000, 200_000, 500_000, 1_000_000,
    2_000_000, 5_000_000, 10_000_000, 10_000_000, 10_000_000,
];

/// V/div in uV at the BNC of `range` (an index past the table clamps to the last entry).
#[inline(never)] // one copy
pub fn vdiv_uv(range: u8) -> u32 {
    VDIV_UV[(range as usize).min(VDIV_UV.len() - 1)]
}

/// Relay and PGA setting of one range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RangeBits {
    /// Attenuator relay: 1 from 500 mV/div up.
    pub atten: u8,
    /// PGA gain code, 3 bits per channel.
    pub gain_code: u8,
}

const fn rb(atten: u8, gain_code: u8) -> RangeBits {
    RangeBits { atten, gain_code }
}

/// Indexed by range 0..=14.
pub const RANGE_BITS: [RangeBits; 15] = [
    rb(0, 3),
    rb(0, 3),
    rb(0, 3),
    rb(0, 3),
    rb(0, 3),
    rb(0, 0),
    rb(0, 2),
    rb(0, 6),
    rb(0, 4),
    rb(1, 3),
    rb(1, 0),
    rb(1, 1),
    rb(1, 6),
    rb(1, 4),
    rb(1, 1),
];

/// Input coupling; `from_setting` takes the value of the channel setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Coupling {
    /// setting 0: DC, the power-up default.
    Dc = 0,
    /// setting 1: AC.
    Ac = 1,
    /// setting 2: input grounded (gain forced 0x400 with both channels on).
    Gnd = 2,
}

impl Coupling {
    /// The number of the value in the console records (a new variant gets the next free one).
    pub const fn wire_code(self) -> u8 {
        self as u8
    }

    /// Every value, in declaration order (the host tools' name table).
    pub const ALL: [Coupling; 3] = [Coupling::Dc, Coupling::Ac, Coupling::Gnd];

    /// The variant name: the word of the `SETUP?` text and of `rawrec` records.
    pub const fn name(self) -> &'static str {
        match self {
            Coupling::Dc => "Dc",
            Coupling::Ac => "Ac",
            Coupling::Gnd => "Gnd",
        }
    }

    /// The value named `name` (the inverse of `name`).
    pub fn from_name(name: &str) -> Option<Coupling> {
        Coupling::ALL.iter().copied().find(|v| v.name() == name)
    }
    /// Coupling field of the FE_CH1 / FE_CH2 word (`FrontEnd::coupling`).
    pub fn code(self) -> u8 {
        match self {
            Coupling::Dc => 1,
            Coupling::Ac => 0,
            Coupling::Gnd => 2,
        }
    }

    pub fn from_setting(v: u8) -> Option<Coupling> {
        match v {
            0 => Some(Coupling::Dc),
            1 => Some(Coupling::Ac),
            2 => Some(Coupling::Gnd),
            _ => None,
        }
    }
}

/// One channel's user settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Channel {
    pub on: bool,
    pub coupling: Coupling,
    /// RANGE_MIN..=RANGE_MAX (clamped).
    pub range: u8,
    /// Vertical position in screen pixels, -POS_SPAN..=POS_SPAN (clamped).
    pub pos: i32,
    /// CH page 2 Invert On (stored with the Setup): `front_end` negates the channel's ADC
    /// group gain(s) and mirrors its offset DAC / ADC trim / clamp words to -pos, so every consumer
    /// of the FPGA samples (trigger, record, measure, FFT, CSV) sees the inverted trace and the
    /// zero marker row (pos) stays.
    pub invert: bool,
}

/// With one channel on both ADC halves (pad groups) sample it: its own group (CH1 = A, CH2 = B)
/// and the other one. This is what the other group gets so that both read the same code,
/// measured by Self-cal (`selfcal`). Held as the stored word pair gain / trim (4 B, the form the
/// settings record keeps); `kind` is the enum view: gain 0 with trim 0 = not
/// measured, and three gain words that no measurement gives mark the Self-cal's own settings.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct HalfMatch {
    gain: i16,
    trim: i16,
}

/// What a `HalfMatch` is (`HalfMatch::kind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HalfKind {
    /// Not measured (the master record's `gain_skew`, `adc_ofs_lo/hi` apply).
    NotMeasured,
    /// Own group gain +1.0, other group -1.0, no trims: the mean of the record is half the
    /// difference of the two pads, in pad codes (gain 1.0 = no rounding), and both halves come
    /// from the same record, so no drift enters it. The setting Self-cal measures with.
    Probe,
    /// Both groups gain +1.0, no trims: the mean of the record is half the sum of the two pads
    /// (with `Probe` taken at the same level the means of each half follow: own = sum +
    /// difference, other = sum - difference; `half_gain`).
    Sum,
    /// Own group gain +1.0, other group -SKEW_WORD / 1024, no trims: a signal leaves own - 0.9
    /// other, which has one sign for every accepted mismatch, so it tells which half is the
    /// larger one (`Probe` gives |own - other| only; `half_gain`).
    Skew,
    /// A measured match.
    Measured {
        /// Gain word of the other group relative to the channel's own word, 1/16384
        /// (`HalfMatch::ONE` = the same gain).
        gain: i16,
        /// ADC offset of the other group (codes, added before its gain).
        trim: i16,
    },
}

impl core::fmt::Debug for HalfMatch {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Debug::fmt(&self.kind(), f)
    }
}

#[expect(non_upper_case_globals, reason = "the names of the HalfKind variants")]
impl HalfMatch {
    pub const ONE: i32 = 1 << 14;
    /// Stored gain words of `Probe`, `Sum` and `Skew` (trim 0).
    const PROBE_GAIN: i16 = i16::MIN;
    const SUM_GAIN: i16 = i16::MIN + 1;
    const SKEW_GAIN: i16 = i16::MIN + 2;
    /// Gain word (1/1024, negated) of the other group with `Skew`: below 1.0 by more than any
    /// accepted mismatch.
    pub const SKEW_WORD: i32 = 922;

    /// `HalfKind::NotMeasured`.
    pub const NotMeasured: HalfMatch = HalfMatch { gain: 0, trim: 0 };
    /// `HalfKind::Probe`.
    pub const Probe: HalfMatch = HalfMatch { gain: Self::PROBE_GAIN, trim: 0 };
    /// `HalfKind::Sum`.
    pub const Sum: HalfMatch = HalfMatch { gain: Self::SUM_GAIN, trim: 0 };
    /// `HalfKind::Skew`.
    pub const Skew: HalfMatch = HalfMatch { gain: Self::SKEW_GAIN, trim: 0 };

    /// A measured match.
    pub const fn measured(gain: i16, trim: i16) -> HalfMatch {
        HalfMatch { gain, trim }
    }

    /// The match of a stored gain / trim pair (the settings record). The settings Self-cal
    /// measures with are never stored: their words are a damaged record and read as not measured.
    pub const fn from_stored([gain, trim]: [i16; 2]) -> HalfMatch {
        let m = HalfMatch { gain, trim };
        match m.kind() {
            HalfKind::Probe | HalfKind::Sum | HalfKind::Skew => HalfMatch::NotMeasured,
            HalfKind::NotMeasured | HalfKind::Measured { .. } => m,
        }
    }

    /// The stored gain / trim pair.
    pub const fn stored(self) -> [i16; 2] {
        [self.gain, self.trim]
    }

    /// The enum view.
    pub const fn kind(self) -> HalfKind {
        match (self.gain, self.trim) {
            (0, 0) => HalfKind::NotMeasured,
            (Self::PROBE_GAIN, 0) => HalfKind::Probe,
            (Self::SUM_GAIN, 0) => HalfKind::Sum,
            (Self::SKEW_GAIN, 0) => HalfKind::Skew,
            (gain, trim) => HalfKind::Measured { gain, trim },
        }
    }

    /// The stored gain word.
    pub const fn gain(self) -> i16 {
        self.gain
    }

    /// The stored trim word.
    pub const fn trim(self) -> i16 {
        self.trim
    }

    /// The same match with the stored gain word `gain`.
    pub const fn with_gain(self, gain: i16) -> HalfMatch {
        HalfMatch { gain, ..self }
    }

    /// The same match with the stored trim word `trim`.
    pub const fn with_trim(self, trim: i16) -> HalfMatch {
        HalfMatch { trim, ..self }
    }
}

/// Gain 1.0 of the FPGA's gain rows.
const GAIN_ONE: u16 = 0x400;

/// What the gain cells of the calibration record hold: a property of the board, which the caller
/// names (`fpgamap::adc_side::GAIN_CELL`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GainCell {
    /// The factor of the FPGA (`GAIN_ONE` = 1.0).
    Factor,
    /// A trim inside the ADC (`gain_cells`): its samples have the right height, so the FPGA
    /// multiplies by 1.0. With one channel on both groups are samples of the same ADC half, so the
    /// record has no skew and no ADC offset.
    AdcTrim,
}

/// Front-end calibration (from the settings/calibration record).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cal {
    /// Offset DAC code at pos = -POS_SPAN, per channel and range.
    pub dac_lo: [[u16; RANGE_INDICES]; 2],
    /// Offset DAC code at pos = +POS_SPAN.
    pub dac_hi: [[u16; RANGE_INDICES]; 2],
    /// Gain factor of the FPGA per channel and range (`GAIN_ONE` = 1.0).
    pub gain: [[u16; RANGE_INDICES]; 2],
    /// Interleave ADC offset at pos = -POS_SPAN / +POS_SPAN (single-channel mode).
    pub adc_ofs_lo: i16,
    pub adc_ofs_hi: i16,
    /// Gain difference of the second ADC group in single-channel mode.
    pub gain_skew: i16,
    /// Per channel the measured match of the other ADC group in single-channel mode; replaces
    /// `gain_skew` and `adc_ofs_lo/hi` when measured. Not in the master record
    /// (`selfcal::corrected` sets it).
    pub halves: [HalfMatch; 2],
    /// Offset DAC codes added at pos 0 on top of the line dac_lo..dac_hi, per channel and
    /// `range_slot`, falling linearly to 0 at both ends (measured by Self-cal at the centre). Not
    /// in the master record (`selfcal::corrected` sets it).
    pub mid: [[i8; RANGES]; 2],
    /// Generator output-stage band PWMs with the generator off.
    pub gen_off: GenOff,
}

/// Generator band PWM values with the generator off (`Cal::parse`).
/// `band_word`: from the record on a model whose name holds "_LS", else `DEFAULT_BAND_WORD`.
/// `band_ref`: the code at 0 mV on the record's offset line, as the generator plays it switched on
/// at 0 mV (`gen::offset_line::code`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GenOff {
    pub band_word: u16,
    pub band_ref: u16,
}

impl GenOff {
    /// Band word of the models without "_LS".
    pub const DEFAULT_BAND_WORD: u16 = 0x0A8C;

    /// band_ref moved by `counts` (zero trim: console GENZ, stored in NSETUP.BIN), clamped to the
    /// 16-bit PWM word.
    pub fn trimmed(self, counts: i32) -> GenOff {
        GenOff { band_ref: (i32::from(self.band_ref) + counts).clamp(0, 0xFFFF) as u16, ..self }
    }
}

/// The largest offset DAC word: the offset DAC is a PWM whose high count runs 0..=30000 clocks of
/// its period; a larger count is a constant high, no code of any calibration.
const OFFSET_DAC_MAX: u16 = 30000;

/// Byte offsets of the fields in a calibration record of the TABLE.BIN layout.
const OFS_DAC_LO: usize = 0x3EA;

const OFS_DAC_HI: usize = 0x42A;

const OFS_GAIN: usize = 0x46A;

const OFS_ADC_LO: usize = 0x6A0;

const OFS_ADC_HI: usize = 0x6A8;

const OFS_SKEW: usize = 0x858;

const OFS_MODEL: usize = 0x22C;

/// The master calibration record in the MCU's internal flash: the bytes of the TABLE.BIN layout
/// from `MASTER_SHIFT` on.
pub const MASTER_ADDR: u32 = 0x0807_D800;

pub const MASTER_LEN: usize = 0x674;

/// TABLE.BIN offset of the internal master copy (the generator record `gen::GenCal` shares it).
pub const MASTER_SHIFT: usize = 0x1F0;

/// The gain cells of the master record for the ranges of CH1 and CH2, as they stand there: on a
/// board with `GainCell::AdcTrim` the trims of the ADC.
pub fn gain_cells(master: &[u8; MASTER_LEN], ranges: [u8; 2]) -> [u16; 2] {
    let cell = |ch: usize| {
        let at = OFS_GAIN - MASTER_SHIFT + 32 * ch + 2 * usize::from(ranges[ch]);
        u16::from_le_bytes([master[at], master[at + 1]])
    };
    [cell(0), cell(1)]
}

impl Cal {
    /// The offset DAC end-point distance `dac_hi - dac_lo` of channel `ch`, range `r` (signed: the
    /// end points may be in either order).
    pub fn dac_span(&self, ch: ChannelId, r: usize) -> i32 {
        i32::from(self.dac_hi[ch.index()][r]) - i32::from(self.dac_lo[ch.index()][r])
    }

    /// Parse a TABLE.BIN-layout record whose gain cells are factors; None if it is too short or a
    /// word the front end uses is unusable (`usable`).
    pub fn parse(rec: &[u8]) -> Option<Cal> {
        Cal::parse_shifted(rec, 0, GainCell::Factor)
    }

    fn parse_shifted(rec: &[u8], shift: usize, gain_cell: GainCell) -> Option<Cal> {
        if rec.len() + shift < OFS_SKEW + 2 {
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
        let table = |base: usize| {
            let mut t = [[0u16; RANGE_INDICES]; 2];
            for (ch, row) in t.iter_mut().enumerate() {
                for (r, v) in row.iter_mut().enumerate() {
                    *v = u(base + 32 * ch + 2 * r);
                }
            }
            t
        };
        let m = &rec[OFS_MODEL - shift..OFS_MODEL - shift + 32];
        let len = m.iter().position(|&b| b == 0).unwrap_or(m.len());
        let has_ls = (4..len).any(|i| m.get(i..i + 3) == Some(b"_LS".as_slice()));
        // the cells that match the two ADC groups of a single channel
        let halves_cell = |o: usize| match gain_cell {
            GainCell::Factor => u(o) as i16,
            GainCell::AdcTrim => 0,
        };
        let gain = match gain_cell {
            GainCell::Factor => table(OFS_GAIN),
            GainCell::AdcTrim => [[GAIN_ONE; RANGE_INDICES]; 2],
        };
        let cal = Cal {
            dac_lo: table(OFS_DAC_LO),
            dac_hi: table(OFS_DAC_HI),
            gain,
            adc_ofs_lo: halves_cell(OFS_ADC_LO),
            adc_ofs_hi: halves_cell(OFS_ADC_HI),
            gain_skew: halves_cell(OFS_SKEW),
            halves: [HalfMatch::NotMeasured; 2],
            mid: [[0; RANGES]; 2],
            gen_off: GenOff {
                band_word: if has_ls { u(OFS_BAND_WORD_1) } else { GenOff::DEFAULT_BAND_WORD },
                band_ref: offset_line::code(offset_line::parse(i)?, 0),
            },
        };
        cal.usable().then_some(cal)
    }

    /// Whether every word the front end divides by or writes to a converter is in the range the
    /// hardware and the code can take, for the ranges `RANGE_MIN..=RANGE_MAX` of both channels (the
    /// other 10 of 16 table cells are not used and are 0 in a good record, so they are not looked
    /// at). An erased (0xFF) or zeroed record fails, a flash bit error in one word mostly does. The
    /// limits are the word's, not a unit's data:
    /// - offset DAC end points: a PWM high count of the 30000-clock period (`OFFSET_DAC_MAX`), so
    ///   0..=30000; the two ends differ, as `half_gain` divides by `dac_span`;
    /// - ADC gain word: a signed 12-bit factor (the GAIN row takes `g & 0xFFF`, 0x400 = 1.0;
    ///   `half_gain` divides by it), so 1..=0x7FF: 0 divides by zero, 0x800.. reads as negative
    ///   (0xFFFF, the erased value, as -1).
    fn usable(&self) -> bool {
        (0..2).all(|c| {
            (RANGE_MIN as usize..=RANGE_MAX as usize).all(|r| {
                let (lo, hi, g) = (self.dac_lo[c][r], self.dac_hi[c][r], self.gain[c][r]);
                lo <= OFFSET_DAC_MAX && hi <= OFFSET_DAC_MAX && lo != hi && (1..=0x7FF).contains(&g)
            })
        })
    }
}

/// Front-end register values as 16-bit words; the register rows take the low bits (`W_SLICES` in
/// regs.rs).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fe {
    pub coupling_code: [u8; 2],
    pub atten: [u8; 2],
    pub gain_code: [u8; 2],
    pub offset: [u16; 2],
    /// Per ADC group (A = CH1's, B = CH2's).
    pub gain: [u16; 2],
    pub adc_ofs: [u16; 2],
    pub clamp_hi: [u16; 2],
    pub clamp_lo: [u16; 2],
    pub gnd_pos: [u16; 2],
}

/// The channel whose settings drive both ADC groups (exactly one channel on), else None.
fn single(ch: &[Channel; 2]) -> Option<usize> {
    match (ch[0].on, ch[1].on) {
        (true, false) => Some(0),
        (false, true) => Some(1),
        _ => None,
    }
}

/// Precomputed clamp rows of both ADC groups (`Fe::clamp_rows`): 10-bit two's complement
/// thresholds, {over [15:8], under [7:0]}.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClampRows {
    pub over_thr: [u16; 2],
    pub under_thr: [u16; 2],
    pub clamp_vals: [u16; 2],
}

/// Sign-extend the low `bits` of `v` (the FPGA's view of a masked row).
fn sign_extend(v: u32, bits: u32) -> i32 {
    let sh = 32 - bits;
    ((v << sh) as i32) >> sh
}

/// Symmetric clamp pair: the smaller magnitude wins for both signs.
fn symmetric(hi: i32, lo: i32) -> (i32, i32) {
    if hi.abs() > lo.abs() { (-lo, lo) } else { (hi, -hi) }
}

/// Signed 16-bit wrap.
fn wrap_i16(v: i32) -> i32 {
    i32::from(v as i16)
}

/// Compute every front-end word from the settings.
#[cfg_attr(target_os = "none", optimize(size))] // flash-600: per setting change
pub fn front_end(cal: &Cal, ch: &[Channel; 2]) -> Fe {
    let range = |c: usize| ch[c].range.clamp(RANGE_MIN, RANGE_MAX) as usize;
    // The screen position: the zero marker row and the GND-coupling sample.
    let screen_pos = |c: usize| ch[c].pos.clamp(-POS_SPAN, POS_SPAN);
    // The position the analog side (offset DAC, ADC trim, clamps) works at: mirrored to -pos for an
    // inverted channel, so the negated gain brings 0 V back to code pos (the non-inverted sample at
    // -pos, negated about code 0).
    let pos = |c: usize| if ch[c].invert { -screen_pos(c) } else { screen_pos(c) };
    let solo = single(ch);
    let mut fe = Fe { clamp_hi: [0x7F; 2], clamp_lo: [(-0x7F_i32) as u16; 2], ..Fe::default() };
    for id in ChannelId::BOTH {
        let c = id.index();
        let r = range(c);
        fe.atten[c] = RANGE_BITS[r].atten;
        fe.gain_code[c] = RANGE_BITS[r].gain_code;
        let lo = i32::from(cal.dac_lo[c][r]);
        let span = cal.dac_span(id, r);
        // The nearest DAC code (half away from zero, a negative span too), not the cut-off one: at
        // +-POS_SPAN the division is exact and the centre term 0, so the end points lo / hi are
        // unchanged.
        let mid = 2 * (POS_SPAN - pos(c).abs()) * i32::from(cal.mid[c][range_slot(r)]);
        let step = crate::num::div_round(
            i64::from((pos(c) + POS_SPAN) * span + mid),
            i64::from(2 * POS_SPAN),
        ) as i32;
        // A centre term next to an end point at a limit of the PWM would leave its range
        fe.offset[c] = (step + lo).clamp(0, i32::from(OFFSET_DAC_MAX)) as u16;
        // Both groups follow the single active channel; otherwise each group its own channel.
        let src = solo.unwrap_or(c);
        fe.coupling_code[c] = ch[src].coupling.code();
        fe.gnd_pos[c] = screen_pos(src) as u16;
    }
    match solo {
        Some(s) if cal.halves[s] == HalfMatch::Probe => {
            fe.gain[s] = 0x400;
            fe.gain[1 - s] = (-0x400_i32) as u16;
        }
        Some(s) if cal.halves[s] == HalfMatch::Sum => {
            fe.gain[s] = 0x400;
            fe.gain[1 - s] = 0x400;
        }
        Some(s) if cal.halves[s] == HalfMatch::Skew => {
            fe.gain[s] = 0x400;
            fe.gain[1 - s] = (-HalfMatch::SKEW_WORD) as u16;
        }
        Some(s) if cal.halves[s] != HalfMatch::NotMeasured => {
            let (g, m) = (i32::from(cal.gain[s][range(s)]), cal.halves[s]);
            let other = (g * i32::from(m.gain()) + HalfMatch::ONE / 2) >> 14;
            fe.gain[s] = g as u16;
            fe.gain[1 - s] = other as u16;
            fe.adc_ofs[1 - s] = m.trim() as u16;
            // Symmetric clamps, the ADC trim inside them. Both groups end at the same code after
            // their gains (a clipped signal shows no zigzag): the group with the larger gain is
            // clamped earlier.
            let mag = 0x7F - i32::from(m.trim()).abs();
            let low = g.min(other);
            for c in 0..2 {
                let gain = i32::from(fe.gain[c]).max(1);
                let hi = (mag * low + gain / 2) / gain;
                fe.clamp_hi[c] = hi as u16;
                fe.clamp_lo[c] = (-hi) as u16;
            }
        }
        Some(s) => {
            let g = i32::from(cal.gain[s][range(s)]);
            let skew = i32::from(cal.gain_skew);
            fe.gain[s] = g as u16;
            fe.gain[1 - s] = (if s == 0 { g + skew } else { g - skew }) as u16;
            let (c0, c8) = (i32::from(cal.adc_ofs_lo), i32::from(cal.adc_ofs_hi));
            let t = wrap_i16(c0 + ((pos(s) + POS_SPAN).abs() * (c8 - c0) / 2) / POS_SPAN);
            let (hi, lo) = if s == 0 {
                fe.adc_ofs = [0, t as u16];
                (wrap_i16(0x7F - t).min(0x7F), wrap_i16(-0x7F - t).max(-0x7F))
            } else {
                fe.adc_ofs = [(-t) as u16, 0];
                (wrap_i16(t + 0x7F).min(0x7F), wrap_i16(t - 0x7F).max(-0x7F))
            };
            let (hi, lo) = symmetric(hi, lo);
            fe.clamp_hi = [hi as u16; 2];
            fe.clamp_lo = [lo as u16; 2];
        }
        None => {
            for c in 0..2 {
                fe.gain[c] =
                    if ch[c].coupling == Coupling::Gnd { 0x400 } else { cal.gain[c][range(c)] };
            }
        }
    }
    // An inverted channel's ADC group(s) get the negated gain (signed 12-bit row, gain_a / gain_b:
    // the calibrated |gain| < 0x800, so -gain fits); with one channel on both groups follow it.
    for g in 0..2 {
        if ch[solo.unwrap_or(g)].invert {
            fe.gain[g] = (fe.gain[g] as i16).wrapping_neg() as u16;
        }
    }
    fe
}

impl Fe {
    /// The code both ADC groups reach on either side: the smaller of clamp x gain / 1024, cut off
    /// (the clamps are symmetric; an inverted channel's gain is negative).
    #[inline(never)] // four callers: one copy
    pub fn top_code(&self) -> i16 {
        let top = |g: usize| {
            (i32::from(self.clamp_hi[g] as i16) * i32::from(self.gain[g] as i16)).abs() >> 10
        };
        top(0).min(top(1)).min(i32::from(i8::MAX)) as i16
    }

    /// Clean FE_CHn word (FrontEnd); bandwidth limit = the caller's setting.
    pub fn front_end_word(&self, ch: ChannelId, bw_limit: bool) -> FrontEnd {
        let c = ch.index();
        FrontEnd {
            coupling: self.coupling_code[c],
            atten: self.atten[c] == 1,
            bw_limit,
            gain: self.gain_code[c],
        }
    }

    /// Clamp rows of the FPGA: the clamp precomputed in the pad domain, per ADC group: over_thr =
    /// min(hi, 127) - ofs, under_thr = max(lo, -128) - ofs (signed 10), clamp_vals = {clip8(hi),
    /// clip8(lo)}. The FPGA takes pad > over_thr -> clip8(hi), pad < under_thr -> clip8(lo), else
    /// pad + ofs: the same value as the two-step clamp of the same Fe words (ofs = the 8-bit
    /// ADC_OFS row, hi/lo = the 9-bit CLAMP rows; host tests clamp_row_tests).
    pub fn clamp_rows(&self) -> ClampRows {
        let mut r = ClampRows::default();
        for g in 0..2 {
            let ofs = sign_extend(u32::from(self.adc_ofs[g]), 8);
            let (hi, lo) = (
                sign_extend(u32::from(self.clamp_hi[g]), 9),
                sign_extend(u32::from(self.clamp_lo[g]), 9),
            );
            r.over_thr[g] = ((hi.min(127) - ofs) as u16) & 0x3FF;
            r.under_thr[g] = ((lo.max(-128) - ofs) as u16) & 0x3FF;
            r.clamp_vals[g] =
                (u16::from(hi.clamp(-128, 127) as u8) << 8) | u16::from(lo.clamp(-128, 127) as u8);
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::gen::offset_line::OFS_LINE;
    use crate::test_record::{TABLE, device_table};
    use recorded::recorded;

    #[test]
    fn pos_zero_is_mid_dac_and_ends_hit_lo_hi() {
        let cal = Cal::parse(TABLE).unwrap();
        let mut ch =
            [Channel { on: true, coupling: Coupling::Dc, range: 10, pos: 0, invert: false }; 2];
        ch[1].on = false;
        let (lo, hi) = (i32::from(cal.dac_lo[0][10]), i32::from(cal.dac_hi[0][10]));
        assert_eq!(i32::from(front_end(&cal, &ch).offset[0]), lo + (hi - lo) / 2);
        ch[0].pos = -POS_SPAN;
        assert_eq!(i32::from(front_end(&cal, &ch).offset[0]), lo);
        ch[0].pos = POS_SPAN + 40; // clamped
        assert_eq!(i32::from(front_end(&cal, &ch).offset[0]), hi);
    }

    /// The offset word is the nearest DAC code of lo + (pos + POS_SPAN) * span / (2 POS_SPAN) (half
    /// away from zero, a negative span too). At +-POS_SPAN the division is exact: the words are lo
    /// / hi, the cut-off formula's, for every range and channel of the record; the inverted channel
    /// is the same word at the mirrored position. Returns how many positions are a half-way case
    /// and how many differ from the cut-off formula's code.
    fn check_offset_words(rec: &[u8]) -> (u32, u32) {
        let (mut halves, mut off_by_one) = (0, 0);
        {
            let cal = Cal::parse(rec).unwrap();
            for r in RANGE_MIN..=RANGE_MAX {
                for c in 0..2 {
                    let (lo, span) = (
                        i64::from(cal.dac_lo[c][r as usize]),
                        i64::from(cal.dac_span(ChannelId::BOTH[c], r as usize)),
                    );
                    let word = |pos: i32, invert: bool| {
                        let mut ch = [Channel {
                            on: false,
                            coupling: Coupling::Dc,
                            range: r,
                            pos: 0,
                            invert: false,
                        }; 2];
                        ch[c] = Channel { on: true, pos, invert, ..ch[c] };
                        i64::from(front_end(&cal, &ch).offset[c])
                    };
                    assert_eq!(word(-POS_SPAN, false), lo);
                    assert_eq!(word(POS_SPAN, false), lo + span);
                    for pos in -POS_SPAN..=POS_SPAN {
                        // reference: round half away from zero as (2n + sgn(n) d) / 2d truncated, d
                        // = 2 POS_SPAN
                        let (n, d) = (i64::from(pos + POS_SPAN) * span, 2 * i64::from(POS_SPAN));
                        let want =
                            i64::from(((2 * n + n.signum() * d) / (2 * d) + lo) as i16 as u16);
                        assert_eq!(word(pos, false), want, "r {r} c {c} pos {pos}");
                        assert_eq!(
                            word(pos, true),
                            word(-pos, false),
                            "inverted at pos = plain at -pos"
                        );
                        halves += u32::from(2 * n.abs() % (2 * d) == d);
                        off_by_one += u32::from(i64::from((n / d + lo) as i16 as u16) != want);
                    }
                }
            }
        }
        (halves, off_by_one)
    }

    /// The made-up record has only even spans: CH1 range 10 gets its upper end moved by one code,
    /// an odd span, so that the half-way case occurs.
    #[test]
    fn offset_word_is_the_nearest_dac_code() {
        let mut rec = TABLE.to_vec();
        let at = OFS_DAC_HI + 2 * 10;
        let hi = u16::from_le_bytes([rec[at], rec[at + 1]]);
        rec[at..at + 2].copy_from_slice(&(hi + 1).to_le_bytes());
        let (halves, off_by_one) = check_offset_words(&rec);
        assert!(
            halves > 0 && off_by_one > 0,
            "halves {halves} off_by_one {off_by_one}: the test sees the rounding"
        );
    }

    /// The same on the instrument's record.
    #[recorded("testdata/TABLE.BIN")]
    #[test]
    fn offset_word_is_the_nearest_dac_code_on_the_instruments_record() {
        let (halves, off_by_one) = check_offset_words(&device_table());
        assert!(
            halves > 0 && off_by_one > 0,
            "halves {halves} off_by_one {off_by_one}: the test sees the rounding"
        );
    }

    /// Position 0 with an odd span: the nearest code (the half-way case rounds away from zero, so
    /// up for a rising span and down for a falling one), not the lower / higher neighbour a
    /// cut-off division gives.
    #[test]
    fn pos_zero_with_an_odd_span_gives_the_nearest_code() {
        let mut cal = Cal::parse(TABLE).unwrap();
        let on = Channel { on: true, coupling: Coupling::Dc, range: 10, pos: 0, invert: false };
        let ch = [on, Channel { on: false, ..on }];
        // 75 * 201 / 150 = 100.5 -> 101 (cut-off: 100)
        (cal.dac_lo[0][10], cal.dac_hi[0][10]) = (1000, 1201);
        assert_eq!(front_end(&cal, &ch).offset[0], 1101);
        // span 203: 101.5 -> 102 (cut-off 101)
        cal.dac_hi[0][10] = 1203;
        assert_eq!(front_end(&cal, &ch).offset[0], 1102);
        // falling span -201: -100.5 -> -101 (cut-off: -100)
        (cal.dac_lo[0][10], cal.dac_hi[0][10]) = (1300, 1099);
        assert_eq!(front_end(&cal, &ch).offset[0], 1199);
        // span 3: 1.5 -> 2 (cut-off 1)
        (cal.dac_lo[0][10], cal.dac_hi[0][10]) = (0, 3);
        assert_eq!(front_end(&cal, &ch).offset[0], 2);
        // span 4: pos -30 gives 45 * 4 / 150 = 1.2 -> 1, pos -20 gives 1.47 -> 1, pos -16 gives
        // 1.57 -> 2 (cut-off 1)
        cal.dac_hi[0][10] = 4;
        let at = |pos| front_end(&cal, &[Channel { pos, ..ch[0] }, ch[1]]).offset[0];
        assert_eq!((at(-30), at(-20), at(-16), at(0)), (1, 1, 2, 2));
    }

    /// The centre term cannot take the offset word out of the PWM's range: next to an end point at
    /// 0 or at the largest count the word stays at that limit.
    #[test]
    fn offset_word_stays_inside_the_pwm_range() {
        let mut cal = Cal::parse(TABLE).unwrap();
        let on = Channel { on: true, coupling: Coupling::Dc, range: 10, pos: 0, invert: false };
        let slot = range_slot(10);
        for (lo, hi, mid) in [(0, 200, i8::MIN), (OFFSET_DAC_MAX, OFFSET_DAC_MAX - 200, i8::MAX)] {
            (cal.dac_lo[0][10], cal.dac_hi[0][10], cal.mid[0][slot]) = (lo, hi, mid);
            for pos in -POS_SPAN..=POS_SPAN {
                let word = front_end(&cal, &[Channel { pos, ..on }, on]).offset[0];
                assert!(word <= OFFSET_DAC_MAX, "ends {lo} {hi} centre {mid} pos {pos}: {word}");
            }
            let at = |pos| front_end(&cal, &[Channel { pos, ..on }, on]).offset[0];
            assert_eq!((at(-POS_SPAN), at(0), at(POS_SPAN)), (lo, lo, hi), "held at the limit");
        }
    }

    /// A damaged record that `usable` lets pass can end the samples next to code 0: the level of an
    /// AC trigger is held there and the acquisition starts.
    #[test]
    fn a_record_with_a_wrong_gain_still_places_an_ac_trigger_level() {
        use crate::setup::Setup;
        let mut s = Setup { trig_ac: true, trig_level_px: 20, ..Setup::default() };
        s.ch[1].on = false;
        let gain_at = OFS_GAIN + 2 * s.ch[0].range as usize;
        let gain = u16::from_le_bytes([TABLE[gain_at], TABLE[gain_at + 1]]);
        for (what, at, word) in
            [("gain word 32", gain_at, 32), ("skew takes all gain", OFS_SKEW, gain.wrapping_neg())]
        {
            let mut rec = TABLE.to_vec();
            rec[at..at + 2].copy_from_slice(&word.to_le_bytes());
            let cal = Cal::parse_shifted(&rec, 0, GainCell::Factor).expect(what);
            let top = front_end(&cal, &s.ch).top_code();
            assert!(top < crate::acq::MEAN_DEAD_BAND, "{what}: samples end at {top}");
            assert_eq!(s.trig().levels_within(ChannelId::Ch1, top, 5), [-5, -5], "{what}");
        }
    }

    /// The instrument's two copies of its record agree.
    #[recorded("../../work/testdata/calib_master.bin", "testdata/TABLE.BIN")]
    #[test]
    fn master_record_gives_the_same_cal() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../work/testdata/calib_master.bin");
        let master = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
        // calib_master.bin starts with a status record; the master follows at +0x800.
        let rec = &master[0x800..0x800 + MASTER_LEN];
        let cut = &rec[..OFS_SKEW + 1 - MASTER_SHIFT]; // within the skew word
        assert_eq!(Cal::parse_master(rec, GainCell::Factor), Cal::parse(&device_table()));
        assert_eq!(Cal::parse_master(cut, GainCell::Factor), None);
    }

    #[test]
    fn master_part_of_the_made_up_record_gives_the_same_cal() {
        let rec = &TABLE[MASTER_SHIFT..MASTER_SHIFT + MASTER_LEN];
        let cut = &rec[..OFS_SKEW + 1 - MASTER_SHIFT]; // within the skew word
        assert!(Cal::parse(TABLE).is_some());
        assert_eq!(Cal::parse_master(rec, GainCell::Factor), Cal::parse(TABLE));
        assert_eq!(Cal::parse_master(cut, GainCell::Factor), None);
    }

    /// An erased or damaged record is refused, by `parse` and by `parse_master`: the good records
    /// parse, each bad one gives None. The made-up record is the good one.
    #[test]
    fn damaged_record_is_refused() {
        let parse = |t: &[u8]| Cal::parse_shifted(t, 0, GainCell::Factor);
        let master = |t: &[u8]| {
            let rec = &t[MASTER_SHIFT..MASTER_SHIFT + MASTER_LEN];
            Cal::parse_shifted(rec, MASTER_SHIFT, GainCell::Factor)
        };
        let set = |t: &mut [u8], at: usize, v: u16| t[at..at + 2].copy_from_slice(&v.to_le_bytes());
        let (r10, r4, r13) = (2 * 10, 2 * 4, 2 * 13);
        let mut bad: Vec<(&str, Vec<u8>)> =
            vec![("all 0xFF", vec![0xFF; TABLE.len()]), ("all 0x00", vec![0; TABLE.len()])];
        for (what, ofs, v) in [
            ("gain 0xFFFF", OFS_GAIN + r10, 0xFFFF),
            ("gain 0", OFS_GAIN + 32 + r4, 0),
            ("gain negative as i16", OFS_GAIN + r13, 0x8000),
            ("gain above the 12-bit row", OFS_GAIN + r10, 0x0C00),
            ("dac_lo above the PWM period", OFS_DAC_LO + r10, OFFSET_DAC_MAX + 1),
            ("dac_hi 0xFFFF", OFS_DAC_HI + 32 + r13, 0xFFFF),
            ("dac ends equal (span 0)", OFS_DAC_HI + r4, 0),
        ] {
            let mut t = TABLE.to_vec();
            if what.starts_with("dac ends") {
                let lo = u16::from_le_bytes([t[OFS_DAC_LO + r4], t[OFS_DAC_LO + r4 + 1]]);
                set(&mut t, OFS_DAC_HI + r4, lo);
            } else {
                set(&mut t, ofs, v);
            }
            bad.push((what, t));
        }
        for (what, ofs, v) in [
            ("gen offset code erased", OFS_LINE + 4, -1i32),
            ("gen offset code above the PWM period", OFS_LINE + 12, 12500),
        ] {
            let mut t = TABLE.to_vec();
            t[ofs..ofs + 4].copy_from_slice(&v.to_le_bytes());
            bad.push((what, t));
        }
        for (what, t) in &bad {
            assert_eq!(parse(t), None, "parse: {what}");
            assert_eq!(master(t), None, "parse_master: {what}");
        }
        // the limits themselves still parse (the word's own range, not a unit's data)
        let mut t = TABLE.to_vec();
        set(&mut t, OFS_GAIN + r10, 0x7FF);
        set(&mut t, OFS_GAIN + 32 + r4, 1);
        set(&mut t, OFS_DAC_LO + r10, OFFSET_DAC_MAX);
        set(&mut t, OFS_DAC_HI + r10, 0);
        assert!(parse(&t).is_some() && master(&t).is_some());
        assert!(parse(TABLE).is_some() && master(TABLE).is_some());
    }

    /// The board whose gain cells are trims of the ADC (0 to 127): 3 V at 1 V/div read 3 V, on both
    /// channels, alone and together. Read as factors, the same cells would show less than 0.4 V.
    /// ADC offset cells narrow no clamp: a signal of the full screen height is not cut.
    /// On the HDS307S the cells of a record stay the factors.
    #[test]
    fn a_record_with_adc_trims_shows_the_right_volts() {
        let mut rec = TABLE.to_vec();
        for (cell, n) in
            rec[OFS_GAIN..OFS_GAIN + 64].as_chunks_mut::<2>().0.iter_mut().zip(16usize..)
        {
            let trim = 8 * ((n - usize::from(RANGE_MIN)) % 16) as u16;
            *cell = trim.to_le_bytes();
        }
        for (cell, word) in [(OFS_SKEW, 5i16), (OFS_ADC_LO, -30), (OFS_ADC_HI, 90)] {
            rec[cell..cell + 2].copy_from_slice(&word.to_le_bytes());
        }
        let range = VDIV_UV.iter().position(|&uv| uv == 1_000_000).unwrap() as u8;
        let trims = Cal::parse_shifted(&rec, 0, GainCell::AdcTrim).expect("cell 0 is a trim");
        let on = [[true, false], [false, true], [true, true]];
        let pos = [-POS_SPAN, 0, POS_SPAN];
        for (on, pos) in on.into_iter().flat_map(|on| pos.map(|pos| (on, pos))) {
            let ch = on.map(|on| Channel { on, coupling: Coupling::Dc, range, pos, invert: false });
            let fe = front_end(&trims, &ch);
            for (c, gain) in fe.gain.into_iter().enumerate() {
                let shown_px = 3 * PX_PER_DIV * i32::from(gain as i16) / 1024;
                let shown_uv = shown_px * vdiv_uv(range) as i32 / PX_PER_DIV;
                assert_eq!(shown_uv, 3_000_000, "{on:?} group {c}");
            }
            assert_eq!(fe.adc_ofs, [0, 0], "{on:?} at {pos}");
            let clamps = [fe.clamp_hi, fe.clamp_lo].map(|c| c.map(|v| v as i16));
            assert_eq!(clamps, [[0x7F; 2], [-0x7F; 2]], "{on:?}");
        }
        // the cell of the lowest range is 0: no factor
        assert_eq!(Cal::parse_shifted(&rec, 0, GainCell::Factor), None);
        rec[OFS_GAIN..OFS_GAIN + 64].copy_from_slice(&TABLE[OFS_GAIN..OFS_GAIN + 64]);
        let factors = Cal::parse_shifted(&rec, 0, GainCell::Factor).unwrap();
        let cell = OFS_GAIN + 2 * usize::from(range);
        assert_eq!(factors.gain[0][usize::from(range)].to_le_bytes(), rec[cell..cell + 2]);
        assert_eq!((factors.gain_skew, factors.adc_ofs_lo, factors.adc_ofs_hi), (5, -30, 90));
    }

    #[recorded("testdata/TABLE.BIN")]
    #[test]
    fn instruments_record_is_accepted() {
        assert!(Cal::parse(&device_table()).is_some());
    }

    /// The band of the runt, slope and window triggers ends inside the codes a sample reaches with
    /// both channels on: the FPGA limits it to the clamp words, then multiplies by gain / 1024.
    #[recorded("testdata/TABLE.BIN")]
    #[test]
    fn a_sample_reaches_both_ends_of_the_trigger_band() {
        let cal = Cal::parse(&device_table()).unwrap();
        for range in RANGE_MIN..=RANGE_MAX {
            let coupling = Coupling::Dc;
            let ch = [Channel { on: true, coupling, range, pos: 0, invert: false }; 2];
            let fe = front_end(&cal, &ch);
            for c in 0..2 {
                let code = |clamp: u16| (i32::from(clamp as i16) * i32::from(fe.gain[c])) >> 10;
                let end = i32::from(crate::acq::BAND_END);
                assert!(code(fe.clamp_hi[c]) >= end, "range {range} ch {c}: top");
                assert!(code(fe.clamp_lo[c]) <= -end, "range {range} ch {c}: bottom");
            }
        }
    }

    #[test]
    fn vdiv_and_range_bits() {
        assert_eq!([RANGE_MIN, RANGE_MAX].map(|r| range_slot(r.into())), [0, RANGES - 1]);
        assert!(
            [0, RANGE_MIN - 1, RANGE_MAX + 1].iter().all(|&r| range_slot(r.into()) >= RANGES),
            "an index that is no range reaches no slot"
        );
        assert_eq!(VDIV_UV[RANGE_MIN as usize], 10_000);
        assert_eq!(VDIV_UV[10], 1_000_000);
        assert_eq!(VDIV_UV[RANGE_MAX as usize], 10_000_000);
        assert_eq!(RANGE_BITS[10], rb(1, 0));
        assert_eq!(
            (RANGE_MIN..=RANGE_MAX).filter(|&r| RANGE_BITS[r as usize].atten == 1).count(),
            5
        );
    }

    /// The measured match of the other ADC group replaces the record's skew and trims (CH1 solo:
    /// group B, CH2 solo: group A), computed by hand: gain 768 x 16089 / 16384 = 754.2, 640 x 16679
    /// / 16384 = 651.5; clamps 127 - |trim| at the group with the smaller gain, the other group
    /// (127 - |trim|) x small / large.
    #[test]
    fn measured_halves_replace_the_record_words() {
        let mut cal = Cal::parse(TABLE).unwrap();
        (cal.adc_ofs_lo, cal.adc_ofs_hi, cal.gain_skew) = (-3, 9, 5);
        (cal.gain[0][10], cal.gain[1][10]) = (768, 640);
        cal.halves = [HalfMatch::from_stored([16089, 2]), HalfMatch::from_stored([16679, -3])];
        let w = |v: [i16; 2]| [v[0] as u16, v[1] as u16];
        for pos in [-75, 0, 75] {
            for invert in [false, true] {
                let sign = if invert { -1 } else { 1 };
                let ch = |c: usize| Channel {
                    on: true,
                    coupling: Coupling::Dc,
                    range: 10,
                    pos: if c == 0 { pos } else { -pos },
                    invert,
                };
                let off = |c: usize| Channel { on: false, ..ch(c) };
                let fe = front_end(&cal, &[ch(0), off(1)]);
                assert_eq!(
                    (fe.gain, fe.adc_ofs),
                    (w([768 * sign, 754 * sign]), w([0, 2])),
                    "CH1 {pos} {invert}"
                );
                assert_eq!(
                    (fe.clamp_hi, fe.clamp_lo),
                    (w([123, 125]), w([-123, -125])),
                    "CH1 {pos} {invert}"
                );
                let fe = front_end(&cal, &[off(0), ch(1)]);
                assert_eq!(
                    (fe.gain, fe.adc_ofs),
                    (w([652 * sign, 640 * sign]), w([-3, 0])),
                    "CH2 {pos} {invert}"
                );
                assert_eq!(
                    (fe.clamp_hi, fe.clamp_lo),
                    (w([122, 124]), w([-122, -124])),
                    "CH2 {pos} {invert}"
                );
            }
        }
        // Two channels on: each group its own channel, the match is not used.
        let both = [0, 1].map(|_| Channel {
            on: true,
            coupling: Coupling::Dc,
            range: 10,
            pos: 20,
            invert: false,
        });
        let plain = Cal { halves: [HalfMatch::NotMeasured; 2], ..cal.clone() };
        assert_eq!(front_end(&cal, &both), front_end(&plain, &both));
    }

    /// The stored gain / trim pair is the form of every match: the three Self-cal settings and the
    /// not-measured one keep
    /// their words, a measured pair (also one with a zero gain or a sentinel gain and a trim) comes
    /// back as it went in.
    #[test]
    fn half_match_stored_form_round_trips() {
        for (m, words) in [
            (HalfMatch::NotMeasured, [0, 0]),
            (HalfMatch::measured(16089, -3), [16089, -3]),
            (HalfMatch::measured(0, 4), [0, 4]),
            (HalfMatch::measured(i16::MIN, 1), [i16::MIN, 1]),
        ] {
            assert_eq!((m.stored(), HalfMatch::from_stored(words)), (words, m));
            assert_eq!((m.gain(), m.trim()), (words[0], words[1]));
        }
    }

    /// A damaged record never starts the scope with a setting only Self-cal measures with.
    #[test]
    fn a_stored_self_cal_setting_reads_as_not_measured() {
        for m in [HalfMatch::Probe, HalfMatch::Sum, HalfMatch::Skew] {
            assert_eq!(HalfMatch::from_stored(m.stored()), HalfMatch::NotMeasured, "{m:?}");
        }
    }

    /// The enum view of the stored words: the not-measured and the three Self-cal words, else the
    /// measured pair.
    #[test]
    fn half_match_enum_view() {
        use super::HalfKind::{Measured, NotMeasured, Probe, Skew, Sum};
        for (words, kind) in [
            ([0, 0], NotMeasured),
            ([i16::MIN, 0], Probe),
            ([i16::MIN + 1, 0], Sum),
            ([i16::MIN + 2, 0], Skew),
            ([i16::MIN + 3, 0], Measured { gain: i16::MIN + 3, trim: 0 }),
            ([i16::MIN, 1], Measured { gain: i16::MIN, trim: 1 }),
            ([0, 4], Measured { gain: 0, trim: 4 }),
        ] {
            assert_eq!(HalfMatch::measured(words[0], words[1]).kind(), kind);
        }
        assert_eq!(format!("{:?}", HalfMatch::Sum), "Sum");
    }

    /// The sweep's sum words: both groups +1.0 (0x400), the probe words' other group -1.0,
    /// whichever channel is on alone.
    #[test]
    fn probe_and_sum_words() {
        let mut cal = Cal::parse(TABLE).unwrap();
        for (halves, other) in
            [(HalfMatch::Probe, -0x400_i32), (HalfMatch::Sum, 0x400), (HalfMatch::Skew, -922)]
        {
            cal.halves = [halves; 2];
            for s in 0..2 {
                let ch = |c: usize| Channel {
                    on: c == s,
                    coupling: Coupling::Dc,
                    range: 10,
                    pos: 10,
                    invert: false,
                };
                let fe = front_end(&cal, &[ch(0), ch(1)]);
                assert_eq!(
                    (fe.gain[s], fe.gain[1 - s]),
                    (0x400, other as u16),
                    "{halves:?} ch {s}"
                );
            }
        }
    }

    /// Rows for the arithmetic the sample record cannot exercise (it has adc_ofs_lo = adc_ofs_hi =
    /// 1 and skew 0), computed by hand from the rules below:
    /// - trim t = c0 + ((|pos + 75| x (c8 - c0)) / 2) / 75, truncating: c0 at pos -75, c8 at pos
    ///   +75, the midpoint at 0;
    /// - CH1 solo: adc_ofs = [0, t]; CH2 solo: adc_ofs = [-t, 0];
    /// - clamps: CH1 hi = 0x7F - t, lo = -0x7F - t; CH2 hi = t + 0x7F, lo = t - 0x7F (each held to
    ///   +-0x7F); then the pair is made symmetric about 0 by the smaller magnitude, here 127 - |t|;
    /// - gain: the solo channel's g on its own group, the other group g + skew (CH1 solo) or g -
    ///   skew (CH2 solo).
    ///
    /// c0 = -3, c8 = 9 (c8 - c0 = 12), skew = 5, CH1 g = 768, CH2 g = 640, both channels at range
    /// 10.
    #[test]
    #[expect(
        clippy::type_complexity,
        reason = "the tuple / closure type is the shape of one table row or callback, read once at this place; an alias used once only adds an indirection"
    )]
    fn trim_and_skew_arithmetic() {
        let mut cal = Cal::parse(TABLE).unwrap();
        cal.adc_ofs_lo = -3;
        cal.adc_ofs_hi = 9;
        cal.gain_skew = 5;
        cal.gain[0][10] = 768;
        cal.gain[1][10] = 640;
        // (solo channel, pos, adc_ofs [A, B], clamp magnitude, gain [A, B])
        let rows: [(usize, i32, [i16; 2], i16, [i16; 2]); 8] = [
            // CH1 solo: gain [768, 768 + 5]
            // |0| -> t = -3 = c0; hi 130 -> 127, lo -124 -> pair 124
            (0, -75, [0, -3], 124, [768, 773]),
            // 150 x 12 / 2 / 75 = 12 -> t = 9 = c8; hi 118, lo -136 -> -127 -> 118
            (0, 75, [0, 9], 118, [768, 773]),
            // 75 x 12 / 2 / 75 = 6 -> t = 3 = midpoint; hi 124, lo -130 -> -127 -> 124
            (0, 0, [0, 3], 124, [768, 773]),
            // 25 x 12 / 2 / 75 = 2 -> t = -1; hi 128 -> 127, lo -126 -> 126
            (0, -50, [0, -1], 126, [768, 773]),
            // 125 x 12 / 2 / 75 = 10 -> t = 7; hi 120, lo -134 -> -127 -> 120
            (0, 50, [0, 7], 120, [768, 773]),
            // CH2 solo: gain [640 - 5, 640]
            // t = -3 -> adc_ofs A = 3; hi 124, lo -130 -> -127 -> 124
            (1, -75, [3, 0], 124, [635, 640]),
            (1, 75, [-9, 0], 118, [635, 640]), // t = 9 -> A = -9; hi 136 -> 127, lo -118 -> 118
            (1, 0, [-3, 0], 124, [635, 640]),  // t = 3 -> A = -3; hi 130 -> 127, lo -124 -> 124
        ];
        for (solo, pos, adc_ofs, clamp, gain) in rows {
            let ch: [Channel; 2] = core::array::from_fn(|c| Channel {
                on: c == solo,
                coupling: Coupling::Dc,
                range: 10,
                pos: if c == solo { pos } else { 40 },
                invert: false,
            });
            let fe = front_end(&cal, &ch);
            let w = |v: [i16; 2]| [v[0] as u16, v[1] as u16];
            let msg = format!("solo CH{} pos {pos}", solo + 1);
            assert_eq!(fe.adc_ofs, w(adc_ofs), "adc_ofs {msg}");
            assert_eq!(fe.clamp_hi, [clamp as u16; 2], "clamp_hi {msg}");
            assert_eq!(fe.clamp_lo, [(-clamp) as u16; 2], "clamp_lo {msg}");
            assert_eq!(fe.gain, w(gain), "gain {msg}");
        }
    }

    #[recorded("testdata/TABLE.BIN")]
    #[test]
    fn gen_off_from_record() {
        // The recorded offset line: 8477 at -1 V, 5087 at 1 V, so 6782 (0x1A7E) at 0.
        gen_off(&device_table(), GenOff { band_word: 0x0A8C, band_ref: 0x1A7E }, 0x1A6F);
    }

    #[test]
    fn gen_off_from_made_up_record() {
        // Offset line -1 V = 8500, 1 V = 5100: 6800 at 0.
        gen_off(TABLE, GenOff { band_word: 0x0A8C, band_ref: 6800 }, 6785);
    }

    /// Generator on at 0 mV = generator off, also where the code of 0 mV falls on a half count and
    /// where the points of the line are not at -1 V and +1 V.
    #[test]
    fn gen_off_is_the_generators_code_at_0_mv() {
        for (line, code) in [
            ([-1000, 9000, 1000, 4000], 6500),
            ([-1000, 9000, 1000, 4001], 6500), // 9000 - 2499.5
            ([-1000, 8477, 1000, 5088], 6782), // 8477 - 1694.5
            ([-1000, 9000, 3000, 5000], 8000),
        ] {
            let mut r = TABLE.to_vec();
            for (k, v) in line.iter().enumerate() {
                r[OFS_LINE + 4 * k..][..4].copy_from_slice(&i32::to_le_bytes(*v));
            }
            let on = crate::gen::GenCal::parse(&r).unwrap().offset_code(0);
            assert_eq!((Cal::parse(&r).unwrap().gen_off.band_ref, on), (code, code), "{line:?}");
        }
    }

    /// `trimmed` = the code of `want` moved by -15.
    fn gen_off(table: &[u8], want: GenOff, trimmed: u16) {
        assert_eq!(Cal::parse(table).unwrap().gen_off, want);
        assert_eq!(
            Cal::parse_master(&table[MASTER_SHIFT..MASTER_SHIFT + MASTER_LEN], GainCell::Factor)
                .unwrap()
                .gen_off,
            want
        );
        let mut r = table.to_vec();
        // A model with "_LS" takes the band word from the record, any other one the default.
        r[OFS_BAND_WORD_1..OFS_BAND_WORD_1 + 2].copy_from_slice(&0x1234u16.to_le_bytes());
        assert_eq!(Cal::parse(&r).unwrap().gen_off.band_word, 0x0A8C);
        r[OFS_MODEL..OFS_MODEL + 32].fill(0);
        r[OFS_MODEL..OFS_MODEL + 11].copy_from_slice(b"HDS2102S_LS");
        assert_eq!(Cal::parse(&r).unwrap().gen_off.band_word, 0x1234);
        // Debug trim: signed counts, clamped to the 16-bit word.
        assert_eq!(want.trimmed(-15).band_ref, trimmed);
        assert_eq!(want.trimmed(-0x10000).band_ref, 0);
        assert_eq!(want.trimmed(0x10000).band_ref, 0xFFFF);
    }
}

#[cfg(test)]
mod clamp_row_tests {
    use super::*;

    /// Reference two-step clamp: pad + ofs clamped to [lo, hi], then to -128..127.
    fn two_step_clamp(pad: i32, ofs: i32, hi: i32, lo: i32) -> i32 {
        (pad + ofs).min(hi).max(lo).clamp(-128, 127)
    }

    /// FPGA clamp: two compares against the precomputed rows.
    fn clamp_of_pad(pad: i32, ofs: i32, r: &ClampRows, g: usize) -> i32 {
        let (over, under) =
            (sign_extend(u32::from(r.over_thr[g]), 10), sign_extend(u32::from(r.under_thr[g]), 10));
        if pad > over {
            i32::from((r.clamp_vals[g] >> 8) as u8 as i8)
        } else if pad < under {
            i32::from(r.clamp_vals[g] as u8 as i8)
        } else {
            i32::from(((pad + ofs) as u8) as i8)
        }
    }

    /// Every pad and ofs, hi/lo over the 9-bit row range edges + a stride (lo <= hi: the only fw
    /// values): v3 == two-step.
    #[test]
    fn v3_rows_match_two_step_clamp() {
        let mut lim: Vec<i32> =
            vec![-256, -255, -200, -129, -128, -127, -126, -1, 0, 1, 126, 127, 128, 129, 200, 255];
        lim.extend((-256..256).step_by(17));
        let mut n = 0u64;
        for ofs in -128..=127 {
            for &hi in &lim {
                for &lo in lim.iter().filter(|&&l| l <= hi) {
                    let fe = Fe {
                        adc_ofs: [ofs as u16, ofs as u16],
                        clamp_hi: [hi as u16, (hi as u16) & 0x1FF],
                        clamp_lo: [lo as u16, (lo as u16) & 0x1FF],
                        ..Fe::default()
                    };
                    let r = fe.clamp_rows();
                    for pad in -128..=127 {
                        let want = two_step_clamp(pad, ofs, hi, lo);
                        for g in 0..2 {
                            assert_eq!(
                                clamp_of_pad(pad, ofs, &r, g),
                                want,
                                "pad {pad} ofs {ofs} hi {hi} lo {lo} g {g}"
                            );
                        }
                        n += 1;
                    }
                }
            }
        }
        assert!(n > 10_000_000, "{n}");
    }

    /// The rows the fw computes for real channel settings fit their fields (10-bit thresholds, lo
    /// <= hi).
    #[test]
    fn v3_rows_of_compute_fit() {
        let fe = Fe {
            adc_ofs: [0x0F, 0xF1],
            clamp_hi: [0x70, 0x7F],
            clamp_lo: [0x190, 0x181],
            ..Fe::default()
        };
        let r = fe.clamp_rows();
        assert_eq!(r.over_thr, [0x70 - 0x0F, 0x7F + 0x0F]);
        assert_eq!(r.under_thr, [((-0x70 - 0x0F) as u16) & 0x3FF, ((-0x7F + 0x0F) as u16) & 0x3FF]);
        assert_eq!(r.clamp_vals, [0x7090, 0x7F81]);
    }
}

#[cfg(test)]
mod invert_tests {
    use super::*;

    use crate::test_record::TABLE;

    /// The FPGA sample path of ADC group `g` for one pad code, from the register rows the fw writes
    /// (fpgamap::fe::write_fe: masks below): offset + clamp, signed 12-bit gain x clamped,
    /// product / 1024 rounded to the nearest code (a half rounds up), saturation to 8 bits, GND
    /// coupling = the gnd_pos row.
    fn sample(fe: &Fe, g: usize, pad: i32) -> i32 {
        let thresholds = fe.clamp_rows();
        let ofs = sign_extend(u32::from(fe.adc_ofs[g]) & 0xFF, 8);
        let (over, under) = (
            sign_extend(u32::from(thresholds.over_thr[g]), 10),
            sign_extend(u32::from(thresholds.under_thr[g]), 10),
        );
        let clamped = if pad > over {
            i32::from((thresholds.clamp_vals[g] >> 8) as u8 as i8)
        } else if pad < under {
            i32::from(thresholds.clamp_vals[g] as u8 as i8)
        } else {
            i32::from((pad + ofs) as u8 as i8)
        };
        let product = clamped * sign_extend(u32::from(fe.gain[g]) & 0xFFF, 12);
        let saturated = ((product + 512) >> 10).clamp(-128, 127);
        if fe.coupling_code[g] == Coupling::Gnd.code() {
            sign_extend(u32::from(fe.gnd_pos[g]) & 0xFF, 8)
        } else {
            saturated
        }
    }

    /// For every range, position and channel combination (one channel on = both groups, both on =
    /// own group), the model output with Invert equals the non-inverted output of the mirrored
    /// position (same offset DAC, trim and clamp words: the same analog pad code for the same
    /// input) mirrored about the zero code within 1 code, for every pad code inside the clamp (and
    /// outside: the clamp values mirror too); the zero marker row (gnd_pos = pos) and the
    /// GND-coupling sample are unchanged.
    #[test]
    fn invert_mirrors_the_sample_about_zero() {
        let cal = Cal::parse(TABLE).unwrap();
        let (mut inside, mut checked) = (0u64, 0u64);
        for on in [[true, false], [false, true], [true, true]] {
            for inv in [[true, false], [false, true], [true, true]] {
                for range in RANGE_MIN..=RANGE_MAX {
                    for pos in -POS_SPAN..=POS_SPAN {
                        let ch = |c: usize, pos: i32, invert: bool| Channel {
                            on: on[c],
                            coupling: Coupling::Dc,
                            range,
                            pos,
                            invert,
                        };
                        let pos2 = -pos / 3;
                        let inverted = front_end(&cal, &[ch(0, pos, inv[0]), ch(1, pos2, inv[1])]);
                        let plain = front_end(&cal, &[ch(0, pos, false), ch(1, pos2, false)]);
                        let mirror_pos = |c: usize, p: i32| if inv[c] { -p } else { p };
                        let mirrored = front_end(
                            &cal,
                            &[ch(0, mirror_pos(0, pos), false), ch(1, mirror_pos(1, pos2), false)],
                        );
                        assert_eq!(inverted.offset, mirrored.offset);
                        assert_eq!(
                            (inverted.adc_ofs, inverted.clamp_hi, inverted.clamp_lo),
                            (mirrored.adc_ofs, mirrored.clamp_hi, mirrored.clamp_lo)
                        );
                        assert_eq!(inverted.gnd_pos, plain.gnd_pos, "zero marker row");
                        let thresholds = inverted.clamp_rows();
                        for g in 0..2 {
                            // the channel driving group g: the single one on, else its own
                            let src = match (on[0], on[1]) {
                                (true, false) => 0,
                                (false, true) => 1,
                                _ => g,
                            };
                            for pad in -128..=127 {
                                let (i, m) = (sample(&inverted, g, pad), sample(&mirrored, g, pad));
                                let want = if inv[src] { -m } else { m };
                                assert!(
                                    (i - want).abs() <= 1,
                                    "on {on:?} inv {inv:?} r {range} pos {pos} g {g} pad {pad}: {i} vs {want}"
                                );
                                let (over, under) = (
                                    sign_extend(u32::from(thresholds.over_thr[g]), 10),
                                    sign_extend(u32::from(thresholds.under_thr[g]), 10),
                                );
                                inside += u64::from((under..=over).contains(&pad));
                                checked += 1;
                            }
                        }
                    }
                }
            }
        }
        assert!(inside > checked / 2, "inside {inside} of {checked}");
        // GND coupling: the sample is the zero marker row with Invert too
        let ch = |invert| Channel { on: true, coupling: Coupling::Gnd, range: 10, pos: 30, invert };
        let (fi, fp) =
            (front_end(&cal, &[ch(true), ch(false)]), front_end(&cal, &[ch(false), ch(false)]));
        assert_eq!((sample(&fi, 0, 77), sample(&fp, 0, 77)), (30, 30));
    }

    /// The zero sits at code pos with Invert: the inverted output at the pad code where the
    /// mirrored non-inverted channel reads -pos (its 0 V point) is pos within 1 code; the gain row
    /// is the 12-bit two's complement negation.
    #[test]
    fn invert_keeps_the_zero_code_and_negates_the_gain_row() {
        let cal = Cal::parse(TABLE).unwrap();
        let mut zeros = 0;
        for pos in [-POS_SPAN, -40, 0, 25, POS_SPAN] {
            let ch = |pos, invert| {
                let off =
                    Channel { on: false, coupling: Coupling::Dc, range: 10, pos: 0, invert: false };
                [Channel { on: true, pos, invert, ..off }, off]
            };
            let (inverted, mirrored) =
                (front_end(&cal, &ch(pos, true)), front_end(&cal, &ch(-pos, false)));
            for g in 0..2 {
                assert_eq!(
                    sign_extend(u32::from(inverted.gain[g]) & 0xFFF, 12),
                    -i32::from(mirrored.gain[g] as i16)
                );
                if let Some(zero_pad) = (-128..=127).find(|&p| sample(&mirrored, g, p) == -pos) {
                    assert!((sample(&inverted, g, zero_pad) - pos).abs() <= 1, "pos {pos} g {g}");
                    zeros += 1;
                }
            }
        }
        assert!(zeros >= 6, "{zeros}");
    }
}

/// FE_CH1 / FE_CH2 word: all four quantities apply at once. Field layout = regmap_v3.FIELDS
/// (generated `regs::fe_ch`; the bit ranges below are that table's).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrontEnd {
    /// [1:0] input coupling: 1 = DC, 0 = AC, 2 = GND (`Coupling::code`).
    pub coupling: u8,
    /// [2] attenuator relay.
    pub atten: bool,
    /// [3] bandwidth limit.
    pub bw_limit: bool,
    /// [6:4] gain code.
    pub gain: u8,
}

impl FrontEnd {
    /// The packed word (generated packer `regs::fe_ch::pack`: each field masked to its width).
    pub const fn word(&self) -> u16 {
        regs::fe_ch::pack(
            self.coupling as u16,
            self.atten as u16,
            self.bw_limit as u16,
            self.gain as u16,
        )
    }
}
