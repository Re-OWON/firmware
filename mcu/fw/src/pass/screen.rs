//! Screen: draw_screen, Sweep, the shot-to-flash save, live input (the FRAME? / SCREENSHOT console
//! handlers live in console_cmd::screen).
use crate::clock::Clock;
use crate::pass::selfcal::SelfCalState;
use crate::pass::state::{AcqState, DiagState, FileState, Mode, PowerState, UiState, Work};
use crate::{Hw, acquire, clock, display, dma, take_run};
use drivers::ports::Light;
use files::shot::ShotIo;
use scope_core::readout::ReadOut;
use ui::sweep::SweepEnd;

mod cold;
pub(crate) use cold::show_busy_page;

mod hot;
pub(crate) use hot::{draw_screen, fft_lacks_record, held_refresh, sweep_track};

/// Band render + upload time per pass. Predictive (ui::Sweep::step): a further band starts only if
/// the pass time so far plus that band's own estimate (its last measured time; a band not measured
/// yet: the slowest band of this sweep) is <= this budget; at least one band per pass, so a band
/// slower than the budget = one pass of its own.
const SWEEP_BUDGET_US: u32 = 3_000;
/// Pass target (the 99th percentile of the main loop pass stays under 5 ms): measured from the pass
/// start (pass_power's top), a sweep band starts only if the time the pass already used (take-run
/// steps, console, decode) plus the band's estimate fits this; it sits below the 5 ms bin edge by
/// the error of the estimate. Without the limit a pass with take-run work of about 3.5 ms, a sweep
/// of up to 3 ms (the budget is counted from the sweep start) and the console took 5 to 10 ms in 1
/// to 5 % of the passes with decode on.
const PASS_TARGET_US: u32 = 4_500;
/// Passes in a row whose sweep band waited for a lighter pass
/// (`ui::sweep::PassLimit::max_deferred`) before one band runs anyway. A band waits only while one
/// of the last `ui::sweep::LIGHT_WINDOW` passes since the sweep began was light enough to hold it
/// (band estimate + their lightest pass load <= PASS_TARGET_US, `ui::sweep::Sweep::step_in_pass`; a
/// light pass older than that does not hold a band); a band none of them can hold draws at once.
/// The cap of 8 (per band: passes in a row) bounds the wait of a band that light passes keep
/// renewing: a sweep ends within (bands) x (8 + 1) passes at the worst. LOOP SWEEP? shows the total
/// of deferred passes over all bands and sweeps since LOOP CLEAR (deferred,
/// `Sweep::deferred_total`), the full sweeps and the wall time of the last one.
const SWEEP_MAX_DEFERRED: u16 = 8;
/// The sweep's limit within a pass (ui::sweep::Sweep::step_in_pass).
const SWEEP_PASS_LIMIT: ui::sweep::PassLimit = ui::sweep::PassLimit {
    target_us: PASS_TARGET_US,
    sweep_us: SWEEP_BUDGET_US,
    max_deferred: SWEEP_MAX_DEFERRED,
};
/// The progress-bar percent (0x7D) of the running Self-cal / CSV save, None = no bar (also the
/// FRAME? end line); a screenshot save shows no bar. The one task list (`task::list`).
#[inline(always)] // per pass: stays in the main loop's fast flash
pub(crate) fn task_percent(
    selfcal: &SelfCalState,
    files: &FileState,
    disk: &usb_disk::Disk<'static>,
    readout: &ReadOut,
) -> Option<u8> {
    crate::task::list(selfcal, files, disk, readout).progress()
}

/// What FRAME? draws (draw_screen inputs) and reports (the task progress), as main holds them.
pub(crate) struct FrameState<'a> {
    pub(crate) view: ScreenView<'a>,
    /// the progress-bar percent of the running task (`task_percent`; the FRAME? end line)
    pub(crate) progress: Option<u8>,
    /// The take-run: the span frame last written to the span port (FRAME? S lines).
    pub(crate) take_run: &'a take_run::TakeRunner,
}

/// This pass's screen (`screen_view!`) with the two facts beside the picture that a finished sweep
/// or a screenshot needs.
pub(crate) struct ScreenView<'a> {
    pub(crate) screen: ui::screen::Screen<'a>,
    /// The operating mode; `Screen::page` is a test screen's while one shows.
    pub(crate) mode: Mode,
    /// The backlight duty of this pass (per mille).
    pub(crate) duty: u16,
}

impl<'a> ScreenView<'a> {
    /// The running acquisition's setup (None = nothing started).
    pub(crate) fn setup(&self) -> Option<&'a scope_core::setup::Setup> {
        self.screen.running.then_some(self.screen.shown)
    }
}

/// The `ScreenView` of the owners, the one place where the fw fills `ui::screen::Screen`. A macro:
/// it borrows field by field, so the sweep and the held flag of `UiState` stay free to borrow
/// mutably.
macro_rules! screen_view {
    ($ui:expr, $acq:expr, $power:expr, $files:expr) => {{
        let running = $acq.app.acq_setup().as_ref();
        // the running setup (autoset / Self-cal steps included), else the user's setup the keys
        // change (not the defaults while no acquisition runs)
        let shown = running.unwrap_or($acq.app.user());
        let settings = $acq.app.settings();
        let mode = $acq.app.mode();
        let fft_cfg = $acq.take_run.fft_view_cfg();
        let test_screen = $ui.redraw.test_screen().map(usize::from);
        $crate::pass::screen::ScreenView {
            screen: ui::screen::Screen {
                page: ui::screen::page(test_screen, mode),
                menu: &$ui.menu,
                user: settings,
                cursors: &$ui.cursors,
                shown,
                split: running.map_or_else(
                    || shown.acq().split_i16(),
                    |_| $acq.acquire.engine.record().split,
                ),
                tb: running.map_or(shown.tb, |_| $acq.acquire.engine.record().picture_tb(shown.tb)),
                running: running.is_some(),
                cursor_focus: $crate::pass::keys::focus(&$ui.menu, settings)
                    == scope_core::focus::Focus::Cursor,
                gen: $acq.app.gen_settings(),
                gen_ui: $acq.app.gen_ui(),
                arb_table: $files.arb.preview(),
                gen_preview: &$ui.gen_preview,
                dmm_ui: &$ui.dmm_ui,
                counter_freq: ui::screen::counter_freq($ui.readout.counter(), running),
                mask: $ui.readout.mask(),
                meas_values: $ui.readout.meas(),
                meas_stats: $ui.readout.stats(),
                bode_label: $acq.app.bode_label(),
                power: $power.input,
                triggered: $acq.acquire.engine.triggered(),
                trig_means: $acq.acquire.engine.trig_means(),
                ets: $acq.take_run.ets_state(),
                fft: ui::screen::FftShown {
                    cfg: fft_cfg,
                    peak: $acq.take_run.fft_peak(),
                    lanes: $acq.take_run.fft_lane_peaks(),
                    table: ui::screen::fft_table(shown, fft_cfg, $acq.take_run.fft_traces()),
                    no_fft: $crate::pass::screen::fft_lacks_record(&$acq, shown),
                    table_width: core::cell::Cell::new(None),
                },
                refs: *$files.ref_io.shown(),
                overlay: $crate::pass::image::pass_overlay(&$ui.about, &$ui.image, &$ui.menu),
                note: &$ui.note,
                decode: {
                    let (entries, per_px_q8) = $acq.decode.entries();
                    ui::screen::Decoded {
                        entries,
                        per_px_q8,
                        stamp: $acq.decode.stamp(),
                        idle: $acq.decode.idle(),
                        page: $acq.decode.page(),
                    }
                },
            },
            mode,
            duty: $ui.timers.duty(settings),
        }
    }};
}
pub(crate) use screen_view;

/// The band sweep with what it draws into and the hardware it draws over: a screenshot and FRAME?
/// finish the sweep first.
pub(crate) struct Glass<'a, B: fpgamap::Bus> {
    pub(crate) sweep: &'a mut Sweep,
    /// the overlay band (UiState::frame) the dump / the finished sweep draws into
    pub(crate) frame: &'a mut ui::Frame,
    /// the full-screen redraw request (taken by the sweep; FRAME? requests one after its dump)
    pub(crate) redraw: &'a mut ui::sweep::Redraw,
    pub(crate) held_drawn: &'a mut bool,
    pub(crate) fpga: &'a mut B,
    pub(crate) dma: &'a mut dma::Dma,
    pub(crate) clock: Clock,
    /// the acquisition owner (a screenshot holds / releases the recorder)
    pub(crate) ac: &'a mut acquire::Acquire,
}

/// Screenshot(target flash) (Save > File > Image, console SCREENSHOT FLASH): upload this pass's
/// screen (sweep finished) before uploads are held, stop a running recorder for the read-back
/// (acquire::shot_hold), request IMAGE<File no.>.BMP (ShotIo: one cluster per pass; its end line
/// `SAVE ...`). Result = the number of the started file, or why the request was refused
/// (`ShotRefused`; the recorder stays as it is).
pub(crate) fn screenshot_flash(
    g: &mut Glass<'_, impl fpgamap::Bus>,
    s: &FrameState<'_>,
    shot: &mut ShotIo,
) -> Result<u8, ShotRefused> {
    if finish_sweep(g, s) == SweepEnd::Cut {
        return Err(ShotRefused::GlassCut);
    }
    let number = s.view.screen.user.get(ui::menu::Setting::FileNumber);
    if !shot.request(number, g.ac.readout()) {
        return Err(ShotRefused::Busy);
    }
    // one record over the whole read-back
    shot_hold_scope(g.ac, g.fpga, s.view.mode, s.view.setup());
    Ok(number)
}

/// Why a screenshot does not start.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ShotRefused {
    /// A save runs or the read-out claim is refused.
    Busy,
    /// A band push failed while the screen was drawn: the glass is part new, part old
    /// (`SweepEnd::Cut`).
    GlassCut,
}

/// Stop the running recorder for a screenshot read-back (acquire::shot_hold) on the scope screen
/// only: the DMM and GEN screens show no trace, so their screenshot leaves the acquisition running.
pub(crate) fn shot_hold_scope(
    ac: &mut acquire::Acquire,
    fpga: &mut impl fpgamap::Bus,
    mode: Mode,
    setup: Option<&scope_core::setup::Setup>,
) {
    if mode == Mode::Osc {
        ac.engine.shot_hold(fpga, setup);
    }
}

/// The held flag of the frame to draw, read from the FPGA (no running acquisition: not held).
#[inline(always)] // every idle draw pass: no call from the hot block into slow flash
fn held_now(
    engine: &fpgamap::acquire::Acquire,
    setup: Option<&scope_core::setup::Setup>,
    fpga: &mut impl fpgamap::Bus,
) -> bool {
    setup.is_some_and(|s| engine.held(fpga, s))
}

/// A running / requested band sweep finished now with this pass's state (FRAME? and both screenshot
/// targets); only the screenshots read the glass back, so only they look at the result. The held
/// flag is read now and the screen values are tracked once (`Sweep::finish_tracking`): the bands a
/// running sweep drew before this call are drawn again with the new values, so the glass is one
/// state. The flag may change under a running sweep because the tracking sees it; `held_drawn`
/// stays what the glass shows afterwards, for the next pass's tracking.
pub(crate) fn finish_sweep(g: &mut Glass<'_, impl fpgamap::Bus>, s: &FrameState<'_>) -> SweepEnd {
    let held = held_now(&g.ac.engine, s.view.setup(), g.fpga);
    *g.held_drawn = held;
    finish_with(
        g.sweep,
        Some(&mut |sweep| sweep_track(sweep, &s.view, held)),
        g.redraw,
        g.frame,
        &mut draw_screen(&s.view, held),
        BandHw { fpga: g.fpga, dma: g.dma, clock: g.clock },
        s.view.duty,
    )
}

/// The segmented record into the menu (`MenuInputs::segments`: the "Seg k/N" readout, HOR page 3),
/// on the draw pass's idle STATUS read (`held`, no second poll). FPGA rows (0x1C SEG_COUNT, the
/// shown segment's time: `Acquire::segment_view_held`, as remote_facts's `Acquire::segment_view`)
/// only for a started segmented shown setup; the capacity (`SegShown::max`, the user Setup at the
/// largest choice) only while HOR page 3 shows (the Segments item clamps and wraps at it). Nothing
/// segmented and page 3 not shown: no work. A change redraws (ui::screen::dirty).
#[inline(never)]
pub(crate) fn seg_sync(
    menu: &mut ui::menu::Menu,
    app: &app::command::App,
    engine: &fpgamap::acquire::Acquire,
    fpga: &mut impl fpgamap::Bus,
    held: bool,
) {
    // the count / capacity math (ui::menu::seg_plan); None = no work
    let Some(plan) = ui::menu::seg_plan(menu, app.user(), *app.acq_setup()) else { return };
    let rows =
        if plan.started { engine.segment_view_held(fpga, |_| held) } else { Default::default() };
    let segments = plan.shown(held, rows);
    menu.set_inputs(menu.inputs().with_segments(segments));
}

/// Band sweep state: the sequencer is `ui::sweep::Sweep` (budget, buffer parity, push errors); its
/// hardware is `BandPush`. The second band buffer is the FRAME_BACK static (boot::init_ui), the
/// clock the DWT cycle counter, the request mask `UiState::redraw` (ui::sweep::Redraw).
pub(crate) type Sweep = ui::sweep::Sweep<'static, dma::DmaError>;

/// Cycle counter ticks per us of the sweep's clock (`Sweep::new`).
pub(crate) const SWEEP_CYCLES_PER_US: u32 = clock::SYSCLK_HZ / 1_000_000;

/// The band sweep's hardware contact: palette, backlight, band pointer (fpgamap::glass::display)
/// and the band push (DMA into OVERLAY_DATA). Built per call over the pass's bus and DMA.
struct BandPush<'a, B: fpgamap::Bus> {
    fpga: &'a mut B,
    dma: &'a mut dma::Dma,
}

impl<B: fpgamap::Bus> ui::sweep::BandSink for BandPush<'_, B> {
    type Error = dma::DmaError;

    fn begin_sweep(&mut self) {
        display::write_palette(&mut *self.fpga);
    }

    fn set_backlight(&mut self, duty: u16) {
        display::set_backlight(&mut *self.fpga, duty);
    }

    fn push_while(
        &mut self,
        band: usize,
        bytes: &[u8],
        during: impl FnOnce(),
    ) -> Result<(), dma::DmaError> {
        display::begin_band(&mut *self.fpga, band);
        self.dma.push_while(&mut *self.fpga, bytes, |_, _| during())
    }

    /// Bus error test (console XE): a DMA read of a reserved address instead of the band push.
    #[cfg(feature = "debug-cmds")]
    fn bus_fault(&mut self) -> Result<(), dma::DmaError> {
        self.dma.fault_probe()
    }
}

/// The hardware a sweep call works with: the pass's bus and DMA (the `BandPush` sink) and the cycle
/// clock.
pub(crate) struct BandHw<'a, B: fpgamap::Bus> {
    pub(crate) fpga: &'a mut B,
    pub(crate) dma: &'a mut dma::Dma,
    pub(crate) clock: Clock,
}

/// Draw + upload bands of a requested redraw within the pass target measured from the pass start
/// (`pass_used_us` = the pass time before this call; ui::sweep::Sweep::step_in_pass).
pub(crate) fn sweep_step(
    sweep: &mut Sweep,
    redraw: &mut ui::sweep::Redraw,
    frame: &mut ui::Frame,
    draw: &mut dyn FnMut(&mut ui::Frame),
    io: BandHw<'_, impl fpgamap::Bus>,
    backlight: u16,
    pass_used_us: u32,
) {
    let BandHw { fpga, dma, clock } = io;
    sweep.step_in_pass(
        frame,
        draw,
        ui::sweep::SweepIo {
            sink: &mut BandPush { fpga, dma },
            clock: || clock.now_cycles(),
            backlight,
        },
        || redraw.take(),
        pass_used_us,
        SWEEP_PASS_LIMIT,
    );
}

/// Finish a running sweep and run a requested one now (SCREEN, SHOT?, the save hold;
/// ui::sweep::Sweep::finish: a push error ends the call, the main loop retries on its next pass).
/// No tracking: the bands are drawn from the values the closure shows now.
pub(crate) fn sweep_finish(
    sweep: &mut Sweep,
    redraw: &mut ui::sweep::Redraw,
    frame: &mut ui::Frame,
    draw: &mut dyn FnMut(&mut ui::Frame),
    io: BandHw<'_, impl fpgamap::Bus>,
    backlight: u16,
) -> SweepEnd {
    finish_with(sweep, None, redraw, frame, draw, io, backlight)
}

/// `sweep_finish`, tracking the screen values (`Sweep::finish_tracking`) when `track` is given.
fn finish_with(
    sweep: &mut Sweep,
    track: Option<&mut dyn FnMut(&mut Sweep)>,
    redraw: &mut ui::sweep::Redraw,
    frame: &mut ui::Frame,
    draw: &mut dyn FnMut(&mut ui::Frame),
    io: BandHw<'_, impl fpgamap::Bus>,
    backlight: u16,
) -> SweepEnd {
    let BandHw { fpga, dma, clock } = io;
    let io = ui::sweep::SweepIo {
        sink: &mut BandPush { fpga, dma },
        clock: || clock.now_cycles(),
        backlight,
    };
    match track {
        Some(track) => sweep.finish_tracking(track, frame, draw, io, || redraw.take()),
        None => sweep.finish(frame, draw, io, || redraw.take()),
    }
}

/// What a start needs to put the page of the capture phase on the glass before a scan, which holds
/// the main loop for seconds (`AppPorts::start`). The check of a stored phase runs without it.
pub(crate) struct ScanPage<'a> {
    sweep: &'a mut Sweep,
    frame: &'a mut ui::Frame,
    dma: &'a mut dma::Dma,
    clock: Clock,
    /// `ui.redraw.request` is due: the page is on the glass.
    pub(crate) shown: bool,
}

impl<'a> ScanPage<'a> {
    pub(crate) fn new(
        sweep: &'a mut Sweep,
        frame: &'a mut ui::Frame,
        dma: &'a mut dma::Dma,
        clock: Clock,
    ) -> Self {
        ScanPage { sweep, frame, dma, clock, shown: false }
    }
}

/// The light of the Run/Stop key from the state this pass left, also with the backlight off. It
/// stays red while this firmware's image is not running: nothing measures.
pub(crate) fn pass_light(hw: &Hw, acq: &AcqState, ui: &UiState) {
    let facts = app::run_light::Facts {
        mode: acq.app.mode(),
        run: ui::screen::RunMarks {
            started: acq.app.acq_setup().is_some(),
            held: ui.held_drawn,
            triggered: acq.acquire.engine.triggered(),
        },
        meter_hold: ui.dmm_ui.hold(),
        generator_on: acq.app.gen_settings().on,
    };
    let live = ui.image.is_match() && app::run_light::live(&facts);
    hw.run_light.set(&hw.gpiob, if live { Light::Green } else { Light::Red });
}

/// The draw pass, the last drawing step of a main-loop pass: the progress bar of a running task,
/// then the bands of a requested redraw that fit the pass target. `diag` gives the start of the
/// pass.
#[inline(never)]
pub(crate) fn pass_draw(hw: &mut Hw, w: &mut Work<'_>, power: &PowerState, diag: &DiagState) {
    let Hw { fpga, dma, clock, .. } = hw;
    let clock = *clock;
    let Work { acq, ui, usb, files, .. } = w;
    let percent = task_percent(acq.app.selfcal(), files, &usb.disk, acq.acquire.readout());
    if ui.progress_bar.due(percent) && acquire::scope_image(fpga) {
        ui.progress_bar.set(fpga, percent);
    }
    // the pass's upload point: bands of a requested redraw within SWEEP_PASS_LIMIT (the pass target
    // from the pass start), drawn from this moment's state; held while a screenshot runs (the file
    // shows the screen of the key press).
    ui.pass_sw_us = 0;
    if !files.exports.shot.active() {
        let sw_t0 = clock.now_cycles();
        let bl = ui.timers.duty(acq.app.settings());
        if held_refresh(ui, acq, fpga) {
            seg_sync(&mut ui.menu, &acq.app, &acq.acquire.engine, fpga, ui.held_drawn);
        }
        // The GEN preview curve of this moment's setting before any band (samples only on a change)
        ui.gen_preview.update(acq.app.gen_settings());
        // one view for the pass: its bands share what `Screen` keeps over a frame
        let view = screen_view!(ui, acq, power, files);
        sweep_track(&mut ui.sweep, &view, ui.held_drawn);
        // a copy: `sweep_step` takes the request from it and it is written back below (the test
        // screen number was read into `view` above)
        let mut redraw = ui.redraw;
        sweep_step(
            &mut ui.sweep,
            &mut redraw,
            ui.frame,
            &mut draw_screen(&view, ui.held_drawn),
            BandHw { fpga, dma, clock },
            bl,
            clock.us_since(diag.loop_prev),
        );
        ui.redraw = redraw;
        ui.pass_sw_us = clock.us_since(sw_t0);
    }
}
