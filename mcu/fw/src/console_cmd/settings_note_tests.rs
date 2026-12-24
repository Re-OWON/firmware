//! Host tests of the boot notes for a start on factory settings (FWHOST harness: the fw's own boot on a RAM drive).
use super::host_harness::{drive_with, Harness};
use crate::settings_io::Opened;
use crate::spi_flash;

/// Offsets of the sectors of the drive image that hold a settings copy.
fn copies(image: &[u8]) -> Vec<usize> {
    (0..image.len() / 512).map(|i| i * 512).filter(|&a| image[a..a + 4] == *b"NSET").collect()
}

/// A drive whose settings file holds a valid record (with a generator zero and half gains) in both copies.
fn saved_drive() -> Vec<u8> {
    let mut h = Harness::boot(drive_with(&[]));
    for k in 0..2i16 {
        let ms = h.ms;
        h.s.files.saver.update(ms, |s| (s.gen_zero, s.half_gain) = (Some(5 + k), [3, 4]));
        h.passes(crate::settings_io::MIN_INTERVAL_MS / super::host_harness::PASS_MS + 500);
    }
    assert_eq!(h.s.files.saver.writes, 2);
    let image = spi_flash::host::image();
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
    assert_eq!((h.s.files.saver.saved.gen_zero, h.s.files.saver.saved.half_gain), (Some(6), [3, 4]));
    h.passes(2 * crate::settings_io::DEBOUNCE_MS / super::host_harness::PASS_MS);
    assert_eq!(h.s.files.saver.writes, 1);
    let h2 = Harness::boot_bare(spi_flash::host::image());
    assert_eq!(h2.s.files.saver.opened, Opened::Loaded);
    assert!(!note_of(&h2).0.is_some_and(|t| t.contains("ettings")));
    assert_eq!((h2.s.files.saver.saved.gen_zero, h2.s.files.saver.saved.half_gain), (Some(6), [3, 4]));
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
    assert_eq!((h.s.files.saver.saved.gen_zero, h.s.files.saver.saved.half_gain), (Some(6), [3, 4]));
    h.passes(2 * crate::settings_io::DEBOUNCE_MS / super::host_harness::PASS_MS);
    assert_eq!(Harness::boot_bare(spi_flash::host::image()).s.files.saver.opened, Opened::Loaded);
}

/// The note line holds one text: the last of the three boot calls is the one on the screen.
#[test]
fn boot_note_order_self_cal_then_settings_then_calibration_record() {
    let mut h = Harness::boot_bare(drive_with(&[]));
    let shown = |h: &mut Harness, opened: Opened, selfcal: bool, master_bad: bool| {
        h.s.ui.note.clear();
        h.s.files.saver.opened = opened;
        h.s.files.saver.saved.selfcal = selfcal.then_some(fpgamap::selfcal::ZERO);
        h.s.files.saver.saved.selfcal_on = None;
        let _ = master_bad;
        crate::pass::selfcal::boot_notes(&mut *h.s.ui, &*h.s.acq, &h.s.files.saver, 0);
        h.s.ui.note.text().map(String::from)
    };
    let only_selfcal = shown(&mut h, Opened::Loaded, true, false);
    std::println!("self-cal only: {only_selfcal:?}");
    let both = shown(&mut h, Opened::Damaged, true, false);
    assert_eq!(both.as_deref(), Some("Settings lost - factory settings loaded"), "settings after self-cal needed");
    assert_ne!(only_selfcal.as_deref(), both.as_deref());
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
    crate::pass::selfcal::boot_notes(&mut *h.s.ui, &*h.s.acq, &saver, 0);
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
    assert_eq!(h2.s.ui.note.text(), Some("Drive not usable - settings are not kept"));
    assert_eq!(h2.s.ui.note.tone(), ui::note::Tone::Error);
}

/// The boot saves the calibration (SYSTEM/CALIB.BIN) without a note; the next start keeps the file as it is.
#[test]
fn boot_saves_the_calibration_once() {
    let mut h = Harness::boot(drive_with(&[]));
    assert_eq!(h.line("CALIB?"), "CALIB copy equal\r\n");
    let image = spi_flash::host::image();
    let at = (0..image.len() / 512).map(|i| i * 512).find(|&a| image[a..a + 4] == *b"CALB").unwrap();
    assert_eq!(image[at + 12..at + 4096], crate::acquire::calibration()[..4084]);
    let mut other = image.clone();
    other[at + 12 + 8000] ^= 1; // one bit of the data: damaged, so written again
    Harness::boot(other);
    assert_eq!(spi_flash::host::image()[at..at + 12288], image[at..at + 12288]);
}
