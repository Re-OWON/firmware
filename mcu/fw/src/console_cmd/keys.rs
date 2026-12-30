//! Console domain handler: keys, acquisition start, measure, FFT view, setup queries (cold:
//! mcu/README.md, flash placement).
use super::setup_query;
use crate::pass::keys::cold::key_press;
use crate::pass::keys::fft_view_apply;
use crate::pass::screen::ScanPage;
use crate::pass::selfcal::{CancelCause, selfcal_cancel};
use crate::pass::state::{
    AcqState, AutosetPass, FileState, Pass, Store, Time, UiState, UsbState, Work,
};
use crate::pass::timers::key_acts;
use crate::settings_io::SlotOp;
use crate::{Hw, acquire};
use app::autoset::Next;
use console::reply::keys as reply;
use console::{KeyCmd, Line};
use scope_core::autoset::Found;
use scope_core::channel::ChannelId;
use scope_core::timebase::Tb;
use settings::Slot;
use ui::screen::{FftShown, LabelInputs, fft_label_of};

/// Console lines of keys and acquisition control: KEY, KEY HOLD, ACQ, measurements, FFT, setup
/// query.
#[inline(never)]
pub(super) fn console_keys(out: &mut Line, cmd: KeyCmd, hw: &mut Hw, w: &mut Work<'_>, t: Pass) {
    let Pass { ms, .. } = t;
    let Work { acq, ui, usb, files, .. } = &mut *w;
    match cmd {
        // A console key = a panel key (including the Self-cal cancel of the panel path).
        // the same keyrep path as a held key (press, arrow repeats x1/x5/x25), released after
        // hold_ms
        KeyCmd::Hold(key, hold_ms) => {
            let ok = ui.console_hold.start(key, hold_ms, ms);
            out.say(reply::key_hold(key.name(), hold_ms, ok));
        }
        KeyCmd::Press(key) => {
            // as pass_keys: the backlight rule first (dark: only wakes), then the cancel
            let acts = key_acts(ui, acq.app.settings(), ms, 0, &mut hw.fpga);
            let cancelled = acts
                && selfcal_cancel(
                    &mut hw.fpga,
                    acq,
                    ui,
                    &files.saver.saved.selfcal,
                    CancelCause::Key { dma: &mut hw.dma, clock: hw.clock },
                );
            if cancelled {
                out.say(reply::key_cancel(key.name()));
            } else {
                key_reply(out, hw, w, key, acts, ms);
            }
        }
        KeyCmd::Acquire(tb) => acquire_reply(out, hw, acq, ui, files, tb),
        KeyCmd::Measure(ch) => measure_reply(out, acq, ch),
        KeyCmd::FftQuery => fft_query_reply(out, acq, &ui.cursors),
        KeyCmd::Fft(on) => {
            let view = scope_core::fft::Fft { on, ..Default::default() };
            fft_view_apply(hw, ui, &files.saver.saved.selfcal, acq, &view);
            out.say(reply::fft(on));
        }
        KeyCmd::FftView(cfg) => {
            fft_view_apply(hw, ui, &files.saver.saved.selfcal, acq, &cfg);
            out.say(reply::fft_view());
        }
        KeyCmd::AutosetQuery => autoset_reply(out, ui),
        KeyCmd::SlotQuery => slot_query(out, hw, usb, files),
        KeyCmd::SlotClear(i) => {
            let ok = Slot::new(usize::from(i))
                .is_some_and(|slot| files.saver.slot_op(SlotOp::Clear(slot), ms));
            out.say(reply::slot_clear(i, ok));
        }
        KeyCmd::SetupQuery(part) => {
            setup_query::setup_query(out, usb.cdc_tx, part, acq, ui, files);
        }
    }
}

/// `ACQ [<tb>]`: start the acquisition with the user setup (a timebase re-clamps like a key
/// change).
fn acquire_reply(
    out: &mut Line,
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    files: &FileState,
    tb: Option<Tb>,
) {
    let mut setup = *acq.app.user();
    if let Some(tb) = tb {
        setup.tb = tb;
    }
    // a new timebase, or a position of a held record: the ranges of the record that starts
    app::controls::clamp_ranges(&mut setup, acq.acquire.engine.trig_means(), None);
    // before the restart
    selfcal_cancel(&mut hw.fpga, acq, ui, &files.saver.saved.selfcal, CancelCause::Restart);
    // the user Setup when it started; a running autoset ends
    let mut page = ScanPage::new(&mut ui.sweep, ui.frame, &mut hw.dma, hw.clock);
    let (app, mut ports) = acq.app_view_paged(&mut hw.fpga, &mut page);
    let outcome = app.start(app::command::Start::Acquire(setup), &mut ports);
    if page.shown {
        ui.redraw.request();
    }
    match outcome {
        acquire::Outcome::Started => {
            out.say(reply::acq(reply::AcqOutcome::Started { tb: setup.tb }));
        }
        // ScanDue: never here, a start pauses only with its page (AppPorts::start)
        acquire::Outcome::NoCal | acquire::Outcome::ScanDue => {
            out.say(reply::acq(reply::AcqOutcome::NoCal));
        }
        acquire::Outcome::NotClean { id, map_rev } => {
            out.say(reply::acq(reply::AcqOutcome::NotClean { id, map_rev }));
        }
    }
}

/// `MEAS <ch>`: the measurement report of the shown record.
fn measure_reply(out: &mut Line, acq: &AcqState, ch: ChannelId) {
    match (acq.app.acq_setup(), acq.app.meas_last()[ch.index()]) {
        (Some(setup), Some(u)) => out.say(reply::meas_report(|out| {
            scope_core::measure::report(out, ch, &u, setup, acq.app.settings().probe(ch))
        })),
        (Some(_), None) => out.say(reply::meas_channel_off()),
        (None, _) => out.say(reply::meas_no_acq()),
    }
}

/// `FFT?`: the FFT label of the shown setup and the cursor lines on the spectrum.
fn fft_query_reply(out: &mut Line, acq: &AcqState, cursors: &ui::cursor::Cursors) {
    let shown = acq.app.acq_setup().unwrap_or(*acq.app.user());
    let fft = FftShown {
        table: None, // the marker's peaks, not the table's first row
        ..crate::pass::screen::fft_shown(acq, &shown, cursors)
    };
    let probe = ChannelId::each(|c| acq.app.settings().probe(c));
    let label = LabelInputs::new(&shown, probe, &fft).and_then(|i| fft_label_of(&i));
    out.say(console::fft_query_reply(label.as_ref(), fft.cursors.as_ref().map(|r| &r.lines)));
}

fn key_reply(
    out: &mut Line,
    hw: &mut Hw,
    w: &mut Work<'_>,
    key: ui::menu::Key,
    acts: bool,
    ms: u32,
) {
    // timers: a console key = a panel key, also for the backlight wake (`acts`: key_acts)
    let press = app::keyrep::Press { key, repeat: 0 };
    let (event, note, exempt, did) = key_press(hw, w, press, acts, ms);
    w.pending.loop_exempt |= exempt;
    out.say(reply::key(
        key.name(),
        event,
        app::command::KeyReply(event, did).done().unwrap_or(""),
        note,
    ));
}

/// Console `AUTO?`: the last look of the AUTO key.
fn autoset_reply(out: &mut Line, ui: &UiState) {
    out.say(reply::autoset(ui.autoset_pass.map(|AutosetPass { number, look, .. }| {
        reply::AutosetLook {
            pass: number,
            elapsed_ms: look.elapsed_ms,
            wait_ms: look.wait_ms,
            ranges: look.ranges,
            seen: look.seen,
            next: match look.next {
                Next::Look => "next",
                Next::End(Found::Signal) => "Signal",
                Next::End(Found::NoFrequency) => "NoFrequency",
                Next::End(Found::Nothing) => "Nothing",
                Next::Refused => "refused",
            },
        }
    })));
}

/// Console `SLOT?`: per slot S1..S8 `Saver::load_slot` (read-only; a change not written yet counts
/// as written).
#[inline(never)]
fn slot_query(out: &mut Line, hw: &mut Hw, usb: &mut UsbState, files: &mut FileState) {
    let mut kick = Time::new(hw.clock, &hw.uptime).kick();
    let slots = Slot::ALL.map(|slot| {
        match files.saver.load_slot(
            slot,
            &mut Store::new(&hw.flash, &hw.port_a).drive_on_event(&mut kick, &mut usb.disk),
        ) {
            Ok(Some(_)) => reply::SlotState::Used,
            Ok(None) => reply::SlotState::Empty,
            Err(_) => reply::SlotState::Unknown,
        }
    });
    out.say(reply::slot_query(&slots));
}
