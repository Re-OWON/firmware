//! Host tests of a restart or a power-off while a file is being written (FWHOST harness: the fw's own passes on a RAM drive):
//! what the drive holds afterwards.
use super::host_harness::{Harness, drive_with};
use crate::drive_flash;
use files::logger::LogSource;

/// The root file `name` of the drive image as it is now.
fn file(name: &str) -> Option<Vec<u8>> {
    struct Image(Vec<u8>);
    impl fat::Disk for Image {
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
    let mut d = Image(drive_flash::host::image());
    let v = fat::Volume::mount(&mut d).unwrap();
    let e = v.lookup(&mut d, name).unwrap()?;
    let mut bytes = vec![0; e.size as usize];
    v.read(&mut d, &e, 0, &mut bytes).unwrap();
    Some(bytes)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum End {
    Restart,
    PowerOff,
}

/// The next pass restarts the scope (System > Unsafe drive, console REBOOT) or switches it off (auto power-off: the path of
/// the power key and of the low battery).
fn end(h: &mut Harness, how: End) {
    match how {
        End::Restart => {
            h.s.pending.reboot_at = Some(h.s.hw.clock.now_cycles());
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| h.passes(1)));
            assert_eq!(r.unwrap_err().downcast_ref::<&str>(), Some(&"restart"));
        }
        End::PowerOff => {
            h.s.power.auto_off_due = true;
            h.passes(1);
        }
    }
}

#[test]
fn a_running_log_is_cut_to_its_rows() {
    for how in [End::Restart, End::PowerOff] {
        let mut h = Harness::boot(drive_with(&[]));
        let ms = h.ms;
        let probe = h.s.acq.app.settings().measure_probe();
        h.s.files
            .log
            .start(
                "LOG1.CSV",
                0,
                LogSource::Scope { mask: 1, ch: scope_core::measure::Source::CH1, probe },
                ms,
            )
            .unwrap();
        h.passes(3);
        assert_eq!(file("LOG1.CSV").unwrap().len(), 256 * 4096, "running: the reserved length");
        end(&mut h, how);
        let text = String::from_utf8(file("LOG1.CSV").unwrap()).expect("text only");
        assert!(
            text.starts_with("Elapsed s") && text.ends_with("\r\n") && text.lines().count() >= 2,
            "{how:?}: {text:?}"
        );
    }
}

/// A log with 1 to 6 value columns holds a row per second, before and after its first block write.
#[test]
fn a_log_holds_a_row_per_second() {
    for types in 1..=scope_core::user::SHOWN_MAX {
        let mut h = Harness::boot(drive_with(&[]));
        let ms = h.ms;
        let probe = h.s.acq.app.settings().measure_probe();
        let mask = (1u16 << types) - 1;
        let source = LogSource::Scope { mask, ch: scope_core::measure::Source::CH1, probe };
        h.s.files.log.start("LOG1.CSV", 0, source, ms).unwrap();
        h.passes(14_500 / super::host_harness::PASS_MS);
        assert!(h.s.files.log.logging(), "{types} types: the log runs");
        end(&mut h, End::Restart);
        let text = String::from_utf8(file("LOG1.CSV").unwrap()).expect("text only");
        assert_eq!(text.lines().count(), 1 + 15, "{types} types: {text:?}");
    }
}

#[test]
fn an_unfinished_save_leaves_no_file_after_a_restart() {
    unfinished_save(End::Restart);
}

#[test]
fn an_unfinished_save_leaves_no_file_after_a_power_off() {
    unfinished_save(End::PowerOff);
}

fn unfinished_save(how: End) {
    let mut h = Harness::boot(drive_with(&[]));
    assert!(h.s.files.exports.shot.request(0, h.s.acq.acquire.readout()));
    h.passes(1);
    assert!(
        h.s.files.exports.shot.active() && file("IMAGE1.BMP").is_some(),
        "the file is made, no picture in it yet"
    );
    end(&mut h, how);
    assert_eq!(file("IMAGE1.BMP").map(|b| b.len()), None, "{how:?}");
}

/// The unit runs on while the power key is held: a save that had no file yet makes none then; if the power stays, it goes on.
#[test]
fn no_file_is_made_after_the_power_off() {
    let mut h = Harness::boot(drive_with(&[]));
    assert!(h.s.files.exports.shot.request(0, h.s.acq.acquire.readout()));
    end(&mut h, End::PowerOff);
    h.s.power.auto_off_due = false;
    h.passes(3);
    assert_eq!(file("IMAGE1.BMP").map(|b| b.len()), None);
    h.passes(2_000 / super::host_harness::PASS_MS);
    assert!(!h.s.files.exports.shot.active(), "the save ends");
}

/// Each save has its own state: a data log, a picture and a settings save run in the same passes.
#[test]
fn a_log_a_picture_and_a_settings_save_run_side_by_side() {
    let mut h = Harness::boot(drive_with(&[]));
    let ms = h.ms;
    let probe = h.s.acq.app.settings().measure_probe();
    let source = LogSource::Scope { mask: 1, ch: scope_core::measure::Source::CH1, probe };
    h.s.files.log.start("LOG1.CSV", 0, source, ms).unwrap();
    h.passes(1);
    assert!(h.s.files.exports.shot.request(0, h.s.acq.acquire.readout()));
    h.passes(1);
    let writes = h.s.files.saver.writes;
    h.s.files.saver.update(ms, |saved| saved.half_gain[0] ^= 1);
    assert_eq!((h.s.files.log.active(), h.s.files.exports.shot.active()), (true, true));
    h.passes(20_000 / super::host_harness::PASS_MS);
    assert!(h.s.files.log.active() && !h.s.files.exports.shot.active());
    assert_eq!(h.s.files.saver.writes, writes + 1);
    let picture = file("IMAGE1.BMP").expect("the picture is on the drive");
    assert_eq!(picture.len(), fpgamap::glass::shot::FILE_BYTES as usize);
    let color = super::host_harness::GLASS_COLOR.to_le_bytes();
    assert!(picture.starts_with(b"BM") && picture.ends_with(&color));
    end(&mut h, End::PowerOff);
    let log = file("LOG1.CSV").unwrap();
    assert!(log.starts_with(b"Elapsed s") && log.ends_with(b"\r\n"));
    assert!(log.len() < 256 * 4096, "the log is cut to its rows");
}

/// The power key held for `ms`; the power stays, as on the unit until the key is let go.
fn hold_power_key(h: &mut Harness, ms: u32) {
    h.s.hw.port_a.host_power_key(true);
    h.passes(ms / super::host_harness::PASS_MS);
}

/// Longer than the hold time of the power key, shorter than the debounce of a settings save.
const LONG_PRESS_MS: u32 = 2_000;

#[test]
fn the_power_key_saves_a_changed_setting() {
    let mut h = Harness::boot(drive_with(&[]));
    h.passes(1);
    let (writes, ms) = (h.s.files.saver.writes, h.ms);
    h.s.files.saver.update(ms, |saved| saved.half_gain[0] ^= 1);
    let changed = h.s.files.saver.saved.half_gain;
    hold_power_key(&mut h, LONG_PRESS_MS);
    assert_eq!(h.s.files.saver.writes, writes + 1);
    let next = Harness::boot(drive_flash::host::image());
    assert_eq!(next.s.files.saver.saved.half_gain, changed);
}

/// Each try erases a sector: a flash that takes no data is tried once per power-off, also when the
/// save before it has failed already.
#[test]
fn a_held_power_key_tries_a_failing_save_once() {
    for failed_before in [false, true] {
        let mut h = Harness::boot(drive_with(&[]));
        let ms = h.ms;
        drive_flash::host::wear_out();
        h.s.files.saver.update(ms, |saved| saved.half_gain[0] ^= 1);
        if failed_before {
            h.passes(2 * crate::settings_io::DEBOUNCE_MS / super::host_harness::PASS_MS);
        }
        let errors = h.s.files.saver.errors;
        assert_eq!(errors, u32::from(failed_before));
        hold_power_key(&mut h, LONG_PRESS_MS);
        assert_eq!(h.s.files.saver.errors, errors + 1, "failed before: {failed_before}");
        let wear = drive_flash::host::wear();
        h.passes(10);
        assert_eq!(drive_flash::host::wear(), wear, "failed before: {failed_before}");
    }
}
