//! The FFT state of the take runs: the FFT slots, pacing, the deferred compute (`compute_step`),
//! the RAW store and the FFT view trace drawing.

use super::*;

/// Fallback: the 8K FFT input codes of the run's own FFT take as the Timing replay source of its
/// levels lane (scope_core::take::Plan::fft_codes_lane): arena element n (point n / 2, part n % 2)
/// = code n sign-extended (Run::load, debug_reads::raw_store alike). None unless the plan replays
/// `lane` from them and they are still untouched: the arena is the run's (Owner::Run of a run
/// carrying the FFT, or Owner::DeferredFft of the run's own deferred take, not loaded yet:
/// compute_step runs only loaded ones) and the 8K FFT state of the take is there and not finished.
/// The plan puts the replay before compute step 0, which windows these codes in place. Read only;
/// the slice borrows `arena` (main loop only, inside a run: `poll`).
pub(super) fn fft_input_codes<'r>(
    arena: &'r Arena,
    plan: &Plan,
    deferred: bool,
    lane: Lane,
    res: &Results,
) -> Option<&'r [i16]> {
    const N: usize = FftSize::K8.n() as usize;
    const { assert!(N == 2 * ARENA_POINTS) };
    if !plan.replays_fft_codes(lane) {
        return None;
    }
    let owned = match res.arena_owner(true) {
        scope_core::take::Owner::Run => !deferred,
        scope_core::take::Owner::DeferredFft => deferred && res.next_loaded().is_none(),
        _ => false,
    };
    let input = (if deferred { res.fft_next.as_ref() } else { res.fft.as_ref() })
        .is_some_and(|f| f.asked.take.size == FftSize::K8 && !f.done);
    (owned && input).then(|| &arena.as_flattened()[..N])
}

/// run FFT of a run: what was asked and the run state.
pub(super) struct FftState {
    /// RAW run (`SHADOW FFT <8|16> .. RAW`): the compute steps are skipped, the arena keeps the
    /// record's codes for `raw_page` (input of the host f64 reference of the device record); no
    /// spectrum, no view.
    pub(super) asked: fft::FftRequest,
    pub(super) run: fft_mcu::Run,
    /// FFT view: the view config of the run (on, same source / window / N at the start; the run's
    /// fold = its start + zoom), and the marker column of the finished view.
    pub(super) view: Option<fft::Fft>,
    pub(super) view_marker: Option<u16>,
    pub(super) done: bool,
    /// The acquisition setup of the record the result is from (FFT pacing: a kept result needs the
    /// same setup and `gen`).
    pub(super) setup: Setup,
    /// The record generation the result is from (SHADOWF? reports it, not the latest run's).
    pub(super) gen: u32,
    /// FFT pacing: the result of an earlier loop run kept through a run without the FFT take (no
    /// trace update; Done re-draws its view spans).
    pub(super) kept: bool,
    /// The signal the samples of the take are cut in.
    too_large: Option<TooLarge>,
}

impl FftState {
    /// A RAW run; only the debug commands ask for one.
    #[inline(always)] // on the hot path of `TakeRunner::poll`
    pub(super) fn is_raw(&self) -> bool {
        cfg!(feature = "debug-cmds") && self.asked.raw
    }

    /// The samples of a pop step of the take have [CH1, CH2] of the source at the rail, the Math
    /// points of it at an end of the code span (`Popped::math_clipped`).
    #[inline(always)] // on the hot path of `TakeRunner::poll`
    pub(super) fn found_too_large(&mut self, found: [bool; 3]) {
        for (signal, _) in TooLarge::ALL.into_iter().zip(found).filter(|(_, cut)| *cut) {
            self.too_large = Some(self.too_large.map_or(signal, |before| before.min(signal)));
        }
    }

    /// The summary of a finished run, its view config as captured; None = not done, or RAW.
    #[inline] // its callers are cold, `Run::peak` and the copies are small
    pub(super) fn summary(&self) -> Option<LatestFft> {
        if !self.done || self.is_raw() {
            return None;
        }
        let fft::Peak { bin: peak_bin, code: peak_code, .. } = self.run.peak();
        Some(LatestFft {
            gen: self.gen,
            kept: self.kept,
            take: self.asked.take,
            window: self.asked.window,
            peak_bin,
            peak_code,
            view: self.view.map(|c| (c, self.view_marker)),
        })
    }

    /// The result of a take as `asked` (its window, RAW) on record `gen` of `setup`; a RAW run is
    /// taken anew each time. The whole setup counts: a pan of a held record changes its h_pos
    /// without a new generation, and the take is then of another part.
    #[inline(never)] // two calls in `TakeRunner::start`
    #[cfg_attr(target_os = "none", optimize(size))]
    pub(super) fn is_of(&self, setup: Option<&Setup>, gen: u32, asked: fft::FftRequest) -> bool {
        !self.is_raw()
            && !asked.raw
            && Some(&self.setup) == setup
            && self.gen == gen
            && asked == self.asked
    }
}

// Deferred FFT compute: a deferred 8K FFT or the last read (read 1) of a 16K FFT
// (scope_core::take::Config::defer_compute, scope_core::take::Plan::deferred_read; 16K read 0
// computes in its carrier's plan on FFT_NEXT), taken by a loop run while FFT holds a keepable
// result of the same config (kept, so CH2 never blanks). `loaded` at the end of the replay of its
// input codes (the levels lane's Timing, `load_next`; the run's later READY wait carries a compute
// step), else at its run's Done; its last compute step (the publish) never runs before that Done
// (`TakeRunner::compute_pending`). Then `compute_step` (the fw pass `timed_step`, between run
// steps) runs its `ComputeStep`s across the next run, whose own deferred take waits for it
// (`FftWait`; a run that skips the take carries none: scope_core::take::Config::arena_busy); the
// finished result replaces FFT. Owns the arena from its run's first FFT pop until it finishes or is
// dropped (`start` on a config change, `abort` of its run before Done, a view restart). Its phase =
// `NextPhase` (beside FFT_NEXT, not wrapping it: the publish swaps FFT_NEXT into FFT in place, no
// FftState copy on the stack).

/// Phase of the deferred FFT (`Results::fft_next`): `Taking` = its carrier run pops the codes into
/// the arena (16K: and computes read 0); `Loaded` = the carrier has no reader of the arena codes
/// left (its replay ended, or it reached Done), `compute_step` runs compute step `step` next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NextPhase {
    Taking,
    Loaded { step: ComputeStep },
}

/// FFT pacing decision of a run start (`TakeRunner::start`), pure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FftPace {
    /// The pending deferred FFT continues (else it is dropped).
    pub keep_next: bool,
    /// This run takes a new deferred FFT (FFT_NEXT; 16K: read 1's compute deferred,
    /// scope_core::take::Plan::deferred_read).
    pub defer_now: bool,
    /// The last finished result stays shown (kept).
    pub keep_last: bool,
}

/// `keepable` = the last result is finished, non-RAW, of this setup / take / window, no view
/// restart since; `loaded_same` = a loaded deferred FFT of the same config is pending; `defer` =
/// loop run with deferred compute; `may_keep` = FftPacer lets this run skip the take. A pending
/// deferred FFT continues only for a loop run of its config over a keepable last result; a new one
/// is deferred when the pacer does not skip (8K and 16K), also over a pending one (`keep_next` and
/// `defer_now`: the run's take waits in `Results::fft_wait` until the pending compute is done,
/// `FftWait`); the last result is kept for any of the three (skip, pending, deferred).
///
/// HYPOTHESIS: a CH1+CH2 FFT view never paces or defers; a run of such a view that keeps or defers
/// proves it wrong (`same` needs an equal take and the source alternates per run, so every run
/// computes inside the run).
pub(crate) fn fft_pace(keepable: bool, loaded_same: bool, defer: bool, may_keep: bool) -> FftPace {
    let keep_next = defer && keepable && loaded_same;
    let defer_now = keepable && defer && !may_keep;
    FftPace { keep_next, defer_now, keep_last: keepable && (may_keep || keep_next || defer_now) }
}

/// Compute overlap: the deferred take (8K or 16K) of a run started while the deferred FFT of the
/// run before it is still computing (`fft_pace`: keep_next and defer_now). That FFT owns the arena
/// and FFT_NEXT until its last compute step, so this take has no FftState yet: the run's display /
/// measure takes run meanwhile (the fw runs the pending compute steps in their READY waits), its
/// first FFT Pop step waits until FFT_NEXT is free (`TakeRunner::pop_waits_for_compute`; `poll`
/// returns false, nothing is popped, the arena is not written) and then makes its FftState there
/// (`install_wait`). Dropped unused by the run's Done (a skipped FFT), an abort or the next start.
#[derive(Clone, Copy, Debug)]
pub(super) struct FftWait {
    pub(super) asked: fft::FftRequest,
    /// The view of the run's record as captured at its start (`fft_state`).
    pub(super) view: Option<fft::Fft>,
}

/// The FftState of a new take: `view` = the FFT view of this record (the take plan; the caller
/// filtered it by source / window / size); columns always in power-code units (SHADOWF? codes),
/// fold = start + zoom (start clamped by Fold).
#[inline(never)] // two callers: one copy
#[cfg_attr(target_os = "none", optimize(size))] // once per finished run
pub(super) fn fft_state(
    asked: fft::FftRequest,
    view: Option<fft::Fft>,
    s: &Setup,
    gen: u32,
) -> FftState {
    let fold = view.map_or(fft_mcu::Fold::default(), |c| fft_mcu::Fold {
        start: c.start_bin,
        zoom: c.zoom.min(3),
    });
    FftState {
        asked,
        run: fft_mcu::Run::view_shifted(
            asked.take.size,
            asked.window,
            fold,
            view.map_or(fft::Size::K8, |c| c.size),
            FftSize::K8.samples_of(s.depth.samples()).unwrap_or(FftSize::K8.n()),
        ),
        view,
        view_marker: None,
        done: false,
        setup: *s,
        gen,
        kept: false,
        too_large: None,
    }
}

/// `slot` (FFT or FFT_NEXT) = a new FftState, built in this own frame: `TakeRunner::start` stays <=
/// 1 KB (the stack guard limit): two inlined `fft_state` temporaries would push its frame over.
#[inline(never)]
pub(super) fn install_state(
    slot: &mut Option<FftState>,
    asked: fft::FftRequest,
    view: Option<fft::Fft>,
    s: &Setup,
    gen: u32,
) {
    *slot = Some(fft_state(asked, view, s, gen));
}

/// The transitions of the deferred FFT (`fft_next`, `next_phase`, `fft_wait`). Outside: a start
/// sets or clears the wait, a start or a failed run drops FFT_NEXT, `TakeRunner::compute_step`
/// counts its steps.
impl Results {
    /// The slot of a new deferred take: FFT_NEXT in phase Taking.
    pub(super) fn take_next(&mut self) -> &mut Option<FftState> {
        self.next_phase = NextPhase::Taking;
        &mut self.fft_next
    }

    /// The waiting take of the active run (`FftWait`) becomes FFT_NEXT (phase Taking): called by
    /// the run's first FFT Pop step once the pending compute has left FFT_NEXT. Own frame (the
    /// FftState is not built in poll's).
    #[inline(never)]
    pub(super) fn install_wait(&mut self, s: &Setup, gen: u32) {
        if let Some(w) = self.fft_wait.take() {
            *self.take_next() = Some(fft_state(w.asked, w.view, s, gen));
        }
    }

    /// FFT_NEXT of the active carrier turns Loaded (compute step 0 next): its 8K codes are complete
    /// and nothing of the run reads them any more (the end of the replay of the FFT input codes, or
    /// Done). Only from Taking: a take loaded at its replay keeps the compute steps it ran since.
    pub(super) fn load_next(&mut self) {
        if self.fft_next.is_some() && self.next_phase == NextPhase::Taking {
            self.next_phase = NextPhase::Loaded { step: ComputeStep::Pre };
        }
    }

    /// The compute step a loaded FFT_NEXT runs next; None = no FFT_NEXT, or its codes are not
    /// complete.
    pub(super) fn next_loaded(&self) -> Option<ComputeStep> {
        match self.next_phase {
            NextPhase::Loaded { step } if self.fft_next.is_some() => Some(step),
            _ => None,
        }
    }

    /// The Math read of a run waits: it takes span lane 2 from the last finished frame, which then
    /// cannot be drawn again (`FrameUpload::redraw`) before the run is Done, and never if a host
    /// read-out ends the run without a further trigger. A spectrum published meanwhile would have
    /// its numbers beside the trace of the one before. A loaded FFT_NEXT is that of the run before:
    /// a run loads its own take only behind its display read.
    pub(super) fn math_read_waits(&self) -> bool {
        self.next_loaded().is_some()
    }

    /// The end of a run (`deferred` = it carried a deferred take): says whether FFT_NEXT is its own
    /// take. A take that never left FftWait popped nothing and is dropped here: FFT_NEXT is then
    /// still the pending FFT of the run before, whose compute goes on.
    pub(super) fn end_wait(&mut self, deferred: bool) -> bool {
        deferred && self.fft_wait.take().is_none()
    }

    /// The computed FFT_NEXT becomes the shown result, with kept set. In place (swap): no FftState
    /// copy on the stack.
    pub(super) fn publish_next(&mut self) {
        if let Some(f) = self.fft_next.as_mut() {
            (f.done, f.kept) = (true, true);
            core::mem::swap(&mut self.fft, &mut self.fft_next);
            self.fft_next = None;
        }
    }
}

/// run FFT result of the last finished run (`TakeRunner::fft`).
#[derive(Clone, Copy, Debug)]
pub struct RunFft<'a> {
    /// The run's summary; its view is the config as drawn now, its spans = CH2 of `spans()`.
    pub summary: LatestFft,
    /// The power code per view column (`fft_mcu::Spectrum::cols`).
    pub cols: &'a [i16; fft_mcu::COLUMNS],
}

/// The summary of the newest finished FFT run (`SHADOWF?` without a page, as `LatestMeas` for the
/// measure results): published at the same Done as `LatestMeas` (so it is valid by that one's setup
/// and record generation, no copy of them here: AcqState size), also while a later run is Running
/// (its FFT slot is already the new run's). The columns (pages) stay run-bound: `TakeRunner::fft`.
#[derive(Clone, Copy, Debug)]
pub struct LatestFft {
    /// The record generation of the FFT result (a kept result is older than its run).
    pub gen: u32,
    /// FFT pacing: kept from an earlier loop run (this run had no FFT take).
    pub kept: bool,
    pub take: FftTake,
    pub window: fft::Window,
    /// The peak as `fft_mcu::Spectrum` has it.
    pub peak_bin: u16,
    pub peak_code: i16,
    /// The FFT view config as captured by the run + the marker column; `TakeRunner::latest_fft`
    /// applies the drawn config.
    pub view: Option<(fft::Fft, Option<u16>)>,
}

impl LatestFft {
    /// The peak bin in points of the take (rate / N each), or of a view of fewer points: a 16K view
    /// of the 8K take counts half bins.
    pub fn peak_bin_of_take(&self) -> u16 {
        let half_bins = self.view.is_some_and(|(v, _)| v.points() > u32::from(self.take.size.n()));
        self.peak_bin >> u8::from(half_bins)
    }
}

/// The signal of a spectrum that goes past the end of its range, so that its peaks are not those of
/// the signal. Of several the first one is named.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum TooLarge {
    Ch1,
    Ch2,
    Math,
}

impl TooLarge {
    const ALL: [TooLarge; 3] = [TooLarge::Ch1, TooLarge::Ch2, TooLarge::Math];
}

impl<'a> TakeRunner<'a> {
    /// Deferred FFT compute: a loaded deferred FFT has compute steps left (the fw pass `timed_step`
    /// runs them between run steps). Not the last step (the publish) of the active run's own take,
    /// loaded early at its replay's end: that one waits for the run's Done (a failed / aborted
    /// carrier leaves no FFT result; one FFT per finished run).
    pub fn compute_pending(&self) -> bool {
        self.res.next_loaded().is_some_and(|step| step.next().is_some() || !self.carries_next())
    }

    /// FFT_NEXT is the take of the active run (a deferred carrier past its FftWait), not the
    /// pending FFT of the run before.
    pub(super) fn carries_next(&self) -> bool {
        self.res.fft_wait.is_none() && self.run.as_ref().is_some_and(|r| r.deferred)
    }

    /// Compute overlap: the active run stands at a Pop step that waits for the pending deferred FFT
    /// of the run before: its first FFT Pop step for FFT_NEXT (`FftWait`), its Math read for span
    /// lane 2 (`Results::math_read_waits`). `poll` does nothing until that compute has ended, so
    /// the fw runs a compute step every pass (as with no run active).
    pub fn pop_waits_for_compute(&self) -> bool {
        self.run.as_ref().is_some_and(|r| match r.plan.current() {
            Step::Pop { purpose: Purpose::Fft, .. } => {
                self.res.fft_wait.is_some() && self.res.fft_next.is_some()
            }
            Step::Pop { purpose: Purpose::Display, .. } => {
                self.res.math_read_waits() && self.res.math.of_run(&r.setup).is_some()
            }
            _ => false,
        })
    }

    /// The active run stands at a READY wait (the FPGA prepares the read; the fw may run a pending
    /// deferred compute step in this pass: app::take_loop::compute_in_wait).
    pub fn ready_wait(&self) -> bool {
        self.run.as_ref().is_some_and(|r| r.plan.current() == Step::WaitReady)
    }

    /// Deferred FFT compute: one compute step of the loaded deferred FFT (no FPGA access: arena +
    /// Run only, so it runs while another run holds the readout). The last step publishes it: the
    /// FFT view trace update (the same as a fresh result at Done) and the last finished frame with
    /// it, then FFT = it with kept set (no further trace update; the next run's Done draws its view
    /// spans + marker from the trace). A view restart meanwhile drops it (the old result stays
    /// until `start` drops that too). Not inlined: its caller (fw pass `timed_step`) is placed
    /// apart from fpgamap by memory.x; this dispatcher calls fpgamap's (fast) compute.
    #[inline(never)]
    pub fn compute_step(&mut self, setup: Option<&Setup>) {
        if !self.compute_pending() {
            return;
        }
        // fft_next owns the arena (a run's FFT pops wait while it is pending: FftWait; no kept
        // codes: arena_busy)
        let (res, bufs) = (&mut self.res, &mut *self.bufs);
        let NextPhase::Loaded { step } = &mut res.next_phase else { return };
        let Some(f) = res.fft_next.as_mut() else { return };
        // a view restart or a setup change (no old-setup spectrum into the trace) drops it
        if res.view.restarts() || setup != Some(&f.setup) {
            res.fft_next = None;
            return;
        }
        // the deferred read: the last one (16K read 1; Run keeps read 0's columns, peak and
        // exponents)
        let read = f.asked.take.size.reads() - 1;
        f.run.compute(read, *step, &mut *self.arena, &mut bufs.fft_lines);
        if let Some(next) = step.next() {
            *step = next;
            return;
        }
        let view = f.view;
        if let Some(cfg) = view {
            // no restart is pending here (it dropped the deferred FFT above)
            res.view.update(&mut bufs.view_trace, &bufs.fft_lines, &cfg, f);
            bufs.hold.new_spectrum();
        }
        res.publish_next();
        if view.is_some() {
            let probe = res.math.probe;
            redraw_spectrum(res, bufs, probe);
        }
    }

    /// Once per pass, before `upload_spans`: `probe` = the probe factors of the channels, as set
    /// now. A change of them or of what `fft_view::drawn_cfg` takes from the set view is drawn into
    /// the last finished frame: its label has the change at once.
    #[inline]
    pub fn follow_view(&mut self, probe: [u16; 2]) {
        if self.res.view.changed || probe != self.res.math.probe {
            follow_change(&mut self.res, self.bufs, probe);
        }
    }

    /// The finished frame has a spectrum. Without one (a record that can have no FFT, or no take
    /// since the view was set) `fft_traces` hold one of an earlier record, which is not shown,
    /// answered or exported.
    pub fn has_spectrum(&self) -> bool {
        self.res.view.in_frame
    }

    /// The signal the spectrum on the screen is cut in.
    pub fn fft_too_large(&self) -> Option<TooLarge> {
        self.shown_setup().filter(|_| self.has_spectrum()).and_then(|s| self.res.view.too_large(s))
    }

    /// The peaks of the spectrum on the screen.
    pub fn fft_shown_peaks(&self) -> &ShownPeaks {
        if self.has_spectrum() { &self.bufs.peaks } else { &ShownPeaks::EMPTY }
    }

    /// The view and the setup of the spectrum in the finished frame, the pair `fft_traces` are read
    /// with: a changed view or setup is theirs from the next finished run on, which without a
    /// trigger may never come. With the view off or no spectrum there: the set view over `live`.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))]
    pub fn drawn_view<'s>(&'s self, live: &'s Setup) -> (fft::Fft, &'s Setup) {
        let view = &self.res.view;
        let set = view.cfg.as_ref().unwrap_or(&fft::Fft::DEFAULT);
        let (of, setup) = match (&view.last, self.shown_setup()) {
            (Some(last), Some(shown)) if self.has_spectrum() && set.on => (last, shown),
            _ => (set, live),
        };
        (view.drawn(of), setup)
    }

    /// The two FFT view traces: the last spectrum, also while the frame has none
    /// (`has_spectrum`).
    pub fn fft_traces(&self) -> &[Trace; 2] {
        &self.bufs.view_trace
    }

    /// The peak (bin, dBFS code) of each CH1+CH2 view trace (None = no run of that trace since its
    /// restart, or no spectrum in the frame); the per-spectrum peak read-out
    /// (ui::fft_label::FftLabel::with_lanes, `FFT?`).
    #[inline(never)]
    pub fn fft_lane_peaks(&self) -> [Option<fft::Peak>; 2] {
        [0, 1].map(|i| self.bufs.view_trace[i].peak().filter(|_| self.has_spectrum()))
    }
}

/// `TakeRunner::follow_view` after a change. The probe of the runs (`MathChoice`) is a new one only
/// from the next start on, so it is compared by the place of the lanes it gives.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
fn follow_change(res: &mut Results, bufs: &mut TakeRunBufs, probe: [u16; 2]) {
    let view = &res.view;
    let of = view.last.as_ref().zip(res.latest_meas.as_ref());
    let shows = view.in_frame && view.cfg.is_some_and(|c| c.on);
    let Some((cfg, l)) = of.filter(|_| shows) else { return };
    let moved = fft_view::lanes_lower(&view.drawn(cfg), &l.setup, probe) != view.lower;
    // refused by the Math read of the active run: asked again until its Done has drawn
    if (view.changed || moved) && redraw_spectrum(res, bufs, probe) {
        bufs.view_key = bufs.view_key.changed();
    }
}

/// The last finished frame gets the last spectrum as set now, as Done draws a kept one: an active
/// run may wait for a trigger that never comes. false = not drawn.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
fn redraw_spectrum(res: &mut Results, bufs: &mut TakeRunBufs, probe: [u16; 2]) -> bool {
    let of = res.view.last.zip(res.latest_meas.as_ref()).filter(|_| res.view.in_frame);
    let Some((cfg, LatestMeas { setup, .. })) = of else { return false };
    let Some(frame) = bufs.frame.redraw(!setup.xy) else { return false };
    let marker = res.view.draw(&bufs.view_trace, frame, &cfg, setup, probe);
    // The redrawn lane is held as a new displayed lane 1 (frozen: shown only)
    if !setup.xy && !cfg.source.is_both() {
        bufs.hold.redraw_lane1(&mut frame[1], res.view.drawn_key(&cfg));
    }
    done::colour_peaks(res, bufs, &cfg, setup);
    if let Some(f) = res.fft.as_mut().filter(|f| f.done) {
        f.view_marker = marker;
    }
    true
}

/// The FFT view config across take runs. The two traces are > 1 KB, so they are in `TakeRunBufs`
/// (`view_trace`) and passed in: trace 0 = the drawn channel's, or CH1's of a CH1+CH2 view, trace 1
/// = CH2's of that view.
pub(super) struct ViewState {
    /// Config of the last trace update (a change of the trace settings restarts both traces,
    /// fft_view::restarts).
    last: Option<fft::Fft>,
    /// Since the last trace update `set` touched the trace settings, `ran_on` found another signal
    /// or `restart` was asked: the next one restarts the traces.
    restart: bool,
    /// First record sample of the last trace update's take (`Plan::fft_start`).
    first_sample: u16,
    /// The config set by the fw (console FFT / FFT view); None = not set since boot.
    cfg: Option<fft::Fft>,
    /// The finished frame has the lanes of `draw`.
    pub(super) in_frame: bool,
    /// `FftState::too_large` of the last update of each trace.
    too_large: [Option<TooLarge>; 2],
    /// `fft_view::lanes_lower` of the last `draw`.
    pub(super) lower: [u16; 2],
    /// Since the last `draw` a field was set that `fft_view::drawn_cfg` takes from `cfg`.
    changed: bool,
}

impl ViewState {
    pub(super) const fn new() -> Self {
        ViewState {
            last: None,
            restart: false,
            first_sample: 0,
            cfg: None,
            in_frame: false,
            too_large: [None; 2],
            lower: [0; 2],
            changed: false,
        }
    }

    pub(super) fn cfg(&self) -> Option<fft::Fft> {
        self.cfg
    }

    pub(super) fn set(&mut self, f: &fft::Fft) {
        self.restart |= self.cfg.is_none_or(|p| fft_view::restarts(&p, f));
        // also while the view is off: the frame is compared with it when it is on again
        let live = |c: &fft::Fft| (c.marker, c.peaks, c.unit, c.ref_code, c.gain);
        self.changed |= self.cfg.is_none_or(|p| live(&p) != live(f));
        self.cfg = Some(*f);
    }

    /// The next trace update restarts the traces.
    pub(super) fn restart(&mut self) {
        self.restart = true;
    }

    pub(super) fn restarts(&self) -> bool {
        self.restart
    }

    /// A start with the view off ends the restart (the results from before it are dropped): no
    /// trace consumes it (`update` runs only for a result with a view), and left set it would keep
    /// every later run from keeping or deferring its FFT. The traces still restart when the view
    /// comes back (`set`: `on` is a `fft_view::restarts` key).
    pub(super) fn end_restart_if_off(&mut self) {
        self.restart &= self.cfg.is_some_and(|c| c.on);
    }

    /// The next trace update is of a take from record sample `first` on: another part of a held
    /// record starts Average and Max hold anew. Not asked for a deferred take: it has the setup of
    /// the last result (`fft_pace`), so the same part.
    pub(super) fn takes_from(&mut self, first: u32) {
        let first = first as u16; // the ring has at most 65536 samples
        self.restart |= first != self.first_sample;
        self.first_sample = first;
    }

    /// A run on `now` finished after one on `before`: a change of what the spectrum of the view
    /// depends on starts Average and Max hold anew, else a held line stands at another frequency
    /// or level than the signal had. Asked of every finished run, also of one without an FFT.
    pub(super) fn ran_on(&mut self, before: &Setup, now: &Setup) {
        self.restart |= self.cfg.is_some_and(|c| !fft_view::same_signal(c.source, before, now));
    }

    /// The trace update of a fresh finished result `f` with view `cfg` (poll's Done, the deferred
    /// publish in `TakeRunner::compute_step`): a changed trace setting or a pending restart
    /// (consumed) restarts both traces, then the trace of `f`'s take gets its columns and peak, and
    /// the live CH1+CH2 config turns to the other channel: the next take is that one's.
    /// A result of a view that differs from the live one in a restart key (the user turned the view
    /// during its run) keeps the restart: the next run takes an FFT of the live view.
    #[cfg_attr(target_os = "none", optimize(size))] // once per finished run
    pub(super) fn update(
        &mut self,
        traces: &mut [Trace; 2],
        lines: &fft_mcu::Lines,
        cfg: &fft::Fft,
        f: &FftState,
    ) {
        if self.restart || self.last.is_none_or(|l| fft_view::restarts(&l, cfg)) {
            traces.iter_mut().for_each(Trace::restart);
            self.too_large = [None; 2];
        }
        self.restart &= self.cfg.is_some_and(|live| fft_view::restarts(&live, cfg));
        let i = view_index(cfg, &f.asked.take);
        traces[i].update_from(&f.run, lines, cfg);
        self.too_large[i] = f.too_large;
        self.last = Some(*cfg);
        if let Some(v) = self.cfg.as_mut().filter(|v| cfg.source.is_both() && v.source.is_both()) {
            *v = v.next_turn();
        }
    }

    /// The signal a trace drawn over `s` is cut in. The two traces of a CH1+CH2 view are of two
    /// takes, each has its own; that of a channel turned off is not drawn.
    pub(super) fn too_large(&self, s: &Setup) -> Option<TooLarge> {
        self.too_large.into_iter().flatten().find(|signal| match signal {
            TooLarge::Ch1 => s.ch[0].on,
            TooLarge::Ch2 => s.ch[1].on,
            TooLarge::Math => true,
        })
    }

    /// The view `cfg` as drawn now into the finished frame: lane 1 = the trace; with CH1+CH2 lane 0
    /// = the CH1 trace and lane 1 the CH2 trace, an off channel's lane EMPTY. Returns the marker
    /// column. `probe` = the probe factors of the channels.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // once per finished run
    pub(super) fn draw(
        &mut self,
        traces: &[Trace; 2],
        frame: &mut scope_core::spans::Frame,
        cfg: &fft::Fft,
        s: &Setup,
        probe: [u16; 2],
    ) -> Option<u16> {
        let drawn = self.drawn(cfg);
        (self.in_frame, self.changed) = (true, false);
        self.lower = fft_view::lanes_lower(&drawn, s, probe);
        let marker = if drawn.source.is_both() {
            let on = [s.ch[0].on, s.ch[1].on];
            fft_view::view_spans_both(traces, &drawn, on, self.lower, frame)
        } else {
            fft_view::view_spans(&traces[0], &drawn, self.lower[0], &mut frame[1])
        };
        marker.map(|column| column as u16) // below SPAN_COLS
    }

    /// The config `cfg` of a run as drawn now (fft_view::drawn_cfg).
    pub(super) fn drawn(&self, cfg: &fft::Fft) -> fft::Fft {
        fft_view::drawn_cfg(cfg, self.cfg.as_ref())
    }

    /// `fft_view::drawn_key` of view `cfg` as `draw` drew it, with the place of its lanes: a new
    /// one (Unit, probe) restarts the hold.
    pub(super) fn drawn_key(&self, cfg: &fft::Fft) -> u32 {
        let [lower1, lower2] = self.lower.map(u32::from);
        fft_view::drawn_key(cfg, self.cfg.as_ref()) ^ (lower1 | lower2 << 16)
    }
}

/// The trace a finished run of `take` updates: the take's channel with CH1+CH2, else trace 0 (the
/// CH2 lane's).
pub(super) fn view_index(cfg: &fft::Fft, take: &FftTake) -> usize {
    usize::from(cfg.source.is_both() && take.source.ch2())
}
