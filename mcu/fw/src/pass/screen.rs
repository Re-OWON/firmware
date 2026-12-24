//! Screen: draw_screen, Sweep, the shot-to-flash save, live input (the FRAME? / SCREENSHOT console handlers live in console_cmd::screen).
use crate::clock::Clock;
use crate::pass::image::{about_input, image_note};
use crate::pass::keys::focus;
use crate::pass::selfcal::SelfCalState;
use crate::pass::state::{About, AcqState, DiagState, FileState, Mode, PowerState, UiState, Work};
use crate::pass::timers::brightness;
use crate::{Hw, acquire, clock, display, dma, msc, shadow, shot_io};

/// Band render + upload time per pass (target: pass max <= 30 ms). Predictive (ui::Sweep::step): a further band
/// starts only if the pass time so far plus that band's own estimate (its last measured time; a band not measured
/// yet: the slowest band of this sweep) is <= this budget; at least one band per pass, so a band slower than the
/// budget = one pass of its own.
const SWEEP_BUDGET_US: u32 = 3_000;
/// Pass target (p99, PLAN loop p99 <= 5 ms): measured from the pass start (pass_power's top), a
/// sweep band starts only if the time the pass already used (shadow steps, console, decode) plus the band's estimate
/// fits this; below the 5 ms bin edge by the estimate error. diag: shadow ~3.5 ms + sweep up to 3 ms (budget
/// counted from the sweep start) + console = 5-10 ms in 1-5 % of the passes with decode on.
const PASS_TARGET_US: u32 = 4_500;
/// Passes in a row whose sweep band waited for a lighter pass (ui::sweep::PassLimit::max_deferred) before one band
/// runs anyway. A band waits only while one of the last ui::sweep::LIGHT_WINDOW (4) passes since the sweep began was
/// light enough to hold it (band estimate + their lightest pass load <= PASS_TARGET_US, ui::sweep::Sweep::step_in_pass;
/// a light pass older than that does not hold a band); a band none of them can hold draws at once.
/// The cap of 8 (per band: passes in a row) bounds the wait of a band that light passes keep renewing: a 30-band sweep
/// ends within 30 x (8 + 1) passes at the worst. LOOP SWEEP? shows the total of deferred passes over all bands and
/// sweeps since LOOP CLEAR (deferred, Sweep::deferred_total; up to 30 x 8 a sweep), the full sweeps and the wall time
/// of the last one.
const SWEEP_MAX_DEFERRED: u16 = 8;
/// The sweep's limit within a pass (ui::sweep::Sweep::step_in_pass).
const SWEEP_PASS_LIMIT: ui::sweep::PassLimit = ui::sweep::PassLimit {
    target_us: PASS_TARGET_US,
    sweep_us: SWEEP_BUDGET_US,
    max_deferred: SWEEP_MAX_DEFERRED,
};
/// The progress-bar percent (0x7D) of the running Self-cal / CSV save, None = no bar (also the FRAME? end line);
/// a screenshot save shows no bar. The one task list (`task::list`).
#[inline(always)] // per pass: stays in the main loop's fast flash (as before the move)
pub(crate) fn task_percent(
    selfcal: &SelfCalState,
    files: &FileState,
    disk: &msc::Disk<'static>,
) -> Option<u8> {
    crate::task::list(selfcal, files, disk).progress()
}

/// What FRAME? draws (draw_screen inputs) and reports (the task progress), as main holds them.
pub(crate) struct FrameState<'a> {
    pub(crate) view: ScreenView<'a>,
    /// the progress-bar percent of the running task (`task_percent`; the FRAME? end line)
    pub(crate) progress: Option<u8>,
    /// The shadow: the span frame last written to the span port (FRAME? S lines).
    pub(crate) shadow: &'a shadow::Shadow,
}

/// Everything `draw_screen` draws from (borrowed field by field from the owners, see `screen_view!`).
#[derive(Clone, Copy)]
pub(crate) struct ScreenView<'a> {
    pub(crate) menu: &'a ui::menu::Menu,
    /// the user's choices (App::settings): option values, measures, decode
    pub(crate) settings: &'a ui::menu::UserSettings,
    pub(crate) cursors: &'a ui::cursor::Cursors,
    pub(crate) user: &'a fpgamap::start::Setup,
    pub(crate) setup: Option<&'a fpgamap::start::Setup>,
    pub(crate) mode: Mode,
    pub(crate) gen: &'a ui::gen_screen::GenSettings,
    pub(crate) gen_ui: &'a ui::gen_screen::GenUi,
    pub(crate) arb_table: &'a fpgamap::gen::TablePreview,
    /// The GEN preview curve (UiState::gen_preview, updated by `pass_draw` before the sweep)
    pub(crate) gen_preview: &'a ui::gen_screen::PreviewCache,
    pub(crate) dmm_ui: &'a dmm::Session,
    pub(crate) about: About,
    pub(crate) counter_shown: (u32, usize, Option<u64>),
    /// The Mask readout (tested, failed) while Hold = Mask (UiState::readout)
    pub(crate) mask_shown: Option<(u32, u32)>,
    pub(crate) meas_values:
        &'a (usize, [Option<fpgamap::measure::Value>; fpgamap::measure::Kind::COUNT]),
    pub(crate) meas_stats: &'a fpgamap::measure::Stats,
    /// the `SCREEN n` test screen shown instead of the live screen
    pub(crate) test_screen: Option<usize>,
    /// `PowerState::input`
    pub(crate) power: ui::main_screen::PowerInput,
    pub(crate) lamp: crate::pass::timers::Lamp,
    /// FPGA trigger wait state (Acquire::triggered) and the trigger means (Acquire::trig_means)
    pub(crate) triggered: bool,
    pub(crate) trig_means: app::controls::Means,
    /// Acquisition ETS state (Shadow::ets_state): the HOR cell's tag
    pub(crate) ets: fpgamap::hold::EtsState,
    /// FFT view config and last finished FFT peak (Shadow::fft_view_cfg, Shadow::fft_peak): the FFT label
    pub(crate) fft_cfg: Option<fpgamap::fft::Fft>,
    pub(crate) fft_peak: Option<((u16, i16), bool)>,
    pub(crate) fft_lanes: [Option<(u16, i16)>; 2],
    pub(crate) fft_table: Option<(usize, fpgamap::fft_peaks::PeakTable)>,
    /// the shown REF state (RefIo::shown)
    pub(crate) refs: ui::refs::RefShown,
    /// the last FPGA image load (UiState::image): the mismatch / missing panel
    pub(crate) image: fpgamap::image::Loaded,
    /// the note line (UiState::note), drawn last
    pub(crate) note: &'a ui::note::Note,
    /// The held record's decode list (AcqState::decode)
    pub(crate) decode: ui::screen::Decoded<'a>,
}

/// A `ScreenView` of the owners (field by field: the sweep and the held flag of `UiState` stay free to borrow mutably).
macro_rules! screen_view {
    ($ui:expr, $acq:expr, $power:expr, $files:expr) => {
        $crate::pass::screen::ScreenView {
            menu: &$ui.menu,
            settings: $acq.app.settings(),
            cursors: &$ui.cursors,
            user: &$acq.app.user(),
            setup: $acq.app.acq_setup().as_ref(),
            mode: $acq.app.mode(),
            gen: $acq.app.gen_settings(),
            gen_ui: $acq.app.gen_ui(),
            arb_table: $files.arb.preview(),
            gen_preview: &$ui.gen_preview,
            dmm_ui: &$ui.dmm_ui,
            about: $ui.about,
            counter_shown: $ui.readout.counter_shown,
            mask_shown: $ui.readout.mask_shown,
            meas_values: &$ui.readout.meas_values,
            meas_stats: &$ui.readout.meas_stats,
            test_screen: $ui.redraw.test_screen().map(usize::from),
            power: $power.input,
            lamp: $ui.lamp,
            triggered: $acq.acquire.engine.triggered(),
            trig_means: $acq.acquire.engine.trig_means(),
            ets: $acq.shadow.ets_state(),
            fft_cfg: $acq.shadow.fft_view_cfg(),
            fft_peak: $acq.shadow.fft_peak(),
            fft_lanes: $acq.shadow.fft_lane_peaks(),
            fft_table: ui::screen::fft_table(
                $acq.app.acq_setup().as_ref().unwrap_or(&$acq.app.user()),
                $acq.shadow.fft_view_cfg(),
                $acq.shadow.fft_traces(),
            ),
            refs: *$files.ref_io.shown(),
            image: $ui.image,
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
        }
    };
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

/// Screenshot(target flash) (Save > File > Image, console SCREENSHOT FLASH): upload this pass's screen (sweep finished)
/// before uploads are held, stop a running recorder for the read-back (acquire::shot_hold), request IMAGE<File no.>.BMP
/// (shot_io: one cluster per pass; its end line `SAVE ...`). Result = the number of the started file; None = the request was refused
/// (a save runs or the read-out claim is refused: the recorder stays as it is, the caller says "Busy").
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub(crate) fn screenshot_flash(
    g: &mut Glass<'_, impl fpgamap::Bus>,
    s: &FrameState<'_>,
    shot: &mut shot_io::ShotIo,
) -> Option<u8> {
    finish_sweep(g, s);
    let number = s.view.settings.get(ui::menu::Setting::FileNumber);
    if !shot.request(number, crate::readout::get()) {
        return None;
    }
    shot_hold_scope(g.ac, g.fpga, s.view.mode, s.view.setup); // one record over the whole read-back
    Some(number)
}

/// Stop the running recorder for a screenshot read-back (acquire::shot_hold) on the scope screen only: the DMM and GEN
/// screens show no trace, so their screenshot leaves the acquisition running.
pub(crate) fn shot_hold_scope(
    ac: &mut acquire::Acquire,
    fpga: &mut impl fpgamap::Bus,
    mode: Mode,
    setup: Option<&fpgamap::start::Setup>,
) {
    if mode == Mode::Osc {
        ac.engine.shot_hold(fpga, setup);
    }
}

/// The held flag of the frame to draw, read from the FPGA (no running acquisition: not held).
#[inline(always)] // every idle draw pass: no call from the hot block into slow flash
fn held_now(
    engine: &fpgamap::acquire::Acquire,
    setup: Option<&fpgamap::start::Setup>,
    fpga: &mut impl fpgamap::Bus,
) -> bool {
    setup.is_some_and(|s| engine.held(fpga, s))
}

/// The drawn frame's held flag, read again from the FPGA while no band sweep runs (a running sweep keeps the flag its
/// bands began with); true when it was refreshed.
pub(crate) fn held_refresh(ui: &mut UiState, acq: &AcqState, fpga: &mut impl fpgamap::Bus) -> bool {
    let idle = ui.sweep.idle();
    if idle {
        ui.held_drawn = held_now(&acq.acquire.engine, acq.app.acq_setup().as_ref(), fpga);
    }
    idle
}

/// A running / requested band sweep finished now with this pass's state (FRAME? and both screenshot targets).
#[inline(never)]
pub(crate) fn finish_sweep(g: &mut Glass<'_, impl fpgamap::Bus>, s: &FrameState<'_>) {
    if g.sweep.idle() {
        *g.held_drawn = held_now(&g.ac.engine, s.view.setup, g.fpga);
    }
    let held = *g.held_drawn;
    sweep_finish(
        g.sweep,
        g.redraw,
        g.frame,
        &mut |f| draw_screen(f, &s.view, held),
        BandHw { fpga: g.fpga, dma: g.dma, clock: g.clock },
        brightness(s.view.settings, s.view.lamp),
    );
}

pub(crate) use ui::screen::fft_label; // the console FFT? reply shares the screen's label values

/// Main screen (live values; the reference view for what is not modelled) + the menu bar into the
/// overlay band (UiState::frame); the pass's flush uploads it. The fw only fills
/// `ui::screen::Screen`; `ui::screen::draw` composes it (z-order there).
fn with_screen<R>(v: &ScreenView<'_>, f: impl FnOnce(&ui::screen::Screen<'_>) -> R) -> R {
    // The chrome shows the running setup (autoset / Self-cal steps included), else the user's setup the keys change
    // (not the defaults while no acquisition runs).
    let shown = v.setup.unwrap_or(v.user);
    let page = ui::screen::page(v.test_screen, v.mode);
    let (_, counter_ch, counter_f) = v.counter_shown;
    let src = shown.trig_source as usize & 1;
    let overlay = ui::screen::overlay_kind(v.about.open, || image_note(&v.image))
        .overlay(|| about_input(&v.about, v.menu.on_ms()));
    f(&ui::screen::Screen {
        page,
        menu: v.menu,
        user: v.settings,
        cursors: v.cursors,
        shown,
        running: v.setup.is_some(),
        cursor_focus: focus(v.menu, v.settings) == app::controls::Focus::Cursor,
        gen: v.gen,
        gen_ui: v.gen_ui,
        arb_table: v.arb_table,
        gen_preview: v.gen_preview,
        dmm_ui: v.dmm_ui,
        counter_freq: counter_f.filter(|_| counter_ch == src && v.setup.is_some()),
        mask: v.mask_shown.map(|(tested, failed)| (failed, tested)),
        meas_values: v.meas_values,
        meas_stats: v.meas_stats,
        power: v.power,
        triggered: v.triggered,
        trig_means: v.trig_means,
        ets: v.ets,
        fft_cfg: v.fft_cfg,
        fft_peak: v.fft_peak,
        fft_lanes: v.fft_lanes,
        fft_table: v.fft_table,
        refs: v.refs,
        overlay,
        note: v.note,
        decode: v.decode,
    })
}

/// The whole screen into `frame` (one band of the sweep).
pub(crate) fn draw_screen(frame: &mut ui::Frame, v: &ScreenView<'_>, held: bool) {
    with_screen(v, |s| ui::screen::draw(frame, s, held));
}

/// The segmented record into the menu (`MenuInputs::segments`: the "Seg k/N" readout, HOR page 3), on the draw
/// pass's idle STATUS read (`held`, no second poll). FPGA rows (0x1C SEG_COUNT, the shown segment's time:
/// `Acquire::segment_view_held`, as scpi_sync's `Acquire::segment_view`) only for a started segmented shown setup; the
/// capacity (`SegShown::max`, the user Setup at the largest choice) only while HOR page 3 shows (the Segments item
/// clamps and wraps at it). Nothing segmented and page 3 not shown: no work. A change redraws (ui::screen::dirty).
// Cold (idle draw passes; returns at once unless segments are in use): own section, kept out of the fast-flash hot
// patterns (fw memory.x T4).
#[inline(never)]
pub(crate) fn seg_sync(
    menu: &mut ui::menu::Menu,
    app: &app::command::App,
    engine: &fpgamap::acquire::Acquire,
    fpga: &mut impl fpgamap::Bus,
    held: bool,
) {
    // the count / capacity math (ui::measure_view::seg_plan); None = no work
    let Some(plan) = ui::measure_view::seg_plan(menu, app.user(), *app.acq_setup()) else { return };
    let rows = if plan.started { engine.segment_view_held(fpga, |_| held) } else { (0, 0, 0) };
    let segments = plan.shown(held, rows);
    menu.set_inputs(menu.inputs().with_segments(segments));
}

/// Band sweep state: the sequencer is `ui::sweep::Sweep` (budget, buffer parity, push errors); its hardware is `BandPush`.
/// The second band buffer is the FRAME_BACK static (boot::init_ui), the clock the DWT cycle counter, the request mask
/// `UiState::redraw` (ui::sweep::Redraw).
pub(crate) type Sweep = ui::sweep::Sweep<'static, dma::DmaError>;

/// Cycle counter ticks per us of the sweep's clock (`Sweep::new`).
pub(crate) const SWEEP_CYCLES_PER_US: u32 = clock::SYSCLK_HZ / 1_000_000;

/// The band sweep's hardware contact: palette, backlight, band pointer (fpgamap::glass::display) and the band push (DMA
/// into OVERLAY_DATA). Built per call over the pass's bus and DMA.
struct BandPush<'a, B: fpgamap::Bus> {
    fpga: &'a mut B,
    dma: &'a mut dma::Dma,
}

impl<B: fpgamap::Bus> ui::sweep::BandSink for BandPush<'_, B> {
    type Error = dma::DmaError;

    fn begin_sweep(&mut self, backlight: u16) {
        display::write_palette(&mut *self.fpga);
        display::set_backlight(&mut *self.fpga, backlight);
    }

    fn push_while(
        &mut self,
        band: usize,
        bytes: &[u8],
        during: impl FnOnce(),
    ) -> Result<(), dma::DmaError> {
        display::begin_band(&mut *self.fpga, band);
        self.dma.push_while(
            &mut *self.fpga,
            bytes,
            fpgamap::glass::display::OVERLAY_DATA_ADDR,
            |_, _| during(),
        )
    }

    /// Bus error test (console XE): a DMA read of a reserved address instead of the band push.
    fn bus_fault(&mut self) -> Result<(), dma::DmaError> {
        self.dma.fault_probe()
    }
}

/// Mark the bands whose drawing changed since the last call (ui::sweep::Sweep::track over the pass's screen values).
#[inline(never)] // its own stack frame (two Drawn)
pub(crate) fn sweep_track(sweep: &mut Sweep, v: &ScreenView<'_>, held: bool) {
    with_screen(v, |s| sweep.track(s, held));
}

/// The hardware a sweep call works with: the pass's bus and DMA (the `BandPush` sink) and the cycle clock.
pub(crate) struct BandHw<'a, B: fpgamap::Bus> {
    pub(crate) fpga: &'a mut B,
    pub(crate) dma: &'a mut dma::Dma,
    pub(crate) clock: Clock,
}

/// Draw + upload bands of a requested redraw within the pass target measured from the pass start (`pass_used_us` = the
/// pass time before this call; ui::sweep::Sweep::step_in_pass).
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

/// Finish a running sweep and run a requested one now (SCREEN, SHOT?, the save hold; ui::sweep::Sweep::finish: a
/// push error ends the call, the main loop retries on its next pass).
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub(crate) fn sweep_finish(
    sweep: &mut Sweep,
    redraw: &mut ui::sweep::Redraw,
    frame: &mut ui::Frame,
    draw: &mut dyn FnMut(&mut ui::Frame),
    io: BandHw<'_, impl fpgamap::Bus>,
    backlight: u16,
) {
    let BandHw { fpga, dma, clock } = io;
    sweep.finish(
        frame,
        draw,
        ui::sweep::SweepIo {
            sink: &mut BandPush { fpga, dma },
            clock: || clock.now_cycles(),
            backlight,
        },
        || redraw.take(),
    );
}

/// The draw pass, the last of a main-loop pass: the progress bar of a running task, then the bands
/// of a requested redraw that fit the pass target. `diag` gives the start of the pass.
#[inline(never)]
pub(crate) fn pass_draw(hw: &mut Hw, w: &mut Work<'_>, power: &PowerState, diag: &DiagState) {
    let Hw { fpga, dma, clock, .. } = hw;
    let clock = *clock;
    let Work { acq, ui, usb, files, .. } = w;
    let percent = task_percent(acq.app.selfcal(), files, &usb.disk);
    if ui.progress_bar.due(percent) && acquire::scope_image(fpga) {
        ui.progress_bar.set(fpga, percent);
    }
    // the pass's upload point: bands of a requested redraw within SWEEP_PASS_LIMIT (the pass target from the pass start), drawn
    // from this moment's state; held while a screenshot runs (the file shows the screen of the key press).
    ui.pass_sw_us = 0;
    if !files.shot.active() {
        let sw_t0 = clock.now_cycles();
        let bl = brightness(acq.app.settings(), ui.lamp);
        if held_refresh(ui, acq, fpga) {
            seg_sync(&mut ui.menu, &acq.app, &acq.acquire.engine, fpga, ui.held_drawn);
        }
        // The GEN preview curve of this moment's setting before any band (samples only on a change)
        ui.gen_preview.update(acq.app.gen_settings());
        sweep_track(&mut ui.sweep, &screen_view!(ui, acq, power, files), ui.held_drawn);
        // a copy: the draw reads ui.redraw's test screen (the sweep's take keeps it)
        let mut redraw = ui.redraw;
        sweep_step(
            &mut ui.sweep,
            &mut redraw,
            ui.frame,
            &mut |f| draw_screen(f, &screen_view!(ui, acq, power, files), ui.held_drawn),
            BandHw { fpga, dma, clock },
            bl,
            clock.us_since(diag.loop_prev),
        );
        ui.redraw = redraw;
        ui.pass_sw_us = clock.us_since(sw_t0);
    }
}
