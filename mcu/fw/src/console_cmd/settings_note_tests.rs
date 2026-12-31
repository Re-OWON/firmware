//! Host tests of the boot notes for a start on factory settings (FWHOST harness: the fw's own boot
//! on a RAM drive).
use super::host_harness::{Harness, drive_with};
use crate::drive_flash;
use crate::settings_io::Opened;

/// Offsets of the sectors of the drive image that hold a settings copy.
fn copies(image: &[u8]) -> Vec<usize> {
    (0..image.len() / 512).map(|i| i * 512).filter(|&a| image[a..a + 4] == *b"NSET").collect()
}

/// A drive whose settings file holds a valid record (with a generator zero and half gains) in both
/// copies.
fn saved_drive() -> Vec<u8> {
    let mut h = Harness::boot(drive_with(&[]));
    for k in 0..2i16 {
        let ms = h.ms;
        h.s.files.saver.update(ms, |s| (s.gen_zero, s.half_gain) = (Some(5 + k), [3, 4]));
        h.passes(crate::settings_io::MIN_INTERVAL_MS / super::host_harness::PASS_MS + 500);
    }
    assert_eq!(h.s.files.saver.writes, 2);
    let image = drive_flash::host::image();
    assert_eq!(copies(&image).len(), 2);
    image
}

fn note_of(h: &Harness) -> (Option<String>, &'static str) {
    (h.s.ui.note.text().map(String::from), h.s.ui.note.tag())
}

#[test]
fn fresh_and_loaded_starts_show_no_settings_note() {
    let h = Harness::boot_bare(drive_with(&[]));
    assert_eq!(h.s.files.saver.opened, Opened::Fresh);
    assert!(!note_of(&h).0.is_some_and(|t| t.contains("ettings")), "{:?}", note_of(&h));
    let h = Harness::boot_bare(saved_drive());
    assert_eq!(h.s.files.saver.opened, Opened::Loaded);
    assert!(!note_of(&h).0.is_some_and(|t| t.contains("ettings")));
}

#[test]
fn fresh_and_loaded_starts_arm_no_write() {
    for image in [drive_with(&[]), saved_drive()] {
        let mut h = Harness::boot(image);
        h.passes(20_000 / super::host_harness::PASS_MS);
        assert_eq!(h.s.files.saver.writes, 0);
    }
}

#[test]
fn damaged_start_notes_loses_nothing_the_file_kept_and_loads_next_time() {
    let mut image = saved_drive();
    for a in copies(&image) {
        image[a + 40] ^= 0xFF; // payload byte: the CRC fails, the magic stays
    }
    let mut h = Harness::boot_bare(image);
    assert_eq!(h.s.files.saver.opened, Opened::Damaged);
    assert_eq!(note_of(&h), (Some("Settings lost - factory settings loaded".into()), "Lost"));
    assert_eq!(h.s.ui.note.tone(), ui::note::Tone::Error);
    // the blocks of the file that the open took are in the record the armed write makes
    assert_eq!(
        (h.s.files.saver.saved.gen_zero, h.s.files.saver.saved.half_gain),
        (Some(6), [3, 4])
    );
    h.passes(2 * crate::settings_io::DEBOUNCE_MS / super::host_harness::PASS_MS);
    assert_eq!(h.s.files.saver.writes, 1);
    let h2 = Harness::boot_bare(drive_flash::host::image());
    assert_eq!(h2.s.files.saver.opened, Opened::Loaded);
    assert!(!note_of(&h2).0.is_some_and(|t| t.contains("ettings")));
    assert_eq!(
        (h2.s.files.saver.saved.gen_zero, h2.s.files.saver.saved.half_gain),
        (Some(6), [3, 4])
    );
}

#[test]
fn other_version_start_hints_and_loads_next_time() {
    let mut image = saved_drive();
    for a in copies(&image) {
        image[a + 4] = image[a + 4].wrapping_add(1);
    }
    let mut h = Harness::boot_bare(image);
    assert_eq!(h.s.files.saver.opened, Opened::OtherVersion);
    assert_eq!(note_of(&h), (Some("Settings format changed - factory settings".into()), "Format"));
    assert_eq!(h.s.ui.note.tone(), ui::note::Tone::Hint);
    assert_eq!(
        (h.s.files.saver.saved.gen_zero, h.s.files.saver.saved.half_gain),
        (Some(6), [3, 4])
    );
    h.passes(2 * crate::settings_io::DEBOUNCE_MS / super::host_harness::PASS_MS);
    assert_eq!(Harness::boot_bare(drive_flash::host::image()).s.files.saver.opened, Opened::Loaded);
}

/// The note line holds one text: the last of the boot calls is the one on the screen.
#[test]
fn boot_note_order_self_cal_then_settings() {
    let mut h = Harness::boot_bare(drive_with(&[]));
    let shown = |h: &mut Harness, opened: Opened, selfcal: bool| {
        h.s.ui.note.clear();
        h.s.files.calib.table = settings::table::State::Equal;
        h.s.files.saver.opened = opened;
        h.s.files.saver.saved.selfcal = selfcal.then_some(scope_core::selfcal::ZERO);
        h.s.files.saver.saved.selfcal_on = None;
        crate::pass::selfcal::boot_notes(&mut *h.s.ui, &mut *h.s.acq, &*h.s.files, 0);
        h.s.ui.note.text().map(String::from)
    };
    let only_selfcal = shown(&mut h, Opened::Loaded, true);
    assert_eq!(only_selfcal.as_deref(), Some("Self-cal needed"), "self-cal alone");
    let both = shown(&mut h, Opened::Damaged, true);
    assert_eq!(
        both.as_deref(),
        Some("Settings lost - factory settings loaded"),
        "settings after self-cal needed"
    );
    assert_ne!(only_selfcal.as_deref(), both.as_deref());
}

/// The correction is stored with the image on the screen, whatever the acquisition knows of it, so
/// the next boot asks for no new Self-cal.
#[test]
fn a_stored_self_cal_asks_for_no_new_one_at_the_next_boot() {
    let h = Harness::boot_bare(drive_with(&[]));
    assert!(h.s.ui.image.is_match());
    let (ui, saver, ms) = (&mut *h.s.ui, &mut h.s.files.saver, h.ms);
    crate::pass::selfcal::store_correction(saver, &ui.image, scope_core::selfcal::ZERO, ms);
    ui.note.clear();
    crate::pass::selfcal::selfcal_boot_note(ui, &saver.saved, ms);
    assert_eq!(ui.note.text(), None);
    saver.saved.selfcal_on = None;
    crate::pass::selfcal::selfcal_boot_note(ui, &saver.saved, ms);
    assert!(ui.note.text().is_some(), "a correction without its image");
}

/// No flash on the board and a foreign NSETUP.BIN: no store, nothing armed, the matching notes.
#[test]
fn no_flash_and_foreign_file_are_no_store() {
    let mut h = Harness::boot_bare(drive_with(&[]));
    let mut buf = [0u8; fat::SECTOR];
    let mut kick = || {};
    let mut saver = crate::settings_io::Saver::new();
    saver.open(&mut crate::drive::Drive::boot(None, &h.s.hw.port_a, &mut kick), &mut buf, 0);
    assert_eq!((saver.opened, saver.has_store()), (Opened::NoDrive, false));
    assert_eq!(saver.no_store(), ui::note::FileResult::NoDrive, "Save > Setting says why");
    core::mem::swap(&mut h.s.files.saver, &mut saver);
    crate::pass::selfcal::boot_notes(&mut *h.s.ui, &mut *h.s.acq, &*h.s.files, 0);
    core::mem::swap(&mut h.s.files.saver, &mut saver);
    assert_eq!(h.s.ui.note.text(), Some("No drive - settings are not kept"));
    h.passes(20_000 / super::host_harness::PASS_MS);
    assert_eq!(saver.writes, 0);
    // a file of another size under the name: BadFile at open
    let mut foreign = drive_with(&[]);
    {
        struct M<'a>(&'a mut Vec<u8>);
        impl fat::Disk for M<'_> {
            type Error = ();
            fn read(&mut self, a: u32, b: &mut [u8]) -> Result<(), ()> {
                b.copy_from_slice(self.0.get(a as usize..a as usize + b.len()).ok_or(())?);
                Ok(())
            }
            fn write_sector(&mut self, a: u32, d: &fat::Sector) -> Result<(), ()> {
                self.0[a as usize..a as usize + d.len()].copy_from_slice(d);
                Ok(())
            }
        }
        let mut d = M(&mut foreign);
        let v = fat::Volume::mount(&mut d).unwrap();
        let mut s = [0u8; fat::SECTOR];
        v.create_len(&mut d, &mut s, "SYSTEM", "NSETUP.BIN", 3 * fat::SECTOR as u32).unwrap();
    }
    let h2 = Harness::boot_bare(foreign);
    assert_eq!((h2.s.files.saver.opened, h2.s.files.saver.has_store()), (Opened::NoStore, false));
    assert_eq!(
        h2.s.files.saver.no_store(),
        ui::note::FileResult::NotUsable,
        "the reason of the boot note"
    );
    assert_eq!(h2.s.ui.note.text(), Some("Drive not usable: System > System > Unsafe"));
    assert_eq!(h2.s.ui.note.tone(), ui::note::Tone::Error);
}

/// A full drive without NSETUP.BIN: the start note and the refusals of Save > Setting name the full
/// drive. "Not usable" would send the owner to a format, which also erases his Self-cal.
#[test]
fn a_start_on_a_full_drive_says_that_the_drive_is_full() {
    let mut full = drive_with(&[]);
    full[0x40006..0x41000].fill(0xFF); // the FAT behind SYSTEM and TABLE.BIN: all in use
    let h = Harness::boot_bare(full);
    assert_eq!(note_of(&h), (Some("Drive full - settings are not kept".into()), "DriveFull"));
    assert_eq!(h.s.ui.note.tone(), ui::note::Tone::Error);
    let saver = &h.s.files.saver;
    assert_eq!((saver.opened.name(), saver.has_store()), ("DriveFull", false));
    assert_eq!(saver.no_store(), ui::note::FileResult::Full);
}

/// The boot saves the calibration (SYSTEM/CALIB.BIN) without a note; the next start keeps the file
/// as it is.
#[cfg(feature = "debug-cmds")]
#[test]
fn boot_saves_the_calibration_once() {
    let mut h = Harness::boot(drive_with(&[]));
    assert_eq!(h.line("CALIB?"), "CALIB copy equal\r\n");
    let image = drive_flash::host::image();
    let at =
        (0..image.len() / 512).map(|i| i * 512).find(|&a| image[a..a + 4] == *b"CALB").unwrap();
    assert_eq!(image[at + 12..at + 4096], crate::acquire::generator::calibration()[..4084]);
    let mut other = image.clone();
    other[at + 12 + 8000] ^= 1; // one bit of the data: damaged, so written again
    Harness::boot(other);
    assert_eq!(drive_flash::host::image()[at..at + 12288], image[at..at + 12288]);
}

// ---- SYSTEM/TABLE.BIN: the boot note, the System menu item and its action ----

fn table_note(h: &Harness) -> Option<String> {
    h.s.ui.note.text().map(String::from)
}

/// The confirmed item: `restore_act` as `menu_act_run` calls it (the harness has no DMA double, so
/// no `pass_menu_act`).
fn run_restore(h: &mut Harness) {
    use crate::pass::state::{Store, Time};
    let ms = h.ms;
    let s = &mut h.s;
    crate::pass::keys::cold::restore_act(
        Time::new(s.hw.clock, &s.hw.uptime),
        Store::new(&s.hw.flash, &s.hw.port_a),
        s.acq,
        s.ui,
        s.usb,
        s.files,
        ms,
    );
}

/// The item of System page 2 F3 as the user sees it.
fn restore_slot(h: &Harness) -> ui::menu::Item {
    ui::menu::shown_page_for(&ui::menu::SYSTEM, 1, h.s.acq.app.settings())[2]
}

#[test]
fn boot_with_a_differing_table_shows_the_note_and_the_menu_item() {
    let h = Harness::boot_bare(drive_with(&[]));
    assert_eq!(h.s.files.calib.table, settings::table::State::Differs);
    assert_eq!(table_note(&h).as_deref(), Some("TABLE.BIN changed: System 2/2 > Restore"));
    assert!(matches!(restore_slot(&h), ui::menu::Item::Action { act: ui::menu::Act::Restore, .. }));
}

/// The call order of `boot_notes` is what decides: TABLE.BIN after Self-cal, before the settings
/// note.
#[test]
fn table_note_comes_after_selfcal_needed_and_before_the_settings_note() {
    use settings::table::State;
    let mut h = Harness::boot_bare(drive_with(&[]));
    let shown = |h: &mut Harness, table: State, opened: Opened, selfcal: bool| {
        h.s.ui.note.clear();
        h.s.files.calib.table = table;
        h.s.files.saver.opened = opened;
        h.s.files.saver.saved.selfcal = selfcal.then_some(scope_core::selfcal::ZERO);
        h.s.files.saver.saved.selfcal_on = None;
        crate::pass::selfcal::boot_notes(&mut *h.s.ui, &mut *h.s.acq, &*h.s.files, 0);
        (h.s.ui.note.text().map(String::from), h.s.ui.note.tone())
    };
    let white = ui::note::Tone::Hint;
    assert_eq!(
        shown(&mut h, State::Differs, Opened::Loaded, false),
        (Some("TABLE.BIN changed: System 2/2 > Restore".into()), white)
    );
    assert_eq!(
        shown(&mut h, State::Missing, Opened::Loaded, false),
        (Some("TABLE.BIN missing: System 2/2 > Restore".into()), white)
    );
    assert_eq!(shown(&mut h, State::Equal, Opened::Loaded, false).0, None);
    assert_eq!(
        shown(&mut h, State::NoVolume, Opened::Loaded, false).0,
        None,
        "an unusable drive has its own note, no second one"
    );
    // the TABLE.BIN note replaces Self-cal needed (shown with the table equal) ...
    assert_eq!(
        shown(&mut h, State::Equal, Opened::Loaded, true).0.as_deref(),
        Some("Self-cal needed")
    );
    let both = shown(&mut h, State::Differs, Opened::Loaded, true);
    assert_eq!(both.0.as_deref(), Some("TABLE.BIN changed: System 2/2 > Restore"), "{both:?}");
    // ... and every red note replaces it
    let red = shown(&mut h, State::Differs, Opened::Damaged, true);
    assert_eq!(
        (red.0.as_deref(), red.1),
        (Some("Settings lost - factory settings loaded"), ui::note::Tone::Error)
    );
    let no_store = shown(&mut h, State::Missing, Opened::NoStore, false);
    assert_eq!(no_store.0.as_deref(), Some("Drive not usable: System > System > Unsafe"));
    // the item is set by boot_notes itself (the last call above: Missing)
    assert!(
        matches!(restore_slot(&h), ui::menu::Item::Action { act: ui::menu::Act::Restore, .. }),
        "Missing offers Restore"
    );
}

#[test]
fn restore_action_writes_the_file_and_the_item_goes() {
    let mut h = Harness::boot(drive_with(&[]));
    assert!(matches!(restore_slot(&h), ui::menu::Item::Action { act: ui::menu::Act::Restore, .. }));
    h.s.ui.note.clear();
    run_restore(&mut h);
    assert_eq!(h.s.files.calib.table, settings::table::State::Equal);
    assert_eq!(
        (table_note(&h).as_deref(), h.s.ui.note.tone()),
        (Some("TABLE.BIN restored"), ui::note::Tone::Info)
    );
    assert_eq!(restore_slot(&h), ui::menu::Item::Empty, "Equal: the slot is empty again");
    // the file on the drive is the one the check reads
    let image = drive_flash::host::image();
    assert_eq!(
        settings::table::keep(
            &mut MemDisk(image),
            &mut [0; fat::SECTOR],
            crate::acquire::generator::calibration(),
            fpgamap::adc_side::GAIN_CELL,
            false
        ),
        settings::table::State::Equal
    );
}

#[test]
fn restore_action_on_an_unusable_drive_is_red_and_keeps_the_item_state() {
    // a drive with no volume (all erased): the file cannot be written
    let len = drive_with(&[]).len();
    let mut h = Harness::boot(vec![0xff; len]);
    assert_eq!(h.s.files.calib.table, settings::table::State::NoVolume);
    h.s.ui.note.clear();
    run_restore(&mut h);
    assert_eq!(
        (table_note(&h).as_deref(), h.s.ui.note.tone()),
        (Some("TABLE.BIN not restored"), ui::note::Tone::Error)
    );
    assert_eq!(h.s.files.calib.table, settings::table::State::NoVolume);
}

/// The drive image as a `fat::Disk` for the check above.
struct MemDisk(Vec<u8>);
impl fat::Disk for MemDisk {
    type Error = ();
    fn read(&mut self, addr: u32, buf: &mut [u8]) -> Result<(), ()> {
        let a = addr as usize;
        buf.copy_from_slice(self.0.get(a..a + buf.len()).ok_or(())?);
        Ok(())
    }
    fn write_sector(&mut self, _: u32, _: &fat::Sector) -> Result<(), ()> {
        Err(())
    }
}
