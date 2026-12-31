//! The take-run step machine: one plan step per call of `TakeRunner::poll`, each kind of step in a
//! function of `StepRun`.

use super::pops::*;
use super::*;
use scope_core::acq::Acq;
use scope_core::chan_math::Math;
use scope_core::window::Fmt;

/// How a call of a plan step ended.
enum StepEnd {
    /// The plan goes on to its next step.
    Finished,
    /// The step runs again in a later pass.
    Waits,
    /// The run fails for this reason; its release follows.
    Failed(Fail),
    /// No trigger event within the deadline in Normal sweep: the run ends, not as a failure.
    NoTrigger,
}

/// One plan step at work: the run, the bus and the parts of the `TakeRunner` the steps fill.
struct StepRun<'p, 'a, T> {
    run: &'p mut Run<'a>,
    bus: &'p mut T,
    res: &'p mut Results,
    bufs: &'p mut TakeRunBufs,
    arena: &'p mut Arena,
    /// Start of the present READY or span swap wait (`TakeRunner::since_ms`).
    since_ms: &'p mut u32,
    tone_uhz: Option<NonZeroU64>,
    clock: StepClock,
    ms: u32,
    rec: RecordView,
}

/// The READY deadline of a wait that began at `since_ms` has passed at `ms`.
fn deadline_passed(acq: &Acq, since_ms: u32, ms: u32) -> bool {
    ms.wrapping_sub(since_ms) >= acq.ready_deadline_ms()
}

/// The points a Pop step reads: `count` from `first` on, of read `read`.
#[derive(Clone, Copy)]
struct Points {
    first: u32,
    count: u16,
    read: u8,
}

impl TakeRunner<'_> {
    /// The read-out owns a finished record: READY came for the take of the run, and its release is
    /// not written. An aborted run owns its record until then too.
    pub fn owns_record(&self) -> bool {
        self.run.as_ref().is_some_and(|r| r.part.is_some() && r.plan.claimed())
    }

    /// The step the next `poll` runs.
    pub fn step_tag(&self) -> StepTag {
        match self.run.as_ref().map(|r| r.plan.current()) {
            None => StepTag::Idle,
            Some(Step::Take { .. }) => StepTag::Take,
            Some(Step::WaitReady) => StepTag::WaitReady,
            Some(Step::Pop { purpose: Purpose::Measure, read, .. }) => {
                if read == 0 {
                    StepTag::LevelHistogram
                } else {
                    StepTag::Timing
                }
            }
            Some(Step::Replay { .. }) => StepTag::Timing,
            Some(Step::Pop { purpose: Purpose::Decode, .. }) => StepTag::Decode,
            Some(Step::Pop { .. }) => StepTag::Pop,
            Some(Step::Release) => StepTag::Release,
            Some(Step::Done) => StepTag::Done,
            Some(Step::Compute { step, .. }) => StepTag::compute(step),
        }
    }

    /// Runs the current plan step, one per call; a changed acquisition / record or the READY
    /// deadline aborts the run (release). true = the step finished and the plan advanced (fw
    /// pass/take_run.rs runs further steps in the same pass within TAKE_RUN_PASS_BUDGET_US); false
    /// = waiting (READY), aborted, ended or idle. `decode` = the sink of the run's decode read (the
    /// fw's decode job).
    #[inline(never)] // own frame; memory.x places it hot (`.text.*10TakeRunner4poll*`)
    #[cfg_attr(target_os = "none", optimize(speed))] // hot per-sample path, fw crate at "z"
    pub fn poll<T: Bus + Burst, D: DecodeSink>(
        &mut self,
        io: &mut T,
        setup: Option<&Setup>,
        ms: u32,
        rec: RecordView,
        decode: &mut D,
    ) -> bool {
        let Some(run) = self.run.as_mut() else { return false };
        let same = run.same(setup, rec);
        if !same && !matches!(self.outcome, Outcome::Failed(_) | Outcome::Waiting) {
            run.plan.abort();
            self.outcome = Outcome::Failed(if setup == Some(&run.setup) {
                Fail::RecordChanged
            } else {
                Fail::AcquisitionChanged
            });
        }
        let step = run.plan.current();
        if step == Step::Done {
            poll_done(&mut self.outcome, run, &mut self.res, self.bufs, rec, ms);
            self.run = None;
            return false;
        }
        let mut at_work = StepRun {
            run,
            bus: io,
            res: &mut self.res,
            bufs: &mut *self.bufs,
            arena: &mut *self.arena,
            since_ms: &mut self.since_ms,
            tone_uhz: self.tone_uhz,
            clock: self.clock,
            ms,
            rec,
        };
        let end = at_work.step(step, decode);
        match end {
            StepEnd::Finished => {
                run.plan.done();
                return true;
            }
            StepEnd::Waits => return false,
            StepEnd::Failed(why) => self.outcome = Outcome::Failed(why),
            StepEnd::NoTrigger => self.outcome = Outcome::Waiting,
        }
        run.plan.abort();
        false
    }
}

/// The first point of a read of `lane` from the start of the written part that is a value of the
/// signal: before it the Math low-pass has not settled, and no sample is there to start it earlier.
/// A pair of a PEAK record (`fmt`) is one step of the filter and two points.
fn settled_from(lane: Lane, math: Option<&Math>, fmt: Fmt) -> usize {
    let per_step = if fmt == Fmt::Peak { 2 } else { 1 };
    math.filter(|_| lane == Lane::Math).map_or(0, |m| m.settle_points() as usize * per_step)
}

impl<T: Bus + Burst> StepRun<'_, '_, T> {
    /// The acquisition of the record read. Its trigger lies where the record was written
    /// (`RecordView::split`), not at the split of h_pos (`Setup::acq`): a pan of a held record
    /// moves only h_pos.
    #[inline(always)] // no frame of its own in the hot `TakeRunner::poll`
    fn acq(&self) -> Acq {
        self.run.setup.record_acq(self.rec.split)
    }

    /// Runs `step` (every step but Done, which ends the run in `TakeRunner::poll`).
    #[cfg_attr(target_os = "none", optimize(speed))] // part of the hot `TakeRunner::poll`
    fn step<D: DecodeSink>(&mut self, step: Step, decode: &mut D) -> StepEnd {
        match step {
            Step::Take { rewindow, purpose, .. } => self.take(step, rewindow, purpose),
            Step::WaitReady => self.wait_ready(),
            Step::Pop { purpose, lanes, first, count, read } => {
                let points = Points { first, count, read };
                if purpose == Purpose::Decode {
                    return self.decode_pop(lanes, points, decode);
                }
                // The math of CH1 and CH2 (`set_math` runs only between runs in the fw). Not kept
                // in Run: AcqState size guard (fw pass/state.rs)
                let math = self.res.math.of_run(&self.run.setup);
                if first == 0 && purpose != Purpose::Display {
                    self.run.math_filter = [None; 2];
                }
                match (purpose, lanes) {
                    (Purpose::Display, _) => self.display_pop(points, math),
                    (_, [Some(Lane::Math), _]) if math.is_none() => StepEnd::Failed(Fail::MathLane),
                    (Purpose::Measure, _) => self.measure_pop(lanes, points, math),
                    (Purpose::Fft, [Some(lane), _]) => self.fft_pop(lane, lanes, points, math),
                    _ => StepEnd::Failed(Fail::Step),
                }
            }
            Step::Replay { lane, first, count } => self.replay(lane, first, count),
            Step::Compute { read, step } => self.compute(read, step),
            Step::Release | Step::Done => {
                take::write_step(step, self.bus, self.run.at, &mut self.run.claim);
                StepEnd::Finished
            }
        }
    }

    /// Writes the window and the take command of a read.
    #[cfg_attr(target_os = "none", optimize(speed))] // part of the hot `TakeRunner::poll`
    fn take(&mut self, mut step: Step, rewindow: bool, purpose: Purpose) -> StepEnd {
        if let Step::Take { purpose: Purpose::Fft, window: w, .. } = &mut step {
            let math = self.res.math.of_run(&self.run.setup);
            let lead = math.map_or(0, |m| self.run.plan.fft_lead(&m));
            *w = Window::new(w.mode, w.first() - i32::from(lead), w.win_len + lead);
        }
        let run = &mut *self.run;
        if purpose == Purpose::Display {
            run.align_skip = None; // a new display read: the trigger lane finds its crossing again
            run.disp = None;
        }
        take::write_step(step, self.bus, run.at, &mut run.claim);
        *self.since_ms = self.ms;
        self.res.times.take_written(self.clock, rewindow);
        capture_run_means(
            self.bus,
            &run.setup,
            self.rec,
            &mut run.run_means,
            &mut self.res.held_record,
        );
        StepEnd::Finished
    }

    /// Polls READY; at the run's first one reads the written part of the record.
    #[cfg_attr(target_os = "none", optimize(speed))] // part of the hot `TakeRunner::poll`
    fn wait_ready(&mut self) -> StepEnd {
        if !window::ready(self.bus, &self.run.claim) {
            return if !deadline_passed(&self.acq(), *self.since_ms, self.ms) {
                StepEnd::Waits
            } else if self.run.plan.ready_timeout_waits(self.run.setup.sweep) {
                // Normal without a trigger event = waiting, not a failure
                StepEnd::NoTrigger
            } else {
                StepEnd::Failed(Fail::ReadyTimeout)
            };
        }
        self.res.times.ready_seen(self.clock);
        // the wait for the owed frame (Math) has the whole deadline from here
        *self.since_ms = self.ms;
        // A roll record is valid only up to TAKE_LEN (valid from take ready); a non-roll deep
        // record cut by a stop request only in its written part (TAKE_LEN, TAKE_START, TAKE_REF).
        // Read once per run, at the display take's READY (the run's first; the later READYs
        // re-window the same claim): the plan's measure / FFT reads
        // (scope_core::take::Plan::set_partial) and the display lanes follow it
        if self.run.part.is_none() {
            let acq = self.acq();
            let Run { plan, setup: s, at, part, claim, .. } = &mut *self.run;
            let Step::Take { window: read, .. } = plan.first_take() else {
                return StepEnd::Failed(Fail::NoTake);
            };
            // None: no trigger, the window is placed again from the end: READY once more
            let roll = acq.roll(s.sweep, s.xy);
            let Some(p) = take::placed_part(self.bus, &acq, roll, &read, at, claim) else {
                self.res.times.take_written(self.clock, true);
                return StepEnd::Waits;
            };
            plan.set_partial(&acq, p);
            *part = Some(p);
        }
        StepEnd::Finished
    }

    /// The points continue the display read: one Pop for all shown lanes; a Math PASS / ZIP read
    /// goes in pieces (scope_core::take::DISPLAY_CHUNK_POPS) that continue the earlier ones
    /// (`Run::disp`).
    #[cfg_attr(target_os = "none", optimize(speed))] // part of the hot `TakeRunner::poll`
    fn display_goes_on(
        &self,
        Points { first, count, .. }: Points,
        acq: &Acq,
        math: Option<&Math>,
    ) -> bool {
        let Run { win, disp, .. } = &*self.run;
        let Some(m) = math else {
            return first == 0 && count == scope_core::window::take_window(win).win_len;
        };
        let len = u32::from(scope_core::chan_math::display_read(m, win, acq).0.win_len);
        count > 0
            && first + u32::from(count) <= len
            && disp.map_or(0, |d| u32::from(d.next())) == first
    }

    /// Pops display points straight into the span frame of the run. With `math` the one read gives
    /// both channels and the math on lane 2 (spans::display_math).
    #[cfg_attr(target_os = "none", optimize(speed))] // part of the hot `TakeRunner::poll`
    fn display_pop(&mut self, points: Points, math: Option<Math>) -> StepEnd {
        let acq = self.acq();
        if !self.display_goes_on(points, &acq, math.as_ref()) {
            return StepEnd::Failed(Fail::Step);
        }
        if math.is_some() && self.res.math_read_waits() {
            return StepEnd::Waits;
        }
        let Points { first, count, .. } = points;
        let r = Render::default();
        let run = &mut *self.run;
        let s = &run.setup;
        // a running or held roll record = the written part only (TAKE_LEN), right-aligned;
        // a cut deep record = its written part (take::read_part, at the READY)
        let part = run.part.unwrap_or(scope_core::setup::Partial::Whole);
        // sub-sample trigger alignment (trig_align): the trigger lane finds the crossing the
        // trigger fired on, the other lane is drawn with its skip
        let src = s.trig_source as u8;
        let mean = run.run_means.map(|m| m[src as usize]);
        let [edge, other] = scope_core::trig_align::Edge::of_record(s, &self.rec, mean);
        let shown = crate::spans::DisplayRead { win: &run.win, acq: &acq, part };
        let held = held_trace(self.res, &run.win, &acq, s.h_pos_ps, &self.rec);
        let mut align =
            scope_core::trig_align::Align { edge, other, lane: src, skip: run.align_skip, held };
        let popped = match math {
            // CH1, CH2 and the Math trace on lane 2 from one paired read, popped by bursts
            Some(m) => {
                // Lane 2 is one buffer; while the last frame is owed the read waits (the pass's
                // span upload sends it, the swap clears within one LCD frame), it is not dropped. A
                // swap that never clears (STATUS [6] stays 1) ends the run at the READY deadline
                let Some((channels, math)) = self.bufs.frame.cur_with_lane2() else {
                    return if deadline_passed(&acq, *self.since_ms, self.ms) {
                        StepEnd::Failed(Fail::SpanSwap)
                    } else {
                        StepEnd::Waits
                    };
                };
                crate::spans::display_math(
                    self.bus,
                    &shown,
                    (first as u16, count),
                    m,
                    crate::spans::MathLanes { channels, y: [r.y[0], r.y[1]], math },
                    Some(&mut run.disp),
                    &mut align,
                )
            }
            None => {
                // Acquisition ETS (hold_ets.rs): fed / drawn from the Hold buffer's bins. The
                // record's facts only with ETS on: a Sample read never pays for them
                let ets = if self.bufs.hold.ets_state() == scope_core::hold::EtsState::Off {
                    None
                } else {
                    let of_record =
                        ets_run(s, run.at.single(), &acq, align.edge.is_some(), self.rec);
                    Some((&mut self.bufs.hold, of_record))
                };
                let out = self.bufs.frame.cur_mut();
                let on = [s.ch[0].on, s.ch[1].on];
                crate::spans::display_lanes(
                    self.bus,
                    &shown,
                    run.at.single(),
                    count,
                    crate::spans::ChannelLanes { on, out, y: r.y },
                    &mut align,
                    ets,
                );
                Ok(())
            }
        };
        run.align_skip = align.skip;
        if let (Some(trace), Some(record)) = (align.held, self.res.held_record.as_mut()) {
            record.crossing = trace.crossing;
        }
        match popped {
            Ok(()) => StepEnd::Finished,
            Err(_) => StepEnd::Failed(Fail::DisplayPop),
        }
    }

    /// Pops measure points of `lanes` into their Levels (read 0) or Timing (read 1).
    #[inline(always)]
    // a call would put the whole `StepRun` in memory for every step hot per-sample path, part of
    // `TakeRunner::poll`
    #[cfg_attr(target_os = "none", optimize(speed))]
    fn measure_pop(
        &mut self,
        lanes: [Option<Lane>; 2],
        Points { first, count, read }: Points,
        math: Option<Math>,
    ) -> StepEnd {
        let clock = self.clock;
        let Run { plan, setup: s, at, math_filter, math_at_rail, math_variances, .. } =
            &mut *self.run;
        let (plan, s) = (&*plan, &*s);
        let total = plan.measure_pops();
        if first == 0 {
            if let (0, Some(lane)) = (read, lanes[0]) {
                start_channels(&mut self.bufs.meas, lane);
            }
            for lane in lanes.into_iter().flatten() {
                let state = &mut self.bufs.meas[lane.half()];
                if read == 0 {
                    *state = levels_state(self.tone_uhz, lane, s, total, self.rec.rail);
                } else {
                    start_timing(state, s);
                }
            }
        }
        // one-read measure: read 0 of a RAM lane keeps its codes for the Replay steps (all lanes of
        // a measure read or none: one record, one arena)
        let keeps = read == 0 && lanes.into_iter().flatten().any(|l| plan.keeps_codes(l));
        let owner = arena_owner_of(&self.res.fft_next, &self.res.fft, true);
        let (arena, states) = (&mut *self.arena, &mut self.bufs.meas);
        let t0 = clock.now();
        let take = |lane: Lane, off: usize, piece: &[u16]| {
            let k0 = first as usize + off;
            if let Some(k) = keeps.then(|| kept_codes(arena, plan, lane, owner)).flatten() {
                for (d, &p) in k[k0..k0 + piece.len()].iter_mut().zip(piece) {
                    *d = p as u8;
                }
            }
            let from = settled_from(lane, math.as_ref(), at.fmt).saturating_sub(k0);
            let piece = &piece[from.min(piece.len())..];
            match &mut states[lane.half()] {
                MeasState::LevelHistogram(l) => l.add(piece),
                MeasState::Timing { timing, .. } => feed_timing(timing, piece, |p| p as u8),
                MeasState::Idle | MeasState::MathChannels(_) | MeasState::Done(_) => {}
            }
        };
        // the levels of a channel tell of its rail; read 1 pops the samples of read 0 again
        let watched = math.filter(|_| read == 0 && lanes[0] == Some(Lane::Math));
        let rail = watched.map(|_| self.rec.rail);
        let mut watch = RailWatch { take, rail, reached: [false; 2], sums: [CodeSums::NONE; 2] };
        let stream = math.as_ref().map(|math| MathRead { math, filter: math_filter });
        let (io, points) = (&mut *self.bus, count as usize);
        let popped = pop_each_to(io, clock, at.fmt, lanes, stream, points, &mut watch);
        let (reached, sums) = (watch.reached, watch.sums);
        let Ok(Popped { wait, .. }) = popped else { return StepEnd::Failed(Fail::MeasurePop) };
        if let Some(m) = watched {
            *math_at_rail |= reads_a_rail(&m, reached);
            let last = first + u32::from(count) >= total;
            sum_channels(&mut self.bufs.meas, &sums, last, math_variances);
        }
        self.res.times.measure_popped(clock, t0, wait);
        if first + u32::from(count) >= total {
            for lane in lanes.into_iter().flatten() {
                finish_state(&mut self.bufs.meas[lane.half()], lane, &mut self.res.math_result);
            }
        }
        StepEnd::Finished
    }

    /// One-read measure: Timing from the read-0 codes in the arena (bit-exact: Timing reads a pop
    /// only through meas_stream::code = its low byte): the kept codes of a RAM lane or the FFT
    /// input codes.
    // hot per-sample path, part of `TakeRunner::poll`
    #[cfg_attr(target_os = "none", optimize(speed))]
    fn replay(&mut self, lane: Lane, first: u16, count: u16) -> StepEnd {
        let Run { plan, setup: s, deferred, at, .. } = &*self.run;
        let total = plan.measure_pops();
        let (from, end) = (first as usize, (first + count) as usize);
        let settled = settled_from(lane, self.res.math.of_run(s).as_ref(), at.fmt);
        let range = from.max(settled).min(end)..end;
        let state = &mut self.bufs.meas[lane.half()];
        // a replayed lane has kept codes or, with an FFT in the plan, the FFT input codes
        let of_fft = !plan.codes_in_arena();
        debug_assert_eq!(of_fft, plan.replays_fft_codes(lane), "a replay reads one of the two");
        if of_fft {
            let Some(codes) = fft_input_codes(self.arena, plan, *deferred, lane, self.res)
                .and_then(|c| c.get(range))
            else {
                return StepEnd::Failed(Fail::ReplayFftCodes);
            };
            if first == 0 {
                start_timing(state, s);
            }
            if let MeasState::Timing { timing, .. } = state {
                // i16 codes -> their low byte = the u8 code (as the FIFO read 1)
                feed_timing(timing, codes, |v| v as u8);
            }
        } else {
            // a kept-codes Replay implies a RAM lane, so the run owns the arena
            // (scope_core::take::Plan::keeps_codes)
            let owner = arena_owner_of(&self.res.fft_next, &self.res.fft, true);
            let Some(kept) = kept_codes(self.arena, plan, lane, owner) else {
                return StepEnd::Failed(Fail::ReplayCodes);
            };
            if first == 0 {
                start_timing(state, s);
            }
            // the kept u8 codes directly (Sample for u8; no stage copy, zone runs not cut at 64)
            if let MeasState::Timing { timing, .. } = state {
                timing.add(&kept[range]);
            }
        }
        if u32::from(first + count) >= total {
            finish_state(state, lane, &mut self.res.math_result);
            // Early compute start: the last reader of the FFT input codes is done (the plan has the
            // replay right behind the FFT pops, no FFT pop after it), so a deferred carrier's FFT
            // is Loaded now, not at Done: its compute step 0 may window the codes in the READY wait
            // of the other lane's measure read 1
            if *deferred && of_fft {
                self.res.load_next();
            }
        }
        StepEnd::Finished
    }

    /// Pops FFT points of `lane` into the arena; read 0 of the levels lane feeds its Levels too.
    #[inline(always)]
    // a call would put the whole `StepRun` in memory for every step hot per-sample path, part of
    // `TakeRunner::poll`
    #[cfg_attr(target_os = "none", optimize(speed))]
    fn fft_pop(
        &mut self,
        lane: Lane,
        lanes: [Option<Lane>; 2],
        Points { first, count, read }: Points,
        math: Option<Math>,
    ) -> StepEnd {
        let Run {
            plan,
            setup: s,
            gen,
            deferred,
            at,
            math_filter,
            math_at_rail,
            math_variances,
            ..
        } = &mut *self.run;
        let (plan, s) = (&*plan, &*s);
        // compute overlap: this run's deferred take waits while the deferred FFT of the run before
        // still computes in the arena (FftWait): nothing popped, nothing written; then FFT_NEXT is
        // this take's
        if *deferred && self.res.fft_wait.is_some() {
            if self.res.fft_next.is_some() {
                return StepEnd::Waits;
            }
            self.res.install_wait(s, *gen);
        }
        // the arena belongs to this run (no pending FFT: waited above; arena_busy plans carry no
        // FFT take)
        let arena = &mut *self.arena;
        let f = if *deferred { self.res.fft_next.as_mut() } else { self.res.fft.as_mut() };
        let Some(f) = f else { return StepEnd::Failed(Fail::FftPopIdle) };
        // shared FFT pops (scope_core::take::Plan::levels_lane): read 0 of the levels lane also
        // feeds its Levels with the first `total` pops (= the dropped measure read 0: same record,
        // window start 0)
        let total = plan.measure_pops() as usize;
        let settled = settled_from(lane, math.as_ref(), at.fmt);
        let lead = math.as_ref().map_or(0, |m| usize::from(plan.fft_lead(m)));
        if first == 0 && lead > 0 {
            let math = math.as_ref().map(|math| MathRead { math, filter: &mut *math_filter });
            let mut filtered_only = |_: Lane, _: usize, _: &[u16]| {};
            let (io, take) = (&mut *self.bus, &mut filtered_only);
            if pop_each_to(io, self.clock, at.fmt, lanes, math, lead, take).is_err() {
                return StepEnd::Failed(Fail::FftPop);
            }
        }
        let levels = read == 0 && plan.levels_lane() == Some(lane);
        if levels && first == 0 {
            start_channels(&mut self.bufs.meas, lane);
            self.bufs.meas[lane.half()] =
                levels_state(self.tone_uhz, lane, s, total as u32, self.rec.rail);
        }
        let state = &mut self.bufs.meas[lane.half()];
        let first = first as usize;
        let end = first + count as usize;
        let take = |_: Lane, off: usize, piece: &[u16]| {
            let at = first + off;
            if levels && at < total {
                let m = piece.len().min(total - at);
                if let MeasState::LevelHistogram(l) = state {
                    l.add(&piece[settled.saturating_sub(at).min(m)..m]);
                }
            }
            #[cfg(feature = "debug-cmds")]
            if f.is_raw() {
                if read == 0 {
                    debug_reads::raw_store(f.asked.take.size, at, piece, arena);
                }
                return;
            }
            f.run.load(read, at, piece, arena);
        };
        // read 1 pops the samples of read 0 again
        let rail = (read == 0).then_some(self.rec.rail);
        let mut watch = RailWatch { take, rail, reached: [false; 2], sums: [CodeSums::NONE; 2] };
        let single = at.single();
        let (io, points) = (&mut *self.bus, count as usize);
        let stream = math.as_ref().map(|math| MathRead { math, filter: math_filter });
        let popped = pop_each_to(io, self.clock, at.fmt, lanes, stream, points, &mut watch);
        let (reached, sums) = (watch.reached, watch.sums);
        let Ok(popped) = popped else { return StepEnd::Failed(Fail::FftPop) };
        // both bytes of a SINGLE word are of the one channel
        let at_rail = if single { [reached[0] | reached[1]; 2] } else { reached };
        let reads = match (lane, math) {
            (Lane::Math, Some(m)) => m.op().reads(),
            _ => [lane == Lane::Ch1, lane == Lane::Ch2],
        };
        if let (true, Lane::Math, Some(m)) = (levels && first < total, lane, math) {
            *math_at_rail |= reads_a_rail(&m, at_rail);
            sum_channels(&mut self.bufs.meas, &sums, total <= end, math_variances);
        }
        f.found_too_large([reads[0] && at_rail[0], reads[1] && at_rail[1], popped.math_clipped]);
        let state = &mut self.bufs.meas[lane.half()];
        if levels && first <= total && total <= end && matches!(state, MeasState::LevelHistogram(_))
        {
            finish_state(state, lane, &mut self.res.math_result);
        }
        StepEnd::Finished
    }

    /// Pops the run's decode read (scope_core::take::Config::decode) into the decode job: the
    /// points of one lane, or both channels (`Lane::DecodePairs`) as pairs (CH1[k], CH2[k]).
    #[inline(always)]
    // a call would put the whole `StepRun` in memory for every step hot per-sample path, part of
    // `TakeRunner::poll`
    #[cfg_attr(target_os = "none", optimize(speed))]
    fn decode_pop<D: DecodeSink>(
        &mut self,
        lanes: [Option<Lane>; 2],
        Points { first, count, .. }: Points,
        decode: &mut D,
    ) -> StepEnd {
        let Run { plan, at, .. } = &*self.run;
        if let (0, Some(t)) = (first, plan.decode_take()) {
            decode.begin(t, plan.decode_skip());
        }
        let take = |lane, _: usize, p: &[u16]| match lane {
            Lane::DecodePairs => word_pairs(p, decode),
            _ => decode.pops(p),
        };
        let popped = pop_each(self.bus, self.clock, at.fmt, lanes, None, count as usize, take);
        if popped.is_err() {
            return StepEnd::Failed(Fail::DecodePop);
        }
        if first + u32::from(count) >= plan.decode_len() {
            decode.end(plan.decode_skip());
        }
        StepEnd::Finished
    }

    /// One FFT compute step of a run that computes in its own plan. A deferred carrier's (16K read
    /// 0, scope_core::take::Plan::deferred_read = read 1) is FFT_NEXT's.
    #[cfg_attr(target_os = "none", optimize(speed))] // part of the hot `TakeRunner::poll`
    fn compute(&mut self, read: u8, step: scope_core::take::ComputeStep) -> StepEnd {
        let res = &mut *self.res;
        let f = if self.run.deferred { res.fft_next.as_mut() } else { res.fft.as_mut() };
        let Some(f) = f else { return StepEnd::Failed(Fail::FftComputeIdle) };
        if !f.is_raw() {
            f.run.compute(read, step, self.arena, &mut self.bufs.fft_lines);
        }
        StepEnd::Finished
    }
}

/// The levels read of `lane` starts: that of Math sums the codes of the channels.
fn start_channels(states: &mut [MeasState; 2], lane: Lane) {
    if lane == Lane::Math {
        states[Lane::Ch2.half()] = MeasState::MathChannels([CodeSums::NONE; 2]);
    }
}

/// `more` codes of a Math read into their sums (`MeasState::MathChannels`); `last` = the read
/// is over: their variances go to `variances`, and the half is free again.
fn sum_channels(
    states: &mut [MeasState; 2],
    more: &[CodeSums; 2],
    last: bool,
    variances: &mut [u16; 2],
) {
    let state = &mut states[Lane::Ch2.half()];
    let MeasState::MathChannels(sums) = state else { return };
    sums.iter_mut().zip(more).for_each(|(s, m)| s.add(m));
    if last {
        *variances = [sums[0].variance(), sums[1].variance()];
        *state = MeasState::Idle;
    }
}

/// One of the channels at their rail (`at_rail`, CH1 and CH2) is one that `math` reads.
fn reads_a_rail(math: &Math, at_rail: [bool; 2]) -> bool {
    let reads = math.op().reads();
    reads[0] && at_rail[0] || reads[1] && at_rail[1]
}

/// The place of the trace in an INTERP picture of a held record (`trig_align::HeldTrace`), from the
/// earlier pictures of it; None for a running acquisition and for every other window.
#[inline(always)]
fn held_trace(
    res: &Results,
    win: &scope_core::window::Window,
    acq: &Acq,
    h_pos_ps: i64,
    rec: &RecordView,
) -> Option<scope_core::trig_align::HeldTrace> {
    if !matches!(win.mode, scope_core::window::Mode::Interp(_)) {
        return None;
    }
    let record = res.held_record.filter(|h| h.gen == rec.record_gen())?;
    Some(trace_at(record.crossing, acq, h_pos_ps, rec))
}

/// The place of the trace of a held record with the crossing `crossing` at `h_pos_ps`.
#[inline(always)]
pub(super) fn trace_at(
    crossing: Option<scope_core::trig_align::Crossing>,
    acq: &Acq,
    h_pos_ps: i64,
    rec: &RecordView,
) -> scope_core::trig_align::HeldTrace {
    let end = Window::pan_end(acq, rec.picture_tb(acq.tb), h_pos_ps);
    scope_core::trig_align::HeldTrace { crossing, end }
}

/// What ETS needs of the record of `run`. Not Single, not segmented, not 64K, no XY (a Math read is
/// a paired read: real-time).
#[cfg_attr(target_os = "none", optimize(speed))] // part of the hot `TakeRunner::poll`
fn ets_run<'a>(
    s: &'a Setup,
    single: bool,
    acq: &Acq,
    edge: bool,
    rec: RecordView,
) -> scope_core::hold::EtsRun<'a> {
    scope_core::hold::EtsRun {
        setup: s,
        stopped: rec.stopped,
        eligible: edge
            && s.sweep != scope_core::acq::Sweep::Single
            && acq.derive().segments() <= 1
            && acq.depth != scope_core::acq::Depth::K64
            && !s.xy,
        gain: ets_gain_of(s, acq, single, rec.gain),
    }
}
