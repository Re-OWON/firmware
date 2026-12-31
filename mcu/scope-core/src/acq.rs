//! Acquisition and trigger model: the user settings (timebase, depth, channels on, trigger) give
//! the register values of the recorder and the trigger. Pure tables and arithmetic.
//!
//! The rate index comes from a table (`ROW_TWO_CH`, `ROW_ONE_CH`) or from `fit_rate_index`;
//! `RATE_DIV` gives the exact divider of the 125 MHz sample clock.
//! The trigger thresholds are the level and, `edge_hyst` before it, the re-arm level. They saturate
//! to the signed 8-bit range of the ADC: a wrapped one would trigger at the wrong level.
use crate::decode::menu::PackedOptions;
use crate::timebase::{TIMEBASES, Tb};

/// `unit` x the 1-2-5 sequence at index `i`: 1, 2, 5, 10, 20, 50, 100, ... (`Tb::ns`,
/// `trig_time_ns`).
pub const fn one_two_five(i: usize, unit: u64) -> u64 {
    let mut v = [1u64, 2, 5][i % 3] * unit;
    let mut e = i / 3;
    while e > 0 {
        v *= 10;
        e -= 1;
    }
    v
}

/// Rate index (`RATE_DIV`) per timebase with both channels on, [`Depth::K4`, `Depth::K8`];
/// `ROW_ONE_CH`: with one or no channel on.
const ROW_TWO_CH: [[u8; TIMEBASES]; 2] = [
    [
        3, 3, 3, 3, 3, 3, 3, 3, 3, 5, 7, 8, 10, 11, 12, 14, 15, 16, 18, 19, 20, 22, 23, 24, 26, 27,
        28, 30, 31, 32, 34, 35, 36, 38, 39,
    ],
    [
        3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 5, 7, 8, 10, 11, 13, 14, 15, 17, 18, 19, 21, 22, 23, 25, 26,
        27, 29, 30, 31, 33, 34, 35, 37, 38,
    ],
];

const ROW_ONE_CH: [[u8; TIMEBASES]; 2] = [
    [
        2, 2, 2, 2, 2, 2, 2, 2, 3, 5, 7, 8, 10, 11, 12, 14, 15, 16, 18, 19, 20, 22, 23, 24, 26, 27,
        28, 30, 31, 32, 34, 35, 36, 38, 39,
    ],
    [
        2, 2, 2, 2, 2, 2, 2, 2, 2, 3, 5, 7, 8, 10, 11, 13, 14, 15, 17, 18, 19, 21, 22, 23, 25, 26,
        27, 29, 30, 31, 33, 34, 35, 37, 38,
    ],
];

/// 125 MHz clocks per element for rate index 3..39 (exact 125 MHz / nominal rate); 0 = index not
/// used on the HDS307S (0/1: 1 GSa/s, 500 MSa/s need 8/4 samples per clock; 4, 6, 9: 100/50/10
/// MSa/s are no integer divider; 2 = interleave).
pub const RATE_DIV: [u32; 40] = [
    0,
    0,
    1,
    1,
    0,
    2,
    0,
    5,
    10,
    0,
    25,
    50,
    100,
    125,
    250,
    500,
    1_000,
    1_250,
    2_500,
    5_000,
    10_000,
    12_500,
    25_000,
    50_000,
    100_000,
    125_000,
    250_000,
    500_000,
    1_000_000,
    1_250_000,
    2_500_000,
    5_000_000,
    10_000_000,
    12_500_000,
    25_000_000,
    50_000_000,
    100_000_000,
    125_000_000,
    250_000_000,
    500_000_000,
];

/// Rate index 2 = both ADCs on one channel (INTERLEAVE = 1, 250 MSa/s).
pub const RATE_INTERLEAVE: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depth {
    K4 = 0,
    K8 = 1,
    /// TakeRunner record depths 8192 / 16384; set by the console `SHADOW DEPTH`, and S16K also by
    /// menu_choices when Measure > FFT > Points is 16K (the held roll record has the 16K FFT, a
    /// running one none); K8's rate row (same sample rate, longer record).
    S8K = 2,
    S16K = 3,
    /// Record 32768 samples per channel: the recorder's deep mode (the whole
    /// store, 32768 elements) in DUAL and PEAK; a SINGLE K32 record (32768 one-byte samples) fits
    /// one slot and is a slot record (`AcqRegs::deep`). Rate row derived (`fit_rate_index`).
    K32 = 4,
    /// Deep record 65536 samples, one channel only: SINGLE at every timebase (INTERLEAVE = 1,
    /// packed SINGLE below 250 MSa/s), depth word 0 (0 in the sample domain = 65536, map_rev 3).
    /// Rate row derived (`fit_rate_index`, one channel). Offered only with exactly one channel on.
    K64 = 5,
}

impl Depth {
    /// The number of the value in the console records (a new variant gets the next free one).
    pub const fn wire_code(self) -> u8 {
        self as u8
    }

    /// Every depth (host tests iterate it).
    pub const ALL: [Depth; 6] =
        [Depth::K4, Depth::K8, Depth::S8K, Depth::S16K, Depth::K32, Depth::K64];

    /// The variant name: the word of the `SETUP?` text and of `rawrec` records.
    pub const fn name(self) -> &'static str {
        match self {
            Depth::K4 => "K4",
            Depth::K8 => "K8",
            Depth::S8K => "S8K",
            Depth::S16K => "S16K",
            Depth::K32 => "K32",
            Depth::K64 => "K64",
        }
    }

    /// The value named `name` (the inverse of `name`).
    pub fn from_name(name: &str) -> Option<Depth> {
        Depth::ALL.iter().copied().find(|v| v.name() == name)
    }

    /// Samples per channel in a record.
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

    /// The record is SINGLE at every timebase (K64: one channel over the whole store).
    pub const fn always_single(self) -> bool {
        matches!(self, Depth::K64)
    }
}

/// Fastest usable rate index whose 12 screen divisions fit in `depth` samples; the slowest index
/// when nothing fits. Usable: `RATE_DIV` is not 0, and index 2 (interleave, 250 MSa/s) only with
/// one channel on. For 4000 samples it gives the K4 rows of the tables (test). The K8 rows differ:
/// at 7 timebases they put 6000 samples on the screen where this rule gives 7500.
pub const fn fit_rate_index(depth: u32, tb: Tb, one_ch: bool) -> u8 {
    let mut i = RATE_INTERLEAVE as usize;
    while i < RATE_DIV.len() {
        let div = RATE_DIV[i] as u64;
        if div != 0 && (one_ch || i != RATE_INTERLEAVE as usize) {
            let per_clk = if i == RATE_INTERLEAVE as usize { 2 } else { 1 };
            // samples on screen = 12 div x tb.ns() x 0.125 GSa/s x per_clk / div <= depth
            if crate::window::DIVS as u64 * tb.ns() * 125 * per_clk <= depth as u64 * div * 1000 {
                return i as u8;
            }
        }
        i += 1;
    }
    (RATE_DIV.len() - 1) as u8
}

/// Acquisition settings as the user sets them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Acq {
    pub tb: Tb,
    pub depth: Depth,
    /// [CH1, CH2] on.
    pub ch_on: [bool; 2],
    /// Acquisition mode chosen (`Setup::mode`; XY / FFT view on give Sample,
    /// app::controls::apply_menu). The FPGA PEAK row is written only where `peak_active` holds
    /// (elsewhere a Peak record is a Sample one); HiRes writes the `hires_log2` field of
    /// `regs::PEAK` = `AcqRegs::hires_log2` (k, derived from the interval at write time, never
    /// stored).
    pub mode: AcqMode,
    /// Place of the trigger in the record: samples right of the record's middle (`trig_sample` =
    /// N/2 + split). 0 = the centred record; set from the horizontal position beyond the window's
    /// pan range (pan first, split the rest: `Window::split_for`, `setup::Setup::acq`); even in
    /// SINGLE / PEAK (one element = 2 samples); held within `split_bounds` by `regs`.
    pub split: i32,
    /// The user's Segments choice as log2 of the segment count (0 = off, 1..4 = 2..16 segments;
    /// values above 4 act as 4); `setup::Setup::acq` gives 0 in roll. The record's effective count
    /// is `AcqRegs::seg_log2` (`seg_log2_of`).
    pub seg_choice: u8,
    /// The acquisition low-pass k 0..=4 (0 = off; menu Low-pass, `SegLp::lp`): field `acq_lp` of
    /// `regs::PEAK` = `AcqRegs::lp`.
    pub lp: u8,
}

/// Register values of one acquisition setting (clean map).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AcqRegs {
    pub ch_enable: u16,
    pub sample_div: u32,
    pub interleave: bool,
    /// Samples per channel in the record (no register: `ring_log2`, `pre` and `post` follow from
    /// it).
    pub samples: u32,
    /// `regs::PRE`: elements before the trigger element.
    pub pre: u16,
    /// `regs::POST`: elements after the trigger element, `regs::TRIG_LATENCY` .. ring - 1.
    pub post: u16,
    /// `regs::PEAK`: Peak = the PEAK bit (one (min, max) pair per channel and element, sample
    /// domain: `AcqDerived::peak_active`;
    /// a Peak setting where it is inactive gives Sample); HiRes = bits 4:1 `hires_log2` (0
    /// otherwise).
    pub mode: AcqMode,
    /// The effective segments, log2 (`seg_log2_of`; 0 = one record, no segments): rows `ring_log2`
    /// and `sequence`.
    pub seg_log2: u8,
    /// Bits 7:5 `acq_lp` of `regs::PEAK` = `Acq::lp` (0 = off); independent of the mode.
    pub lp: u8,
}

/// The Acquisition setting (menu Acquisition: Sample, Peak, HiRes; `setup::Setup::mode`,
/// `Acq::mode`, `AcqRegs::mode`): one field, so Peak and HiRes never come together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcqMode {
    Sample = 0,
    Peak = 1,
    HiRes = 2,
}

impl AcqMode {
    /// The number of the value in the console records (a new variant gets the next free one).
    pub const fn wire_code(self) -> u8 {
        self as u8
    }

    /// Every value, in declaration order (the host tools' name table).
    pub const ALL: [AcqMode; 3] = [AcqMode::Sample, AcqMode::Peak, AcqMode::HiRes];

    /// The variant name: the word of the `SETUP?` text and of `rawrec` records.
    pub const fn name(self) -> &'static str {
        match self {
            AcqMode::Sample => "Sample",
            AcqMode::Peak => "Peak",
            AcqMode::HiRes => "HiRes",
        }
    }

    /// The value named `name` (the inverse of `name`).
    pub fn from_name(name: &str) -> Option<AcqMode> {
        AcqMode::ALL.iter().copied().find(|v| v.name() == name)
    }

    /// The mode is Peak.
    pub const fn is_peak(self) -> bool {
        matches!(self, AcqMode::Peak)
    }
}

/// The Acquisition menu option; its number is the option index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum AcqChoice {
    Sample,
    Peak,
    HiRes,
    /// Equivalent-time sampling (`hold_ets`).
    Ets,
}

impl AcqChoice {
    /// The option of index `v`; an index past the last option = Sample.
    pub const fn of(v: u8) -> AcqChoice {
        match v {
            1 => AcqChoice::Peak,
            2 => AcqChoice::HiRes,
            3 => AcqChoice::Ets,
            _ => AcqChoice::Sample,
        }
    }

    /// The mode the FPGA runs with: ETS runs as Sample.
    pub const fn mode(self) -> AcqMode {
        match self {
            AcqChoice::Sample | AcqChoice::Ets => AcqMode::Sample,
            AcqChoice::Peak => AcqMode::Peak,
            AcqChoice::HiRes => AcqMode::HiRes,
        }
    }
}

/// Largest HiRes k `regs::PEAK` holds (4-bit field `hires_log2`).
pub const HIRES_LOG2_MAX: u8 = 15;

/// Largest segments setting (`regs::RING_LOG2`: values above 4 act as 4): 16 segments.
pub const SEG_LOG2_MAX: u8 = 4;

/// Bytes of the recorder store (two slots; segments split it into 2^n parts of `STORE_BYTES >> n`).
pub const STORE_BYTES: u32 = 2 * SLOT_BYTES;

/// The one rule of the effective segment count: the segments setting a record of `regs` (its
/// `seg_log2` ignored) runs with for the user choice `choice` (log2, `Acq::seg_choice`): the
/// largest n <= min(choice, 4) whose segment (`STORE_BYTES >> n`: segment k at byte k x (65536 >>
/// n)) holds the whole record (`AcqRegs::record_bytes`); 0 for a deep record (`AcqRegs::deep`: one
/// record over the whole store, the FPGA ignores `regs::RING_LOG2` there) and for choice 0. Roll is
/// 0 by its choice (`setup::Setup::acq`). Results: 4K DUAL / PEAK 8, 4K SINGLE
/// 16, 8K DUAL 4, 8K SINGLE 8, S8K SINGLE 8, S16K SINGLE 4, 32K SINGLE 2, deep and 64K 1 (count = 1
/// << n). S8K / S16K / 32K run with depth = segment capacity (zero element margin, safe: the window
/// is then the whole ring); with segments on, S8K / S16K lose 81 samples at the right h-pos end
/// (S8K 4032 vs 4113, S16K 8128 vs 8209).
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

/// Bytes of one ring of a record without segments (`ring_log2` 1: two rings); a deep record has the
/// whole store.
pub const SLOT_BYTES: u32 = 32768;

/// First roll (scan) timebase: 50 ms/div (12 divisions = 0.6 s per screen). Roll where one
/// screen takes >= 0.5 s to fill (20 ms/div = 0.24 s stays triggered), AUTO only because our
/// recorder never arms in scan.
/// HYPOTHESIS: 0.5 s per screen is where a user expects the roll display; a unit row at 20 and 50
/// ms/div that a user judges differently shows it wrong.
pub const ROLL_FROM_TB: Tb = Tb::Ms50;

/// Fixed part of a take's READY deadline: the take / re-window, the status poll cadence and the
/// recorder's AUTO trigger timeout margin (`Acq::ready_deadline_ms`).
pub const READY_BASE_MS: u32 = 3_000;

/// Longest READY deadline (`Acq::ready_deadline_ms`).
pub const READY_MAX_MS: u32 = 60_000;

impl Acq {
    /// `split` as a record keeps it (`RecordView::split`): the split of every record fits (const
    /// assert at `split_bounds_of`).
    pub const fn split_i16(&self) -> i16 {
        self.split as i16
    }

    /// Roll (scan) mode: AUTO sweep, XY off, timebase >= ROLL_FROM_TB. Normal / Single stay
    /// triggered at every timebase.
    pub fn roll(&self, sweep: Sweep, xy: bool) -> bool {
        sweep == Sweep::Auto && !xy && self.tb >= ROLL_FROM_TB
    }

    /// Samples per lane a roll record holds so far (`take_len` = `regs::TAKE_LEN`, valid from take
    /// ready): the LAST `roll_filled` samples of the record are written, the ones before are stale
    /// data of an earlier fill. domain x take_len (`sample_dom`: 2 samples per element for SINGLE
    /// and PEAK) capped at the depth; 0xFFFF saturates.
    pub fn roll_filled(&self, take_len: u16) -> u32 {
        let depth = self.depth.samples();
        (self.derive().sample_dom() * u32::from(take_len)).min(depth)
    }

    /// Time one record takes to fill (ms, depth / sample rate; about 13.1 div x timebase, as the
    /// rate chosen by `fit_rate_index` makes it).
    pub fn record_ms(&self) -> u64 {
        u64::from(self.depth.samples()) * 1_000_000 / self.derive().rate_milli_sps().max(1)
    }

    /// READY deadline (ms) of a read-out take of this acquisition, from the take to the
    /// record's READY: the fixed part (`READY_BASE_MS`) plus one record time (a segmented take:
    /// every segment's), at most `READY_MAX_MS`. Roll takes READY at once (it reads the FILLING
    /// record); AUTO non-roll (up to 20 ms/div: record <= ~0.4 s) is within the base; Normal /
    /// Single wait for a trigger event and then for the rest of the record, which is up to one
    /// record at slow timebases. A wait longer than the cap is 'no record' (a trigger event may
    /// never come; the cap bounds a save / read-out that cannot be cancelled).
    pub fn ready_deadline_ms(&self) -> u32 {
        (u64::from(READY_BASE_MS) + self.fill_ms()).min(u64::from(READY_MAX_MS)) as u32
    }

    /// Time to the record's READY: a segmented record is READY after its last segment.
    #[inline(never)] // two callers (size: one copy)
    fn fill_ms(&self) -> u64 {
        self.record_ms() * u64::from(self.derive().segments())
    }

    /// One record takes longer than the READY deadline can hold: `READY_BASE_MS` plus the record
    /// time is above `READY_MAX_MS` (10 s/div and slower in Normal / Single).
    pub fn record_exceeds_ready_cap(&self) -> bool {
        u64::from(READY_BASE_MS) + self.fill_ms() > u64::from(READY_MAX_MS)
    }

    fn rate_index_of(&self) -> u8 {
        self.rate_index_on(regs::board::HAS_INTERLEAVE)
    }

    /// Rate index: K4 to S16K from the table row of the channels on (both, or one and none), K32
    /// and K64 by `fit_rate_index`. Without `interleave` one channel has the rates of two.
    #[inline(always)]
    fn rate_index_on(&self, interleave: bool) -> u8 {
        let two_ch = !interleave || self.ch_on[0] && self.ch_on[1];
        let d = match self.depth {
            Depth::K4 => 0,
            Depth::K8 | Depth::S8K | Depth::S16K => 1,
            Depth::K32 => return fit_rate_index(Depth::K32.samples(), self.tb, !two_ch),
            // one-channel depth (keep it so): the one-channel rule at every channel count; a board
            // without interleave has no K64 (`focus::depth_allowed`)
            Depth::K64 => return fit_rate_index(Depth::K64.samples(), self.tb, true),
        };
        let rows = if two_ch { &ROW_TWO_CH } else { &ROW_ONE_CH };
        rows[d][self.tb.index()]
    }

    /// The PEAK conditions past the setting (`AcqDerived::peak_active`) at the rate index `i` (=
    /// `rate_index_of`, derived once by the caller).
    // Use: setting change / window write, a few calls per record.
    #[inline(never)]
    fn peak_fits_at(&self, i: u8) -> bool {
        i != RATE_INTERLEAVE
            && !self.depth.always_single()
            && RATE_DIV[i as usize] >= 2
            && crate::window::zip_fits(self, sample_ps_of(i))
    }

    /// This setting with the centred record (split 0): the record the pan range belongs to.
    pub fn centred(&self) -> Acq {
        Acq { split: 0, ..*self }
    }

    /// The sample of the record at which the FPGA counts 0 (`regs::WIN_OFFSET`): the trigger
    /// sample, in a
    /// record without a trigger (`untriggered`: roll, a deep record stopped before its trigger) the
    /// end of the record.
    pub fn zero(&self, untriggered: bool) -> i32 {
        if untriggered { self.depth.samples() as i32 } else { self.derive().trig_sample }
    }

    /// The taken record can hold less than the samples of the record: a deep one that a stop
    /// request cut, or a SINGLE one as large as its ring (its last sample, `TakenRecord::samples`).
    pub fn may_be_cut(&self) -> bool {
        let r = self.centred_regs();
        r.deep() || r.single() && r.samples / 2 == r.ring_elems()
    }

    /// Every derived value of this setting from one rate index and one centred register set
    /// (a caller needing several values takes this once).
    #[inline(never)] // one copy for its many callers
    pub fn derive(&self) -> AcqDerived {
        let rate_index = self.rate_index_of();
        let centred = self.centred_regs_at(rate_index);
        let n = self.depth.samples();
        let split_bounds = split_bounds_of(n, centred.sample_dom());
        // whole elements only: `trig_sample` is the first sample of the trigger's element. In
        // SINGLE the event can be on the second one (`lane`, docs/developer/33-trigger.md)
        let split =
            self.split.clamp(split_bounds.0, split_bounds.1) & !(centred.sample_dom() as i32 - 1);
        let trig_sample = (n / 2) as i32 + split;
        AcqDerived {
            rate_index,
            centred,
            split_bounds,
            regs: centred.with_trigger(trig_sample as u32),
            trig_sample,
        }
    }

    /// Register values of the centred record (split 0).
    fn centred_regs(&self) -> AcqRegs {
        self.centred_regs_at(self.rate_index_of())
    }

    /// `centred_regs` at the rate index `i` (= `rate_index_of`, derived once by the caller).
    fn centred_regs_at(&self, i: u8) -> AcqRegs {
        let n = self.depth.samples();
        let base = AcqRegs {
            ch_enable: u16::from(self.ch_on[0]) | u16::from(self.ch_on[1]) << 1,
            sample_div: RATE_DIV[i as usize],
            interleave: i == RATE_INTERLEAVE || self.depth.always_single(),
            samples: n,
            pre: 0,
            post: 0,
            mode: if self.mode.is_peak() && !self.peak_fits_at(i) {
                AcqMode::Sample
            } else {
                self.mode
            },
            seg_log2: 0,
            lp: self.lp,
        };
        AcqRegs { seg_log2: seg_log2_of(&base, self.seg_choice), ..base }.with_trigger(n / 2)
    }
}

/// The values that follow from an acquisition setting (`Acq::derive`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AcqDerived {
    /// The rate row (`RATE_DIV`) of the time base, the depth and the channels on.
    pub rate_index: u8,
    /// Register values of the centred record (split 0).
    pub centred: AcqRegs,
    /// Allowed `Acq::split` (min, max) in samples, both even: the trigger sample stays in the
    /// record, with at least `regs::TRIG_LATENCY` elements after its own (`regs::POST`).
    pub split_bounds: (i32, i32),
    /// Register values, the trigger moved by `Acq::split` (within `split_bounds`).
    pub regs: AcqRegs,
    /// The trigger sample in the record: samples of the record before it. The record's samples
    /// count from 0 to `Depth::samples`, and `win_start` of a window counts in them; the FPGA
    /// counts from the trigger (`Window::offset`).
    pub trig_sample: i32,
}

impl AcqDerived {
    /// Sample rate per channel in mSa/s (exact: 0.25 Sa/s at the slowest step = 250).
    pub fn rate_milli_sps(&self) -> u64 {
        rate_milli_of(self.rate_index)
    }

    /// Time from one sample of a channel to the next in ps, exact.
    pub fn sample_ps(&self) -> u64 {
        sample_ps_of(self.rate_index)
    }

    /// Samples per record element in the readout: 2 for SINGLE (interleave) and PEAK (one (min,
    /// max) pair per channel), else 1.
    pub fn sample_dom(&self) -> u32 {
        self.centred.sample_dom()
    }

    /// The record runs in the recorder's deep mode (`AcqRegs::deep`).
    pub fn deep(&self) -> bool {
        self.centred.deep()
    }

    /// Segments of one record start (`seg_log2_of` of the user choice; 1 = segments off).
    pub fn segments(&self) -> u32 {
        self.centred.segments()
    }

    /// The FPGA PEAK row is on: Peak chosen, a DUAL record (no interleave), a sample divider >= 2
    /// (reload 2 x div - 1: one (min, max) pair per 2 x div clocks = the nominal rate per sample)
    /// and a ZIP display window (12 div x rate x tb >= 2 x COLS samples: the ZIP condition of
    /// `Window::of`, computed without the trigger sample). Elsewhere (PASS / INTERP, SINGLE, 250 /
    /// 125 MSa/s) the record stays a Sample one: there a column holds at most one pair, so PEAK
    /// would show no more than Sample.
    pub fn peak_active(&self) -> bool {
        self.centred.mode.is_peak()
    }
}

/// Time from sample to sample in ps of the rate index `i` (`AcqDerived::sample_ps`): 8 ns per
/// clock.
const fn sample_ps_of(i: u8) -> u64 {
    let per_clk = if i == RATE_INTERLEAVE { 2 } else { 1 };
    8_000 / per_clk * RATE_DIV[i as usize] as u64
}

// The rate in mSa/s and the sample time in ps are both whole numbers at every rate in use, and the
// samples of the longest record fit an i64 in ps.
const _: () = {
    let mut i = 0;
    while i < RATE_DIV.len() as u8 {
        if RATE_DIV[i as usize] != 0 {
            assert!(rate_milli_of(i) * sample_ps_of(i) == 1_000_000_000_000_000);
            assert!(sample_ps_of(i) <= i64::MAX as u64 / 65536);
        }
        i += 1;
    }
};

/// Sample rate per channel in mSa/s of the rate index `i` (`AcqDerived::rate_milli_sps`).
const fn rate_milli_of(i: u8) -> u64 {
    let per_clk = if i == RATE_INTERLEAVE { 2 } else { 1 };
    125_000_000_000 * per_clk / RATE_DIV[i as usize] as u64
}

/// `AcqDerived::split_bounds` of an N-sample record with `dom` samples per element.
const fn split_bounds_of(n: u32, dom: u32) -> (i32, i32) {
    let half = (n / 2) as i32;
    (-half, half - (dom * (regs::TRIG_LATENCY + 1)) as i32)
}

// The middle of every record is even, so the even split of `derive` keeps the trigger element whole
// in SINGLE and PEAK.
const _: () = {
    let mut i = 0;
    while i < Depth::ALL.len() {
        let n = Depth::ALL[i].samples();
        assert!(n <= 65536 && n % 4 == 0);
        // `RecordView::split` holds a split as i16
        let (min, max) = split_bounds_of(n, 1);
        assert!(min >= i16::MIN as i32 && max <= i16::MAX as i32);
        i += 1;
    }
};

impl AcqRegs {
    /// Samples per record element (`AcqDerived::sample_dom`).
    pub const fn sample_dom(&self) -> u32 {
        if self.interleave || self.mode.is_peak() { 2 } else { 1 }
    }

    /// The recorder runs this record in deep mode, one record over the whole store (no second slot
    /// to keep the last finished record while the next one fills): = the record does not fit one
    /// slot (`SLOT_BYTES`). The depth word counts DUAL elements of 2 bytes (a slot holds 16384),
    /// SINGLE samples of 1 byte (32768) or PEAK samples, 2 per 4-byte element (16384); deep = the
    /// word above that (an exact fit is a slot record), or the word 0 (= 65536 samples) in the
    /// sample domain (INTERLEAVE or PEAK; PEAK decides first, as the recorder's Mux). The slots
    /// build (iface.SLOTS_MAX = 2) switches to deep mode on this term; start::stop keeps the
    /// finish-the-record order for it.
    pub const fn deep(&self) -> bool {
        self.record_bytes() > SLOT_BYTES
    }

    /// The record holds one channel, two samples per element.
    pub const fn single(&self) -> bool {
        self.interleave && !self.mode.is_peak()
    }

    /// `pre` and `post` for the trigger sample `trig` of the record. In SINGLE the event is on the
    /// first or the second sample of its element (`AcqDerived::trig_sample` = the first), so the
    /// record gets one element more after it, if the ring has
    /// the place: then both samples have `samples - trig` samples from the trigger on. In a full
    /// ring the last sample can be missing (`TakenRecord`).
    const fn with_trigger(self, trig: u32) -> AcqRegs {
        let dom = self.sample_dom();
        let elems = self.samples / dom;
        let spare = (self.single() && elems < self.ring_elems()) as u32;
        AcqRegs { pre: (trig / dom) as u16, post: (elems - trig / dom - 1 + spare) as u16, ..self }
    }

    /// `regs::RING_LOG2`: the store is 2^n rings. 0 = one deep record, 1 = two rings, with
    /// segments one ring for each.
    pub const fn ring_log2(&self) -> u8 {
        if self.deep() {
            0
        } else if self.seg_log2 > 1 {
            self.seg_log2
        } else {
            1
        }
    }

    /// Elements of one ring (an element = 2 bytes in DUAL / SINGLE, 4 in PEAK).
    pub const fn ring_elems(&self) -> u32 {
        (STORE_BYTES >> self.ring_log2()) / if self.mode.is_peak() { 4 } else { 2 }
    }

    /// Store bytes of the whole record: DUAL elements of 2 bytes, SINGLE samples of 1 byte, PEAK
    /// samples of 2 bytes (a 4-byte element holds 2); the depth word 0 = 65536 samples in the
    /// sample domain (`deep`).
    pub const fn record_bytes(&self) -> u32 {
        self.samples * if self.interleave && !self.mode.is_peak() { 1 } else { 2 }
    }

    /// Segments of one record start (2^seg_log2; 1 = off).
    pub const fn segments(&self) -> u32 {
        1 << self.seg_log2
    }

    /// The record fills segments: it ends by itself after the last one, as a Single
    /// (`setup::stops_by_itself`).
    pub const fn segmented(&self) -> bool {
        self.seg_log2 > 0
    }

    /// `regs::SAMPLE_RELOAD`: the interval - 1 the FPGA reloads, 2 x div - 1 for dual PEAK (peak
    /// and not interleaved), else max(div, 1) - 1. The same interval as the divider stage
    /// of the host test `sample_reload_is_the_divider_stage_reload`.
    pub fn sample_reload(&self) -> u32 {
        let base = self.sample_div.max(1);
        if self.mode.is_peak() && !self.interleave { 2 * base - 1 } else { base - 1 }
    }

    /// K of the `hires_log2` field of `regs::PEAK` = min(floor(log2(interval in clocks)),
    /// `HIRES_LOG2_MAX`) in HiRes, else 0; so 2^k <= interval always (the FPGA averages 2^k samples
    /// per output sample, never more than the clocks between two outputs). The interval =
    /// `sample_reload` + 1.
    pub fn hires_log2(&self) -> u8 {
        if !matches!(self.mode, AcqMode::HiRes) {
            return 0;
        }
        (31 - (self.sample_reload() + 1).leading_zeros()).min(u32::from(HIRES_LOG2_MAX)) as u8
    }
}

/// The trigger kinds, serial word, time tables and trigger registers (see `trig.rs`).
mod trig;
pub use trig::*;

/// TRIG_SWEEP values; `Auto` forces a record when no trigger edge comes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
// u8 keeps setup::Setup at 56 B with the serial word in TrigQual; the register value is
// `as u16`.
#[repr(u8)]
pub enum Sweep {
    Auto = 0,
    Normal = 1,
    Single = 2,
}

impl Sweep {
    /// The number of the value in the console records (a new variant gets the next free one).
    pub const fn wire_code(self) -> u8 {
        self as u8
    }

    /// Every value, in declaration order (the host tools' name table).
    pub const ALL: [Sweep; 3] = [Sweep::Auto, Sweep::Normal, Sweep::Single];

    /// The variant name: the word of the `SETUP?` text and of `rawrec` records.
    pub const fn name(self) -> &'static str {
        match self {
            Sweep::Auto => "Auto",
            Sweep::Normal => "Normal",
            Sweep::Single => "Single",
        }
    }

    /// The value named `name` (the inverse of `name`).
    pub fn from_name(name: &str) -> Option<Sweep> {
        Sweep::ALL.iter().copied().find(|v| v.name() == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timebase::Tb;

    /// The READY deadline = base + one record time, capped. AUTO non-roll (up to 20 ms/div) stays
    /// within a record of at most 0.4 s; the slow Normal / Single timebases get their record time
    /// (up to the cap); never above the cap nor below the base. The shared 1-2-5 generator keeps
    /// both tables: the timebase (5 ns, 10, 20, 50 ... per division) and the trigger times (20 ns,
    /// 50, 100, 200 ... 20 s), equal to the two loops it replaced.
    #[test]
    fn one_two_five_generates_both_tables() {
        for (n, tb) in Tb::ALL.into_iter().enumerate() {
            let old = [5u64, 10, 20][n % 3] * 10u64.pow((n / 3) as u32);
            assert_eq!(tb.ns(), old, "tb {tb:?}");
        }
        for i in 0..TRIG_TIMES {
            let n = i + 1;
            let old = [1u64, 2, 5][n % 3] * 10 * 10u64.pow((n / 3) as u32);
            assert_eq!(trig_time_ns(i), old, "i {i}");
        }
        assert_eq!(
            (Tb::Ns5.ns(), Tb::Ns50.ns(), trig_time_ns(0), trig_time_ns(27), one_two_five(0, 7)),
            (5, 50, 20, 20_000_000_000, 7)
        );
    }

    /// `deep` = `record_bytes() > SLOT_BYTES` equals the per-format slot capacity rule it replaced,
    /// for every depth word of the formats that can have it (a DUAL record has no word 0).
    #[test]
    fn deep_is_the_record_bytes_rule() {
        for (peak, interleave) in [(false, false), (false, true), (true, false), (true, true)] {
            for depth in 0..=u16::MAX {
                if depth == 0 && !(peak || interleave) {
                    continue;
                }
                let r = AcqRegs {
                    ch_enable: 3,
                    sample_div: 1,
                    interleave,
                    samples: if depth == 0 { 65536 } else { u32::from(depth) },
                    pre: 0,
                    post: 0,
                    mode: if peak { AcqMode::Peak } else { AcqMode::Sample },
                    seg_log2: 0,
                    lp: 0,
                };
                let words = if depth == 0 { 65536 } else { u32::from(depth) };
                let holds = if peak {
                    SLOT_BYTES / 2
                } else if interleave {
                    SLOT_BYTES
                } else {
                    SLOT_BYTES / 2
                };
                assert_eq!(
                    r.deep(),
                    words > holds,
                    "peak {peak} interleave {interleave} depth {depth}"
                );
            }
        }
    }

    /// A segmented take is READY after its LAST segment (`segmented`: the recorder fills every
    /// segment, then holds), so the deadline covers `segments` record times, not one.
    #[test]
    fn ready_deadline_covers_every_segment_of_a_segmented_take() {
        let mut checked = 0;
        for a in all_acq().map(|a| Acq { seg_choice: SEG_LOG2_MAX, ..a }) {
            let fill = a.record_ms() * u64::from(a.derive().segments());
            let want = (u64::from(READY_BASE_MS) + fill).min(u64::from(READY_MAX_MS));
            assert_eq!(u64::from(a.ready_deadline_ms()), want, "{a:?}");
            assert_eq!(
                a.record_exceeds_ready_cap(),
                u64::from(READY_BASE_MS) + fill > u64::from(READY_MAX_MS),
                "{a:?}"
            );
            checked += u32::from(a.derive().segments() > 1 && (4_000..50_000).contains(&fill));
        }
        assert!(checked > 0, "no segmented acquisition with a 4 to 50 s fill");
    }

    #[test]
    fn ready_deadline_follows_the_record_time() {
        let mut slowest_below_roll = 0;
        for a in all_acq() {
            let d = a.ready_deadline_ms();
            assert!((READY_BASE_MS..=READY_MAX_MS).contains(&d), "{a:?} {d}");
            assert_eq!(
                u64::from(d),
                (u64::from(READY_BASE_MS) + a.record_ms()).min(u64::from(READY_MAX_MS)),
                "{a:?}"
            );
            if a.tb < ROLL_FROM_TB {
                slowest_below_roll = slowest_below_roll.max(a.record_ms());
                // S16K: the take-run FFT depth on K8's rate row = two screens (16384 samples, ~0.66
                // s at 20 ms/div)
                if a.tb <= Tb::Ms20 && a.depth != Depth::S16K {
                    assert!(a.record_ms() <= 400, "{a:?} {}", a.record_ms());
                }
            }
        }
        assert!(
            slowest_below_roll > 300,
            "a slow non-roll timebase waits longer than the base: {slowest_below_roll}"
        );
        let slow = Acq {
            tb: Tb::SLOWEST,
            depth: Depth::K64,
            ch_on: [true, false],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        assert_eq!(slow.ready_deadline_ms(), READY_MAX_MS);
        // The expected values as numbers, not the formula again: K4, tb index 20, one channel.
        let k4 = Acq { tb: Tb::Ms20, depth: Depth::K4, ch_on: [true, false], ..slow };
        assert_eq!((k4.record_ms(), k4.ready_deadline_ms()), (320, 3320));
        // No record is longer than 32 768 s: below the 2^64 / 256 ps = 72 057 s that
        // measure::period_ps and the widths hold, so no period of one record reads '-' by overflow.
        assert!(all_acq().all(|a| a.record_ms() <= 32_768_000), "longest record");
        assert_eq!(slow.record_ms(), 13_107_200);
    }

    /// The record time is over the READY cap exactly when the deadline is cut at `READY_MAX_MS`.
    #[test]
    fn record_exceeds_ready_cap_where_the_deadline_is_cut() {
        let (mut over, mut within) = (0, 0);
        for a in all_acq() {
            let uncut = u64::from(READY_BASE_MS) + a.record_ms();
            assert_eq!(a.record_exceeds_ready_cap(), uncut > u64::from(READY_MAX_MS), "{a:?}");
            assert_eq!(
                u64::from(a.ready_deadline_ms()) == uncut,
                !a.record_exceeds_ready_cap(),
                "{a:?}"
            );
            if a.record_exceeds_ready_cap() {
                over += 1;
            } else {
                within += 1;
            }
        }
        assert!(over > 0 && within > 0, "both sides are met: {over} {within}");
    }

    /// Roll_filled = domain x take_len capped at the depth (0xFFFF saturates).
    #[test]
    fn roll_filled_is_capped_at_the_depth() {
        let a = Acq {
            tb: ROLL_FROM_TB,
            depth: Depth::K32,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        assert_eq!(
            [0u16, 100, 32768u32 as u16, 0xFFFF].map(|t| a.roll_filled(t)),
            [0, 100, 32768, 32768]
        );
        let single = Acq {
            tb: ROLL_FROM_TB,
            depth: Depth::K64,
            ch_on: [false, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        assert_eq!(
            [0u16, 100, 0x8000, 0xFFFF].map(|t| single.roll_filled(t)),
            [0, 200, 65536, 65536]
        );
    }

    fn all_acq() -> impl Iterator<Item = Acq> {
        Tb::ALL.into_iter().flat_map(|tb| {
            Depth::ALL.into_iter().flat_map(move |depth| {
                [[true, false], [false, true], [true, true], [false, false]].into_iter().map(
                    move |ch_on| Acq {
                        tb,
                        depth,
                        ch_on,
                        mode: AcqMode::Sample,
                        split: 0,
                        seg_choice: 0,
                        lp: 0,
                    },
                )
            })
        })
    }

    #[test]
    fn roll_from_50ms_div_auto_only() {
        assert_eq!(ROLL_FROM_TB.ns(), 50_000_000);
        for a in all_acq() {
            let at_or_above = a.tb >= ROLL_FROM_TB;
            assert_eq!(a.roll(Sweep::Auto, false), at_or_above, "{a:?}");
            for sweep in [Sweep::Normal, Sweep::Single] {
                assert!(!a.roll(sweep, false), "{a:?} {sweep:?}");
            }
            assert!(!a.roll(Sweep::Auto, true), "{a:?} xy");
        }
        let at = |tb: Tb| Acq {
            tb,
            depth: Depth::K4,
            ch_on: [true, false],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        assert!(!at(Tb::Ms20).roll(Sweep::Auto, false), "20 ms/div triggered");
        assert!(at(Tb::Ms50).roll(Sweep::Auto, false), "50 ms/div roll");
        assert!(at(Tb::SLOWEST).roll(Sweep::Auto, false), "1000 s/div roll");
    }

    #[test]
    fn labels_match_tb_ns() {
        for tb in Tb::ALL {
            let l = tb.label();
            let (num, unit) = l.split_at(l.find(|c: char| c.is_ascii_alphabetic()).unwrap());
            let scale = match unit {
                "ns" => 1.0,
                "us" => 1e3,
                "ms" => 1e6,
                "s" => 1e9,
                _ => panic!("{l}"),
            };
            assert_eq!(
                (num.parse::<f64>().unwrap() * scale).round() as u64,
                tb.ns(),
                "tb {tb:?} {l}"
            );
        }
        assert_eq!(Tb::Ns5.ns(), 5);
        assert_eq!(Tb::S1000.ns(), 1_000_000_000_000);
    }

    /// Nominal sample rate of rate index `i` (3..=39) in MSa/s: 125, 100, 62.5 (the step standing
    /// in for 50), then four steps per decade 10^(8-g) / 2^m (m = 0..3, i = 5 + 4g + m): 50, 25,
    /// 12.5, 10, 5, 2.5, 1.25, 1, ... 0.25 kSa/s.
    fn nominal_msps(i: usize) -> f64 {
        match i {
            3 => 125.0,
            4 => 100.0,
            5 => 62.5,
            _ => 10f64.powi(8 - ((i - 5) / 4) as i32) / f64::from(1u32 << ((i - 5) % 4)) / 1e6,
        }
    }

    #[test]
    fn an_odd_split_keeps_the_trigger_on_the_first_sample_of_its_element() {
        // CH1 alone at the fastest time base: SINGLE, two samples per element (the HDS2202: DUAL)
        let even = Acq {
            tb: Tb::Ns5,
            depth: Depth::K4,
            ch_on: [true, false],
            mode: AcqMode::Sample,
            split: 100,
            seg_choice: 0,
            lp: 0,
        };
        let odd = Acq { split: 101, ..even }.derive();
        if crate::is_hds2202() {
            assert_eq!((odd.regs.single(), odd.trig_sample), (false, 2101));
        } else {
            assert!(even.derive().regs.single());
            assert_eq!(odd, even.derive());
            assert_eq!(Acq { split: -99, ..even }.derive(), Acq { split: -100, ..even }.derive());
        }
        // DUAL: every sample is an element
        let dual = Acq { ch_on: [true, true], split: 101, ..even }.derive();
        assert_eq!(dual.trig_sample, 2101);
    }

    /// Every used rate index has the exact divider `floor(125 MHz / nominal rate)`, computed here
    /// in integers from the rate formula above. The f32 quotient `(125.0f32 / rate_f32) as u32`
    /// agrees except at the indices 25..=28 (1 kSa/s .. 125 Sa/s): there the f32 rate is slightly
    /// above nominal and the quotient one too small.
    #[test]
    #[expect(
        clippy::match_same_arms,
        reason = "the arms stay apart: each names its own case of the table, so a later change of one case does not silently change the other"
    )]
    fn rate_dividers_are_exact_integer_quotients() {
        for a in all_acq() {
            let i = a.derive().rate_index as usize;
            assert!(i >= 2 && RATE_DIV[i] != 0, "{a:?} index {i}");
            if i >= 3 {
                let d = RATE_DIV[i];
                // exact: 125e6 / (10^(8-g) / 2^m) Hz = 125e6 * 2^m / 10^(8-g); the three head steps
                // by their rates
                let exact = match i {
                    3 => 1,
                    4 => 1,
                    5 => 2,
                    _ => {
                        (125_000_000u64 * (1u64 << ((i - 5) % 4))
                            / 10u64.pow(8 - ((i - 5) / 4) as u32)) as u32
                    }
                };
                let float = (125.0f32 / nominal_msps(i) as f32) as u32;
                assert!(
                    float == exact || ((25..=28).contains(&i) && float + 1 == exact),
                    "index {i}: f32 {float} exact {exact}"
                );
                assert_eq!(d, exact, "index {i}");
            }
        }
    }

    /// The time axis would be wrong by a factor of 2 on the board without interleave: its samples
    /// come at 125 MSa/s whatever is asked for.
    #[test]
    fn without_interleave_one_channel_has_the_rates_of_two() {
        for a in all_acq().filter(|a| a.depth != Depth::K64) {
            let both = Acq { ch_on: [true, true], ..a };
            assert_eq!(a.rate_index_on(false), both.rate_index_on(true), "{a:?}");
            assert_ne!(a.rate_index_on(false), RATE_INTERLEAVE, "{a:?}");
        }
    }

    /// `fit_rate_index` for 4000 samples equals both K4 rows at every timebase; K32 shows at most
    /// 30000 samples on the screen (12 divisions) at every timebase and channel count.
    #[test]
    fn fit_rate_index_matches_k4_rows_and_bounds_k32() {
        for tb in Tb::ALL {
            assert_eq!(
                fit_rate_index(4000, tb, false),
                ROW_TWO_CH[0][tb.index()],
                "two ch tb {tb:?}"
            );
            assert_eq!(
                fit_rate_index(4000, tb, true),
                ROW_ONE_CH[0][tb.index()],
                "one ch tb {tb:?}"
            );
        }
        for a in all_acq().filter(|a| a.depth == Depth::K32) {
            let on_screen = 12 * u128::from(a.tb.ns()) * u128::from(a.derive().rate_milli_sps())
                / 1_000_000_000_000;
            assert!(on_screen <= 30_000, "{a:?}: {on_screen}");
            assert!(
                a.derive().rate_index != RATE_INTERLEAVE || !(a.ch_on[0] && a.ch_on[1]),
                "{a:?}"
            );
        }
        // 1 ms/div two channels: 2.5 MSa/s (K4: 250 kSa/s), 30000 on screen
        let k32 = Acq {
            tb: Tb::Ms1,
            depth: Depth::K32,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        assert_eq!(k32.derive().rate_milli_sps(), 2_500_000_000);
        assert_eq!(Acq { depth: Depth::K4, ..k32 }.derive().rate_milli_sps(), 250_000_000);
    }

    /// Deep-depth K32 keeps the centred pre/post rule and the register word 0x8000.
    #[test]
    fn k32_regs_centred() {
        let r = Acq {
            tb: Tb::Ms1,
            depth: Depth::K32,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        }
        .derive()
        .regs;
        assert_eq!((r.samples, r.pre, r.post), (32768, 16384, 16383));
    }

    /// Rates never rise with the timebase. A record spans 12.8 to 16 divisions below the maximum
    /// rate (250 samples/div per 4000; 312.5 where the 62.5 MSa/s step stands in for 50) and at
    /// least 12.8 at it.
    #[test]
    fn record_spans_12_8_to_16_div() {
        // the menu depths (the take-run depths are K8's rates over a longer record: 13.1 / 26.2 div
        // by design)
        for a in all_acq().filter(|a| matches!(a.depth, Depth::K4 | Depth::K8)) {
            if a.tb > Tb::FASTEST {
                let prev = Acq { tb: a.tb.faster(), ..a };
                assert!(a.derive().rate_milli_sps() <= prev.derive().rate_milli_sps(), "{a:?}");
            }
            let two_ch_rate = crate::is_hds2202() || a.ch_on[0] && a.ch_on[1];
            let max_rate = if two_ch_rate { 125_000_000_000 } else { 250_000_000_000 };
            // samples/div = spd / 1e12 exactly; span = depth / samples per div
            let spd = u128::from(a.derive().rate_milli_sps()) * u128::from(a.tb.ns());
            let depth = u128::from(a.depth.samples()) * 1_000_000_000_000;
            assert!(spd * 128 <= depth * 10, "{a:?}: span < 12.8 div");
            if a.derive().rate_milli_sps() < max_rate {
                assert!(depth <= spd * 16, "{a:?}: span > 16 div below the max rate");
            }
        }
    }

    /// The deep depths (S8K, S16K, K32, K64): rates never rise with the timebase and 12 divisions
    /// fit in the record.
    #[test]
    fn deep_records_hold_12_div() {
        for a in all_acq()
            .filter(|a| matches!(a.depth, Depth::S8K | Depth::S16K | Depth::K32 | Depth::K64))
        {
            if a.tb > Tb::FASTEST {
                let prev = Acq { tb: a.tb.faster(), ..a };
                assert!(a.derive().rate_milli_sps() <= prev.derive().rate_milli_sps(), "{a:?}");
            }
            let spd = u128::from(a.derive().rate_milli_sps()) * u128::from(a.tb.ns());
            let depth = u128::from(a.depth.samples()) * 1_000_000_000_000;
            assert!(spd * 12 <= depth, "{a:?}: 12 div do not fit in the record");
        }
    }

    /// With Peak chosen, the PEAK row is on only where the display window is ZIP and the record
    /// DUAL (no interleave, divider >= 2); K64 never. Prints the active timebase range per depth
    /// and channel count.
    #[test]
    fn peak_active_only_dual_zip() {
        use crate::window::{Mode, Window};
        for depth in Depth::ALL {
            for ch_on in [[true, true], [true, false], [false, true], [false, false]] {
                let mut active = Vec::new();
                for tb in Tb::ALL {
                    let a = Acq {
                        tb,
                        depth,
                        ch_on,
                        mode: AcqMode::Peak,
                        split: 0,
                        seg_choice: 0,
                        lp: 0,
                    };
                    let r = a.derive().regs;
                    assert!(
                        !Acq { mode: AcqMode::Sample, ..a }.derive().peak_active()
                            && !Acq { mode: AcqMode::Sample, ..a }.derive().regs.mode.is_peak(),
                        "{a:?}"
                    );
                    if a.derive().peak_active() {
                        assert!(
                            matches!(Window::of(&a).mode, Mode::Zip(_)),
                            "{a:?} {:?}",
                            Window::of(&a)
                        );
                        assert!(
                            !r.interleave && r.sample_div >= 2 && depth != Depth::K64,
                            "{a:?} {r:?}"
                        );
                        // the reload interval = 2 x div: one (min, max) pair per 2 x div clocks,
                        // the nominal rate
                        assert_eq!(r.sample_reload(), 2 * r.sample_div - 1, "{a:?}");
                        active.push(tb);
                    } else if matches!(Window::of(&a).mode, Mode::Zip(_)) {
                        assert!(
                            r.interleave || r.sample_div < 2,
                            "{a:?}: ZIP DUAL div >= 2 but not active"
                        );
                    }
                }
                if let (Some(&lo), Some(&hi)) = (active.first(), active.last()) {
                    assert_eq!(
                        active.len(),
                        hi.index() - lo.index() + 1,
                        "{depth:?} {ch_on:?}: one contiguous range"
                    );
                }
            }
        }
    }

    #[test]
    fn regs_examples() {
        let fast = Acq {
            tb: Tb::Ns5,
            depth: Depth::K4,
            ch_on: [true, false],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        }
        .derive()
        .regs;
        // one channel alone: both converters on it, two samples per element; the HDS2202 has one
        // converter per channel
        let (interleave, pre, post) =
            if crate::is_hds2202() { (false, 2000, 1999) } else { (true, 1000, 1000) };
        assert_eq!(
            fast,
            AcqRegs {
                ch_enable: 1,
                sample_div: 1,
                interleave,
                samples: 4000,
                pre,
                post,
                mode: AcqMode::Sample,
                seg_log2: 0,
                lp: 0
            }
        );
        let both = Acq {
            tb: Tb::Ns5,
            depth: Depth::K8,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        }
        .derive()
        .regs;
        assert_eq!(
            (both.ch_enable, both.sample_div, both.interleave, both.pre, both.post),
            (3, 1, false, 4000, 3999)
        );
        let slow = Acq {
            tb: Tb::S1000,
            depth: Depth::K8,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        assert_eq!(
            (
                slow.derive().rate_index,
                slow.derive().regs.sample_div,
                slow.derive().rate_milli_sps()
            ),
            (38, 250_000_000, 500)
        );
        let ch2 = Acq {
            tb: Tb::Ns50,
            depth: Depth::K4,
            ch_on: [false, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        }
        .derive()
        .regs;
        assert_eq!((ch2.ch_enable, ch2.interleave), (2, interleave));
    }

    #[test]
    fn trigger_thresholds() {
        let t = Trig {
            source: crate::channel::ChannelId::Ch1,
            slope: Slope::Rising,
            sweep: Sweep::Normal,
            relative: false,
            level: 10,
            other_level: 10,
            hyst: [Hyst::full(10, false); 2],
            qual: TrigQual::EDGE,
            decode: PackedOptions::ZERO,
        };
        let r = t.regs();
        assert_eq!((r.hi, r.lo), (10, (-2i16) as u16));
        assert_eq!((r.source, r.slope, r.sweep, r.level_mode), (0, 0, 1, 0));
        let ft = Trig {
            source: crate::channel::ChannelId::Ch2,
            slope: Slope::Falling,
            sweep: Sweep::Single,
            relative: true,
            level: -20,
            other_level: -20,
            hyst: [Hyst::full(10, false); 2],
            qual: TrigQual::EDGE,
            decode: PackedOptions::ZERO,
        };
        let f = ft.regs();
        assert_eq!((f.hi, f.lo), ((-8i16) as u16, (-20i16) as u16));
        assert_eq!((f.source, f.slope, f.sweep, f.level_mode), (1, 1, 2, 1));
        // the thresholds saturate, they do not wrap
        let top = Trig { level: 120, ..ft }.regs();
        assert_eq!((top.hi, top.lo), (127, 120));
        let bottom = Trig { slope: Slope::Rising, level: -120, ..ft }.regs();
        assert_eq!((bottom.hi, bottom.lo), ((-120i16) as u16, (-128i16) as u16));
    }

    /// The 1-2-5 table 20 ns.. 20 s in 8 ns clocks (rounded half up, at least 2); holdoff 0 = off.
    #[test]
    fn trig_time_and_holdoff_clocks() {
        assert_eq!(
            [trig_time_ns(0), trig_time_ns(1), trig_time_ns(2), trig_time_ns(TRIG_TIMES - 1)],
            [20, 50, 100, 20_000_000_000]
        );
        // 20 ns = 2.5 clocks -> 3; 50 ns = 6.25 -> 6; 100 ns = 12.5 -> 13; 1 us = 125; 20 s = 2.5e9
        // (fits u32)
        assert_eq!(
            [time_clocks(0), time_clocks(1), time_clocks(2), time_clocks(5)],
            [3, 6, 13, 125]
        );
        assert_eq!(time_clocks(TRIG_TIMES as u8 - 1), 2_500_000_000);
        assert_eq!(time_clocks(200), 2_500_000_000, "clamped to the table end");
        assert_eq!(
            [
                ns_to_clocks(0),
                ns_to_clocks(8),
                ns_to_clocks(16),
                ns_to_clocks(19),
                ns_to_clocks(20)
            ],
            [2, 2, 2, 2, 3]
        );
        assert!(TRIG_TIME_CLOCKS.windows(2).all(|w| w[0] < w[1]));
        for (i, w) in TRIG_TIME_CLOCKS.iter().enumerate() {
            let m = trig_time_ns(i) / 10u64.pow((i as u32 + 1) / 3 + 1);
            assert!([1, 2, 5].contains(&m), "{i} {}", trig_time_ns(i));
            assert_eq!(u64::from(*w), (trig_time_ns(i) + 4) / 8);
        }
        assert_eq!(
            [
                holdoff_clocks(0),
                holdoff_clocks(1),
                holdoff_clocks(TRIG_HOLDOFFS as u8 - 1),
                holdoff_clocks(255)
            ],
            [0, 3, 2_500_000_000, 2_500_000_000]
        );
    }

    /// Band types put hi / lo at level +- half band (0.5 / 1 / 2 / 4 div = 13 / 25 / 50 / 100
    /// codes), saturated; edge / pulse / timeout keep the hysteresis; type word with the condition
    /// for pulse width / slope only.
    #[test]
    fn trigger_band_and_type_words() {
        assert_eq!(
            [band_codes(0), band_codes(1), band_codes(2), band_codes(3), band_codes(9)],
            [13, 25, 50, 100, 100]
        );
        let base = Trig {
            source: crate::channel::ChannelId::Ch1,
            slope: Slope::Rising,
            sweep: Sweep::Normal,
            relative: false,
            level: 10,
            other_level: 10,
            hyst: [Hyst::full(10, false); 2],
            qual: TrigQual::EDGE,
            decode: PackedOptions::ZERO,
        };
        let r = base.regs();
        assert_eq!((r.time, r.holdoff, r.kind), (3, 0, 0), "edge default");
        let q = |kind, band, shorter| {
            Trig {
                qual: TrigQual { kind, shorter, time: 5, band, holdoff: 2, ..TrigQual::EDGE },
                ..base
            }
            .regs()
        };
        for kind in [TrigKind::Runt, TrigKind::Slope, TrigKind::Window] {
            let r = q(kind, 1, false);
            assert_eq!((r.hi as i16, r.lo as i16), (23, -2), "{kind:?}");
            let r = q(kind, 0, false);
            assert_eq!((r.hi as i16, r.lo as i16), (17, 4), "{kind:?}");
            let r = q(kind, 3, false);
            assert_eq!((r.hi as i16, r.lo as i16), (60, -40), "{kind:?}");
            let r = Trig { level: 100, ..base }.regs();
            assert_eq!(r.hi as i16, 100);
            let top =
                Trig { level: 100, qual: TrigQual { kind, band: 3, ..TrigQual::EDGE }, ..base }
                    .regs();
            assert_eq!(
                (top.hi as i16, top.lo as i16),
                (112, 12),
                "the whole band below the top code of a sample"
            );
            let bot =
                Trig { level: -100, qual: TrigQual { kind, band: 3, ..TrigQual::EDGE }, ..base }
                    .regs();
            assert_eq!((bot.hi as i16, bot.lo as i16), (-12, -112), "and above its bottom");
        }
        for kind in [TrigKind::Pulse, TrigKind::Timeout] {
            let r = q(kind, 3, false);
            assert_eq!((r.hi as i16, r.lo as i16), (10, -2), "{kind:?} edge hysteresis");
        }
        let r = q(TrigKind::Pulse, 0, true);
        assert_eq!((r.kind, r.time, r.holdoff), (1 | 8, 125, 6));
        assert_eq!(q(TrigKind::Slope, 0, true).kind, 4 | 8);
        assert_eq!(q(TrigKind::Slope, 0, false).kind, 4);
        assert_eq!(
            [
                q(TrigKind::Timeout, 0, true).kind,
                q(TrigKind::Runt, 0, true).kind,
                q(TrigKind::Window, 0, true).kind
            ],
            [2, 3, 5]
        );
        assert_eq!(
            [0u8, 1, 2, 3, 4, 5, 6, 7].map(|v| TrigKind::from_index(v) as u8),
            [0, 1, 2, 3, 4, 5, 6, 0]
        );
    }

    /// Bits 4 and 5 of the type word (qualifier on, wanted level low) follow the wanted level of
    /// the other channel with the edge type only; no other bit changes with it.
    #[test]
    fn only_the_edge_type_asks_for_a_level_of_the_other_channel() {
        for kind in [0u8, 1, 2, 3, 4, 5, 6].map(TrigKind::from_index) {
            for (v, bits) in [(0, 0), (1, 0x10), (2, 0x30), (3, 0)] {
                for shorter in [false, true] {
                    let word = |other| {
                        let trig_qual = TrigQual { kind, shorter, other, ..TrigQual::EDGE };
                        let run = crate::setup::Setup { trig_qual, ..Default::default() };
                        run.trig().regs().kind
                    };
                    let want = if kind == TrigKind::Edge { bits } else { 0 };
                    let plain = word(OtherLevel::Any);
                    assert_eq!(plain & 0x37, kind as u16, "{kind:?}");
                    assert_eq!(word(OtherLevel::from_index(v)), plain | want, "{kind:?} {v}");
                }
            }
        }
    }

    #[test]
    fn trig_level_oracle() {
        // Rising: hi = pos + level, lo = 12 codes (`TRIG_HYST`) below it.
        let t = |pos, level| {
            Trig {
                source: crate::channel::ChannelId::Ch1,
                slope: Slope::Rising,
                sweep: Sweep::Auto,
                relative: false,
                level: trig_level(pos, level),
                other_level: trig_level(pos, level),
                hyst: [Hyst::full(10, false); 2],
                qual: TrigQual::EDGE,
                decode: PackedOptions::ZERO,
            }
            .regs()
        };
        assert_eq!((t(0, 84).hi, t(0, 84).lo), (0x54, 0x48));
        assert_eq!((t(10, 84).hi, t(10, 84).lo), (0x5E, 0x52));
        assert_eq!(trig_level(100, 100), 127);
        assert_eq!(trig_level(-100, -100), -128);
    }

    /// An absolute (DC) edge level is placed without the mean (hysteresis cut at the codes); a
    /// relative one stays inside the codes with the mean added, for every level, slope and mean.
    #[test]
    fn edge_words_absolute_unchanged_relative_inside_the_codes() {
        for (level, slope, top, mean) in (-128..=127i16)
            .flat_map(|l| Slope::ALL.map(|s| (l, s)))
            .flat_map(|(l, s)| (103..=118).map(move |t| (l, s, t)))
            .flat_map(|(l, s, t)| [-128, -100, -17, 0, 5, 100, 127].map(|m| (l, s, t, m)))
        {
            let mut t = Trig {
                source: crate::channel::ChannelId::Ch1,
                slope,
                sweep: Sweep::Auto,
                relative: false,
                level,
                other_level: level,
                hyst: [Hyst::full(10, false); 2],
                qual: TrigQual::EDGE,
                decode: PackedOptions::ZERO,
            };
            let old = match slope {
                Slope::Rising => (level, (level - TRIG_HYST).max(level.min(-top))),
                Slope::Falling => ((level + TRIG_HYST).min(level.max(top)), level),
            };
            let old = [old.0.clamp(-128, 127), old.1.clamp(-128, 127)];
            assert_eq!(
                t.levels_within(t.source, top, mean),
                old,
                "{:?}",
                (level, slope, top, mean)
            );
            t.relative = true;
            let end = top - MEAN_DEAD_BAND;
            let [hi, lo] = t.levels_within(t.source, top, mean);
            let what = (level, slope, top, mean, hi, lo);
            let (hi, lo) = (i32::from(hi) + i32::from(mean), i32::from(lo) + i32::from(mean));
            if (-128..=127).contains(&(i32::from(level) + i32::from(mean))) {
                // words that fit the 8-bit rows (the FPGA saturates the rest)
                assert!(hi.abs() <= i32::from(end) && lo.abs() <= i32::from(top), "{what:?}");
            }
        }
    }
}

#[cfg(test)]
mod reload_tests {
    use super::*;

    /// Reference reload of the divider stage: base_m1 = div == 0 ? 0 : div - 1; dual PEAK ->
    /// {base_m1, 1}, 33 bits.
    fn divider_reload(div: u32, peak: bool, single: bool) -> u64 {
        let base_m1 = if div == 0 { 0 } else { u64::from(div) - 1 };
        if peak && !single { (base_m1 << 1) | 1 } else { base_m1 }
    }

    #[test]
    fn sample_reload_is_the_divider_stage_reload() {
        let mut divs: Vec<u32> = (0..70).collect();
        divs.extend([0xFFFF, 0x1_0000, 0x1_0001, 1_000_000, 125_000_000, 250_000_000]);
        divs.extend(RATE_DIV.iter().copied());
        for &div in &divs {
            for (peak, single) in [(false, false), (false, true), (true, false), (true, true)] {
                let r = AcqRegs {
                    ch_enable: 3,
                    sample_div: div,
                    interleave: single,
                    samples: 0,
                    pre: 0,
                    post: 0,
                    mode: if peak { AcqMode::Peak } else { AcqMode::Sample },
                    seg_log2: 0,
                    lp: 0,
                };
                assert_eq!(
                    u64::from(r.sample_reload()),
                    divider_reload(div, peak, single),
                    "div {div} peak {peak} single {single}"
                );
            }
        }
        // every fw rate fits the 32-bit row (acq.rs: div <= 500e6)
        assert!(RATE_DIV.iter().all(|&d| (2 * u64::from(d.max(1)) - 1) < 1 << 30));
    }
}
