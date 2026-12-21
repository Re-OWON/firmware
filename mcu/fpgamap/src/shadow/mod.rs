//! Shadow driver: the MCU's own analysis of a record (design ../docs/30-take-plan): the held record (STOP / finished
//! Single) or, in the shadow loop (app::shadow_loop, run by fw pass/shadow.rs, on by default), the newest finished one. Console `SHADOW` starts one run:
//! fpgamap::take's plan, one step per main-loop pass (as
//! start::ScreenWait): the display window as written (a screen take reads the render's window, docs/35-readout
//! 'window'), the shown lanes popped straight into fpgamap::spans (no sample buffer), release, the display window
//! restored. `SHADOW?` (fw console_cmd/shadow.rs) then reads the composite back (capture_compare + fpgamap::glass::trace_compare) and replies the
//! counts.
//! Measure (the only measurement path: interface v3 has no FPGA measure engine): read 0 feeds Levels (the levels
//! lane from its FFT read 0 pops: shared FFT pops) and Timing runs from the read-0 codes kept in the arena
//! (Step::Replay, one-read measure: the arena free, no FFT; take::Plan::ram_lanes), from the 8K FFT input codes in the
//! arena before compute step 0 (the levels lane, take::Plan::fft_codes_lane) or a FIFO read 1; each finished
//! run publishes them (`latest_meas`, the input of fpgamap::measure::Update in fw pass/acq.rs); `SHADOWM? <ch>` (fw console_cmd/shadow.rs)
//! replies the raw numbers.
//! FFT (`SHADOW FFT ..`, the only FFT path: no FPGA FFT block in v3): the FFT take's pops go into the 16 KB
//! ARENA (fft_mcu::Run::load, 64-pop staging), each Compute step = one fft_mcu step; `SHADOWF? [p]` (fw console_cmd/pages.rs) replies
//! the spectrum (peak + 300 columns), judged host-side (FFT test rows).
//! ARENA = the shared 16 KB RAM arena; its owner = take::arena_owner (the run, a pending deferred FFT, a RAW result
//! or free). Borrowed while free for the shown REF words (`ref_arena`, 8.x-REF).
//! `SHADOW DEPTH` sets the record depth (FFT N <= depth); the run reads the record at the display window the fw wrote
//! (Window::at); results belong to one record: cleared at start, tied to setup + record generation
//! (acquire::record_gen); a preempted run ends Failed; the FFT view config is echoed.
//! The step machine lives here, generic over `Bus + Burst` (the fw: FpgaBus + DMA, fw/src/shadow.rs
//! FifoIo), host-tested on the FIFO model (shadow_tests.rs); the fw keeps the DMA impl and the arena + ShadowBufs statics.

use crate::spans::{Span, SPAN_COLS};
use core::ptr::addr_of_mut;
use crate::start::Setup;
use crate::take::{self, Plan, Purpose, Step};
use crate::window::{self, Render, Window};
use crate::meas_stream::{LevelResult, Levels, Levels2, Timing, TimingResult};
use crate::fft;
use crate::fft_mcu::{self, Spectrum};
use crate::fft_view::{self, Trace};
use crate::take::{FftSize, FftTake, ARENA_POINTS, FFT_COMPUTE_STEPS};
use crate::acq::Depth;
use crate::chan_math::LaneOwner;
use crate::hold::{self, Hold, HoldMode};
use crate::{refwave, regs, Burst, Bus};

/// The record generation and RUN/STOP state of the readers of the record (`crate::acquire`).
pub use crate::acquire::RecordView;

/// The O3/O4 arena (take::ARENA_BYTES = 16 KB) as the Shadow sees it; the storage is a fw static.
pub type Arena = [[i16; 2]; ARENA_POINTS];

mod done;
mod fft_state;
mod pops;

use done::*;
use fft_state::*;
pub use fft_state::{FftShadow, LatestFft};
pub use pops::{DecodeSink, COMPUTE_BASE_TAG, DECODE_TAG, DEFER_TAG, SPAN_UPLOAD_TAG, STAGE, TAKE_TAG};

/// One channel's measure shadow: Levels during read 0, Timing during read 1 (one at a time, ~550 B each).
enum MeasState {
    Idle,
    Levels(Levels),
    Timing(Timing),
}

/// Measure results per channel of the last run (levels of read 0, timing of read 1, the running mean of its take).
#[derive(Clone, Copy, Debug, Default)]
pub struct MeasShadow {
    pub levels: Option<LevelResult>,
    pub timing: Option<TimingResult>,
    /// FPGA running mean (TRIG_MEAN, codes) captured with the take of this record (capture_run_means).
    pub run_mean: Option<i8>,
    /// This is the Math stream's result (take::MATH_LANE, slot of lane 0; the other slot is empty), not a channel's.
    pub math: bool,
}

/// The measure results of the newest finished run: its acquisition setup, record generation (acquire::record_gen),
/// a sequence number (+1 per published run that renewed a measured lane; a K16 measure-thinned run that only carried
/// the published values keeps it, FFT16-RATE D4 / MEAS-CARRY-AUTOSET: the fw counts a changed number as a new
/// measurement for autoset / self-cal) and both channels (main loop only; `start` clears MEAS_OUT, this stays).
#[derive(Clone, Copy, Debug)]
pub struct LatestMeas {
    pub setup: Setup,
    pub gen: u32,
    pub seq: u32,
    pub ch: [MeasShadow; 2],
}

/// The results and FFT state of the shadow runs (field `res` of `Shadow`, main loop only): the measure results, the
/// FFT slots, the FFT view config and the counters. The buffers >= 1 KB are the arena and `ShadowBufs` (fw statics the
/// Shadow borrows).
struct Results {
    /// Record generation the compare extents in the arena belong to (`SeenSpans`, after the REF words; None = no compare
    /// since the last `start`, or the last compare found the arena owned).
    seen_gen: Option<u32>,
    /// Measure results per channel of the running / last run.
    meas_out: [MeasShadow; 2],
    /// The running means of the held record of a record generation (acquire::record_gen), from its first take: the
    /// FPGA mean follows the live input, a held record (STOP, finished Single) is re-taken by later runs.
    held_run_means: Option<(u32, [i8; 2])>,
    /// The measure results of the newest finished run.
    latest_meas: Option<LatestMeas>,
    meas_seq: u32,
    /// Loop ms at which the run that published lane slot `lane & 1` of `latest_meas` measured it (K16 measure
    /// thinning, take::Config::meas_age; a slot carried by a thinned run keeps its time). NO_RENEW = no own value
    /// (a run renewing exactly at ms u32::MAX reads as none: one extra measure, harmless; 8 B, not 16: AcqState guard).
    meas_renewed: [u32; 2],
    /// FFT shadow result of the last finished run.
    fft: Option<FftState>,
    /// The deferred FFT (see `next_phase`); published into `fft` in place (swap, no FftState copy on the stack).
    fft_next: Option<FftState>,
    /// Phase of `fft_next` (meaningful only while it is Some; kept beside it, not wrapping it: no FftState move).
    next_phase: NextPhase,
    /// Compute overlap: the deferred take of the active run while `fft_next` is still the computing FFT of the run
    /// before it (`FftWait`).
    fft_wait: Option<FftWait>,
    /// Config of the last FFT view trace update (a change of the trace settings restarts it, fft_view::restarts).
    view_last: Option<fft::Fft>,
    /// A view config change touched the trace settings since the last view update: the next view update restarts the
    /// trace.
    view_restart: bool,
    /// The FFT view config set by the fw (console FFT / FFT view); None = not set since boot.
    fft_view: Option<fft::Fft>,
    /// Measure pop cycles since LOOP CLEAR: FIFO reads vs Levels/Timing consumer (LOOP SUMS?).
    meas_rd_cyc: u64,
    meas_cons_cyc: u64,
    /// READY wait cycles per take kind since LOOP CLEAR (LOOP READY?).
    ready: ReadyStats,
    /// The Math option + the menu probe factors the fw set (`set_math`; chan_math::of_setup over the run's
    /// setup). 5 B, not the 32 B Math: AcqState size guard (fw pass/state.rs).
    math: MathChoice,
}

/// One take kind of `ReadyStats`: the READY waits (CMD_TAKE / CMD_REWINDOW written to READY seen), in cycles of the
/// Shadow's counter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct ReadyKind {
    pub sum_cyc: u64,
    pub n: u32,
    pub max_cyc: u32,
}

/// The READY waits of the run takes since LOOP CLEAR, the run's first take (CMD_TAKE) apart from its re-windows
/// (CMD_REWINDOW, the later takes of the same run); a wait that timed out or was aborted is not counted. Diagnostic only
/// (LOOP READY?): the cycle counter is read where the take is written and where READY is seen, no bus access of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ReadyStats {
    first: ReadyKind,
    rewin: ReadyKind,
    /// The cycle counter at the last take write and its kind (true = re-window).
    start: u32,
    start_rewin: bool,
}

impl ReadyStats {
    const fn new() -> Self {
        let k = ReadyKind { sum_cyc: 0, n: 0, max_cyc: 0 };
        ReadyStats { first: k, rewin: k, start: 0, start_rewin: false }
    }

    /// READY seen at `now`: counted to the kind of the take written at `start`.
    fn seen(&mut self, now: u32) {
        let cyc = now.wrapping_sub(self.start);
        let k = if self.start_rewin { &mut self.rewin } else { &mut self.first };
        (k.sum_cyc, k.n, k.max_cyc) = (k.sum_cyc + u64::from(cyc), k.n.wrapping_add(1), k.max_cyc.max(cyc));
    }
}

/// The Math choice of the fw (`Shadow::set_math`): the option (chan_math::MATH_OPTIONS index, 0 = none),
/// the menu probe factors of CH1 / CH2 and Measure Source Math. The size of the former `(u8, [u16; 2], bool)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MathChoice {
    op: u8,
    probe: [u16; 2],
    measure: bool,
}
const _: () = assert!(core::mem::size_of::<MathChoice>() == core::mem::size_of::<(u8, [u16; 2], bool)>());

/// `Results::meas_renewed` of a slot without an own published value.
const NO_RENEW: u32 = u32::MAX;

impl Results {
    const fn new() -> Self {
        Results {
            seen_gen: None,
            meas_out: [MeasShadow { levels: None, timing: None, run_mean: None, math: false }; 2],
            held_run_means: None,
            latest_meas: None,
            meas_seq: 0,
            meas_renewed: [NO_RENEW; 2],
            fft: None,
            fft_next: None,
            next_phase: NextPhase::Taking,
            fft_wait: None,
            view_last: None,
            view_restart: false,
            fft_view: None,
            meas_rd_cyc: 0,
            meas_cons_cyc: 0,
            ready: ReadyStats::new(),
            math: MathChoice { op: 0, probe: [1, 1], measure: false },
        }
    }

    /// take::Config::meas_age at `ms` of a run of setup `s` (measuring the Math stream: `math`): per lane slot the age
    /// of its published value, u32::MAX = none for this setup and measure source (`latest_meas` of another setup).
    fn meas_age(&self, s: &Setup, math: bool, ms: u32) -> [u32; 2] {
        let same = self.latest_meas.as_ref().is_some_and(|l| l.setup == *s && l.ch[0].math == math);
        self.meas_renewed.map(|t| if same && t != NO_RENEW { ms.wrapping_sub(t) } else { u32::MAX })
    }

    /// The arena's owner now (take::arena_owner of the shadow state).
    fn arena_owner(&self, run_active: bool) -> take::Owner {
        arena_owner_of(&self.fft_next, &self.fft, run_active)
    }
}

/// `Results::arena_owner` over the two FFT slots (a caller holding a borrow of another `Results` field).
fn arena_owner_of(fft_next: &Option<FftState>, fft: &Option<FftState>, run_active: bool) -> take::Owner {
    take::arena_owner(run_active, fft_next.is_some(), fft.as_ref().is_some_and(|f| f.raw))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Idle,
    Running,
    /// Spans of the held record `gen` (acquire::record_gen) of `setup` built from `win` (the display window).
    Spans { setup: Setup, win: Window, gen: u32 },
    Failed(&'static str),
    /// The run's take got no record within Acq::ready_deadline_ms in Normal sweep (no trigger event yet,
    /// take::Plan::ready_timeout_waits): ended like a failure (release, restore, no spans), counted apart.
    Waiting,
}

/// A running shadow: the take plan on record `gen` of `setup`, display window `win`.
struct Run<'a> {
    plan: Plan,
    setup: Setup,
    win: Window,
    gen: u32,
    /// This run carries a deferred FFT take (FFT_NEXT).
    deferred: bool,
    /// The read-out claim of the run (Shadow or ShadowLoop), released when the run is dropped.
    claim: crate::readout::Claim<'a>,
    /// The written part of the run's record (`take::read_part`), read once at the display take's READY; None before.
    part: Option<take::Partial>,
    /// The trigger lane's sub-sample alignment skip of this run's display read (trig_align); None before it is read.
    align_skip: Option<u16>,
    /// The paired (Math) display read drawn so far when it pops in take::DISPLAY_CHUNK_POPS steps
    /// (spans::display_math_piece, S7-LPFSTEP); None before it and after its last piece.
    disp: Option<crate::spans::MathResume>,
}

impl Run<'_> {
    /// Restore writes the display window whenever the setup is unchanged (cfg.display = Window::at of it,
    /// also right after a RUN/STOP or a same-setup start); only after a setup change the new start's window stays.
    fn restore_ok(&self, setup: Option<&Setup>) -> bool {
        setup == Some(&self.setup)
    }

    /// The run's record is still the one shown (same setup, no restart / since start); else the outcome fails.
    fn same(&self, setup: Option<&Setup>, rec: RecordView) -> bool {
        crate::start::same_record(&self.setup, self.gen, setup, rec.gen)
    }
}

pub struct Shadow<'a> {
    run: Option<Run<'a>>,
    since_ms: u32,
    pub outcome: Outcome,
    /// B1: `SHADOW DEPTH` record depth override (None = the menu's, else Depth::S8K / S16K); read by the fw's menu_choices.
    depth: Option<Depth>,
    /// The generator frequency (uHz) the measure read 0 of each channel lane correlates with (tone.rs; None = no tone
    /// bin: neither Gain / Phase / Delay chosen nor a frequency-response sweep running).
    /// 0 = none (8 B, not an Option: AcqState's size budget, fw pass/state.rs).
    tone_uhz: u64,
    res: Results,
    /// the 16 KB arena (a fw static, `Arena`): FFT points, kept read-0 codes, a RAW record or the REF words, as
    /// `take::arena_owner` says (main loop only)
    arena: &'a mut Arena,
    /// The span frames, compare extents, measure states and FFT view trace (a fw static, `ShadowBufs`).
    bufs: &'a mut ShadowBufs,
    /// The read-out arbiter the runs claim at `start`.
    readout: &'a crate::readout::ReadOut,
    /// Free-running cycle counter of the measure step's split counters (`meas_split_cycles`): the fw's clock, a model's `|| 0`.
    cycles: fn() -> u32,
}

/// The run buffers of a `Shadow` (>= 1 KB each, 4.7 KB together): one fw static (fw shadow.rs BUFS), borrowed by
/// the Shadow for its life, so every reference into them is tied to a `Shadow` borrow. Not fields of `Shadow`: the
/// fw's Shadow lives in main's app state (a stack local), the buffers stay out of main's frame (host x86_64, test
/// `shadow_sizes`: Shadow 2544 B with the two pointers, ShadowBufs 4664 B). the SHADOW? compare extents (`SeenSpans`, 1200 B) live in the arena after the
/// REF words, not here.
pub struct ShadowBufs {
    /// The own spans of the last run and the last uploaded frame = the two buffers of
    /// fpgamap::spans::FrameUpload (ping-pong, 2 x 1200 B; `Shadow::spans` = its `cur`, `Shadow::shown_spans` = its
    /// `shown`), and the finished frame on its way to the compositor's span port (`Shadow::upload_spans`). `finished` where
    /// the outcome becomes Spans (Done, after the FFT view replaced lane 1) and where a deferred FFT publish redraws lane 1
    /// of a finished run; `start` in `Shadow::start` (an owed frame stays owed). A failed or preempted run never finishes
    /// a frame: the last uploaded trace stays shown. Main loop only.
    frame: crate::spans::FrameUpload,
    /// Levels / Timing run state of both lanes (~550 B each).
    meas: [MeasState; 2],
    /// FFT view trace state across shadow runs (fft_view::Trace).
    view_trace: [Trace; 2],
    /// The FFT summary of the newest finished FFT run (kept while later runs restart `Results::fft`); here, not in
    /// `Results`: AcqState's size budget (fw pass/state.rs).
    latest_fft: Option<LatestFft>,
    /// The HOR page 2 Hold state over the finished frames (`hold_frame`; 2400 B of words + tags, the
    /// lane-1 half shared with the Trend ring).
    hold: Hold,
}

// RAM review (2026-12-13-s4-ram-floor-fable.md): the hold state grows ShadowBufs by <= 2432 B; (review
// 2026-12-13-s4-3-fable.md): Mask adds <= 48 B of statics (12 B: counts, Mask-off latch, lane-1 owners); (review
// 2026-12-21-f5-ets-fable.md D8): ETS adds <= 64 B (state, counts, 20-entry residue histogram).
const _: () = assert!(core::mem::size_of::<Hold>() <= 2444 + 64);

impl ShadowBufs {
    pub const fn new() -> Self {
        ShadowBufs {
            frame: crate::spans::FrameUpload::new(),
            meas: [MeasState::Idle, MeasState::Idle],
            view_trace: [Trace::new(), Trace::new()],
            latest_fft: None,
            hold: Hold::new(),
        }
    }

    /// `new()` written field by field into `slot` (the fw's .bss static BUFS: no 8 KB temp on the boot stack); the same values.
    pub fn init(slot: &mut core::mem::MaybeUninit<Self>) -> &mut Self {
        let p = slot.as_mut_ptr();
        // SAFETY: `p` is the slot's valid, aligned pointer; every field is written exactly once (the `init_matches_new`
        // test compares them), so the slot is initialized for `assume_init_mut`.
        unsafe {
            crate::spans::FrameUpload::init(addr_of_mut!((*p).frame));
            addr_of_mut!((*p).meas).write([MeasState::Idle, MeasState::Idle]);
            // One trace per write: a [Trace; 2] temporary is a 1.2 KB stack frame in init_bufs (stack_frames limit 1024 B).
            let traces = addr_of_mut!((*p).view_trace) as *mut Trace;
            traces.write(Trace::new());
            traces.add(1).write(Trace::new());
            addr_of_mut!((*p).latest_fft).write(None);
            // in place: a Hold value write is a 2.4 KB temporary in init_bufs (stack_frames limit 1024 B)
            Hold::init(addr_of_mut!((*p).hold));
            slot.assume_init_mut()
        }
    }
}

/// The 4 REF slots x 300 words (`Shadow::ref_arena`).
pub type RefWords = [[u16; refwave::COLS]; refwave::SLOTS];

/// The composite extents of the last SHADOW? compare (fpgamap::glass::trace_compare `seen`), 2 lanes x 300 columns =
/// 1200 B; diagnosis only (SHADOWC?). kept in the arena right after the REF words (`arena_seen`), not in
/// ShadowBufs: valid while the arena stays free; every owner of the arena begins at a `start`, which drops them.
pub type SeenSpans = [[Span; SPAN_COLS]; 2];

/// Byte offset of `SeenSpans` in the arena (after the REF words).
const SEEN_AT: usize = core::mem::size_of::<RefWords>();

/// `arena` as the REF words while `owner` (the arena's owner now) lends it (take::Owner::ref_borrow).
fn ref_words(arena: &mut Arena, owner: take::Owner) -> Result<&mut RefWords, &'static str> {
    ref_and_seen(arena, owner).map(|(words, _)| words)
}

/// `arena` as the REF words (bytes 0..2400) and the compare extents (2400..3600) while `owner` lends it
/// (take::Owner::ref_borrow); two disjoint borrows of the arena.
fn ref_and_seen(arena: &mut Arena, owner: take::Owner) -> Result<(&mut RefWords, &mut SeenSpans), &'static str> {
    const { assert!(SEEN_AT + core::mem::size_of::<SeenSpans>() <= take::ARENA_BYTES) };
    owner.ref_borrow()?;
    let base: *mut u8 = (arena as *mut Arena).cast();
    // SAFETY: the arena is free (no run, no FFT state writes or reads it: checked above); both borrow `arena` (callers:
    // `&mut Shadow`, so no `start` / `poll` / `compute_step` runs until they end). The casts: 0..2400 and 2400..3600
    // are disjoint and inside the 16 KB arena (asserted above); u16 has the alignment of i16, Span (2 x i8) align 1,
    // and any bits are a valid u16 / Span.
    unsafe { Ok((&mut *base.cast::<RefWords>(), &mut *base.add(SEEN_AT).cast::<SeenSpans>())) }
}

/// The compare extents in `arena` (bytes 2400..3600, `ref_and_seen`); callers check the arena is free and the extents
/// are of the asked generation (`Shadow::seen`).
fn arena_seen(arena: &Arena) -> &SeenSpans {
    const { assert!(SEEN_AT + core::mem::size_of::<SeenSpans>() <= take::ARENA_BYTES) };
    // SAFETY: inside the arena (asserted above), Span align 1, any bits are a valid Span; a shared borrow of `arena`.
    unsafe { &*(arena as *const Arena).cast::<u8>().add(SEEN_AT).cast::<SeenSpans>() }
}

impl<'a> Shadow<'a> {
    /// The record depth override of `SHADOW DEPTH` (None = the menu's depth).
    pub fn depth(&self) -> Option<Depth> {
        self.depth
    }

    /// `SHADOW DEPTH <0|8192|16384>` (the caller re-applies the menu and restarts the acquisition).
    pub fn set_depth(&mut self, samples: u16) {
        self.depth = match samples { 8192 => Some(Depth::S8K), 16384 => Some(Depth::S16K), _ => None };
    }

    /// Sets the FFT view config (every console FFT site of the fw).
    pub fn set_fft_view(&mut self, f: &fft::Fft) {
        if self.res.fft_view.map_or(true, |p| fft_view::restarts(&p, f)) {
            self.res.view_restart = true;
        }
        self.res.fft_view = Some(*f);
    }

    /// The Math option (chan_math::MATH_OPTIONS index, 0 = lane 1 shows CH2) and the menu probe factors of
    /// CH1 / CH2; the runs draw it over their setup (both channels on).
    /// `measure_math` = Measure Source Math (the runs measure the Math stream, take::Config::measure_math,
    /// with an op set).
    pub fn set_math(&mut self, op: u8, probe: [u16; 2], measure_math: bool) {
        self.res.math = MathChoice { op, probe, measure: measure_math };
    }

    /// The generator tone the next runs' measure reads bin (uHz; None = off; tone.rs, meas_stream::Levels::with_tone).
    pub fn set_tone(&mut self, f_uhz: Option<u64>) {
        self.tone_uhz = f_uhz.unwrap_or(0);
    }

    /// The HOR page 2 Hold option (hold::HOLD_OPTIONS index); a change resets the held state.
    pub fn set_hold(&mut self, mode: u8) {
        self.bufs.hold.set_mode(HoldMode::of(mode));
    }

    /// Acquisition ETS (hold_ets.rs): on = the display lanes feed / draw from the Hold buffer's bins (after
    /// `set_hold`: ETS keeps Hold at Normal).
    pub fn set_ets(&mut self, on: bool) {
        self.bufs.hold.set_ets(on);
    }

    /// Trend takes or leaves span lane 1 (a switch resets lane 1's half of the hold buffer).
    pub fn set_trend(&mut self, on: bool) {
        self.bufs.hold.set_trend_owner(on);
    }

    /// The Acquisition ETS state (the HOR cell's tag, `ETS?`).
    pub fn ets_state(&self) -> crate::hold::EtsState {
        self.bufs.hold.ets_state()
    }

    /// The hold state (the lane-1 Trend ring).
    pub fn hold(&mut self) -> &mut Hold {
        &mut self.bufs.hold
    }

    /// The FFT view config, every field; None = not set since boot.
    pub fn fft_view_cfg(&self) -> Option<fft::Fft> {
        self.res.fft_view
    }

    /// `LOOP SUMS?`: (read, consumer) cycles of the Measure pops; `clear` resets them (LOOP CLEAR).
    pub fn meas_split_cycles(&mut self, clear: bool) -> (u64, u64) {
        let r = (self.res.meas_rd_cyc, self.res.meas_cons_cyc);
        if clear {
            (self.res.meas_rd_cyc, self.res.meas_cons_cyc) = (0, 0);
        }
        r
    }

    /// `LOOP READY?`: the READY waits (first take, re-windows) in cycles; `clear` resets them (LOOP CLEAR).
    pub fn ready_cycles(&mut self, clear: bool) -> [ReadyKind; 2] {
        let r = [self.res.ready.first, self.res.ready.rewin];
        if clear {
            (self.res.ready.first, self.res.ready.rewin) = (ReadyStats::new().first, ReadyStats::new().rewin);
        }
        r
    }

    /// `arena` = the fw's arena static: the Shadow is its only user (the REF words borrow it through `ref_arena`).
    /// `bufs` = the fw's ShadowBufs static, likewise only the Shadow's.
    pub fn new(arena: &'a mut Arena, bufs: &'a mut ShadowBufs, readout: &'a crate::readout::ReadOut, cycles: fn() -> u32) -> Self {
        Shadow { run: None, since_ms: 0, outcome: Outcome::Idle, depth: None, tone_uhz: 0, res: Results::new(), arena, bufs, readout, cycles }
    }

    /// Once per main-loop pass after the run steps and before the loop's next `start`: a
    /// finished frame goes to the compositor's span port (fpgamap::spans::FrameUpload::pass), both lanes EMPTY in XY
    /// mode (the xy plane draws instead; an off channel's lane is EMPTY already). While a swap is pending the
    /// frame stays owed: dropped only when a newer run starts first; otherwise retried each pass (no wait, `start` not
    /// delayed). when the acquisition setup is gone (`has_setup` false after true) an owed frame is dropped and
    /// one clear upload (both lanes EMPTY) follows, retried each pass while a swap is pending; a new acquisition
    /// cancels it (its runs upload their own frames).
    /// Not inlined, slow flash: keeps the code out of the main loop (fast-flash margin, R5); the 602-write loop itself
    /// (fpgamap) is fast.
    #[inline(never)]
    pub fn upload_spans<B: Bus>(&mut self, mut bus: B, has_setup: bool) -> crate::spans::PassResult {
        self.bufs.frame.pass(&mut bus, has_setup)
    }

    /// A finished trace frame not uploaded yet (SHADOW LOOP? 'owed').
    pub fn spans_owed(&self) -> bool {
        self.bufs.frame.owed()
    }

    /// Trace frames dropped since the last call: an owed frame replaced by the run's `finished` frame before its upload, or dropped
    /// without an acquisition setup (SHADOW LOOP? 'drop'). A Math lane-2 read waits for the owed frame, it drops none.
    pub fn take_span_drops(&mut self) -> u32 {
        self.bufs.frame.take_dropped()
    }

    pub fn active(&self) -> bool {
        self.run.is_some()
    }

    /// B3: the finished run's (display window, record generation) while it belongs to the shown record (same
    /// setup, same record generation); None = no finished run of this record (SHADOW? says why).
    pub fn current(&self, setup: Option<&Setup>, rec: RecordView) -> Option<(Window, u32)> {
        match self.outcome {
            Outcome::Spans { setup: s, win, gen } if setup == Some(&s) && gen == rec.gen => Some((win, gen)),
            _ => None,
        }
    }

    /// The ended run's result still belongs to the shown record: its spans are `current`, or it failed / waited
    /// (no record generation kept) while the record stays held (`held`, read only then). False while a run is in flight
    /// or none ended. The fw shadow loop keeps a console SHADOW run's result while this holds (app shadow_loop
    /// LoopRunner::console).
    pub fn result_current(&self, setup: Option<&Setup>, rec: RecordView, held: impl FnOnce() -> bool) -> bool {
        match self.outcome {
            Outcome::Spans { .. } => self.current(setup, rec).is_some(),
            Outcome::Failed(_) | Outcome::Waiting => !self.active() && held(),
            Outcome::Idle | Outcome::Running => false,
        }
    }

    /// The own spans of the finished run.
    pub fn spans(&self) -> &[[Span; SPAN_COLS]; 2] {
        self.bufs.frame.cur()
    }

    /// Span lane 2 as last written to the span port (FRAME? S 3 lines); None without caps span3.
    pub fn shown_lane2(&self) -> Option<&[Span; SPAN_COLS]> {
        self.bufs.frame.shown_lane2()
    }

    /// The loaded image has caps span3 (fw image load): Math and Trend draw on span lane 2, CH2 stays on
    /// lane 1 (spans::FrameUpload::set_span3); off = the one lane-1 owner of.
    pub fn set_span3(&mut self, on: bool) {
        self.bufs.frame.set_span3(on);
    }

    /// FRAME? end line `lanes` flag: the shown S lines (lanes 0..2) are the whole last uploaded frame.
    pub fn shown_all_valid(&self) -> bool {
        self.bufs.frame.shown_valid() && self.bufs.frame.shown_lane2_valid()
    }

    /// The last trace frame written to the span port (FRAME? S lines).
    pub fn shown_spans(&self) -> &[[Span; SPAN_COLS]; 2] {
        self.bufs.frame.shown()
    }

    /// The SHADOW? compare of record `gen`: (the own spans, the extents buffer it fills, the arena as REF words as
    /// `ref_arena`). The extents and the words share the arena (`ref_and_seen`): while it is free both are
    /// lent and the extents are marked as that generation's (`start` invalidates them); while it is owned neither
    /// (None, Err naming the owner) and no extents are kept (SHADOWC? answers '-'). The fourth value is the shown span
    /// lane 2 for the composed count (`TraceCompare::with_lane2`): Some only when the image has span3 and the whole
    /// last upload is held (`shown_lane2_valid`), else None.
    #[inline(never)] // FS2-D1: stays its own cold symbol (memory.x cold block) at opt-level z
    #[cfg_attr(target_os = "none", optimize(size))] // FB2-D3: slow zone = cold, size
    pub fn compare_bufs(&mut self, gen: u32) -> (&SeenSpans, Option<&mut SeenSpans>, Result<&mut RefWords, &'static str>, Option<&[Span; SPAN_COLS]>) {
        let owner = self.res.arena_owner(self.active());
        self.res.seen_gen = owner.ref_borrow().ok().map(|()| gen);
        let (seen, words) = match ref_and_seen(&mut *self.arena, owner) {
            Ok((words, seen)) => (Some(seen), Ok(words)),
            Err(e) => (None, Err(e)),
        };
        let lane2 = self.bufs.frame.shown_lane2().filter(|_| self.bufs.frame.shown_lane2_valid());
        (self.bufs.frame.cur(), seen, words, lane2)
    }

    /// The extents of the last compare when it belongs to record `gen` and the arena is still free (its owners begin
    /// at a `start`, which drops them; the free check guards the arena bytes all the same).
    pub fn seen(&self, gen: u32) -> Option<&SeenSpans> {
        let free = self.res.arena_owner(self.active()).ref_borrow().is_ok();
        (free && self.res.seen_gen == Some(gen)).then(|| arena_seen(&*self.arena))
    }

    /// Measure results of the last finished run (main loop only).
    pub fn meas(&self, ch: usize) -> MeasShadow {
        self.res.meas_out[ch & 1]
    }

    /// The measure results of the newest finished run while it belongs to the shown record (same acquisition setup,
    /// record generation unchanged); None = no such run (main loop only).
    #[inline(never)] // own frame: pass_measure_update stays <= 1 KB (fpgamap opt-level 3 inlined it, 1148 B)
    pub fn latest_meas(&self, setup: Option<&Setup>, rec: RecordView) -> Option<LatestMeas> {
        let l = self.res.latest_meas?;
        (setup == Some(&l.setup) && l.gen == rec.gen).then_some(l)
    }

    /// The Math stream's measure result of the newest finished run (take::MATH_LANE, slot of lane 0) while it
    /// belongs to the shown record; None = no such run (the run measured the channels, or none finished).
    pub fn latest_math(&self, setup: Option<&Setup>, rec: RecordView) -> Option<&MeasShadow> {
        let l = self.res.latest_meas.as_ref()?;
        (setup == Some(&l.setup) && l.gen == rec.gen && l.ch[0].math).then_some(&l.ch[0])
    }

    /// The FFT summary of the newest finished FFT run while it belongs to the shown record (same acquisition setup,
    /// record generation unchanged), the view as drawn now (`fft_view::drawn_cfg`); None = no such run. Valid while a
    /// later loop run is Running (`SHADOWF?` without a page; main loop only).
    #[inline(never)]
    pub fn latest_fft(&self, setup: Option<&Setup>, rec: RecordView) -> Option<LatestFft> {
        self.latest_meas(setup, rec)?;
        let mut l = self.bufs.latest_fft?;
        l.view = l.view.map(|(c, m)| (fft_view::drawn_cfg(&c, self.res.fft_view.as_ref()), m));
        Some(l)
    }

    /// The peak of the last finished FFT run (as `fft`, without the Spectrum copy): (Run::peak_dbfs = (bin, dBFS code),
    /// the run has a view); the FFT label input (ui::fft_label::shown_peak, fw-block review 2026-12-12).
    #[inline(never)]
    pub fn fft_peak(&self) -> Option<((u16, i16), bool)> {
        let f = self.res.fft.as_ref()?;
        (f.done && !f.raw).then(|| (f.run.peak_dbfs(), f.view.is_some()))
    }

    /// The two FFT view traces (the peak table builds from the drawn one, scope_core::fft_peaks).
    pub fn fft_traces(&self) -> &[Trace; 2] {
        &self.bufs.view_trace
    }

    /// The peak (bin, dBFS code) of each CH1+CH2 view trace (None = no run of that trace since its restart); the
    /// per-spectrum peak read-out (ui::fft_label::FftLabel::with_lanes, `FFT?`).
    #[inline(never)]
    pub fn fft_lane_peaks(&self) -> [Option<(u16, i16)>; 2] {
        [self.bufs.view_trace[0].peak(), self.bufs.view_trace[1].peak()]
    }

    /// `use_it` on the FFT shadow of the last finished run (main loop only); None = no FFT asked or the run did not
    /// finish. Own frame: the FftShadow (640 B) stays here, the caller gets a borrow.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // FB2-D3: slow zone = cold, size
    pub fn fft_with<R>(&self, use_it: impl FnOnce(Option<&FftShadow>) -> R) -> R {
        use_it(self.fft().as_ref())
    }

    /// FFT shadow of the last finished run (main loop only); None = no FFT asked or the run did not finish.
    fn fft(&self) -> Option<FftShadow> {
        let f = self.res.fft.as_ref()?;
        (f.done && !f.raw).then(|| FftShadow { gen: f.gen, kept: f.kept, take: f.take, window: f.window, spectrum: f.run.spectrum(), view: f.view.map(|c| (fft_view::drawn_cfg(&c, self.res.fft_view.as_ref()), f.view_marker)) })
    }

    /// FFT input codes 128p..128p+127 of the last finished RAW run (8K: arena point n/2, part n%2 = code n, p < 64; 16K:
    /// arena byte n, p < 128; `raw_store`); None = no finished RAW run (main loop only).
    #[inline(never)] // cold, as raw_store
    pub fn raw_page(&self, p: usize) -> Option<[i8; 128]> {
        if self.res.arena_owner(self.active()) != take::Owner::RawFft {
            return None;
        }
        // the RAW result owns the arena until the next `start` (checked above)
        let f = self.res.fft.as_ref()?;
        if !(f.done && p < f.take.size.n() as usize / 128) {
            return None;
        }
        let arena = &*self.arena;
        Some(core::array::from_fn(|i| {
            let n = p * 128 + i;
            match f.take.size {
                FftSize::K8 => arena[n / 2][n % 2] as i8,
                FftSize::K16 => (arena[n / 4][n / 2 % 2] >> (8 * (n % 2))) as i8,
            }
        }))
    }
    /// 8.x-REF the arena as the 4 REF slots x 300 words (fw ref_io::ref_words_into_arena, 2400 of 16384 B), for a
    /// SHADOW? compare. Only while the arena is free (take::arena_owner); a non-RAW finished FFT keeps its spectrum in
    /// its Run, not the arena. The borrow holds `self`: no run starts while it lives (the next run overwrites the words;
    /// no REF copy kept).
    pub fn ref_arena(&mut self) -> Result<&mut RefWords, &'static str> {
        let owner = self.res.arena_owner(self.active());
        ref_words(&mut *self.arena, owner)
    }

    /// Starts a run on the held record of `setup`; `held` = acquire::held; `fft` = the FFT shadow's source + window +
    /// RAW (no compute steps, see `raw_page`).
    /// `may_keep` (FFT pacing, loop runs paced by take::FftPacer): the run skips the `fft` take and keeps the last
    /// result when that is finished, non-RAW, of the same acquisition setup, FFT take + window, and no FFT view
    /// change restarted the trace since (equality by construction); otherwise the run
    /// carries the take. Ok(true) = this run carries the FFT take.
    /// `defer` (loop runs, deferred FFT compute): an 8K take while the last result is keepable is deferred (FFT_NEXT, the
    /// last result stays shown); while one is pending, runs of its config keep the last result and carry no take.
    /// `decode`: the run's decode read (take::Config::decode; the fw loop's runs), dropped when the run
    /// carries the FFT take.
    #[allow(clippy::too_many_arguments)]
    #[cfg_attr(target_os = "none", optimize(size))] // flash-600: cold config math, never per sample
    pub fn start<B: Bus>(&mut self, mut bus: B, setup: Option<&Setup>, held: bool, ms: u32, fft: Option<(FftTake, fft::Window, bool)>,
                 may_keep: bool, defer: bool, rec: RecordView, who: crate::readout::Holder, decode: Option<take::DecodeTake>)
                 -> Result<bool, &'static str> {
        self.abort(&mut bus, setup);
        // the claim of the run (the table: console start / loop run); a refusing holder = busy
        let Some(claim) = self.readout.claim(who) else { return Err("read-out busy") };
        // B3: nothing of an earlier run survives a start, failed or not (exception: the kept FFT result above)
        self.outcome = Outcome::Idle;
        // the own spans are cleared (a frame still owed stays owed in the other buffer: ping-pong)
        self.bufs.frame.start();
        // A running roll record has no FFT (start::fft_allowed): the FFT slot stays empty below
        let fft = fft.filter(|_| setup.is_some_and(|s| crate::start::fft_allowed(s, &rec)));
        let (deferred, overlap);
        self.res.fft_wait = None;
        self.res.seen_gen = None;
        // in place (no array temporaries: the main-loop frame guard, swd_app_flash 1024 B per frame)
        for (m, o) in self.bufs.meas.iter_mut().zip(self.res.meas_out.iter_mut()) {
            *m = MeasState::Idle;
            *o = MeasShadow::default();
        }
        {
            let res = &mut self.res;
            let (last, next) = (&mut res.fft, &mut res.fft_next);
            let restarted = res.view_restart;
            let same = |f: &FftState| {
                !f.raw && Some(&f.setup) == setup && !restarted
                    && fft.is_some_and(|(take, window, raw)| !raw && take == f.take && window == f.window)
            };
            let keepable = last.as_ref().is_some_and(|f| f.done && same(f));
            let loaded_same = res.next_phase != NextPhase::Taking && next.as_ref().is_some_and(|d| same(d));
            let pace = fft_pace(keepable, loaded_same, defer, may_keep);
            if !pace.keep_next {
                *next = None;
            }
            deferred = pace.defer_now;
            // compute overlap: the pending FFT keeps FFT_NEXT and the arena; this run's take waits (FftWait)
            overlap = pace.keep_next && pace.defer_now;
            match last.as_mut().filter(|_| pace.keep_last) {
                Some(f) => f.kept = true,
                None => *last = None,
            }
            // FFT16-RATE diag: with the view off, the restart has done its work here (the kept / pending results of
            // before the change are dropped above) and no trace consumes it (`update_view_trace` runs only for a
            // result with a view): left set, every later run was unkeepable (no pacing keep, no deferred take). The
            // traces still restart when the view comes back (`set_fft_view`: `on` is a `fft_view::restarts` key).
            if !res.fft_view.is_some_and(|c| c.on) {
                res.view_restart = false;
            }
        }
        let kept = self.res.fft.is_some();
        // An FFT of the Math stream needs a Math op (none: no FFT take this run)
        let fft = fft.filter(|f| (deferred || !kept) && (f.0.source != take::FftSource::Math || self.res.math.op != 0));
        let carries_fft = fft.is_some();
        // a deferred run without the take (Math source without an op) has no FFT of its own: FFT_NEXT is not its
        let (deferred, overlap) = (deferred && carries_fft, overlap && carries_fft);
        // A run carrying the FFT take carries no decode read (the decode waits for a run without it)
        let decode = decode.filter(|_| !carries_fft);
        // the arena's owner at the start (a dropped RAW result is gone): not free = no kept codes (take::Config).
        // A deferred carrier is never busy: its FFT pops (and the replay of their codes) own the arena, over a
        // pending compute only once that is done (FftWait).
        let arena_busy = !deferred && self.res.arena_owner(self.active()) != take::Owner::Free;
        let Some(s) = setup else { return Err("no acquisition") };
        if !held {
            return Err("record not held (STOP or a finished Single first)");
        }
        let acq = s.acq();
        // B2: the window the fw wrote for this setup (start.rs / acquire::pan), panned records included
        let win = crate::start::display_window(s, &rec);
        let measure_math = self.res.math.measure && self.res.math.op != 0;
        // FFT-run measure thinning (FFT16-RATE D9: 8K too) (FFT16-RATE D4): the ages of the published values (Plan ignores them without an FFT take)
        let meas_age = Some(self.res.meas_age(s, measure_math, ms));
        let cfg = take::Config { display: win, depth: acq.depth.samples(), ch_on: acq.ch_on, measure: true,
                                measure_math, fft: fft.map(|f| f.0), defer_compute: deferred, arena_busy, decode, meas_age };
        let mut plan = Plan::new(cfg).map_err(|e| match e {
            take::Error::DepthBelowFft => "record shorter than the FFT",
            take::Error::FftSourceOff => "FFT source channel off",
        })?;
        // the trigger lane's display read first: it finds the sub-sample crossing the other lane is drawn with (trig_align)
        plan.set_display_first(s.trig_source & 1);
        // Math LPF: the display take reads the filter's window (chan_math::display_read; spans::display_math draws it)
        if let Some(m) = crate::chan_math::of_setup(self.res.math.op, s, self.res.math.probe).filter(|_| s.ch[0].on && s.ch[1].on) {
            plan.set_display_read(crate::chan_math::display_read(&m, &win, &acq).0);
        }
        // no run holds the arena (abort above); a kept result (fft None) stays
        {
            if let Some((take, window, raw)) = fft {
                // FFT view (../docs/30-take-plan §6): the view of this record when it is on with the same source / window and an N the take holds (K8: N <= 8192, the fold merges bins)
                let view = self.res.fft_view
                    .filter(|c| !raw && c.on && c.source.draws(take.source) && c.window == window && take::fft_take_size(c.points()) == take.size);
                if overlap {
                    self.res.fft_wait = Some(FftWait { take, window, view });
                } else if deferred {
                    fft_state::install_state(&mut self.res.fft_next, take, window, view, raw, s, rec.gen);
                    self.res.next_phase = NextPhase::Taking;
                } else {
                    fft_state::install_state(&mut self.res.fft, take, window, view, raw, s, rec.gen);
                }
            }
        }
        self.run = Some(Run { plan, setup: *s, win, gen: rec.gen, deferred, claim, part: None, align_skip: None, disp: None });
        self.since_ms = ms;
        self.outcome = Outcome::Running;
        Ok(carries_fft)
    }

    /// Releases / restores (same setup only, B2/B5) at once: a new start, a host read-out (preempts: B4 Failed).
    pub fn abort<B: Bus>(&mut self, mut bus: B, setup: Option<&Setup>) {
        if self.outcome == Outcome::Running {
            self.outcome = Outcome::Failed("preempted");
        }
        // its pops are incomplete (a run is dropped at Done): the deferred FFT has no full record. A take still
        // waiting (FftWait) has popped nothing: FFT_NEXT is the pending FFT of the run before, which stays
        if self.run.as_ref().is_some_and(|r| r.deferred) && self.res.fft_wait.take().is_none() {
            self.res.fft_next = None;
        }
        while let Some(run) = self.run.as_mut() {
            run.plan.abort();
            let restore = run.restore_ok(setup);
            let bus = &mut bus;
            match run.plan.current() {
                step @ (Step::Release | Step::Restore(_)) => take::write_step(step, bus, restore, &mut run.claim),
                _ => {
                    self.run = None;
                    continue;
                }
            }
            run.plan.done();
        }
    }
}

#[cfg(test)]
#[path = "../shadow_tests.rs"]
mod tests;
