//! TakeRunner driver: the MCU's own analysis of a record (the take plan): the held record (STOP /
//! finished Single) or, in the take loop, the newest finished one. One step per main-loop pass:
//! the display window as written, the shown lanes popped straight into `crate::spans` (no sample
//! buffer), release. Measurements (levels, timing) and the FFT (`fft_mcu`, in the 16 KB arena) are
//! computed from the same pops; results belong to one record (tied to the setup and the record
//! generation). The step machine is generic over `Bus + Burst`, host-tested on the FIFO model
//! (take_run_tests.rs). The console commands that drive it are in README.md.

use crate::take;
use crate::window;
use crate::{Burst, Bus, regs};
use core::num::{NonZeroU32, NonZeroU64};
use core::ptr::addr_of_mut;
use scope_core::acq::Depth;
use scope_core::chan_math::OpChoice;
use scope_core::fft;
use scope_core::fft_mcu;
use scope_core::fft_peaks::ShownPeaks;
use scope_core::fft_view::{self, Trace};
use scope_core::hold::{self, Hold, HoldMode};
use scope_core::meas_stream::{CodeSums, LevelHistogram, Rail, SignalLevels, Timing, TimingResult};
use scope_core::measure::Power;
use scope_core::setup::Setup;
use scope_core::spans::LaneOwner;
use scope_core::spans::{SPAN_COLS, Span};
use scope_core::take::{ARENA_POINTS, ComputeStep, FftSize, FftTake};
use scope_core::take::{Lane, Plan, Purpose, Step};
use scope_core::timebase::Tb;
use scope_core::window::{Render, Window};

/// The record generation and RUN/STOP state of the readers of the record (`crate::acquire`).
use scope_core::record_view::RecordView;

mod arena;
mod cold;
#[cfg(feature = "debug-cmds")]
mod debug_reads;
mod done;
pub use done::ViewKey;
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
pub use fft_state::{LatestFft, RunFft, TooLarge};
pub(crate) use pops::pop_burst;
pub use pops::{DecodeSink, STAGE};
use request::MathChoice;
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
    /// The codes of CH1 and CH2 during read 0 of Math, in the half of CH2, measured after Math.
    MathChannels([CodeSums; 2]),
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

/// The Math stream's result with the power values that go with it.
#[derive(Clone, Copy, Debug)]
pub struct MathMeas {
    pub run: RunMeas,
    /// A channel the op reads is at its rail in the record of `run`, which is then no true result.
    pub at_rail: bool,
    /// The variances of the codes of CH1 and CH2 in the record of `run`: they tell an alias
    /// (`scope_core::measure::Update::is_alias`).
    pub variances: [u16; 2],
    /// From the last run that found both channels and Math on one signal (`publish_meas`), kept
    /// until the next one; None before the first, and as soon as one of the three results gives no
    /// power value.
    pub power: Option<Power>,
}

impl MathMeas {
    const NONE: Self =
        MathMeas { run: RunMeas::NONE, at_rail: false, variances: [0; 2], power: None };
}

/// The measure results of the newest finished run: its acquisition setup, record generation
/// (acquire::record_gen), a sequence number (+1 per published run that renewed a lane of the
/// measure source; a run that only carried their published values, or measured a held record again
/// after a pan or a look at another time base, keeps it: the fw counts a changed
/// number as a new measurement for autoset, self-cal and the statistics), both channels and the
/// Math stream (main loop only; `start` leaves it as it is).
#[derive(Clone, Copy, Debug)]
pub struct LatestMeas {
    pub setup: Setup,
    /// The time base of the picture the run drew (`RecordView::picture_tb`); the results are of the
    /// whole record, whatever it is.
    pub picture_tb: Tb,
    /// `RecordView::record_gen`.
    pub gen: u32,
    pub seq: u32,
    /// The channels' results; with a Math source up to MEAS_RENEW_MS older than the run.
    pub ch: [RunMeas; 2],
    /// The Math stream's result, empty with a channel source.
    pub math: MathMeas,
    /// The measure source of the run is the Math stream, not the channels.
    pub math_source: bool,
}

impl LatestMeas {
    /// The results are of the record `gen` (`RecordView::record_gen`) of `setup`. They are of the
    /// whole record, so a pan (another h_pos in one generation) keeps them.
    fn is_of(&self, setup: &Setup, gen: u32) -> bool {
        self.gen == gen && self.setup == Setup { h_pos_ps: self.setup.h_pos_ps, ..*setup }
    }

    /// The result in lane slot `slot` (`Lane::slot`).
    fn of_slot(&self, slot: usize) -> &RunMeas {
        self.ch.get(slot).unwrap_or(&self.math.run)
    }

    fn of_slot_mut(&mut self, slot: usize) -> &mut RunMeas {
        self.ch.get_mut(slot).unwrap_or(&mut self.math.run)
    }
}

/// The facts of a held record from the first run that took it.
#[derive(Clone, Copy)]
struct HeldRecord {
    /// `RecordView::record_gen`
    gen: u32,
    /// The channels' running means of its first take: the FPGA mean follows the live input.
    means: [i8; 2],
    /// The crossing of its first INTERP picture (`trig_align::HeldTrace`); None before it.
    crossing: Option<scope_core::trig_align::Crossing>,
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
    /// What later runs keep of the held record (STOP, finished Single) they take again.
    held_record: Option<HeldRecord>,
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
    /// A take of `n` points on record `gen` is one the held record is too short for (`fft_short`:
    /// the same generation, `n` at or above the smallest N it skipped).
    fn fft_is_short(&self, gen: u32, n: u16) -> bool {
        self.fft_short.is_some_and(|(g, skipped)| g == gen && n >= skipped)
    }

    const fn new() -> Self {
        Results {
            #[cfg(feature = "debug-cmds")]
            seen_gen: None,
            math_result: None,
            held_record: None,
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
        if !self.latest_meas.as_ref().is_some_and(|l| l.is_of(s, gen)) {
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
    /// The low-pass of the measure or FFT read of the Math stream after its points so far.
    math_filter: scope_core::chan_math::LpfState,
    /// `MathMeas::at_rail` of the Math levels read so far.
    math_at_rail: bool,
    /// `MathMeas::variances` of the Math levels, once they are read.
    math_variances: [u16; 2],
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
    /// The record depth override of the debug command `SHADOW DEPTH` (`TakeRunner::depth`).
    #[cfg(feature = "debug-cmds")]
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
    /// Spans (Done, after the FFT view replaced lane 1), `redraw` where a deferred FFT publish
    /// or a changed view draws the spectrum into the last finished frame; `start` in
    /// `TakeRunner::start` (an owed frame stays owed). A failed or preempted run never finishes a
    /// frame: the last finished one stays shown. Main loop only.
    frame: crate::spans::FrameUpload,
    /// The measure of the running run per half (`Lane::half`), ~550 B each.
    meas: [MeasState; 2],
    /// FFT view trace state across take runs (fft_view::Trace).
    view_trace: [Trace; 2],
    /// The lines of the computing FFT, until its trace takes those of its peaks. One for both FFT
    /// slots: a run computes in `Results::fft` only without an `fft_next` (`pace_fft` drops it),
    /// and a new `fft_next` waits until the one before is published (`FftWait`).
    fft_lines: fft_mcu::Lines,
    /// The peaks of the spectrum last drawn into the frame.
    peaks: ShownPeaks,
    /// The FFT summary of the newest finished FFT run (kept while later runs restart
    /// `Results::fft`); here, not in `Results`: AcqState's size budget (fw pass/state.rs).
    latest_fft: Option<LatestFft>,
    view_key: ViewKey,
    /// The HOR page 2 Hold state over the finished frames (`hold_frame`; 2400 B of words + tags,
    /// the lane-1 half shared with the Trend ring).
    hold: Hold,
}

// RAM budget of `Hold`, at most 2576 B = 2432 B of words and tags + 12 B for Mask (counts, Mask-off
// latch, lane-1 owners) + 64 B for ETS (state, counts, 20-entry residue histogram) + 60 B for the
// kept setup of the held frames + 8 B for the count of statistics resets the Trend ring follows (1
// B and its padding).
const _: () = assert!(core::mem::size_of::<Hold>() <= 2444 + 64 + 60 + 8);
// all buffers together, on the 64-bit host (the thumb target is smaller); 600 B are `fft_lines`,
// 2 * 20 B the kept lines of the peak table, 96 B the shown peaks (`peaks`, made once a spectrum)
const _: () = assert!(core::mem::size_of::<TakeRunBufs>() <= 8712);

impl TakeRunBufs {
    pub const fn new() -> Self {
        TakeRunBufs {
            frame: crate::spans::FrameUpload::new(),
            meas: [MeasState::Idle, MeasState::Idle],
            view_trace: [Trace::new(), Trace::new()],
            fft_lines: fft_mcu::Lines::EMPTY,
            peaks: ShownPeaks::EMPTY,
            latest_fft: None,
            view_key: ViewKey(0),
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
            addr_of_mut!((*p).fft_lines).write(fft_mcu::Lines::EMPTY);
            addr_of_mut!((*p).peaks).write(ShownPeaks::EMPTY);
            addr_of_mut!((*p).latest_fft).write(None);
            addr_of_mut!((*p).view_key).write(ViewKey(0));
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
    /// Sets the FFT view config (every console FFT site of the fw).
    pub fn set_fft_view(&mut self, f: &fft::Fft) {
        self.res.view.set(f);
        self.bufs.view_key = self.bufs.view_key.changed();
    }

    /// The Math option (None = lane 1 shows CH2) and the menu probe factors of CH1 / CH2; the runs
    /// draw it over their setup (both channels on). `measure_math` = Measure Source Math (the runs
    /// measure the Math stream, scope_core::take::Config::measure_math, with an op set).
    #[cfg_attr(target_os = "none", optimize(size))] // once per run start
    #[inline(never)] // its compare inline in the fw's run start costs flash
    pub fn set_math(&mut self, op: Option<OpChoice>, probe: [u16; 2], measure_math: bool) {
        self.res.math_measured = measure_math;
        let math = MathChoice { op, probe };
        if math == self.res.math {
            return;
        }
        self.res.math = math;
        self.bufs.view_key = self.bufs.view_key.changed();
        // A Math value published before is not one of this choice: `latest_math` gives none (the
        // run's setup, generation and FFT stay), and the next run measures again.
        // The channels' values do not depend on the choice.
        if let Some(l) = self.res.latest_meas.as_mut() {
            l.math = MathMeas::NONE;
        }
        self.res.meas_renewed[Lane::Math.slot()] = RenewedAt::NEVER;
        // An FFT of the Math signal before is not one of this: with the view off or on Math the
        // results, the trace and its Hold start again (as `set_fft_view`); a view on CH1 / CH2 goes
        // on.
        let of_math = |v: fft::Fft| !v.on || v.source.draws(scope_core::take::FftSource::Math);
        if self.res.view.cfg().is_none_or(of_math) {
            self.res.view.restart();
            self.bufs.latest_fft = None;
            self.bufs.hold.new_fft_signal();
        }
    }

    /// The generator tone the next runs' measure reads bin (uHz; None = off; tone.rs,
    /// meas_stream::LevelHistogram::of_channel).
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
    /// `cycles` = a free-running cycle counter (for `step_times`): the fw's clock, a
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
            #[cfg(feature = "debug-cmds")]
            depth: None,
            tone_uhz: None,
            res: Results::new(),
            arena,
            bufs,
            readout,
            clock: StepClock::new(cycles),
        }
    }

    /// Once per main-loop pass after the run steps and before the loop's next `start`: a finished
    /// frame goes to the compositor's span port (fpgamap::spans::FrameUpload::pass), both lanes
    /// EMPTY in XY mode (the xy plane draws instead; an off channel's lane is EMPTY already). While
    /// a swap is pending the frame stays owed: dropped only when a newer run starts first;
    /// otherwise retried each pass (no wait, `start` not delayed). when the acquisition setup is
    /// gone (`has_setup` false after true) an owed frame is dropped and one clear upload (both
    /// lanes EMPTY) follows, retried each pass while a swap is pending; a new acquisition cancels
    /// it (its runs upload their own frames). Not inlined: keeps the code out of the main loop; the
    /// span write loop itself (`spans::push_lanes`) is fast.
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

    /// The finished run's (display window, record generation) while it belongs to the shown record
    /// (same setup, same record generation); None = no finished run of this record (SHADOW? says
    /// why).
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
    /// acquisition setup but for h_pos, the same record); None = no such run (main loop only).
    pub fn latest_meas(&self, setup: Option<&Setup>, rec: RecordView) -> Option<&LatestMeas> {
        self.res
            .latest_meas
            .as_ref()
            .filter(|l| setup.is_some_and(|s| l.is_of(s, rec.record_gen())))
    }

    /// The Math stream's measure result of the newest finished run while it belongs to the shown
    /// record and to the Math option `op` and the probe factors `probe` of the menu, which can be
    /// ahead of the last `set_math`; None = no such result (the measure source is the channels,
    /// Math is not measured yet, or no run finished).
    pub fn latest_math(
        &self,
        setup: Option<&Setup>,
        rec: RecordView,
        op: Option<OpChoice>,
        probe: [u16; 2],
    ) -> Option<&MathMeas> {
        let l = self.latest_meas(setup, rec)?;
        let of_menu = self.res.math == MathChoice { op, probe };
        (of_menu && l.math_source && l.math.run.levels.is_some()).then_some(&l.math)
    }

    /// The FFT summary of the newest finished FFT run while it belongs to the shown record (same
    /// acquisition setup, and the spectrum itself from the shown record generation: a kept result
    /// of an older generation is no summary of the shown record, `LatestFft::gen`), the view as
    /// drawn now (`fft_view::drawn_cfg`); None = no such run. Valid while a later loop run is
    /// Running (`SHADOWF?` without a page; main loop only).
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // asked by the console alone
    pub fn latest_fft(&self, setup: Option<&Setup>, rec: RecordView) -> Option<LatestFft> {
        self.latest_meas(setup, rec)?;
        self.bufs.latest_fft.filter(|l| l.gen == rec.gen).map(|l| self.as_drawn(l))
    }

    /// `l` with its view config as drawn now.
    fn as_drawn(&self, l: LatestFft) -> LatestFft {
        LatestFft { view: l.view.map(|(c, marker)| (self.res.view.drawn(&c), marker)), ..l }
    }

    /// The peak of the one spectrum in the finished frame, the FFT label's input
    /// (ui::fft_label::shown_peak): it changes with the picture, not with a start.
    #[inline(never)]
    pub fn fft_peak(&self) -> Option<fft::RunPeak> {
        self.fft_lane_peaks()[0].map(|peak| fft::RunPeak { peak, of_view: true })
    }

    /// The FFT view is on with its source channel on, and the shown record `rec` of `setup` has no
    /// FFT (`fft::view_lacks_fft`: a running roll, a held PEAK record, a held record whose
    /// written samples fell below what the take reads): the label's reason. The same inputs as
    /// `pace_fft`.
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
