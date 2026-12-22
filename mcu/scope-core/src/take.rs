//! Take plan of the shadow checks: a plan of read-out takes per main-loop pass (display, measure, FFT); design text
//! ../docs/30-take-plan. The MCU shadows read a record (the held one after STOP / Single, else the newest finished one)
//! through the readout's host take (docs/46 0x50-0x5F, docs/35-readout) in steps small enough for one main-loop pass each (pass limits: p99 <= 10 ms,
//! max <= 30 ms), so keys, USB and the watchdog keep being served between them.
//!
//! One shadow run on one record, in run and hold alike: ONE host take (CMD_TAKE) claims the
//! record, every later read re-windows it (CMD_REWINDOW, docs/46 0x5B: the window rows as now written, no new take), ONE
//! release at the end. A second CMD_TAKE per run would not do: a run-mode take marks the newest finished record as read
//! and answers only one finished after it (recorder.py host_rel / TAKE_NEWER_THAN), so with no second record (NORMAL,
//! one Force) the second take never got READY. The reads, in this order:
//!  1. display: the display window as written (no register change: a screen take reads the render's window,
//!     docs/35-readout 'window'), the shown lanes, `win_len` pops each -> spans;
//!  2. decode (`Config::decode`; docs/30-take-plan 2b): the shown window's samples of the decode lane(s)
//!     (`DecodeTake`; RUN: at most LIVE_DECODE_MAX = 8192 samples, pre-roll included; held: the whole window), one `Step::Take{rewindow:true}`
//!     right after the display read, popped in TIMING_CHUNK_POPS steps (tag DECODE_TAG) into the decode job through
//!     the shadow's `DecodeSink` (one lane, or the pairs A[k], B[k] for I2C / SPI). Only when decode is on and its lane
//!     is on; the fw sends it at most every decode_job::LIVE_PERIOD_MS in RUN and never in a run that carries the FFT take;
//!  3. measure (streaming, no sample copy): the whole record in PASS (start 0, length = depth; deep records too,
//!     deep-depth review), lane A then lane B of the channels on; two reads of the held record (meas_stream.rs: read 0
//!     levels -> thresholds, read 1 timing; read 1 = Step::Replay of the read-0 codes when the arena holds them:
//!     `Plan::ram_lanes`, or the 8K FFT input codes of `Plan::fft_codes_lane`); a run with an FFT take (16K and 8K)
//!     measures at most one lane, and only one whose published result is MEAS_RENEW_MS old (`Config::meas_age`);
//!  4. FFT: N consecutive samples of the source lane from the record start (the FFT row's record has depth N):
//!     8K = one read straight into the 16 KB arena (DMA: x[2k] / x[2k+1] land as re / im of complex point k);
//!     16K = two reads of the held record: read 0 folds the windowed halves into the arena (`fft_mcu::fold2_add`)
//!     and runs the 8K real path (the even bins), read 1 accumulates the radix-4 decimation-in-frequency first stage
//!     of the bins 4k + 1 (`fft_mcu::dif4_add`, windowed; 4k + 3 by conjugate symmetry), then its 4096-point FFT;
//!  5. release (once, after the last FIFO read), restore: the display window registers back.
//! Steps 2-4 change the read-out window registers (interface v3 has no FPGA trace render sharing them).

use crate::acq::Acq;

use crate::window::{Mode, Window};

/// FFT arena: 16 KB = 4096 complex points of i16 (re, im).
pub const ARENA_BYTES: usize = 16384;

pub const ARENA_POINTS: usize = ARENA_BYTES / 4;

/// Pops per Pop step (DMA ~0.14 us per pop = ~0.3 ms, + the consumer; ../docs/30-take-plan 'Pass budget').
pub const CHUNK_POPS: u16 = 2048;

/// Pops per Timing step (measure read 1 pops and Step::Replay; loop-p99): Timing::add costs ~1 us per
/// sample on the unit, up to ~2.4 us on edge-rich records (LOOP STEPS? tag 9 4859 us for a 2048-pop replay,
/// follow-up 12-14), so a 2048 step started near the end of the pass budget made a 5-10 ms pass; 512 bounds a Timing
/// step to ~1.2 ms (the fw pass budget SHADOW_PASS_BUDGET_US chains ~6 of them per pass: same Timing work per run).
pub const TIMING_CHUNK_POPS: u16 = 512;

/// Pops per step of one take-list entry: TIMING_CHUNK_POPS for the Timing work (measure read 1, the replay), else
/// CHUNK_POPS. Divides CHUNK_POPS, so `first` of every step stays a multiple of TIMING_CHUNK_POPS (u16 up to K64).
/// Record indices per step of a paired display read (`set_display_read`: the Math trace on, lane 0 pops both FIFOs and
/// draws CH1 + Math [+ CH2]) of a PASS / ZIP window (the Math LPF read of a ZIP window is its
/// whole span + lead (m8deep 1 ms/div K32: 30256 indices, one step of 100.9 ms on the unit = ~3.3 us per index),
/// so the read pops in steps of this many indices (~1.7 ms, chained by PASS_FIT_US like the Timing steps) and the
/// display step resumes the filter and the column binning (fpgamap spans::display_math_at, shadow Run::disp). Even
/// (a PEAK record's ZIP pairs stay whole in one step). An INTERP window's paired read (lead + source <= 256 +
/// trig_align::SRC_MAX) and the unpaired reads (<= take_window) stay one Pop per lane.
pub const DISPLAY_CHUNK_POPS: u16 = TIMING_CHUNK_POPS;
const _: () = assert!(DISPLAY_CHUNK_POPS % 2 == 0);

const fn chunk_pops(purpose: Purpose, read: u8) -> u32 {
    // The decoders cost like Timing per sample (a feed per sample), so decode steps are Timing-sized too
    let timing = (matches!(purpose, Purpose::Measure) && (read == 1 || read == REPLAY)) || matches!(purpose, Purpose::Decode);
    if timing { TIMING_CHUNK_POPS as u32 } else { CHUNK_POPS as u32 }
}

const _: () = assert!(TIMING_CHUNK_POPS > 0 && CHUNK_POPS % TIMING_CHUNK_POPS == 0);

/// One-read measure limit: a record of at most 8192 samples per lane (one 8 KB arena half) keeps its read-0 codes in
/// RAM (Step::Replay); a longer record reads twice (deep-depth review the replay limit only, measure itself reads
/// the whole record; was 8191 = the earlier measure cap, 8192 = one arena half).
pub const MEASURE_MAX_POPS: u16 = 8192;

// Levels takes the read-0 pops of one lane (the whole record up to MAX_N, also when fed from the FFT pops): exact sums
// need n <= Levels::MAX_N (measure_pops caps K64's 65536 at 65535); Timing fit sums (meas_stream.rs Fit::push_run S2,
// sxx) are exact i64 up to ~1.66e6 band samples.
const _: () = {
    let mut i = 0;
    while i < crate::acq::Depth::ALL.len() {
        let n = crate::acq::Depth::ALL[i].samples();
        assert!(measure_pops_of(n) <= crate::meas_stream::Levels::MAX_N && n <= 1 << 20);
        i += 1;
    }
};

/// Measure pops per lane and read of a `depth`-sample record: the whole record (deep-depth review), at most
/// Levels::MAX_N = 65535 (deep-depth a K64 record measures its first 65535 of 65536 samples; the histogram bins
/// stay u16).
pub const fn measure_pops_of(depth: u32) -> u32 {
    if depth > crate::meas_stream::Levels::MAX_N { crate::meas_stream::Levels::MAX_N } else { depth }
}

/// Reads of the held record per measure take (meas_stream.rs: levels, timing).
pub const MEASURE_READS: u8 = 2;

/// Take-list marker of the one-read measure replay (purpose Measure, Step::Replay steps only).
const REPLAY: u8 = u8::MAX;

/// Take-list marker of FFT read 0's compute steps moved behind the timing replay of `Plan::fft_codes_lane` (purpose
/// Fft, Step::Compute steps only): compute step 0 windows the arena in place, so the replay of its input codes runs
/// first.
const LATE_COMPUTE: u8 = u8::MAX - 1;

/// Compute steps per FFT read (fft_mcu `compute`): 1 pre (8K: window x code >> 8; 16K: twiddle W_N^(m r)), 2 pass 1
/// halves (stages 0-5 per 64-point column, per-column exponent), 4 pass 2 quarters (stages 6-11 per row + bin powers),
/// 1 post (8K: real split; 16K: bins 4k + r) folding the bins into the view columns + peak.
pub const FFT_COMPUTE_STEPS: u8 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FftSize {
    K8,
    K16,
}

impl FftSize {
    pub const fn n(self) -> u16 {
        match self {
            FftSize::K8 => 8192,
            FftSize::K16 => 16384,
        }
    }

    /// Reads of the held record (16K = 2: read 0 the even bins (folded 8K real FFT), read 1 the bins 4k + 1 and, by
    /// conjugate symmetry, 4k + 3).
    pub const fn reads(self) -> u8 {
        match self {
            FftSize::K8 => 1,
            FftSize::K16 => 2,
        }
    }
}

/// The take size holding an FFT of `points` samples: K8 up to 8192 (the view's N = 1024 .. 8192), else K16.
pub const fn fft_take_size(points: u32) -> FftSize {
    if points <= FftSize::K8.n() as u32 { FftSize::K8 } else { FftSize::K16 }
}

/// The stream an FFT take pops; the discriminant is its lane (`FftTake::lane`; one value instead of a
/// channel flag and a Math flag).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FftSource {
    /// Lane A (CH1).
    Ch1 = 0,
    /// Lane B (CH2).
    Ch2 = 1,
    /// The Math stream (`MATH_LANE`: both lanes paired, chan_math::PairStream).
    Math = MATH_LANE as isize,
}

impl FftSource {
    /// The channel take of CH2 (true) or CH1 (false).
    pub const fn channel(ch2: bool) -> FftSource {
        if ch2 { FftSource::Ch2 } else { FftSource::Ch1 }
    }

    /// Lane B (CH2) of a channel take; false for CH1 and Math.
    pub const fn ch2(self) -> bool {
        matches!(self, FftSource::Ch2)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FftTake {
    pub size: FftSize,
    pub source: FftSource,
}

/// The lane index of the Math stream in `Step::Pop` / `Step::Replay`: each chunk pops its indices of FIFO A,
/// then the same indices of FIFO B (fpgamap::shadow `pop_math`, chan_math::PairStream::lane_b_pops), one i8 code stream.
/// Its per-lane slots (measure state + result, kept codes, ram_lanes) are those of lane 0 (`MATH_LANE & 1`): with a Math
/// measure source lane 0 is not measured itself (`Plan::measured`).
pub const MATH_LANE: u8 = 2;

impl FftTake {
    /// The lane the FFT pops: `MATH_LANE` or the source channel.
    pub const fn lane(self) -> u8 {
        self.source as u8
    }

    /// The `src` of the console `SHADOWF` line: lane + 1 (1 CH1, 2 CH2, 3 Math).
    pub const fn summary_src(self) -> u8 {
        self.lane() + 1
    }
}

/// The lane of a two-lane decode read (I2C / SPI): each step pops its samples of FIFO A, then the same
/// samples of FIFO B, and feeds pairs (A[k], B[k]) (fpgamap::shadow `pop_pairs`). Needs both channels on (`lane_on`).
pub const DECODE_PAIRS: u8 = 2;

/// Samples of one decode read in RUN, the pre-roll before the window included (decode_job `LIVE_PREROLL`; a held
/// record decodes its whole window).
pub const LIVE_DECODE_MAX: u32 = 8192;

/// The decode read of a run (`Config::decode`): the shown window's samples `first.. first + len` of the
/// record (decode_job::Key), of `lane` (0 = FIFO_A, 1 = FIFO_B, DECODE_PAIRS = both).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodeTake {
    pub first: u32,
    pub len: u32,
    pub lane: u8,
    /// RUN: the read stops after LIVE_DECODE_MAX samples (decode_job `LIVE_PREROLL` included); held: the whole window.
    pub live: bool,
}

/// What one shadow run reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// The display window as written to the FPGA (restored at the end).
    pub display: Window,
    /// Samples per channel of the held record (Depth::samples).
    pub depth: u32,
    pub ch_on: [bool; 2],
    pub measure: bool,
    /// Measure the Math stream (`MATH_LANE`, both channels on) instead of the channels.
    pub measure_math: bool,
    pub fft: Option<FftTake>,
    /// Deferred FFT compute: the last FFT read's compute steps (`deferred_read`) run after this plan (the fw shadow's
    /// pending FFT, overlapping the next runs): the FFT take ends with Release right after its pops. 16K (2 reads):
    /// read 0 computes in the plan (read 1 reuses the arena), read 1's compute is the deferred one.
    pub defer_compute: bool,
    /// The arena is not free at the run's start (`arena_owner` != Free: a deferred FFT compute of an earlier run)
    /// and the run has no deferred FFT take of its own: no read-0 codes are kept (ram_lanes empty), measure reads
    /// twice. (A deferred carrier started over a pending compute is not busy: the fw holds its FFT pops until that
    /// compute is done, then the arena is its take's.)
    pub arena_busy: bool,
    /// This run's decode read (None = no decode take).
    pub decode: Option<DecodeTake>,
    /// Age (ms) of the published measure result per lane slot (`lane & 1`; u32::MAX = none for this setup): a run
    /// with an FFT take (16K: Timing + levels were 36 of
    /// 116 ms/run; 8K likewise) measures only the slot `renew_slot` picks, the other keeps its published values
    /// (fw shadow done: carry). None = no thinning (every measured lane, as no-FFT runs always do).
    pub meas_age: Option<[u32; 2]>,
}

/// FFT-run measure thinning (16K and 8K): a lane's published measure result is renewed once it is this old
/// (unit check: both lanes' values renewed inside 1 s; an FFT run without a due lane takes no measure read).
pub const MEAS_RENEW_MS: u32 = 500;

/// The one lane slot an FFT run measures: of the slots in `measured`, the oldest whose result is >= MEAS_RENEW_MS old
/// (`age` u32::MAX = no published result); a tie takes the lower slot. The renewed slot's age drops to 0, so the
/// lanes take turns. None = no slot due (no measure take this run).
pub fn renew_slot(measured: [bool; 2], age: [u32; 2]) -> Option<u8> {
    let mut pick: Option<usize> = None;
    for s in 0..2 {
        if measured[s] && age[s] >= MEAS_RENEW_MS && pick.is_none_or(|p| age[s] > age[p]) {
            pick = Some(s);
        }
    }
    pick.map(|s| s as u8)
}

/// Who holds the 16 KB arena (`arena_owner`): the fw's one ownership rule for its users (FFT pops + compute, the
/// kept read-0 codes, the RAW record, the borrowed REF words).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    /// Nobody: a REF borrow may take it (between runs).
    Free,
    /// The active shadow run (its FFT pops or its kept read-0 codes).
    Run,
    /// A pending deferred FFT compute (its pops, then its compute steps between later runs).
    DeferredFft,
    /// The record of a RAW FFT run, read by raw_page until the next start.
    RawFft,
}

impl Owner {
    /// A REF borrow of the arena (fw Shadow::ref_arena): only while it is free; Err names the owner.
    pub const fn ref_borrow(self) -> Result<(), &'static str> {
        match self {
            Owner::Free => Ok(()),
            Owner::Run => Err("shadow run"),
            Owner::DeferredFft => Err("deferred FFT"),
            Owner::RawFft => Err("RAW FFT"),
        }
    }
}

/// The arena's owner. `run_active` = a shadow run is active; `deferred_pending` = a deferred FFT is pending (loaded
/// or still being popped); `raw_result` = the FFT state is a RAW run. A pending deferred FFT wins over the run that
/// carries or follows it (its data stays in the arena across runs); a RAW state owns the arena only between runs (its
/// own run fills it as Run, the next start drops it).
pub const fn arena_owner(run_active: bool, deferred_pending: bool, raw_result: bool) -> Owner {
    if deferred_pending {
        Owner::DeferredFft
    } else if run_active {
        Owner::Run
    } else if raw_result {
        Owner::RawFft
    } else {
        Owner::Free
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    Display,
    Measure,
    Fft,
    /// The decode read (`Config::decode`).
    Decode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// `window` = Some: write it (Window::write) first; then CMD_TAKE, or CMD_REWINDOW when `rewindow` (every read after
    /// the run's first: the record is claimed already).
    Take { purpose: Purpose, window: Option<Window>, read: u8, rewindow: bool },
    /// Poll READY; the firmware calls `done` when it reads 1 (deadline + `abort` are the firmware's).
    WaitReady,
    /// Pop `count` elements of `lane` (0 = FIFO_A, 1 = FIFO_B); `first` = index of the first in this lane's stream.
    Pop { purpose: Purpose, lane: u8, first: u32, count: u16, read: u8 },
    /// One-read measure: feed Timing of `lane` with its read-0 codes `first..first + count` from the arena (no FIFO):
    /// the kept codes of a RAM lane (`Plan::ram_lanes`) or the FFT input codes (`Plan::replays_fft_codes`).
    Replay { lane: u8, first: u16, count: u16 },
    /// One FFT compute step (0..FFT_COMPUTE_STEPS) of read `read`.
    Compute { read: u8, step: u8 },
    Release,
    /// Write the display window back.
    Restore(Window),
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The FFT record must hold N samples from its start.
    DepthBelowFft,
    /// FFT source channel off.
    FftSourceOff,
}

/// Whole-record PASS window: first element = last - DEPTH + 0 = the record start (docs/46 0x50); not the CSV full mode
/// (0x5A starts 4 elements earlier). HYPOTHESIS (../docs/30-take-plan test row T1): a plain take of this window in
/// hold reads exactly the held record.
/// `len` above the 16-bit win_len row is written as 0xFFFF: the pops come from the plan, the stream is unbounded
/// (docs/35 §2).
pub const fn record_window(len: u32) -> Window {
    part_window(0, len)
}

/// PASS window of `len` samples from sample `start` of the record (`record_window` = from 0): the valid part of a
/// roll record (`Plan::set_roll_take_len`) or the newest N samples of an FFT.
pub const fn part_window(start: u32, len: u32) -> Window {
    Window { mode: Mode::Pass, win_start: start as i32, win_len: if len > 0xFFFF { 0xFFFF } else { len as u16 } }
}

/// Step sequence of one shadow run; `current` is the step to run in this pass, `done` advances after it ran.
#[derive(Clone, Copy, Debug)]
pub struct Plan {
    cfg: Config,
    /// Index into the flattened sequence (see `step_at`).
    pos: u32,
    claimed: bool,
    window_changed: bool,
    aborted: bool,
    /// The written samples [lo, hi) of a partly written record, from the first READY: a roll record's last
    /// `Acq::roll_filled` (`set_roll_take_len`) or a cut deep record's written part (`set_cut`); None = a
    /// complete record (or the registers not read yet). lo <= hi <= depth.
    valid: Option<(u32, u32)>,
    /// The take list (`takes`) of `cfg` and `valid`, its only inputs: built in `new` and
    /// rebuilt by `set_valid` (the one writer of `valid`; `cfg` is fixed from `new`), so it is never stale. `step_at`
    /// reads it; the first `list_len` entries are used.
    list: [(Purpose, u8); 8],
    list_len: u8,
    /// The display lane popped first (`set_display_first`: the trigger lane, trig_align).
    display_first: u8,
    /// The PASS window the display take reads when it is not the display window's own (`set_display_read`), as
    /// (samples it starts before `take_window(display)`, its length; 0 = none): 4 B (fw AcqState size guard).
    display_read: (u16, u16),
    /// `set_display_read` ran: the display read is paired (the Math trace on): one display lane (0, popping both
    /// FIFOs), in DISPLAY_CHUNK_POPS steps unless INTERP.
    display_paired: bool,
}

impl Plan {
    pub fn new(cfg: Config) -> Result<Plan, Error> {
        if let Some(f) = cfg.fft {
            if cfg.depth < f.size.n() as u32 {
                return Err(Error::DepthBelowFft);
            }
            if !lane_on(cfg.ch_on, f.lane()) {
                return Err(Error::FftSourceOff);
            }
        }
        let mut p = Plan {
            cfg,
            pos: 0,
            claimed: false,
            window_changed: false,
            aborted: false,
            valid: None,
            list: [(Purpose::Display, 0); 8],
            list_len: 0,
            display_first: 0,
            display_read: (0, 0),
            display_paired: false,
        };
        p.cache_takes();
        Ok(p)
    }

    /// Builds the cached take list (`list`) from `cfg` and `valid` (`new`, `set_valid`).
    fn cache_takes(&mut self) {
        let (list, n) = self.takes();
        self.list = list;
        self.list_len = n as u8;
    }

    /// The cached take list (`list`).
    fn take_list(&self) -> &[(Purpose, u8)] {
        &self.list[..self.list_len as usize]
    }

    pub fn current(&self) -> Step {
        if self.aborted {
            return if self.claimed {
                Step::Release
            } else if self.window_changed {
                Step::Restore(self.cfg.display)
            } else {
                Step::Done
            };
        }
        self.step_at(self.pos)
    }

    pub fn done(&mut self) {
        match self.current() {
            Step::Done => return,
            Step::Take { window, .. } => {
                self.claimed = true;
                self.window_changed |= window.is_some();
            }
            Step::Release => self.claimed = false,
            Step::Restore(_) => self.window_changed = false,
            _ => {}
        }
        if !self.aborted {
            self.pos += 1;
        }
    }

    /// Preemption (another readout user, a setting change, a READY deadline): the remaining steps become Release (if
    /// claimed), Restore (if the window changed), Done.
    pub fn abort(&mut self) {
        self.aborted = true;
    }

    /// A READY deadline on the current step means "no record yet" (outcome waiting, not a failure):
    /// the step is the WaitReady of the run's CMD_TAKE (not of a re-window: a claimed record is READY at once, so a
    /// deadline there is a failure) and the sweep is Normal (a run-mode take answers only a record finished after the
    /// previous release, and Normal makes one only on a trigger event). Auto (auto-trigger records) and Single keep
    /// the failure.
    /// That WaitReady is step 1: the run's first FIFO read (step_at: never the RAM replay) starts with the CMD_TAKE
    /// (step 0, rewindow false), every later read re-windows (tests.rs normal_wait_without_trigger_is_waiting walks
    /// the plans). A position test, not a step_at call: this sits in Shadow::poll (fast flash, R5).
    pub fn ready_timeout_waits(&self, sweep: crate::acq::Sweep) -> bool {
        sweep == crate::acq::Sweep::Normal && !self.aborted && self.pos == 1
    }

    /// Roll record (review): a running roll record is valid only in its last `filled` samples (the ones before
    /// are stale data of an earlier fill), so measure and FFT read only those. Called once with the display take's
    /// READY (`pos` 1: the plan's later steps are then built from the valid part); `take_len` = TAKE_LEN (0x5A, valid
    /// from take ready), `acq` the roll acquisition. Later calls and calls past the first take are ignored.
    pub fn set_roll_take_len(&mut self, acq: &Acq, take_len: u16) {
        let (lo, hi) = crate::start::Partial::Roll { take_len }.samples(acq);
        self.set_valid(lo, hi);
    }

    /// Pops the display lane `lane` (0 / 1) first: the trigger lane, whose read finds the sub-sample crossing the other
    /// lane is drawn with (trig_align). Same pops otherwise (each lane its own FIFO).
    pub fn set_display_first(&mut self, lane: u8) {
        self.display_first = lane & 1;
    }

    /// The display take reads `read` (`chan_math::display_read`: the Math LPF's read of the display window); the
    /// display window as written is restored after the run.
    pub fn set_display_read(&mut self, read: Window) {
        let lead = crate::window::take_window(&self.cfg.display).win_start - read.win_start;
        debug_assert!(read == self.cfg.display || read.mode == Mode::Pass && (0..=u16::MAX as i32).contains(&lead), "{read:?}");
        self.display_read = if read == self.cfg.display { (0, 0) } else { (lead as u16, read.win_len) };
        self.display_paired = true;
        self.cache_takes();
    }

    /// The window the display take writes: `set_display_read`, else an INTERP display's PASS source; None = the
    /// display window as written.
    fn display_take(&self) -> Option<Window> {
        match self.display_read {
            (_, 0) => self.cfg.display.interp_source().map(|(w, _)| w),
            (lead, len) => {
                let w = crate::window::take_window(&self.cfg.display);
                Some(Window { mode: Mode::Pass, win_start: w.win_start - lead as i32, win_len: len })
            }
        }
    }

    /// The part of a cut record (`Partial::Cut`), called once with the display take's READY: measure and FFT read only
    /// its written samples. A complete record stays whole.
    pub fn set_cut(&mut self, acq: &Acq, part: crate::start::Partial) {
        let (lo, hi) = part.samples(acq);
        if (lo, hi) != (0, acq.depth.samples()) {
            self.set_valid(lo, hi);
        }
    }

    /// The first call before the display take's READY ends sets the valid part (later calls are ignored).
    fn set_valid(&mut self, lo: u32, hi: u32) {
        if self.valid.is_none() && self.pos <= 1 {
            self.valid = Some((lo, hi));
            self.cache_takes();
        }
    }

    /// Valid samples of the record (all of them unless a roll record is partly written or a deep record cut).
    fn valid(&self) -> u32 {
        self.valid.map_or(self.cfg.depth, |(lo, hi)| hi - lo)
    }

    /// First valid sample of the record (0 = the whole record).
    fn valid_start(&self) -> u32 {
        self.valid.map_or(0, |(lo, _)| lo)
    }

    /// The decode read's (start, len) in record samples: the window `first.. first + len` clipped to
    /// the valid part (roll / cut record) and, `live`, to LIVE_DECODE_MAX samples; None = no decode read (not
    /// configured, its lane off, or no valid sample in the window).
    fn decode_part(&self) -> Option<(u32, u32)> {
        let d = self.cfg.decode.filter(|d| lane_on(self.cfg.ch_on, d.lane))?;
        let (lo, hi) = (self.valid_start(), self.valid_start() + self.valid());
        let start = d.first.max(lo);
        let mut end = d.first.saturating_add(d.len).min(hi);
        if d.live {
            end = end.min(start.saturating_add(LIVE_DECODE_MAX));
        }
        if end > start { Some((start, end - start)) } else { None }
    }

    /// The run's configured decode read (take::Config::decode; the job checks it is its key's).
    pub fn decode_take(&self) -> Option<DecodeTake> {
        self.cfg.decode
    }

    /// The run carries a decode read.
    pub fn decodes(&self) -> bool {
        self.decode_part().is_some()
    }

    /// Samples of the window before the decode read's first (the valid part starts later): the decode
    /// job shifts its entries by this to keep window sample indices. Final once the display take's READY ran.
    pub fn decode_skip(&self) -> u32 {
        match (self.cfg.decode, self.decode_part()) {
            (Some(d), Some((start, _))) => start - d.first,
            _ => 0,
        }
    }

    /// Samples per lane of the decode read (0 = none).
    pub fn decode_len(&self) -> u32 {
        self.decode_part().map_or(0, |(_, len)| len)
    }

    /// Measure takes something: on, and the record holds a valid sample.
    fn measuring(&self) -> bool {
        self.cfg.measure && self.valid() > 0
    }

    /// The FFT take of this run: the configured one when the valid part holds its N samples.
    fn fft(&self) -> Option<FftTake> {
        self.cfg.fft.filter(|f| self.valid() >= f.size.n() as u32)
    }

    /// The configured FFT take is dropped: a roll / cut deep record with fewer than N valid samples (no FFT result
    /// this run).
    pub fn fft_skipped(&self) -> bool {
        self.cfg.fft.is_some() && self.fft().is_none()
    }

    /// First sample of the FFT window: the newest N valid samples of a partly written record (roll: the record end;
    /// cut deep record: the stop), the first N of a complete one.
    fn fft_start(&self, f: FftTake) -> u32 {
        self.valid.map_or(0, |(_, hi)| hi - f.size.n() as u32)
    }

    /// Shared FFT pops: the lane whose levels (measure read 0) are fed from
    /// its FFT read 0 pops instead of an own measure read: measure and FFT on, the FFT source channel on. Same samples by
    /// construction: both reads use record_window (PASS, start 0) on the one record of the run (one take, re-windows; in
    /// run and hold alike), and the FFT pops
    /// N >= depth of them (a deep record longer than N measures with its own reads), so the first `depth` FFT pops
    /// are the measure read 0 pops. That lane has no measure read 0; FFT read 0 runs before measure read 1 (timing
    /// needs the levels).
    pub fn levels_lane(&self) -> Option<u8> {
        let f = self.fft()?;
        let lane = f.lane();
        (self.measuring() && self.valid_start() == 0 && self.measured(lane) && f.size.n() as u32 >= self.cfg.depth)
            .then_some(lane)
    }

    /// The run measures the Math stream (its result sits in lane 0's slot).
    pub fn measures_math(&self) -> bool {
        self.cfg.measure_math
    }

    /// `lane` is measured: the Math stream with a Math measure source (both channels on), else a channel
    /// that is on; in a run with an FFT take and `meas_age` only the `renew_slot` lane (FFT-run measure thinning).
    pub fn measured(&self, lane: u8) -> bool {
        self.measured_any(lane) && self.thin_slot().is_none_or(|due| due == Some(lane & 1))
    }

    /// `measured` without the FFT-run thinning.
    fn measured_any(&self, lane: u8) -> bool {
        if self.cfg.measure_math { lane == MATH_LANE && lane_on(self.cfg.ch_on, lane) } else { lane < MATH_LANE && self.cfg.ch_on[lane as usize] }
    }

    /// FFT-run measure thinning: Some(the slot measured, None = none) when this run takes an FFT (8K or 16K, not a
    /// skipped one) and has `meas_age`; None = no thinning (8K runs spent 17 ms/run in measure compute).
    fn thin_slot(&self) -> Option<Option<u8>> {
        let age = self.cfg.meas_age.filter(|_| self.fft().is_some())?;
        let base = if self.cfg.measure_math { MATH_LANE } else { 0 };
        Some(renew_slot([self.measured_any(base), self.measured_any(base + 1)], age))
    }

    /// The run renews the published measure result of lane slot `slot` (`lane & 1`): it measures that lane.
    pub fn measure_renews(&self, slot: u8) -> bool {
        let base = if self.cfg.measure_math { MATH_LANE } else { 0 };
        self.measuring() && self.measured(base + (slot & 1))
    }

    /// FFT-run measure thinning: lane slot `slot` is measured but not in this run; it keeps its published values.
    pub fn measure_kept(&self, slot: u8) -> bool {
        let base = if self.cfg.measure_math { MATH_LANE } else { 0 };
        let lane = base + (slot & 1);
        self.measuring() && self.measured_any(lane) && !self.measured(lane)
    }

    /// Measure pops per lane and read: the whole valid part of the record (deep-depth review), K64 65535
    /// (`measure_pops_of`).
    pub fn measure_pops(&self) -> u32 {
        measure_pops_of(self.valid())
    }

    /// One-read measure: lanes whose measure read-0 codes (MEASURE_MAX_POPS bytes each, one arena half per lane) stay
    /// in the arena and are replayed into Timing (Step::Replay) instead of a measure read 1. Only when the arena is
    /// free for them (codes_in_arena): with an FFT in the plan or `arena_busy` no lane keeps own codes (the levels lane
    /// may replay the FFT input codes instead, `fft_codes_lane`; every other measured lane reads twice).
    pub fn ram_lanes(&self) -> [bool; 2] {
        if !self.measuring() || self.valid() > MEASURE_MAX_POPS as u32 || !self.codes_in_arena() {
            return [false; 2];
        }
        // the Math stream keeps its codes in lane 0's half (MATH_LANE)
        if self.cfg.measure_math { [self.measured(MATH_LANE), false] } else { self.cfg.ch_on }
    }

    /// One-read measure: the arena may hold the kept codes (no FFT configured, the arena free at the start).
    /// Follows the configured FFT, not this run's `fft()`: a skipped FFT (cut / roll record) of a deferred carrier
    /// still leaves the arena to the pending FFT (fw-block review B1), so that plan reads twice.
    pub fn codes_in_arena(&self) -> bool {
        self.cfg.fft.is_none() && !self.cfg.arena_busy
    }

    /// Fallback (two FIFO reads cost 16.6 % of the loop rate): the levels lane whose Timing
    /// replays the FFT input codes in the arena (Step::Replay after the FFT read-0 pops) instead of a measure read 1.
    /// Those codes are the measure read-0 samples: levels_lane (N >= depth, window start 0, so depth = N), and an 8K
    /// FFT stores code n as arena point n / 2, part n % 2 (fft_mcu::Run::load, raw_store alike). Not for 16K (its
    /// arena holds the radix-4 first-stage sums, not codes) nor `arena_busy` (the arena is not this run's); a
    /// skipped FFT has no levels lane. The replay runs before compute step 0, which windows the codes in place.
    pub fn fft_codes_lane(&self) -> Option<u8> {
        self.levels_lane().filter(|_| self.fft().is_some_and(|f| f.size == FftSize::K8) && !self.cfg.arena_busy)
    }

    /// The Timing replay of `lane` reads the FFT input codes (`fft_codes_lane`), not kept read-0 codes (`ram_lanes`).
    pub fn replays_fft_codes(&self, lane: u8) -> bool {
        self.fft_codes_lane() == Some(lane)
    }

    fn lanes(&self, purpose: Purpose, read: u8) -> [Option<u8>; 2] {
        let ram = self.ram_lanes();
        // Timing from RAM: the kept read-0 codes or the levels lane's FFT input codes
        let replayed = |l: u8| ram[l as usize & 1] || self.replays_fft_codes(l);
        // the measured lanes: the Math stream (one, MATH_LANE) or the channels that are on
        let measured = if self.cfg.measure_math { [MATH_LANE, MATH_LANE + 1] } else { [0u8, 1] };
        match purpose {
            Purpose::Fft => [self.fft().map(|f| f.lane()), None],
            Purpose::Measure if read == REPLAY => measured.map(|l| (self.measured(l) && replayed(l)).then_some(l)),
            Purpose::Measure => {
                let skip = |l: u8| if read == 0 { self.levels_lane() == Some(l) } else { replayed(l) };
                measured.map(|l| (self.measured(l) && !skip(l)).then_some(l))
            }
            // a paired read: lane 0 pops both FIFOs (fpgamap shadow display step), no CH2 step
            Purpose::Display if self.display_paired => [Some(0), None],
            Purpose::Display => {
                let f = self.display_first & 1;
                [f, f ^ 1].map(|l| self.cfg.ch_on[l as usize].then_some(l))
            }
            Purpose::Decode => [self.decode_part().and(self.cfg.decode).map(|d| d.lane), None],
        }
    }

    fn has_lanes(&self, purpose: Purpose, read: u8) -> bool {
        self.lanes(purpose, read).iter().any(Option::is_some)
    }

    fn pops_per_lane(&self, purpose: Purpose) -> u32 {
        match purpose {
            // MCU interpolation: an INTERP display = its PASS source samples (the MCU interpolates them)
            Purpose::Display => self.display_take().unwrap_or(self.cfg.display).win_len as u32,
            Purpose::Measure => self.measure_pops(),
            Purpose::Fft => self.fft().map_or(0, |f| f.size.n() as u32),
            Purpose::Decode => self.decode_part().map_or(0, |(_, len)| len),
        }
    }

    fn takes(&self) -> ([(Purpose, u8); 8], usize) {
        let mut t = [(Purpose::Display, 0); 8];
        let mut n = 0;
        if self.cfg.ch_on.iter().any(|&on| on) {
            t[n] = (Purpose::Display, 0);
            n += 1;
            // The decode read right after the display read (independent of Measure / FFT / Math)
            if self.decode_part().is_some() {
                t[n] = (Purpose::Decode, 0);
                n += 1;
            }
            if self.measuring() && self.has_lanes(Purpose::Measure, 0) {
                t[n] = (Purpose::Measure, 0);
                n += 1;
            }
        }
        // shared FFT pops: FFT read 0 carries the levels of levels_lane(), so it runs before measure read 1
        let shared = self.levels_lane().is_some() as u8;
        if shared == 1 {
            t[n] = (Purpose::Fft, 0);
            n += 1;
        }
        if self.measuring() {
            // one-read measure: the replay of the lanes with codes in the arena right behind the FFT read-0 pops (the
            // levels of fft_codes_lane are finished, its codes complete), then read 1 from the FIFO for the other
            // lanes. The replay first (early compute start): the FFT input codes are free from its end, so a
            // deferred carrier's compute may start in the READY wait of that measure read 1 (fpgamap shadow: FFT_NEXT
            // is Loaded at the replay's last step). RAM lanes (no FFT) have no FIFO read 1 at all: same order as before.
            if self.has_lanes(Purpose::Measure, REPLAY) {
                t[n] = (Purpose::Measure, REPLAY);
                n += 1;
            }
            for r in 1..MEASURE_READS {
                if self.has_lanes(Purpose::Measure, r) {
                    t[n] = (Purpose::Measure, r);
                    n += 1;
                }
            }
        }
        if let Some(f) = self.fft() {
            for r in shared..f.size.reads() {
                t[n] = (Purpose::Fft, r);
                n += 1;
            }
        }
        // FFT read 0's compute after the replay of its input codes (a deferred compute runs after the plan anyway)
        if self.fft_codes_lane().is_some() && !self.cfg.defer_compute {
            t[n] = (Purpose::Fft, LATE_COMPUTE);
            n += 1;
        }
        (t, n)
    }

    /// A take-list entry that reads the FIFO (not the RAM replay, not the late compute steps).
    fn reads_fifo(read: u8) -> bool {
        read != REPLAY && read != LATE_COMPUTE
    }

    /// The FFT read whose compute steps run after the plan (defer_compute): the last read (`FftSize::reads` - 1; 16K
    /// read 1, its read 0 computes in the plan). None = no deferred compute (or no FFT this run).
    pub fn deferred_read(&self) -> Option<u8> {
        self.fft().filter(|_| self.cfg.defer_compute).map(|f| f.size.reads() - 1)
    }

    /// The pop geometry of one take-list entry, computed once per entry for `take_len` and `step_at`.
    fn read_shape(&self, purpose: Purpose, read: u8) -> ReadShape {
        let per_lane = self.pops_per_lane(purpose);
        // A display read is one Pop per lane (the display step draws a lane's whole read in one call: fpgamap shadow
        // Step::Pop Display, spans::display_lane_at), except a paired PASS / ZIP read: DISPLAY_CHUNK_POPS steps, the
        // display step resumes it (the Math LPF read of a ZIP window: its span + lead, up to u16::MAX)
        let chunk = match purpose {
            Purpose::Display if self.display_paired && self.cfg.display.interp_source().is_none() => DISPLAY_CHUNK_POPS as u32,
            Purpose::Display => per_lane.max(1),
            _ => chunk_pops(purpose, read),
        };
        ReadShape { per_lane, chunk, chunks: per_lane.div_ceil(chunk), lanes: self.lanes(purpose, read) }
    }

    /// Steps of one read: Take (CMD_TAKE / CMD_REWINDOW), WaitReady, Pops (lanes in order, `chunk_pops` each), [FFT
    /// compute steps unless the deferred read (`deferred_read`)], [Release: the last FIFO read only].
    fn take_len(&self, purpose: Purpose, read: u8, last: bool) -> u32 {
        let shape = self.read_shape(purpose, read);
        let (chunks, lanes) = (shape.chunks, shape.lane_count());
        if read == REPLAY {
            return chunks * lanes; // RAM only: no Take, WaitReady, Release
        }
        if read == LATE_COMPUTE {
            return FFT_COMPUTE_STEPS as u32; // arena only
        }
        // FFT read 0 of an fft_codes_lane plan: its compute steps are the LATE_COMPUTE entry
        let late = read == 0 && self.fft_codes_lane().is_some();
        let compute = if purpose == Purpose::Fft && self.deferred_read() != Some(read) && !late {
            FFT_COMPUTE_STEPS as u32
        } else {
            0
        };
        2 + chunks * lanes + compute + last as u32
    }

    fn step_at(&self, pos: u32) -> Step {
        self.step_in(self.take_list(), pos)
    }

    /// `step_at` over the take list `takes` (= `takes()`, the cached `take_list`).
    fn step_in(&self, takes: &[(Purpose, u8)], pos: u32) -> Step {
        let mut p = pos;
        // FIFO reads (not the RAM replay, not the late compute): the first (the display, `takes`) takes the record, the
        // others re-window it, the last releases it; the one replay entry is never first and may stand before a FIFO
        // read (measure read 1 of the other lane, the FFT reads) or after the last one (then before the late compute)
        let last = takes.iter().rposition(|&(_, read)| Self::reads_fifo(read)).unwrap_or(usize::MAX);
        for (i, &(purpose, read)) in takes.iter().enumerate() {
            let len = self.take_len(purpose, read, i == last);
            if p >= len {
                p -= len;
                continue;
            }
            if read == LATE_COMPUTE {
                return Step::Compute { read: 0, step: p as u8 };
            }
            let window = match purpose {
                Purpose::Display => self.display_take(),
                Purpose::Measure => Some(part_window(self.valid_start(), self.pops_per_lane(purpose))),
                Purpose::Fft => self.fft().map(|f| part_window(self.fft_start(f), self.pops_per_lane(purpose))),
                Purpose::Decode => self.decode_part().map(|(start, len)| part_window(start, len)),
            };
            let shape = self.read_shape(purpose, read);
            if read == REPLAY {
                // replay = a RAM lane or the fft_codes_lane (depth = N = 8192): per_lane <= MEASURE_MAX_POPS
                let (lane, first, count) = shape.nth_chunk(p);
                return Step::Replay { lane, first: first as u16, count };
            }
            return match p {
                0 => Step::Take { purpose, window, read, rewindow: i != 0 },
                1 => Step::WaitReady,
                _ if p - 2 < shape.chunks * shape.lane_count() => {
                    let (lane, first, count) = shape.nth_chunk(p - 2);
                    Step::Pop { purpose, lane, first, count, read }
                }
                _ if i == last && p == len - 1 => Step::Release,
                _ => Step::Compute { read, step: (p - 2 - shape.chunks * shape.lane_count()) as u8 },
            };
        }
        // a take wrote a window (measure / FFT record window, an INTERP display's PASS source)
        let wrote = takes.iter().any(|&(purpose, read)| {
            Self::reads_fifo(read) && (purpose != Purpose::Display || self.display_take().is_some())
        });
        if p == 0 && wrote {
            return Step::Restore(self.cfg.display);
        }
        Step::Done
    }
}

/// The pop geometry of one take-list entry: `per_lane` pops per lane in `chunks` chunks of `chunk` pops, over `lanes`.
struct ReadShape {
    per_lane: u32,
    chunk: u32,
    chunks: u32,
    lanes: [Option<u8>; 2],
}

impl ReadShape {
    fn lane_count(&self) -> u32 {
        self.lanes.iter().flatten().count() as u32
    }

    /// The `i`-th chunk of the lanes in order: (lane, first pop, pop count).
    fn nth_chunk(&self, i: u32) -> (u8, u32, u16) {
        let lane = self.lanes.iter().flatten().nth((i / self.chunks) as usize).copied().unwrap_or(0);
        let first = (i % self.chunks) * self.chunk;
        (lane, first, self.chunk.min(self.per_lane - first) as u16)
    }
}

/// `lane` (a channel or `MATH_LANE`: both channels) is on.
const fn lane_on(ch_on: [bool; 2], lane: u8) -> bool {
    if lane == MATH_LANE { ch_on[0] && ch_on[1] } else { ch_on[lane as usize & 1] }
}

/// Test rows T1-T3 (../docs/30-take-plan §5, console `RTAKE?`): one lane's pops of a plain record take, as codes
/// (meas_stream::code): count, CRC-32 of the code bytes (zlib), range, and the steps |c[n] - c[n-1]| > JUMP_CODES
/// (a generator ramp: one per period wrap; any other = a broken record).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TakeStats {
    pub n: u32,
    pub crc: u32,
    pub min: i8,
    pub max: i8,
    pub jumps: u32,
    last: Option<i8>,
}

/// Step between two consecutive codes counted as a jump by TakeStats.
pub const JUMP_CODES: i16 = 8;

impl TakeStats {
    pub const fn new() -> Self {
        TakeStats { n: 0, crc: 0, min: i8::MAX, max: i8::MIN, jumps: 0, last: None }
    }

    pub fn add(&mut self, pops: &[u16]) {
        for &p in pops {
            let c = crate::meas_stream::code(p);
            self.crc = crate::crc::crc32(self.crc, &[c as u8]);
            self.min = self.min.min(c);
            self.max = self.max.max(c);
            if let Some(l) = self.last {
                self.jumps += ((c as i16 - l as i16).abs() > JUMP_CODES) as u32;
            }
            self.last = Some(c);
            self.n += 1;
        }
    }
}

impl Default for TakeStats {
    fn default() -> Self {
        Self::new()
    }
}

/// FFT pacing of the shadow loop (the FFT rate follows the display refresh rate): every loop run of an FFT
/// config carries the FFT take, so each shown frame has its own spectrum and the FFT rate = the run rate; the FFT's
/// cost lowers both together. (Until 12-19 a debt of run time over a 50 ms trace period held the trace at 20/s and
/// gave the FFT the rest: 1 take per 3 runs at 8K, one per MAX_AGE_MS at 16K or a slow timebase.) A run skips the
/// take only for another read that cannot share it (the decode read: app::shadow_loop::may_keep). The pacer keeps
/// the age of the last result for the deferred compute's mode 2 burst (`overdue`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FftPacer {
    /// Run time since the last finished FFT run (saturating).
    since_fft_ms: u32,
}

impl FftPacer {
    /// The FFT result is overdue past this age (a failed or skipped take; deferred compute mode 2 then bursts).
    pub const MAX_AGE_MS: u32 = 500;

    pub const fn new() -> Self {
        FftPacer { since_fft_ms: 0 }
    }

    /// Once per loop pass: whether the loop had an FFT take at the last pass (`was_on`) and has one now (`on`: its
    /// mode's or the FFT view's, fft::view_take). An off -> on edge (`FFT 1`, `SHADOW LOOP FFT ..`) restarts the pacing
    /// (NB fft): the age of an earlier FFT config is not this one's. The caller keeps `was_on` (fw: a static, not a
    /// pacer field: main grew 3.5 KB with one more pacer field, fast-flash margin negative).
    pub fn take_switched(&mut self, was_on: bool, on: bool) {
        if on && !was_on {
            *self = FftPacer::new();
        }
    }

    /// The next run carries the FFT take: every run (see the type).
    pub fn want_fft(&self) -> bool {
        true
    }

    /// The FFT result is older than MAX_AGE_MS (deferred compute, mode 2: a deferred compute runs back to back
    /// inside an active run only then).
    pub fn overdue(&self) -> bool {
        self.since_fft_ms >= Self::MAX_AGE_MS
    }

    /// A run ended (ok or failed) after `run_ms`; `fft_done` = it carried the FFT take AND finished (a failed FFT run
    /// leaves no result to keep).
    pub fn ran(&mut self, run_ms: u32, fft_done: bool) {
        self.since_fft_ms = if fft_done { 0 } else { self.since_fft_ms.saturating_add(run_ms) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cut record with `take_len` elements that ends `after` elements before the end of the record.
    fn cut_part(acq: &Acq, take_len: u16, after: u16) -> crate::start::Partial {
        let (lo, hi) = crate::window::written_until(acq, take_len, after);
        crate::start::Partial::Cut { lo, hi, triggered: true }
    }
    use crate::acq::AcqMode;

    /// A ramp -128..127 twice (one wrap), popped sign-extended in two chunks: n, CRC = zlib of the code bytes in one
    /// go, range, 1 jump; a flipped sample changes the CRC and adds 2 jumps.
    /// The `SHADOWF` `src` names the lane + 1 (it printed 1 for a Math take).
    #[test]
    fn shadowf_src_is_lane_plus_one() {
        let src = |source| FftTake { size: FftSize::K8, source }.summary_src();
        assert_eq!([src(FftSource::Ch1), src(FftSource::Ch2), src(FftSource::Math)], [1, 2, 3]);
    }

    #[test]
    fn take_stats_ramp() {
        let codes: std::vec::Vec<i8> = (0..512).map(|i| (i % 256) as u8 as i8).map(|c| c.wrapping_sub(-128i8)).collect();
        let pops: std::vec::Vec<u16> = codes.iter().map(|&c| c as i16 as u16).collect();
        let mut t = TakeStats::new();
        t.add(&pops[..100]);
        t.add(&pops[100..]);
        let bytes: std::vec::Vec<u8> = codes.iter().map(|&c| c as u8).collect();
        assert_eq!((t.n, t.crc, t.min, t.max, t.jumps), (512, crate::crc::crc32(0, &bytes), -128, 127, 1));
        let mut bad = pops.clone();
        bad[300] = 0x0040;
        let mut u = TakeStats::new();
        u.add(&bad);
        assert_ne!(u.crc, t.crc);
        assert_eq!(u.jumps, 3);
    }

    fn display(win_len: u16) -> Window {
        Window { mode: Mode::Zip(8), win_start: 3500, win_len }
    }

    fn run(plan: &mut Plan) -> ([u32; 3], u32, u32) {
        // (pops per purpose, compute steps, takes)
        let (mut pops, mut compute, mut takes) = ([0u32; 3], 0, 0);
        for _ in 0..10_000 {
            match plan.current() {
                Step::Done => return (pops, compute, takes),
                Step::Pop { purpose: Purpose::Decode, .. } => {}
                Step::Pop { purpose, count, .. } => {
                    assert!(count <= CHUNK_POPS && count > 0);
                    pops[purpose as usize] += count as u32;
                }
                Step::Compute { .. } => compute += 1,
                Step::Take { .. } => takes += 1,
                _ => {}
            }
            plan.done();
        }
        panic!("no Done");
    }

    fn cfg(depth: u32, ch_on: [bool; 2], measure: bool, fft: Option<FftTake>) -> Config {
        Config { display: display(600), depth, ch_on, measure, measure_math: false, fft, defer_compute: false, arena_busy: false, decode: None, meas_age: None }
    }

    /// loop-p99: every Timing step (measure read 1 pops, Step::Replay) is <= TIMING_CHUNK_POPS and the steps of a lane
    /// cover its record contiguously from 0; the other pops keep CHUNK_POPS steps (levels read 0 of a deep record).
    #[test]
    fn timing_steps_bounded() {
        let k8 = Some(FftTake { size: FftSize::K8, source: FftSource::Ch2 });
        let k16 = Some(FftTake { size: FftSize::K16, source: FftSource::Ch1 });
        let cases = [
            (cfg(4000, [true, true], true, None), true),
            (cfg(8192, [true, true], true, k8), true),
            (cfg(32768, [true, true], true, None), false),
            (cfg(32768, [true, false], true, k16), false),
            (cfg(65536, [true, true], true, None), false),
        ];
        for (c, replay) in cases {
            let mut p = Plan::new(c).unwrap();
            let total = p.measure_pops();
            // next expected `first` of the Timing steps per lane, levels pops > TIMING_CHUNK_POPS seen
            let (mut next, mut replays, mut wide_levels) = ([0u32; 3], 0, false);
            while p.current() != Step::Done {
                match p.current() {
                    step @ (Step::Replay { .. } | Step::Pop { purpose: Purpose::Measure, read: 1, .. }) => {
                        let (lane, first, count) = match step {
                            Step::Replay { lane, first, count } => (lane, first as u32, count),
                            Step::Pop { lane, first, count, .. } => (lane, first, count),
                            _ => unreachable!(),
                        };
                        assert!(count > 0 && count <= TIMING_CHUNK_POPS, "{c:?}: {:?}", p.current());
                        assert_eq!(first, next[lane as usize], "{c:?}: {:?}", p.current());
                        next[lane as usize] += count as u32;
                        replays += matches!(p.current(), Step::Replay { .. }) as u32;
                    }
                    Step::Pop { purpose: Purpose::Measure, count, read: 0, .. } => {
                        assert!(count <= CHUNK_POPS);
                        wide_levels |= count > TIMING_CHUNK_POPS;
                    }
                    _ => {}
                }
                p.done();
            }
            for (ch, on) in c.ch_on.iter().enumerate() {
                assert_eq!(next[ch], if *on { total } else { 0 }, "{c:?} lane {ch}");
            }
            assert_eq!(replays > 0, replay, "{c:?}");
            // levels of the FFT-shared plans come from the FFT pops (no measure read 0)
            assert!(wide_levels || c.fft.is_some(), "{c:?}");
        }
    }

    /// The trigger lane first (`set_display_first`, trig_align): the display pops of CH2 come before CH1's, the
    /// same pops otherwise; lane 0 first by default.
    #[test]
    fn display_first_orders_the_display_lanes() {
        let display_lanes = |first: Option<u8>| {
            let mut p = Plan::new(cfg(4000, [true, true], false, None)).unwrap();
            if let Some(l) = first {
                p.set_display_first(l);
            }
            let mut lanes = Vec::new();
            while p.current() != Step::Done {
                if let Step::Pop { purpose: Purpose::Display, lane, count, .. } = p.current() {
                    lanes.push((lane, count));
                }
                p.done();
            }
            lanes
        };
        let plain = display_lanes(None);
        assert_eq!(plain.iter().map(|l| l.0).collect::<Vec<_>>(), [0, 1]);
        assert_eq!(display_lanes(Some(0)), plain);
        let mut swapped = display_lanes(Some(1));
        assert_eq!(swapped.iter().map(|l| l.0).collect::<Vec<_>>(), [1, 0]);
        swapped.reverse();
        assert_eq!(swapped, plain);
    }

    /// MCU interpolation: an INTERP display takes its PASS source (start - 3 - SPARE, ceil(n / i) + 7 + 2 SPARE per lane:
    /// trig_align) and is restored.
    #[test]
    fn interp_display_takes_pass_source() {
        let win = Window { mode: Mode::Interp(10), win_start: 2000 - 8 - 1, win_len: 300 };
        let sp = crate::trig_align::SPARE;
        let src = Window { mode: Mode::Pass, win_start: 2000 - 8 - 1 - 3 - sp as i32, win_len: 37 + 2 * sp };
        assert_eq!(win.interp_source(), Some((src, 10)));
        let mut p = Plan::new(Config { display: win, ..cfg(4000, [true, true], false, None) }).unwrap();
        let mut seen = Vec::new();
        while p.current() != Step::Done {
            seen.push(p.current());
            p.done();
        }
        assert!(seen.contains(&Step::Take { purpose: Purpose::Display, window: Some(src), read: 0, rewindow: false }), "{seen:?}");
        let pops: u32 = seen.iter().map(|s| if let Step::Pop { purpose: Purpose::Display, count, .. } = s { *count as u32 } else { 0 }).sum();
        assert_eq!(pops, 2 * (37 + 2 * sp as u32));
        assert_eq!(*seen.last().unwrap(), Step::Restore(win));
        // PASS / ZIP displays: no source window, no restore
        assert_eq!(display(600).interp_source(), None);
        let mut p = Plan::new(cfg(4000, [true, false], false, None)).unwrap();
        while p.current() != Step::Done {
            assert!(!matches!(p.current(), Step::Restore(_) | Step::Take { window: Some(_), .. }));
            p.done();
        }
    }

    /// `set_display_read` (the Math LPF's read of a ZIP display: PASS, its span + lead) is the display take's
    /// window and pop count, the display window is restored after the run; the display window itself = no write.
    #[test]
    fn display_read_is_taken_and_restored() {
        let win = Window { mode: Mode::Zip(10), win_start: 475, win_len: 600 };
        let read = Window { mode: Mode::Pass, win_start: 475 - 256, win_len: 3000 + 256 };
        let mut p = Plan::new(Config { display: win, ..cfg(4000, [true, true], false, None) }).unwrap();
        p.set_display_read(read);
        let mut seen = Vec::new();
        while p.current() != Step::Done {
            seen.push(p.current());
            p.done();
        }
        assert!(seen.contains(&Step::Take { purpose: Purpose::Display, window: Some(read), read: 0, rewindow: false }), "{seen:?}");
        // A paired read = lane 0 only (it pops both FIFOs), in DISPLAY_CHUNK_POPS steps from index 0 on
        let mut next = 0;
        for s in &seen {
            if let Step::Pop { purpose: Purpose::Display, lane, first, count, .. } = *s {
                assert!(lane == 0 && first == next && count > 0 && count <= DISPLAY_CHUNK_POPS, "{s:?}");
                next += count as u32;
            }
        }
        assert_eq!(next, 3256);
        assert_eq!(*seen.last().unwrap(), Step::Restore(win));
        let mut p = Plan::new(Config { display: win, ..cfg(4000, [true, true], false, None) }).unwrap();
        p.set_display_read(win);
        while p.current() != Step::Done {
            assert!(!matches!(p.current(), Step::Restore(_) | Step::Take { window: Some(_), purpose: Purpose::Display, .. }));
            p.done();
        }
    }

    /// Pops per purpose = window x lanes, measure = depth (<= 8191) x lanes x 2 reads, FFT = N x reads; takes = 1 per read.
    #[test]
    fn totals() {
        // one-read measure: no FFT = read 0 only, timing replays the kept codes
        let mut p = Plan::new(cfg(8000, [true, true], true, None)).unwrap();
        assert_eq!(run(&mut p), ([1200, 16000, 0], 0, 2));
        let k8 = Some(FftTake { size: FftSize::K8, source: FftSource::Ch2 });
        let mut p = Plan::new(cfg(8192, [true, true], true, k8)).unwrap();
        // shared FFT pops (fallback): lane 1 (FFT source) = levels from the FFT pops, timing replayed from the FFT
        // input codes in the arena (no FIFO pops); lane 0 = both measure reads
        assert_eq!(run(&mut p), ([1200, 2 * 8192, 8192], FFT_COMPUTE_STEPS as u32, 4));
        let k16 = Some(FftTake { size: FftSize::K16, source: FftSource::Ch1 });
        let mut p = Plan::new(cfg(16384, [true, false], false, k16)).unwrap();
        assert_eq!(run(&mut p), ([600, 0, 2 * 16384], 2 * FFT_COMPUTE_STEPS as u32, 3));
        // deep-depth K32 dual = the whole record, two FIFO reads per lane, no replay (32768 > MEASURE_MAX_POPS)
        let mut p = Plan::new(cfg(32768, [true, true], true, None)).unwrap();
        assert_eq!(p.ram_lanes(), [false; 2]);
        assert_eq!(run(&mut p), ([1200, 2 * 2 * 32768, 0], 0, 3));
        // K32 + FFT 16K: the FFT pops cover only the first 16384, so no shared levels lane
        let mut p = Plan::new(cfg(32768, [true, false], true, k16)).unwrap();
        assert_eq!(p.levels_lane(), None);
        assert_eq!(run(&mut p), ([600, 2 * 32768, 2 * 16384], 2 * FFT_COMPUTE_STEPS as u32, 5));
        assert_eq!(record_window(65536).win_len, 0xFFFF);
        // deep-depth K64 (one channel = one lane; SINGLE carries the samples on both FIFOs, the plan reads the
        // channel's lane only) = 2 reads x 65535 pops (Levels::MAX_N), CH2 too; with FFT 16K no shared levels lane
        for ch_on in [[true, false], [false, true]] {
            let mut p = Plan::new(cfg(65536, ch_on, true, None)).unwrap();
            assert_eq!((p.measure_pops(), p.ram_lanes()), (65535, [false; 2]));
            assert_eq!(run(&mut p), ([600, 2 * 65535, 0], 0, 3), "{ch_on:?}");
            let mut lanes = std::collections::BTreeSet::new();
            let mut p = Plan::new(cfg(65536, ch_on, true, None)).unwrap();
            while p.current() != Step::Done {
                if let Step::Pop { lane, .. } = p.current() {
                    lanes.insert(lane);
                }
                p.done();
            }
            assert_eq!(lanes.into_iter().collect::<Vec<_>>(), [ch_on[1] as u8], "one lane only");
        }
        let mut p = Plan::new(cfg(65536, [true, false], true, k16)).unwrap();
        assert_eq!(p.levels_lane(), None);
        assert_eq!(run(&mut p), ([600, 2 * 65535, 2 * 16384], 2 * FFT_COMPUTE_STEPS as u32, 5));
    }

    /// A deferred 16K FFT take computes read 0 in the plan (8 Compute steps right behind its pops; read 1
    /// reuses the arena) and defers read 1's: Release directly after read 1's last Pop, no Compute step after it; the
    /// pops and takes are those of the inline plan.
    #[test]
    fn deferred_compute_16k() {
        for (ch_on, measure, src) in [([true, false], false, FftSource::Ch1), ([true, false], true, FftSource::Ch1),
                                      ([true, true], true, FftSource::Ch2), ([true, true], false, FftSource::Ch1)] {
            for depth in [16384, 32768, 65536] {
                let k16 = Some(FftTake { size: FftSize::K16, source: src });
                let c = cfg(depth, ch_on, measure, k16);
                let inline = run(&mut Plan::new(c).unwrap());
                let mut p = Plan::new(Config { defer_compute: true, ..c }).unwrap();
                assert_eq!(p.deferred_read(), Some(1));
                assert_eq!(Plan::new(c).unwrap().deferred_read(), None);
                let mut steps = Vec::new();
                while p.current() != Step::Done {
                    steps.push(p.current());
                    p.done();
                }
                let computes: Vec<_> = steps.iter().filter_map(|s| match s { Step::Compute { read, step } => Some((*read, *step)), _ => None }).collect();
                assert_eq!(computes, (0..FFT_COMPUTE_STEPS).map(|k| (0, k)).collect::<Vec<_>>(), "{c:?}");
                let pops = |r: u8| steps.iter().rposition(|s| matches!(s, Step::Pop { purpose: Purpose::Fft, read, .. } if *read == r)).unwrap();
                let first_compute = steps.iter().position(|s| matches!(s, Step::Compute { .. })).unwrap();
                assert_eq!(first_compute, pops(0) + 1, "{c:?}: read 0 computes right behind its pops");
                assert_eq!(steps[pops(1) + 1], Step::Release, "{c:?}: Release right after read 1's last pop");
                assert!(steps[pops(1) + 1..].iter().all(|s| matches!(s, Step::Release | Step::Restore(_))), "{c:?}");
                let (pops_d, compute_d, takes_d) = run(&mut Plan::new(Config { defer_compute: true, ..c }).unwrap());
                assert_eq!((pops_d, compute_d + FFT_COMPUTE_STEPS as u32, takes_d), inline, "{c:?}");
            }
        }
    }

    /// Deferred FFT compute: a deferred 8K FFT take = the same pops and takes, no Compute step; the FFT pops are followed
    /// by the replay of their codes (the FFT source lane's Timing), that by the re-window of the other lane's measure
    /// read 1 (its READY wait = a compute step of this take, early compute start), the run's one Release right
    /// after the last FIFO pop; arena_busy (no FFT) = no RAM lane, every measured lane reads twice (16K:
    /// `deferred_compute_16k`).
    #[test]
    fn deferred_compute() {
        let k8 = Some(FftTake { size: FftSize::K8, source: FftSource::Ch2 });
        let mut p = Plan::new(Config { defer_compute: true, ..cfg(8192, [true, true], true, k8) }).unwrap();
        let (mut fft_pops_then, mut replay_then, mut last_pop_then, mut prev) = (None, None, None, None);
        for _ in 0..10_000 {
            let s = p.current();
            if let (Some(Step::Pop { purpose: Purpose::Fft, .. }), false) = (prev, matches!(s, Step::Pop { purpose: Purpose::Fft, .. })) {
                fft_pops_then = Some(s);
            }
            if let (Some(Step::Replay { .. }), false) = (prev, matches!(s, Step::Replay { .. })) {
                replay_then = Some(s);
            }
            if let (Some(Step::Pop { .. }), false) = (prev, matches!(s, Step::Pop { .. })) {
                last_pop_then = Some(s);
            }
            assert!(!matches!(s, Step::Compute { .. }), "deferred: no compute step");
            if s == Step::Done {
                break;
            }
            prev = Some(s);
            p.done();
        }
        assert_eq!(fft_pops_then, Some(Step::Replay { lane: 1, first: 0, count: TIMING_CHUNK_POPS }));
        assert!(matches!(replay_then, Some(Step::Take { purpose: Purpose::Measure, read: 1, rewindow: true, .. })), "{replay_then:?}");
        assert_eq!(last_pop_then, Some(Step::Release));
        // lane 1 (FFT source) times from the FFT input codes: lane 0's two measure reads only
        let mut p = Plan::new(Config { defer_compute: true, ..cfg(8192, [true, true], true, k8) }).unwrap();
        assert_eq!(run(&mut p), ([1200, 2 * 8192, 8192], 0, 4));
        // arena busy, no FFT: nothing kept, both lanes = both measure reads (display + 2 measure takes)
        let busy = Plan::new(Config { arena_busy: true, ..cfg(8000, [true, true], true, None) }).unwrap();
        assert_eq!((busy.ram_lanes(), busy.codes_in_arena()), ([false, false], false));
        let mut b = busy;
        assert_eq!(run(&mut b), ([1200, 4 * 8000, 0], 0, 3));
        let one = Plan::new(Config { arena_busy: true, ..cfg(8000, [false, true], true, None) }).unwrap();
        assert_eq!(one.ram_lanes(), [false, false]);
        let mut o = one;
        assert_eq!(run(&mut o), ([600, 2 * 8000, 0], 0, 3));
        let free = Plan::new(cfg(8000, [true, true], true, None)).unwrap();
        assert_eq!((free.ram_lanes(), free.codes_in_arena()), ([true, true], true));
    }

    /// Shared FFT pops + one-read measure (replays listed as (Measure, REPLAY, lanes)): (takes in order as (purpose, read, lanes), levels lane). The levels lane has no measure
    /// read 0 take (none at all when it is the only lane on), FFT read 0 runs before measure read 1; without
    /// measure or FFT the order is unchanged (FFT source off = refused by Plan::new).
    fn take_list(c: Config) -> (Vec<(Purpose, u8, Vec<u8>)>, Option<u8>) {
        let mut p = Plan::new(c).unwrap();
        let mut v: Vec<(Purpose, u8, Vec<u8>)> = Vec::new();
        while p.current() != Step::Done {
            match p.current() {
                Step::Take { purpose, read, .. } => v.push((purpose, read, Vec::new())),
                Step::Pop { lane, first: 0, .. } => v.last_mut().unwrap().2.push(lane),
                Step::Replay { lane, first: 0, .. } => {
                    if v.last().is_none_or(|t| t.1 != REPLAY) {
                        v.push((Purpose::Measure, REPLAY, Vec::new()));
                    }
                    v.last_mut().unwrap().2.push(lane)
                }
                _ => {}
            }
            p.done();
        }
        (v, p.levels_lane())
    }

    /// Walk of a roll plan over a simulated record (`record[i]` = the code of sample i): `take_len` is given at the first
    /// READY like the fw, the pops are read from the record at the window of their take. Returns (measure read-0 levels
    /// of lane 0, measure pops, FFT take windows, FFT pops).
    fn roll_walk(acq: &Acq, take_len: u16, record: &[u8], fft: Option<FftTake>) -> (Option<crate::meas_stream::LevelResult>, u32, Vec<Window>, u32) {
        let c = Config { display: Window { mode: Mode::Pass, win_start: 0, win_len: 600 }, depth: acq.depth.samples(),
                         ch_on: [true, false], measure: true, fft, measure_math: false, defer_compute: false, arena_busy: false, decode: None, meas_age: None };
        let mut plan = Plan::new(c).unwrap();
        let (mut win, mut levels, mut m_pops, mut f_wins, mut f_pops) = (None, crate::meas_stream::Levels::default(), 0, Vec::new(), 0);
        while plan.current() != Step::Done {
            match plan.current() {
                Step::Take { purpose, window, .. } => {
                    win = window;
                    if let (Purpose::Fft, Some(w)) = (purpose, window) {
                        f_wins.push(w);
                    }
                }
                Step::WaitReady => plan.set_roll_take_len(acq, take_len),
                Step::Pop { purpose: Purpose::Measure, lane: 0, first, count, read: 0 } => {
                    let at = win.unwrap().win_start as usize + first as usize;
                    let pops: Vec<u16> = record[at..at + count as usize].iter().map(|&c| c as u16).collect();
                    levels.add(&pops);
                    m_pops += count as u32;
                }
                Step::Pop { purpose: Purpose::Fft, count, .. } => f_pops += count as u32,
                _ => {}
            }
            plan.done();
        }
        (levels.finish(), m_pops, f_wins, f_pops)
    }

    /// Measure: a roll record is measured over its written part only (the last domain x take_len samples);
    /// the stale part (here code 100: pk-pk would be ~100) is never read; nothing written = no measure take at all.
    #[test]
    fn roll_measure_reads_the_written_part_only() {
        let a = Acq { tb: crate::acq::ROLL_FROM_TB, depth: crate::acq::Depth::K32, ch_on: [true, true], mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 };
        let depth = a.depth.samples() as usize;
        for take_len in [0u16, 1, 700, 9_000, 20_000, 32_768, 0xFFFF] {
            let filled = a.roll_filled(take_len) as usize;
            let record: Vec<u8> = (0..depth).map(|i| if i < depth - filled { 100 } else { [255u8, 0, 1][i % 3] }).collect();
            let (levels, pops, _, _) = roll_walk(&a, take_len, &record, None);
            assert_eq!(pops as usize, measure_pops_of(filled as u32) as usize, "take_len {take_len}");
            match levels {
                None => assert_eq!(filled, 0, "take_len {take_len}"),
                Some(l) => {
                    assert!(filled >= 1);
                    assert!(l.max < 100, "stale sample measured: take_len {take_len} {l:?}");
                    assert_eq!(l.n as usize, filled.min(measure_pops_of(depth as u32) as usize), "take_len {take_len}");
                }
            }
        }
        // a record that is not roll (TAKE_LEN never given): the whole record, window start 0
        let c = cfg(depth as u32, [true, false], true, None);
        let mut plan = Plan::new(c).unwrap();
        let mut starts = Vec::new();
        while plan.current() != Step::Done {
            if let Step::Take { purpose: Purpose::Measure, window: Some(w), .. } = plan.current() {
                starts.push((w.win_start, w.win_len));
            }
            plan.done();
        }
        assert_eq!(starts[0], (0, depth as u16), "the whole record from sample 0");
    }

    /// FFT: on a roll record the FFT takes the newest N samples (window start depth - N) and only when N are
    /// written; a shorter written part skips the FFT (fft_skipped). A non-roll record reads from sample 0.
    #[test]
    fn roll_fft_takes_the_newest_n_when_written() {
        let a = Acq { tb: crate::acq::ROLL_FROM_TB, depth: crate::acq::Depth::K32, ch_on: [true, true], mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 };
        let depth = a.depth.samples();
        let fft = Some(FftTake { size: FftSize::K8, source: FftSource::Ch1 });
        let record = vec![1u8; depth as usize];
        for (take_len, expect_fft) in [(0u16, false), (8_191, false), (8_192, true), (20_000, true), (0xFFFF, true)] {
            let (_, _, wins, pops) = roll_walk(&a, take_len, &record, fft);
            if expect_fft {
                assert_eq!((wins.len(), pops), (1, 8192), "take_len {take_len}");
                assert_eq!((wins[0].win_start, wins[0].win_len), ((depth - 8192) as i32, 8192), "take_len {take_len}");
            } else {
                assert_eq!((wins.len(), pops), (0, 0), "take_len {take_len}");
            }
            let mut plan = Plan::new(cfg_roll(&a, fft)).unwrap();
            plan.set_roll_take_len(&a, take_len);
            assert_eq!(plan.fft_skipped(), !expect_fft, "take_len {take_len}");
        }
        let mut plan = Plan::new(cfg(depth, [true, false], false, fft)).unwrap();
        let mut starts = Vec::new();
        while plan.current() != Step::Done {
            if let Step::Take { purpose: Purpose::Fft, window: Some(w), .. } = plan.current() {
                starts.push(w.win_start);
            }
            plan.done();
        }
        assert_eq!(starts, [0], "not roll: the first N samples");
    }

    fn cfg_roll(a: &Acq, fft: Option<FftTake>) -> Config {
        Config { display: display(600), depth: a.depth.samples(), ch_on: [true, false], measure: true, measure_math: false, fft, defer_compute: false, arena_busy: false, decode: None, meas_age: None }
    }

    /// Measure and FFT of a held non-roll deep record cut by a stop request read only its written samples
    /// (`window::cut_samples` [lo, hi), the rule of the display / screen / CSV mask). Table K32 DUAL, K32 PEAK and K64
    /// SINGLE x take_short 0 / half the post part / saturated x take_len full / half / 9000 / 1000 / 0, FFT off / 8K /
    /// 16K: the plan walked like the fw (set_cut at the display take's READY), every pop (measure reads 0 and 1, both
    /// lanes; FFT reads) of a simulated record whose stale samples are code 100 lies in [lo, hi), the measure levels
    /// never see 100, the measure pops = the written part (K64: at most 65535), the FFT = the newest N written samples
    /// [hi - N, hi) when N are written, else skipped; a complete record reads as before (measure and FFT from 0).
    /// Records that fit one slot (S16K DUAL / SINGLE / PEAK, K32 SINGLE) are not deep: no cut
    /// (`cut_samples` None), set_cut leaves the plan whole (the same steps as without it) and no FFT is skipped.
    #[test]
    fn cut_deep_record_reads_the_written_part_only() {
        use crate::acq::Depth;
        let k32 = Acq { tb: 10, depth: Depth::K32, ch_on: [true, true], mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 };
        let k32p = Acq { tb: 16, depth: Depth::K32, ch_on: [true, true], mode: AcqMode::Peak, split: 0, seg_choice: 0, lp: 0 };
        let k64 = Acq { tb: 10, depth: Depth::K64, ch_on: [true, false], mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 };
        let (mut cases, mut cut_ffts) = (0, 0);
        for a in [k32, k32p, k64] {
            assert!(a.deep() && !a.roll(crate::acq::Sweep::Normal, false), "{a:?}");
            let depth = a.depth.samples();
            let dom = a.sample_dom();
            let cap = (depth / dom) as u16;
            let post = (depth as i64 - a.trig_sample() as i64) as u32 / dom;
            for short in [0u16, (post / 2) as u16, 0xFFFF] {
                for len in [cap, cap / 2, 9000, 1000, 0] {
                    let (lo, hi) = crate::window::written_until(&a, len, short);
                    let hi = hi.clamp(0, depth as i32) as u32;
                    let lo = lo.clamp(0, hi as i32) as u32;
                    let record: Vec<u8> =
                        (0..depth).map(|i| if i < lo || i >= hi { 100 } else { [255u8, 0, 1][i as usize % 3] }).collect();
                    for fft in [None, Some(FftSize::K8), Some(FftSize::K16)] {
                        let fft = fft.map(|size| FftTake { size, source: FftSource::Ch1 });
                        let ctx = std::format!("{a:?} len {len} short {short} [{lo}, {hi}) fft {fft:?}");
                        let c = Config { display: display(600), depth, ch_on: a.ch_on, measure: true, measure_math: false, fft, defer_compute: false,
                                         arena_busy: false, decode: None, meas_age: None };
                        let mut plan = Plan::new(c).unwrap();
                        let (mut win, mut levels) = (None, [crate::meas_stream::Levels::default(), crate::meas_stream::Levels::default()]);
                        let (mut m_pops, mut f_wins, mut f_pops) = ([[0u32; 2]; 2], Vec::new(), 0u32);
                        while plan.current() != Step::Done {
                            match plan.current() {
                                Step::Take { purpose, window, .. } => {
                                    win = if purpose == Purpose::Display { None } else { window };
                                    if let (Purpose::Fft, Some(w)) = (purpose, window) {
                                        f_wins.push(w);
                                    }
                                }
                                Step::WaitReady => plan.set_cut(&a, cut_part(&a, len, short)),
                                Step::Pop { purpose: Purpose::Display, .. } => {}
                                Step::Pop { purpose, lane, first, count, read } => {
                                    let at = win.unwrap().win_start as u32 + first;
                                    assert!(at >= lo && at + count as u32 <= hi, "{ctx}: {purpose:?} pops [{at}, +{count}) stale");
                                    if purpose == Purpose::Measure {
                                        m_pops[read.min(1) as usize][lane as usize] += count as u32;
                                        if read == 0 {
                                            let pops: Vec<u16> = record[at as usize..][..count as usize].iter().map(|&c| c as u16).collect();
                                            levels[lane as usize].add(&pops);
                                        }
                                    } else {
                                        f_pops += count as u32;
                                    }
                                }
                                _ => {}
                            }
                            plan.done();
                        }
                        let valid = hi - lo;
                        let complete = (lo, hi) == (0, depth);
                        // measure: lanes read from the FIFO (a RAM replay lane / the FFT levels lane are not in m_pops)
                        for l in [levels[0].finish(), levels[1].finish()].into_iter().flatten() {
                            assert!(l.max < 100 || complete, "{ctx}: stale sample measured {l:?}");
                        }
                        for reads in m_pops {
                            for p in reads {
                                assert!(p == 0 || p == measure_pops_of(valid), "{ctx}: measure pops {p}");
                            }
                        }
                        if valid == 0 {
                            assert_eq!(m_pops, [[0; 2]; 2], "{ctx}: nothing written, no measure read");
                        }
                        match fft {
                            Some(f) if valid >= f.size.n() as u32 => {
                                let start = if complete { 0 } else { hi - f.size.n() as u32 };
                                assert!(f_wins.iter().all(|w| (w.win_start, w.win_len) == (start as i32, f.size.n())), "{ctx}: {f_wins:?}");
                                assert_eq!(f_pops, f.size.n() as u32 * f.size.reads() as u32, "{ctx}");
                                cut_ffts += !complete as u32;
                            }
                            Some(_) => {
                                assert_eq!((f_wins.len(), f_pops), (0, 0), "{ctx}: FFT of fewer than N written samples");
                                assert!(plan.fft_skipped(), "{ctx}");
                            }
                            None => assert!(f_wins.is_empty(), "{ctx}"),
                        }
                        cases += 1;
                    }
                }
            }
        }
        assert_eq!(cases, 3 * 3 * 5 * 3);
        assert!(cut_ffts > 0, "no FFT of a cut record: the FFT rows check nothing");
        // Records that fit one slot are never deep (S16K DUAL / SINGLE / PEAK, K32 SINGLE)
        let single = |depth| {
            (0..crate::acq::TIMEBASES as u8).map(|tb| Acq { tb, depth, ch_on: [true, false], mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 })
                .find(|a| a.regs().interleave).unwrap()
        };
        let s16p = Acq { tb: 16, depth: Depth::S16K, ch_on: [true, true], mode: AcqMode::Peak, split: 0, seg_choice: 0, lp: 0 };
        assert!(s16p.peak_active(), "{s16p:?}");
        let slot_fit = [Acq { tb: 10, depth: Depth::S16K, ch_on: [true, true], mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 }, single(Depth::S16K), s16p,
                        single(Depth::K32)];
        let mut slot_cases = 0;
        for a in slot_fit {
                    if a.may_be_cut() {
                        continue; // K32 SINGLE fills its ring: its last sample can be missing
                    }
            assert!(!a.deep(), "{a:?}");
            let depth = a.depth.samples();
            let dom = a.sample_dom();
            let cap = (depth / dom) as u16;
            let post = (depth as i64 - a.trig_sample() as i64) as u32 / dom;
            for short in [0u16, (post / 2) as u16, 0xFFFF] {
                for len in [cap, cap / 2, 9000, 1000, 0] {
                    assert!(!a.deep(), "{a:?} len {len} short {short}");
                    for fft in [None, Some(FftSize::K8), Some(FftSize::K16)] {
                        let fft = fft.map(|size| FftTake { size, source: FftSource::Ch1 });
                        let c = Config { display: display(600), depth, ch_on: a.ch_on, measure: true, measure_math: false, fft, defer_compute: false,
                                         arena_busy: false, decode: None, meas_age: None };
                        let walk = |cut: bool| {
                            let mut plan = Plan::new(c).unwrap();
                            let mut steps = Vec::new();
                            while plan.current() != Step::Done {
                                if cut && plan.current() == Step::WaitReady {
                                    let taken = crate::window::TakenRecord { len, start: 0, reference: short & 0x7FFF, triggered: true };
                                    crate::start::Partial::of(&a, false, || taken).set_plan(&mut plan, &a);
                                }
                                steps.push(plan.current());
                                plan.done();
                            }
                            (steps, plan.valid, plan.fft_skipped())
                        };
                        let (whole, cut) = (walk(false), walk(true));
                        let ctx = std::format!("{a:?} len {len} short {short} fft {fft:?}");
                        assert_eq!(cut, whole, "{ctx}: set_cut changed the plan");
                        assert_eq!((cut.1, cut.2), (None, false), "{ctx}: cut or FFT skipped");
                        slot_cases += 1;
                    }
                }
            }
        }
        assert_eq!(slot_cases, 3 * 3 * 5 * 3); // S16K DUAL, SINGLE, PEAK
        // a record that is not deep: its part changes nothing
        let k4 = Acq { tb: 10, depth: Depth::K4, ch_on: [true, true], mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 };
        let mut plan = Plan::new(cfg(4096, [true, true], true, None)).unwrap();
        plan.done();
        crate::start::Partial::of(&k4, false, || unreachable!()).set_plan(&mut plan, &k4);
        assert_eq!((plan.valid, plan.measure_pops()), (None, 4096));
    }

    #[test]
    fn shared_levels_pops() {
        use Purpose::{Display as D, Fft as F, Measure as M};
        let k8b = Some(FftTake { size: FftSize::K8, source: FftSource::Ch2 });
        let k16a = Some(FftTake { size: FftSize::K16, source: FftSource::Ch1 });
        const R: u8 = REPLAY;
        // Fallback: the levels lane's timing = a replay of the FFT input codes right behind the FFT read (before the
        // other lane's measure read 1: the codes are free for the compute from the replay's end)
        assert_eq!(take_list(cfg(8192, [true, true], true, k8b)),
                   (vec![(D, 0, vec![0, 1]), (M, 0, vec![0]), (F, 0, vec![1]), (M, R, vec![1]), (M, 1, vec![0])], Some(1)));
        assert_eq!(take_list(cfg(8192, [false, true], true, k8b)),
                   (vec![(D, 0, vec![1]), (F, 0, vec![1]), (M, R, vec![1])], Some(1)));
        assert_eq!(take_list(cfg(16384, [true, false], true, k16a)),
                   (vec![(D, 0, vec![0]), (F, 0, vec![0]), (M, 1, vec![0]), (F, 1, vec![0])],
                    Some(0)), "16384 > MEASURE_MAX_POPS: whole record, read 1 from the FIFO (no replay)");
        let k8a = Some(FftTake { size: FftSize::K8, source: FftSource::Ch1 });
        assert_eq!(take_list(cfg(8192, [true, true], true, k8a)),
                   (vec![(D, 0, vec![0, 1]), (M, 0, vec![1]), (F, 0, vec![0]), (M, R, vec![0]), (M, 1, vec![1])], Some(0)));
        // arena busy: no FFT input codes of this run to replay, read 1 from the FIFO
        assert_eq!(take_list(Config { arena_busy: true, ..cfg(8192, [true, true], true, k8a) }),
                   (vec![(D, 0, vec![0, 1]), (M, 0, vec![1]), (F, 0, vec![0]), (M, 1, vec![0, 1])], Some(0)));
        // no FFT: read 0 of both lanes, both replayed from the arena
        assert_eq!(take_list(cfg(8192, [true, true], true, None)),
                   (vec![(D, 0, vec![0, 1]), (M, 0, vec![0, 1]), (M, R, vec![0, 1])], None));
        assert!(Plan::new(cfg(8192, [true, true], true, None)).unwrap().codes_in_arena());
        assert_eq!(Plan::new(cfg(8192, [true, true], true, k8a)).unwrap().ram_lanes(), [false, false]);
        assert_eq!(take_list(cfg(8192, [true, true], false, k8b)), (vec![(D, 0, vec![0, 1]), (F, 0, vec![1])], None));
    }

    /// Order: the display take first (CMD_TAKE), before any window write; every later read re-windows the claimed
    /// record (no Release in between); one Release, then Restore last.
    #[test]
    fn order_and_restore() {
        let k16 = Some(FftTake { size: FftSize::K16, source: FftSource::Ch1 });
        let mut p = Plan::new(cfg(16384, [true, true], true, k16)).unwrap();
        assert!(matches!(p.current(), Step::Take { purpose: Purpose::Display, window: None, rewindow: false, .. }));
        let (mut claimed, mut written, mut last) = (false, false, Step::Done);
        let (mut first_take, mut releases) = (true, 0);
        while p.current() != Step::Done {
            let s = p.current();
            match s {
                Step::Take { purpose, window, rewindow, .. } => {
                    assert_eq!(claimed, rewindow, "CMD_TAKE unclaimed only, CMD_REWINDOW claimed only");
                    assert_eq!(releases, 0);
                    if first_take {
                        assert_eq!((purpose, window), (Purpose::Display, None));
                        first_take = false;
                    }
                    if let Some(w) = window {
                        assert_eq!((w.mode, w.win_start), (Mode::Pass, 0));
                        written = true;
                    }
                    claimed = true;
                }
                Step::Pop { .. } | Step::WaitReady | Step::Compute { .. } => assert!(claimed),
                Step::Release => {
                    claimed = false;
                    releases += 1;
                }
                _ => {}
            }
            last = s;
            p.done();
        }
        assert!(written && !claimed && releases == 1);
        assert_eq!(last, Step::Restore(display(600)));
    }

    /// The configs of every plan the tests walk exhaustively (those Plan::new accepts).
    fn every_plan() -> Vec<Config> {
        let mut v = Vec::new();
        for depth in [4000, 8000, 8192, 16384, 32768, 65536] {
            for ch_on in [[true, true], [true, false], [false, true]] {
                for measure in [false, true] {
                    for fft in [None, Some(FftSize::K8), Some(FftSize::K16)] {
                        for (defer_compute, arena_busy) in [(false, false), (true, false), (false, true)] {
                            for source_ch2 in [false, true] {
                                let fft = fft.map(|size| FftTake { size, source: FftSource::channel(source_ch2) });
                                let c = Config { defer_compute, arena_busy, ..cfg(depth, ch_on, measure, fft) };
                                if Plan::new(c).is_ok() {
                                    v.push(c);
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(v.len() > 100, "{}", v.len());
        v
    }

    /// Every plan: exactly one CMD_TAKE (the first step, unclaimed), CMD_REWINDOW for every later
    /// FIFO read (claimed), exactly one Release (after the last pop, before any Replay of the end / Restore).
    #[test]
    fn one_take_one_release_everywhere() {
        for c in every_plan() {
            let mut p = Plan::new(c).unwrap();
            let (mut takes, mut rewindows, mut waits, mut releases, mut claimed, mut pops_after) = (0, 0, 0, 0, false, 0);
            while p.current() != Step::Done {
                match p.current() {
                    Step::Take { rewindow, .. } => {
                        assert_eq!(rewindow, claimed, "{c:?}");
                        if rewindow { rewindows += 1 } else { takes += 1 }
                        claimed = true;
                    }
                    Step::Release => {
                        releases += 1;
                        claimed = false;
                    }
                    Step::Pop { .. } => pops_after += (releases > 0) as u32,
                    Step::WaitReady => waits += 1,
                    _ => {}
                }
                p.done();
            }
            assert_eq!((takes, rewindows, releases, pops_after, claimed), (1, waits - 1, 1, 0, false), "{c:?}");
        }
    }

    /// The owner table over all 8 inputs; a REF borrow only while the arena is free.
    #[test]
    fn arena_owner_table() {
        use Owner::*;
        for i in 0..8u8 {
            let (run, deferred, raw) = (i & 1 != 0, i & 2 != 0, i & 4 != 0);
            let want = if deferred { DeferredFft } else if run { Run } else if raw { RawFft } else { Free };
            let owner = arena_owner(run, deferred, raw);
            assert_eq!(owner, want, "{run} {deferred} {raw}");
            assert_eq!(owner.ref_borrow().is_ok(), owner == Free, "{owner:?}");
            assert_eq!(owner == Free, !run && !deferred && !raw);
        }
    }

    /// Per lane of a walked plan: (measure read 0 pops, measure read 1 pops, FFT read 0 pops, replayed codes).
    fn lane_reads(c: Config) -> [[u32; 4]; 2] {
        lane_reads_with(c, |_| {}).1
    }

    /// `lane_reads` of a plan walked like the fw: `at_ready` runs at every WaitReady (set_cut / set_roll_take_len; the
    /// plan ignores calls past the display take's READY). Returns the plan at its end (valid part set) and the reads.
    fn lane_reads_with(c: Config, mut at_ready: impl FnMut(&mut Plan)) -> (Plan, [[u32; 4]; 2]) {
        let mut p = Plan::new(c).unwrap();
        let mut n = [[0u32; 4]; 2];
        while p.current() != Step::Done {
            if p.current() == Step::WaitReady {
                at_ready(&mut p);
            }
            match p.current() {
                Step::Pop { purpose: Purpose::Measure, lane, count, read, .. } => n[lane as usize][read as usize] += count as u32,
                Step::Pop { purpose: Purpose::Fft, lane, count, read: 0, .. } => n[lane as usize][2] += count as u32,
                Step::Replay { lane, count, .. } => n[lane as usize][3] += count as u32,
                _ => {}
            }
            p.done();
        }
        (p, n)
    }

    /// The valid-part setters the fw calls at the display take's READY: none (whole record), a roll record with 1000
    /// written samples, a cut K32 deep record (take_len 1000, take_short 0).
    fn ready_setters() -> [(&'static str, fn(&mut Plan)); 3] {
        use crate::acq::Depth;
        fn whole(_: &mut Plan) {}
        fn roll(p: &mut Plan) {
            p.set_roll_take_len(&Acq { tb: crate::acq::ROLL_FROM_TB, depth: Depth::K32, ch_on: [true, true], mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 }, 1000)
        }
        fn cut(p: &mut Plan) {
            let acq = Acq { tb: 10, depth: Depth::K32, ch_on: [true, true], mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 };
            p.set_cut(&acq, cut_part(&acq, 1000, 0))
        }
        [("whole", whole), ("roll", roll), ("cut", cut)]
    }

    /// Fw-block every plan with an FFT whose FFT a roll / cut record skips (fewer than N valid samples;
    /// a deferred carrier's arena is then owned by the pending FFT): no RAM lane, no replay, and each measured lane reads
    /// measure read 0 and read 1 from the FIFO, measure_pops() each.
    #[test]
    fn skipped_fft_plans_measure_twice() {
        let mut plans = 0;
        for c in every_plan().into_iter().filter(|c| c.fft.is_some()) {
            for (name, set) in ready_setters() {
                let (p, reads) = lane_reads_with(c, set);
                if !p.fft_skipped() {
                    continue;
                }
                assert_eq!(p.ram_lanes(), [false; 2], "{name} {c:?}");
                for (lane, [m0, m1, _, replay]) in reads.into_iter().enumerate() {
                    assert_eq!(replay, 0, "{name} {c:?} lane {lane}");
                    if c.measure && c.ch_on[lane] {
                        assert_eq!((m0, m1), (p.measure_pops(), p.measure_pops()), "{name} {c:?} lane {lane}");
                    }
                }
                plans += 1;
            }
        }
        assert!(plans > 50, "{plans}");
    }

    /// The levels lane of a walked plan replays the FFT input codes (fallback), decided from the
    /// config, not from `fft_codes_lane`: an unskipped 8K FFT (its arena holds codes; 16K holds first-stage sums), the
    /// arena not busy, and `lane` is the levels lane (measure on, N >= depth, window start 0).
    fn fft_codes_expected(c: &Config, p: &Plan, lane: usize) -> bool {
        !p.fft_skipped() && c.fft.is_some_and(|f| f.size == FftSize::K8) && !c.arena_busy && p.levels_lane() == Some(lane as u8)
    }

    /// Fw-block fallback: every plan, cut / roll / whole: a lane replays only when the arena holds
    /// its codes: the kept read-0 codes (codes_in_arena: no FFT configured, arena not busy) or, for the levels lane of
    /// an unskipped 8K FFT, the FFT input codes (then exactly measure_pops() of them).
    #[test]
    fn replay_only_from_codes_in_arena() {
        let (mut kept, mut fft_codes) = (0, 0);
        for c in every_plan() {
            for (name, set) in ready_setters() {
                let (p, reads) = lane_reads_with(c, set);
                for (lane, l) in reads.iter().enumerate() {
                    let replay = l[3];
                    let from_fft = fft_codes_expected(&c, &p, lane);
                    assert!(replay == 0 || p.codes_in_arena() || from_fft, "{name} {c:?} lane {lane}");
                    if from_fft {
                        assert_eq!(replay, p.measure_pops(), "{name} {c:?} lane {lane}");
                    }
                    kept += (replay > 0 && p.codes_in_arena()) as u32;
                    fft_codes += (replay > 0 && from_fft) as u32;
                }
            }
        }
        assert!(kept > 0 && fft_codes > 0, "{kept} {fft_codes}");
    }

    /// Fallback, every plan with measure on and a levels lane: that lane times from the FFT input codes
    /// when the arena holds them (8K, not busy): no measure read 0 or 1 from the FIFO, its levels from the shared FFT
    /// read-0 pops, measure_pops() codes replayed; the other measured lane reads 0 and 1 from the FIFO. A 16K FFT or
    /// a busy arena keeps the levels lane's FIFO read 1.
    #[test]
    fn levels_lane_times_from_fft_codes() {
        let (mut replayed, mut fifo) = (0, 0);
        for c in every_plan().into_iter().filter(|c| c.measure) {
            let p = Plan::new(c).unwrap();
            let Some(levels) = p.levels_lane() else { continue };
            let total = p.measure_pops();
            for (lane, [m0, m1, f0, replay]) in lane_reads(c).into_iter().enumerate() {
                if !c.ch_on[lane] {
                    continue;
                }
                if lane as u8 != levels {
                    assert_eq!((m0, m1, replay), (total, total, 0), "{c:?} other lane {lane}");
                } else if fft_codes_expected(&c, &p, lane) {
                    assert!(f0 >= total, "{c:?} lane {lane}: FFT read 0 {f0}");
                    assert_eq!((m0, m1, replay), (0, 0, total), "{c:?} levels lane {lane}");
                    replayed += 1;
                } else {
                    assert!(f0 >= total, "{c:?} lane {lane}: FFT read 0 {f0}");
                    assert_eq!((m0, m1, replay), (0, total, 0), "{c:?} levels lane {lane} (16K / busy)");
                    fifo += 1;
                }
            }
        }
        assert!(replayed > 0 && fifo > 0, "{replayed} {fifo}");
    }

    /// Fallback, every plan cut / roll / whole whose levels lane replays the FFT input codes: the Replay steps
    /// of that lane are one block right behind the last FFT read-0 pop (its levels finished, the codes complete) and
    /// before the first Compute step (compute step 0 windows the arena in place); a deferred carrier has no Compute
    /// step in its plan. Early compute start: a second measured lane's read 1 (its Take + READY wait) comes
    /// after the block, so the codes are free in that wait; no FFT pop follows the block (the arena is not rewritten).
    #[test]
    fn fft_codes_replay_between_fft_pops_and_compute() {
        let (mut plans, mut waits) = (0, 0);
        for c in every_plan().into_iter().filter(|c| c.measure) {
            for (name, set) in ready_setters() {
                let mut p = Plan::new(c).unwrap();
                let mut steps = Vec::new();
                while p.current() != Step::Done {
                    if p.current() == Step::WaitReady {
                        set(&mut p);
                    }
                    steps.push(p.current());
                    p.done();
                }
                let Some(lane) = (0..2).find(|&l| fft_codes_expected(&c, &p, l)).map(|l| l as u8) else { continue };
                let pos = |f: &dyn Fn(&Step) -> bool| steps.iter().enumerate().filter(|(_, s)| f(s)).map(|(i, _)| i).collect::<Vec<_>>();
                let fft_pops = pos(&|s| matches!(s, Step::Pop { purpose: Purpose::Fft, read: 0, .. }));
                let replays = pos(&|s| matches!(s, Step::Replay { lane: l, .. } if *l == lane));
                let computes = pos(&|s| matches!(s, Step::Compute { .. }));
                assert!(!fft_pops.is_empty() && !replays.is_empty(), "{name} {c:?}");
                assert!(fft_pops.last() < replays.first(), "{name} {c:?}: replay before the FFT pops end");
                // behind the FFT pops: only the Release when the FFT read is the run's last FIFO read (one lane on)
                let between = &steps[fft_pops.last().unwrap() + 1..replays[0]];
                assert!(between.is_empty() || (between == [Step::Release] && c.ch_on != [true, true]), "{name} {c:?}: {between:?}");
                assert_eq!(replays, (replays[0]..=*replays.last().unwrap()).collect::<Vec<_>>(), "{name} {c:?}: one block");
                let waits_after = steps[*replays.last().unwrap()..].iter().filter(|s| **s == Step::WaitReady).count();
                assert_eq!(waits_after, (c.ch_on == [true, true]) as usize, "{name} {c:?}: the other lane's measure read 1 wait");
                waits += waits_after;
                assert_eq!(computes.is_empty(), c.defer_compute, "{name} {c:?}");
                if let Some(&first) = computes.first() {
                    assert!(*replays.last().unwrap() < first, "{name} {c:?}: compute before the replay");
                    assert_eq!(computes.len(), FFT_COMPUTE_STEPS as usize, "{name} {c:?}");
                }
                plans += 1;
            }
        }
        // depth 8192 x (CH1+CH2 source A / B, CH1 only, CH2 only) x defer off / on, whole records only (the roll / cut
        // setters leave fewer than N valid samples: FFT skipped)
        assert_eq!((plans, waits), (8, 4));
    }

    /// Fallback, every plan with measure on and an FFT or arena_busy: no RAM lane, and each
    /// measured lane gets both measure reads (read 0 = its own measure read, or for the levels lane the shared FFT read
    /// 0 pops: the same record samples); read 1 from the FIFO, except the levels lane whose arena holds the FFT input
    /// codes (`fft_codes_expected`): there read 1 = the replay of those codes.
    #[test]
    fn fft_or_busy_plans_measure_twice() {
        let mut plans = 0;
        for c in every_plan().into_iter().filter(|c| c.measure && (c.fft.is_some() || c.arena_busy)) {
            let p = Plan::new(c).unwrap();
            assert_eq!(p.ram_lanes(), [false; 2], "{c:?}");
            let total = p.measure_pops();
            for (lane, [m0, m1, f0, replay]) in lane_reads(c).into_iter().enumerate() {
                if !c.ch_on[lane] {
                    continue;
                }
                let read0 = if p.levels_lane() == Some(lane as u8) { (m0, f0 >= total) } else { (m0, m0 == total) };
                assert!(read0.1, "{c:?} lane {lane}: read 0 {read0:?} {f0}");
                let read1 = if fft_codes_expected(&c, &p, lane) { (0, total) } else { (total, 0) };
                assert_eq!((m1, replay), read1, "{c:?} lane {lane}");
            }
            plans += 1;
        }
        assert!(plans > 50, "{plans}");
    }

    /// Every plan of `every_plan`: the fw sets arena_busy = (arena_owner at the start != Free; no run
    /// is active then); codes_in_arena() is true exactly when that owner is Free and the plan has no FFT, and the
    /// replay of kept codes (RAM lanes) only then (the FFT-input-codes replay of the levels lane is not a RAM lane:
    /// `levels_lane_times_from_fft_codes`).
    #[test]
    fn codes_in_arena_iff_free_without_fft() {
        for c in every_plan() {
            for i in 0..4u8 {
                let owner = arena_owner(false, i & 1 != 0, i & 2 != 0);
                if (owner != Owner::Free) != c.arena_busy {
                    continue; // the fw maps this owner to the other arena_busy value
                }
                let p = Plan::new(c).unwrap();
                let free_no_fft = owner == Owner::Free && c.fft.is_none();
                assert_eq!(p.codes_in_arena(), free_no_fft, "{c:?} {owner:?}");
                assert!(free_no_fft || p.ram_lanes() == [false; 2], "{c:?} {owner:?}");
                let replayed: u32 = lane_reads(c).iter().enumerate()
                    .filter(|&(lane, _)| !fft_codes_expected(&c, &p, lane)).map(|(_, l)| l[3]).sum();
                assert!(free_no_fft || replayed == 0, "{c:?} {owner:?}");
            }
        }
    }

    /// Display only (no measure, no FFT): no window write, no Restore.
    #[test]
    fn display_only() {
        let mut p = Plan::new(cfg(4000, [false, true], false, None)).unwrap();
        let mut steps = 0;
        while p.current() != Step::Done {
            assert!(!matches!(p.current(), Step::Restore(_)));
            if let Step::Pop { lane, .. } = p.current() {
                assert_eq!(lane, 1);
            }
            p.done();
            steps += 1;
        }
        assert_eq!(steps, 2 + 1 + 1);
    }

    /// Abort at every position: Release if claimed, then Restore if a record window was written, then Done.
    #[test]
    fn abort_everywhere() {
        let k8 = Some(FftTake { size: FftSize::K8, source: FftSource::Ch1 });
        let c = cfg(8192, [true, true], true, k8);
        let total = {
            let mut p = Plan::new(c).unwrap();
            let mut n = 0;
            while p.current() != Step::Done {
                p.done();
                n += 1;
            }
            n
        };
        for at in 0..total {
            let mut p = Plan::new(c).unwrap();
            let (mut claimed, mut written) = (false, false);
            for _ in 0..at {
                match p.current() {
                    Step::Take { window, .. } => {
                        claimed = true;
                        written |= window.is_some();
                    }
                    Step::Release => claimed = false,
                    Step::Restore(_) => written = false,
                    _ => {}
                }
                p.done();
            }
            p.abort();
            let mut tail = [Step::Done; 3];
            for t in &mut tail {
                *t = p.current();
                p.done();
            }
            let mut want = [Step::Done; 3];
            let mut i = 0;
            if claimed {
                want[i] = Step::Release;
                i += 1;
            }
            if written {
                want[i] = Step::Restore(display(600));
            }
            assert_eq!(tail, want, "abort at {at}");
        }
    }

    #[test]
    fn refused() {
        let k16 = Some(FftTake { size: FftSize::K16, source: FftSource::Ch1 });
        assert_eq!(Plan::new(cfg(8192, [true, true], false, k16)).err(), Some(Error::DepthBelowFft));
        let k8 = Some(FftTake { size: FftSize::K8, source: FftSource::Ch2 });
        assert_eq!(Plan::new(cfg(8192, [true, false], false, k8)).err(), Some(Error::FftSourceOff));
    }

    /// FFT pacing: FFT runs of the pacer for steady trace / FFT run times.
    fn pace(trace_ms: u32, fft_ms: u32, runs: usize) -> (usize, u32) {
        let mut p = FftPacer::new();
        let (mut ffts, mut total) = (0, 0);
        for _ in 0..runs {
            let f = p.want_fft();
            let ms = if f { fft_ms } else { trace_ms };
            p.ran(ms, f);
            ffts += f as usize;
            total += ms;
        }
        (ffts, total)
    }

    /// Every loop run carries the FFT take, whatever the run times (FFT rate = run rate): the device's 8K run
    /// times (35 / 80 ms: one take per 3 runs under the 50 ms trace-period debt), FFT16 (250 ms: every ~14th run),
    /// a slow timebase (60 / 200 ms: every 10th run), a fast FFT.
    #[test]
    fn fft_pacer_every_run_carries_the_take() {
        for (trace_ms, fft_ms) in [(35, 80), (23, 65), (35, 250), (60, 200), (20, 45), (600, 620)] {
            let (ffts, total) = pace(trace_ms, fft_ms, 300);
            assert_eq!((ffts, total), (300, 300 * fft_ms), "{trace_ms} {fft_ms}");
        }
    }

    /// overdue (deferred compute, mode 2 burst): the age of the last finished FFT run only; runs without a
    /// finished FFT (failed, or skipped for a decode read) add their time.
    #[test]
    fn fft_pacer_overdue_is_the_result_age() {
        let mut p = FftPacer::new();
        assert!(p.want_fft() && !p.overdue());
        for _ in 0..14 { p.ran(35, false); }
        assert!(!p.overdue());
        p.ran(35, false);
        assert!(p.overdue() && p.want_fft());
        p.ran(80, true);
        assert!(!p.overdue());
        p.ran(u32::MAX, false);
        p.ran(u32::MAX, false);
        assert!(p.overdue(), "saturating");
    }

    /// NB fft the view goes off and on again (`FFT 0`, `FFT 1`): the on edge restarts the pacing (the age of the
    /// earlier config is gone); staying on or going off leaves the pacer as it is.
    #[test]
    fn fft_pacer_take_on_edge_restarts_the_age() {
        let mut p = FftPacer::new();
        p.take_switched(false, true);
        p.ran(600, false);
        p.take_switched(true, true);
        assert!(p.overdue(), "staying on keeps the age");
        p.take_switched(true, false);
        assert!(p.overdue(), "off: the pacer is left as it is (no loop run is paced)");
        p.take_switched(false, true);
        assert!(p.want_fft() && !p.overdue(), "first run after the on edge carries the take, not overdue");
    }

    /// Every step of a plan, in order.
    fn steps(c: Config, setter: Option<fn(&mut Plan)>) -> Vec<Step> {
        let mut p = Plan::new(c).unwrap();
        let mut v = Vec::new();
        loop {
            let s = p.current();
            v.push(s);
            if s == Step::Done {
                return v;
            }
            p.done();
            if let (Some(set), 1) = (setter, v.len()) {
                set(&mut p);
            }
        }
    }

    fn decode_take(first: u32, len: u32, lane: u8, live: bool) -> DecodeTake {
        DecodeTake { first, len, lane, live }
    }

    /// `decode: None` plans carry no Decode step; with `Some` every plan gains exactly 1 Take
    /// (re-window, right after the display pops) + 1 WaitReady + ceil(len / TIMING_CHUNK_POPS) Pops of <= 512 samples
    /// each, the other steps keep their order, and the plan still ends Release (once), Restore, Done.
    #[test]
    fn decode_read_adds_one_take() {
        let mut n = 0;
        for c in every_plan() {
            let plain = steps(c, None);
            assert!(!plain.iter().any(|s| matches!(s, Step::Take { purpose: Purpose::Decode, .. } | Step::Pop { purpose: Purpose::Decode, .. })), "{c:?}");
            for (lane, len, live) in [(0u8, 1200u32, true), (1, 3000, false), (DECODE_PAIRS, 700, true), (0, 20000, true), (1, 20000, false)] {
                let d = decode_take(100, len, lane, live);
                if !lane_on(c.ch_on, lane) {
                    assert_eq!(steps(Config { decode: Some(d), ..c }, None), plain, "lane off: {c:?}");
                    continue;
                }
                let want = len.min(c.depth - 100).min(if live { LIVE_DECODE_MAX } else { u32::MAX });
                let with = steps(Config { decode: Some(d), ..c }, None);
                let pos = with.iter().position(|s| matches!(s, Step::Take { purpose: Purpose::Decode, .. })).expect("decode take");
                assert_eq!(with[pos], Step::Take { purpose: Purpose::Decode, window: Some(part_window(100, want)), read: 0, rewindow: true });
                assert_eq!(with[pos + 1], Step::WaitReady);
                assert!(matches!(with[pos - 1], Step::Pop { purpose: Purpose::Display, .. }), "{c:?}");
                let pops: Vec<(u32, u16)> = with.iter().filter_map(|s| match *s {
                    Step::Pop { purpose: Purpose::Decode, lane: l, first, count, .. } => {
                        assert_eq!(l, lane);
                        Some((first, count))
                    }
                    _ => None,
                }).collect();
                assert_eq!(pops.len() as u32, want.div_ceil(TIMING_CHUNK_POPS as u32), "{c:?}");
                assert!(pops.iter().all(|&(_, k)| k > 0 && k <= TIMING_CHUNK_POPS));
                assert_eq!(pops.iter().map(|&(_, k)| k as u32).sum::<u32>(), want);
                assert!(pops.iter().enumerate().all(|(i, &(f, _))| f == i as u32 * TIMING_CHUNK_POPS as u32));
                assert_eq!(with.len(), plain.len() + 2 + pops.len() + (!plain.iter().any(|s| matches!(s, Step::Restore(_)))) as usize, "{c:?}");
                // the other steps, in order (Restore aside: a display-only plan gains it)
                let others: Vec<Step> = with.iter().enumerate().filter(|&(i, s)| {
                    i != pos && i != pos + 1 && !matches!(s, Step::Pop { purpose: Purpose::Decode, .. } | Step::Restore(_))
                }).map(|(_, s)| *s).collect();
                let plain_others: Vec<Step> = plain.iter().filter(|s| !matches!(s, Step::Restore(_))).copied().collect();
                assert_eq!(others, plain_others, "{c:?}");
                assert_eq!(with.iter().filter(|s| **s == Step::Release).count(), 1);
                assert_eq!(with[with.len() - 2], Step::Restore(c.display), "{c:?}");
                n += 1;
            }
        }
        assert!(n > 300, "{n}");
    }

    /// The cached take list equals a fresh `takes()` and every step equals the step of the
    /// fresh list (the pre-C15 per-call `step_at`) after each mutator (`new`, `done`, `set_roll_take_len`, `set_cut`,
    /// `abort`) over the plan matrix (measure / Math, FFT, decode, roll and cut valid parts set before, at and after
    /// the display take's READY), so a stale cache is impossible.
    #[test]
    fn cached_take_list_is_never_stale() {
        fn same(p: &Plan) {
            let (fresh, n) = p.takes();
            assert_eq!(p.take_list(), &fresh[..n], "{:?}", p.cfg);
            if !p.aborted {
                assert_eq!(p.current(), p.step_in(&fresh[..n], p.pos), "{:?} pos {}", p.cfg, p.pos);
            }
        }
        let acq = |depth: u32| {
            let depth = crate::acq::Depth::ALL.into_iter().find(|d| d.samples() == depth).unwrap();
            Acq { tb: 22, depth, ch_on: [true, true], mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 }
        };
        let mut n = 0u32;
        let mut changed = 0u32;
        for c in every_plan() {
            for measure_math in [false, true] {
                for decode in [None, Some(decode_take(0, 65536, 0, false)), Some(decode_take(10, 9000, DECODE_PAIRS, true))] {
                    let fft = c.fft.map(|f| if f.source == FftSource::Math && !measure_math { FftTake { source: FftSource::Ch1, ..f } } else { f });
                    let c = Config { measure_math: measure_math && c.ch_on == [true, true], fft, decode, ..c };
                    let Ok(fresh) = Plan::new(c) else { continue };
                    let Some(a) = crate::acq::Depth::ALL.iter().any(|d| d.samples() == c.depth).then(|| acq(c.depth)) else { continue };
                    // (set at pos, the setter): roll take lens and cut parts at pos 0, 1 (the display READY) and 3 (ignored)
                    for set_at in [0u32, 1, 3] {
                        for set in 0..5u8 {
                            for abort_at in [None, Some(2u32), Some(5)] {
                                let mut p = fresh;
                                same(&p);
                                let mut pos = 0;
                                loop {
                                    if pos == set_at {
                                        let before = p.take_list().to_vec();
                                        match set {
                                            0 => p.set_roll_take_len(&a, 0),
                                            1 => p.set_roll_take_len(&a, 3000),
                                            2 => p.set_cut(&a, cut_part(&a, 100, 7)),
                                            3 => p.set_cut(&a, cut_part(&a, 0xFFFF, 0)),
                                            _ => p.set_roll_take_len(&a, 0xFFFF),
                                        }
                                        changed += (p.take_list() != &before[..]) as u32;
                                        same(&p);
                                    }
                                    if abort_at == Some(pos) {
                                        p.abort();
                                        same(&p);
                                    }
                                    if p.current() == Step::Done || pos > 4000 {
                                        break;
                                    }
                                    p.done();
                                    pos += 1;
                                    same(&p);
                                    n += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(n > 10_000 && changed > 0, "n {n} changed {changed}");
    }

    /// The take list holds every combination (capacity 8): measure (channels or Math), FFT 8K / 16K,
    /// deferred / busy arena and a decode read.
    #[test]
    fn take_list_fits_with_decode() {
        let mut most = 0;
        for c in every_plan() {
            for measure_math in [false, true] {
                for decode in [None, Some(decode_take(0, 65536, 0, false)), Some(decode_take(10, 9000, DECODE_PAIRS, true))] {
                    let fft = c.fft.map(|f| if f.source == FftSource::Math && !measure_math { FftTake { source: FftSource::Ch1, ..f } } else { f });
                    let c = Config { measure_math: measure_math && c.ch_on == [true, true], fft, decode, ..c };
                    let Ok(p) = Plan::new(c) else { continue };
                    let (_, n) = p.takes();
                    assert!(n <= 8, "{c:?}");
                    most = most.max(n);
                }
            }
        }
        assert_eq!(most, 7, "worst case 6 + the decode read");
    }

    /// The decode read follows the valid part of a roll / cut record (start shifted: `decode_skip`) and
    /// RUN's LIVE_DECODE_MAX; held reads the whole window; a pair read needs both channels.
    #[test]
    fn decode_read_clipped() {
        let c = |decode| Config { decode: Some(decode), ..cfg(65536, [true, true], false, None) };
        let take = |c: Config, set: Option<fn(&mut Plan)>| steps(c, set).into_iter().find_map(|s| match s {
            Step::Take { purpose: Purpose::Decode, window, .. } => window,
            _ => None,
        });
        assert_eq!(take(c(decode_take(1000, 30000, 0, true)), None), Some(part_window(1000, LIVE_DECODE_MAX)));
        assert_eq!(take(c(decode_take(1000, 30000, 0, false)), None), Some(part_window(1000, 30000)));
        assert_eq!(take(c(decode_take(65000, 30000, 1, false)), None), Some(part_window(65000, 536)));
        // a written part [40000, 50000): the window from 30000 starts at 40000 (10000 skipped), ends at 50000
        let part: fn(&mut Plan) = |p| p.set_valid(40000, 50000);
        assert_eq!(take(c(decode_take(30000, 30000, 0, false)), Some(part)), Some(part_window(40000, 10000)));
        let mut p = Plan::new(c(decode_take(30000, 30000, 0, true))).unwrap();
        p.done();
        part(&mut p);
        assert_eq!((p.decode_skip(), p.decode_len(), p.decodes()), (10000, LIVE_DECODE_MAX, true));
        // a window outside the written part: no decode read
        assert_eq!(take(c(decode_take(100, 1000, 0, false)), Some(part)), None);
        // pairs need both channels; one lane needs its own
        let one = |lane, ch_on| Plan::new(Config { decode: Some(decode_take(0, 1000, lane, true)), ..cfg(4000, ch_on, true, None) }).unwrap().decodes();
        assert_eq!([one(DECODE_PAIRS, [true, false]), one(DECODE_PAIRS, [true, true]), one(1, [true, false]), one(1, [false, true])],
                   [false, true, false, true]);
    }

    /// The K16 measure thinning rule (`renew_slot`): only slots measured and >= MEAS_RENEW_MS old, the
    /// oldest first, a tie to the lower slot.
    #[test]
    fn renew_slot_staleness() {
        let m = u32::MAX;
        assert_eq!(renew_slot([true, true], [499, 499]), None);
        assert_eq!(renew_slot([true, true], [500, 499]), Some(0));
        assert_eq!(renew_slot([true, true], [499, 500]), Some(1));
        assert_eq!(renew_slot([true, true], [600, 700]), Some(1));
        assert_eq!(renew_slot([true, true], [m, m]), Some(0));
        assert_eq!(renew_slot([true, true], [0, m]), Some(1));
        assert_eq!(renew_slot([false, true], [m, 0]), None);
        assert_eq!(renew_slot([true, false], [m, m]), Some(0));
        assert_eq!(renew_slot([false, true], [m, 500]), Some(1));
        assert_eq!(renew_slot([false, false], [m, m]), None);
    }

    /// A run with a 16K FFT take carries the measure takes of at most one lane, the due one; none due =
    /// no measure take (Plan::takes: Display + the 2 FFT reads); the FFT lane not measured = no shared levels pops.
    #[test]
    fn k16_takes_measure_one_due_lane() {
        let m = u32::MAX;
        for src in [FftSource::Ch1, FftSource::Ch2] {
            let k16 = Some(FftTake { size: FftSize::K16, source: src });
            let fft_lane = k16.unwrap().lane();
            let c = |age: Option<[u32; 2]>| Config { meas_age: age, ..cfg(16384, [true, true], true, k16) };
            // no thinning (meas_age None): both lanes, as without thinning
            let full = Plan::new(c(None)).unwrap();
            assert!(full.measured(0) && full.measured(1));
            for (age, due) in [([m, m], Some(0u8)), ([0, m], Some(1)), ([600, 700], Some(1)), ([700, 600], Some(0)),
                               ([499, 0], None), ([0, 0], None)] {
                let p = Plan::new(c(Some(age))).unwrap();
                let (list, n) = p.takes();
                let list = &list[..n];
                let measure_lanes: Vec<u8> = list.iter().filter(|t| t.0 == Purpose::Measure)
                    .flat_map(|&(_, r)| p.lanes(Purpose::Measure, r).into_iter().flatten()).collect();
                assert!(measure_lanes.iter().all(|&l| Some(l) == due), "{src:?} {age:?} {measure_lanes:?}");
                for slot in 0..2u8 {
                    assert_eq!(p.measured(slot), due == Some(slot), "{src:?} {age:?}");
                    assert_eq!((p.measure_renews(slot), p.measure_kept(slot)), (due == Some(slot), due != Some(slot)));
                }
                assert_eq!(p.levels_lane(), due.filter(|&l| l == fft_lane), "{src:?} {age:?}");
                // the FFT reads stay: read 0 shared or own, then 1
                let ffts: Vec<u8> = list.iter().filter(|t| t.0 == Purpose::Fft).map(|t| t.1).collect();
                assert_eq!(ffts, [0, 1]);
                match due {
                    None => assert_eq!(list, [(Purpose::Display, 0), (Purpose::Fft, 0), (Purpose::Fft, 1)]),
                    // the FFT lane: its levels ride on FFT read 0, Timing read 1 after it
                    Some(l) if l == fft_lane => assert_eq!(list, [(Purpose::Display, 0), (Purpose::Fft, 0), (Purpose::Measure, 1),
                                                                  (Purpose::Fft, 1)]),
                    Some(_) => assert_eq!(list, [(Purpose::Display, 0), (Purpose::Measure, 0), (Purpose::Measure, 1),
                                                 (Purpose::Fft, 0), (Purpose::Fft, 1)]),
                }
                // every step of the plan pops only the due lane's measure samples (a whole record: full values)
                let (pops, _, _) = run(&mut Plan::new(c(Some(age))).unwrap());
                let own = due.map_or(0, |l| if l == fft_lane { 1 } else { 2 });
                assert_eq!(pops[Purpose::Measure as usize], own * 16384, "{src:?} {age:?}");
            }
        }
        // a Math measure source: the one stream (slot 0) is due or not; slot 1 is never measured nor kept
        let k16 = Some(FftTake { size: FftSize::K16, source: FftSource::Ch1 });
        let math = |age| Plan::new(Config { measure_math: true, meas_age: Some(age), ..cfg(16384, [true, true], true, k16) }).unwrap();
        assert!(math([m, m]).measured(MATH_LANE) && math([500, 0]).measured(MATH_LANE) && !math([499, m]).measured(MATH_LANE));
        assert!(!math([m, m]).measure_kept(1) && math([499, m]).measure_kept(0) && !math([m, m]).measure_renews(1));
        // a skipped K16 take (cut record, fewer than N valid samples): no thinning, both lanes
        let mut cut = Plan::new(Config { meas_age: Some([0, 0]), ..cfg(32768, [true, true], true, k16) }).unwrap();
        cut.set_valid(0, 8000);
        assert!(cut.fft_skipped() && cut.measured(0) && cut.measured(1));
    }

    /// No-FFT runs keep their take list and steps whatever `meas_age` holds (an FFT run, K8 too,
    /// is thinned; a skipped FFT take is not).
    #[test]
    fn meas_age_leaves_no_fft_unchanged() {
        let m = u32::MAX;
        for depth in [4000, 8192, 16384, 32768, 65536] {
            for ch_on in [[true, true], [true, false], [false, true]] {
                for math in [false, true] {
                    for arena_busy in [false, true] {
                        let c = Config { measure_math: math && ch_on == [true, true], arena_busy, ..cfg(depth, ch_on, true, None) };
                        let plain = steps(c, None);
                        for age in [[0, 0], [m, m], [499, 0], [0, m], [600, 700]] {
                            assert_eq!(steps(Config { meas_age: Some(age), ..c }, None), plain, "{c:?} {age:?}");
                        }
                    }
                }
            }
        }
    }

    /// An 8K FFT run measures only the due lane (as K16): the take list and the FFT-codes Timing replay
    /// (`fft_codes_lane`) follow it: the due lane is the FFT lane = levels on FFT read 0, Timing replayed from the FFT
    /// input codes; the other lane due = its own two reads; none due = Display + FFT only. Without `meas_age` and with
    /// a skipped FFT (cut record) the list is the unthinned one.
    #[test]
    fn k8_takes_measure_one_due_lane() {
        let m = u32::MAX;
        for src in [FftSource::Ch1, FftSource::Ch2] {
            let k8 = Some(FftTake { size: FftSize::K8, source: src });
            let fft_lane = k8.unwrap().lane();
            let c = |age: Option<[u32; 2]>| Config { meas_age: age, ..cfg(8192, [true, true], true, k8) };
            // no thinning: both lanes, the FFT lane replays the FFT input codes
            let full = Plan::new(c(None)).unwrap();
            assert!(full.measured(0) && full.measured(1));
            assert_eq!(full.fft_codes_lane(), Some(fft_lane));
            let (full_list, n) = full.takes();
            let full_list = full_list[..n].to_vec();
            for (age, due) in [([m, m], Some(0u8)), ([0, m], Some(1)), ([600, 700], Some(1)), ([700, 600], Some(0)),
                               ([499, 0], None), ([0, 0], None)] {
                let p = Plan::new(c(Some(age))).unwrap();
                let (list, n) = p.takes();
                let list = &list[..n];
                let measure_lanes: Vec<u8> = list.iter().filter(|t| t.0 == Purpose::Measure)
                    .flat_map(|&(_, r)| p.lanes(Purpose::Measure, r).into_iter().flatten()).collect();
                assert!(measure_lanes.iter().all(|&l| Some(l) == due), "{src:?} {age:?} {measure_lanes:?}");
                for slot in 0..2u8 {
                    assert_eq!(p.measured(slot), due == Some(slot), "{src:?} {age:?}");
                    assert_eq!((p.measure_renews(slot), p.measure_kept(slot)), (due == Some(slot), due != Some(slot)));
                }
                // the FFT lane due: levels from the FFT pops and the Timing replay of the FFT input codes; else none
                assert_eq!(p.levels_lane(), due.filter(|&l| l == fft_lane), "{src:?} {age:?}");
                assert_eq!(p.fft_codes_lane(), due.filter(|&l| l == fft_lane), "{src:?} {age:?}");
                assert_eq!(p.replays_fft_codes(fft_lane), due == Some(fft_lane));
                assert_eq!(p.replays_fft_codes(1 - fft_lane), false);
                let ffts: Vec<u8> = list.iter().filter(|t| t.0 == Purpose::Fft).map(|t| t.1).collect();
                // FFT read 0; behind the codes replay its compute steps are the LATE_COMPUTE entry
                assert_eq!(ffts, if due == Some(fft_lane) { vec![0, LATE_COMPUTE] } else { vec![0] }, "{src:?} {age:?}");
                if due.is_none() {
                    assert_eq!(list, [(Purpose::Display, 0), (Purpose::Fft, 0)], "{src:?} {age:?}");
                }
                // measure pops: the FFT lane due = none of its own (FFT pops + replay), the other lane = two reads, none = 0
                let (pops, _, _) = run(&mut Plan::new(c(Some(age))).unwrap());
                let own = due.map_or(0, |l| if l == fft_lane { 0 } else { 2 });
                assert_eq!(pops[Purpose::Measure as usize], own * 8192, "{src:?} {age:?}");
                assert_eq!(pops[Purpose::Fft as usize], 8192, "{src:?} {age:?}");
                // the due lane's takes: the FFT lane = levels on FFT read 0, the replay, compute behind it; the other lane =
                // its own two reads before the FFT take
                match due {
                    Some(l) if l == fft_lane => assert_eq!(list, [(Purpose::Display, 0), (Purpose::Fft, 0), (Purpose::Measure, REPLAY),
                                                                  (Purpose::Fft, LATE_COMPUTE)]),
                    Some(_) => assert_eq!(list, [(Purpose::Display, 0), (Purpose::Measure, 0), (Purpose::Measure, 1), (Purpose::Fft, 0)]),
                    None => {}
                }
            }
            // the unthinned plan measures both: its list holds the other lane's reads too
            assert!(full_list.len() > 4);
            // a skipped K8 take (cut record, fewer than N valid samples): no thinning, both lanes
            let mut cut = Plan::new(Config { meas_age: Some([0, 0]), ..cfg(32768, [true, true], true, k8) }).unwrap();
            cut.set_valid(0, 4000);
            assert!(cut.fft_skipped() && cut.measured(0) && cut.measured(1));
        }
    }

    /// Over a K16 loop the lanes take turns (one per run at most) and each lane's value is renewed
    /// inside 1 s (unit check), with the unit run times (79.6 ms without a measure, + its takes).
    #[test]
    fn k16_lanes_take_turns() {
        let k16 = Some(FftTake { size: FftSize::K16, source: FftSource::Ch1 });
        let mut renewed: [Option<u32>; 2] = [None; 2];
        let (mut ms, mut last_slot, mut renews) = (0u32, None, [0u32; 2]);
        let mut gaps = [0u32; 2];
        for _ in 0..200 {
            let age = renewed.map(|t| t.map_or(u32::MAX, |t| ms - t));
            let p = Plan::new(Config { meas_age: Some(age), ..cfg(16384, [true, true], true, k16) }).unwrap();
            let due: Vec<u8> = (0..2).filter(|&s| p.measure_renews(s)).collect();
            assert!(due.len() <= 1);
            ms += 80 + 20 * due.len() as u32;
            if let Some(&s) = due.first() {
                // turns: never the same slot twice in a row while the other is measured
                assert_ne!(last_slot, Some(s), "{ms}");
                if let Some(t) = renewed[s as usize] {
                    gaps[s as usize] = gaps[s as usize].max(ms - t);
                }
                renewed[s as usize] = Some(ms);
                last_slot = Some(s);
                renews[s as usize] += 1;
            }
        }
        assert!(renews[0] >= 25 && renews[1] >= 25, "{renews:?}");
        assert!(gaps.iter().all(|&g| (500..1000).contains(&g)), "{gaps:?}");
    }
}
