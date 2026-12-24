//! Console domain handler: keys, acquisition start, measure, FFT view, setup / phase queries (cold: memory.x slow block by module pattern).
use crate::pass::image::{about_input, image_note};
use crate::pass::keys::{fft_view_apply, key_name, key_press};
use crate::pass::screen::fft_label;
use crate::pass::selfcal::{key_cancels_selfcal, selfcal_cancel};
use crate::pass::state::{
    AcqState, FileState, Pass, PowerState, Store, Time, UiState, UsbState, Work,
};
use crate::pass::timers::key_acts;
use crate::{Hw, acquire};
use console::reply::keys as reply;
use console::{KeyCmd, Line};

/// Console lines of keys and acquisition control: KEY, KEY HOLD, ACQ, measurements, FFT, setup query.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
pub(super) fn console_keys(
    out: &mut Line,
    cmd: KeyCmd,
    hw: &mut Hw,
    w: &mut Work<'_>,
    power: &PowerState,
    t: Pass,
) {
    let Pass { ms, .. } = t;
    let Work { acq, ui, usb, files, .. } = &mut *w;
    match cmd {
        // A console key = a panel key (including the Self-cal cancel of the panel path).
        KeyCmd::Key(key)
            if key_cancels_selfcal(acq, ui, &files.saver.saved.selfcal, &mut hw.fpga) =>
        {
            out.say(reply::key_cancel(key_name(key)));
        }
        // the same keyrep path as a held key (press, arrow repeats x1/x5/x25), released after hold_ms
        KeyCmd::KeyHold(key, hold_ms) => {
            let ok = ui.console_hold.start(key, hold_ms, ms);
            out.say(reply::key_hold(key_name(key), hold_ms, ok));
        }
        KeyCmd::Key(key) => key_reply(out, hw, w, power, key, ms),
        KeyCmd::Acquire(tb) => acquire_reply(out, hw, acq, ui, files, tb),
        KeyCmd::Measure(ch) => measure_reply(out, acq, ch),
        KeyCmd::FftQuery => fft_query_reply(out, acq),
        KeyCmd::Fft(on) => {
            let view = fpgamap::fft::Fft { on, ..Default::default() };
            fft_view_apply(&mut hw.fpga, ui, &files.saver.saved.selfcal, acq, &view);
            out.say(reply::fft(on));
        }
        KeyCmd::FftView(cfg) => {
            fft_view_apply(&mut hw.fpga, ui, &files.saver.saved.selfcal, acq, &cfg);
            out.say(reply::fft_view());
        }
        // The rest of the overlay `SETUP?` has no room for (the host render of `uirender --scope` takes both replies)
        KeyCmd::Setup2Query => setup2_reply(out, acq, ui, files),
        // The detail of the held states `SETUP2?` flags (the host render of `uirender --scope` draws them from it)
        KeyCmd::Setup3Query => held_detail(out, ui, acq),
        KeyCmd::SlotQuery => slot_query(out, hw, usb, files),
        KeyCmd::SlotClear(i) => {
            let ok = files.saver.slot_op(crate::settings_io::SlotOp::Clear(i as usize), ms);
            out.say(reply::slot_clear(i, ok));
        }
        KeyCmd::SetupQuery => setup_reply(out, acq, ui),
    }
}

/// `ACQ [<tb>]`: start the acquisition with the user setup (a timebase re-clamps like a key change).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
fn acquire_reply(
    out: &mut Line,
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    files: &FileState,
    tb: Option<u8>,
) {
    let mut setup = *acq.app.user();
    if let Some(tb) = tb {
        setup.tb = tb;
        // a new timebase re-clamps h position + level like a key change
        app::controls::clamp_ranges(&mut setup, acq.acquire.engine.trig_means());
    }
    selfcal_cancel(&mut hw.fpga, acq, ui, &files.saver.saved.selfcal); // before the restart
    // the user Setup when it started; a running autoset ends
    let (app, mut ports) = acq.app_view(&mut hw.fpga);
    let outcome = app.start(app::command::Start::Acquire(setup), &mut ports);
    match outcome {
        acquire::Outcome::Started => {
            out.say(reply::acq(reply::AcqOutcome::Started { tb: setup.tb }));
        }
        acquire::Outcome::NoCal => out.say(reply::acq(reply::AcqOutcome::NoCal)),
        acquire::Outcome::NotClean(id, rev) => {
            out.say(reply::acq(reply::AcqOutcome::NotClean { id, map_rev: rev }));
        }
    }
}

/// `MEAS <ch>`: the measurement report of the shown record.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
fn measure_reply(out: &mut Line, acq: &AcqState, ch: u8) {
    let ch = ch as usize;
    match (acq.app.acq_setup(), acq.app.meas_last()[ch & 1]) {
        (Some(setup), Some(u)) => out.say(reply::meas_report(|out| {
            fpgamap::measure::report(
                out,
                ch,
                &u,
                setup,
                u64::from(acq.app.settings().probe_factor(ch)),
            )
        })),
        (Some(_), None) => out.say(reply::meas_channel_off()),
        (None, _) => out.say(reply::meas_no_acq()),
    }
}

/// `FFT?`: the FFT label of the shown setup.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
fn fft_query_reply(out: &mut Line, acq: &AcqState) {
    let shown = acq.app.acq_setup().unwrap_or(*acq.app.user());
    out.say(console::fft_query_reply(
        fft_label(
            &shown,
            acq.shadow.fft_view_cfg(),
            acq.shadow.fft_peak(),
            acq.shadow.fft_lane_peaks(),
            [0, 1].map(|c| acq.app.settings().probe_factor(c)),
        )
        .as_ref(),
    ));
}

/// `SETUP2?`: the rest of the overlay `SETUP?` has no room for.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
fn setup2_reply(out: &mut Line, acq: &AcqState, ui: &UiState, files: &FileState) {
    let st = acq.app.settings();
    let shown = files.ref_io.shown();
    let missing = shown.missing();
    out.say(reply::setup2(&reply::Setup2 {
        fft: acq.shadow.fft_view_cfg().filter(|f| f.on).map(|f| reply::FftView {
            source: u16::from(f.source.option()),
            window: f.window as u16,
            size: f.size as u16,
            zoom: u16::from(f.zoom),
            start_bin: f.start_bin,
        }),
        refs: core::array::from_fn(|k| shown.info(k)),
        missing: missing.as_ref().map(|(slot, why)| (*slot, *why)),
        mask: ui.readout.mask_shown.is_some(),
        invert: [st.invert(0), st.invert(1)],
        hold: st.hold(),
        refresh: st.get(fpgamap::user::Setting::Refresh),
        // The same predicates `ui::screen::draw` / `with_screen` use (About beats the image panel)
        held: reply::Held {
            menu: ui.menu.is_open(),
            list: ui.menu.list_open(),
            seg: ui::measure_view::seg_line(ui.menu.segments()).is_some(),
            overlay: crate::pass::image::overlay_code(&ui.about, &ui.image),
            selfcal: ui.menu.selfcal_running(),
            note: crate::pass::notes::shown_note(ui, acq).is_some(),
        },
        // The same values `pass/screen.rs` hands `ui::screen::Screen` (Mask as (failed, tested), the counter before its trigger-source filter)
        mask_counts: ui.readout.mask_shown.map(|(tested, failed)| (failed, tested)),
        fft_peak: acq.shadow.fft_peak(),
        fft_lanes: acq.shadow.fft_lane_peaks(),
        counter: (ui.readout.counter_shown.1, ui.readout.counter_shown.2),
    }));
}

/// `SETUP?`: the user setup, its overlay inputs and whether the shown record matches it.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
fn setup_reply(out: &mut Line, acq: &AcqState, ui: &UiState) {
    let u = &acq.app.user();
    let st = acq.app.settings();
    // the chrome's remaining inputs: `ui::screen::live_input` reads depth, h_pos, slope, coupling, the Trigger Coupling /
    // Probe / Math menu values and `xy` (roll) besides what the first fields carry
    let more = reply::SetupMore {
        trig_ac: st.get(fpgamap::user::Setting::TriggerCoupling) == 1,
        math: st.math(),
        probe: [st.probe_factor(0), st.probe_factor(1)],
        // The overlay state `ui::screen::draw` reads from the user settings, the decode job's idle reason
        overlay: reply::SetupOverlay {
            decode: st.stored_decode().0,
            decode_why: fpgamap::decode_job::Idle::word(acq.decode.idle()),
            show: st.show(),
            measures: st.measures(),
            measure_source: st.measure_source() as u8,
            counter: st.get(fpgamap::user::Setting::Counter) == 1,
            cursor: [
                st.get(fpgamap::user::Setting::CursorType),
                st.get(fpgamap::user::Setting::CursorActive),
            ],
            cursor_pos: [
                ui.cursors.rows[0],
                ui.cursors.rows[1],
                ui.cursors.cols[0],
                ui.cursors.cols[1],
            ],
            trend: st.trend(),
            seg: st.seg_choice(),
        },
    };
    out.say(reply::setup(
        u,
        // the shown record's split is the MCU's, never the user's: compared without it
        acq.app.acq_setup().is_some_and(|a| {
            fpgamap::start::Setup { rec_split: fpgamap::start::RecSplit::NONE, ..a }
                == *acq.app.user()
        }),
        &more,
    ));
}

/// `KEY <key>`: a console key = a panel key, also for the backlight wake; the reply names the menu event.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
fn key_reply(
    out: &mut Line,
    hw: &mut Hw,
    w: &mut Work<'_>,
    power: &PowerState,
    key: ui::menu::Key,
    ms: u32,
) {
    // timers: a console key = a panel key, also for the backlight wake.
    let acts = key_acts(w.ui, w.acq.app.settings(), ms, 0, &mut hw.fpga);
    let press = app::keyrep::Press { key, repeat: 0 };
    let (event, note, exempt, did) = key_press(hw, w, press, acts, power.battery_force, ms);
    w.pending.loop_exempt |= exempt;
    out.say(reply::key(key_name(key), event, app::command::KeyReply(event, did).done(), note));
}

/// Console `SETUP3?`: the detail of the held states `SETUP2?` flags.
fn held_detail(out: &mut Line, ui: &UiState, acq: &AcqState) {
    let overlay = crate::pass::image::overlay_code(&ui.about, &ui.image);
    let about = (overlay == 1).then(|| about_input(&ui.about, ui.menu.on_ms()));
    let image = image_note(&ui.image).filter(|_| overlay == 2);
    out.say(reply::setup3(&reply::Setup3 {
        path: ui.menu.path_code(acq.app.settings()),
        on_ms: ui.menu.on_ms(),
        upgrade: ui.menu.upgrade() as u8,
        seg: ui.menu.segments(),
        about: about.as_ref().map(|a| reply::AboutPanel {
            serial: a.serial,
            firmware: a.firmware,
            image_id: a.image_id,
            v3: a.v3,
            on_ms: a.on_ms,
        }),
        image: image.as_ref().map(|n| reply::ImagePanel {
            missing: n.missing,
            ready: n.ready,
            id: n.id,
            map_rev: n.map_rev,
            expect: n.expect,
        }),
        image_kind: image.as_ref().and_then(|n| n.kind),
        note: crate::pass::notes::shown_note(ui, acq).map(|n| (n.error, n.text)),
        // The confirm prompt and the item-box note the menu draws
        armed: ui.menu.armed(),
        item_note: ui.menu.note_shown().map(|(a, t)| (a.code(), t)),
    }));
}

/// Console `SLOT?`: per slot S1..S8 `Saver::load_slot` (read-only; a change not written yet counts as written).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
fn slot_query(out: &mut Line, hw: &mut Hw, usb: &mut UsbState, files: &mut FileState) {
    let mut kick = Time::new(hw.clock, &hw.uptime).kick();
    let mut slots = [reply::SlotState::Unknown; 8];
    for (i, s) in slots.iter_mut().enumerate() {
        *s = match files
            .saver
            .load_slot(i, &mut Store::new(&hw.flash, &hw.port_a).drive(&mut kick, &mut usb.disk))
        {
            Ok(Some(_)) => reply::SlotState::Used,
            Ok(None) => reply::SlotState::Empty,
            Err(_) => reply::SlotState::Unknown,
        };
    }
    out.say(reply::slot_query(&slots));
}
