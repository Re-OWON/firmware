//! Start and abort of a take run: what is kept of the runs before, which FFT take the run
//! carries, its plan.

use super::*;

/// The FFT take a run is started with (`TakeRunner::pace_fft`).
struct StartFft {
    /// None = the run carries no FFT take.
    take: Option<fft::FftRequest>,
    /// The take is computed after the run (FFT_NEXT).
    deferred: bool,
    /// The deferred take waits for the pending FFT of the run before (`FftWait`).
    overlap: bool,
}

impl TakeRunner<'_> {
    /// Starts a run on `record` for `who` (the claim on the read-out). Ok(true) = this run carries
    /// the FFT take of `reads`. "read-out busy" (a refused claim) leaves the results of a finished
    /// run as they are; a run still running is aborted first (its own claim would refuse `who`).
    #[cfg_attr(target_os = "none", optimize(size))] // config math, never per sample
    pub fn start<B: Bus>(
        &mut self,
        mut bus: B,
        record: RunRecord,
        reads: RunReads,
        ms: u32,
        who: scope_core::readout::Holder,
    ) -> Result<bool, &'static str> {
        let RunRecord { setup, held, view: rec } = record;
        self.abort(&mut bus);
        // the claim of the run (the table: console start / loop run); a refusing holder = busy
        let Some(claim) = self.readout.claim(who) else { return Err("read-out busy") };
        self.clear_results();
        let fft = self.pace_fft(setup, &rec, &reads);
        // A run carrying the FFT take carries no decode read (the decode waits for a run without
        // it)
        let decode = reads.decode.filter(|_| fft.take.is_none());
        let Some(s) = setup else { return Err("no acquisition") };
        if !held {
            return Err("record not held (STOP or a finished Single first)");
        }
        // the window the fw wrote for this setup (start.rs / acquire::pan), panned records included
        let win = scope_core::setup::display_window(s, &rec);
        let plan = self.plan_run(s, rec.gen, win, &fft, decode, ms)?;
        self.install_fft(s, rec.gen, &fft);
        self.run = Some(Run {
            plan,
            setup: *s,
            win,
            gen: rec.gen,
            deferred: fft.deferred,
            claim,
            at: s.place(&rec),
            part: None,
            align_skip: None,
            run_means: None,
            disp: None,
        });
        self.since_ms = ms;
        self.outcome = Outcome::Running;
        Ok(fft.take.is_some())
    }

    /// Nothing of an earlier run survives a start that got the read-out, also when it fails later
    /// (exception: a kept FFT result, `pace_fft`).
    #[cfg_attr(target_os = "none", optimize(size))] // as `start`
    fn clear_results(&mut self) {
        self.outcome = Outcome::Idle;
        // the own spans are cleared (a frame still owed stays owed in the other buffer: ping-pong)
        self.bufs.frame.start();
        self.res.fft_wait = None;
        #[cfg(feature = "debug-cmds")]
        {
            self.res.seen_gen = None;
        }
        // in place (no array temporaries: the main-loop frame guard, swd_app_flash 1024 B per
        // frame)
        for m in &mut self.bufs.meas {
            *m = MeasState::Idle;
        }
        self.res.math_result = None;
    }

    /// Keeps or drops the FFT results of the runs before (`fft_pace`) and says which FFT take of
    /// `reads` the run on `setup` and record `rec` carries.
    #[cfg_attr(target_os = "none", optimize(size))] // as `start`
    #[inline(never)] // own frame, as `install_state`
    fn pace_fft(&mut self, setup: Option<&Setup>, rec: &RecordView, reads: &RunReads) -> StartFft {
        let res = &mut self.res;
        // A running roll record has no FFT (scope_core::setup::fft_allowed): the FFT slot stays
        // empty below
        let fft =
            reads.fft.filter(|_| setup.is_some_and(|s| scope_core::setup::fft_allowed(s, rec)));
        let loaded = res.next_loaded().is_some();
        let (last, next) = (&mut res.fft, &mut res.fft_next);
        let restarted = res.view.restarts();
        let same =
            |f: &FftState| !restarted && fft.is_some_and(|asked| f.is_of(setup, rec.gen, asked));
        let keepable = last.as_ref().is_some_and(|f| f.done && same(f));
        let loaded_same = loaded && next.as_ref().is_some_and(same);
        let pace = fft_pace(keepable, loaded_same, reads.defer, reads.may_keep);
        if !pace.keep_next {
            *next = None;
        }
        match last.as_mut().filter(|_| pace.keep_last) {
            Some(f) => f.kept = true,
            None => *last = None,
        }
        res.view.end_restart_if_off();
        let kept = res.fft.is_some();
        // An FFT of the Math stream needs a Math op (none: no FFT take this run)
        let short = res.fft_short;
        let take = fft.filter(|f| {
            // a held record this size or a smaller one was too short for: no sample comes
            !short.is_some_and(|(gen, n)| gen == rec.gen && f.take.size.n() >= n)
                && (pace.defer_now || !kept)
                && (f.take.source != scope_core::take::FftSource::Math || res.math.op.is_some())
        });
        // a deferred run without the take (Math source without an op) has no FFT of its own:
        // FFT_NEXT is not its
        let deferred = pace.defer_now && take.is_some();
        // compute overlap: the pending FFT keeps FFT_NEXT and the arena; this run's take waits
        // (FftWait)
        StartFft { take, deferred, overlap: pace.keep_next && deferred }
    }

    /// The plan of a run on record `gen` of `s` at the display window `win`.
    #[cfg_attr(target_os = "none", optimize(size))] // as `start`
    fn plan_run(
        &self,
        s: &Setup,
        gen: u32,
        win: Window,
        fft: &StartFft,
        decode: Option<scope_core::take::DecodeTake>,
        ms: u32,
    ) -> Result<Plan, &'static str> {
        // the arena's owner at the start (a dropped RAW result is gone): not free = no kept codes
        // (scope_core::take::Config). A deferred carrier is never busy: its FFT pops (and the
        // replay of their codes) own the arena, over a pending compute only once that is done
        // (FftWait).
        let arena_busy =
            !fft.deferred && self.res.arena_owner(self.active()) != scope_core::take::Owner::Free;
        let acq = s.acq();
        let measure_math = self.res.measures_math();
        // FFT-run measure thinning (8K too): the ages of the published values (Plan ignores them
        // without an FFT take)
        let meas_age = Some(self.res.meas_age(s, gen, ms));
        let cfg = scope_core::take::Config {
            display: win,
            depth: acq.depth.samples(),
            ch_on: acq.ch_on,
            measure: true,
            measure_math,
            fft: fft.take.map(|f| f.take),
            defer_compute: fft.deferred,
            arena_busy,
            decode,
            meas_age,
        };
        let mut plan = Plan::new(cfg).map_err(|e| match e {
            scope_core::take::Error::DepthBelowFft => "record shorter than the FFT",
            scope_core::take::Error::FftSourceOff => "FFT source channel off",
        })?;
        // the trigger lane's display read first: it finds the sub-sample crossing the other lane is
        // drawn with (trig_align). Math LPF: the display take reads the filter's window
        // (chan_math::display_read; spans::display_math draws it)
        if let Some(m) = self.res.math.of_run(s) {
            plan.set_display_read(scope_core::chan_math::display_read(&m, &win, &acq).0);
        }
        Ok(plan)
    }

    /// The FFT state of the run's take; no run holds the arena (`abort` in `start`), a kept result
    /// (no take) stays.
    #[cfg_attr(target_os = "none", optimize(size))] // as `start`
    fn install_fft(&mut self, s: &Setup, gen: u32, fft: &StartFft) {
        let Some(asked) = fft.take else { return };
        // FFT view: the view of this record when it is on with the same source / window and
        // an N the take holds (K8: N <= 8192, the fold merges bins)
        let view = self.res.view.cfg().filter(|c| {
            !asked.raw
                && c.on
                && c.source.draws(asked.take.source)
                && c.window == asked.window
                && scope_core::take::fft_take_of(c.points(), s.depth.samples())
                    == Some(asked.take.size)
        });
        if fft.overlap {
            self.res.fft_wait = Some(FftWait { asked, view });
            return;
        }
        let slot = if fft.deferred { self.res.take_next() } else { &mut self.res.fft };
        fft_state::install_state(slot, asked, view, s, gen);
    }

    /// Releases at once: a new start, a host read-out (preempts: Failed).
    pub fn abort<B: Bus>(&mut self, mut bus: B) {
        if self.outcome == Outcome::Running {
            self.outcome = Outcome::Failed(Fail::Preempted);
        }
        // its pops are incomplete (a run is dropped at Done): the deferred FFT has no full record.
        // A take still waiting (FftWait) has popped nothing: FFT_NEXT is the pending FFT of the run
        // before, which stays
        if self.res.end_wait(self.run.as_ref().is_some_and(|r| r.deferred)) {
            self.res.fft_next = None;
        }
        // an aborted plan is Release (claimed) then Done, so one release step ends the run
        if let Some(run) = self.run.as_mut() {
            run.plan.abort();
            if let step @ Step::Release = run.plan.current() {
                take::write_step(step, &mut bus, run.at, &mut run.claim);
            }
            self.run = None;
        }
    }
}
