//! Band sweep: a requested redraw = only the requested bands drawn from the current state and
//! uploaded in ascending order, spread over passes by a time budget (the interface v3 overlay
//! pointer places each band alone, glass::display::begin_band). A request during a sweep runs one
//! more sweep of its bands after it; of a tracked change only the bands drawn before it wait for
//! that sweep (they show the older state until then). The sequencer only: no bus or DMA code here.
//! Its hardware contact (palette, backlight, the band pointer + the band push) is a `BandSink` the
//! firmware implements over `fpgamap::glass` and its DMA; time is a cycle counter function.

use crate::BandFrame;
use crate::screen::{Drawn, Page, Screen};
use crate::{ALL_BANDS, BANDS, BandMask, Frame, next_band};

/// Pages with their own band costs (`Sweep::page_band_us` rows): the scope screen (and the test
/// screens), DMM, GEN.
const PAGE_SLOTS: usize = 3;

/// The `Sweep::page_band_us` slot of `page`.
fn page_slot(page: Page) -> u8 {
    match page {
        Page::Test(_) | Page::Scope => 0,
        Page::Dmm => 1,
        Page::Gen => 2,
    }
}

/// Where the sweep of a page change stands (`Sweep::page_sweep`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PageSweep {
    /// No page change waiting for its sweep.
    None,
    /// `track` saw a page change; its bands wait for the next sweep start (a sweep running at the
    /// change ends first).
    Changed,
    /// The sweep that started after the change runs; its end (complete or a failed push) ends the
    /// page sweep.
    Running,
}

/// When the running sweep (none runs: the next one) writes the backlight. The backlight is off
/// after an FPGA image load, and the overlay memory then holds no picture.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LampWrite {
    /// After its last band: the first sweep since the start or the image load.
    AfterPicture,
    /// After its last band: the retry of a first sweep that a failed push ended.
    AfterRetry,
    /// At its start: a picture is on the glass, or the retry failed too (without the backlight a
    /// lasting push fault would look like a dead instrument).
    AtStart,
}

/// How `Sweep::finish` left the glass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SweepEnd {
    /// Every band asked for is on the glass.
    Whole,
    /// A band push failed: bands drawn before it are new, the ones after it old.
    Cut,
}

/// The hardware side of a band sweep.
pub trait BandSink {
    /// Kind of a failed band push (kept as the sweep's `last_push_error`).
    type Error: Copy;
    /// A sweep's first band: the palette (registers may be at power-up after RELOAD). No push runs
    /// here.
    fn begin_sweep(&mut self);
    /// The backlight duty, once per sweep: at its start, or after the last band of the first sweep
    /// since the start or an image load. No push runs here.
    fn set_backlight(&mut self, duty: u16);
    /// Place band `band` and push its `bytes`; `during` runs once while the push runs (the next
    /// band is drawn there). Returns after `during` has run and the push has ended.
    fn push_while(
        &mut self,
        band: usize,
        bytes: &[u8],
        during: impl FnOnce(),
    ) -> Result<(), Self::Error>;
    /// Error path test (console XE): the failing bus access that stands in for a band push (no push
    /// runs; the sweep still runs `during` after it).
    #[cfg(any(test, feature = "debug-cmds"))]
    fn bus_fault(&mut self) -> Result<(), Self::Error>;
}

/// The hardware side one sweep call works with: the band sink, the cycle clock (rate =
/// `Sweep::per_us`) and the backlight duty the sweep sets (`BandSink::set_backlight`).
pub struct SweepIo<'a, S, C> {
    pub sink: &'a mut S,
    pub clock: C,
    pub backlight: u16,
}

/// Passes over which a light pass stays the deferral reference of `Sweep::step_in_pass`: a band
/// that does not fit this pass waits only if one of the last `LIGHT_WINDOW` passes (this one
/// included, none before the sweep's start) could have held it. A light pass that recent says that
/// the passes have room again soon; behind an older one a band would wait for a pass that does not
/// come. `PassLimit::max_deferred` caps a wait that light passes keep renewing. 4: a light pass
/// every 2nd to 4th pass is still waited for.
pub const LIGHT_WINDOW: usize = 4;

/// The one-pass limit of `Sweep::step_in_pass`.
#[derive(Clone, Copy, Debug)]
pub struct PassLimit {
    /// A band starts only if the pass time so far plus its estimate stays within this (us from the
    /// pass start).
    pub target_us: u32,
    /// The sweep's own time cap per pass (us from the sweep start; the pass budget of
    /// `Sweep::step`).
    pub sweep_us: u32,
    /// Passes in a row without a band after which one band runs anyway.
    pub max_deferred: u16,
}

/// What the console reads of the sweeps (`Sweep::stats`); nothing here steers a sweep.
#[derive(Clone, Copy)]
pub struct SweepStats<E> {
    /// Last complete sweep: render + upload time in us, the passes it took, the bands it uploaded.
    pub last_us: u32,
    pub last_passes: u16,
    pub last_bands: u8,
    /// Slowest band since boot or LOOP CLEAR: its time, its index.
    pub max_band_us: u32,
    pub max_band: u8,
    /// Passes without a band since boot or LOOP CLEAR, over all bands and sweeps (LOOP SWEEP?
    /// 'deferred').
    pub deferred_total: u32,
    /// Sweeps completed with all BANDS bands since boot or LOOP CLEAR (LOOP SWEEP? 'full').
    pub full_sweeps: u32,
    /// The last of them: us from its first pending pass (deferred passes included) to its end (LOOP
    /// SWEEP? 'wall'); `last_us` counts only the passes that drew.
    pub last_wall_us: u32,
    /// Failed band pushes since boot (each one ends the sweep, every band is requested again).
    pub push_errors: u16,
    /// Kind of the last failed band push (LOOP? 'push errors N last KIND'; None = none since boot).
    pub last_push_error: Option<E>,
}

/// Band sweep state (see the module doc). `back` = the second band buffer.
pub struct Sweep<'b, E> {
    /// The running sweep's next band, not drawn yet (None = no sweep runs).
    next: Option<usize>,
    /// Bands of the running sweep.
    mask: BandMask,
    /// Bands uploaded so far in the running sweep (its parity picks the band buffer).
    done: u8,
    /// Clock ticks and passes of the running sweep so far.
    cycles: u32,
    passes: u16,
    stats: SweepStats<E>,
    /// Slowest band (draw + wait for the previous push, us) of the running sweep so far: the
    /// estimate of a band not measured yet (`page_band_us` entry 0).
    sweep_band_us: u32,
    /// Last measured time per band and page (us, saturating; 0 = not measured since boot): the
    /// band's own cost estimate. The first band of a pass measures its draw only, a later one draw
    /// plus wait for the previous push. In the Sweep (a static), not on the stack. Another page's
    /// costs are no estimate of this one's: `band_us` reads the row of `page`.
    page_band_us: [[u16; BANDS]; PAGE_SLOTS],
    /// `page_slot` of the page the last `track` saw.
    page: u8,
    /// The second band buffer (the k-th band of a sweep is drawn into buffer k & 1 while the sink
    /// pushes band k - 1 from the other).
    back: &'b mut Frame,
    /// Passes in a row that ran no band because the pass had no room for it (`step_in_pass`); 0
    /// after a pass that drew. `PassLimit::max_deferred` caps it.
    deferred: u16,
    /// `pass_used_us` of the last `LIGHT_WINDOW` passes of `step_in_pass` since the running sweep
    /// (or its first deferred request) began (ring, oldest overwritten; u32::MAX = no pass): a band
    /// is deferred only if the lightest of them would still fit it.
    recent_pass_us: [u32; LIGHT_WINDOW],
    /// Ring index of the next `recent_pass_us` entry.
    recent_at: u8,
    /// Clock reading of the first pass that had a pending request of the running sweep (None = no
    /// request waiting).
    wall_start: Option<u32>,
    /// Bus error test (console XE): the next band push is `BandSink::bus_fault` (no push runs;
    /// `during` still runs).
    #[cfg(any(test, feature = "debug-cmds"))]
    push_fault: bool,
    /// Cycle counter ticks per us (the clock function's rate).
    per_us: u32,
    /// What the last `track` saw (None = nothing drawn yet: every band).
    drawn: Option<Drawn>,
    /// The FFT label key of the last pass's inputs (`screen::FftMemo`), beside `drawn`.
    fft_memo: crate::screen::FftMemo,
    /// Bands of the next sweep: changed since the running one began (screen::dirty) or of a failed
    /// push; the request's bands join them.
    pending: BandMask,
    /// The page change's sweep (`page_sweep`): set by `track` on a page change, ended by the first
    /// sweep that started after it, so it lasts at most two sweeps (one running at the change, then
    /// its own).
    page_sweep: PageSweep,
    /// When the sweep writes the backlight.
    lamp: LampWrite,
}

/// The first tracked pass: every band.
#[cold]
#[inline(never)]
fn first_drawn(
    slot: &mut Option<Drawn>,
    memo: &mut crate::screen::FftMemo,
    s: &Screen<'_>,
    held: bool,
) -> BandMask {
    *slot = Some(Drawn::first(memo, s, held));
    ALL_BANDS
}

impl<'b, E: Copy> Sweep<'b, E> {
    /// `cycles_per_us` = rate of the clock function given to `step` / `finish`.
    pub fn new(back: &'b mut Frame, cycles_per_us: u32) -> Self {
        Sweep {
            next: None,
            mask: 0,
            done: 0,
            cycles: 0,
            passes: 0,
            stats: SweepStats {
                last_us: 0,
                last_passes: 0,
                last_bands: 0,
                max_band_us: 0,
                max_band: 0,
                deferred_total: 0,
                full_sweeps: 0,
                last_wall_us: 0,
                push_errors: 0,
                last_push_error: None,
            },
            sweep_band_us: 0,
            page_band_us: [[0; BANDS]; PAGE_SLOTS],
            page: 0,
            back,
            deferred: 0,
            recent_pass_us: [u32::MAX; LIGHT_WINDOW],
            recent_at: 0,
            wall_start: None,
            #[cfg(any(test, feature = "debug-cmds"))]
            push_fault: false,
            per_us: cycles_per_us.max(1), // a rate of 0 would divide by zero in the band times
            drawn: None,
            fft_memo: crate::screen::FftMemo::new(),
            pending: 0,
            page_sweep: PageSweep::None,
            lamp: LampWrite::AfterPicture,
        }
    }

    /// The FPGA image was loaded again: the overlay lost its bands and the registers their values.
    /// A running sweep ends here; the next one draws every band and then sets the backlight.
    pub fn image_loaded(&mut self) {
        self.restart();
        self.lamp = LampWrite::AfterPicture;
    }

    /// What the console reads of the sweeps.
    pub fn stats(&self) -> &SweepStats<E> {
        &self.stats
    }

    /// Bus error test (console XE): the next band push fails on the bus (`BandSink::bus_fault`).
    #[cfg(any(test, feature = "debug-cmds"))]
    pub fn fail_next_push(&mut self) {
        self.push_fault = true;
    }

    /// A page change's full redraw is waiting or running: the firmware's main loop gives such a
    /// pass to the sweep alone (fw pass::take_run `pass_take_run` runs no take-run step, the scope
    /// acquisition pauses for the redraw). The take-run steps of a scope pass (up to
    /// TAKE_RUN_PASS_BUDGET_US) would leave a band about 1 ms of the pass target, and a band above
    /// that would wait up to `max_deferred` passes for a lighter pass.
    pub fn page_sweep(&self) -> bool {
        self.page_sweep != PageSweep::None
    }

    /// LOOP CLEAR: the slowest-band record (time, index) starts over.
    pub fn clear_slowest(&mut self) {
        (self.stats.max_band_us, self.stats.max_band) = (0, 0);
    }

    /// The costs of the shown page's bands (us; LOOP BANDS?).
    pub fn band_us(&self) -> &[u16; BANDS] {
        &self.page_band_us[usize::from(self.page)]
    }

    /// LOOP CLEAR: the deferred-pass counter, the full-sweep counter and the last full sweep's wall
    /// time start over.
    pub fn clear_deferred(&mut self) {
        (self.stats.deferred_total, self.stats.full_sweeps, self.stats.last_wall_us) = (0, 0, 0);
    }

    /// Mark the bands whose drawing changed since the last call (screen::dirty of the pass's screen
    /// values): a running sweep takes those it has not reached, the next sweep the others and every
    /// band of a page change.
    pub fn track(&mut self, s: &Screen<'_>, held: bool) {
        // The band estimates follow the page: another page's costs are no estimate of this one's.
        let slot = page_slot(s.page);
        if slot != self.page {
            self.page = slot;
            self.page_sweep = PageSweep::Changed;
        }
        // in place (Drawn::update): one new Drawn on a frame besides the kept one (fw stack-frame
        // check: every frame <= 1024 B)
        let drawn = &mut self.drawn;
        let changed = match drawn {
            Some(old) => old.update(&mut self.fft_memo, s, held),
            None => first_drawn(drawn, &mut self.fft_memo, s, held),
        };
        // The bands at or above the running sweep's next one: not drawn yet. A page change keeps
        // them for its own sweep, so that this one is a whole redraw of the page with one wall time
        // (`SweepStats::last_wall_us`).
        let ahead = match self.next {
            Some(next) if self.page_sweep != PageSweep::Changed => changed & (ALL_BANDS << next),
            _ => 0,
        };
        self.mask |= ahead;
        self.pending |= changed & !ahead;
    }

    /// No sweep in progress: the next step() starts one (callers snapshot draw inputs here).
    pub fn idle(&self) -> bool {
        self.next.is_none()
    }

    /// One pass's sweep under ONE pass target measured from the pass start (`pass_used_us` = the
    /// time of this pass before the call). The next band (of the running sweep, else the first of
    /// `requested()` and the pending bands) waits for a lighter pass when all three hold:
    /// - `pass_used_us` + its estimate (its last measured time; never measured: the slowest band
    ///   known, so that an unknown band does not read as free) is above `limit.target_us`;
    /// - one of the last `LIGHT_WINDOW` passes of this sweep could have held it;
    /// - fewer than `limit.max_deferred` passes in a row have drawn nothing.
    ///
    /// So a band no pass can hold draws at once, and the screen never starves. A pass that draws
    /// uses `step` with the budget `min(limit.sweep_us, limit.target_us - pass_used_us)`.
    pub fn step_in_pass<S: BandSink<Error = E>>(
        &mut self,
        frame: &mut Frame,
        draw: &mut dyn FnMut(&mut Frame),
        io: SweepIo<'_, S, impl Fn() -> u32>,
        requested: impl FnOnce() -> BandMask,
        pass_used_us: u32,
        limit: PassLimit,
    ) {
        if self.next.is_none() && self.deferred == 0 {
            // a new sweep (no deferral run of its request going on): the load history starts over
            self.recent_pass_us = [u32::MAX; LIGHT_WINDOW];
        }
        // the window (LIGHT_WINDOW): this pass's load replaces the oldest
        let at = usize::from(self.recent_at) % LIGHT_WINDOW;
        self.recent_pass_us[at] = pass_used_us;
        self.recent_at = ((at + 1) % LIGHT_WINDOW) as u8;
        let lightest_recent_us = self.recent_pass_us.iter().copied().fold(u32::MAX, u32::min);
        let first = if self.next.is_none() {
            self.pending |= requested() & ALL_BANDS;
            if self.pending == 0 {
                return;
            }
            next_band(self.pending, 0)
        } else {
            self.next
        };
        // the first pass with a request waiting starts the wall time (LOOP SWEEP? 'wall')
        if self.wall_start.is_none() {
            self.wall_start = Some((io.clock)());
        }
        let estimate = estimate_us(self.band_us(), first, || {
            self.band_us().iter().copied().max().map_or(0, u32::from)
        });
        let fits_here = pass_used_us.saturating_add(estimate) <= limit.target_us;
        let fits_recent = lightest_recent_us.saturating_add(estimate) <= limit.target_us;
        if !fits_here && fits_recent && self.deferred < limit.max_deferred {
            self.deferred += 1;
            self.stats.deferred_total = self.stats.deferred_total.saturating_add(1);
            return;
        }
        self.deferred = 0;
        let budget = limit.sweep_us.min(limit.target_us.saturating_sub(pass_used_us));
        let SweepIo { sink, clock, backlight } = io;
        self.step(frame, draw, SweepIo { sink, clock: &clock, backlight }, Some(budget));
    }

    /// Draw + upload bands until the sweep ends or the next band would pass `budget_us` (None = to
    /// the end of the sweep; at least one band per call). Predictive: a further band starts only if
    /// the pass time so far plus the band's estimate (its own last measured time, `band_us`; a band
    /// not measured yet: the slowest band of this sweep) is <= `budget_us`, so a pass ends near the
    /// budget instead of up to one band past it, and one slow band gets a pass of its own without
    /// slowing the other bands' passes. Idle: the pending bands (tracked, requested) start a sweep.
    /// A sweep's first band calls `begin_sweep` first; `LampWrite` says when the backlight is
    /// written. Each band is drawn while the sink pushes the
    /// previous one; every return comes after the last push call (the sink waits there), so outside
    /// step() the bus never carries a running push. A failed push ends the sweep and requests every
    /// band again; the result is then true.
    fn step<S: BandSink<Error = E>>(
        &mut self,
        frame: &mut Frame,
        draw: &mut dyn FnMut(&mut Frame),
        io: SweepIo<'_, S, &dyn Fn() -> u32>,
        budget_us: Option<u32>,
    ) -> bool {
        let SweepIo { sink, clock, backlight } = io;
        if self.next.is_none() && !self.start_sweep(clock) {
            return false;
        }
        let per_us = self.per_us;
        let start = clock();
        self.passes = self.passes.saturating_add(1);
        let mut bufs = [frame, &mut *self.back];
        let mut pushed = Ok(());
        // The first band is drawn here; every push then runs while the next band is drawn into the
        // other buffer.
        let mut t0 = start;
        let mut go = false;
        if let Some(b) = self.next {
            if self.done == 0 {
                // No push runs here: a sweep starts in a fresh step() call (the previous one waited
                // at its return).
                sink.begin_sweep();
                if self.lamp == LampWrite::AtStart {
                    sink.set_backlight(backlight);
                }
            }
            let cur = &mut *bufs[usize::from(self.done & 1)];
            cur.begin(b);
            draw(cur);
            go = true;
        }
        while go {
            let Some(b) = self.next else { break };
            let (first, second) = bufs.split_at_mut(1);
            let (cur, other) = if self.done & 1 == 0 {
                (&mut *first[0], &mut *second[0])
            } else {
                (&mut *second[0], &mut *first[0])
            };
            // after the push has started: the band's time, the sweep's continuation, the next band
            // drawn into `other`
            let overlap = || {
                let now = clock();
                // draw + wait for the previous push
                let band_us = now.wrapping_sub(t0) / per_us;
                let measured = &mut self.page_band_us[usize::from(self.page)];
                record(&mut self.stats, &mut self.sweep_band_us, &mut measured[b], b, band_us);
                self.done += 1;
                self.next = next_band(self.mask, b + 1);
                let elapsed_us = now.wrapping_sub(start) / per_us;
                go = next_fits(measured, self.next, self.sweep_band_us, elapsed_us, budget_us);
                if let (true, Some(nb)) = (go, self.next) {
                    t0 = clock();
                    other.begin(nb);
                    draw(other);
                }
            };
            #[cfg(any(test, feature = "debug-cmds"))]
            if core::mem::take(&mut self.push_fault) {
                pushed = sink.bus_fault();
                let mut during = overlap;
                during();
                if pushed.is_err() {
                    break;
                }
                continue;
            }
            pushed = sink.push_while(b, cur.as_bytes(), overlap);
            if pushed.is_err() {
                break;
            }
        }
        if let Err(e) = pushed {
            self.push_failed(e);
            return true;
        }
        let spent = clock().wrapping_sub(start);
        if self.next.is_none() {
            if self.lamp != LampWrite::AtStart {
                sink.set_backlight(backlight);
                self.lamp = LampWrite::AtStart;
            }
            self.sweep_done(spent, start, clock);
        } else {
            self.cycles += spent;
        }
        false
    }

    /// The pending bands (tracked, requested) become the running sweep; false = none is pending.
    #[inline(always)]
    fn start_sweep(&mut self, clock: &dyn Fn() -> u32) -> bool {
        let mask = core::mem::take(&mut self.pending) & ALL_BANDS;
        if mask == 0 {
            return false;
        }
        self.mask = mask;
        self.done = 0;
        self.next = next_band(mask, 0);
        self.cycles = 0;
        self.passes = 0;
        // the fallback estimate (bands not measured yet) starts over each sweep
        self.sweep_band_us = 0;
        // the first sweep after a page change carries the changed page's bands (track merged them
        // into pending)
        if self.page_sweep == PageSweep::Changed {
            self.page_sweep = PageSweep::Running;
        }
        // a sweep that did not come through step_in_pass (finish: SCREEN, SHOT?): its wall starts
        // here
        if self.wall_start.is_none() {
            self.wall_start = Some(clock());
        }
        true
    }

    /// A push failed with `e`: the sweep ends and every band is requested again.
    #[inline(always)]
    fn push_failed(&mut self, e: E) {
        self.stats.push_errors = self.stats.push_errors.saturating_add(1);
        self.stats.last_push_error = Some(e);
        self.lamp = match self.lamp {
            LampWrite::AfterPicture => LampWrite::AfterRetry,
            LampWrite::AfterRetry | LampWrite::AtStart => LampWrite::AtStart,
        };
        self.restart();
    }

    /// The running sweep ends without its last bands; the next one draws every band.
    #[inline(always)]
    fn restart(&mut self) {
        self.next = None;
        self.pending = ALL_BANDS;
        // the next sweep is one of its own: its wall starts at its first pass, not this one's
        self.wall_start = None;
        // it runs beside the take loop: a persistent push fault never holds the acquisition
        if self.page_sweep == PageSweep::Running {
            self.page_sweep = PageSweep::None;
        }
    }

    /// The sweep's last band is up: the times of the complete sweep. `spent` = the clock ticks of
    /// this pass, which began at `start`.
    #[inline(always)]
    fn sweep_done(&mut self, spent: u32, start: u32, clock: &dyn Fn() -> u32) {
        if self.page_sweep == PageSweep::Running {
            self.page_sweep = PageSweep::None;
        }
        self.stats.last_us = (self.cycles + spent) / self.per_us;
        self.stats.last_passes = self.passes;
        self.stats.last_bands = self.done;
        let wall = clock().wrapping_sub(self.wall_start.take().unwrap_or(start)) / self.per_us;
        // only a sweep of all BANDS bands counts: a partial sweep (one band changed) is no redraw
        // of the screen
        if usize::from(self.done) == BANDS {
            self.stats.full_sweeps = self.stats.full_sweeps.saturating_add(1);
            self.stats.last_wall_us = wall;
        }
    }

    /// Finish a running sweep and run a requested one now (SCREEN, SHOT?, the save hold). The
    /// result says whether the glass is whole: a screenshot of a `Cut` glass would mix new bands
    /// above the failed one with old below.
    /// The bands are drawn from what `draw` shows at the call and nothing is tracked here: a change
    /// since the last `track` is not drawn unless a request covers it (`finish_tracking` draws it).
    /// A push error (the result of `step`, not the saturating `push_errors` count) ends the call:
    /// the failed sweep re-requests ALL_BANDS, so a persistent push fault would spin here without a
    /// watchdog kick; the caller's loop retries on its next pass.
    pub fn finish<S: BandSink<Error = E>>(
        &mut self,
        frame: &mut Frame,
        draw: &mut dyn FnMut(&mut Frame),
        io: SweepIo<'_, S, impl Fn() -> u32>,
        requested: impl FnMut() -> BandMask,
    ) -> SweepEnd {
        self.finish_with(None, frame, draw, io, requested)
    }

    /// `finish` for a screenshot: `track` marks the changes of the values `draw` shows once at the
    /// start of the call (a closure over `Sweep::track`). The bands the running sweep has not
    /// reached are drawn by it with the new values, the bands it drew before wait in `pending` for
    /// the sweep after it, so that every band shows the new values when `Whole` returns. An idle
    /// sweep draws the changed bands. A push error returns `Cut` as in `finish`.
    pub fn finish_tracking<S: BandSink<Error = E>>(
        &mut self,
        track: &mut dyn FnMut(&mut Self),
        frame: &mut Frame,
        draw: &mut dyn FnMut(&mut Frame),
        io: SweepIo<'_, S, impl Fn() -> u32>,
        requested: impl FnMut() -> BandMask,
    ) -> SweepEnd {
        self.finish_with(Some(track), frame, draw, io, requested)
    }

    fn finish_with<S: BandSink<Error = E>>(
        &mut self,
        track: Option<&mut dyn FnMut(&mut Self)>,
        frame: &mut Frame,
        draw: &mut dyn FnMut(&mut Frame),
        io: SweepIo<'_, S, impl Fn() -> u32>,
        mut requested: impl FnMut() -> BandMask,
    ) -> SweepEnd {
        let SweepIo { sink, clock, backlight } = io;
        // a deferral run (`step_in_pass`) ends here: the sweep is drawn now, the next one starts
        // its load window over
        self.deferred = 0;
        if let Some(track) = track {
            track(self);
        }
        loop {
            if self.next.is_none() {
                // the request mask is polled (and taken) here, as step() would at the sweep start
                self.pending |= requested() & ALL_BANDS;
                if self.pending == 0 {
                    break;
                }
            }
            if self.step(frame, draw, SweepIo { sink: &mut *sink, clock: &clock, backlight }, None)
            {
                return SweepEnd::Cut;
            }
        }
        SweepEnd::Whole
    }
}

/// Full-screen redraw request: what the screen values do not carry (an FPGA reload lost the
/// overlay, a `SCREEN n` test screen, a boot); changed values mark their own bands
/// (`Sweep::track`). Owned by the firmware's UI state and taken by the sweep's `requested` poll
/// (`|| redraw.take()`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Redraw {
    /// Every band requested since the last take.
    all: bool,
    /// The `SCREEN n` test screen the sweep draws (None = the live screen); a `request` ends it, a
    /// take keeps it.
    test_screen: Option<u8>,
}

impl Redraw {
    /// Redraw every band from the live screen (any live redraw ends a `SCREEN n` test screen).
    pub fn request(&mut self) {
        self.all = true;
        self.test_screen = None;
    }

    /// Show test screen `n` (console `SCREEN n`): every band, until the next `request`.
    pub fn show_test_screen(&mut self, n: u8) {
        self.all = true;
        self.test_screen = Some(n);
    }

    /// The shown test screen (None = the live screen).
    pub fn test_screen(&self) -> Option<u8> {
        self.test_screen
    }

    /// The sweep's request mask, taken (ALL_BANDS once per request; the test screen stays).
    pub fn take(&mut self) -> BandMask {
        if core::mem::take(&mut self.all) { ALL_BANDS } else { 0 }
    }
}

/// Band `b` is up after `band_us` (its draw and the wait for the push before it): the slowest
/// band's stats, the sweep's slowest band, and the band's own time `measured` (>= 1: a measured
/// band never reads as 'not measured'). `cur` = the frame the band is drawn into (the text work of
/// the slowest band).
#[inline(always)]
fn record<E>(
    stats: &mut SweepStats<E>,
    sweep_band_us: &mut u32,
    measured: &mut u16,
    b: usize,
    band_us: u32,
) {
    if band_us > stats.max_band_us {
        (stats.max_band_us, stats.max_band) = (band_us, b as u8);
    }
    *sweep_band_us = (*sweep_band_us).max(band_us);
    *measured = band_us.clamp(1, u32::from(u16::MAX)) as u16;
}

/// A further band only if there is one and it is expected to end within the budget: `elapsed_us` of
/// this pass plus its cost (its own last measured time in `band_us`; not measured yet:
/// `sweep_band_us`, the slowest of this sweep) is <= `budget_us` (None = no limit).
#[inline(always)]
fn next_fits(
    band_us: &[u16; BANDS],
    next: Option<usize>,
    sweep_band_us: u32,
    elapsed_us: u32,
    budget_us: Option<u32>,
) -> bool {
    let estimate = estimate_us(band_us, next, || sweep_band_us);
    next.is_some() && budget_us.is_none_or(|us| elapsed_us.saturating_add(estimate) <= us)
}

/// Cost of `band` in us: its last measured time in `band_us`, else `unmeasured` (a band never
/// measured, or no band).
fn estimate_us(
    band_us: &[u16; BANDS],
    band: Option<usize>,
    unmeasured: impl FnOnce() -> u32,
) -> u32 {
    match band {
        Some(b) if band_us[b] != 0 => u32::from(band_us[b]),
        _ => unmeasured(),
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use crate::{BANDS, Code};
    use core::cell::Cell;
    use std::vec::Vec;

    #[derive(Clone, Copy, Debug, PartialEq)]
    struct Fault;

    /// Host model of the firmware sink (fw pass::screen `BandPush`): begin_sweep = glass::display
    /// `write_palette`; set_backlight = its `set_backlight`; push_while = glass::display
    /// `begin_band` + fw `dma` `push_while`, whose `during` runs once after the push started and
    /// whose error returns before it (`self.finish()?`); bus_fault = fw `dma` `fault_probe` (always
    /// a bus error).
    #[derive(Default)]
    struct Sink {
        begins: usize,
        /// (duty, push_while calls before it)
        lamp: Vec<(u16, usize)>,
        /// (band, source buffer address, band marker read from the pushed bytes)
        pushes: Vec<(usize, usize, u8)>,
        /// push_while call index that fails (counted over all calls)
        fail_at: Option<usize>,
        /// the failing push runs `during` first and records its band, then returns the error (a
        /// push error that surfaces after the next band is drawn)
        err_after_during: bool,
        calls: usize,
    }

    impl BandSink for Sink {
        type Error = Fault;
        fn begin_sweep(&mut self) {
            self.begins += 1;
        }
        fn set_backlight(&mut self, duty: u16) {
            self.lamp.push((duty, self.calls));
        }
        fn push_while(
            &mut self,
            band: usize,
            bytes: &[u8],
            during: impl FnOnce(),
        ) -> Result<(), Fault> {
            let call = self.calls;
            self.calls += 1;
            if self.fail_at == Some(call) {
                if self.err_after_during {
                    self.pushes.push((band, bytes.as_ptr() as usize, bytes[0] & 0x0F));
                    during();
                }
                return Err(Fault);
            }
            self.pushes.push((band, bytes.as_ptr() as usize, bytes[0] & 0x0F));
            during();
            Ok(())
        }
        fn bus_fault(&mut self) -> Result<(), Fault> {
            Err(Fault)
        }
    }

    /// Draw = mark pixel (0, y0) with the band number (low nibble of byte 0) and spend 100 clock
    /// ticks.
    fn draw_fn<'a>(
        clock: &'a Cell<u32>,
        drawn: &'a mut Vec<(usize, usize)>,
    ) -> impl FnMut(&mut Frame) + 'a {
        move |f: &mut Frame| {
            let y0 = f.y0();
            f.set(0, y0, Code::new(f.band() as u8));
            drawn.push((f.band(), f as *const Frame as usize));
            clock.set(clock.get() + 100);
        }
    }

    /// The Sweep keeps the time and index of the slowest band; LOOP CLEAR resets them.
    #[test]
    fn slowest_band_is_kept_until_loop_clear() {
        let (mut front, mut back) = (Frame::new(), Frame::new());
        let mut sweep: Sweep<'_, Fault> = Sweep::new(&mut back, 2);
        let clock = Cell::new(0u32);
        // band 2 takes 1000 ticks, the others 100
        let mut draw = |f: &mut Frame| {
            clock.set(clock.get() + if f.band() == 2 { 1000 } else { 100 });
        };
        let mut sink = Sink::default();
        if sweep.idle() {
            sweep.pending |= ALL_BANDS;
        }
        sweep.step(
            &mut front,
            &mut draw,
            SweepIo { sink: &mut sink, clock: &|| clock.get(), backlight: 7 },
            None,
        );
        assert_eq!(
            (sweep.stats.max_band, sweep.stats.max_band_us),
            (2, 500),
            "1000 ticks at 2 ticks/us"
        );
        sweep.clear_slowest();
        assert_eq!((sweep.stats.max_band, sweep.stats.max_band_us), (0, 0));
    }

    const LIMIT: PassLimit = PassLimit { target_us: 4500, sweep_us: 3000, max_deferred: 3 };

    /// ONE pass target from the pass start. A pass that already used the target before the sweep
    /// (take-run steps + console) draws no band, keeps the request, and the next light pass draws;
    /// after max_deferred such passes in a row a band runs anyway; the sweep cap and the remaining
    /// pass time bound a pass that draws.
    #[test]
    fn pass_target_counts_from_the_pass_start() {
        let (mut front, mut back) = (Frame::new(), Frame::new());
        let mut sweep: Sweep<'_, Fault> = Sweep::new(&mut back, 1);
        let clock = Cell::new(0u32);
        let mut drawn = Vec::new();
        let mut draw = draw_fn(&clock, &mut drawn);
        let mut sink = Sink::default();
        // a first sweep measures every band (100 us; the first band of a pass measures its draw
        // only)
        let mut pass = |sweep: &mut Sweep<'_, Fault>,
                        sink: &mut Sink,
                        req: BandMask,
                        used: u32,
                        limit: PassLimit| {
            sweep.step_in_pass(
                &mut front,
                &mut draw,
                SweepIo { sink, clock: || clock.get(), backlight: 7 },
                || req,
                used,
                limit,
            );
        };
        pass(
            &mut sweep,
            &mut sink,
            ALL_BANDS,
            0,
            PassLimit { target_us: u32::MAX, sweep_us: u32::MAX, max_deferred: 0 },
        );
        assert!(sweep.idle());
        assert!(sweep.band_us().iter().all(|&t| t == 100));
        // A heavy pass with no lighter pass seen since the sweep began draws (no pass seen could
        // hold the band: 4450 + 100 > 4500 and the lightest seen is this pass): nothing waits for a
        // lighter pass that may not come
        let before_heavy = sink.pushes.len();
        pass(&mut sweep, &mut sink, ALL_BANDS, 4450, LIMIT);
        assert_eq!((sweep.deferred, sweep.stats.deferred_total), (0, 0));
        assert!(sink.pushes.len() > before_heavy);
        while !sweep.idle() {
            pass(&mut sweep, &mut sink, 0, 4450, LIMIT);
        }
        assert_eq!(sweep.stats.deferred_total, 0);
        // a light pass (500 us) starts a sweep of its own, cut after one band by a small sweep cap:
        // the sweep runs on
        let small = PassLimit { sweep_us: 150, ..LIMIT };
        let pushed = sink.pushes.len();
        pass(&mut sweep, &mut sink, ALL_BANDS, 500, small);
        assert_eq!(sink.pushes.len() - pushed, 1);
        assert!(!sweep.idle());
        // heavy passes (4450 us used + 100 us band > 4500) after a light one in the same sweep: no
        // band, counted; the band fits the lightest pass seen (500)
        let pushed = sink.pushes.len();
        pass(&mut sweep, &mut sink, 0, 4450, small);
        assert_eq!((sink.pushes.len(), sweep.deferred, sweep.stats.deferred_total), (pushed, 1, 1));
        // the deferred request is not asked again (nothing re-requested) and survives to the light
        // pass
        pass(&mut sweep, &mut sink, 0, 4450, small);
        assert_eq!((sink.pushes.len(), sweep.deferred), (pushed, 2));
        // a light pass (500 us used): budget min(3000, 4000) = 3000: the sweep bands within it (100
        // us each, a further band starts while elapsed + 100 <= 3000: 30 bands > BANDS, the whole
        // sweep)
        pass(&mut sweep, &mut sink, 0, 500, LIMIT);
        assert_eq!(sweep.deferred, 0);
        assert!(sweep.idle());
        assert_eq!(sink.pushes.len() - pushed, BANDS - 1);
        // starvation guard: 3 deferrals in a row, the 4th pass draws at least one band although it
        // does not fit
        let before = sink.pushes.len();
        pass(&mut sweep, &mut sink, ALL_BANDS, 500, small);
        assert_eq!(sink.pushes.len() - before, 1);
        for k in 1..=3 {
            pass(&mut sweep, &mut sink, 0, 5000, small);
            assert_eq!((sink.pushes.len() - before, sweep.deferred), (1, k));
        }
        pass(&mut sweep, &mut sink, 0, 5000, small);
        assert_eq!((sweep.deferred, sink.pushes.len() - before > 1), (0, true));
        // a running sweep: the pass's remaining time bounds the bands (4300 used: budget 200: bands
        // at 100 and 200 us)
        let mut sweep2: Sweep<'_, Fault> = Sweep::new(sweep.back, 1);
        sweep2.page_band_us[usize::from(sweep2.page)] = [100; BANDS];
        let b0 = sink.pushes.len();
        pass(&mut sweep2, &mut sink, ALL_BANDS, 4300, LIMIT);
        assert_eq!(
            sink.pushes.len() - b0,
            2,
            "budget 200 us: 100 + 100 <= 200 continues once, then 200 + 100 > 200"
        );
        assert!(!sweep2.idle());
        // no request, no sweep: nothing counted
        let mut sweep3: Sweep<'_, Fault> = Sweep::new(sweep2.back, 1);
        pass(&mut sweep3, &mut sink, 0, 9999, LIMIT);
        assert_eq!((sweep3.deferred, sweep3.stats.deferred_total), (0, 0));
    }

    /// A page change sweeps the new page with that page's own band costs, and a band that no pass
    /// can hold does not wait. Grid: band cost {1000, 4200, 6000} us x pass load before the sweep
    /// {200, 800, 2000} us (a constant load: no lighter pass ever comes, so any wait is idle time);
    /// fw limit (target 4500, sweep 3000, max_deferred 8). Every one of the 6 page changes, between
    /// every pair of grid points (the page left and the page entered differ in cost and load),
    /// completes in <= BANDS + 2 passes counted as loop iterations from the edge (the first pass
    /// that tracks the new page). Before a band that did not fit (4200 + 800, 6000 + any) waited
    /// the old cap of 64 passes, 30 x 65 passes a sweep.
    #[test]
    fn mode_change_sweeps_in_bands_plus_two_passes() {
        use crate::screen::{Overlay, Page};
        const FW: PassLimit = PassLimit { target_us: 4500, sweep_us: 3000, max_deferred: 8 };
        const COSTS: [u32; 3] = [1000, 4200, 6000];
        const LOADS: [u32; 3] = [200, 800, 2000];
        let fx = crate::fixture::Fixture::default();
        let m = crate::menu_harness::Menu::default();
        let (mut front, mut back) = (Frame::new(), Frame::new());
        let mut sweep: Sweep<'_, Fault> = Sweep::new(&mut back, 1);
        let clock = Cell::new(0u32);
        let cost = Cell::new(0u32);
        let mut draw = |_: &mut Frame| clock.set(clock.get() + cost.get());
        let mut sink = Sink::default();
        // passes from the edge to page `p`'s complete sweep (no band left) at (band cost, pass
        // load), bands pushed
        let mut to = |sweep: &mut Sweep<'_, Fault>,
                      sink: &mut Sink,
                      p: Page,
                      c: u32,
                      u: u32|
         -> (usize, usize) {
            cost.set(c);
            let before = sink.pushes.len();
            let s = fx.screen(p, &m.menu, &m.user, Overlay::None);
            for n in 1..=10_000usize {
                sweep.track(&s, false);
                sweep.step_in_pass(
                    &mut front,
                    &mut draw,
                    SweepIo { sink, clock: || clock.get(), backlight: 7 },
                    || 0,
                    u,
                    FW,
                );
                if sweep.idle() && sweep.pending == 0 {
                    return (n, sink.pushes.len() - before);
                }
            }
            panic!("no complete sweep of {p:?} in 10000 passes");
        };
        // the 6 page changes: Mode key SCOPE -> DMM -> GEN -> SCOPE, :MODe any order
        let edges = [
            (Page::Gen, Page::Scope),
            (Page::Scope, Page::Gen),
            (Page::Dmm, Page::Scope),
            (Page::Scope, Page::Dmm),
            (Page::Dmm, Page::Gen),
            (Page::Gen, Page::Dmm),
        ];
        for (c_from, u_from) in
            COSTS.iter().flat_map(|&c| LOADS.iter().map(move |&u| (c, u))).collect::<Vec<_>>()
        {
            for &c in &COSTS {
                for &u in &LOADS {
                    for (from, p) in edges {
                        // both pages known (their own band costs measured), then the edge
                        let _ = to(&mut sweep, &mut sink, p, c, u);
                        let _ = to(&mut sweep, &mut sink, from, c_from, u_from);
                        let (passes, bands) = to(&mut sweep, &mut sink, p, c, u);
                        assert_eq!(
                            bands, BANDS,
                            "{from:?} (cost {c_from}, load {u_from}) -> {p:?} (cost {c}, load {u}): one full sweep"
                        );
                        assert!(
                            passes <= BANDS + 2,
                            "{from:?} (cost {c_from}, load {u_from}) -> {p:?} (cost {c}, load {u}): {passes} passes > {}",
                            BANDS + 2
                        );
                    }
                }
            }
        }
        // the first visit of each page (band costs not measured: estimate 0) is no slower
        let mut fresh: Sweep<'_, Fault> = Sweep::new(sweep.back, 1);
        for p in [Page::Scope, Page::Gen, Page::Dmm] {
            let (passes, bands) = to(&mut fresh, &mut sink, p, 6000, 800);
            assert_eq!(bands, BANDS);
            assert!(passes <= BANDS + 2, "first visit of {p:?}: {passes} passes");
        }
        // 1000 us bands at 800 us load: budget min(3000, 3700): 3 bands a pass, and nothing ever
        // waited
        let mut scope: Sweep<'_, Fault> = Sweep::new(fresh.back, 1);
        let _ = to(&mut scope, &mut sink, Page::Gen, 1000, 800);
        let (passes, _) = to(&mut scope, &mut sink, Page::Scope, 1000, 800);
        assert_eq!(passes, BANDS.div_ceil(3), "GEN -> SCOPE");
        assert_eq!(scope.stats.deferred_total, 0, "no scope band waited for a lighter pass");
    }

    /// A band that one light pass could hold but the later passes cannot waits at most
    /// `max_deferred` passes: pass loads one 100 us pass then 900 us passes, band cost 4000 us (100
    /// plus 4000 fits the 4500 us target, 900 + 4000 does not), a 30-band sweep ends within BANDS x
    /// (max_deferred + 1) passes.
    #[test]
    fn one_light_pass_does_not_hold_a_sweep_beyond_the_cap() {
        const FW: PassLimit = PassLimit { target_us: 4500, sweep_us: 3000, max_deferred: 8 };
        let (mut front, mut back) = (Frame::new(), Frame::new());
        let mut sweep: Sweep<'_, Fault> = Sweep::new(&mut back, 1);
        let clock = Cell::new(0u32);
        let mut draw = |_: &mut Frame| clock.set(clock.get() + 4000);
        let mut sink = Sink::default();
        sweep.page_band_us[usize::from(sweep.page)] = [4000; BANDS];
        let limit = usize::from(FW.max_deferred) + 1;
        let mut passes = 0usize;
        loop {
            let used = if passes == 0 { 100 } else { 900 };
            let req: BandMask = if passes == 0 { ALL_BANDS } else { 0 };
            sweep.step_in_pass(
                &mut front,
                &mut draw,
                SweepIo { sink: &mut sink, clock: || clock.get(), backlight: 7 },
                || req,
                used,
                FW,
            );
            passes += 1;
            if sweep.idle() {
                break;
            }
            assert!(passes <= BANDS * limit, "the sweep is still running after {passes} passes");
        }
        assert!(passes <= BANDS * limit, "{passes} passes > {BANDS} bands x {limit}");
        assert_eq!(sink.pushes.len(), BANDS);
        assert!(
            sweep.stats.deferred_total > 0,
            "the 900 us passes did wait for the light pass that never came again"
        );
    }

    /// `last_wall_us` runs from the first pass with a request waiting (deferred passes included) to
    /// the end of the last sweep of all bands, `full_sweeps` counts those sweeps; `clear_deferred`
    /// zeroes both and the deferred counter.
    #[test]
    fn wall_time_counts_the_deferred_passes() {
        let (mut front, mut back) = (Frame::new(), Frame::new());
        let mut sweep: Sweep<'_, Fault> = Sweep::new(&mut back, 1);
        let clock = Cell::new(0u32);
        let mut drawn = Vec::new();
        let mut draw = draw_fn(&clock, &mut drawn);
        let mut sink = Sink::default();
        let mut pass =
            |sweep: &mut Sweep<'_, Fault>, req: BandMask, used: u32, limit: PassLimit| {
                sweep.step_in_pass(
                    &mut front,
                    &mut draw,
                    SweepIo { sink: &mut sink, clock: || clock.get(), backlight: 7 },
                    || req,
                    used,
                    limit,
                );
            };
        let one = PassLimit { target_us: 4500, sweep_us: 150, max_deferred: 3 };
        pass(
            &mut sweep,
            ALL_BANDS,
            500,
            PassLimit { target_us: u32::MAX, sweep_us: u32::MAX, max_deferred: 0 },
        );
        assert_eq!(
            (sweep.idle(), sweep.stats.full_sweeps, sweep.stats.last_wall_us),
            (true, 1, 100 * BANDS as u32),
            "first sweep: wall = its draw time"
        );
        // light pass 500: one band; the clock idles 1000 us (other work); a heavy pass defers; the
        // rest draws
        clock.set(clock.get() + 5);
        pass(&mut sweep, ALL_BANDS, 500, one);
        clock.set(clock.get() + 1000);
        pass(&mut sweep, 0, 4450, one);
        assert_eq!(sweep.stats.deferred_total, 1);
        pass(&mut sweep, 0, 500, PassLimit { sweep_us: u32::MAX, ..one });
        assert!(sweep.idle());
        assert_eq!(
            sweep.stats.last_wall_us,
            100 + 1000 + 100 * (BANDS as u32 - 1),
            "the waiting pass is inside the wall"
        );
        assert_eq!(sweep.stats.full_sweeps, 2);
        // a partial sweep (one band) is no full sweep: neither the counter nor the wall time move
        let wall = sweep.stats.last_wall_us;
        pass(&mut sweep, 1, 500, PassLimit { sweep_us: u32::MAX, ..one });
        assert_eq!(
            (sweep.idle(), sweep.stats.full_sweeps, sweep.stats.last_wall_us),
            (true, 2, wall)
        );
        sweep.clear_deferred();
        assert_eq!(
            (sweep.stats.deferred_total, sweep.stats.full_sweeps, sweep.stats.last_wall_us),
            (0, 0, 0)
        );
    }

    /// `band_us` (LOOP BANDS?) holds each band's own cost from its last drawn pass; a band the last
    /// sweep did not redraw keeps the older value.
    #[test]
    fn band_costs_are_recorded_per_band() {
        let (mut front, mut back) = (Frame::new(), Frame::new());
        let mut sweep: Sweep<'_, Fault> = Sweep::new(&mut back, 1);
        assert!(sweep.band_us().iter().all(|&t| t == 0), "not drawn yet = 0");
        let clock = Cell::new(0u32);
        let mut drawn = Vec::new();
        let mut sink = Sink::default();
        // band b costs 100 + 10 * b ticks (1 tick/us)
        let mut draw = |f: &mut Frame| {
            clock.set(clock.get() + 100 + 10 * f.band() as u32);
            drawn.push(f.band());
        };
        if sweep.idle() {
            sweep.pending |= ALL_BANDS;
        }
        sweep.step(
            &mut front,
            &mut draw,
            SweepIo { sink: &mut sink, clock: &|| clock.get(), backlight: 7 },
            None,
        );
        let want: Vec<u16> = (0..BANDS as u16).map(|b| 100 + 10 * b).collect();
        assert_eq!(sweep.band_us().to_vec(), want);
        // a second sweep of band 2 only, now twice as slow: that entry changes, the others stay
        let mut draw = |f: &mut Frame| clock.set(clock.get() + 2 * (100 + 10 * f.band() as u32));
        if sweep.idle() {
            sweep.pending |= 0b100;
        }
        sweep.step(
            &mut front,
            &mut draw,
            SweepIo { sink: &mut sink, clock: &|| clock.get(), backlight: 7 },
            None,
        );
        let mut want = want;
        want[2] = 240;
        assert_eq!(sweep.band_us().to_vec(), want);
    }

    #[test]
    fn budget_cuts_the_sweep_into_passes() {
        let (mut front, mut back) = (Frame::new(), Frame::new());
        let mut sweep: Sweep<'_, Fault> = Sweep::new(&mut back, 1);
        let clock = Cell::new(0u32);
        let mut drawn = Vec::new();
        let mut draw = draw_fn(&clock, &mut drawn);
        let mut sink = Sink::default();
        // 100 ticks per band, budget 300 us at 1 tick/us: the budget is checked after each push
        // starts, so the pass pushes bands 0, 1, 2 (at 100 and 200 a further band ends <= 300, so
        // it goes on; at 300 it stops).
        if sweep.idle() {
            sweep.pending |= ALL_BANDS;
        }
        sweep.step(
            &mut front,
            &mut draw,
            SweepIo { sink: &mut sink, clock: &|| clock.get(), backlight: 7 },
            Some(300),
        );
        assert_eq!(sink.pushes.iter().map(|p| p.0).collect::<Vec<_>>(), [0, 1, 2]);
        assert!(!sweep.idle());
        assert_eq!(sweep.done, 3);
        let mut passes = 1;
        while !sweep.idle() {
            sweep.step(
                &mut front,
                &mut draw,
                SweepIo { sink: &mut sink, clock: &|| clock.get(), backlight: 7 },
                Some(300),
            );
            passes += 1;
        }
        assert_eq!(
            sink.pushes.iter().map(|p| p.0).collect::<Vec<_>>(),
            (0..BANDS).collect::<Vec<_>>()
        );
        assert_eq!(sink.begins, 1, "palette once");
        assert_eq!(sink.lamp, [(7, BANDS)], "first sweep: backlight after the last band");
        assert_eq!(sweep.stats.last_bands as usize, BANDS);
        assert_eq!(sweep.stats.last_passes, passes);
        assert_eq!(passes as usize, BANDS.div_ceil(3));
        // render + upload time over every pass of the sweep: 100 per band
        assert_eq!(sweep.stats.last_us as usize, BANDS * 100);
        assert_eq!(sweep.stats.max_band_us, 100);
        // no budget: one call = the whole sweep; only requested bands, ascending
        sink.pushes.clear();
        if sweep.idle() {
            sweep.pending |= 0b1010_0100;
        }
        sweep.step(
            &mut front,
            &mut draw,
            SweepIo { sink: &mut sink, clock: &|| clock.get(), backlight: 9 },
            None,
        );
        assert_eq!(sink.pushes.iter().map(|p| p.0).collect::<Vec<_>>(), [2, 5, 7]);
        assert!(sweep.idle());
        assert_eq!((sweep.stats.last_passes, sweep.stats.last_bands), (1, 3));
        // nothing requested: no sweep, no hardware contact
        sweep.step(
            &mut front,
            &mut draw,
            SweepIo { sink: &mut sink, clock: &|| clock.get(), backlight: 9 },
            None,
        );
        assert_eq!(sink.begins, 2);
        assert_eq!(sink.lamp, [(7, BANDS), (9, BANDS)], "a later sweep: backlight at its start");
    }

    /// The backlight comes on with the first whole picture also when a push error or an image load
    /// ends the first sweep early, and at the latest with the sweep after two push errors: a user
    /// would meet a dark screen, or a lit one without the picture.
    #[test]
    fn a_first_sweep_cut_short_still_ends_in_a_lit_screen() {
        let (mut front, mut back) = (Frame::new(), Frame::new());
        let mut sweep: Sweep<'_, Fault> = Sweep::new(&mut back, 1);
        let clock = Cell::new(0u32);
        let mut draw = |_: &mut Frame| clock.set(clock.get() + 100);
        let mut sink = Sink::default();
        // runs `step` with the budget; push `fail` of the call fails; the backlight writes, each
        // with the pushes of this call before it
        let mut step = |sweep: &mut Sweep<'_, Fault>, fail: Option<usize>, budget: Option<u32>| {
            (sink.calls, sink.fail_at) = (0, fail);
            let now: &dyn Fn() -> u32 = &|| clock.get();
            let io = SweepIo { sink: &mut sink, clock: now, backlight: 7 };
            sweep.step(&mut front, &mut draw, io, budget);
            core::mem::take(&mut sink.lamp)
        };
        sweep.pending = ALL_BANDS;
        assert_eq!(step(&mut sweep, Some(2), None), [], "cut");
        assert_eq!(step(&mut sweep, None, None), [(7, BANDS)], "the retry is whole");

        sweep.image_loaded();
        assert_eq!(step(&mut sweep, None, Some(300)), [], "three bands up");
        sweep.image_loaded();
        assert_eq!(step(&mut sweep, None, None), [(7, BANDS)], "every band again, then the light");

        sweep.image_loaded();
        assert_eq!(step(&mut sweep, Some(0), None), []);
        assert_eq!(step(&mut sweep, Some(0), None), []);
        assert_eq!(step(&mut sweep, Some(0), None), [(7, 0)], "a lasting fault: lit all the same");
    }

    #[test]
    fn band_k_is_drawn_into_and_pushed_from_buffer_k_parity() {
        let (mut front, mut back) = (Frame::new(), Frame::new());
        let (fa, ba) = (&raw const front as usize, &raw const back as usize);
        let mut sweep: Sweep<'_, Fault> = Sweep::new(&mut back, 1);
        let clock = Cell::new(0u32);
        let mut drawn = Vec::new();
        let mut draw = draw_fn(&clock, &mut drawn);
        let mut sink = Sink::default();
        // a budget that cuts after every second band: the parity must carry over passes (done
        // counts the sweep)
        loop {
            if sweep.idle() {
                sweep.pending |= ALL_BANDS;
            }
            sweep.step(
                &mut front,
                &mut draw,
                SweepIo { sink: &mut sink, clock: &|| clock.get(), backlight: 0 },
                Some(200),
            );
            if sweep.idle() {
                break;
            }
        }
        assert_eq!(sweep.stats.last_passes as usize, BANDS.div_ceil(2));
        drop(draw);
        assert_eq!(sink.pushes.len(), BANDS);
        for (k, &(band, src, marker)) in sink.pushes.iter().enumerate() {
            assert_eq!(band, k);
            let buf = if k % 2 == 0 { fa } else { ba };
            assert_eq!(
                src - core::mem::offset_of!(Frame, bytes),
                buf,
                "band {k} pushed from buffer {k} & 1"
            );
            assert_eq!(marker, k as u8 & 0x0F, "band {k} pushed with its own drawing");
        }
        assert_eq!(drawn.len(), BANDS);
        for (k, &(band, buf)) in drawn.iter().enumerate() {
            assert_eq!(band, k);
            assert_eq!(buf, if k % 2 == 0 { fa } else { ba }, "band {k} drawn into buffer {k} & 1");
        }
    }

    #[test]
    fn push_error_ends_the_sweep_and_requests_every_band() {
        let (mut front, mut back) = (Frame::new(), Frame::new());
        let mut sweep: Sweep<'_, Fault> = Sweep::new(&mut back, 1);
        let clock = Cell::new(0u32);
        let mut drawn = Vec::new();
        let mut draw = draw_fn(&clock, &mut drawn);
        let mut sink = Sink { fail_at: Some(2), ..Sink::default() };
        if sweep.idle() {
            sweep.pending |= 0b1;
        }
        sweep.step(
            &mut front,
            &mut draw,
            SweepIo { sink: &mut sink, clock: &|| clock.get(), backlight: 3 },
            None,
        );
        assert!(sweep.idle());
        if sweep.idle() {
            sweep.pending |= 0b0110;
        }
        sweep.step(
            &mut front,
            &mut draw,
            SweepIo { sink: &mut sink, clock: &|| clock.get(), backlight: 3 },
            None,
        );
        // band 1 pushed, band 2's push failed: the sweep ended there
        assert_eq!(sink.pushes.iter().map(|p| p.0).collect::<Vec<_>>(), [0, 1]);
        assert!(sweep.idle());
        assert_eq!((sweep.stats.push_errors, sweep.stats.last_push_error), (1, Some(Fault)));
        // the next sweep (no new request) draws every band
        sink.pushes.clear();
        sweep.step(
            &mut front,
            &mut draw,
            SweepIo { sink: &mut sink, clock: &|| clock.get(), backlight: 3 },
            None,
        );
        assert_eq!(
            sink.pushes.iter().map(|p| p.0).collect::<Vec<_>>(),
            (0..BANDS).collect::<Vec<_>>()
        );
        assert_eq!(sweep.stats.last_bands as usize, BANDS);

        // XE: the fault push fails too; finish() returns after one error instead of retrying
        sink.pushes.clear();
        sweep.fail_next_push();
        let mut polls = 0;
        let end = sweep.finish(
            &mut front,
            &mut draw,
            SweepIo { sink: &mut sink, clock: || clock.get(), backlight: 3 },
            || {
                polls += 1;
                0b1000
            },
        );
        assert_eq!(end, SweepEnd::Cut, "a failed push leaves the glass cut");
        assert_eq!((sweep.stats.push_errors, polls), (2, 1));
        assert!(sink.pushes.is_empty());
        assert!(!sweep.push_fault, "the fault test applies to one push only");
        // finish() then runs the re-requested full sweep to the end
        let end = sweep.finish(
            &mut front,
            &mut draw,
            SweepIo { sink: &mut sink, clock: || clock.get(), backlight: 3 },
            || 0,
        );
        assert_eq!(end, SweepEnd::Whole, "the re-requested full sweep reaches the glass whole");
        assert_eq!(sink.pushes.len(), BANDS);
        assert!(sweep.idle());
        assert_eq!(sweep.stats.push_errors, 2);

        // a push error ends finish() also once the statistic stands at its saturation
        sweep.stats.push_errors = u16::MAX;
        sink.pushes.clear();
        sweep.fail_next_push();
        let mut polls = 0;
        sweep.finish(
            &mut front,
            &mut draw,
            SweepIo { sink: &mut sink, clock: || clock.get(), backlight: 3 },
            || {
                polls += 1;
                0b1000
            },
        );
        assert_eq!((sweep.stats.push_errors, polls), (u16::MAX, 1));
        assert!(sink.pushes.is_empty());
    }

    /// The shown values change from A to B (another page: every band differs) after a sweep began
    /// (`running`: one band pushed) or ended, and nothing tracked B: `finish_tracking` leaves every
    /// band with B as its last push, tracking once.
    fn shot_after_change(running: bool) -> ([u8; BANDS], usize) {
        use crate::screen::{Overlay, Page};
        const NO_LIMIT: PassLimit =
            PassLimit { target_us: u32::MAX, sweep_us: u32::MAX, max_deferred: 0 };
        const ONE_BAND: PassLimit = PassLimit { target_us: 4500, sweep_us: 1, max_deferred: 0 };
        let fx = crate::fixture::Fixture::default();
        let m = crate::menu_harness::Menu::default();
        let (mut front, mut back) = (Frame::new(), Frame::new());
        let mut sweep: Sweep<'_, Fault> = Sweep::new(&mut back, 1);
        let clock = Cell::new(0u32);
        // the state the draw shows, written into each band's first pixel
        let shown = Cell::new(1u8);
        let mut draw = |f: &mut Frame| {
            let y0 = f.y0();
            f.set(0, y0, Code::new(shown.get()));
            clock.set(clock.get() + 100);
        };
        let mut sink = Sink::default();
        let a = fx.screen(Page::Scope, &m.menu, &m.user, Overlay::None);
        let b = fx.screen(Page::Gen, &m.menu, &m.user, Overlay::None);
        sweep.track(&a, false);
        sweep.step_in_pass(
            &mut front,
            &mut draw,
            SweepIo { sink: &mut sink, clock: || clock.get(), backlight: 7 },
            || 0,
            0,
            if running { ONE_BAND } else { NO_LIMIT },
        );
        assert_eq!(sweep.idle(), !running);
        assert_eq!(sink.pushes.len(), if running { 1 } else { BANDS });
        shown.set(2);
        let mut tracked = 0;
        let end = sweep.finish_tracking(
            &mut |s| {
                tracked += 1;
                s.track(&b, false);
            },
            &mut front,
            &mut draw,
            SweepIo { sink: &mut sink, clock: || clock.get(), backlight: 7 },
            || 0,
        );
        assert_eq!(end, SweepEnd::Whole);
        assert!(sweep.idle());
        let mut last = [0u8; BANDS];
        for &(band, _, state) in &sink.pushes {
            last[band] = state;
        }
        (last, tracked)
    }

    #[test]
    fn finish_draws_the_values_of_the_call_over_a_running_sweep() {
        let (last, tracked) = shot_after_change(true);
        assert_eq!(last, [2u8; BANDS], "every band's last push shows the values of the call");
        assert_eq!(tracked, 1);
    }

    #[test]
    fn finish_draws_an_untracked_change_of_an_idle_sweep() {
        let (last, tracked) = shot_after_change(false);
        assert_eq!(last, [2u8; BANDS], "every band's last push shows the values of the call");
        assert_eq!(tracked, 1);
    }

    /// A push error ends `finish_tracking` at once as `finish`: one track, no second run.
    #[test]
    fn finish_tracking_ends_at_a_push_error() {
        let (mut front, mut back) = (Frame::new(), Frame::new());
        let mut sweep: Sweep<'_, Fault> = Sweep::new(&mut back, 1);
        let clock = Cell::new(0u32);
        let mut draw = |_: &mut Frame| clock.set(clock.get() + 100);
        let mut sink = Sink::default();
        sweep.pending = ALL_BANDS;
        sweep.fail_next_push();
        let mut tracked = 0;
        let end = sweep.finish_tracking(
            &mut |_| tracked += 1,
            &mut front,
            &mut draw,
            SweepIo { sink: &mut sink, clock: || clock.get(), backlight: 3 },
            || 0,
        );
        assert_eq!((end, tracked), (SweepEnd::Cut, 1));
        assert!(sink.pushes.is_empty());
    }

    /// A failed push ends its sweep and the wall time with it: the retry's `last_wall_us` is the
    /// retry's own, not the time since the failed sweep began.
    #[test]
    fn a_failed_push_starts_the_wall_over() {
        let (mut front, mut back) = (Frame::new(), Frame::new());
        let mut sweep: Sweep<'_, Fault> = Sweep::new(&mut back, 1);
        let clock = Cell::new(0u32);
        let mut drawn = Vec::new();
        let mut draw = draw_fn(&clock, &mut drawn);
        let mut sink = Sink::default();
        sweep.pending = ALL_BANDS;
        sweep.fail_next_push();
        macro_rules! io {
            () => {
                SweepIo { sink: &mut sink, clock: &|| clock.get(), backlight: 3 }
            };
        }
        sweep.step(&mut front, &mut draw, io!(), None);
        assert_eq!(sweep.stats.push_errors, 1);
        clock.set(clock.get() + 1_000_000);
        sweep.step(&mut front, &mut draw, io!(), None);
        assert!(sweep.idle());
        assert_eq!(sweep.stats.last_wall_us, BANDS as u32 * 100, "100 us of drawing per band");
    }

    /// `finish` runs the sweep that a deferral run waited for: the run's count goes, so the next
    /// sweep's load window starts over, with no pass of the sweep before.
    #[test]
    fn finish_ends_a_deferral_run() {
        let (mut front, mut back) = (Frame::new(), Frame::new());
        let mut sweep: Sweep<'_, Fault> = Sweep::new(&mut back, 1);
        let clock = Cell::new(0u32);
        let mut drawn = Vec::new();
        let mut draw = draw_fn(&clock, &mut drawn);
        let mut sink = Sink::default();
        let small = PassLimit { sweep_us: 150, ..LIMIT };
        let wide = PassLimit { target_us: u32::MAX, sweep_us: u32::MAX, max_deferred: 0 };
        macro_rules! io {
            () => {
                SweepIo { sink: &mut sink, clock: || clock.get(), backlight: 7 }
            };
        }
        // a first sweep measures the bands; a light pass starts the next (one band), a heavy defers
        sweep.step_in_pass(&mut front, &mut draw, io!(), || ALL_BANDS, 0, wide);
        sweep.step_in_pass(&mut front, &mut draw, io!(), || ALL_BANDS, 500, small);
        sweep.step_in_pass(&mut front, &mut draw, io!(), || 0, 4450, small);
        assert_eq!(sweep.deferred, 1);
        sweep.finish(&mut front, &mut draw, io!(), || 0);
        assert!(sweep.idle());
        assert_eq!(sweep.deferred, 0);
    }

    /// Run one full sweep (every band) at `budget_us`, band `b` costing `cost(b)` us (1 tick/us);
    /// returns per pass (bands pushed, pass time in us).
    fn sweep_passes(
        sweep: &mut Sweep<'_, Fault>,
        front: &mut Frame,
        cost: &dyn Fn(usize) -> u32,
        budget_us: u32,
    ) -> Vec<(usize, u32)> {
        let clock = Cell::new(0u32);
        let mut draw = |f: &mut Frame| clock.set(clock.get() + cost(f.band()));
        let mut sink = Sink::default();
        let mut passes = Vec::new();
        let mut req = ALL_BANDS;
        loop {
            let (n0, t0) = (sink.pushes.len(), clock.get());
            if sweep.idle() {
                sweep.pending |= core::mem::take(&mut req);
            }
            sweep.step(
                front,
                &mut draw,
                SweepIo { sink: &mut sink, clock: &|| clock.get(), backlight: 0 },
                Some(budget_us),
            );
            passes.push((sink.pushes.len() - n0, clock.get() - t0));
            if sweep.idle() {
                break;
            }
        }
        assert_eq!(
            sink.pushes.iter().map(|p| p.0).collect::<Vec<_>>(),
            (0..BANDS).collect::<Vec<_>>(),
            "sweep completes"
        );
        assert_eq!(sweep.stats.last_passes as usize, passes.len());
        passes
    }

    #[test]
    fn budget_is_predictive_2ms_bands() {
        // 2 ms bands, 3 ms budget (fw SWEEP_BUDGET_US): after one band 2 + 2 > 3, so each pass =
        // one band, 2 ms (the rule 'elapsed < budget' would go on at 2 ms and ended at 4 ms)
        let (mut front, mut back) = (Frame::new(), Frame::new());
        let mut sweep: Sweep<'_, Fault> = Sweep::new(&mut back, 1);
        let passes = sweep_passes(&mut sweep, &mut front, &|_| 2_000, 3_000);
        assert_eq!(passes.len(), BANDS);
        assert!(passes.iter().all(|&(n, us)| n >= 1 && us <= 3_000), "{passes:?}");
        // 1 ms bands (a fresh sweep state: no 2 ms estimate carried over): 1 + 1, 2 + 1 <= 3 go on,
        // 3 + 1 > 3 stops: three bands per pass, never past the budget
        let mut back2 = Frame::new();
        let mut sweep: Sweep<'_, Fault> = Sweep::new(&mut back2, 1);
        let passes = sweep_passes(&mut sweep, &mut front, &|_| 1_000, 3_000);
        assert_eq!(passes.len(), BANDS.div_ceil(3));
        assert!(passes.iter().all(|&(n, us)| n >= 1 && us <= 3_000), "{passes:?}");
    }

    #[test]
    fn budget_is_predictive_4500us_bands() {
        // bands slower than the budget: exactly one per pass (at least one band per call)
        let (mut front, mut back) = (Frame::new(), Frame::new());
        let mut sweep: Sweep<'_, Fault> = Sweep::new(&mut back, 1);
        let passes = sweep_passes(&mut sweep, &mut front, &|_| 4_500, 3_000);
        assert_eq!(passes.len(), BANDS);
        assert!(passes.iter().all(|&(n, us)| n == 1 && us == 4_500), "{passes:?}");
    }

    #[test]
    fn each_band_is_estimated_by_its_own_last_time() {
        // band 0 light (500 us), band 1 heavy (4.5 ms, e.g. the Stats panel), the rest 500 us;
        // budget 3 ms
        let cost = |b: usize| if b == 1 { 4_500 } else { 500 };
        let (mut front, mut back) = (Frame::new(), Frame::new());
        let mut sweep: Sweep<'_, Fault> = Sweep::new(&mut back, 1);
        // first sweep after boot: nothing measured, band 0 (500) predicts 1000 <= 3000, so band 1
        // joins the first pass
        let first = sweep_passes(&mut sweep, &mut front, &cost, 3_000);
        assert_eq!(first[0], (2, 5_000));
        assert_eq!(sweep.sweep_band_us, 4_500);
        assert_eq!(
            (sweep.stats.max_band, sweep.stats.max_band_us),
            (1, 4_500),
            "LOOP SWEEP? names the heavy band"
        );
        // the rest of that sweep is not measured yet: estimated by the 4.5 ms band, 1 band each
        // (500 + 4500 > 3000)
        assert!(first[1..].iter().all(|&(n, _)| n == 1), "{first:?}");
        assert_eq!(*sweep.band_us(), core::array::from_fn(|b| cost(b) as u16));
        // the next sweep: band 1 alone (its own 4.5 ms), every other pass packs 500 us bands (500 +
        // 500 ...)
        let second = sweep_passes(&mut sweep, &mut front, &cost, 3_000);
        assert_eq!(&second[..3], [(1, 500), (1, 4_500), (6, 3_000)]);
        assert!(second[2..].iter().all(|&(_, us)| us <= 3_000), "{second:?}");
        // band 1 light again: its last time (4.5 ms) cuts the pass before it once, then its new
        // time packs it
        let light = sweep_passes(&mut sweep, &mut front, &|_| 500, 3_000);
        assert_eq!(light[0], (1, 500), "band 1 still estimated 4.5 ms: {light:?}");
        assert_eq!(sweep.band_us()[1], 500);
        let packed = sweep_passes(&mut sweep, &mut front, &|_| 500, 3_000);
        assert_eq!(packed.len(), BANDS.div_ceil(6), "500 us bands: 6 per pass: {packed:?}");
        // a band turning slow is unknown as slow until measured: its first sweep overshoots that
        // one pass
        let huge = |b: usize| if b == 3 { 70_000 } else { 500 };
        let first_huge = sweep_passes(&mut sweep, &mut front, &huge, 3_000);
        assert_eq!(first_huge[0], (4, 71_500), "{first_huge:?}");
        // saturating: above 65535 us the entry is u16::MAX (a pass of its own, never a wrapped
        // small estimate)
        assert_eq!(sweep.band_us()[3], u16::MAX);
        let next_huge = sweep_passes(&mut sweep, &mut front, &huge, 3_000);
        assert_eq!(&next_huge[..2], [(3, 1_500), (1, 70_000)]);
    }

    #[test]
    fn one_slow_band_gets_a_pass_of_its_own() {
        // 29 bands of 900 us, one of 7000 us (each position), budget 3000 (fw SWEEP_BUDGET_US): the
        // second full sweep takes <= 12 passes, every pass <= 3000 us except the slow band's, which
        // holds it alone (before the max-based estimate gave one band per pass for the whole sweep,
        // 30 passes)
        for slow in 0..BANDS {
            let cost = |b: usize| if b == slow { 7_000 } else { 900 };
            let (mut front, mut back) = (Frame::new(), Frame::new());
            let mut sweep: Sweep<'_, Fault> = Sweep::new(&mut back, 1);
            sweep_passes(&mut sweep, &mut front, &cost, 3_000);
            let second = sweep_passes(&mut sweep, &mut front, &cost, 3_000);
            assert!(second.len() <= 12, "slow band {slow}: {} passes {second:?}", second.len());
            assert!(
                second.iter().all(|&(n, us)| us <= 3_000 || (n, us) == (1, 7_000)),
                "slow band {slow}: {second:?}"
            );
            assert_eq!(
                second.iter().filter(|&&p| p == (1, 7_000)).count(),
                1,
                "slow band {slow}: {second:?}"
            );
        }
    }

    /// A change of the shown page's bands during a sweep: those the sweep has not reached take the
    /// new state in it, those it drew before the change go into the next sweep. No band is drawn
    /// twice in either, and none is left in the old state.
    #[test]
    fn a_change_during_a_sweep_draws_no_band_twice() {
        use crate::screen::{Overlay, Page};
        const ONE_BAND: PassLimit = PassLimit { target_us: 4500, sweep_us: 1, max_deferred: 0 };
        let fx = crate::fixture::Fixture::default();
        let m = crate::menu_harness::Menu::default();
        let scope = fx.screen(Page::Scope, &m.menu, &m.user, Overlay::None);
        let about = Overlay::About(crate::about::About {
            model: "",
            serial: "",
            firmware: "",
            image_id: 0,
            v3: None,
            on_ms: 0,
            display: scope_core::display_id::DisplayKind::Type1,
        });
        let about = fx.screen(Page::Scope, &m.menu, &m.user, about);
        for reached in 1..BANDS {
            let (mut front, mut back) = (Frame::new(), Frame::new());
            let mut sweep: Sweep<'_, Fault> = Sweep::new(&mut back, 1);
            let clock = Cell::new(0u32);
            let mut drawn = Vec::new();
            let mut draw = draw_fn(&clock, &mut drawn);
            let mut sink = Sink::default();
            let mut pass = |sweep: &mut Sweep<'_, Fault>, s: &Screen<'_>| {
                sweep.track(s, false);
                let io = SweepIo { sink: &mut sink, clock: || clock.get(), backlight: 7 };
                sweep.step_in_pass(&mut front, &mut draw, io, || 0, 0, ONE_BAND);
            };
            (0..reached).for_each(|_| pass(&mut sweep, &scope));
            assert!(!sweep.idle(), "the change falls into the running sweep");
            while !sweep.idle() || sweep.pending != 0 {
                pass(&mut sweep, &about);
            }
            drop(draw);
            let bands: Vec<usize> = drawn.iter().map(|d| d.0).collect();
            assert_eq!(bands, (0..BANDS).chain(0..reached).collect::<Vec<_>>());
            assert_eq!(sink.pushes.iter().map(|p| p.0).collect::<Vec<_>>(), bands);
            assert!(!sweep.page_sweep());
        }
    }

    #[test]
    fn redraw_request_is_taken_once_and_ends_a_test_screen() {
        let mut r = Redraw::default();
        assert_eq!((r.take(), r.test_screen()), (0, None), "nothing requested at boot");
        r.request();
        assert_eq!(r.take(), ALL_BANDS);
        assert_eq!(r.take(), 0, "a request is taken once");

        // SCREEN n: every band, the test screen stays shown over the take
        r.show_test_screen(3);
        assert_eq!(r.test_screen(), Some(3));
        assert_eq!(r.take(), ALL_BANDS);
        assert_eq!((r.take(), r.test_screen()), (0, Some(3)));

        // any live redraw ends it
        r.request();
        assert_eq!((r.test_screen(), r.take()), (None, ALL_BANDS));

        // the sweep polls it at its start: one full sweep per request
        let mut back = Frame::new();
        let mut front = Frame::new();
        let mut sweep: Sweep<'_, Fault> = Sweep::new(&mut back, 1);
        let mut sink = Sink::default();
        let clock = Cell::new(0u32);
        let mut drawn = Vec::new();
        let mut draw = draw_fn(&clock, &mut drawn);
        r.request();
        if sweep.idle() {
            sweep.pending |= r.take();
        }
        sweep.step(
            &mut front,
            &mut draw,
            SweepIo { sink: &mut sink, clock: &|| clock.get(), backlight: 0 },
            None,
        );
        assert_eq!(sink.pushes.len(), BANDS);
        if sweep.idle() {
            sweep.pending |= r.take();
        }
        sweep.step(
            &mut front,
            &mut draw,
            SweepIo { sink: &mut sink, clock: &|| clock.get(), backlight: 0 },
            None,
        );
        assert_eq!(sink.pushes.len(), BANDS, "taken: no second sweep");
    }

    /// A push error that surfaces after `during` ran (the next band already drawn) ends the sweep
    /// the same way: idle, every band requested again, one error counted; the next sweep draws
    /// every band.
    #[test]
    fn a_push_error_after_during_ends_the_sweep_and_requests_every_band() {
        let (mut front, mut back) = (Frame::new(), Frame::new());
        let mut sweep: Sweep<'_, Fault> = Sweep::new(&mut back, 1);
        let clock = Cell::new(0u32);
        let mut drawn = Vec::new();
        let mut draw = draw_fn(&clock, &mut drawn);
        let mut sink = Sink { fail_at: Some(2), err_after_during: true, ..Sink::default() };
        sweep.pending |= 0b0111;
        sweep.step(
            &mut front,
            &mut draw,
            SweepIo { sink: &mut sink, clock: &|| clock.get(), backlight: 3 },
            None,
        );
        // bands 0 and 1 went out, band 2's push ran its `during` and then failed
        assert!(sweep.idle() && sweep.next.is_none());
        assert_eq!(sweep.pending, ALL_BANDS, "every band is requested again");
        assert_eq!((sweep.stats.push_errors, sweep.stats.last_push_error), (1, Some(Fault)));
        assert_eq!(sink.pushes.iter().map(|p| p.0).collect::<Vec<_>>(), [0, 1, 2]);
        assert!(!sweep.page_sweep());
    }

    /// `page_sweep` is set by a page change only, lasts until the first sweep started after the
    /// change ends (a sweep running at the change does not end it), and a failed push ends it too.
    #[test]
    fn page_sweep_spans_the_page_change_sweep_only() {
        use crate::screen::{Overlay, Page};
        const NO_LIMIT: PassLimit =
            PassLimit { target_us: u32::MAX, sweep_us: u32::MAX, max_deferred: 0 };
        // one band a pass: the sweep of a page change spans several passes
        const ONE_BAND: PassLimit = PassLimit { target_us: 4500, sweep_us: 1, max_deferred: 0 };
        let fx = crate::fixture::Fixture::default();
        let m = crate::menu_harness::Menu::default();
        let (mut front, mut back) = (Frame::new(), Frame::new());
        let mut sweep: Sweep<'_, Fault> = Sweep::new(&mut back, 1);
        let clock = Cell::new(0u32);
        let mut draw = |_: &mut Frame| clock.set(clock.get() + 100);
        let mut sink = Sink::default();
        let scope = fx.screen(Page::Scope, &m.menu, &m.user, Overlay::None);
        let gen = fx.screen(Page::Gen, &m.menu, &m.user, Overlay::None);
        // boot on the scope page (slot 0 = the initial slot): no page change
        sweep.track(&scope, false);
        assert!(!sweep.page_sweep(), "the first page is no page change");
        sweep.step_in_pass(
            &mut front,
            &mut draw,
            SweepIo { sink: &mut sink, clock: || clock.get(), backlight: 7 },
            || ALL_BANDS,
            0,
            NO_LIMIT,
        );
        assert!(sweep.idle() && !sweep.page_sweep());
        // the same page again: nothing
        sweep.track(&scope, false);
        assert!(!sweep.page_sweep());
        // a sweep runs (one band a pass) when the page changes: it ends, the page sweep goes on
        sweep.step_in_pass(
            &mut front,
            &mut draw,
            SweepIo { sink: &mut sink, clock: || clock.get(), backlight: 7 },
            || ALL_BANDS,
            0,
            ONE_BAND,
        );
        assert!(!sweep.idle());
        sweep.track(&gen, false);
        assert!(sweep.page_sweep(), "SCOPE -> GEN is a page change");
        let mut passes = 0;
        while !sweep.idle() {
            sweep.step_in_pass(
                &mut front,
                &mut draw,
                SweepIo { sink: &mut sink, clock: || clock.get(), backlight: 7 },
                || 0,
                0,
                ONE_BAND,
            );
            passes += 1;
        }
        assert!(
            passes > 1 && sweep.page_sweep(),
            "the sweep running at the change ended; the page's own sweep is still to come"
        );
        sweep.step_in_pass(
            &mut front,
            &mut draw,
            SweepIo { sink: &mut sink, clock: || clock.get(), backlight: 7 },
            || 0,
            0,
            ONE_BAND,
        );
        assert!(!sweep.idle() && sweep.page_sweep(), "the page's own sweep runs");
        let started = sink.pushes.len() - 1;
        let sweeps = sweep.stats.full_sweeps;
        while !sweep.idle() {
            assert!(sweep.page_sweep());
            sweep.track(&gen, false);
            sweep.step_in_pass(
                &mut front,
                &mut draw,
                SweepIo { sink: &mut sink, clock: || clock.get(), backlight: 7 },
                || 0,
                0,
                ONE_BAND,
            );
        }
        assert!(!sweep.page_sweep(), "the page's sweep ended");
        let own: Vec<usize> = sink.pushes[started..].iter().map(|p| p.0).collect();
        assert_eq!(own, (0..BANDS).collect::<Vec<_>>(), "the page's own sweep pushes all bands");
        assert_eq!(sweep.stats.full_sweeps, sweeps + 1);
        // a failed push ends the page sweep (the retry runs beside the take loop)
        sweep.track(&scope, false);
        assert!(sweep.page_sweep());
        sink.fail_at = Some(sink.calls);
        sweep.step_in_pass(
            &mut front,
            &mut draw,
            SweepIo { sink: &mut sink, clock: || clock.get(), backlight: 7 },
            || 0,
            0,
            NO_LIMIT,
        );
        assert_eq!(sweep.stats.push_errors, 1);
        assert!(!sweep.page_sweep(), "a push error ends it");
    }

    /// Pass model of the GEN -> SCOPE edge: non-take-run pass work 700 us, the scope page's
    /// take-run steps 3000 us a pass (app::take_loop::PASS_BUDGET_US), none in the first pass after
    /// the edge (the take loop is held on the GEN screen until pass_timed sees SCOPE); scope band
    /// costs 730 us, band 28 2156 us. With TakeRunner steps in every pass a sweep takes one band a
    /// pass and the wall time exceeds 100 ms; band 28 waits the cap of 8 passes for a pass as light
    /// as the first one, until `LIGHT_WINDOW` lets it draw at once. With the TakeRunner steps
    /// skipped while `page_sweep`, 3000 us of the pass go to the sweep: 8 passes of 0.7 ms plus the
    /// 23 ms of band work, wall time <= 40 ms, no band waits, and the take-run load returns after.
    #[test]
    fn gen_to_scope_wall_with_the_take_run_steps_held() {
        use crate::screen::{Overlay, Page};
        const FW: PassLimit = PassLimit { target_us: 4500, sweep_us: 3000, max_deferred: 8 };
        const BASE_US: u32 = 700;
        const TAKE_RUN_US: u32 = 3000;
        let fx = crate::fixture::Fixture::default();
        let m = crate::menu_harness::Menu::default();
        let scope = fx.screen(Page::Scope, &m.menu, &m.user, Overlay::None);
        let gen = fx.screen(Page::Gen, &m.menu, &m.user, Overlay::None);
        let clock = Cell::new(0u32);
        let mut draw =
            |f: &mut Frame| clock.set(clock.get() + if f.band() == 28 { 2156 } else { 730 });
        let mut sink = Sink::default();
        let (mut front, mut back) = (Frame::new(), Frame::new());
        let mut sweep: Sweep<'_, Fault> = Sweep::new(&mut back, 1);
        // (wall us, deferred passes, passes, the take-run load of the pass after the sweep)
        let mut edge =
            |sweep: &mut Sweep<'_, Fault>, hold_take_run: bool| -> (u32, u32, usize, u32) {
                // both pages measured, then GEN shown
                for s in [&scope, &gen] {
                    sweep.track(s, false);
                    while !(sweep.idle() && sweep.pending == 0) {
                        sweep.step_in_pass(
                            &mut front,
                            &mut draw,
                            SweepIo { sink: &mut sink, clock: || clock.get(), backlight: 7 },
                            || 0,
                            BASE_US,
                            FW,
                        );
                        sweep.track(s, false);
                    }
                }
                sweep.clear_deferred();
                let load = |sweep: &Sweep<'_, Fault>, n: usize| {
                    let take_run = n > 0 && !(hold_take_run && sweep.page_sweep());
                    BASE_US + if take_run { TAKE_RUN_US } else { 0 }
                };
                let mut n = 0usize;
                loop {
                    // fw pass order: pass_take_run (before) reads page_sweep of the previous
                    // pass_draw; pass_draw tracks + steps
                    let used = load(sweep, n);
                    clock.set(clock.get() + used);
                    sweep.track(&scope, false);
                    sweep.step_in_pass(
                        &mut front,
                        &mut draw,
                        SweepIo { sink: &mut sink, clock: || clock.get(), backlight: 7 },
                        || 0,
                        used,
                        FW,
                    );
                    n += 1;
                    if sweep.idle() && sweep.pending == 0 {
                        return (
                            sweep.stats.last_wall_us,
                            sweep.stats.deferred_total,
                            n,
                            load(sweep, n),
                        );
                    }
                    assert!(n < 1000);
                }
            };
        let (wall, deferred, passes, after) = edge(&mut sweep, false);
        assert!(
            wall > 100_000 && deferred == 0,
            "take_run in every pass: wall {wall} us, deferred {deferred}, {passes} passes"
        );
        assert_eq!(after, BASE_US + TAKE_RUN_US);
        std::eprintln!(
            "take_run in every pass: wall {wall} us, deferred {deferred}, {passes} passes"
        );
        let (wall, deferred, passes, after) = edge(&mut sweep, true);
        std::eprintln!("take_run held: wall {wall} us, deferred {deferred}, {passes} passes");
        assert!(wall <= 40_000, "take_run held: wall {wall} us > 40 ms ({passes} passes)");
        assert!(
            deferred == 0 && passes <= 9,
            "take_run held: wall {wall} us, deferred {deferred}, {passes} passes"
        );
        assert_eq!(
            after,
            BASE_US + TAKE_RUN_US,
            "the take_run steps run again after the page sweep"
        );
    }

    /// A sweep that is no page change (the scope page shown, a redraw of every band requested) runs
    /// beside the take loop: the unit numbers of `gen_to_scope_wall_with_the_take_run_steps_held`
    /// (pass work 700 us, take-run steps 3000 us, scope bands 730 us, band 28 2156 us; fw limit
    /// target 4500, sweep 3000, max_deferred 8). (a) One light pass (no take-run step) at the
    /// request, every later pass heavy: band 28 (3700 + 2156 > 4500, 700 + 2156 fits) comes ~26
    /// passes after the light pass, which is no evidence of another one; the rule `LIGHT_WINDOW`
    /// draws it at once (before: it waited the cap of 8 passes). (b) A light pass every 3rd pass (a
    /// pass train with room in it): the wait is worth it, band 28 waits <= 2 passes and draws in a
    /// light pass.
    #[test]
    fn non_page_sweep_beside_the_take_run_steps_waits_only_on_a_recent_light_pass() {
        use crate::screen::{Overlay, Page};
        const FW: PassLimit = PassLimit { target_us: 4500, sweep_us: 3000, max_deferred: 8 };
        const BASE_US: u32 = 700;
        const TAKE_RUN_US: u32 = 3000;
        let fx = crate::fixture::Fixture::default();
        let m = crate::menu_harness::Menu::default();
        let scope = fx.screen(Page::Scope, &m.menu, &m.user, Overlay::None);
        let clock = Cell::new(0u32);
        let mut draw =
            |f: &mut Frame| clock.set(clock.get() + if f.band() == 28 { 2156 } else { 730 });
        let mut sink = Sink::default();
        let (mut front, mut back) = (Frame::new(), Frame::new());
        let mut sweep: Sweep<'_, Fault> = Sweep::new(&mut back, 1);
        // the scope page shown and measured
        sweep.track(&scope, false);
        while !(sweep.idle() && sweep.pending == 0) {
            sweep.step_in_pass(
                &mut front,
                &mut draw,
                SweepIo { sink: &mut sink, clock: || clock.get(), backlight: 7 },
                || 0,
                BASE_US,
                FW,
            );
            sweep.track(&scope, false);
        }
        assert_eq!((sweep.band_us()[0], sweep.band_us()[28]), (730, 2156));
        // (wall us, deferred passes, passes, load of the pass that drew band 28) of a redraw
        // request at pass 0
        let mut redraw = |sweep: &mut Sweep<'_, Fault>,
                          light: &dyn Fn(usize) -> bool|
         -> (u32, u32, usize, u32) {
            sweep.clear_deferred();
            let mut band28_load = 0;
            for n in 0..1000usize {
                let used = BASE_US + if light(n) { 0 } else { TAKE_RUN_US };
                clock.set(clock.get() + used);
                sweep.track(&scope, false);
                let before = sink.pushes.len();
                let req: BandMask = if n == 0 { ALL_BANDS } else { 0 };
                sweep.step_in_pass(
                    &mut front,
                    &mut draw,
                    SweepIo { sink: &mut sink, clock: || clock.get(), backlight: 7 },
                    || req,
                    used,
                    FW,
                );
                if sink.pushes[before..].iter().any(|p| p.0 == 28) {
                    band28_load = used;
                }
                if sweep.idle() && sweep.pending == 0 {
                    return (
                        sweep.stats.last_wall_us,
                        sweep.stats.deferred_total,
                        n + 1,
                        band28_load,
                    );
                }
            }
            panic!("no complete sweep in 1000 passes");
        };
        let (wall, deferred, passes, _) = redraw(&mut sweep, &|n| n == 0);
        std::eprintln!("(a) one light pass: wall {wall} us, deferred {deferred}, {passes} passes");
        assert_eq!(deferred, 0, "(a) band 28 waited on a light pass {passes} passes old");
        let (wall, deferred, passes, band28_load) = redraw(&mut sweep, &|n| n % 3 == 0);
        std::eprintln!(
            "(b) light pass every 3rd: wall {wall} us, deferred {deferred}, {passes} passes, band 28 in a {band28_load} us pass"
        );
        assert!(
            deferred <= 2,
            "(b) band 28 waits for the next light pass only: deferred {deferred}"
        );
        assert_eq!(band28_load, BASE_US, "(b) band 28 drew in a light pass");
    }
}
