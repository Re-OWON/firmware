//! The shadow step machine (`Shadow::poll`, `step_tag`) and its FIFO pops: bursts, the Math stream, decode pairs,
//! the measure states and the run means.

use super::*;

/// meas-alias-v3 the running means of the record a run takes, into MEAS_OUT (measure::Update::run_mean). Read at
/// the run's first take: a running acquisition's take freezes the newest record, whose 33.5 ms mean window
/// (measure::RUN_MEAN_PS) ends about now. A held record keeps the means of its first take for every later run of the
/// same record generation (JUDGEMENT: that take follows the STOP press or the Single's end within a main-loop pass or
/// two; the input mean of the held record is assumed unchanged in that time).
/// Cold (once per run): own section, out of the fast-flash hot patterns (fw/memory.x; `poll` inlines into main).
#[inline(never)]
pub(super) fn capture_run_means<B: Bus>(bus: &mut B, setup: &Setup, rec: RecordView, res: &mut Results) {
    let gen = rec.gen;
    let (out, held_means) = (&mut res.meas_out, &mut res.held_run_means);
    if out[0].run_mean.is_some() || out[1].run_mean.is_some() {
        return; // a later take of the same run (read 1)
    }
    let held = crate::start::held(&rec, setup, bus.read_row(regs::STATUS));
    let means = match *held_means {
        Some((g, m)) if held && g == gen => m,
        _ => [regs::TRIG_MEAN_CH1, regs::TRIG_MEAN_CH2].map(|r| (bus.read_row(r) as i16 >> 8) as i8),   // 8.8 fixed point: the integer part (floor)
    };
    if held {
        *held_means = Some((gen, means));
    }
    for (o, m) in out.iter_mut().zip(means) {
        o.run_mean = Some(m);
    }
}

/// One-read measure: the kept read-0 codes of `lane` = arena half `lane` (MEASURE_MAX_POPS bytes); None unless the
/// run owns the arena and its plan keeps codes there (take::Plan::codes_in_arena).
/// `owner` = Results::arena_owner(true).
/// The slice borrows `arena` (main loop only, inside a run: `poll`).
pub(super) fn kept_codes<'r>(arena: &'r mut Arena, plan: &Plan, lane: Lane, owner: take::Owner) -> Option<&'r mut [u8]> {
    const N: usize = take::MEASURE_MAX_POPS as usize;
    const { assert!(2 * N <= take::ARENA_BYTES) };
    if owner != take::Owner::Run || !plan.codes_in_arena() {
        return None;
    }
    // SAFETY: a byte view of the borrowed arena (u8 has no alignment or validity needs): half `lane` of it, N bytes
    // (2 N <= ARENA_BYTES, asserted above), for as long as `arena` is borrowed; the run owns the arena (checked above).
    unsafe {
        let base = arena.as_mut_ptr() as *mut u8;
        Some(core::slice::from_raw_parts_mut(base.add(lane.slot() * (take::ARENA_BYTES / 2)), N))
    }
}

/// Timing of read 1 starts from the read-0 levels (none = flat record: no timing); a PEAK record (`setup`'s
/// Acq::peak_active) is timed by its pair mids (Timing::with_pairs).
// Cold (once per measure read): own section, out of the fast-flash hot patterns (see fw/memory.x).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub(super) fn timing_state(out: &MeasShadow, setup: &Setup) -> MeasState {
    match out.levels.as_ref().and_then(Levels2::of) {
        Some(l2) => MeasState::Timing(Timing::with_pairs(l2, setup.acq().peak_active())),
        None => MeasState::Idle,
    }
}

/// The tone bin of a channel lane's measure read 0 of `total` pops (None: no tone, the Math lane, a peak-detect
/// record of min / max pairs, too few periods; tone::Cfg::of).
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
fn tone_cfg(f_uhz: u64, lane: Lane, setup: &Setup, total: u32) -> Option<crate::tone::Cfg> {
    let acq = setup.acq();
    if lane == Lane::Math || acq.peak_active() {
        return None;
    }
    crate::tone::Cfg::of(f_uhz, acq.rate_milli_sps(), total)
}

/// End of a lane's read: its result into the lane's MeasShadow.
pub(super) fn finish_state(state: &mut MeasState, out: &mut MeasShadow) {
    match core::mem::replace(state, MeasState::Idle) {
        MeasState::Levels(l) => out.levels = l.finish(),
        MeasState::Timing(t) => out.timing = Some(t.finish()),
        MeasState::Idle => {}
    }
}

/// Pops staged per meas_stream::add call (chunk-invariant, meas_stream test chunk_invariant).
pub const STAGE: usize = 64;
/// Pops per DMA piece (two on the stack = 512 B; toolchain/flash/stack_frames limit 1 KB per
/// frame).
pub(super) const DMA_STAGE: usize = 128;

/// Pops `count` elements of `fifo` in DMA_STAGE pieces, the burst (fw: DMA) filling
/// the next piece while `consume(offset, piece)` runs on the current one (FIFO order kept: one transfer at a time, each
/// started after the previous one ended). The burst is idle at every return (fw: the display push and the debug reads
/// find the DMA free; Dma::wait disables the channel on an error too). Ok = cycles spent waiting for the burst.
#[cfg_attr(target_os = "none", optimize(speed))] // hot per-sample path, instantiated in fw (fw crate at "z")
pub(super) fn pop_burst<T: Burst>(io: &mut T, cycles: fn() -> u32, fifo: regs::Fifo, count: usize, mut consume: impl FnMut(usize, &[u16])) -> Result<u32, T::Error> {
    let mut bufs = [[0u16; DMA_STAGE]; 2];
    let mut wait = 0u32;
    if count == 0 {
        return Ok(0);
    }
    // the first piece lands before anything is consumed
    let t0 = cycles();
    io.read_while(fifo, &mut bufs[0][..count.min(DMA_STAGE)], || ())?;
    wait = wait.wrapping_add(cycles().wrapping_sub(t0));
    let (mut at, mut cur) = (0, 0);
    while at < count {
        let n = (count - at).min(DMA_STAGE);
        let (x, y) = bufs.split_at_mut(1);
        let (now, next) = if cur == 0 { (&x[0], &mut y[0]) } else { (&y[0], &mut x[0]) };
        if at + n < count {
            // the next piece is read while the current one is consumed; the wait is what is left after that
            let mut consumed = 0;
            io.read_while(fifo, &mut next[..(count - at - n).min(DMA_STAGE)], || {
                consume(at, &now[..n]);
                consumed = cycles();
            })?;
            wait = wait.wrapping_add(cycles().wrapping_sub(consumed));
        } else {
            consume(at, &now[..n]);
        }
        (at, cur) = (at + n, cur ^ 1);
    }
    Ok(wait)
}

/// Takes the pieces of `pop_lanes`: `piece(offset, [CH1, CH2])`. Every closure of that form is one. The reads share one
/// body of `pop_lanes` and call the taker through its table, once per piece and never per point (an own trait and not
/// `dyn FnMut`: that table holds a second body of each closure, fast flash).
trait LanesTake {
    fn piece(&mut self, off: usize, lanes: [&mut [u16]; 2]);
    /// The FIFO words of a `Layout::Ch1Words` read, one per point (<= DMA_STAGE).
    fn words(&mut self, _off: usize, _words: &[u16]) {}
}

impl<F: FnMut(usize, [&mut [u16]; 2])> LanesTake for F {
    #[inline(always)]
    fn piece(&mut self, off: usize, lanes: [&mut [u16]; 2]) {
        self(off, lanes)
    }
}

/// Takes the pieces of `pop_each`: `piece(lane, offset, points)` (a trait for the same reason as `LanesTake`).
trait LaneTake {
    fn piece(&mut self, lane: Lane, off: usize, points: &[u16]);
}

impl<F: FnMut(Lane, usize, &[u16])> LaneTake for F {
    #[inline(always)]
    fn piece(&mut self, lane: Lane, off: usize, points: &[u16]) {
        self(lane, off, points)
    }
}

/// How `pop_lanes` hands on the FIFO words.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    /// One point of both channels per word, split into the two places.
    Dual,
    /// Two points of the one channel per word, both places get them.
    Single,
    /// The words of a DUAL record as they are, for a taker of CH1 only: every taker of points reads the low byte
    /// (meas_stream::code) and that is the CH1 code. No split and pieces of DMA_STAGE: the 16K FFT pops 32768 words a run.
    Ch1Words,
}

/// The points of the FIFO words `words`: a word is one point of both channels (CH1 low byte, CH2 high byte), or in a
/// SINGLE record (`single`) two points of the one channel, which both places get.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(speed))] // hot per-sample path
fn split_words(single: bool, words: &[u16], [a, b]: &mut [[u16; STAGE]; 2]) {
    if single {
        for ((a, b), &w) in a.chunks_exact_mut(2).zip(b.chunks_exact_mut(2)).zip(words) {
            (a[0], a[1]) = (w & 0xFF, w >> 8);
            (b[0], b[1]) = (w & 0xFF, w >> 8);
        }
    } else {
        // two words per step: one 32-bit load, two 32-bit stores
        let mut pairs = words.chunks_exact(2);
        for ((a, b), w) in a.as_chunks_mut::<2>().0.iter_mut().zip(b.as_chunks_mut::<2>().0).zip(&mut pairs) {
            let w = w[0] as u32 | (w[1] as u32) << 16;
            // SAFETY: `a` and `b` are arrays of two u16 = 4 bytes each, the write needs no alignment; the low half of
            // the value is the first element (little endian, host and M4). As two u16 stores the CH2 half stays split.
            unsafe {
                a.as_mut_ptr().cast::<u32>().write_unaligned(w & 0x00FF_00FF);
                b.as_mut_ptr().cast::<u32>().write_unaligned(w >> 8 & 0x00FF_00FF);
            }
        }
        if let [w] = *pairs.remainder() {
            let k = words.len() - 1;
            (a[k], b[k]) = (w & 0xFF, w >> 8);
        }
    }
}

/// The one read loop of the shadow run: pops `count` points per lane and hands them on in pieces of <= STAGE points,
/// `take.piece(offset, [CH1, CH2])`, one code per u16 (low byte); in a SINGLE record both places hold the points of the
/// one channel (window::pop_points: the same word layout, read one by one). `Layout::Ch1Words`: the DMA pieces
/// themselves go to `take.words`. Ok = cycles spent waiting for
/// the burst. Frame: 512 B (pop_burst) + 256 B.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(speed))] // hot per-sample path, instantiated in fw (fw crate at "z")
fn pop_lanes<T: Burst>(io: &mut T, cycles: fn() -> u32, layout: Layout, count: usize, take: &mut dyn LanesTake) -> Result<u32, T::Error> {
    let single = layout == Layout::Single;
    let per_word = 1 + usize::from(single);
    let mut lanes = [[0u16; STAGE]; 2];
    pop_burst(io, cycles, regs::RECORD_FIFO, count.div_ceil(per_word), |off, words| {
        if layout == Layout::Ch1Words {
            return take.words(off, words);
        }
        for (i, piece) in words.chunks(STAGE >> u32::from(single)).enumerate() {
            let at = off * per_word + i * STAGE;
            split_words(single, piece, &mut lanes);
            // an odd `count` of a SINGLE record drops the high byte of the last word
            let n = (piece.len() * per_word).min(count - at).min(STAGE);
            let [a, b] = &mut lanes;
            take.piece(at, [&mut a[..n], &mut b[..n]]);
        }
    })
}

/// Pops `count` points of the plan lanes `lanes` in one pass: `consume(lane, offset, points)` per piece and lane. A
/// channel gets its own points, `Lane::Math` the i8 math codes of both (chan_math::PairStream; `math` None = the
/// caller's error, checked before).
#[inline(always)]
pub(super) fn pop_each<T: Burst>(io: &mut T, cycles: fn() -> u32, single: bool, lanes: [Option<Lane>; 2], math: Option<crate::chan_math::Math>, count: usize,
                                 mut consume: impl FnMut(Lane, usize, &[u16])) -> Result<u32, T::Error> {
    pop_each_to(io, cycles, single, lanes, math, count, &mut consume)
}

/// The one body of `pop_each`.
#[inline(never)]
fn pop_each_to<T: Burst>(io: &mut T, cycles: fn() -> u32, single: bool, lanes: [Option<Lane>; 2], math: Option<crate::chan_math::Math>, count: usize,
                         take: &mut dyn LaneTake) -> Result<u32, T::Error> {
    use crate::chan_math::{PairStream, STAGE_POPS};
    const { assert!(STAGE <= STAGE_POPS) };
    let ps = math.filter(|_| lanes[0] == Some(Lane::Math)).map(|m| PairStream::new(m, false));
    let layout = match lanes {
        _ if single => Layout::Single,
        [Some(Lane::Ch1), None] => Layout::Ch1Words,
        _ => Layout::Dual,
    };
    pop_lanes(io, cycles, layout, count, &mut EachTake { ps, lanes, take })
}

/// The taker of `pop_each_to`: each piece to the lanes that are read.
struct EachTake<'a> {
    ps: Option<crate::chan_math::PairStream>,
    lanes: [Option<Lane>; 2],
    take: &'a mut dyn LaneTake,
}

impl LanesTake for EachTake<'_> {
    fn piece(&mut self, at: usize, [a, b]: [&mut [u16]; 2]) {
        match self.ps.as_mut() {
            Some(ps) => {
                ps.lane_a(a);
                let n = ps.lane_b_pops(b);
                self.take.piece(Lane::Math, at, &b[..n]);
            }
            None => {
                for lane in self.lanes.into_iter().flatten() {
                    self.take.piece(lane, at, if lane == Lane::Ch2 { &*b } else { &*a });
                }
            }
        }
    }
    fn words(&mut self, at: usize, words: &[u16]) {
        self.take.piece(Lane::Ch1, at, words)
    }
}

/// Pops `count` points of both channels as sample pairs (CH1[k], CH2[k]); `consume(pairs)` per piece, in order.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(speed))] // hot per-sample path, instantiated in fw (fw crate at "z")
pub(super) fn pop_pairs<T: Burst>(io: &mut T, cycles: fn() -> u32, count: usize, mut consume: impl FnMut(&[[u16; 2]])) -> Result<u32, T::Error> {
    let mut pairs = [[0u16; 2]; STAGE];
    pop_lanes(io, cycles, Layout::Dual, count, &mut |_, [a, b]: [&mut [u16]; 2]| {
        for (p, (&a, &b)) in pairs.iter_mut().zip(a.iter().zip(b.iter())) {
            *p = [a, b];
        }
        consume(&pairs[..a.len()]);
    })
}

/// A failed run step: the plan aborts (its release step follows), the outcome names `why`; returns
/// `Shadow::poll`'s false (no step done).
pub(super) fn fail(plan: &mut Plan, outcome: &mut Outcome, why: &'static str) -> bool {
    plan.abort();
    *outcome = Outcome::Failed(why);
    false
}

/// Timing of a measure read (FIFO read 1 or the FFT-input-codes replay): `codes` as their low bytes `low(c)` (the u8
/// code), staged STAGE at a time. Timing runs on u8 codes only in fw (one Timing::add instance; fast flash).
#[cfg_attr(target_os = "none", optimize(speed))] // hot per-sample path, instantiated in fw (fw crate at "z")
pub(super) fn feed_timing<C: Copy>(t: &mut Timing, codes: &[C], low: impl Fn(C) -> u8) {
    let mut stage = [0u8; STAGE];
    for c in codes.chunks(STAGE) {
        for (d, &v) in stage.iter_mut().zip(c) {
            *d = low(v);
        }
        t.add(&stage[..c.len()]);
    }
}

/// LOOP? step tag of a Take step (`Shadow::step_tag`: CMD_TAKE / CMD_REWINDOW).
pub const TAKE_TAG: u8 = 2;
/// LOOP? step tag of Compute step 0; Compute step n is `COMPUTE_BASE_TAG + n`.
pub const COMPUTE_BASE_TAG: u8 = 10;
/// LOOP? step tag of a deferred FFT compute step (not a plan step; the fw pass sets it).
pub const DEFER_TAG: u8 = 18;
/// LOOP? step tag of the trace span upload after a finished shadow run (not a plan step).
pub const SPAN_UPLOAD_TAG: u8 = 19;
/// LOOP? / LOOP STEPS step tag of a decode read's Pop step (take::Purpose::Decode).
pub const DECODE_TAG: u8 = 20;

/// Where `Shadow::poll` puts the samples of the run's decode read (take::Config::decode): the fw's
/// decode job; `()` = no decode (a run without a decode read never calls it).
pub trait DecodeSink {
    /// The decode read's first Pop step: `take` = the run's take::Config::decode, `ms` = the pass's time, `skip` = as
    /// `end`'s (the decode job's held pre-roll drops the entries before the window).
    fn begin(&mut self, ms: u32, take: take::DecodeTake, skip: u32);
    /// One-lane samples, in order: the code is the low byte of each (meas_stream::code), the high byte is not zero for CH1 of
    /// a DUAL record (`Layout::Ch1Words`).
    fn pops(&mut self, pops: &[u16]);
    /// Two-lane sample pairs (lane A, lane B), in order.
    fn pairs(&mut self, pairs: &[[u16; 2]]);
    /// The decode read's last Pop step ended (all `len` samples fed); `skip` = window samples before the read's first
    /// sample (take::Plan::decode_skip, final since the display take's READY).
    fn end(&mut self, ms: u32, skip: u32);
}

impl DecodeSink for () {
    fn begin(&mut self, _: u32, _: take::DecodeTake, _: u32) {}
    fn pops(&mut self, _: &[u16]) {}
    fn pairs(&mut self, _: &[[u16; 2]]) {}
    fn end(&mut self, _: u32, _: u32) {}
}

impl DecodeSink for crate::decode_job::DecodeJob {
    fn begin(&mut self, ms: u32, take: take::DecodeTake, skip: u32) {
        self.run_begin(ms, take, skip)
    }
    fn pops(&mut self, pops: &[u16]) {
        self.feed(pops)
    }
    fn pairs(&mut self, pairs: &[[u16; 2]]) {
        self.feed_pairs(pairs)
    }
    fn end(&mut self, ms: u32, skip: u32) {
        self.run_end(ms, skip)
    }
}

impl<'a> Shadow<'a> {
    /// One step per main-loop pass. A changed acquisition / record or the READY deadline aborts (release).
    /// Slowest-pass source (a LOOP? max of 39.7 ms was traced this way): the step the next `poll` runs, as a LOOP? tag: 0 idle, (1 unused), 2 Take,
    /// 3 WaitReady, 4 Pop (Display / Fft), 5 Release, (6 unused), 7 Done, 8 / 9 = Pop Measure read 0 (levels) / read 1
    /// (timing), COMPUTE_BASE_TAG + n = Compute step n; DEFER_TAG = a deferred FFT compute step (not a plan step);
    /// SPAN_UPLOAD_TAG = the trace span upload after a finished run (fpgamap::spans::FrameUpload::pass, not a plan step);
    /// DECODE_TAG = a Pop step of the decode read.
    pub fn step_tag(&self) -> u8 {
        match self.run.as_ref().map(|r| r.plan.current()) {
            None => 0,
            Some(Step::Take { .. }) => TAKE_TAG,
            Some(Step::WaitReady) => 3,
            // 9 = Timing work: FIFO read 1 or the one-read measure replay
            Some(Step::Pop { purpose: Purpose::Measure, read, .. }) => if read == 0 { 8 } else { 9 },
            Some(Step::Replay { .. }) => 9,
            Some(Step::Pop { purpose: Purpose::Decode, .. }) => DECODE_TAG,
            Some(Step::Pop { .. }) => 4,
            Some(Step::Release) => 5,
            Some(Step::Done) => 7,
            Some(Step::Compute { step, .. }) => COMPUTE_BASE_TAG.saturating_add(step),
        }
    }

    /// Runs the current plan step; true = it finished and the plan advanced (fw pass/shadow.rs runs further
    /// steps in the same pass within SHADOW_PASS_BUDGET_US); false = waiting (READY), aborted, ended or idle.
    #[inline(never)] // own frame; memory.x places it hot (`.text.*6Shadow4poll*`)
    /// `decode` = the sink of the run's decode read (the fw's decode job).
    #[cfg_attr(target_os = "none", optimize(speed))] // hot per-sample path, instantiated in fw (fw crate at "z")
    pub fn poll<T: Bus + Burst, D: DecodeSink>(&mut self, io: &mut T, setup: Option<&Setup>, ms: u32, rec: RecordView, decode: &mut D) -> bool {
        let cycles = self.cycles;
        let Some(run) = self.run.as_mut() else { return false };
        let same = run.same(setup, rec);
        if !same && !matches!(self.outcome, Outcome::Failed(_) | Outcome::Waiting) {
            run.plan.abort();
            self.outcome = Outcome::Failed(if setup == Some(&run.setup) { "record changed" } else { "acquisition changed" });
        }
        let Run { plan, setup: s, win, gen, deferred, claim, at, part, align_skip, disp } = run;
        // Lane 2 = the math of CH1 and CH2 (both lanes on; `set_math` runs only between runs in the fw): the
        // one display read gives both channels and the math (spans::display_math_piece). Not kept in Run:
        // AcqState size guard (fw pass/state.rs).
        let math = crate::chan_math::of_setup(self.res.math.op, s, self.res.math.probe).filter(|_| s.ch[0].on && s.ch[1].on);
        let bus = io;
        match plan.current() {
            step @ Step::Take { rewindow, purpose, .. } => {
                if purpose == Purpose::Display {
                    *align_skip = None; // a new display read: the trigger lane finds its crossing again
                    *disp = None;
                }
                take::write_step(step, bus, *at, claim);
                self.since_ms = ms;
                (self.res.ready.start, self.res.ready.start_rewin) = (cycles(), rewindow);
                capture_run_means(bus, s, rec, &mut self.res);
            }
            Step::WaitReady => {
                if !window::ready(bus) {
                    if ms.wrapping_sub(self.since_ms) >= s.acq().ready_deadline_ms() {
                        // Normal without a trigger event = waiting, not a failure (checked before the abort)
                        self.outcome = if plan.ready_timeout_waits(s.sweep) { Outcome::Waiting } else { Outcome::Failed("READY timeout") };
                        plan.abort();
                    }
                    return false;
                }
                self.res.ready.seen(cycles());
                self.since_ms = ms; // the wait for the owed frame below has the whole deadline from here
                // A roll record is valid only up to TAKE_LEN (valid from take ready); a non-roll
                // deep record cut by a stop request only in its written part (TAKE_LEN, TAKE_START, TAKE_REF). Read once per run, at the
                // display take's READY (the run's first; the later READYs re-window the same claim): the plan's
                // measure / FFT reads (take::Plan::set_roll_take_len / set_cut) and the display lanes follow it
                if part.is_none() {
                    let acq = s.acq();
                    let Step::Take { window: read, .. } = plan.first_take() else { return fail(plan, &mut self.outcome, "no take") };
                    // None: a record without a trigger, its window placed again from the end: READY once more
                    let Some(p) = take::placed_part(bus, &acq, acq.roll(s.sweep, s.xy), &read, at) else {
                        (self.res.ready.start, self.res.ready.start_rewin) = (cycles(), true);
                        return false;
                    };
                    p.set_plan(plan, &acq);
                    *part = Some(p);
                }
            }
            // one Pop for all shown lanes; a Math PASS / ZIP read goes in pieces (take::DISPLAY_CHUNK_POPS) that continue
            // the earlier ones (`disp`)
            Step::Pop { purpose: Purpose::Display, first, count, .. }
                if match math {
                    None => first == 0 && count == crate::window::take_window(win).win_len,
                    Some(m) => {
                        let len = crate::chan_math::display_read(&m, win, &s.acq()).0.win_len as u32;
                        count > 0 && first + count as u32 <= len && disp.map_or(0, |d| d.next() as u32) == first
                    }
                } =>
            {
                let r = Render::default();
                let acq = s.acq();
                // roll review running / held roll record = the written part only (TAKE_LEN), right-aligned;
                // a cut deep record = its written part (take::read_part, at the READY)
                let part = part.unwrap_or(take::Partial::Whole);
                // sub-sample trigger alignment (trig_align): the trigger lane finds the crossing (edge trigger), the
                // other lane is drawn with its skip
                let src = s.trig_source & 1;
                let edge = if s.ch[src as usize].on {
                    crate::trig_align::Edge::of(&s.trig(), self.res.meas_out[src as usize].run_mean)
                } else {
                    None
                };
                let mut align = crate::trig_align::Align { edge, lane: src, skip: *align_skip };
                let popped = match math {
                    // CH1, CH2 and the Math trace on lane 2 from one paired read
                    Some(m) => {
                        // Lane 2 is one buffer; while the last frame is owed the read waits (the pass's
                        // span upload sends it, the swap clears within one LCD frame), it is not dropped. A swap that
                        // never clears (STATUS [6] stays 1) ends the run at the READY deadline
                        let Some((out, lane2)) = self.bufs.frame.cur_with_lane2() else {
                            if ms.wrapping_sub(self.since_ms) >= s.acq().ready_deadline_ms() {
                                return fail(plan, &mut self.outcome, "span swap timeout");
                            }
                            return false;
                        };
                        crate::spans::display_math_piece(bus, out, (r.y[1], lane2), r.y[0], m, r.vectors, win, &acq, part,
                                                         (first as u16, count), Some(disp), &mut align)
                    }
                    None => {
                        // Acquisition ETS (hold_ets.rs): fed / drawn from the Hold buffer's bins; not
                        // Single, not segmented, not 64K, no XY (a Math read is the paired path above: real-time)
                        // the record's facts only with ETS on (`setup_key` hashes the
                        // whole Setup: a Sample read never pays it)
                        let ets = (self.bufs.hold.ets_state() != crate::hold::EtsState::Off).then(|| {
                            let run = crate::hold::EtsRun {
                                key: crate::hold::setup_key(s),
                                stopped: rec.stopped,
                                eligible: align.edge.is_some() && s.sweep != crate::acq::Sweep::Single && acq.segments() <= 1
                                    && acq.depth != crate::acq::Depth::K64 && !s.xy,
                                gain: ets_gain_of(s, &acq, at.single, rec.gain),
                            };
                            (&mut self.bufs.hold, run)
                        });
                        let out = self.bufs.frame.cur_mut();
                        crate::spans::display_lanes(bus, at.single, [s.ch[0].on, s.ch[1].on], out, [r.y[0], r.y[1]], r.vectors, win, &acq, part, count, &mut align, ets);
                        Ok(())
                    }
                };
                // The Math display read pops by bursts (spans::display_math)
                *align_skip = align.skip;
                if popped.is_err() {
                    return fail(plan, &mut self.outcome, "display DMA pop error");
                }
            }
            Step::Pop { purpose: Purpose::Measure | Purpose::Fft, lanes: [Some(Lane::Math), _], .. } if math.is_none() => {
                return fail(plan, &mut self.outcome, "Math lane without Math");
            }
            Step::Pop { purpose: Purpose::Measure, lanes, first, count, read } => {
                let total = plan.measure_pops();
                if first == 0 {
                    for lane in lanes.into_iter().flatten() {
                        let ch = lane.slot();
                        self.bufs.meas[ch] = if read == 0 {
                            MeasState::Levels(Levels::with_tone(tone_cfg(self.tone_uhz, lane, s, total)))
                        } else {
                            timing_state(&self.res.meas_out[ch], s)
                        };
                    }
                }
                // one-read measure: read 0 of a RAM lane keeps its codes for the Replay steps
                let ram = plan.ram_lanes();
                let owner = arena_owner_of(&self.res.fft_next, &self.res.fft, true);
                let (arena, states) = (&mut *self.arena, &mut self.bufs.meas);
                let t0 = cycles();
                let popped = pop_each(bus, cycles, at.single, lanes, math, count as usize, |lane, off, piece| {
                    let ch = lane.slot();
                    let k0 = first as usize + off;
                    if let Some(k) = (read == 0 && ram[ch]).then(|| kept_codes(arena, plan, lane, owner)).flatten() {
                        for (d, &p) in k[k0..k0 + piece.len()].iter_mut().zip(piece) {
                            *d = p as u8;
                        }
                    }
                    match &mut states[ch] {
                        MeasState::Levels(l) => l.add(piece),
                        MeasState::Timing(t) => feed_timing(t, piece, |p| p as u8),
                        MeasState::Idle => {}
                    }
                });
                let Ok(wait) = popped else {
                    return fail(plan, &mut self.outcome, "measure DMA pop error");
                };
                // split counters: rd = DMA waits, cons = the rest of the step
                self.res.meas_rd_cyc += wait as u64;
                self.res.meas_cons_cyc += cycles().wrapping_sub(t0).wrapping_sub(wait) as u64;
                if first + count as u32 >= total {
                    for lane in lanes.into_iter().flatten() {
                        let ch = lane.slot();
                        finish_state(&mut self.bufs.meas[ch], &mut self.res.meas_out[ch]);
                    }
                }
            }
            Step::Replay { lane, first, count } => {
                // one-read measure: Timing from the read-0 codes in the arena (bit-exact: Timing reads a pop only
                // through meas_stream::code = its low byte): the kept codes of a RAM lane or the FFT input codes
                let ch = lane.slot();
                let total = plan.measure_pops();
                let range = first as usize..(first + count) as usize;
                let state = &mut self.bufs.meas[ch];
                if plan.replays_fft_codes(lane) {
                    let Some(codes) = fft_input_codes(&*self.arena, plan, *deferred, lane, &self.res).and_then(|c| c.get(range)) else {
                        return fail(plan, &mut self.outcome, "replay without FFT input codes");
                    };
                    if first == 0 {
                        *state = timing_state(&self.res.meas_out[ch], s);
                    }
                    if let MeasState::Timing(t) = state {
                        // i16 codes -> their low byte = the u8 code (as the FIFO read 1)
                        feed_timing(t, codes, |v| v as u8);
                    }
                } else {
                    // a kept-codes Replay implies a RAM lane, so the run owns the arena (take::Plan::ram_lanes)
                    let Some(kept) = kept_codes(&mut *self.arena, plan, lane, arena_owner_of(&self.res.fft_next, &self.res.fft, true)) else {
                        return fail(plan, &mut self.outcome, "replay without kept codes");
                    };
                    if first == 0 {
                        *state = timing_state(&self.res.meas_out[ch], s);
                    }
                    // the kept u8 codes directly (Sample for u8; no stage copy, zone runs not cut at 64)
                    if let MeasState::Timing(t) = state {
                        t.add(&kept[range]);
                    }
                }
                if (first + count) as u32 >= total {
                    finish_state(state, &mut self.res.meas_out[ch]);
                    // Early compute start: the last reader of the FFT input codes is done (the plan has the
                    // replay right behind the FFT pops, no FFT pop after it), so a deferred carrier's FFT is Loaded
                    // now, not at Done: its compute step 0 may window the codes in the READY wait of the other
                    // lane's measure read 1
                    if *deferred && plan.replays_fft_codes(lane) {
                        load_next(&mut self.res);
                    }
                }
            }
            Step::Pop { purpose: Purpose::Fft, lanes: lanes @ [Some(lane), _], first, count, read } => {
                // compute overlap: this run's deferred take waits while the deferred FFT of the run before still
                // computes in the arena (FftWait): nothing popped, nothing written; then FFT_NEXT is this take's
                if *deferred && self.res.fft_wait.is_some() {
                    if self.res.fft_next.is_some() {
                        return false;
                    }
                    install_wait(&mut self.res, s, *gen);
                }
                // the arena belongs to this run (no pending FFT: waited above; arena_busy plans carry no FFT take)
                let arena = &mut *self.arena;
                let f = if *deferred { self.res.fft_next.as_mut() } else { self.res.fft.as_mut() };
                let Some(f) = f else {
                    return fail(plan, &mut self.outcome, "FFT pop without an FFT");
                };
                // shared FFT pops (take::Plan::levels_lane): read 0 of the levels lane also feeds its Levels with the
                // first `total` pops (= the dropped measure read 0: same record, window start 0)
                let ch = lane.slot();
                let total = plan.measure_pops() as usize;
                let levels = read == 0 && plan.levels_lane() == Some(lane);
                let state = &mut self.bufs.meas[ch];
                let out = &mut self.res.meas_out[ch];
                if levels && first == 0 {
                    *state = MeasState::Levels(Levels::with_tone(tone_cfg(self.tone_uhz, lane, s, total as u32)));
                }
                let end = first as usize + count as usize;
                let popped = pop_each(bus, cycles, at.single, lanes, math, count as usize, |_, off, piece| {
                    let at = first as usize + off;
                    if levels && at < total {
                        let m = piece.len().min(total - at);
                        if let MeasState::Levels(l) = state {
                            l.add(&piece[..m]);
                        }
                    }
                    if !f.raw {
                        f.run.load(read, at, piece, arena);
                    } else if read == 0 {
                        raw_store(f.take.size, at, piece, arena);
                    }
                });
                if popped.is_err() {
                    return fail(plan, &mut self.outcome, "FFT DMA pop error");
                }
                if levels && first as usize <= total && total <= end && matches!(state, MeasState::Levels(_)) {
                    finish_state(state, out);
                }
            }
            Step::Pop { purpose: Purpose::Decode, lanes: lanes @ [Some(lane), _], first, count, .. } => {
                // The run's decode read (take::Config::decode) into the decode job: one lane through
                // pop_each, both channels (`Lane::DecodePairs`) as pairs (CH1[k], CH2[k]) through pop_pairs
                let len = plan.decode_len();
                if let (0, Some(t)) = (first, plan.decode_take()) {
                    decode.begin(ms, t, plan.decode_skip());
                }
                let popped = if lane == Lane::DecodePairs {
                    pop_pairs(bus, cycles, count as usize, |p| decode.pairs(p))
                } else {
                    pop_each(bus, cycles, at.single, lanes, None, count as usize, |_, _, p| decode.pops(p))
                };
                if popped.is_err() {
                    return fail(plan, &mut self.outcome, "decode DMA pop error");
                }
                if first + count as u32 >= len {
                    decode.end(ms, plan.decode_skip());
                }
            }
            Step::Compute { read, step } => {
                let arena = &mut *self.arena;
                // a deferred carrier's in-plan compute (16K read 0, take::Plan::deferred_read = read 1) is FFT_NEXT's
                let f = if *deferred { self.res.fft_next.as_mut() } else { self.res.fft.as_mut() };
                let Some(f) = f else {
                    return fail(plan, &mut self.outcome, "FFT compute without an FFT");
                };
                if !f.raw {
                    f.run.compute(read, step, arena);
                }
            }
            Step::Pop { .. } => {
                return fail(plan, &mut self.outcome, "unexpected step");
            }
            step @ Step::Release => take::write_step(step, bus, *at, claim),
            Step::Done => {
                poll_done(&mut self.outcome, plan, s, win, *gen, *deferred, &mut self.res, self.bufs, (rec, ms));
                self.run = None;
                return false;
            }
        }
        plan.done();
        true
    }
}

/// The gain rows the ETS bins and placement use for the record (`EtsRun::gain`): the rows in force (`RecordView::gain`), except
/// the identity 1024 where the stored codes are not of the form floor(n x gain / 1024 + 1/2): with the acquisition low-pass or
/// high resolution (averaged codes), in a GND input (the position replaces the sample) and in the interleaved SINGLE read (its
/// two points per word come from alternating ADC groups with gain and gain + skew). `trig_align::code64` of 1024 is the old
/// `code << 6`, so those reads are byte-identical to before.
pub(super) fn ets_gain_of(s: &Setup, acq: &crate::acq::Acq, single: bool, rows: [i16; 2]) -> [i16; 2] {
    if acq.lp != 0 || acq.mode == crate::acq::AcqMode::HiRes || single {
        return [1024; 2];
    }
    [0, 1].map(|c| if s.ch[c].coupling == crate::fe::Coupling::Gnd { 1024 } else { rows[c] })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A record FIFO: word k = CH1 code k (low byte), CH2 code !k (high byte); counts its words.
    struct Fifo(usize);

    impl Burst for Fifo {
        type Error = ();
        fn read_while<R>(&mut self, _: regs::Fifo, buf: &mut [u16], during: impl FnOnce() -> R) -> Result<R, ()> {
            for w in buf {
                *w = u16::from_le_bytes([self.0 as u8, !self.0 as u8]);
                self.0 += 1;
            }
            Ok(during())
        }
    }

    /// The gain rows reach the ETS read only where the codes are of the gain stage's form; the acquisition low-pass,
    /// high resolution, a GND input and the interleaved SINGLE read give the identity 1024.
    #[test]
    fn d3_ets_gain_is_the_identity_where_the_codes_are_not_of_the_gain_stage_form() {
        use crate::acq::{Acq, AcqMode};
        let rows = [963, -955];
        let (s, acq) = (Setup::default(), Setup::default().acq());
        assert_eq!(acq.lp, 0);
        assert_ne!(acq.mode, AcqMode::HiRes);
        assert_eq!(ets_gain_of(&s, &acq, false, rows), rows, "plain Sample, two channels");
        assert_eq!(ets_gain_of(&s, &Acq { lp: 1, ..acq }, false, rows), [1024; 2], "low-pass");
        assert_eq!(ets_gain_of(&s, &Acq { lp: 4, ..acq }, false, rows), [1024; 2], "low-pass 4");
        assert_eq!(ets_gain_of(&s, &Acq { mode: AcqMode::HiRes, ..acq }, false, rows), [1024; 2], "high resolution");
        assert_eq!(ets_gain_of(&s, &acq, true, rows), [1024; 2], "interleaved SINGLE");
        let mut g = s;
        g.ch[1].coupling = crate::fe::Coupling::Gnd;
        assert_eq!(ets_gain_of(&g, &acq, false, rows), [963, 1024], "GND on CH2 only");
    }

    /// Every lane choice gets its codes in order, also an odd count, for one FIFO word per point. A read of CH1 only (the
    /// FFT, 32768 points a run at 16K) hands on the DMA pieces themselves: split into STAGE points it made the 16K FFT
    /// view 12 to 16 % slower.
    #[test]
    fn pop_each_hands_on_each_lane_for_one_word_per_point() {
        for count in [1usize, 63, 64, 129, 1000, 1024] {
            for (lanes, stage) in [([Some(Lane::Ch1), None], DMA_STAGE), ([Some(Lane::Ch2), None], STAGE), ([Some(Lane::Ch1), Some(Lane::Ch2)], STAGE)] {
                let (mut io, mut got, mut pieces) = (Fifo(0), [vec![], vec![]], 0);
                let r = pop_each(&mut io, || 0, false, lanes, None, count, |lane, at, p| {
                    assert_eq!(at, got[lane.slot()].len());
                    got[lane.slot()].extend(p.iter().map(|&w| w as u8));
                    pieces += 1;
                });
                assert_eq!((r, io.0), (Ok(0), count));
                let n = lanes.iter().flatten().count();
                assert_eq!(pieces, n * count.div_ceil(stage), "{lanes:?} {count}");
                for lane in lanes.into_iter().flatten() {
                    let want: Vec<u8> = (0..count).map(|k| if lane == Lane::Ch1 { k as u8 } else { !k as u8 }).collect();
                    assert_eq!(got[lane.slot()], want, "{lane:?} of {lanes:?}, {count} points");
                }
            }
        }
    }

    /// The decode read of both channels is a lane of its own: with a Math op on, neither its plan step nor `pop_each`
    /// takes it for the Math stream.
    #[test]
    fn a_pop_of_decode_pairs_is_not_read_as_math() {
        use crate::take::{Config, DecodeTake};
        use crate::window::{Mode, Window};
        let mut setup = Setup::default();
        (setup.ch[0].on, setup.ch[1].on) = (true, true);
        let math = crate::chan_math::of_setup(1, &setup, [1; 2]);
        assert!(math.is_some());
        let decode = Some(DecodeTake { first: 0, len: 256, lane: Lane::DecodePairs, live: false });
        let mut plan = Plan::new(Config {
            display: Window { mode: Mode::Pass, win_start: 0, win_len: 300 },
            depth: 8192,
            ch_on: [true, true],
            measure: true,
            measure_math: true,
            fft: None,
            defer_compute: false,
            arena_busy: false,
            decode,
            meas_age: None,
        })
        .unwrap();
        let mut steps = Vec::new();
        while plan.current() != Step::Done {
            if let Step::Pop { purpose, lanes, .. } = plan.current() {
                steps.push((purpose, lanes));
            }
            plan.done();
        }
        let lanes_of = |purpose| steps.iter().find(|s| s.0 == purpose).expect("a pop step").1;
        let (pairs, stream) = (lanes_of(Purpose::Decode), lanes_of(Purpose::Measure));
        let codes = |lanes| {
            let mut out = Vec::new();
            pop_each(&mut Fifo(0), || 0, false, lanes, math, 256, |_, _, points| out.extend_from_slice(points)).unwrap();
            out
        };
        assert!(codes(pairs) != codes(stream), "the pairs come out as Math codes");
        assert_ne!(pairs, stream, "one lane for two reads");
    }
}
