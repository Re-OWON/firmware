//! The FFT state of the shadow runs: the FFT slots, pacing, the deferred compute (`compute_step`), the RAW store and
//! the FFT view trace drawing.

use super::*;

/// Fallback: the 8K FFT input codes of the run's own FFT take as the Timing replay source of its levels
/// lane (take::Plan::fft_codes_lane): arena element n (point n / 2, part n % 2) = code n sign-extended (Run::load,
/// raw_store alike). None unless the plan replays `lane` from them and they are still untouched: the arena is the run's
/// (Owner::Run of a run carrying the FFT, or Owner::DeferredFft of the run's own deferred take, not loaded yet:
/// compute_step runs only loaded ones) and the 8K FFT state of the take is there and not finished. The plan puts the
/// replay before compute step 0, which windows these codes in place.
/// Read only; the slice borrows `arena` (main loop only, inside a run: `poll`).
pub(super) fn fft_input_codes<'r>(arena: &'r Arena, plan: &Plan, deferred: bool, lane: Lane, res: &Results) -> Option<&'r [i16]> {
    const N: usize = FftSize::K8.n() as usize;
    const { assert!(N == 2 * ARENA_POINTS) };
    if !plan.replays_fft_codes(lane) {
        return None;
    }
    let owned = match res.arena_owner(true) {
        take::Owner::Run => !deferred,
        take::Owner::DeferredFft => deferred && res.next_phase == NextPhase::Taking,
        _ => false,
    };
    let input = (if deferred { res.fft_next.as_ref() } else { res.fft.as_ref() }).is_some_and(|f| f.take.size == FftSize::K8 && !f.done);
    (owned && input).then(|| &arena.as_flattened()[..N])
}

/// RAW run: the codes of read 0 into the arena as the FFT input record for `raw_page` (8K: arena point n / 2, part
/// n % 2 = code n, as `Run::load`; 16K: code n = byte n, 16384 = ARENA_BYTES, the pops of reads 1-3 are not stored).
#[inline(never)] // cold (test rows only): outside the fast-flash hot section (memory.x places fpgamap hot otherwise)
pub(super) fn raw_store(size: FftSize, first: usize, pops: &[u16], arena: &mut [[i16; 2]; ARENA_POINTS]) {
    let bytes = arena.as_flattened_mut();
    for (i, &v) in pops.iter().enumerate() {
        let n = first + i;
        let code = crate::meas_stream::code(v);
        match size {
            FftSize::K8 => bytes[n] = code as i16,
            FftSize::K16 => {
                let w = &mut bytes[n / 2];
                *w = (*w as u16 & !(0xFF << (8 * (n % 2)))) as i16 | ((code as u8 as i16) << (8 * (n % 2)));
            }
        }
    }
}

/// FFT shadow of a run: what was asked and the run state.
pub(super) struct FftState {
    pub(super) take: FftTake,
    pub(super) window: fft::Window,
    pub(super) run: fft_mcu::Run,
    /// FFT view (../docs/30-take-plan §6): the view config of the run (on, same source / window / N at the start; the
    /// run's fold = its start + zoom), and the marker column of the finished view.
    pub(super) view: Option<fft::Fft>,
    pub(super) view_marker: Option<usize>,
    /// RAW run (`SHADOW FFT <8|16> .. RAW`): the compute steps are skipped, the arena keeps the record's codes for
    /// `raw_page` (input of the host f64 reference of the device record); no spectrum, no view.
    pub(super) raw: bool,
    pub(super) done: bool,
    /// The acquisition setup of the record the result is from (FFT pacing: a kept result needs the same setup and `gen`).
    pub(super) setup: Setup,
    /// The record generation the result is from (SHADOWF? reports it, not the latest run's).
    pub(super) gen: u32,
    /// FFT pacing: the result of an earlier loop run kept through a run without the FFT take (no trace update; Done
    /// re-draws its view spans).
    pub(super) kept: bool,
}

/// Deferred FFT compute: a deferred 8K FFT or the last read (read 1) of a 16K FFT (take::Config::defer_compute,
/// take::Plan::deferred_read; 16K read 0 computes in its carrier's plan on FFT_NEXT), taken by a loop run while FFT holds a
/// keepable result of the same config (kept, so CH2 never blanks). `loaded` at the end of the replay of its input
/// codes (the levels lane's Timing, `load_next`; the run's later READY wait carries a compute step), else at its
/// run's Done; its last compute step (the publish) never runs before that Done (`Shadow::compute_pending`). Then `compute_step` (main.rs,
/// between run steps) runs its FFT_COMPUTE_STEPS across the next run, whose own deferred take waits for it (`FftWait`;
/// a run that skips the take carries none: take::Config::arena_busy); the finished result replaces FFT. Owns the arena from its run's first FFT pop until it finishes or is dropped (`start`
/// on a config change, `abort` of its run before Done, a view restart). Its phase = `NextPhase` (beside
/// FFT_NEXT, not wrapping it: the publish swaps FFT_NEXT into FFT in place, no FftState copy on the stack).

/// Phase of the deferred FFT (`Results::fft_next`): `Taking` = its carrier run pops the codes into the arena (16K: and computes read 0);
/// `Loaded` = the carrier has no reader of the arena codes left (its replay ended, or it reached Done),
/// `compute_step` runs compute step `step` next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NextPhase {
    Taking,
    Loaded { step: u8 },
}

/// FFT pacing decision of a run start (`Shadow::start`), pure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FftPace {
    /// The pending deferred FFT continues (else it is dropped).
    pub keep_next: bool,
    /// This run takes a new deferred FFT (FFT_NEXT; 16K: read 1's compute deferred, take::Plan::deferred_read).
    pub defer_now: bool,
    /// The last finished result stays shown (kept).
    pub keep_last: bool,
}

/// `keepable` = the last result is finished, non-RAW, of this setup / take / window, no view restart since;
/// `loaded_same` = a loaded deferred FFT of the same config is pending; `defer` = loop run with deferred compute;
/// `may_keep` = FftPacer lets this run skip the take.
/// A pending deferred FFT continues only for a loop run of its config over a keepable last result; a new one is
/// deferred when the pacer does not skip (8K and 16K), also over a pending one (`keep_next` and `defer_now`:
/// the run's take waits in `Results::fft_wait` until the pending compute is done, `FftWait`); the last result is
/// kept for any of the three (skip, pending, deferred).
pub(crate) fn fft_pace(keepable: bool, loaded_same: bool, defer: bool, may_keep: bool) -> FftPace {
    let keep_next = defer && keepable && loaded_same;
    let defer_now = keepable && defer && !may_keep;
    FftPace { keep_next, defer_now, keep_last: keepable && (may_keep || keep_next || defer_now) }
}

/// Compute overlap: the deferred take (8K or 16K) of a run started while the deferred FFT of the run
/// before it is still computing (`fft_pace`: keep_next and defer_now). That FFT owns the arena and FFT_NEXT until its
/// last compute step, so this take has no FftState yet: the run's display / measure takes run meanwhile (the fw
/// runs the pending compute steps in their READY waits), its first FFT Pop step waits until FFT_NEXT is free
/// (`Shadow::fft_pop_waits`; `poll` returns false, nothing is popped, the arena is not written) and then makes its
/// FftState there (`install_wait`). Dropped unused by the run's Done (a skipped FFT), an abort or the next start.
#[derive(Clone, Copy, Debug)]
pub(super) struct FftWait {
    pub(super) take: FftTake,
    pub(super) window: fft::Window,
    /// The view of the run's record as captured at its start (`fft_state`).
    pub(super) view: Option<fft::Fft>,
}

/// The FftState of a new take: `view` = the FFT view of this record (../docs/30-take-plan §6; the caller filtered it
/// by source / window / size); columns always in the docs/45 power-code units (SHADOWF? codes), fold = start + zoom
/// (start clamped by Fold).
pub(super) fn fft_state(take: FftTake, window: fft::Window, view: Option<fft::Fft>, raw: bool, s: &Setup, gen: u32) -> FftState {
    let fold = view.map_or(fft_mcu::Fold::default(), |c| fft_mcu::Fold { start: c.start_bin, zoom: c.zoom.min(3) });
    FftState { take, window, run: fft_mcu::Run::view(take.size, window, fold, true).with_size_shift(view.map_or(0, |c| c.size.shift())), view,
               view_marker: None, raw, done: false, setup: *s, gen, kept: false }
}

/// `slot` (FFT or FFT_NEXT) = a new FftState, built in this own frame: `Shadow::start` stays <= 1 KB (stack_frames.sh;
/// two inlined `fft_state` temporaries made it 1060 B at e44d13658).
#[inline(never)]
pub(super) fn install_state(slot: &mut Option<FftState>, take: FftTake, window: fft::Window, view: Option<fft::Fft>, raw: bool, s: &Setup, gen: u32) {
    *slot = Some(fft_state(take, window, view, raw, s, gen));
}

/// The waiting take of the active run (`FftWait`) becomes FFT_NEXT (phase Taking): called by the run's first FFT Pop
/// step once the pending compute has left FFT_NEXT. Own frame (the FftState is not built in poll's).
#[inline(never)]
pub(super) fn install_wait(res: &mut Results, s: &Setup, gen: u32) {
    if let Some(w) = res.fft_wait.take() {
        res.fft_next = Some(fft_state(w.take, w.window, w.view, false, s, gen));
        res.next_phase = NextPhase::Taking;
    }
}

/// FFT_NEXT of the active carrier turns Loaded (compute step 0 next): its 8K codes are complete and nothing of the
/// run reads them any more (the end of the replay of the FFT input codes, or Done). Only from Taking: a take loaded
/// at its replay keeps the compute steps it ran since.
pub(super) fn load_next(res: &mut Results) {
    if res.fft_next.is_some() && res.next_phase == NextPhase::Taking {
        res.next_phase = NextPhase::Loaded { step: 0 };
    }
}

/// FFT shadow result of the last finished run.
#[derive(Clone, Copy, Debug)]
pub struct FftShadow {
    /// The record generation of the result (a kept result is older than the latest run).
    pub gen: u32,
    /// FFT pacing: kept from an earlier loop run (this run had no FFT take).
    pub kept: bool,
    pub take: FftTake,
    pub window: fft::Window,
    pub spectrum: Spectrum,
    /// FFT view of the run (../docs/30-take-plan §6): the view config + the marker column; its spans = CH2 of `spans()`.
    pub view: Option<(fft::Fft, Option<usize>)>,
}

/// The summary of the newest finished FFT run (`SHADOWF?` without a page, as `LatestMeas` for the measure results):
/// published at the same Done as `LatestMeas` (so it is valid by that one's setup and record generation, no copy of
/// them here: AcqState size), also while a later run is Running (its FFT slot is already the new run's). The columns
/// (pages) stay run-bound: `Shadow::fft_with`.
#[derive(Clone, Copy, Debug)]
pub struct LatestFft {
    /// The record generation of the FFT result (a kept result is older than its run).
    pub gen: u32,
    pub kept: bool,
    pub take: FftTake,
    pub window: fft::Window,
    pub peak_bin: u16,
    pub peak_code: i16,
    /// The FFT view config as captured by the run + the marker column; `Shadow::latest_fft` applies the drawn config.
    pub view: Option<(fft::Fft, Option<usize>)>,
}

impl<'a> Shadow<'a> {
    /// Deferred FFT compute: a loaded deferred FFT has compute steps left (main.rs runs them between run steps).
    /// Not the last step (the publish) of the active run's own take, loaded early at its replay's end: that one waits
    /// for the run's Done (a failed / aborted carrier leaves no FFT result; one FFT per finished run).
    pub fn compute_pending(&self) -> bool {
        match self.res.next_phase {
            NextPhase::Loaded { step } if self.res.fft_next.is_some() => step + 1 < FFT_COMPUTE_STEPS || !self.carries_next(),
            _ => false,
        }
    }

    /// FFT_NEXT is the take of the active run (a deferred carrier past its FftWait), not the pending FFT of the run
    /// before.
    pub(super) fn carries_next(&self) -> bool {
        self.res.fft_wait.is_none() && self.run.as_ref().is_some_and(|r| r.deferred)
    }

    /// Compute overlap: the active run stands at its first FFT Pop step and its take still waits for the pending
    /// deferred compute (`FftWait`): `poll` does nothing until the compute left FFT_NEXT, so the fw runs a compute
    /// step every pass (as with no run active).
    pub fn fft_pop_waits(&self) -> bool {
        self.res.fft_wait.is_some() && self.res.fft_next.is_some()
            && self.run.as_ref().is_some_and(|r| matches!(r.plan.current(), Step::Pop { purpose: Purpose::Fft, .. }))
    }

    /// The active run stands at a READY wait (the FPGA prepares the read; the fw may run a pending deferred compute
    /// step in this pass: app::shadow_loop::compute_in_wait).
    pub fn ready_wait(&self) -> bool {
        self.run.as_ref().is_some_and(|r| r.plan.current() == Step::WaitReady)
    }

    /// Deferred FFT compute: one compute step of the loaded deferred FFT (no FPGA access: arena + Run only, so it runs
    /// while another run holds the readout). The last step publishes it: the FFT view trace update (the same as a
    /// fresh result at Done), then FFT = it with kept set (no further trace update; the next run's Done
    /// draws its view spans + marker from the trace). A view restart meanwhile drops it (the old result stays until
    /// `start` drops that too).
    /// Not inlined: main.rs is in the fast-flash section (memory.x); this dispatcher calls fpgamap's (fast) compute.
    #[inline(never)]
    pub fn compute_step(&mut self, setup: Option<&Setup>) {
        if !self.compute_pending() {
            return;
        }
        let active = self.active();
        // fft_next owns the arena (a run's FFT pops wait while it is pending: FftWait; no kept codes: arena_busy)
        let (res, bufs) = (&mut self.res, &mut *self.bufs);
        let next = &mut res.fft_next;
        let NextPhase::Loaded { step } = &mut res.next_phase else { return };
        let Some(f) = next.as_mut() else { return };
        // a view restart or a setup change (no old-setup spectrum into the trace) drops it
        if res.view_restart || setup != Some(&f.setup) {
            *next = None;
            return;
        }
        // the deferred read: the last one (16K read 1; Run keeps read 0's columns, peak and exponents)
        f.run.compute(f.take.size.reads() - 1, *step, &mut *self.arena);
        *step += 1;
        if *step < FFT_COMPUTE_STEPS {
            return;
        }
        if let Some(cfg) = f.view {
            // view_restart is false here (a restart dropped the deferred FFT above)
            update_view_trace(&mut bufs.view_trace, &mut res.view_last, &mut res.view_restart, &mut res.fft_view, &cfg, f);
            // no run follows yet (loop gated): the CH2 spans + marker of the new result now, as the kept Done
            // path does; a running run draws them at its Done
            if let (false, Outcome::Spans { setup, .. }) = (active, self.outcome) {
                f.view_marker = draw_view(&bufs.view_trace, bufs.frame.redraw(), &cfg, res.fft_view.as_ref(), &setup);
                // The redrawn lane is held as a new displayed lane 1 (frozen: shown only)
                if !setup.xy && !cfg.source.is_both() {
                    let fft = fft_view::drawn_key(&cfg, res.fft_view.as_ref());
                    bufs.hold.redraw_lane1(&mut bufs.frame.redraw()[1], fft);
                }
                // lane 1 of the finished frame changed: upload it again
                bufs.frame.finished(!setup.xy);
            }
        }
        (f.done, f.kept) = (true, true);
        core::mem::swap(&mut res.fft, next);
        *next = None;
    }
}

/// The FFT view trace update of a fresh finished result `f` with view `cfg` (poll's Done, the deferred publish in
/// `Shadow::compute_step`): a trace-settings change since the last update (`last`) or a pending view `restart` restarts
/// both traces (the flag is consumed), then the trace of `f`'s take gets its columns and peak; `last` = `cfg` and the
/// live CH1+CH2 view config turns to the other channel (`next_turn`).
pub(super) fn update_view_trace(traces: &mut [Trace; 2], last: &mut Option<fft::Fft>, restart: &mut bool, live: &mut Option<fft::Fft>,
                                cfg: &fft::Fft, f: &FftState) {
    if *restart || last.map_or(true, |l| fft_view::restarts(&l, cfg)) {
        traces.iter_mut().for_each(Trace::restart);
    }
    *restart = false;
    let trace = &mut traces[view_index(cfg, &f.take)];
    trace.update(f.run.cols(), cfg.mode, cfg.avg_k);
    trace.set_peak(f.run.peak_dbfs());
    trace.set_offset(f.run.fpga_code_offset());
    *last = Some(*cfg);
    next_turn(live, cfg);
}

/// The trace a finished run of `take` updates: the take's channel with CH1+CH2, else trace 0 (the CH2 lane's).
pub(super) fn view_index(cfg: &fft::Fft, take: &FftTake) -> usize {
    (cfg.source.is_both() && take.source.ch2()) as usize
}

/// After a finished fresh FFT run of a CH1+CH2 view the next take is the other channel's (the live view config
/// only: set_fft_view is not called, no trace restart).
pub(super) fn next_turn(live: &mut Option<fft::Fft>, ran: &fft::Fft) {
    if let Some(v) = live.as_mut().filter(|v| ran.source.is_both() && v.source.is_both()) {
        *v = v.next_turn();
    }
}

/// The FFT view into the finished frame: lane 1 = the trace (docs/45 §5); with CH1+CH2 lane 0 = the
/// CH1 trace and lane 1 the CH2 trace, an off channel's lane EMPTY. Returns the marker column.
#[inline(never)]
pub(super) fn draw_view(traces: &[Trace; 2], frame: &mut crate::spans::Frame, cfg: &fft::Fft, live: Option<&fft::Fft>, s: &Setup) -> Option<usize> {
    let drawn = fft_view::drawn_cfg(cfg, live);
    if drawn.source.is_both() {
        return fft_view::view_spans_both(traces, &drawn, [s.ch[0].on, s.ch[1].on], frame);
    }
    fft_view::view_spans(&traces[0], &drawn, &mut frame[1])
}
