//! Host tests of a restart or a power-off while a file is being written (FWHOST harness: the fw's
//! own passes on a RAM drive): what the drive holds afterwards.
use super::host_harness::{Harness, PASS_MS, drive_with};
use crate::drive_flash;
use crate::pass::take_run::{decode_want, loop_reads};
use app::command::Command;
use files::logger::LogSource;
use fpgamap::acquire::RunState;
use scope_core::decode::job::{Key, LIVE_PERIOD_MS};
use scope_core::decode::menu::{BAUDS, DEFAULT, DecodeItem};

/// The root file `name` of the drive image as it is now.
pub(super) fn file(name: &str) -> Option<Vec<u8>> {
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

/// The next pass restarts the scope (console REBOOT, the end of the unsafe drive) or switches it
/// off (auto power-off: the path of the power key and of the low battery).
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
        let unit = h.s.acq.app.settings().level_unit();
        h.s.files
            .log
            .start(
                "LOG1.CSV",
                0,
                LogSource::Scope { mask: 1, ch: scope_core::measure::Source::CH1, unit },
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
        let unit = h.s.acq.app.settings().level_unit();
        let mask = (1u32 << types) - 1;
        let source = LogSource::Scope { mask, ch: scope_core::measure::Source::CH1, unit };
        h.s.files.log.start("LOG1.CSV", 0, source, ms).unwrap();
        h.passes(14_500 / PASS_MS);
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

/// The unit runs on while the power key is held: a save that had no file yet makes none then; if
/// the power stays, it goes on.
#[test]
fn no_file_is_made_after_the_power_off() {
    let mut h = Harness::boot(drive_with(&[]));
    assert!(h.s.files.exports.shot.request(0, h.s.acq.acquire.readout()));
    end(&mut h, End::PowerOff);
    h.s.power.auto_off_due = false;
    h.passes(3);
    assert_eq!(file("IMAGE1.BMP").map(|b| b.len()), None);
    h.passes(2_000 / PASS_MS);
    assert!(!h.s.files.exports.shot.active(), "the save ends");
}

/// Each save has its own state: a data log, a picture and a settings save run in the same passes.
#[test]
fn a_log_a_picture_and_a_settings_save_run_side_by_side() {
    let mut h = Harness::boot(drive_with(&[]));
    let ms = h.ms;
    let unit = h.s.acq.app.settings().level_unit();
    let source = LogSource::Scope { mask: 1, ch: scope_core::measure::Source::CH1, unit };
    h.s.files.log.start("LOG1.CSV", 0, source, ms).unwrap();
    h.passes(1);
    assert!(h.s.files.exports.shot.request(0, h.s.acq.acquire.readout()));
    h.passes(1);
    let writes = h.s.files.saver.writes;
    h.s.files.saver.update(ms, |saved| saved.half_gain[0] ^= 1);
    assert_eq!((h.s.files.log.active(), h.s.files.exports.shot.active()), (true, true));
    h.passes(20_000 / PASS_MS);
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
    h.passes(ms / PASS_MS);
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
            h.passes(2 * crate::settings_io::DEBOUNCE_MS / PASS_MS);
        }
        let errors = h.s.files.saver.errors;
        assert_eq!(errors, u32::from(failed_before));
        // no file work in every pass while the change waits for the power-off
        let host_blocks = h.s.usb.disk.blocks_written();
        assert_eq!(h.s.files.saver.quiet(host_blocks), failed_before);
        hold_power_key(&mut h, LONG_PRESS_MS);
        assert_eq!(h.s.files.saver.errors, errors + 1, "failed before: {failed_before}");
        let wear = drive_flash::host::wear();
        h.passes(10);
        assert_eq!(drive_flash::host::wear(), wear, "failed before: {failed_before}");
    }
}

fn apply(h: &mut Harness, command: Command) {
    let (app, mut ports) = h.s.acq.app_view(&mut h.s.hw.fpga);
    app.apply(command, &mut ports).unwrap();
}

/// The FIFO words of the decode read of `key`: an idle line, and in the last third the bytes from
/// `first` on (8N1): none may be read out of step.
fn uart_words(key: &Key, first: u8) -> Vec<u16> {
    let mut bits = Vec::new();
    for byte in first..first + 40 {
        bits.push(false);
        bits.extend((0..8).map(|i| (byte >> i) & 1 == 1));
        bits.extend([true; 4]);
    }
    let baud = u64::from(BAUDS[usize::from(key.options.get().baud)]);
    let (len, rate) = (u64::from(key.take().len), u64::from(key.sample_rate()));
    (0..len)
        .map(|n| n.checked_sub(len * 2 / 3).map(|n| (n * baud / rate) as usize))
        .map(|bit| bit.and_then(|bit| bits.get(bit)).unwrap_or(&true))
        .map(|&high| i16::from(if high { 50i8 } else { -50 }) as u16)
        .collect()
}

/// One run of the take loop on a record with bytes from `first` on (the harness's FPGA gives none):
/// the decode read that the loop's start asks for, if any.
fn loop_run(h: &mut Harness, first: u8) {
    h.passes(LIVE_PERIOD_MS / PASS_MS + 1);
    let key = decode_want(&mut h.s.hw.fpga, h.s.acq).expect("the decode has a key");
    let Some(take) = loop_reads(h.s.acq, Some(key), h.ms).decode else { return };
    let job = &mut *h.s.acq.decode;
    job.run_begin(take, 0);
    job.feed(&uart_words(&key, first));
    job.run_end(h.ms, 0);
}

/// The next record of the running setup, bytes from `first` on, is decoded: loop runs until one
/// gives a list. Its bytes.
fn decode_record(h: &mut Harness, first: u8) -> Vec<u32> {
    let done = h.s.acq.decode.live_stats(0).0;
    let mut runs = 0;
    while h.s.acq.decode.live_stats(0).0 == done {
        loop_run(h, first);
        runs += 1;
        assert!(runs < 10, "no list in {runs} runs");
    }
    h.s.acq.decode.live_list().entries.iter().map(|e| e.value).collect()
}

/// The columns Type and Data of the frames and notes in the decode log `LOG1.CSV`.
fn logged_rows() -> Vec<String> {
    let text = String::from_utf8(file("LOG1.CSV").unwrap()).expect("text only");
    text.lines().skip(1).map(|r| r.splitn(3, ',').nth(2).unwrap().into()).collect()
}

/// An image saved while a decode log runs: the stopped recorder answers every take with the record
/// it holds. Its frames would be in the log again for each run until the image is saved. The first
/// record after the image is logged.
#[test]
fn a_decode_log_holds_a_record_once_over_a_screenshot() {
    let mut h = Harness::boot(drive_with(&[]));
    let decode = DecodeItem::Baud.put(DecodeItem::Decode.put(DEFAULT, 1), 7);
    apply(&mut h, Command::SetDecode(decode));
    h.passes(30);
    let _ = decode_record(&mut h, 0x10); // before the log
    h.s.files.log.start("LOG1.CSV", 0, LogSource::Decode, h.ms).unwrap();
    let held = decode_record(&mut h, 0x20);
    h.passes(10);

    for key in ["KEY SAVE", "KEY F3", "KEY F1", "KEY F3"] {
        assert!(h.line(key).starts_with(key), "{key}");
    }
    assert!(h.s.files.exports.shot.active(), "the image is being saved");
    let mut runs = 0;
    while h.s.files.exports.shot.active() {
        assert_eq!(h.s.acq.acquire.engine.run_state(), RunState::ShotHold);
        loop_run(&mut h, 0x20);
        runs += 1;
    }
    assert!(runs > 1, "the loop runs while the image is saved");
    assert_eq!(h.s.acq.acquire.engine.run_state(), RunState::Running);
    loop_run(&mut h, 0x50);
    let next: Vec<_> = h.s.acq.decode.live_list().entries.iter().map(|e| e.value).collect();
    h.passes(10);
    end(&mut h, End::Restart);

    assert!(held.len() > 4 && next.len() > 4 && next[0] == 0x50, "{held:?} {next:?}");
    let once: Vec<_> = held.iter().chain(&next).map(|v| format!("Data,{v:02X},")).collect();
    assert_eq!(logged_rows(), once, "{runs} runs during the image");
    let picture = file("IMAGE1.BMP").expect("the picture is on the drive");
    assert_eq!(picture.len(), fpgamap::glass::shot::FILE_BYTES as usize);
}

/// The view and the decode settings changed while a decode log runs: a list that stays on hand goes
/// on where it was, one that the change ends is not written again, and what it still had to give is
/// told as lost.
#[test]
fn a_decode_log_holds_each_frame_once_over_changes_of_view_and_setting() {
    let mut h = Harness::boot(drive_with(&[]));
    let mut decode = DecodeItem::Baud.put(DecodeItem::Decode.put(DEFAULT, 1), 7);
    apply(&mut h, Command::SetDecode(decode));
    h.passes(30);
    let _ = decode_record(&mut h, 0x10); // before the log
    let source = LogSource::Decode;
    h.s.files.log.start("LOG1.CSV", 0, source, h.ms).unwrap();

    // the format, then the parity, two rows after each other: the list stays until the next run
    let a = decode_record(&mut h, 0x20);
    h.passes(1);
    decode = DecodeItem::Format.put(decode, 2);
    apply(&mut h, Command::SetDecode(decode));
    h.passes(1);
    apply(&mut h, Command::SetDecode(DecodeItem::Parity.put(decode, 1)));
    h.passes(10);
    assert_eq!(h.s.acq.decode.live_list().entries.len(), a.len());
    apply(&mut h, Command::SetDecode(decode));
    // the time base after two rows: the run starts again, and the list ends
    let b = decode_record(&mut h, 0x50);
    h.passes(1);
    let mut setup = h.s.acq.app.acq_setup().unwrap();
    setup.tb = setup.tb.faster();
    apply(&mut h, Command::SetUser(setup));
    h.passes(10);
    assert!(h.s.acq.decode.live_list().entries.is_empty());
    let c = decode_record(&mut h, 0x80);
    h.passes(10);
    end(&mut h, End::Restart);

    assert!(a.len() > 4 && b.len() > 2 && c.len() > 2, "{a:?} {b:?} {c:?}");
    let hex = a[..2].iter().map(|v| format!("Data,{v:02X},"));
    let dec = a[2..].iter().chain(&b[..2]).map(|v| format!("Data,{v},"));
    let lost = [format!("Lost,{},", b.len() - 2)];
    let after = c.iter().map(|v| format!("Data,{v},"));
    assert_eq!(logged_rows(), hex.chain(dec).chain(lost).chain(after).collect::<Vec<_>>());
}

/// Bytes of a burst of the signal below.
const BURST: [u8; 4] = [0x55, 0xA7, 0x3C, 0xE1];
const BURST_PERIOD_MS: u32 = 1000;

/// A UART line at 9600 baud, the first start bit of `BURST` at the trigger.
fn burst_code(t: f64) -> i8 {
    let bit = (t * 9600.0).floor();
    let high = bit < 0.0
        || BURST.get(bit as usize / 10).is_none_or(|byte| match bit as usize % 10 {
            0 => false,
            9 => true,
            n => (byte >> (n - 1)) & 1 == 1,
        });
    if high { 50 } else { -50 }
}

/// A burst ends: its record is finished.
fn burst(h: &mut Harness) {
    let fpga = h.s.hw.fpga.ungated();
    fpga.2.as_mut().unwrap().finish(&fpga.0, |t| [burst_code(t); 2]);
}

/// The passes until the next burst, `ends_ms` = the end of the last one.
fn until_the_next_burst(h: &mut Harness, ends_ms: &mut u32) {
    *ends_ms += BURST_PERIOD_MS;
    while h.ms < *ends_ms {
        h.passes(1);
    }
    burst(h);
}

/// A burst each second; the log starts by key while the decode of one still runs, and a later
/// decode is held up too. A record dated by the end of its decode puts its frames that much late:
/// the user sees a first frame half a second before the second one. The pass that opens the file
/// and the one of the later hold-up are modelled as long: the drive of the host takes no time.
#[test]
fn a_decode_log_gives_each_frame_its_own_time() {
    const LONG_PASS_MS: u32 = 370;
    let mut h = Harness::boot_changed(drive_with(&[]), None, fpgamap::regs::MAP_REV_V3, |hw| {
        hw.fpga.ungated().2 = Some(super::capture_list::Capture::by_hand());
    });
    h.line(":TRIGger:SWEep NORMal");
    h.line(":HORizontal:SCALe 1ms");
    apply(&mut h, Command::SetDecode(DecodeItem::Decode.put(DEFAULT, 1)));
    h.passes(30);
    let mut ends_ms = h.ms;
    for _ in 0..4 {
        until_the_next_burst(&mut h, &mut ends_ms); // the first ones set the thresholds
    }
    // the record is on hand and its decode runs: key, file open, decode end
    let done = h.s.acq.decode.live_stats(0).0;
    h.passes(2);
    h.s.files.log.start("LOG1.CSV", 0, LogSource::Decode, h.ms).unwrap();
    h.s.acq.decode.log_starts();
    h.passes(1);
    assert_eq!(h.s.acq.decode.live_stats(0).0, done, "the decode ends after the open");
    h.pass_after(LONG_PASS_MS);
    for held_up in [false, true, false] {
        until_the_next_burst(&mut h, &mut ends_ms);
        h.passes(2);
        if held_up {
            h.pass_after(LONG_PASS_MS);
        }
    }
    h.passes(50);
    end(&mut h, End::Restart);

    let text = String::from_utf8(file("LOG1.CSV").unwrap()).expect("text only");
    let first_bytes = text.lines().filter(|r| r.ends_with(",UART,Data,55,"));
    let times: Vec<f64> =
        first_bytes.map(|r| r.split(',').next().unwrap().parse().unwrap()).collect();
    assert_eq!((times.len(), text.lines().count()), (3, 1 + 3 * BURST.len()), "{text}");
    assert!(times.windows(2).all(|t| (t[1] - t[0] - 1.0).abs() <= 0.02), "{times:?}");
    assert!((0.0..1.0).contains(&times[0]), "{times:?}");
}
