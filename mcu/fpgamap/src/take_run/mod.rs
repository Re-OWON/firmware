//! TakeRunner driver: the MCU's own analysis of a record (the take plan): the held record
//! (STOP / finished Single) or, in the take loop (app::take_loop, run by fw pass/take_run.rs, on
//! by default), the newest finished one. Console `SHADOW` starts one run: fpgamap::take's plan, one
//! step per main-loop pass (as screen_wait::ScreenWait): the display window as written (a screen
//! take reads the render's window), the shown lanes popped straight into
//! fpgamap::spans (no sample buffer), release. `SHADOW?` (fw console_cmd/take_run.rs) then reads
//! the composite back (capture_compare + fpgamap::glass::trace_compare) and replies the counts.
//! Measure (the only measurement path: interface v3 has no FPGA measure engine): read 0 feeds
//! Levels (the levels lane from its FFT read 0 pops: shared FFT pops) and Timing runs from the
//! read-0 codes kept in the arena (Step::Replay, one-read measure: the arena free, no FFT;
//! scope_core::take::Plan::ram_lanes), from the 8K FFT input codes in the arena before compute step
//! 0 (the levels lane, scope_core::take::Plan::fft_codes_lane) or a FIFO read 1; each finished run
//! publishes them (`latest_meas`, input of scope_core::measure::Update in fw pass/measure.rs);
//! `SHADOWM? <ch>` (fw console_cmd/take_run.rs) replies the raw numbers. FFT (`SHADOW FFT ..`, the
//! only FFT path: no FPGA FFT block in v3): the FFT take's pops go into the 16 KB ARENA
//! (fft_mcu::Run::load, 64-pop staging), each Compute step = one fft_mcu step; `SHADOWF? [p]` (fw
//! console_cmd/pages.rs) replies the spectrum (peak + 300 columns), judged host-side (FFT test
//! rows). ARENA = the shared 16 KB RAM arena; its owner = scope_core::take::arena_owner (the run, a
//! pending deferred FFT, a RAW result or free). Borrowed while free for the shown REF words
//! (`ref_arena`). `SHADOW DEPTH` sets the record depth (FFT N <= depth); the run reads the record
//! at the display window the fw wrote (Window::at); results belong to one record: cleared at start,
//! tied to setup + record generation (acquire::record_gen); a preempted run ends Failed; the FFT
//! view config is echoed. The step machine lives here, generic over `Bus + Burst` (the fw:
//! FpgaBus + DMA, fw/src/take_run.rs FifoIo), host-tested on the FIFO model (take_run_tests.rs);
//! the fw keeps the DMA impl and the arena + TakeRunBufs statics.

use crate::take;
use crate::window;
use crate::{Burst, Bus, regs};
use core::num::{NonZeroU32, NonZeroU64};
use core::ptr::addr_of_mut;
use scope_core::acq::Depth;
use scope_core::chan_math::{self, OpChoice};
use scope_core::fft;
use scope_core::fft_mcu;
use scope_core::fft_view::{self, Trace};
use scope_core::hold::{self, Hold, HoldMode};
use scope_core::meas_stream::{LevelHistogram, SignalLevels, Timing, TimingResult};
use scope_core::setup::Setup;
use scope_core::spans::LaneOwner;
use scope_core::spans::{SPAN_COLS, Span};
use scope_core::take::{ARENA_POINTS, ComputeStep, FftSize, FftTake};
use scope_core::take::{Lane, Plan, Purpose, Step};
use scope_core::window::{Render, Window};

/// The record generation and RUN/STOP state of the readers of the record (`crate::acquire`).
use scope_core::record_view::RecordView;

mod arena;
#[cfg(feature = "debug-cmds")]
mod debug_reads;
mod done;
mod fft_state;
mod pops;
mod request;
mod run_start;
mod step_tag;
mod step_times;
mod steps;

pub use arena::Arena;
#[cfg(feature = "debug-cmds")]
pub use debug_reads::{CompareBufs, SeenSpans};
use done::*;
use fft_state::*;
pub use fft_state::{LatestFft, RunFft};
pub(crate) use pops::pop_burst;
pub use pops::{DecodeSink, STAGE};
pub use request::{RunReads, RunRecord};
pub use step_tag::StepTag;
#[cfg(any(test, feature = "debug-cmds"))]
pub use step_times::ReadyKind;
pub(crate) use step_times::StepClock;
use step_times::StepTimes;

/// The measure of the lane that has this half (`Lane::half`) in the running run: Levels during read
/// 0, Timing during read 1 or the replay (one at a time), then its result.
enum MeasState {
    Idle,
    LevelHistogram(LevelHistogram),
    /// `levels` = the result of read 0.
    Timing {
        levels: SignalLevels,
        timing: Timing,
    },
    /// Until the run publishes it (`done::publish_meas`), or until the next lane of the run takes
    /// the half: the channels after Math (`Results::math_result`).
    Done(LaneResult),
}

/// The measure result of one lane; `timing` None = read 0 alone is done, or a flat record.
#[derive(Clone, Copy)]
struct LaneResult {
    levels: SignalLevels,
    timing: Option<TimingResult>,
}

/// Measure results per channel of the last run (levels of read 0, timing of read 1, the running
/// mean of its take).
#[derive(Clone, Copy, Debug, Default)]
pub struct RunMeas {
    pub levels: Option<SignalLevels>,
    pub timing: Option<TimingResult>,
    /// FPGA running mean (TRIG_MEAN, codes) captured with the take of this record
    /// (capture_run_means).
    pub run_mean: Option<i8>,
}

impl RunMeas {
    const NONE: Self = RunMeas { levels: None, timing: None, run_mean: None };

    fn new(result: Option<LaneResult>, run_mean: Option<i8>) -> Self {
        RunMeas {
            levels: result.map(|r| r.levels),
            timing: result.and_then(|r| r.timing),
            run_mean,
        }
    }
}

/// The measure results of the newest finished run: its acquisition setup, record generation
/// (acquire::record_gen), a sequence number (+1 per published run that renewed a lane of the
/// measure source; a run that only carried their published values keeps it: the fw counts a changed
/// number as a new measurement for autoset, self-cal and the statistics), both channels and the
/// Math stream (main loop only; `start` leaves it as it is).
#[derive(Clone, Copy, Debug)]
pub struct LatestMeas {
    pub setup: Setup,
    pub gen: u32,
    pub seq: u32,
    /// The mean of the Math stream in milli-codes that goes with `ch`, from the same record (runs
    /// with an FFT take: the newest); None = not measured, or the newest is clipped.
    pub math_mean: Option<i32>,
    /// The variance of the Math levels (code squared, `SignalLevels::variance`) beside
    /// `math_mean`, 0 while that is None: the AC part, which `still_the_same` compares too.
    pub math_var: u32,
    /// `seq` as of the last run that gave a `math_mean` of the signal in `ch`, or took it away; an
    /// FFT run gives one when the mean and variance are still those from before the channels'
    /// turns. None (`paired_since` is false) once a later run renewed one of the three alone.
    pub paired_seq: Option<u32>,
    /// The channels' results; with a Math source up to MEAS_RENEW_MS older than the run.
    pub ch: [RunMeas; 2],
    /// The Math stream's result, empty with a channel source.
    pub math: RunMeas,
    /// The measure source of the run is the Math stream, not the channels.
    pub math_source: bool,
}

impl LatestMeas {
    /// The run belongs to the shown record: same acquisition setup, record generation unchanged.
    fn is_of_shown(&self, setup: Option<&Setup>, rec: RecordView) -> bool {
        setup == Some(&self.setup) && self.gen == rec.gen
    }

    /// A run after the one of number `last` renewed `paired_seq` (not only the newest run: several
    /// can end between two looks); None = no run seen yet. False in the no-pair state.
    pub fn paired_since(&self, last: Option<u32>) -> bool {
        let runs = last.map_or(u32::MAX, |last| self.seq.wrapping_sub(last));
        self.paired_seq.is_some_and(|paired| self.seq.wrapping_sub(paired) < runs)
    }

    /// The result in lane slot `slot` (`Lane::slot`).
    fn of_slot(&self, slot: usize) -> &RunMeas {
        self.ch.get(slot).unwrap_or(&self.math)
    }

    fn of_slot_mut(&mut self, slot: usize) -> &mut RunMeas {
        self.ch.get_mut(slot).unwrap_or(&mut self.math)
    }
}

/// The results and FFT state of the take runs (field `res` of `TakeRunner`, main loop only): the
/// measure results, the FFT slots, the FFT view config and the counters. The buffers >= 1 KB are
/// the arena and `TakeRunBufs` (fw statics the TakeRunner borrows).
struct Results {
    /// Record generation the compare extents in the arena belong to (`SeenSpans`, after the REF
    /// words; None = no compare since the last `start`, or the last compare found the arena owned).
    #[cfg(feature = "debug-cmds")]
    seen_gen: Option<u32>,
    /// The Math result of the running run: Math is measured before the channels, which then take
    /// its half of `TakeRunBufs::meas`. A channel's result stays there.
    math_result: Option<LaneResult>,
    /// The running means of the held record of a record generation (acquire::record_gen), from its
    /// first take: the FPGA mean follows the live input, a held record (STOP, finished Single) is
    /// re-taken by later runs.
    held_run_means: Option<(u32, [i8; 2])>,
    /// The record generation and the smallest N of an FFT take a run of it dropped for too few
    /// written samples (`Plan::fft_skipped_n`). A held roll / cut deep record gains no sample, and
    /// every restart or resume of the roll is a new generation (acquire::bump_gen).
    fft_short: Option<(u32, u16)>,
    /// The measure results of the newest finished run.
    latest_meas: Option<LatestMeas>,
    meas_seq: u32,
    /// Loop ms at which the lane of each slot (`Lane::slot`) of `latest_meas` was measured
    /// (scope_core::take::Config::meas_age; a slot carried by a thinned run keeps its time).
    meas_renewed: [RenewedAt; 3],
    /// run FFT result of the last finished run.
    fft: Option<FftState>,
    /// The deferred FFT (see `next_phase`); published into `fft` in place (swap, no FftState copy
    /// on the stack).
    fft_next: Option<FftState>,
    /// Phase of `fft_next` (meaningful only while it is Some; kept beside it, not wrapping it: no
    /// FftState move).
    next_phase: NextPhase,
    /// Compute overlap: the deferred take of the active run while `fft_next` is still the computing
    /// FFT of the run before it (`FftWait`).
    fft_wait: Option<FftWait>,
    view: ViewState,
    times: StepTimes,
    /// The Math option + the menu probe factors the fw set (`set_math`), not the 32 B Math:
    /// AcqState size guard (fw pass/state.rs).
    math: MathChoice,
    /// Measure Source Math as the fw set it (`set_math`); used with an op only (`measures_math`).
    math_measured: bool,
}

/// The Math choice of the fw (`TakeRunner::set_math`): the option (None = Off) and the menu
/// probe factors of CH1 / CH2.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MathChoice {
    op: Option<OpChoice>,
    probe: [u16; 2],
}

impl MathChoice {
    /// The math of a run on `setup`; None = no op, or a channel is off.
    fn of_run(&self, setup: &Setup) -> Option<chan_math::Math> {
        let op = self.op.filter(|_| setup.ch[0].on && setup.ch[1].on)?;
        Some(op.math(setup, self.probe))
    }
}

/// Loop ms at which a lane slot was measured, None = no own published value. Kept as ms + 1, so it
/// takes 4 B (AcqState size guard, fw pass/state.rs); a measure exactly at ms u32::MAX reads as
/// None: one extra measure.
#[derive(Clone, Copy)]
struct RenewedAt(Option<NonZeroU32>);

impl RenewedAt {
    const NEVER: Self = RenewedAt(None);

    fn at(ms: u32) -> Self {
        RenewedAt(NonZeroU32::new(ms.wrapping_add(1)))
    }

    /// The age of the value at loop ms `now`.
    fn age(self, now: u32) -> Option<u32> {
        self.0.map(|t| now.wrapping_sub(t.get() - 1))
    }
}

impl Results {
    /// A take of `n` points on record `gen` is one the held record is too short for
    /// (`fft_short`: the same generation, `n` at or above the smallest N it skipped).
    fn fft_is_short(&self, gen: u32, n: u16) -> bool {
        self.fft_short.is_some_and(|(g, skipped)| g == gen && n >= skipped)
    }

    const fn new() -> Self {
        Results {
            #[cfg(feature = "debug-cmds")]
            seen_gen: None,
            math_result: None,
            held_run_means: None,
            fft_short: None,
            latest_meas: None,
            meas_seq: 0,
            meas_renewed: [RenewedAt::NEVER; 3],
            fft: None,
            fft_next: None,
            next_phase: NextPhase::Taking,
            fft_wait: None,
            view: ViewState::new(),
            times: StepTimes::new(),
            math: MathChoice { op: None, probe: [1, 1] },
            math_measured: false,
        }
    }

    /// scope_core::take::Config::meas_age at `ms` of a run of setup `s`: per lane slot the age of
    /// its published value, u32::MAX = none for this setup and record generation.
    fn meas_age(&self, s: &Setup, gen: u32, ms: u32) -> [u32; 3] {
        if !self.latest_meas.as_ref().is_some_and(|l| l.setup == *s && l.gen == gen) {
            return [u32::MAX; 3];
        }
        self.meas_renewed.map(|t| t.age(ms).unwrap_or(u32::MAX))
    }

    /// The runs measure the Math stream (scope_core::take::Config::measure_math): chosen, and an op
    /// is set.
    fn measures_math(&self) -> bool {
        self.math_measured && self.math.op.is_some()
    }

    /// The arena's owner now (scope_core::take::arena_owner of the take-run state).
    fn arena_owner(&self, run_active: bool) -> scope_core::take::Owner {
        arena_owner_of(&self.fft_next, &self.fft, run_active)
    }
}

/// `Results::arena_owner` over the two FFT slots (a caller holding a borrow of another `Results`
/// field).
fn arena_owner_of(
    fft_next: &Option<FftState>,
    fft: &Option<FftState>,
    run_active: bool,
) -> scope_core::take::Owner {
    scope_core::take::arena_owner(
        run_active,
        fft_next.is_some(),
        fft.as_ref().is_some_and(FftState::is_raw),
    )
}

/// Why a run failed.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Fail {
    /// The plan holds no take.
    NoTake,
    /// READY did not come within `Acq::ready_deadline_ms`.
    ReadyTimeout,
    /// The FPGA did not show the finished spans in time.
    SpanSwap,
    DisplayPop,
    MeasurePop,
    FftPop,
    DecodePop,
    MathLane,
    Step,
    ReplayFftCodes,
    ReplayCodes,
    FftPopIdle,
    FftComputeIdle,
    /// `TakeRunner::abort`: a new start or a host read-out.
    Preempted,
    RecordChanged,
    AcquisitionChanged,
}

impl Fail {
    /// The reason as the console prints it.
    pub const fn text(self) -> &'static str {
        match self {
            Fail::NoTake => "no take",
            Fail::ReadyTimeout => "READY timeout",
            Fail::SpanSwap => "span swap timeout",
            Fail::DisplayPop => "display DMA pop error",
            Fail::MeasurePop => "measure DMA pop error",
            Fail::FftPop => "FFT DMA pop error",
            Fail::DecodePop => "decode DMA pop error",
            Fail::MathLane => "Math lane without Math",
            Fail::Step => "unexpected step",
            Fail::ReplayFftCodes => "replay without FFT input codes",
            Fail::ReplayCodes => "replay without kept codes",
            Fail::FftPopIdle => "FFT pop without an FFT",
            Fail::FftComputeIdle => "FFT compute without an FFT",
            Fail::Preempted => "preempted",
            Fail::RecordChanged => "record changed",
            Fail::AcquisitionChanged => "acquisition changed",
        }
    }
}

impl core::fmt::Debug for Fail {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.text().fmt(f)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Idle,
    Running,
    /// Spans of the held record `gen` (acquire::record_gen) of `setup` built from `win` (the
    /// display window).
    Spans {
        setup: Setup,
        win: Window,
        gen: u32,
    },
    Failed(Fail),
    /// The run's take got no record within Acq::ready_deadline_ms in Normal sweep (no trigger event
    /// yet, scope_core::take::Plan::ready_timeout_waits): ended like a failure (release, no spans),
    /// counted apart.
    Waiting,
}

/// A running take-run: the take plan on record `gen` of `setup`, display window `win`.
struct Run<'a> {
    plan: Plan,
    setup: Setup,
    win: Window,
    gen: u32,
    /// This run carries a deferred FFT take (FFT_NEXT).
    deferred: bool,
    /// The read-out claim of the run (TakeRunner or TakeLoop), released when the run is dropped.
    claim: scope_core::readout::Claim<'a>,
    /// Where the windows of the run are placed: from the trigger, or from the end of the record if
    /// it has none (`take::placed_part`).
    at: scope_core::window::Place,
    /// The written part of the run's record (`take::read_part`), read once at the display take's
    /// READY; None before.
    part: Option<scope_core::setup::Partial>,
    /// The trigger lane's sub-sample alignment skip of this run's display read (trig_align); None
    /// before it is read.
    align_skip: Option<u16>,
    /// The channels' running means at the run's first take (`capture_run_means`); None before it.
    run_means: Option<[i8; 2]>,
    /// The paired (Math) display read drawn so far when it pops in
    /// scope_core::take::DISPLAY_CHUNK_POPS steps (spans::display_math); None before it and after
    /// its last piece.
    disp: Option<crate::spans::MathResume>,
}

impl Run<'_> {
    /// The run's record is still the one shown (same setup, no restart / since start); else the
    /// outcome fails.
    fn same(&self, setup: Option<&Setup>, rec: RecordView) -> bool {
        scope_core::setup::same_record(&self.setup, self.gen, setup, rec.gen)
    }
}

pub struct TakeRunner<'a> {
    run: Option<Run<'a>>,
    since_ms: u32,
    outcome: Outcome,
    /// B1: `SHADOW DEPTH` record depth override (None = the menu's, else Depth::S8K / S16K); read
    /// by the fw's menu_choices.
    depth: Option<Depth>,
    /// The generator frequency (uHz) the measure read 0 of each channel lane correlates with
    /// (tone.rs; None = no tone bin: neither Gain / Phase / Delay chosen nor a frequency-response
    /// sweep running).
    tone_uhz: Option<NonZeroU64>,
    res: Results,
    /// the 16 KB arena (a fw static, `Arena`): FFT points, kept read-0 codes, a RAW record or the
    /// REF words, as `scope_core::take::arena_owner` says (main loop only)
    arena: &'a mut Arena,
    /// The span frames, compare extents, measure states and FFT view trace (a fw static,
    /// `TakeRunBufs`).
    bufs: &'a mut TakeRunBufs,
    /// The read-out arbiter the runs claim at `start`.
    readout: &'a scope_core::readout::ReadOut,
    clock: StepClock,
}

/// The run buffers of a `TakeRunner` (each >= 1 KB): one fw static (fw take_run.rs BUFS), borrowed
/// by the TakeRunner for its life, so every reference into them is tied to a `TakeRunner` borrow.
/// Not fields of `TakeRunner`: the fw's TakeRunner lives in main's app state (a stack local), the
/// buffers stay out of main's frame (host x86_64, test `take_run_sizes` prints both sizes; the
/// `const` assert below bounds this one). The SHADOW? compare extents (`SeenSpans`) live in the
/// arena after the REF words, not here.
pub struct TakeRunBufs {
    /// The own spans of the last run and the last uploaded frame = the two buffers of
    /// fpgamap::spans::FrameUpload (ping-pong, 2 x 1200 B; `TakeRunner::spans` = its `cur`,
    /// `TakeRunner::shown_spans` = its `shown`), and the finished frame on its way to the
    /// compositor's span port (`TakeRunner::upload_spans`). `finished` where the outcome becomes
    /// Spans (Done, after the FFT view replaced lane 1) and where a deferred FFT publish redraws
    /// lane 1 of a finished run; `start` in `TakeRunner::start` (an owed frame stays owed). A
    /// failed or preempted run never finishes a frame: the last uploaded trace stays shown. Main
    /// loop only.
    frame: crate::spans::FrameUpload,
    /// The measure of the running run per half (`Lane::half`), ~550 B each.
    meas: [MeasState; 2],
    /// FFT view trace state across take runs (fft_view::Trace).
    view_trace: [Trace; 2],
    /// The FFT summary of the newest finished FFT run (kept while later runs restart
    /// `Results::fft`); here, not in `Results`: AcqState's size budget (fw pass/state.rs).
    latest_fft: Option<LatestFft>,
    /// The HOR page 2 Hold state over the finished frames (`hold_frame`; 2400 B of words + tags,
    /// the lane-1 half shared with the Trend ring).
    hold: Hold,
}

// RAM budget: the hold state grows TakeRunBufs by <= 2432 B;
// Mask adds <= 48 B of statics (12 B: counts, Mask-off latch, lane-1 owners);
// ETS adds <= 64 B (state, counts, 20-entry residue histogram);
// the kept setup of the held frames adds <= 60 B;
// the count of statistics resets the Trend ring follows adds 8 B (1 B and its padding).
const _: () = assert!(core::mem::size_of::<Hold>() <= 2444 + 64 + 60 + 8);
// all buffers together, on the 64-bit host (the thumb target is smaller)
const _: () = assert!(core::mem::size_of::<TakeRunBufs>() <= 8000);

impl TakeRunBufs {
    pub const fn new() -> Self {
        TakeRunBufs {
            frame: crate::spans::FrameUpload::new(),
            meas: [MeasState::Idle, MeasState::Idle],
            view_trace: [Trace::new(), Trace::new()],
            latest_fft: None,
            hold: Hold::new(),
        }
    }

    /// `new()` written field by field into `slot` (the fw's .bss static BUFS: no whole-struct temp
    /// on the boot stack); the same values.
    pub fn init(slot: &mut core::mem::MaybeUninit<Self>) -> &mut Self {
        let p = slot.as_mut_ptr();
        // SAFETY: `p` is the slot's valid, aligned pointer; every field is written exactly once
        // (the `init_matches_new` test compares them), so the slot is initialized for
        // `assume_init_mut`.
        unsafe {
            crate::spans::FrameUpload::init(addr_of_mut!((*p).frame));
            addr_of_mut!((*p).meas).write([MeasState::Idle, MeasState::Idle]);
            // One trace per write: a [Trace; 2] temporary is a 1.2 KB stack frame in init_bufs
            // (stack_frames limit 1024 B).
            let traces = addr_of_mut!((*p).view_trace) as *mut Trace;
            traces.write(Trace::new());
            traces.add(1).write(Trace::new());
            addr_of_mut!((*p).latest_fft).write(None);
            // in place: a Hold value write is a 2.4 KB temporary in init_bufs (stack_frames limit
            // 1024 B)
            Hold::init(addr_of_mut!((*p).hold));
            slot.assume_init_mut()
        }
    }
}

impl Default for TakeRunBufs {
    fn default() -> Self {
        Self::new()
    }
}

/// The 4 REF slots x 300 words (`TakeRunner::ref_arena`).
pub type RefWords = [[u16; scope_core::refwave::COLS]; scope_core::refwave::SLOTS];

impl<'a> TakeRunner<'a> {
    /// The record depth override of `SHADOW DEPTH` (None = the menu's depth).
    pub fn depth(&self) -> Option<Depth> {
        self.depth
    }

    /// `SHADOW DEPTH`: the record depth override, None = the menu's depth (the caller re-applies
    /// the menu and restarts the acquisition).
    pub fn set_depth(&mut self, depth: Option<Depth>) {
        self.depth = depth;
    }

    /// Sets the FFT view config (every console FFT site of the fw).
    pub fn set_fft_view(&mut self, f: &fft::Fft) {
        self.res.view.set(f);
    }

    /// The Math option (None = lane 1 shows CH2) and the menu probe factors of
    /// CH1 / CH2; the runs draw it over their setup (both channels on).
    /// `measure_math` = Measure Source Math (the runs measure the Math stream,
    /// scope_core::take::Config::measure_math, with an op set).
    #[cfg_attr(target_os = "none", optimize(size))] // once per run start
    #[inline(never)] // its compare inline in the fw's run start costs flash
    pub fn set_math(&mut self, op: Option<OpChoice>, probe: [u16; 2], measure_math: bool) {
        self.res.math_measured = measure_math;
        let math = MathChoice { op, probe };
        if math == self.res.math {
            return;
        }
        self.res.math = math;
        // A Math value published before is not one of this choice: `latest_math` gives none (the
        // run's setup, generation and FFT stay), and the next run measures again.
        // The channels' values do not depend on the choice.
        if let Some(l) = self.res.latest_meas.as_mut() {
            l.math = RunMeas::NONE;
            (l.math_mean, l.math_var) = (None, 0);
        }
        self.res.meas_renewed[Lane::Math.slot()] = RenewedAt::NEVER;
        // An FFT of the Math signal before is not one of this: with the view off or on Math the
        // results, the trace and its Hold start again (as `set_fft_view`); a view on CH1 / CH2
        // goes on.
        let of_math = |v: fft::Fft| !v.on || v.source.draws(scope_core::take::FftSource::Math);
        if self.res.view.cfg().is_none_or(of_math) {
            self.res.view.restart();
            self.bufs.latest_fft = None;
            self.bufs.hold.new_fft_signal();
        }
    }

    /// The generator tone the next runs' measure reads bin (uHz; None = off; tone.rs,
    /// meas_stream::LevelHistogram::with_tone).
    pub fn set_tone(&mut self, f_uhz: Option<u64>) {
        self.tone_uhz = f_uhz.and_then(NonZeroU64::new);
    }

    /// The HOR page 2 Hold mode; a change resets the held state.
    pub fn set_hold(&mut self, mode: HoldMode) {
        self.bufs.hold.set_mode(mode);
    }

    /// Acquisition ETS (hold_ets.rs): on = the display lanes feed / draw from the Hold buffer's
    /// bins (after `set_hold`: ETS keeps Hold at Normal).
    pub fn set_ets(&mut self, on: bool) {
        self.bufs.hold.set_ets(on);
    }

    /// Trend takes or leaves span lane 1 (a switch resets lane 1's half of the hold buffer).
    pub fn set_trend(&mut self, on: bool) {
        self.bufs.hold.set_trend_owner(on);
    }

    /// The Acquisition ETS state (the HOR cell's tag, `ETS?`).
    pub fn ets_state(&self) -> scope_core::hold::EtsState {
        self.bufs.hold.ets_state()
    }

    /// The hold state (the lane-1 Trend ring).
    pub fn hold(&mut self) -> &mut Hold {
        &mut self.bufs.hold
    }

    /// The FFT view config, every field; None = not set since boot.
    pub fn fft_view_cfg(&self) -> Option<fft::Fft> {
        self.res.view.cfg()
    }

    /// `arena` = the fw's arena static: the TakeRunner is its only user (the REF words borrow it
    /// through `ref_arena`). `bufs` = the fw's TakeRunBufs static, likewise only the TakeRunner's.
    /// `cycles` = a free-running cycle counter (`LOOP READY?`, `LOOP SUMS?`): the fw's clock, a
    /// model's `|| 0`.
    pub fn new(
        arena: &'a mut Arena,
        bufs: &'a mut TakeRunBufs,
        readout: &'a scope_core::readout::ReadOut,
        cycles: fn() -> u32,
    ) -> Self {
        TakeRunner {
            run: None,
            since_ms: 0,
            outcome: Outcome::Idle,
            depth: None,
            tone_uhz: None,
            res: Results::new(),
            arena,
            bufs,
            readout,
            clock: StepClock::new(cycles),
        }
    }

    /// Once per main-loop pass after the run steps and before the loop's next `start`: a
    /// finished frame goes to the compositor's span port (fpgamap::spans::FrameUpload::pass), both
    /// lanes EMPTY in XY mode (the xy plane draws instead; an off channel's lane is EMPTY already).
    /// While a swap is pending the frame stays owed: dropped only when a newer run starts first;
    /// otherwise retried each pass (no wait, `start` not delayed). when the acquisition setup is
    /// gone (`has_setup` false after true) an owed frame is dropped and one clear upload (both
    /// lanes EMPTY) follows, retried each pass while a swap is pending; a new acquisition cancels
    /// it (its runs upload their own frames). Not inlined, slow flash: keeps the code out of the
    /// main loop (fast-flash margin, R5); the 602-write loop itself (fpgamap) is fast.
    #[inline(never)]
    pub fn upload_spans<B: Bus>(
        &mut self,
        mut bus: B,
        has_setup: bool,
    ) -> crate::spans::PassResult {
        self.bufs.frame.pass(&mut bus, has_setup)
    }

    /// A finished trace frame not uploaded yet (SHADOW LOOP? 'owed').
    pub fn spans_owed(&self) -> bool {
        self.bufs.frame.owed()
    }

    /// Trace frames dropped since the last call: an owed frame replaced by the run's `finished`
    /// frame before its upload, or dropped without an acquisition setup (SHADOW LOOP? 'drop'). A
    /// Math lane-2 read waits for the owed frame, it drops none.
    pub fn take_span_drops(&mut self) -> u32 {
        self.bufs.frame.take_dropped()
    }

    /// What the last run ended with, or that one runs.
    pub fn outcome(&self) -> &Outcome {
        &self.outcome
    }

    /// Sets the outcome without a run, for the tests of what a console command answers to it.
    #[cfg(not(target_os = "none"))]
    pub fn set_outcome(&mut self, outcome: Outcome) {
        self.outcome = outcome;
    }

    pub fn active(&self) -> bool {
        self.run.is_some()
    }

    /// B3: the finished run's (display window, record generation) while it belongs to the shown
    /// record (same setup, same record generation); None = no finished run of this record (SHADOW?
    /// says why).
    pub fn current(&self, setup: Option<&Setup>, rec: RecordView) -> Option<(Window, u32)> {
        match self.outcome {
            Outcome::Spans { setup: s, win, gen } if setup == Some(&s) && gen == rec.gen => {
                Some((win, gen))
            }
            _ => None,
        }
    }

    /// The own spans of the finished run.
    pub fn spans(&self) -> &[[Span; SPAN_COLS]; 2] {
        self.bufs.frame.cur()
    }

    /// The setup of the newest finished run: `shown_spans` is its frame while nothing is owed
    /// (`spans_owed`), also after later runs ended without a frame.
    pub fn shown_setup(&self) -> Option<&Setup> {
        self.res.latest_meas.as_ref().map(|l| &l.setup)
    }

    /// Span lane 2 as last written to the span port (FRAME? S 3 lines).
    pub fn shown_lane2(&self) -> &[Span; SPAN_COLS] {
        self.bufs.frame.shown_lane2()
    }

    /// FRAME? end line `lanes` flag: the shown S lines (lanes 0..2) are the whole last uploaded
    /// frame.
    pub fn shown_all_valid(&self) -> bool {
        self.bufs.frame.shown_valid() && self.bufs.frame.shown_lane2_valid()
    }

    /// The last trace frame written to the span port (FRAME? S lines).
    pub fn shown_spans(&self) -> &[[Span; SPAN_COLS]; 2] {
        self.bufs.frame.shown()
    }

    /// Measure results of the last run in lane slot `slot` (`Lane::slot`), none unless it finished.
    pub fn meas(&self, slot: usize) -> RunMeas {
        match (&self.outcome, &self.res.latest_meas) {
            (Outcome::Spans { .. }, Some(l)) => *l.of_slot(slot),
            _ => RunMeas::NONE,
        }
    }

    /// The measure results of the newest finished run while it belongs to the shown record (same
    /// acquisition setup, record generation unchanged); None = no such run (main loop only).
    pub fn latest_meas(&self, setup: Option<&Setup>, rec: RecordView) -> Option<&LatestMeas> {
        self.res.latest_meas.as_ref().filter(|l| l.is_of_shown(setup, rec))
    }

    /// The Math stream's measure result of the newest finished run while it belongs to the shown
    /// record; None = no such result (the measure source is the channels, Math is not measured yet,
    /// or no run finished).
    pub fn latest_math(&self, setup: Option<&Setup>, rec: RecordView) -> Option<&RunMeas> {
        let l = self.latest_meas(setup, rec)?;
        (l.math_source && l.math.levels.is_some()).then_some(&l.math)
    }

    /// The FFT summary of the newest finished FFT run while it belongs to the shown record (same
    /// acquisition setup, and the spectrum itself from the shown record generation: a kept result
    /// of an older generation is no summary of the shown record, `LatestFft::gen`), the view as
    /// drawn now (`fft_view::drawn_cfg`); None = no such run. Valid while a later loop run is
    /// Running (`SHADOWF?` without a page; main loop only).
    #[inline(never)]
    pub fn latest_fft(&self, setup: Option<&Setup>, rec: RecordView) -> Option<LatestFft> {
        self.latest_meas(setup, rec)?;
        self.bufs.latest_fft.filter(|l| l.gen == rec.gen).map(|l| self.as_drawn(l))
    }

    /// `l` with its view config as drawn now.
    fn as_drawn(&self, l: LatestFft) -> LatestFft {
        LatestFft { view: l.view.map(|(c, marker)| (self.res.view.drawn(&c), marker)), ..l }
    }

    /// The peak of the last finished FFT run (as `fft`): `Run::peak_dbfs` and whether the run has a
    /// view; the FFT label input (ui::fft_label::shown_peak).
    #[inline(never)]
    pub fn fft_peak(&self) -> Option<fft::RunPeak> {
        let f = self.res.fft.as_ref()?;
        (f.done && !f.is_raw())
            .then(|| fft::RunPeak { peak: f.run.peak_dbfs(), of_view: f.view.is_some() })
    }

    /// The two FFT view traces (the peak table builds from the drawn one, scope_core::fft_peaks).
    pub fn fft_traces(&self) -> &[Trace; 2] {
        &self.bufs.view_trace
    }

    /// The peak (bin, dBFS code) of each CH1+CH2 view trace (None = no run of that trace since its
    /// restart); the per-spectrum peak read-out (ui::fft_label::FftLabel::with_lanes, `FFT?`).
    #[inline(never)]
    pub fn fft_lane_peaks(&self) -> [Option<fft::Peak>; 2] {
        [self.bufs.view_trace[0].peak(), self.bufs.view_trace[1].peak()]
    }

    /// The FFT view is on with its source channel on, and the shown record `rec` of `setup` has no
    /// FFT (`fft::view_lacks_fft`: a running roll, a held record whose written samples fell below
    /// what the take reads): the label's reason. The same inputs as `pace_fft`.
    #[cfg_attr(target_os = "none", optimize(size))] // as `pace_fft`
    #[inline(never)]
    pub fn fft_lacks_record(&self, setup: &Setup, rec: &RecordView) -> bool {
        fft::view_lacks_fft(self.res.view.cfg(), setup, rec, |n| self.res.fft_is_short(rec.gen, n))
    }

    /// run FFT of the last finished run (main loop only); None = no FFT asked or the run did not
    /// finish. Inlined into its cold caller, the console's page reply.
    #[inline]
    pub fn fft(&self) -> Option<RunFft<'_>> {
        let f = self.res.fft.as_ref()?;
        Some(RunFft { summary: self.as_drawn(f.summary()?), cols: f.run.cols() })
    }
}

#[cfg(test)]
#[path = "../take_run_tests.rs"]
mod tests;
