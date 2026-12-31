//! Host tests of the end of Save Setting and Factory Setting (FWHOST harness: the fw's own passes
//! on a RAM drive): what the note line says, what S1 holds then and after the next settings save.
use crate::console_cmd::host_harness::{Harness, PASS_MS, drive_with};
use crate::drive_flash;
use crate::settings_io::{DEBOUNCE_MS, MIN_INTERVAL_MS, SlotOp, State, defaults};
use app::command::Command;
use settings::Slot;
use ui::menu::{Act, Setting};

/// Passes after which a slot change has been tried.
const TRY_PASSES: u32 = 20;
/// Passes after which a changed setting is on the drive, whatever was written before.
const SETTLE_PASSES: u32 = (DEBOUNCE_MS + MIN_INTERVAL_MS) / PASS_MS + TRY_PASSES;

fn act(h: &mut Harness, act: Act) {
    let (hw, mut work, ..) = h.s.split();
    crate::pass::keys::cold::setting_act(hw, &mut work, h.ms, act);
}

/// What Recall Setting of S1 gives.
fn s1(h: &mut Harness) -> Option<State> {
    let (hw, work, ..) = h.s.split();
    let crate::pass::state::Io { time, store, .. } = hw.io();
    let mut kick = time.kick();
    let mut drive = store.drive(&mut kick, &mut work.usb.disk);
    work.files.saver.load_slot(Slot::ALL[0], &mut drive).ok().expect("S1 reads")
}

fn note(h: &Harness) -> Option<&str> {
    h.s.ui.note.text()
}

/// File no. goes on by `steps`, as the owner's key presses take it.
fn step_file_number(h: &mut Harness, steps: u8) {
    let (app, mut ports) = h.s.acq.app_view(&mut h.s.hw.fpga);
    let mut values = app.settings().values();
    values[Setting::FileNumber as usize] += steps;
    assert_eq!(app.apply(Command::MenuValues(&values), &mut ports), Ok(true));
}

/// A running scope whose S1 holds the returned state; one setting is another one since.
fn with_s1() -> (Harness, State) {
    let mut h = Harness::boot(drive_with(&[]));
    h.s.ui.note.clear(); // the boot note of the test drive
    act(&mut h, Act::SaveSetting);
    h.passes(TRY_PASSES);
    assert_eq!(note(&h), Some("Saved to S1"));
    let saved = s1(&mut h).expect("S1 is saved");
    step_file_number(&mut h, 1);
    h.passes(SETTLE_PASSES);
    assert_ne!(h.s.files.saver.saved.current, saved);
    h.s.ui.note.clear();
    (h, saved)
}

/// The flash takes data again.
fn repair_flash() {
    drive_flash::host::load(drive_flash::host::image());
}

/// A changed setting reaches the repaired drive without a note.
fn change_a_setting(h: &mut Harness) {
    repair_flash();
    h.s.ui.note.clear();
    let writes = h.s.files.saver.writes;
    // two steps: another number than the drive holds, also from the defaults
    step_file_number(h, 2);
    for _ in 0..SETTLE_PASSES {
        h.passes(1);
        assert_eq!(note(h), None, "no key was pressed");
    }
    assert_eq!(h.s.files.saver.writes, writes + 1, "the changed setting is saved");
}

#[test]
fn a_save_setting_told_as_failed_is_not_written_later() {
    let (mut h, saved) = with_s1();
    drive_flash::host::wear_out();
    act(&mut h, Act::SaveSetting);
    h.passes(TRY_PASSES);
    assert_eq!(note(&h), Some("Write error - not saved"));
    assert!(s1(&mut h) == Some(saved), "Recall gives what the drive holds");
    change_a_setting(&mut h);
    assert!(s1(&mut h) == Some(saved), "S1 stays as it was");
}

/// The console's `SLOT CLR 1`.
#[test]
fn a_slot_clear_told_as_failed_is_not_written_later() {
    let (mut h, saved) = with_s1();
    drive_flash::host::wear_out();
    let ms = h.ms;
    assert!(h.s.files.saver.slot_op(SlotOp::Clear(Slot::ALL[0]), ms));
    h.passes(TRY_PASSES);
    assert_eq!(note(&h), Some("Write error - not saved"));
    assert!(s1(&mut h) == Some(saved), "Recall gives what the drive holds");
    change_a_setting(&mut h);
    assert!(s1(&mut h) == Some(saved), "S1 stays as it was");
}

#[test]
fn a_failed_factory_setting_is_told_and_keeps_the_slots() {
    let (mut h, saved) = with_s1();
    drive_flash::host::wear_out();
    act(&mut h, Act::FactorySetting);
    h.passes(TRY_PASSES);
    assert_eq!(note(&h), Some("Write error - S1-S8 not erased"));
    assert!(s1(&mut h) == Some(saved), "Recall gives what the drive holds");
    change_a_setting(&mut h);
    assert!(s1(&mut h) == Some(saved), "S1 stays as it was");
}

/// The defaults that run after a failed Factory Setting are tried again at power-off.
#[test]
fn the_power_off_saves_the_defaults_of_a_failed_factory_setting() {
    let (mut h, saved) = with_s1();
    // the record on the drive is not the defaults: a power-off that writes nothing leaves it
    let before = h.s.files.saver.saved.current;
    assert_ne!(before.menu, defaults().menu, "the drive holds another setting than the defaults");
    drive_flash::host::wear_out();
    act(&mut h, Act::FactorySetting);
    h.passes(TRY_PASSES);
    repair_flash();
    h.s.power.auto_off_due = true;
    h.passes(1);
    let mut next = Harness::boot_bare(drive_flash::host::image());
    let start = next.s.files.saver.saved.current;
    let want = (defaults().setup, defaults().menu);
    assert_eq!((start.setup, start.menu), want, "the defaults are on the drive");
    assert!(s1(&mut next) == Some(saved), "S1 stays as it was");
}

#[test]
fn a_slot_change_waits_for_a_busy_drive_and_is_no_failure() {
    for (key, end) in [(Act::SaveSetting, Some("Saved to S1")), (Act::FactorySetting, None)] {
        let (mut h, saved) = with_s1();
        let (writes, errors) = (h.s.files.saver.writes, h.s.files.saver.errors);
        h.pc_starts_a_drive_read();
        h.passes(2);
        assert!(h.s.usb.disk.busy(), "the transfer runs");
        act(&mut h, key);
        h.passes(TRY_PASSES);
        assert_eq!((note(&h), h.s.files.saver.writes), (None, writes), "{key:?} waits");
        while h.s.usb.disk.busy() {
            h.pc_takes_drive_data();
            h.passes(1);
        }
        h.passes(TRY_PASSES);
        assert_eq!(note(&h), end, "{key:?}");
        assert_eq!((h.s.files.saver.writes, h.s.files.saver.errors), (writes + 1, errors));
        assert!(s1(&mut h) != Some(saved), "{key:?} is done");
    }
}
