//! Console domain handler: the setup queries `SETUP?`, `SETUP2?`, `SETUP3?`, `SETUP ALL?` (cold:
//! mcu/README.md, flash placement). Their `KeyCmd` words are parsed with the key domain.
use super::queue_reply;
use crate::cdc_tx::TxQueue;
use crate::pass::image::{about_input, image_note};
use crate::pass::state::{AcqState, FileState, UiState};
use console::reply::keys as reply;
use console::{LINE_CAP, Line, SetupPart};

// The three lines of `SETUP ALL?` fit the empty queue at their longest.
const _: () = assert!(3 * LINE_CAP <= TxQueue::CAP);

/// Answers a setup query. `All` queues the first two lines itself; the caller queues `out`, as for
/// every command. One handler run = one pass: nothing changes between the three.
#[inline(never)]
pub(super) fn setup_query(
    out: &mut Line,
    tx: &mut TxQueue,
    part: SetupPart,
    acq: &AcqState,
    ui: &UiState,
    files: &FileState,
) {
    let mut queue_line = |out: &mut Line| {
        queue_reply(tx, out.as_bytes());
        *out = Line::new();
    };
    if matches!(part, SetupPart::User | SetupPart::All) {
        setup_reply(out, acq, ui);
        if part == SetupPart::User {
            return;
        }
        queue_line(out);
    }
    if part != SetupPart::Held {
        setup2_reply(out, acq, ui, files);
        if part == SetupPart::Overlay {
            return;
        }
        queue_line(out);
    }
    held_detail(out, ui, acq);
}

/// `SETUP2?`: the rest of the overlay `SETUP?` has no room for.
fn setup2_reply(out: &mut Line, acq: &AcqState, ui: &UiState, files: &FileState) {
    let st = acq.app.settings();
    let shown = files.ref_io.shown();
    let missing = shown.missing();
    out.say(reply::setup2(&reply::Setup2 {
        fft: acq.take_run.fft_view_cfg().filter(|f| f.on).map(|f| reply::FftView {
            source: u16::from(f.source.option()),
            window: u16::from(f.window.wire_code()),
            size: u16::from(f.size.wire_code()),
            zoom: u16::from(f.zoom),
            start_bin: f.start_bin,
        }),
        refs: core::array::from_fn(|k| shown.info(k)),
        missing: missing.as_ref().map(|(slot, why)| (*slot, *why)),
        mask: ui.readout.mask().is_some(),
        invert: scope_core::channel::ChannelId::each(|c| st.invert(c)),
        hold: st.hold(),
        refresh: st.get(scope_core::user::Setting::Refresh),
        // The same predicates `pass::image::pass_overlay` uses (About beats the image panel)
        held: reply::Held {
            menu: ui.menu.is_open(),
            list: ui.menu.list_open(),
            seg: ui::readouts::seg_line(ui.menu.segments()).is_some(),
            overlay: crate::pass::image::overlay_code(&ui.about, &ui.image),
            selfcal: ui.menu.selfcal_running(),
            note: crate::pass::notes::shown_note(ui, acq).is_some(),
        },
        // The same values `pass/screen.rs` hands `ui::screen::Screen` (Mask as (failed, tested),
        // the counter before its trigger-source filter)
        mask_counts: ui.readout.mask(),
        fft_peak: acq.take_run.fft_peak(),
        fft_lanes: acq.take_run.fft_lane_peaks(),
        counter: (ui.readout.counter().ch.index(), ui.readout.counter().milli_hz),
    }));
}

/// `SETUP?`: the user setup, its overlay inputs and whether the shown record matches it.
fn setup_reply(out: &mut Line, acq: &AcqState, ui: &UiState) {
    let u = &acq.app.user();
    let st = acq.app.settings();
    // the chrome's remaining inputs: `ui::screen::live_input` reads depth, h_pos, slope,
    // coupling, the Trigger Coupling /
    // Probe / Math menu values and `xy` (roll) besides what the first fields carry
    let more = reply::SetupMore {
        trig_ac: st.get(scope_core::user::Setting::TriggerCoupling) == 1,
        math: st.math(),
        probe: scope_core::channel::ChannelId::each(|c| st.probe(c).factor()),
        // The overlay state `ui::screen::draw` reads from the user settings, the decode job's
        // idle reason
        overlay: reply::SetupOverlay {
            decode: st.stored_decode().0,
            decode_why: scope_core::decode::job::Idle::word(acq.decode.idle()),
            show: st.show(),
            measures: st.measures(),
            measure_source: st.measure_source().index(),
            counter: st.get(scope_core::user::Setting::Counter) == 1,
            cursor: [
                st.get(scope_core::user::Setting::CursorType),
                st.get(scope_core::user::Setting::CursorActive),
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
        acq.app.acq_setup().is_some_and(|a| a == *acq.app.user()),
        &more,
    ));
}

/// Console `SETUP3?`: the detail of the held states `SETUP2?` flags.
fn held_detail(out: &mut Line, ui: &UiState, acq: &AcqState) {
    let overlay = crate::pass::image::overlay_code(&ui.about, &ui.image);
    let about = (overlay == 1).then(|| about_input(&ui.about, ui.menu.on_ms()));
    let image = image_note(&ui.image).filter(|_| overlay == 2);
    out.say(reply::setup3(&reply::Setup3 {
        path: ui.menu.path_code(acq.app.settings()),
        on_ms: ui.menu.on_ms(),
        upgrade: ui.menu.upgrade().wire_code(),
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
        armed: ui.menu.confirm_slot(),
        item_note: ui.menu.note_shown().map(|(a, t)| (a.code(), t)),
    }));
}
