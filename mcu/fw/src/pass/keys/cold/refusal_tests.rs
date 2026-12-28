//! Host tests of `menu_act_run`'s refusal: an act the save guard refuses does
//! nothing but show the note (FWHOST harness: the fw's own boot on a RAM drive).
use super::menu_act_run;
use crate::console_cmd::host_harness::{Harness, PASS_MS, drive_with};
use crate::drive_flash;
use ui::note::Message;

/// Passes that cover the saver's debounce (settings_io::DEBOUNCE_MS) and an export's files pass.
const SETTLE_PASSES: u32 = 5000 / PASS_MS;

/// How the guard refuses.
#[derive(Clone, Copy, Debug)]
enum Why {
    /// Battery below the flash floor (`battery_force` 3400 mV).
    Battery,
    /// The PC wrote the drive 100 ms ago.
    HostWrite,
}

fn note_text(message: Message) -> String {
    let h = Harness::boot(drive_with(&[]));
    let ms = h.ms;
    h.s.ui.note.show(ms, message);
    h.s.ui.note.text().map(String::from).expect("the note text")
}

/// One refused act: only the note; no slot change armed, no write, no export file.
fn refused_act_does_nothing(a: ui::menu::Act, why: Why) {
    let mut h = Harness::boot(drive_with(&[]));
    let image = drive_flash::host::image();
    let writes = h.s.files.saver.writes;
    let ms = h.ms;
    {
        let (hw, mut w, power, ..) = h.s.split();
        match why {
            Why::Battery => power.battery_force = Some(3400),
            Why::HostWrite => {
                power.battery_force = Some(4000);
                w.usb.host_write_ms = Some(ms - 100);
            }
        }
        menu_act_run(hw, &mut w, power, ms, a);
    }
    let note = h.s.ui.note.text().map(String::from);
    h.s.power.battery_force = None;
    h.passes(SETTLE_PASSES);
    let expected = match why {
        Why::Battery => note_text(Message::BatteryLow),
        Why::HostWrite => note_text(Message::UsbHostWriting),
    };
    assert_eq!(note.as_deref(), Some(expected.as_str()), "{a:?} {why:?}: only the refusal note");
    assert_eq!(h.s.files.saver.writes, writes, "{a:?} {why:?}: no settings write");
    assert!(drive_flash::host::image() == image, "{a:?} {why:?}: the drive is unchanged");
}

#[test]
fn every_act_that_writes_the_drive_is_only_a_note_when_refused() {
    for &a in ui::menu::Act::ALL.iter().filter(|a| a.writes_drive()) {
        for why in [Why::Battery, Why::HostWrite] {
            refused_act_does_nothing(a, why);
        }
    }
}

/// A Self-cal refused for want of the factory record: the note says so, and nothing restarts.
#[test]
fn a_selfcal_without_the_factory_record_is_only_its_note() {
    let mut h = Harness::boot(drive_with(&[]));
    assert!(h.s.acq.app.acq_setup().is_some(), "an acquisition runs");
    crate::acquire::generator::NO_MASTER.with(|m| m.set(true));
    let ms = h.ms;
    let (hw, mut w, power, ..) = h.s.split();
    power.battery_force = Some(4000);
    menu_act_run(hw, &mut w, power, ms, ui::menu::Act::SelfCal);
    crate::acquire::generator::NO_MASTER.with(|m| m.set(false));
    assert_eq!(h.s.ui.note.text(), Some("No factory calibration record"));
    assert!(h.s.acq.app.acq_setup().is_some(), "the acquisition goes on");
}
