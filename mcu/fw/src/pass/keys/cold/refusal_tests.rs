//! Host tests of `menu_act_run`'s refusal: an act the save guard refuses does nothing but show the
//! note (FWHOST harness: the fw's own boot on a RAM drive).
use super::menu_act_run;
use crate::acquire::generator;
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
    /// The PC has the unsafe drive.
    Unprotected,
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
            Why::Unprotected => w.usb.disk.serve_unprotected(),
        }
        menu_act_run(hw, &mut w, power, ms, a);
    }
    let note = h.s.ui.note.text().map(String::from);
    h.s.power.battery_force = None;
    h.passes(SETTLE_PASSES);
    let expected = match why {
        Why::Battery => note_text(Message::BatteryLow),
        Why::HostWrite => note_text(Message::UsbHostWriting),
        Why::Unprotected => note_text(Message::DriveUnprotected),
    };
    assert_eq!(note.as_deref(), Some(expected.as_str()), "{a:?} {why:?}: only the refusal note");
    assert_eq!(h.s.files.saver.writes, writes, "{a:?} {why:?}: no settings write");
    assert!(drive_flash::host::image() == image, "{a:?} {why:?}: the drive is unchanged");
}

#[test]
fn every_act_that_writes_the_drive_is_only_a_note_when_refused() {
    for &a in ui::menu::Act::ALL.iter().filter(|a| a.writes_drive()) {
        for why in [Why::Battery, Why::HostWrite, Why::Unprotected] {
            refused_act_does_nothing(a, why);
        }
    }
}

/// A Self-cal refused for want of the factory record: the note says so, and nothing restarts.
#[test]
fn a_selfcal_without_the_factory_record_is_only_its_note() {
    let mut h = Harness::boot(drive_with(&[]));
    assert!(h.s.acq.app.acq_setup().is_some(), "an acquisition runs");
    generator::MASTER.with(|m| m.set(generator::NO_MASTER));
    let ms = h.ms;
    let (hw, mut w, power, ..) = h.s.split();
    power.battery_force = Some(4000);
    menu_act_run(hw, &mut w, power, ms, ui::menu::Act::SelfCal);
    generator::MASTER.with(|m| m.set(generator::MADE_UP_MASTER));
    assert_eq!(h.s.ui.note.text(), Some("No factory calibration record"));
    assert!(h.s.acq.app.acq_setup().is_some(), "the acquisition goes on");
}

/// The confirmed act Unsafe drive.
fn unsafe_drive(h: &mut Harness) {
    let ms = h.ms;
    let (hw, mut w, power, ..) = h.s.split();
    menu_act_run(hw, &mut w, power, ms, ui::menu::Act::Unsafe);
}

/// A drive with a volume, one that does not mount, an empty flash: what was due is written before
/// the PC gets the drive; then a changed setting, a Restore of TABLE.BIN past the refusal and the
/// flush of the power-off leave each byte alone. The next start has the guard's normal drive.
#[test]
fn no_write_of_the_scope_reaches_the_unsafe_drive() {
    let volume = drive_with(&[]);
    let mut damaged = volume.clone();
    damaged[..drive_flash::SECTOR_SIZE].fill(0);
    let empty = vec![0xFF; volume.len()];
    for (name, image) in [("volume", volume), ("damaged", damaged), ("empty", empty)] {
        let mut h = Harness::boot(image);
        let ms = h.ms;
        h.s.files.saver.update(ms, |saved| saved.half_gain[0] ^= 1);
        let due = h.s.files.saver.saved.half_gain;
        unsafe_drive(&mut h);
        assert!(h.s.usb.disk.is_unprotected(), "{name}");
        assert_eq!(h.s.ui.note.text(), Some("No save. Restart: System > System > Unsafe"));
        assert_eq!(h.s.pending.reboot_at, None, "{name}: a mode of the running app");
        let given = drive_flash::host::image();
        let ms = h.ms;
        h.s.files.saver.update(ms, |saved| saved.half_gain[1] ^= 1);
        h.passes(SETTLE_PASSES);
        let restored = crate::drive::restore_table(
            h.s.hw.flash.as_ref().ok(),
            &h.s.hw.port_a,
            &mut || {},
            &mut h.s.usb.disk,
            crate::acquire::generator::calibration(),
        );
        assert_eq!(restored, Err(crate::drive::NotLent::NoDrive), "{name}");
        h.s.power.auto_off_due = true;
        h.passes(2);
        assert!(drive_flash::host::image() == given, "{name}: the drive is the PC's");
        let given_volume = given.clone();
        let next = Harness::boot(given);
        assert!(!next.s.usb.disk.is_unprotected(), "{name}");
        if name == "volume" {
            assert_eq!(next.s.files.saver.saved.half_gain, due, "written before the mode");
            // the PC formats the drive: the file is missing
            let mut formatted = crate::msc_tests::Mem(given_volume);
            let v = fat::Volume::mount(&mut formatted).unwrap();
            formatted.0[v.fat as usize..v.data as usize].fill(0);
            formatted.0[v.fat as usize..][..3].copy_from_slice(&[0xF8, 0xFF, 0xFF]);
            let next = Harness::boot(formatted.0);
            assert_eq!(next.s.files.calib.table, settings::table::State::Missing);
            assert!(next.s.acq.app.settings().table_restore(), "Restore is offered");
        }
    }
}

/// The item pressed again ends the mode by a restart, which writes nothing either.
#[test]
fn the_unsafe_drive_item_again_restarts_the_scope() {
    let mut h = Harness::boot(drive_with(&[]));
    unsafe_drive(&mut h);
    let given = drive_flash::host::image();
    h.s.files.saver.update(h.ms, |saved| saved.half_gain[0] ^= 1);
    unsafe_drive(&mut h);
    let end = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| h.passes(1)));
    assert_eq!(end.unwrap_err().downcast_ref::<&str>(), Some(&"restart"));
    assert!(drive_flash::host::image() == given);
}
