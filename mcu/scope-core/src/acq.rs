//! Acquisition + trigger model: the user settings (timebase, memory depth, channels on, trigger)
//! -> interface v3 register values (docs/46) and their write order. Pure tables + arithmetic, host-tested.
//!
//! Sources (stock V8.8.2 app, disassembled; ../docs/10 'Timebase -> rate index'):
//! - rate index = row[depth][tb], rows 0x08047C00 (two channels on) / 0x08047C4C (one or none), HDS307S branch
//!   (no "_LS", model chars [4..5] != "10": HYPOTHESIS until the RAM model string is read on the device);
//! - rate floats 0x08047B50 (MSa/s); 0x08015F48: index 1 -> 4 samples/clock, index 2 -> 2, else 1 and
//!   div = trunc(125.0f / rate) (float); HDS307S rows never use index 0/1;
//! - s/div strings 0x080146BC.. ("1.0ns" .. "1000s"); tb 0 = "5.0ns": HYPOTHESIS from the rows (samples/div = 250 per 4K
//!   from tb 7 on, gaps only where 125 MHz / rate is no integer), checked on the device (screen s/div label);
//! - pre/post (0x080421DC, docs/17 'k32' table, emulated): pre = depth/2 + 15, post = depth/2 + 17 (centred trigger);
//! - trigger levels (0x08021468): rising hi = L, lo = L - 12; falling hi = L + 12, lo = L; only the source channel's pair.
//!
//! Deviations from stock (judged by visible impact vs the true signal, not bit equality):
//! - divider = the exact 125 MHz / nominal rate; stock's float truncation gives one less at rate indices 25..28
//!   (124999 for 1 kSa/s: -8 ppm timebase error, not visible) -> ours is exact;
//! - trigger thresholds saturate to the signed 8-bit range; stock wraps (L + 12 > 127 -> negative hi = wrong trigger).



/// Number of timebase steps (stock rows hold 38 bytes, the last three 0).
pub const TIMEBASES: usize = 35;

/// s/div labels as the stock UI prints them (stock strings, tb 0 = 5 ns: see the module note).
pub const TB_LABEL: [&str; TIMEBASES] = [
    "5.0ns", "10ns", "20ns", "50ns", "100ns", "200ns", "500ns", "1.0us", "2.0us", "5.0us", "10us", "20us", "50us",
    "100us", "200us", "500us", "1.0ms", "2.0ms", "5.0ms", "10ms", "20ms", "50ms", "100ms", "200ms", "500ms", "1.0s",
    "2.0s", "5.0s", "10s", "20s", "50s", "100s", "200s", "500s", "1000s",
];

/// Time per division of timebase `tb` in ns (1-2-5 sequence from 5 ns: 5, 10, 20, 50, ...).
pub const fn tb_ns(tb: usize) -> u64 {
    one_two_five(tb + 2, 1)
}

/// `unit` x the 1-2-5 sequence at index `i`: 1, 2, 5, 10, 20, 50, 100, ... (`tb_ns`, `trig_time_ns`).
pub const fn one_two_five(i: usize, unit: u64) -> u64 {
    let mut v = [1u64, 2, 5][i % 3] * unit;
    let mut e = i / 3;
    while e > 0 {
        v *= 10;
        e -= 1;
    }
    v
}

/// Stock rate-index rows [depth 4K, 8K], HDS307S branch.
const ROW_TWO_CH: [[u8; TIMEBASES]; 2] = [
    [3, 3, 3, 3, 3, 3, 3, 3, 3, 5, 7, 8, 10, 11, 12, 14, 15, 16, 18, 19, 20, 22, 23, 24, 26, 27, 28, 30, 31, 32, 34, 35, 36, 38, 39],
    [3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 5, 7, 8, 10, 11, 13, 14, 15, 17, 18, 19, 21, 22, 23, 25, 26, 27, 29, 30, 31, 33, 34, 35, 37, 38],
];

const ROW_ONE_CH: [[u8; TIMEBASES]; 2] = [
    [2, 2, 2, 2, 2, 2, 2, 2, 3, 5, 7, 8, 10, 11, 12, 14, 15, 16, 18, 19, 20, 22, 23, 24, 26, 27, 28, 30, 31, 32, 34, 35, 36, 38, 39],
    [2, 2, 2, 2, 2, 2, 2, 2, 2, 3, 5, 7, 8, 10, 11, 13, 14, 15, 17, 18, 19, 21, 22, 23, 25, 26, 27, 29, 30, 31, 33, 34, 35, 37, 38],
];

/// 125 MHz clocks per element for rate index 3..39 (exact 125 MHz / nominal rate); 0 = index not used on the HDS307S
/// (0/1: 1 GSa/s, 500 MSa/s need 8/4 samples per clock; 4, 6, 9: 100/50/10 MSa/s are no integer divider; 2 = interleave).
pub const RATE_DIV: [u32; 40] = [
    0, 0, 1, 1, 0, 2, 0, 5, 10, 0, 25, 50, 100, 125, 250, 500, 1_000, 1_250, 2_500, 5_000, 10_000, 12_500, 25_000,
    50_000, 100_000, 125_000, 250_000, 500_000, 1_000_000, 1_250_000, 2_500_000, 5_000_000, 10_000_000, 12_500_000,
    25_000_000, 50_000_000, 100_000_000, 125_000_000, 250_000_000, 500_000_000,
];

/// Rate index 2 = both ADCs on one channel (INTERLEAVE = 1, 250 MSa/s).
pub const RATE_INTERLEAVE: u8 = 2;

/// Stock trigger hysteresis in ADC codes.
pub const TRIG_HYST: i16 = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Depth {
    K4,
    K8,
    /// Shadow record depths 8192 / 16384 (../docs/30-take-plan §2 step 4: FFT test rows, test rows
    /// T1/T2); set by the console `SHADOW DEPTH`, and S16K also by menu_choices when Measure > FFT > Points is 16K (FFT16-VIEW; the held roll record has the 16K FFT, a running one none); K8's rate row (same sample rate, longer record).
    S8K,
    S16K,
    /// Record 32768 samples per channel (deep-depth review): the v3 recorder's deep mode (the whole store, 32768
    /// elements) in DUAL and PEAK; a SINGLE K32 record (32768 one-byte samples) fits one slot and is a slot record
    /// (`AcqRegs::deep`, recorder.py deep_next). Rate row derived (`fit_rate_index`).
    K32,
    /// Deep record 65536 samples, one channel only (deep-depth review): SINGLE at every timebase (INTERLEAVE = 1,
    /// packed SINGLE below 250 MSa/s, docs/32), depth word 0 (docs/46 0x1A: 0 in the sample domain = 65536,
    /// map_rev 3). Rate row derived (`fit_rate_index`, one channel). Offered only with exactly one channel on.
    K64,
}

impl Depth {
    /// Every depth (host tests iterate it).
    pub const ALL: [Depth; 6] = [Depth::K4, Depth::K8, Depth::S8K, Depth::S16K, Depth::K32, Depth::K64];

    /// Samples per channel in a record (stock depth table {4000, 8000}; shadow depths 8192 / 16384; deep 32768 / 65536).
    pub const fn samples(self) -> u32 {
        match self {
            Depth::K4 => 4000,
            Depth::K8 => 8000,
            Depth::S8K => 8192,
            Depth::S16K => 16384,
            Depth::K32 => 32768,
            Depth::K64 => 65536,
        }
    }

    /// The 16-bit depth register word (0x1A, docs/46): the samples; 65536 = 0 (sample domain, map_rev 3).
    pub const fn reg_word(self) -> u16 {
        match self {
            Depth::K64 => 0,
            d => d.samples() as u16,
        }
    }

    /// The record is SINGLE at every timebase (K64: one channel over the whole store).
    pub const fn always_single(self) -> bool {
        matches!(self, Depth::K64)
    }
}

// The depth register word holds every depth: the samples, or 0 for exactly 65536
// (a K64 record is SINGLE = sample domain, where the FPGA reads 0 as 65536).
const _: () = {
    let mut i = 0;
    while i < Depth::ALL.len() {
        let d = Depth::ALL[i];
        assert!(d.samples() <= 65536);
        assert!(d.reg_word() as u32 == d.samples() || (d.samples() == 65536 && d.reg_word() == 0 && d.always_single()));
        i += 1;
    }
};

/// Fastest usable rate index whose 12 screen divisions fit in `depth` samples (deep-depth review): RATE_DIV != 0,
/// index 2 (interleave, 250 MSa/s) only with one channel on; the slowest index when nothing fits. Applied to 4000 it
/// equals both stock K4 rows (test); K8 keeps its stock rows (the rule gives 7500 where stock shows 6000).
pub const fn fit_rate_index(depth: u32, tb: usize, one_ch: bool) -> u8 {
    let mut i = RATE_INTERLEAVE as usize;
    while i < RATE_DIV.len() {
        let div = RATE_DIV[i] as u64;
        if div != 0 && (one_ch || i != RATE_INTERLEAVE as usize) {
            let per_clk = if i == RATE_INTERLEAVE as usize { 2 } else { 1 };
            // samples on screen = 12 div x tb_ns x 0.125 GSa/s x per_clk / div <= depth
            if crate::window::DIVS as u64 * tb_ns(tb) * 125 * per_clk <= depth as u64 * div * 1000 {
                return i as u8;
            }
        }
        i += 1;
    }
    (RATE_DIV.len() - 1) as u8
}

/// Elements the recorder writes after the trigger element beyond post_len (fpga/hds307s/recorder.py:18 POST_ADD; the
/// record's last element = trigger element + post_elems + POST_ADD, recorder.py:328 end_next = trig.idx + post).
pub const POST_ADD: u32 = 7;

/// Acquisition settings as the user sets them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Acq {
    /// Timebase index 0..TIMEBASES-1 (clamped).
    pub tb: u8,
    pub depth: Depth,
    /// [CH1, CH2] on.
    pub ch_on: [bool; 2],
    /// Acquisition mode chosen (`Setup::mode`; XY / FFT view on give Sample, app::controls::apply_menu). The FPGA PEAK
    /// row is written only where `peak_active` holds (elsewhere a Peak record is a Sample one); HiRes writes the 0x23
    /// row's `hires_log2` = `AcqRegs::hires_log2` (k, derived from the interval at write time, never stored).
    pub mode: AcqMode,
    /// Pre/post split of the record in samples: pre_len = N/2 + 15 + split, post_len = N/2 + 17 -
    /// split (`regs`; pre_len + post_len = N + 32 always), so the trigger sample (`trig_sample`) moves by `split`.
    /// 0 = the centred record; set from the horizontal position beyond the window's pan range (pan first, split the
    /// rest: `Window::split_for`, `start::Setup::acq`); even in SINGLE / PEAK (one element = 2 samples); held within
    /// `split_bounds` by `regs`.
    pub split: i32,
    /// The user's Segments choice as log2 of the segment count (0 = off, 1..4 = 2..16 segments; values above 4
    /// act as 4); `start::Setup::acq` gives 0 in roll. The record's effective count is `AcqRegs::seg_log2` (`seg_log2_of`).
    pub seg_choice: u8,
    /// The acquisition low-pass k 0..=4 (0 = off; menu Low-pass, `Setup::lp`): row 0x23 `acq_lp` = `AcqRegs::lp`.
    pub lp: u8,
}

/// Register values of one acquisition setting (clean map).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AcqRegs {
    pub ch_enable: u16,
    pub sample_div: u32,
    pub interleave: bool,
    pub depth: u16,
    pub pre_len: u32,
    pub post_len: u32,
    /// Row 0x23: Peak = the PEAK bit (one (min, max) pair per channel and element, sample domain: `Acq::peak_active`;
    /// a Peak setting where it is inactive gives Sample); HiRes = bits 4:1 `hires_log2` (0 otherwise).
    pub mode: AcqMode,
    /// SEG_LOG2 row (0x1B): the effective segments, log2 (`seg_log2_of`; 0 = one record, no segments).
    pub seg_log2: u8,
    /// Row 0x23 bits 7:5 `acq_lp` = `Acq::lp` (0 = off); independent of the mode.
    pub lp: u8,
}

/// The Acquisition setting (menu Acquisition: Sample, Peak, HiRes; `start::Setup::mode`, `Acq::mode`, `AcqRegs::mode`):
/// one field, so Peak and HiRes never come together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AcqMode {
    Sample,
    Peak,
    HiRes,
}

impl AcqMode {
    /// Peak.
    pub const fn is_peak(self) -> bool {
        matches!(self, AcqMode::Peak)
    }
}

/// Largest HiRes k the 0x23 row holds (4-bit field `hires_log2`, docs/46).
pub const HIRES_LOG2_MAX: u8 = 15;

/// Largest segments setting (0x1B: values above 4 act as 4): 16 segments.
pub const SEG_LOG2_MAX: u8 = 4;

/// Bytes of the recorder store (two slots; segments split it into 2^n parts of `STORE_BYTES >> n`).
pub const STORE_BYTES: u32 = 2 * SLOT_BYTES;

///  (the one rule of the effective segment count): the segments setting a record of `regs` (its `seg_log2`
/// ignored) runs with for the user choice `choice` (log2, `Acq::seg_choice`): the largest n <= min(choice, 4) whose
/// segment (`STORE_BYTES >> n`, recorder.py: segment k at byte k x (65536 >> n)) holds the whole record
/// (`AcqRegs::record_bytes`); 0 for a deep record (`AcqRegs::deep`: one record over the whole store, the FPGA ignores
/// 0x1B there) and for choice 0. Roll is 0 by its choice (`start::Setup::acq`). Gives the review table (section 2):
/// 4K DUAL / PEAK 8, 4K SINGLE 16, 8K DUAL 4, 8K SINGLE 8, S8K SINGLE 8, S16K SINGLE 4, 32K SINGLE 2, deep and
/// 64K 1 (count = 1 << n). S8K / S16K / 32K run with depth = segment capacity (zero element margin, safe: the window
/// is then the whole ring); with segments on, S8K / S16K lose 81 samples at the right h-pos end (`split_max`: S8K
/// 4032 vs 4113, S16K 8128 vs 8209; item 2).
pub const fn seg_log2_of(regs: &AcqRegs, choice: u8) -> u8 {
    if regs.deep() {
        return 0;
    }
    let bytes = regs.record_bytes();
    let mut n = if choice > SEG_LOG2_MAX { SEG_LOG2_MAX } else { choice };
    while n > 0 && bytes > STORE_BYTES >> n {
        n -= 1;
    }
    n
}

/// Recorder arming margin in elements (fpga/hds307s/iface.py ARM_MARGIN) and the pre-trigger add (recorder.py
/// PRE_ADD): the recorder arms with >= pre elements + PRE_ADD + ARM_MARGIN in the ring (docs/34 pre-trigger row).
pub const ARM_MARGIN: u32 = 8;

pub const PRE_ADD: u32 = 16;

/// Bytes of one recorder slot (recorder.py slot_bytes: the 64 KB store / iface.SLOTS_MAX 2); a deep record has the
/// whole store (two slots).
pub const SLOT_BYTES: u32 = 32768;

/// PEAK elements per ring (recorder.py capacity, 4-byte elements): one slot = 8192, deep (the whole store) = 16384.
pub const PEAK_RING_SLOT: u32 = SLOT_BYTES / 4;

pub const PEAK_RING_DEEP: u32 = 2 * SLOT_BYTES / 4;

/// First roll (scan) timebase: 50 ms/div (tb 21; 12 divisions = 0.6 s per screen). OWN criterion (roll review
/// CHANGED): roll where one screen takes >= 0.5 s to fill (20 ms/div = 0.24 s stays triggered), AUTO only because
/// our recorder never arms in scan (recorder.py:326). HYPOTHESIS until the unit row judges it as the user would.
pub const ROLL_FROM_TB: u8 = 21;

/// Fixed part of a take's READY deadline: the take / re-window, the status poll cadence and the recorder's AUTO
/// trigger timeout margin (`Acq::ready_deadline_ms`).
pub const READY_BASE_MS: u32 = 3_000;

/// Longest READY deadline (`Acq::ready_deadline_ms`).
pub const READY_MAX_MS: u32 = 60_000;

impl Acq {
    /// Roll (scan) mode: AUTO sweep, XY off, timebase >= ROLL_FROM_TB. Normal / Single stay triggered at every timebase.
    pub fn roll(&self, sweep: Sweep, xy: bool) -> bool {
        sweep == Sweep::Auto && !xy && self.tb_index() >= ROLL_FROM_TB as usize
    }

    /// Samples per lane a roll record holds so far (`take_len` = TAKE_LEN, register 0x5A, from take ready): the LAST
    /// `roll_filled` samples of the record are written, the ones before are stale data of an earlier fill. domain x
    /// take_len (`sample_dom`: 2 samples per element for SINGLE and PEAK) capped at the depth; 0xFFFF saturates.
    pub fn roll_filled(&self, take_len: u16) -> u32 {
        let depth = self.depth.samples();
        (self.sample_dom() * take_len as u32).min(depth)
    }

    /// Time one record takes to fill (ms, depth / sample rate; ~13.1 div x timebase with the deep-depth F5 rate rule).
    pub fn record_ms(&self) -> u64 {
        self.depth.samples() as u64 * 1_000_000 / self.rate_milli_sps().max(1)
    }

    /// READY deadline (ms) of a read-out take of this acquisition, from the take to the record's READY: the fixed
    /// part (`READY_BASE_MS`) plus one record time, at most `READY_MAX_MS`. Roll takes READY at once (it reads the
    /// FILLING record); AUTO non-roll (up to 20 ms/div: record <= ~0.4 s) is within the base; Normal / Single wait for
    /// a trigger event and then for the rest of the record, which is up to one record at slow timebases. A wait longer
    /// than the cap is 'no record' (a trigger event may never come; the cap bounds a save / read-out that cannot be
    /// cancelled).
    pub fn ready_deadline_ms(&self) -> u32 {
        (READY_BASE_MS as u64 + self.record_ms()).min(READY_MAX_MS as u64) as u32
    }

    pub fn tb_index(&self) -> usize {
        (self.tb as usize).min(TIMEBASES - 1)
    }

    /// The record runs in the recorder's deep mode (`AcqRegs::deep`).
    pub fn deep(&self) -> bool {
        self.centred_regs().deep()
    }

    /// Segments of one record start (`seg_log2_of` of the user choice; 1 = segments off).
    pub fn segments(&self) -> u32 {
        self.centred_regs().segments()
    }

    /// Stock rate index: two channels on -> the two-channel row, else (one or none) the one-channel row.
    pub fn rate_index(&self) -> u8 {
        let two_ch = self.ch_on[0] && self.ch_on[1];
        let d = match self.depth {
            Depth::K4 => 0,
            Depth::K8 | Depth::S8K | Depth::S16K => 1,
            Depth::K32 => return fit_rate_index(Depth::K32.samples(), self.tb_index(), !two_ch),
            // one-channel depth (keep it so): the one-channel rule at every channel count
            Depth::K64 => return fit_rate_index(Depth::K64.samples(), self.tb_index(), true),
        };
        let rows = if two_ch { &ROW_TWO_CH } else { &ROW_ONE_CH };
        rows[d][self.tb_index()]
    }

    /// Sample rate per channel in mSa/s (exact: 0.25 Sa/s at the slowest step = 250).
    pub fn rate_milli_sps(&self) -> u64 {
        rate_milli_of(self.rate_index())
    }

    /// The FPGA PEAK row is on: Peak chosen, a DUAL record (no interleave), a sample divider >= 2
    /// (reload 2 x div - 1: one (min, max) pair per 2 x div clocks = the nominal rate per sample) and a ZIP display
    /// window (12 div x rate x tb >= 2 x COLS samples: the ZIP condition of `Window::of`, computed without
    /// trig_sample). Elsewhere (PASS / INTERP, SINGLE, 250 / 125 MSa/s) the record stays a Sample one: there a column
    /// holds at most one pair, so PEAK would show no more than Sample.
    #[inline]
    pub fn peak_active(&self) -> bool {
        self.mode.is_peak() && self.peak_fits_at(self.rate_index())
    }

    /// The PEAK conditions past the setting (`peak_active`) at the rate index `i` (= `rate_index`, derived once by the
    /// caller).
    // Cold (setting change / window write, a few calls per record): own section, out of the fast-flash hot patterns
    // (see fw/memory.x).
    #[inline(never)]
    fn peak_fits_at(&self, i: u8) -> bool {
        i != RATE_INTERLEAVE
            && !self.depth.always_single()
            && RATE_DIV[i as usize] >= 2
            && crate::window::zip_fits_rate(self, rate_milli_of(i))
    }

    /// Samples per record element in the readout (readout.py sample_dom): 2 for SINGLE (interleave) and PEAK (one
    /// (min, max) pair per channel), else 1.
    pub fn sample_dom(&self) -> u32 {
        self.centred_regs().sample_dom()
    }

    /// This setting with the centred record (split 0): the record today's pan range belongs to.
    pub fn centred(&self) -> Acq {
        Acq { split: 0, ..*self }
    }

    /// Allowed `split` (min, max) in samples, both even in SINGLE / PEAK. min: the trigger sample stays
    /// >= 0 (`trig_sample` of the centred record, negated). max: post_len >= 0 (the trigger sample <= depth - dom x
    /// (POST_ADD + 1)) and the arming need (pre_len / dom + PRE_ADD + ARM_MARGIN elements) below the ring capacity
    /// (`split_max`, the rule for every format).
    pub fn split_bounds(&self) -> (i32, i32) {
        split_bounds_of(self.depth.samples(), &self.centred_regs())
    }

    /// Record-relative sample (0x50 counts from the record start) of the trigger element's first sample on the v3
    /// FPGA: the readout's sample 0 = dom x end - depth (readout.py first, dom = `sample_dom`: 2
    /// samples per element in SINGLE and PEAK, else 1), end = the last element + 1 = trigger + post_len / dom + POST_ADD
    /// + 1 (recorder.py: post_elems = post_len halved in SINGLE / PEAK), so trigger = depth - dom x (post_len / dom +
    /// POST_ADD + 1): N/2 - 25 DUAL, N/2 - 32 SINGLE and PEAK (N/2 even; K64 32736). Resolution one element (SINGLE /
    /// PEAK: 2 samples).
    /// With `split` the trigger sample moves by the split (post_len = N/2 + 17 - split; i64: a
    /// post_len above the depth would wrap a u32 term, `split_bounds` keeps it >= 0).
    ///
    /// A SINGLE record (interleave, not PEAK) whose ring holds more samples than the depth (4K: slot ring
    /// 32768 samples; K64 fills its ring) places the window from the trigger sample itself, whichever pair sample
    /// carried it (the readout start carry-in is the trigger lane there), so the trigger sits one sample later than
    /// the lane-blind pair-aligned window: + 1 (4K 2016 -> 2017). Ring full (K64, or a segment ring no larger than the
    /// depth): the lane-blind window, no + 1. DUAL and PEAK are unchanged.
    #[inline(never)] // one body for the callers (decode list, SCPI, window): the derive chain is not copied into each
    pub fn trig_sample(&self) -> i32 {
        self.derive().trig_sample
    }

    /// The term of `trig_sample` (1 for a SINGLE record whose ring holds more samples than the depth, else 0).
    pub fn lane_shift(&self) -> i32 {
        lane_shift_of(self.depth.samples(), &self.centred_regs())
    }

    /// Register values; pre_len / post_len split by `split` (within `split_bounds`).
    pub fn regs(&self) -> AcqRegs {
        let r = self.centred_regs();
        split_regs(&r, self.split, split_bounds_of(self.depth.samples(), &r))
    }

    /// Every derived value of this setting from one rate index and one centred register set
    /// (each getter alone builds the centred set once; a caller needing several values takes this once).
    #[inline]
    pub fn derive(&self) -> AcqDerived {
        let rate_index = self.rate_index();
        let centred = self.centred_regs_at(rate_index);
        let n = self.depth.samples();
        let split_bounds = split_bounds_of(n, &centred);
        let regs = split_regs(&centred, self.split, split_bounds);
        let lane_shift = lane_shift_of(n, &centred);
        let trig_sample = trig_of(n, regs.sample_dom(), regs.post_len) + lane_shift;
        AcqDerived { rate_index, centred, split_bounds, regs, lane_shift, trig_sample }
    }

    /// Register values of the centred record (split 0): pre_len = N/2 + 15, post_len = N/2 + 17.
    fn centred_regs(&self) -> AcqRegs {
        self.centred_regs_at(self.rate_index())
    }

    /// `centred_regs` at the rate index `i` (= `rate_index`, derived once by the caller).
    fn centred_regs_at(&self, i: u8) -> AcqRegs {
        let n = self.depth.samples();
        let base = AcqRegs {
            ch_enable: self.ch_on[0] as u16 | (self.ch_on[1] as u16) << 1,
            sample_div: RATE_DIV[i as usize],
            interleave: i == RATE_INTERLEAVE || self.depth.always_single(),
            depth: self.depth.reg_word(),
            pre_len: n / 2 + 15,
            post_len: n / 2 + 17,
            mode: if self.mode.is_peak() && !self.peak_fits_at(i) { AcqMode::Sample } else { self.mode },
            seg_log2: 0,
            lp: self.lp,
        };
        AcqRegs { seg_log2: seg_log2_of(&base, self.seg_choice), ..base }
    }
}

/// The values `Acq::derive` gives: each field equals its `Acq` getter of the same name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AcqDerived {
    /// `Acq::rate_index`.
    pub rate_index: u8,
    /// Register values of the centred record (split 0).
    pub centred: AcqRegs,
    /// `Acq::split_bounds`.
    pub split_bounds: (i32, i32),
    /// `Acq::regs`.
    pub regs: AcqRegs,
    /// `Acq::lane_shift`.
    pub lane_shift: i32,
    /// `Acq::trig_sample`.
    pub trig_sample: i32,
}

impl AcqDerived {
    /// `Acq::rate_milli_sps`.
    pub fn rate_milli_sps(&self) -> u64 {
        rate_milli_of(self.rate_index)
    }

    /// `Acq::sample_dom`.
    pub fn sample_dom(&self) -> u32 {
        self.centred.sample_dom()
    }

    /// `Acq::deep`.
    pub fn deep(&self) -> bool {
        self.centred.deep()
    }

    /// `Acq::segments`.
    pub fn segments(&self) -> u32 {
        self.centred.segments()
    }

    /// `Acq::peak_active`.
    pub fn peak_active(&self) -> bool {
        self.centred.mode.is_peak()
    }
}

/// Sample rate per channel in mSa/s of the rate index `i` (`Acq::rate_milli_sps`).
fn rate_milli_of(i: u8) -> u64 {
    let per_clk = if i == RATE_INTERLEAVE { 2 } else { 1 };
    125_000_000_000 * per_clk / RATE_DIV[i as usize] as u64
}

/// `Acq::split_bounds` of an N-sample record with the centred registers `r`.
fn split_bounds_of(n: u32, r: &AcqRegs) -> (i32, i32) {
    let dom = r.sample_dom();
    let min = -trig_of(n, dom, r.post_len);
    (min + (min & (dom as i32 - 1)), split_max(n, dom, r.ring_elems()) as i32)
}

/// `Acq::regs`: the centred registers `r` with pre_len / post_len split by `split` clamped to `bounds`.
fn split_regs(r: &AcqRegs, split: i32, (min, max): (i32, i32)) -> AcqRegs {
    let e = split.clamp(min, max) as i64;
    AcqRegs { pre_len: (r.pre_len as i64 + e) as u32, post_len: (r.post_len as i64 - e) as u32, ..*r }
}

/// `Acq::lane_shift` of an N-sample record with the centred registers `r`.
fn lane_shift_of(n: u32, r: &AcqRegs) -> i32 {
    (r.interleave && !r.mode.is_peak() && 2 * r.ring_elems() > n) as i32
}

/// Trigger sample of an N-sample record (`Acq::trig_sample`): N - dom x (post_len / dom + POST_ADD + 1), in i64.
fn trig_of(n: u32, dom: u32, post_len: u32) -> i32 {
    let dom = dom as i64;
    (n as i64 - dom * (post_len as i64 / dom + POST_ADD as i64 + 1)) as i32
}

/// Largest `Acq::split` of an N-sample record with `dom` samples per element and a ring of
/// `ring_elems` elements (`AcqRegs::ring_elems`): post_len = N/2 + 17 - split >= 0, and the arming need pre_len / dom +
/// PRE_ADD + ARM_MARGIN (pre_len = N/2 + 15 + split) below the ring capacity (recorder.py need_next; the recorder would
/// arm on the wrapped ring otherwise). Even for dom 2.
pub const fn split_max(n: u32, dom: u32, ring_elems: u32) -> u32 {
    let post = n / 2 + 17;
    let pre_most = dom * (ring_elems - PRE_ADD - ARM_MARGIN - 1) + dom - 1; // largest pre_len with need < capacity
    let arm = pre_most - (n / 2 + 15);
    let m = if post < arm { post } else { arm };
    m - m % dom
}

// Every depth PEAK can reach (all but K64, always SINGLE) fits the PEAK ring: samples / 2 pairs <=
// 16384, and the arming need (pre_len / 2 + PRE_ADD + ARM_MARGIN elements) stays below the ring capacity for the
// largest pre_len (N/2 + 15 + split_max, the trigger moved right to the end of the range); the capacity follows
// from `AcqRegs::deep` of the PEAK record's words (the whole store when deep, else one slot). The split keeps pre_len +
// post_len = N + 32, post_len >= 0.
const _: () = {
    let mut i = 0;
    while i < Depth::ALL.len() {
        let d = Depth::ALL[i];
        if !d.always_single() {
            let n = d.samples();
            let peak = AcqRegs { ch_enable: 3, sample_div: 2, interleave: false, depth: d.reg_word(), pre_len: n / 2 + 15,
                                 post_len: n / 2 + 17, mode: AcqMode::Peak, seg_log2: 0, lp: 0 };
            let cap = if peak.deep() { PEAK_RING_DEEP } else { PEAK_RING_SLOT };
            assert!(peak.ring_elems() == cap);
            assert!(n / 2 <= PEAK_RING_DEEP && n / 2 <= cap);
            let e = split_max(n, 2, cap);
            assert!(e % 2 == 0 && e <= n / 2 + 17);
            assert!((n / 2 + 15 + e) / 2 + PRE_ADD + ARM_MARGIN < cap);
        }
        i += 1;
    }
};

impl AcqRegs {
    /// Samples per record element (`Acq::sample_dom`).
    pub fn sample_dom(&self) -> u32 {
        if self.interleave || self.mode.is_peak() { 2 } else { 1 }
    }

    /// The recorder runs this record in deep mode, one record over the whole store (no second slot to keep the last
    /// finished record while the next one fills): the mirror of recorder.py `deep_next` = the record does not fit one
    /// slot (`SLOT_BYTES`). The depth word counts DUAL elements of 2 bytes (a slot holds 16384), SINGLE samples of 1
    /// byte (32768) or PEAK samples, 2 per 4-byte element (16384); deep = the word above that (an exact fit is a slot
    /// record), or the word 0 (= 65536 samples) in the sample domain (INTERLEAVE or PEAK; PEAK decides first, as the
    /// recorder's Mux). The slots build (iface.SLOTS_MAX = 2) switches to deep mode on this term; start::stop keeps the
    /// finish-the-record order for it (RULES).
    pub const fn deep(&self) -> bool {
        // depth word 0 = 65536 only in the sample domain (a DUAL record never has word 0: K64 is always SINGLE)
        self.record_bytes() > SLOT_BYTES
    }

    /// Ring capacity of this record in elements (recorder.py: one slot, the whole store when `deep`, or one segment of
    /// `STORE_BYTES >> seg_log2` bytes with segments on; an element = 2 bytes in DUAL / SINGLE, 4 in PEAK).
    pub const fn ring_elems(&self) -> u32 {
        let bytes = if self.deep() {
            STORE_BYTES
        } else if self.seg_log2 > 1 {
            STORE_BYTES >> self.seg_log2
        } else {
            SLOT_BYTES
        };
        bytes / if self.mode.is_peak() { 4 } else { 2 }
    }

    /// Store bytes of the whole record: DUAL elements of 2 bytes, SINGLE samples of 1 byte, PEAK samples of 2
    /// bytes (a 4-byte element holds 2); the depth word 0 = 65536 samples in the sample domain (`deep`).
    pub const fn record_bytes(&self) -> u32 {
        let words = if self.depth == 0 { 65536 } else { self.depth as u32 };
        words * if self.interleave && !self.mode.is_peak() { 1 } else { 2 }
    }

    /// Segments of one record start (2^seg_log2; 1 = off).
    pub const fn segments(&self) -> u32 {
        1 << self.seg_log2
    }

    /// The record fills segments: it ends by itself after the last one, as a Single (`start::stops_by_itself`).
    pub const fn segmented(&self) -> bool {
        self.seg_log2 > 0
    }

    /// Interface v3 row SAMPLE_RELOAD (docs/46 §4): the interval - 1 the FPGA reloads,
    /// 2 x div - 1 for dual PEAK (peak and not interleaved), else max(div, 1) - 1. Same interval as the earlier FPGA built
    /// from SAMPLE_DIV (reload_next in the earlier fpga/hds307s/frontend.py; host test k3_reload_matches_v2).
    pub fn v3_sample_reload(&self) -> u32 {
        let base = self.sample_div.max(1);
        if self.mode.is_peak() && !self.interleave { 2 * base - 1 } else { base - 1 }
    }

    /// K of the 0x23 row's `hires_log2` field = min(floor(log2(interval in clocks)), `HIRES_LOG2_MAX`) in HiRes,
    /// else 0; so 2^k <= interval always (the FPGA averages 2^k samples per output sample, never more than the clocks
    /// between two outputs). The interval = `v3_sample_reload` + 1.
    pub fn hires_log2(&self) -> u8 {
        if !matches!(self.mode, AcqMode::HiRes) {
            return 0;
        }
        (31 - (self.v3_sample_reload() + 1).leading_zeros()).min(HIRES_LOG2_MAX as u32) as u8
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Slope {
    Rising,
    Falling,
}

/// Edge trigger settings as the user sets them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trig {
    /// 0 = CH1, 1 = CH2.
    pub source: u8,
    pub slope: Slope,
    pub sweep: Sweep,
    /// Level relative to the running mean (TRIG_LEVEL_MODE 1) instead of absolute.
    pub relative: bool,
    /// Level in signed ADC codes (absolute, or the offset from the running mean when `relative`).
    pub level: i16,
    /// Trigger type, condition, time, band and holdoff (default: edge, as before).
    pub qual: TrigQual,
}

/// Trigger type (FPGA row 0x3F bits [2:0], fpga/hds307s/trigger.py).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum TrigKind {
    #[default]
    Edge = 0,
    /// Pulse width: the time between the slope's edge and the next opposite edge, longer / shorter than the time.
    Pulse = 1,
    /// No edge of the slope for the time (fires once per idle stretch).
    Timeout = 2,
    /// A pulse that crosses one threshold of the band and returns without crossing the other (time ignored).
    Runt = 3,
    /// Transition time through the band, longer / shorter than the time.
    Slope = 4,
    /// Rising slope: the signal leaves the band; falling: it enters it (time ignored).
    Window = 5,
    /// Serial pattern trigger (row 0x3F value 6; 7 stays edge): rows 0xAE / 0xAF / 0xCE, `TrigQual::serial`.
    Serial = 6,
}

impl TrigKind {
    /// Type from its setting / row value; 7 and above = edge (the FPGA's reading of 7).
    pub const fn from_index(v: u8) -> Self {
        match v {
            1 => Self::Pulse,
            2 => Self::Timeout,
            3 => Self::Runt,
            4 => Self::Slope,
            5 => Self::Window,
            6 => Self::Serial,
            _ => Self::Edge,
        }
    }

    /// Runt, slope and window use the band around the level instead of the edge hysteresis.
    pub const fn banded(self) -> bool {
        matches!(self, Self::Runt | Self::Slope | Self::Window)
    }
}

/// The trigger qualifier as the user sets it (Setting TriggerType.. TriggerHoldoff; all 0 = edge, today's
/// trigger). Indices are kept as set; the register words clamp them (`time_clocks`, `holdoff_clocks`, `band_codes`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct TrigQual {
    pub kind: TrigKind,
    /// Condition of pulse width / slope: false = longer than the time, true = shorter (row 0x3F bit 3).
    pub shorter: bool,
    /// Index into `TRIG_TIMES` (20 ns .. 20 s).
    pub time: u8,
    /// Band index 0..3 = 0.5 / 1 / 2 / 4 div (runt, slope, window).
    pub band: u8,
    /// Holdoff index: 0 = off, k = `TRIG_TIMES[k - 1]`.
    pub holdoff: u8,
    /// The serial trigger value, the decode options and the image's engine v2 flag (`SerialWord`); 0 unless `kind`
    /// is Serial. Read it with `serial_value()` / `serial_opts()`, set it with `with_serial`.
    pub serial_word: SerialWord,
}

/// The serial trigger carriage of `TrigQual` (u64 little endian, align 1: AcqState holds seven copies of Setup, so a
/// wider field type would grow it): bits 0..29 the ID / first byte (`SerialValue::id`), 29 ext, 30 data on, 31..39
/// the data byte, 39..41 R/W (0 either, 1 write, 2 read), 41 the image has engine v2 (caps [3]), 42..58 the Measure >
/// Decode options (decode_menu, packed), 58 the image is map_rev >= 12 (ser_cfg2 [9] resync, [10] slide). A change of any of them in Mode Serial changes the Setup = a restart that
/// rewrites the rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct SerialWord(pub [u8; 8]);

pub use crate::serial_rows::SerialValue;

const SW_EXT: u32 = 29;
const SW_DATA_ON: u32 = 30;
const SW_DATA: u32 = 31;
const SW_RW: u32 = 39;
const SW_V2: u32 = 41;
const SW_OPTS: u32 = 42;
const SW_REV12: u32 = 58;

impl SerialWord {
    pub const ZERO: Self = Self([0; 8]);

    const fn bits(&self) -> u64 {
        u64::from_le_bytes(self.0)
    }

    /// The word of value `v`, decode options `opts`, engine v2 `v2`.
    pub const fn new(v: SerialValue, opts: u16, v2: bool) -> Self {
        let data = match v.data {
            Some(b) => 1 << SW_DATA_ON | (b as u64) << SW_DATA,
            None => 0,
        };
        let rw: u64 = match v.rw {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        };
        Self(
            ((v.id as u64 & 0x1FFF_FFFF) | (v.ext as u64) << SW_EXT | data | rw << SW_RW | (v2 as u64) << SW_V2 | (opts as u64) << SW_OPTS)
                .to_le_bytes(),
        )
    }

    pub const fn value(&self) -> SerialValue {
        let w = self.bits();
        SerialValue {
            id: (w & 0x1FFF_FFFF) as u32,
            ext: w >> SW_EXT & 1 != 0,
            data: if w >> SW_DATA_ON & 1 != 0 { Some((w >> SW_DATA) as u8) } else { None },
            rw: match w >> SW_RW & 3 {
                0 => None,
                1 => Some(false),
                _ => Some(true),
            },
        }
    }

    pub const fn opts(&self) -> u16 {
        (self.bits() >> SW_OPTS) as u16
    }

    pub const fn v2(&self) -> bool {
        self.bits() >> SW_V2 & 1 != 0
    }

    /// The image has map_rev >= 12 (row 0x90 [9] resync, [10] slide).
    pub const fn rev12(&self) -> bool {
        self.bits() >> SW_REV12 & 1 != 0
    }

    /// The word with the map_rev >= 12 flag set to `on`.
    pub const fn with_rev12(self, on: bool) -> Self {
        let w = self.bits() & !(1 << SW_REV12) | (on as u64) << SW_REV12;
        Self(w.to_le_bytes())
    }
}

impl TrigQual {
    pub const EDGE: Self = Self { kind: TrigKind::Edge, shorter: false, time: 0, band: 0, holdoff: 0, serial_word: SerialWord::ZERO };

    /// The low 12 bits of the ID / first byte (the saved setup bytes 33..35).
    pub const fn serial(&self) -> u16 {
        (self.serial_word.value().id & 0xFFF) as u16
    }

    pub const fn serial_value(&self) -> SerialValue {
        self.serial_word.value()
    }

    pub const fn serial_opts(&self) -> u16 {
        self.serial_word.opts()
    }

    /// The qualifier with the serial value, decode options and engine v2 flag set.
    pub const fn with_serial(mut self, v: SerialValue, opts: u16, v2: bool) -> Self {
        self.serial_word = SerialWord::new(v, opts, v2);
        self
    }

    /// The qualifier with the image's map_rev >= 12 flag set (`SerialWord::with_rev12`).
    pub const fn with_serial_rev12(mut self, on: bool) -> Self {
        self.serial_word = self.serial_word.with_rev12(on);
        self
    }
}

/// Period of the core clock (= the 125 MHz capture clock): the trigger timer and SEG_TIME count it.
pub const TRIG_CLOCK_NS: u64 = 8;
/// Entries of the 1-2-5 time table (20 ns .. 20 s).
pub const TRIG_TIMES: usize = 28;
/// Holdoff options: off + every time.
pub const TRIG_HOLDOFFS: usize = TRIG_TIMES + 1;
/// Band options (0.5 / 1 / 2 / 4 div).
pub const TRIG_BANDS: usize = 4;
/// Trigger band per division in ADC codes (one code per pixel, 25 px per division: `trig_level`).
const CODES_PER_DIV: i16 = 25;

/// Time of table index `i` in ns: 1-2-5 from 20 ns (i = 0) to 20 s (i = 27).
pub const fn trig_time_ns(i: usize) -> u64 {
    one_two_five(i + 1, 10)
}

/// ns -> 8 ns timer clocks, rounded half up, at least 2 (the FPGA's minimum time: runt mid-zone).
pub const fn ns_to_clocks(ns: u64) -> u32 {
    let c = (ns + TRIG_CLOCK_NS / 2) / TRIG_CLOCK_NS;
    if c < 2 { 2 } else { c as u32 }
}

const fn time_table() -> [u32; TRIG_TIMES] {
    let mut t = [0u32; TRIG_TIMES];
    let mut i = 0;
    while i < TRIG_TIMES {
        t[i] = ns_to_clocks(trig_time_ns(i));
        i += 1;
    }
    t
}

/// The time table in 8 ns clocks (flash .rodata, 112 B).
pub static TRIG_TIME_CLOCKS: [u32; TRIG_TIMES] = time_table();

/// Timer clocks of time index `i` (clamped to the table).
pub fn time_clocks(i: u8) -> u32 {
    TRIG_TIME_CLOCKS[(i as usize).min(TRIG_TIMES - 1)]
}

/// Holdoff clocks of holdoff index `i`: 0 = off, else the table's entry i - 1 (clamped).
pub fn holdoff_clocks(i: u8) -> u32 {
    if i == 0 { 0 } else { time_clocks(i - 1) }
}

/// Band width in ADC codes of band index `b` (0.5 / 1 / 2 / 4 div, rounded half up: 13 / 25 / 50 / 100; clamped).
pub const fn band_codes(b: u8) -> i16 {
    let b = if b as usize >= TRIG_BANDS { TRIG_BANDS as u8 - 1 } else { b };
    ((CODES_PER_DIV << b) + 1) / 2
}

impl Trig {
    /// The trigger words for a source / slope / sweep / level (hysteresis `TRIG_HYST`, thresholds saturated to ADC codes).
    pub fn regs(&self) -> TrigRegs {
        let l = self.level;
        let q = self.qual;
        let (hi, lo) = if q.kind.banded() {
            // band types: hi = level + half band, lo = level - half band (hi - lo = the band)
            let w = band_codes(q.band);
            (l + (w - w / 2), l - w / 2)
        } else {
            match self.slope {
                Slope::Rising => (l, l - TRIG_HYST),
                Slope::Falling => (l + TRIG_HYST, l),
            }
        };
        let ch2 = self.source & 1 == 1;
        TrigRegs {
            source: ch2 as u16,
            slope: (self.slope == Slope::Falling) as u16,
            sweep: self.sweep as u16,
            level_mode: self.relative as u16,
            hi: hi.clamp(-128, 127) as u16,
            lo: lo.clamp(-128, 127) as u16,
            time: time_clocks(q.time),
            holdoff: holdoff_clocks(q.holdoff),
            kind: q.kind as u16 | ((q.shorter && matches!(q.kind, TrigKind::Pulse | TrigKind::Slope)) as u16) << 3,
            serial: q.serial_word,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrigRegs {
    pub source: u16,
    pub slope: u16,
    pub sweep: u16,
    pub level_mode: u16,
    /// Upper and lower threshold (ADC codes) of the source channel (`source`: 0 = CH1, 1 = CH2).
    pub hi: u16,
    pub lo: u16,
    /// Trigger time (rows 0x39 / 0x3A) and holdoff (0x3B / 0x3C) in 8 ns clocks; type word (0x3F: [2:0] type,
    /// [3] condition shorter, set for pulse width / slope only).
    pub time: u32,
    pub holdoff: u32,
    pub kind: u16,
    /// Serial value, decode options and engine v2 flag (`TrigQual::serial_word`); the bus write derives the rows
    /// (`fpgamap::serial_rows::trigger_rows`).
    pub serial: SerialWord,
}

/// Trigger level in ADC codes from the screen level `level` (pixels above the source channel's GND marker) and that
/// channel's position `pos` (pixels): the offset DAC moves the channel by `pos` in the analog path at one ADC code per
/// pixel, so L = pos + level (stock level setter emulated on the TABLE.BIN snapshot: level 84 -> hi/lo
/// 0x54/0x48 at pos 0, +10 at pos 10). Clamped to the signed 8-bit ADC range.
pub fn trig_level(pos: i32, level: i32) -> i16 {
    (pos + level).clamp(-128, 127) as i16
}

#[cfg(test)]
mod tests {
    use super::*;


    /// The READY deadline = base + one record time, capped. AUTO non-roll (up to 20 ms/div) stays within
    /// a record of at most 0.4 s; the slow Normal / Single timebases get their record time (up to the cap); never above the cap
    /// nor below the base.
    /// The shared 1-2-5 generator keeps both tables: the timebase (5 ns, 10, 20, 50 ... per division) and the trigger
    /// times (20 ns, 50, 100, 200 ... 20 s), equal to the two loops it replaced.
    #[test]
    fn one_two_five_generates_both_tables() {
        for tb in 0..TIMEBASES {
            let old = [5u64, 10, 20][tb % 3] * 10u64.pow((tb / 3) as u32);
            assert_eq!(tb_ns(tb), old, "tb {tb}");
        }
        for i in 0..TRIG_TIMES {
            let n = i + 1;
            let old = [1u64, 2, 5][n % 3] * 10 * 10u64.pow((n / 3) as u32);
            assert_eq!(trig_time_ns(i), old, "i {i}");
        }
        assert_eq!((tb_ns(0), tb_ns(3), trig_time_ns(0), trig_time_ns(27), one_two_five(0, 7)), (5, 50, 20, 20_000_000_000, 7));
    }

    /// `deep` = `record_bytes() > SLOT_BYTES` equals the per-format slot capacity rule it replaced, for every depth word
    /// of the formats that can have it (a DUAL record has no word 0).
    #[test]
    fn deep_is_the_record_bytes_rule() {
        for (peak, interleave) in [(false, false), (false, true), (true, false), (true, true)] {
            for depth in 0..=u16::MAX {
                if depth == 0 && !(peak || interleave) {
                    continue;
                }
                let r = AcqRegs { ch_enable: 3, sample_div: 1, interleave, depth, pre_len: 0, post_len: 0, mode: if peak { AcqMode::Peak } else { AcqMode::Sample }, seg_log2: 0, lp: 0 };
                let words = if depth == 0 { 65536 } else { depth as u32 };
                let holds = if peak { SLOT_BYTES / 2 } else if interleave { SLOT_BYTES } else { SLOT_BYTES / 2 };
                assert_eq!(r.deep(), words > holds, "peak {peak} interleave {interleave} depth {depth}");
            }
        }
    }

    #[test]
    fn ready_deadline_follows_the_record_time() {
        let mut slowest_below_roll = 0;
        for a in all_acq() {
            let d = a.ready_deadline_ms();
            assert!((READY_BASE_MS..=READY_MAX_MS).contains(&d), "{a:?} {d}");
            assert_eq!(d as u64, (READY_BASE_MS as u64 + a.record_ms()).min(READY_MAX_MS as u64), "{a:?}");
            if a.tb_index() < ROLL_FROM_TB as usize {
                slowest_below_roll = slowest_below_roll.max(a.record_ms());
                // S16K: the shadow FFT depth on K8's rate row = two screens (16384 samples, ~0.66 s at 20 ms/div)
                if a.tb_index() <= 20 && a.depth != Depth::S16K {
                    assert!(a.record_ms() <= 400, "{a:?} {}", a.record_ms());
                }
            }
        }
        assert!(slowest_below_roll > 300, "a slow non-roll timebase waits longer than the base: {slowest_below_roll}");
        let slow = Acq { tb: TIMEBASES as u8 - 1, depth: Depth::K64, ch_on: [true, false], mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 };
        assert_eq!(slow.ready_deadline_ms(), READY_MAX_MS);
    }

    /// Roll_filled = domain x take_len capped at the depth (0xFFFF saturates).
    #[test]
    fn roll_filled_is_capped_at_the_depth() {
        let a = Acq { tb: ROLL_FROM_TB, depth: Depth::K32, ch_on: [true, true], mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 };
        assert_eq!([0u16, 100, 32768u32 as u16, 0xFFFF].map(|t| a.roll_filled(t)), [0, 100, 32768, 32768]);
        let single = Acq { tb: ROLL_FROM_TB, depth: Depth::K64, ch_on: [false, true], mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 };
        assert_eq!([0u16, 100, 0x8000, 0xFFFF].map(|t| single.roll_filled(t)), [0, 200, 65536, 65536]);
    }

/// The getters as they were before `Acq::derive` (each rebuilding the centred registers), the
    /// reference `derive_equals_the_per_call_getters` compares against.
    mod pre_c14 {
        use super::super::*;

        pub fn rate_milli_sps(a: &Acq) -> u64 {
            let i = a.rate_index();
            let per_clk = if i == RATE_INTERLEAVE { 2 } else { 1 };
            125_000_000_000 * per_clk / RATE_DIV[i as usize] as u64
        }

        pub fn peak_active(a: &Acq) -> bool {
            let i = a.rate_index();
            let s = crate::window::DIVS as u128 * rate_milli_sps(a) as u128 * tb_ns(a.tb_index()) as u128;
            let zip = s >= 2 * crate::window::COLS as u128 * 1_000_000_000_000;
            a.mode.is_peak() && i != RATE_INTERLEAVE && !a.depth.always_single() && RATE_DIV[i as usize] >= 2 && zip
        }

        pub fn centred_regs(a: &Acq) -> AcqRegs {
            let i = a.rate_index();
            let n = a.depth.samples();
            let base = AcqRegs {
                ch_enable: a.ch_on[0] as u16 | (a.ch_on[1] as u16) << 1,
                sample_div: RATE_DIV[i as usize],
                interleave: i == RATE_INTERLEAVE || a.depth.always_single(),
                depth: a.depth.reg_word(),
                pre_len: n / 2 + 15,
                post_len: n / 2 + 17,
                mode: if a.mode.is_peak() && !peak_active(a) { AcqMode::Sample } else { a.mode },
                seg_log2: 0,
                lp: a.lp,
            };
            AcqRegs { seg_log2: seg_log2_of(&base, a.seg_choice), ..base }
        }

        pub fn split_bounds(a: &Acq) -> (i32, i32) {
            let r = centred_regs(a);
            let dom = r.sample_dom();
            let min = -trig_of(a.depth.samples(), dom, r.post_len);
            (min + (min & (dom as i32 - 1)), split_max(a.depth.samples(), dom, r.ring_elems()) as i32)
        }

        pub fn lane_shift(a: &Acq) -> i32 {
            let r = centred_regs(a);
            (r.interleave && !r.mode.is_peak() && 2 * r.ring_elems() > a.depth.samples()) as i32
        }

        pub fn regs(a: &Acq) -> AcqRegs {
            let r = centred_regs(a);
            let (min, max) = split_bounds(a);
            let e = a.split.clamp(min, max) as i64;
            AcqRegs { pre_len: (r.pre_len as i64 + e) as u32, post_len: (r.post_len as i64 - e) as u32, ..r }
        }

        pub fn trig_sample(a: &Acq) -> i32 {
            let r = regs(a);
            trig_of(a.depth.samples(), r.sample_dom(), r.post_len) + lane_shift(a)
        }
    }

    /// `Acq::derive` and every getter equal the per-call results of before over the whole setting
    /// matrix (timebase x depth x channels x Peak x HiRes x segments x split, splits beyond the bounds included). The
    /// derived struct is a value of the setting (no stored cache): a changed field gives a changed struct (checked by
    /// deriving each field change afresh against the reference).
    #[test]
    fn derive_equals_the_per_call_getters() {
        let mut n = 0u32;
        let mut peaks = 0u32;
        for base in all_acq() {
            for mode in [AcqMode::Sample, AcqMode::Peak, AcqMode::HiRes] {
                for seg_choice in [0u8, 2, 5] {
                    let half = base.depth.samples() as i32 / 2;
                    for split in [0, 1, -1, 2, -7, 100, -100, half, -half, i32::MAX / 2, i32::MIN / 2] {
                        let a = Acq { mode, seg_choice, split, ..base };
                        let d = a.derive();
                        let c = pre_c14::centred_regs(&a);
                        let want = AcqDerived {
                            rate_index: a.rate_index(),
                            centred: c,
                            split_bounds: pre_c14::split_bounds(&a),
                            regs: pre_c14::regs(&a),
                            lane_shift: pre_c14::lane_shift(&a),
                            trig_sample: pre_c14::trig_sample(&a),
                        };
                        assert_eq!(d, want, "{a:?}");
                        assert_eq!(
                            (a.regs(), a.trig_sample(), a.lane_shift(), a.split_bounds(), a.peak_active()),
                            (want.regs, want.trig_sample, want.lane_shift, want.split_bounds, pre_c14::peak_active(&a)),
                            "{a:?}"
                        );
                        assert_eq!((a.sample_dom(), a.deep(), a.segments()), (c.sample_dom(), c.deep(), c.segments()));
                        assert_eq!((d.sample_dom(), d.deep(), d.segments()), (c.sample_dom(), c.deep(), c.segments()));
                        assert_eq!((d.peak_active(), d.rate_milli_sps()), (pre_c14::peak_active(&a), pre_c14::rate_milli_sps(&a)));
                        assert_eq!(a.rate_milli_sps(), pre_c14::rate_milli_sps(&a));
                        peaks += d.peak_active() as u32;
                        n += 1;
                    }
                }
            }
        }
        assert!(n > 10_000 && peaks > 0, "n {n} peaks {peaks}");
    }

    fn all_acq() -> impl Iterator<Item = Acq> {
        (0..TIMEBASES as u8).flat_map(|tb| {
            Depth::ALL.into_iter().flat_map(move |depth| {
                [[true, false], [false, true], [true, true], [false, false]].into_iter().map(move |ch_on| Acq { tb, depth, ch_on, mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 })
            })
        })
    }

    #[test]
    fn roll_from_50ms_div_auto_only() {
        assert_eq!(tb_ns(ROLL_FROM_TB as usize), 50_000_000);
        for a in all_acq() {
            let at_or_above = a.tb_index() >= ROLL_FROM_TB as usize;
            assert_eq!(a.roll(Sweep::Auto, false), at_or_above, "{a:?}");
            for sweep in [Sweep::Normal, Sweep::Single] {
                assert!(!a.roll(sweep, false), "{a:?} {sweep:?}");
            }
            assert!(!a.roll(Sweep::Auto, true), "{a:?} xy");
        }
        let at = |tb: u8| Acq { tb, depth: Depth::K4, ch_on: [true, false], mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 };
        assert!(!at(20).roll(Sweep::Auto, false), "20 ms/div triggered");
        assert!(at(21).roll(Sweep::Auto, false), "50 ms/div roll");
        assert!(at(TIMEBASES as u8 - 1).roll(Sweep::Auto, false), "1000 s/div roll");
    }

    #[test]
    fn labels_match_tb_ns() {
        for (tb, l) in TB_LABEL.iter().enumerate() {
            let (num, unit) = l.split_at(l.find(|c: char| c.is_ascii_alphabetic()).unwrap());
            let scale = match unit {
                "ns" => 1.0,
                "us" => 1e3,
                "ms" => 1e6,
                "s" => 1e9,
                _ => panic!("{l}"),
            };
            assert_eq!((num.parse::<f64>().unwrap() * scale).round() as u64, tb_ns(tb), "tb {tb} {l}");
        }
        assert_eq!(tb_ns(0), 5);
        assert_eq!(tb_ns(TIMEBASES - 1), 1_000_000_000_000);
    }

    /// Nominal sample rate of rate index `i` (3..=39) in MSa/s: 125, 100, 62.5 (the step standing in for 50), then four
    /// steps per decade 10^(8-g) / 2^m (m = 0..3, i = 5 + 4g + m): 50, 25, 12.5, 10, 5, 2.5, 1.25, 1, ... 0.25 kSa/s.
    fn nominal_msps(i: usize) -> f64 {
        match i {
            3 => 125.0,
            4 => 100.0,
            5 => 62.5,
            _ => 10f64.powi(8 - ((i - 5) / 4) as i32) / f64::from(1u32 << ((i - 5) % 4)) / 1e6,
        }
    }

    /// Every used rate index has the exact divider `floor(125 MHz / nominal rate)`, computed here from the rate formula
    /// above in exact integer arithmetic. A stock-style f32 truncation `(125.0f32 / rate_f32) as u32` agrees with it at
    /// every index except 25..=28 (1 kSa/s .. 125 Sa/s), where the f32 rate is slightly above nominal and the quotient
    /// falls one short (124999 instead of 125000); our dividers are exact there.
    #[test]
    fn dividers_vs_stock() {
        for a in all_acq() {
            let i = a.rate_index() as usize;
            assert!(i >= 2 && RATE_DIV[i] != 0, "{a:?} index {i}");
            if i >= 3 {
                let d = RATE_DIV[i];
                // exact: 125e6 / (10^(8-g) / 2^m) Hz = 125e6 * 2^m / 10^(8-g); the three head steps by their rates
                let exact = match i {
                    3 => 1,
                    4 => 1,
                    5 => 2,
                    _ => (125_000_000u64 * (1u64 << ((i - 5) % 4)) / 10u64.pow(8 - ((i - 5) / 4) as u32)) as u32,
                };
                let float = (125.0f32 / nominal_msps(i) as f32) as u32;
                assert!(float == exact || ((25..=28).contains(&i) && float + 1 == exact), "index {i}: f32 {float} exact {exact}");
                assert_eq!(d, exact, "index {i}");
            }
        }
    }

    /// Deep-depth the derived rate rule applied to 4000 equals both stock K4 rows at every timebase; K32 shows at
    /// most 30000 samples on screen (12 div) at every timebase and channel count.
    #[test]
    fn fit_rate_index_matches_k4_rows_and_bounds_k32() {
        for tb in 0..TIMEBASES {
            assert_eq!(fit_rate_index(4000, tb, false), ROW_TWO_CH[0][tb], "two ch tb {tb}");
            assert_eq!(fit_rate_index(4000, tb, true), ROW_ONE_CH[0][tb], "one ch tb {tb}");
        }
        for a in all_acq().filter(|a| a.depth == Depth::K32) {
            let on_screen = 12 * tb_ns(a.tb_index()) as u128 * a.rate_milli_sps() as u128 / 1_000_000_000_000;
            assert!(on_screen <= 30_000, "{a:?}: {on_screen}");
            assert!(a.rate_index() != RATE_INTERLEAVE || !(a.ch_on[0] && a.ch_on[1]), "{a:?}");
        }
        // 1 ms/div two channels: 2.5 MSa/s (K4: 250 kSa/s), 30000 on screen
        let k32 = Acq { tb: 16, depth: Depth::K32, ch_on: [true, true], mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 };
        assert_eq!(k32.rate_milli_sps(), 2_500_000_000);
        assert_eq!(Acq { depth: Depth::K4, ..k32 }.rate_milli_sps(), 250_000_000);
    }

    /// Deep-depth K32 keeps the centred pre/post rule and the register word 0x8000.
    #[test]
    fn k32_regs_centred() {
        let r = Acq { tb: 16, depth: Depth::K32, ch_on: [true, true], mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 }.regs();
        assert_eq!((r.depth, r.pre_len, r.post_len), (0x8000, 16384 + 15, 16384 + 17));
        assert!(r.pre_len + r.post_len + 7 <= 32768 + 39);
    }

    /// Rates never rise with the timebase. A record spans 12.8 to 16 divisions below the maximum rate (250 samples/div
    /// per 4000; 312.5 where the 62.5 MSa/s step stands in for 50) and at least 12.8 at it.
    #[test]
    fn record_spans_12_8_to_16_div() {
        // the menu depths (the shadow depths are K8's rates over a longer record: 13.1 / 26.2 div by design)
        for a in all_acq().filter(|a| matches!(a.depth, Depth::K4 | Depth::K8)) {
            if a.tb > 0 {
                let prev = Acq { tb: a.tb - 1, ..a };
                assert!(a.rate_milli_sps() <= prev.rate_milli_sps(), "{a:?}");
            }
            let max_rate = if a.ch_on[0] && a.ch_on[1] { 125_000_000_000 } else { 250_000_000_000 };
            // samples/div = spd / 1e12 exactly; span = depth / samples per div
            let spd = a.rate_milli_sps() as u128 * tb_ns(a.tb_index()) as u128;
            let depth = a.depth.samples() as u128 * 1_000_000_000_000;
            assert!(spd * 128 <= depth * 10, "{a:?}: span < 12.8 div");
            if a.rate_milli_sps() < max_rate {
                assert!(depth <= spd * 16, "{a:?}: span > 16 div below the max rate");
            }
        }
    }

    /// With Peak chosen, the PEAK row is on only where the display window is ZIP and the record DUAL
    /// (no interleave, divider >= 2); K64 never. Prints the active timebase range per depth and channel count.
    #[test]
    fn peak_active_only_dual_zip() {
        use crate::window::{Mode, Window};
        for depth in Depth::ALL {
            for ch_on in [[true, true], [true, false], [false, true], [false, false]] {
                let mut active = Vec::new();
                for tb in 0..TIMEBASES as u8 {
                    let a = Acq { tb, depth, ch_on, mode: AcqMode::Peak, split: 0, seg_choice: 0, lp: 0 };
                    let r = a.regs();
                    assert_eq!(r.mode.is_peak(), a.peak_active(), "{a:?}");
                    assert!(!Acq { mode: AcqMode::Sample, ..a }.peak_active() && !Acq { mode: AcqMode::Sample, ..a }.regs().mode.is_peak(), "{a:?}");
                    if a.peak_active() {
                        assert!(matches!(Window::of(&a).mode, Mode::Zip(_)), "{a:?} {:?}", Window::of(&a));
                        assert!(!r.interleave && r.sample_div >= 2 && depth != Depth::K64, "{a:?} {r:?}");
                        // the reload interval = 2 x div: one (min, max) pair per 2 x div clocks, the nominal rate
                        assert_eq!(r.v3_sample_reload(), 2 * r.sample_div - 1, "{a:?}");
                        active.push(tb);
                    } else if matches!(Window::of(&a).mode, Mode::Zip(_)) {
                        assert!(r.interleave || r.sample_div < 2, "{a:?}: ZIP DUAL div >= 2 but not active");
                    }
                }
                let range = match (active.first(), active.last()) {
                    (Some(&lo), Some(&hi)) => {
                        assert_eq!(active.len(), (hi - lo + 1) as usize, "{depth:?} {ch_on:?}: one contiguous range");
                        format!("tb {lo}..={hi} ({} .. {})", TB_LABEL[lo as usize], TB_LABEL[hi as usize])
                    }
                    _ => "none".into(),
                };
                println!("PEAK active {depth:?} ch_on {ch_on:?}: {range}");
            }
        }
    }



    #[test]
    fn regs_examples() {
        let fast = Acq { tb: 0, depth: Depth::K4, ch_on: [true, false], mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 }.regs();
        assert_eq!(fast, AcqRegs { ch_enable: 1, sample_div: 1, interleave: true, depth: 4000, pre_len: 2015, post_len: 2017, mode: AcqMode::Sample, seg_log2: 0, lp: 0 });
        let both = Acq { tb: 0, depth: Depth::K8, ch_on: [true, true], mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 }.regs();
        assert_eq!((both.ch_enable, both.sample_div, both.interleave, both.pre_len, both.post_len), (3, 1, false, 4015, 4017));
        let slow = Acq { tb: 34, depth: Depth::K8, ch_on: [true, true], mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 };
        assert_eq!((slow.rate_index(), slow.regs().sample_div, slow.rate_milli_sps()), (38, 250_000_000, 500));
        let ch2 = Acq { tb: 3, depth: Depth::K4, ch_on: [false, true], mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 }.regs();
        assert_eq!((ch2.ch_enable, ch2.interleave), (2, true));
        assert_eq!(Acq { tb: 200, ..slow }.tb_index(), TIMEBASES - 1);
    }


    #[test]
    fn trigger_thresholds() {
        let t = Trig { source: 0, slope: Slope::Rising, sweep: Sweep::Normal, relative: false, level: 10, qual: TrigQual::EDGE };
        let r = t.regs();
        assert_eq!((r.hi, r.lo), (10, (-2i16) as u16));
        assert_eq!((r.source, r.slope, r.sweep, r.level_mode), (0, 0, 1, 0));
        let ft = Trig { source: 1, slope: Slope::Falling, sweep: Sweep::Single, relative: true, level: -20, qual: TrigQual::EDGE };
        let f = ft.regs();
        assert_eq!((f.hi, f.lo), ((-8i16) as u16, (-20i16) as u16));
        assert_eq!((f.source, f.slope, f.sweep, f.level_mode), (1, 1, 2, 1));
        // saturation instead of the stock wrap
        let top = Trig { level: 120, ..ft }.regs();
        assert_eq!((top.hi, top.lo), (127, 120));
        let bottom = Trig { slope: Slope::Rising, level: -120, ..ft }.regs();
        assert_eq!((bottom.hi, bottom.lo), ((-120i16) as u16, (-128i16) as u16));
    }


    /// The 1-2-5 table 20 ns.. 20 s in 8 ns clocks (rounded half up, at least 2); holdoff 0 = off.
    #[test]
    fn trig_time_and_holdoff_clocks() {
        assert_eq!([trig_time_ns(0), trig_time_ns(1), trig_time_ns(2), trig_time_ns(TRIG_TIMES - 1)], [20, 50, 100, 20_000_000_000]);
        // 20 ns = 2.5 clocks -> 3; 50 ns = 6.25 -> 6; 100 ns = 12.5 -> 13; 1 us = 125; 20 s = 2.5e9 (fits u32)
        assert_eq!([time_clocks(0), time_clocks(1), time_clocks(2), time_clocks(5)], [3, 6, 13, 125]);
        assert_eq!(time_clocks(TRIG_TIMES as u8 - 1), 2_500_000_000);
        assert_eq!(time_clocks(200), 2_500_000_000, "clamped to the table end");
        assert_eq!([ns_to_clocks(0), ns_to_clocks(8), ns_to_clocks(16), ns_to_clocks(19), ns_to_clocks(20)], [2, 2, 2, 2, 3]);
        assert!(TRIG_TIME_CLOCKS.windows(2).all(|w| w[0] < w[1]));
        for (i, w) in TRIG_TIME_CLOCKS.iter().enumerate() {
            let m = trig_time_ns(i) / 10u64.pow((i as u32 + 1) / 3 + 1);
            assert!([1, 2, 5].contains(&m), "{i} {}", trig_time_ns(i));
            assert_eq!(*w as u64, (trig_time_ns(i) + 4) / 8);
        }
        assert_eq!([holdoff_clocks(0), holdoff_clocks(1), holdoff_clocks(TRIG_HOLDOFFS as u8 - 1), holdoff_clocks(255)], [0, 3, 2_500_000_000, 2_500_000_000]);
    }

    /// Band types put hi / lo at level +- half band (0.5 / 1 / 2 / 4 div = 13 / 25 / 50 / 100 codes),
    /// saturated; edge / pulse / timeout keep the hysteresis; type word with the condition for pulse width / slope only.
    #[test]
    fn trigger_band_and_type_words() {
        assert_eq!([band_codes(0), band_codes(1), band_codes(2), band_codes(3), band_codes(9)], [13, 25, 50, 100, 100]);
        let base = Trig { source: 0, slope: Slope::Rising, sweep: Sweep::Normal, relative: false, level: 10, qual: TrigQual::EDGE };
        let r = base.regs();
        assert_eq!((r.time, r.holdoff, r.kind), (3, 0, 0), "edge default");
        let q = |kind, band, shorter| Trig { qual: TrigQual { kind, shorter, time: 5, band, holdoff: 2, ..TrigQual::EDGE }, ..base }.regs();
        for kind in [TrigKind::Runt, TrigKind::Slope, TrigKind::Window] {
            let r = q(kind, 1, false);
            assert_eq!((r.hi as i16, r.lo as i16), (23, -2), "{kind:?}");
            let r = q(kind, 0, false);
            assert_eq!((r.hi as i16, r.lo as i16), (17, 4), "{kind:?}");
            let r = q(kind, 3, false);
            assert_eq!((r.hi as i16, r.lo as i16), (60, -40), "{kind:?}");
            let r = Trig { level: 100, ..base }.regs();
            assert_eq!(r.hi as i16, 100);
            let top = Trig { level: 100, qual: TrigQual { kind, band: 3, ..TrigQual::EDGE }, ..base }.regs();
            assert_eq!((top.hi as i16, top.lo as i16), (127, 50), "saturated");
            let bot = Trig { level: -100, qual: TrigQual { kind, band: 3, ..TrigQual::EDGE }, ..base }.regs();
            assert_eq!((bot.hi as i16, bot.lo as i16), (-50, -128), "saturated");
        }
        for kind in [TrigKind::Pulse, TrigKind::Timeout] {
            let r = q(kind, 3, false);
            assert_eq!((r.hi as i16, r.lo as i16), (10, -2), "{kind:?} edge hysteresis");
        }
        let r = q(TrigKind::Pulse, 0, true);
        assert_eq!((r.kind, r.time, r.holdoff), (1 | 8, 125, 6));
        assert_eq!(q(TrigKind::Slope, 0, true).kind, 4 | 8);
        assert_eq!(q(TrigKind::Slope, 0, false).kind, 4);
        assert_eq!([q(TrigKind::Timeout, 0, true).kind, q(TrigKind::Runt, 0, true).kind, q(TrigKind::Window, 0, true).kind], [2, 3, 5]);
        assert_eq!([0u8, 1, 2, 3, 4, 5, 6, 7].map(|v| TrigKind::from_index(v) as u8), [0, 1, 2, 3, 4, 5, 6, 0]);
    }

    #[test]
    fn trig_level_oracle() {
        // Stock level setter (emulated): level 84 -> hi/lo 0x54/0x48 at pos 0; pos 10 adds 10.
        let t = |pos, level| Trig { source: 0, slope: Slope::Rising, sweep: Sweep::Auto, relative: false, level: trig_level(pos, level), qual: TrigQual::EDGE }.regs();
        assert_eq!((t(0, 84).hi, t(0, 84).lo), (0x54, 0x48));
        assert_eq!((t(10, 84).hi, t(10, 84).lo), (0x5E, 0x52));
        assert_eq!(trig_level(100, 100), 127);
        assert_eq!(trig_level(-100, -100), -128);
    }
}

#[cfg(test)]
mod k3_tests {
    use super::*;

    /// Earlier FPGA reload (frontend.py: base_m1 = div == 0 ? 0 : div - 1; dual PEAK -> {base_m1, 1}), 33 bits.
    fn earlier_reload(div: u32, peak: bool, single: bool) -> u64 {
        let base_m1 = if div == 0 { 0 } else { div as u64 - 1 };
        if peak && !single { (base_m1 << 1) | 1 } else { base_m1 }
    }

    #[test]
    fn k3_reload_matches_v2() {
        let mut divs: Vec<u32> = (0..70).collect();
        divs.extend([0xFFFF, 0x1_0000, 0x1_0001, 1_000_000, 125_000_000, 250_000_000]);
        divs.extend(RATE_DIV.iter().copied());
        for &div in &divs {
            for (peak, single) in [(false, false), (false, true), (true, false), (true, true)] {
                let r = AcqRegs { ch_enable: 3, sample_div: div, interleave: single, depth: 0, pre_len: 0, post_len: 0, mode: if peak { AcqMode::Peak } else { AcqMode::Sample }, seg_log2: 0, lp: 0 };
                assert_eq!(r.v3_sample_reload() as u64, earlier_reload(div, peak, single), "div {div} peak {peak} single {single}");
            }
        }
        // every fw rate fits the 32-bit row (acq.rs: div <= 250e6)
        assert!(RATE_DIV.iter().all(|&d| (2 * d.max(1) as u64 - 1) < 1 << 30));
    }
}

/// TRIG_SWEEP values (docs/33 'auto').
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
// u8 (was u16): keeps start::Setup at 56 B with the serial word in TrigQual; the register value is `as u16`.
#[repr(u8)]
pub enum Sweep {
    Auto = 0,
    Normal = 1,
    Single = 2,
}
