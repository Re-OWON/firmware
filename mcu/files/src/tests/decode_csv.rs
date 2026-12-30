//! Host tests of the decode event list export (decode_csv::DecodeCsvIo): a held 64K UART record
//! listed page by page (one re-decode per page, the job fed by the test as the fw's take-run passes
//! do), the file against the frames the generator wrote, the pages' seams (the carried line),
//! refusals, and a record that changes during the export.
use super::*;
use crate::decode_csv::{DecodeCsvIo, ROW};
use scope_core::acq::Depth;
use scope_core::decode::job::{DecodeJob, Key};
use scope_core::decode::list::MAX_ENTRIES;
use scope_core::decode::menu::{DEFAULT, DecodeItem};
use scope_core::window::{Mode, Window};
use std::format;
use std::string::ToString;

/// The file of the export.
const NAME: &str = "DECODE.CSV";
const RATE: u32 = 1_000_000;
/// The first line of the file, as a reader sees it.
const HEADER_LINE: &str = "Index,Time(s),Type,Data,Error\r\n";

fn lvl(b: bool) -> u16 {
    i16::from(if b { 50i8 } else { -50 }) as u16
}

/// A 64K UART record (115200 8N1 at 1 MS/s, byte k = k as u8 back to back, one idle bit between):
/// the record and the frames' bytes (as decode::job's uart_64k test record).
fn uart_64k() -> (Vec<u16>, usize) {
    const BAUD: u64 = 115_200;
    let (rate, n) = (u64::from(RATE), 65_536u64);
    let mut bits = vec![true; 20];
    let mut frames = 0;
    for k in 0usize.. {
        let start_bit = bits.len() as u64;
        if (start_bit + 12) * rate / BAUD >= n {
            break;
        }
        frames += 1;
        bits.push(false);
        bits.extend((0..8).map(|i| (k as u8) >> i & 1 == 1));
        bits.extend([true, true]);
    }
    ((0..n).map(|i| lvl(*bits.get((i * BAUD / rate) as usize).unwrap_or(&true))).collect(), frames)
}

fn options() -> scope_core::decode::menu::DecodeOptions {
    DecodeItem::Baud.put(DecodeItem::Decode.put(DEFAULT, 1), 7)
}

fn key() -> Key {
    Key::new(5, options(), Window::new(Mode::Pass, 1000, 300), RATE).listing(Depth::K64)
}

/// The held runs the job asks for, fed from `rec` (as decode::job's tests: 64-sample pieces); the
/// runs taken.
fn feed(j: &mut DecodeJob, want: Option<Key>, rec: &[u16]) -> usize {
    let mut runs = 0;
    while let Some(t) = j.run_take(want, 0, false) {
        j.run_begin(t, 0);
        for p in rec[t.first as usize..(t.first + t.len) as usize].chunks(64) {
            j.feed(p);
        }
        j.run_end(0, 0);
        runs += 1;
        assert!(runs < 100);
    }
    runs
}

/// A job with page 0 of the record done.
fn job(rec: &[u16]) -> DecodeJob {
    let mut j = DecodeJob::new();
    assert_eq!(feed(&mut j, Some(key()), rec), 2, "Range + decode");
    assert!(j.page().is_some());
    j
}

/// Passes of the export (the job fed between them, as the take-run does) until it ends.
fn export(
    io: &mut DecodeCsvIo,
    d: &mut Ram,
    j: &mut DecodeJob,
    rec: &[u16],
    mut ms: u32,
) -> Outcome {
    for _ in 0..4000 {
        if let Some(o) = io.poll(d, j, ms) {
            return o;
        }
        feed(j, Some(key()), rec);
        ms += 1;
    }
    panic!("the export did not end");
}

/// Every frame of the record is a line in order: the file is ROW-byte lines, the header, then entry
/// i with index i + 1, the time rising from the trigger, the Data column = byte i (Hex), no error;
/// the seams between pages carry the right entries; the count = the frames the generator wrote.
#[test]
fn export_lists_every_frame_of_a_64k_record() {
    let (rec, frames) = uart_64k();
    assert!(frames > 5 * MAX_ENTRIES, "{frames} frames: many pages");
    let (mut j, mut d, mut io) = (job(&rec), ram(), DecodeCsvIo::new());
    without(&mut d, NAME);
    let setup = Setup::default();
    assert!(io.request(&j, options(), Some((&setup, setup.acq().split_i16())), 100).is_none());
    assert_eq!(io.percent(), Some(0));
    let o = export(&mut io, &mut d, &mut j, &rec, 110);
    assert_eq!((o.note, o.name), (FileResult::Saved, FileName::Decode));
    assert!(io.idle() && io.percent().is_none());
    let f = file(&mut d, NAME).unwrap();
    assert_eq!(f.len(), HEADER_LINE.len() + frames * ROW);
    let text = std::str::from_utf8(&f).unwrap();
    let lines: Vec<&str> = text.split_inclusive("\r\n").collect();
    assert_eq!(lines.len(), 1 + frames);
    assert!(lines[1..].iter().all(|l| l.len() == ROW && l.ends_with("\r\n")), "fixed width, CRLF");
    super::no_blank_at_a_cell_end(lines[0]);
    assert_eq!(lines[0], HEADER_LINE);
    let mut last_ps = i64::MIN;
    for (i, l) in lines[1..].iter().enumerate() {
        let f: Vec<&str> = l.trim_end().split(',').collect();
        assert_eq!(f.len(), 5, "line {i}: {l:?}");
        assert_eq!(f[0].trim(), (i + 1).to_string(), "index at line {i}");
        let ps: i64 = f[1].replace('.', "").parse().unwrap();
        assert!(ps > last_ps, "line {i}: time rises");
        last_ps = ps;
        assert_eq!((f[2], f[4]), ("Data", ""), "line {i}");
        assert_eq!(
            u8::from_str_radix(f[3].trim_start_matches("0x"), 16).unwrap(),
            i as u8,
            "byte of frame {i}: {}",
            f[3]
        );
    }
}

/// A record taken during the export is another list also when its entry count, sample rate and
/// first sample are the same: the export ends "No data" without a file and mixes no line of it in.
#[test]
fn another_record_of_the_same_shape_ends_the_export() {
    let (rec, _) = uart_64k();
    let next = Key { gen: 6, ..key() };
    let (mut j, mut d, mut io) = (job(&rec), ram(), DecodeCsvIo::new());
    without(&mut d, NAME);
    assert!(io.request(&j, options(), Some((&Setup::default(), 0)), 0).is_none());
    let mut ms = 0;
    let o = loop {
        ms += 1;
        assert!(ms < 4000, "the export did not end");
        if let Some(o) = io.poll(&mut d, &mut j, ms) {
            break o;
        }
        // the take loop follows the shown record: another one from the 11th pass on
        feed(&mut j, Some(if ms > 10 { next } else { key() }), &rec);
    };
    assert_eq!((o.note, o.name), (FileResult::NoData, FileName::Decode));
    assert_eq!(file(&mut d, NAME), None);
}

/// An export with the job on another page than 0 (the table's cursor page) waits for the pages it
/// needs; no list or no entries, a running export and an unstarted acquisition are refused at once.
#[test]
fn refusals_and_the_page_wait() {
    let (rec, _) = uart_64k();
    let setup = Setup::default();
    let (mut d, mut io) = (ram(), DecodeCsvIo::new());
    let mut j = job(&rec);
    assert!(j.set_page(3));
    assert_eq!(feed(&mut j, Some(key()), &rec), 1);
    assert!(
        io.request(&j, options(), Some((&setup, setup.acq().split_i16())), 0).is_none(),
        "the cursor's page is the list's: any done page starts"
    );
    let busy = io.request(&j, options(), Some((&setup, setup.acq().split_i16())), 1).unwrap();
    assert_eq!((busy.note, busy.name), (FileResult::Busy, FileName::Decode));
    assert_eq!(export(&mut io, &mut d, &mut j, &rec, 10).note, FileResult::Saved);
    // nothing started / a flat window job (no list)
    assert_eq!(io.request(&j, options(), None, 0).unwrap().note, FileResult::NoData);
    let mut flat = DecodeJob::new();
    assert_eq!(
        io.request(&flat, options(), Some((&setup, setup.acq().split_i16())), 0).unwrap().note,
        FileResult::NoList
    );
    let w = Key::new(5, options(), Window::new(Mode::Pass, 1000, 300), RATE);
    assert_eq!(feed(&mut flat, Some(w), &rec), 2);
    assert_eq!(
        io.request(&flat, options(), Some((&setup, setup.acq().split_i16())), 0).unwrap().note,
        FileResult::NoList
    );
}

/// The record changes while the export runs (another key: a new record, no list page): the export
/// ends "No data" once the page wait runs out, the partly written file removed.
#[test]
fn a_changed_record_ends_the_export() {
    let (rec, _) = uart_64k();
    let setup = Setup::default();
    let (mut j, mut d, mut io) = (job(&rec), ram(), DecodeCsvIo::new());
    without(&mut d, NAME);
    assert!(io.request(&j, options(), Some((&setup, setup.acq().split_i16())), 0).is_none());
    // a few clusters written, then the job's key moves to a window key of another record (no list)
    let mut ms = 1;
    for _ in 0..40 {
        assert!(io.poll(&mut d, &mut j, ms).is_none());
        feed(&mut j, Some(key()), &rec);
        ms += 1;
        if io.percent().is_some_and(|p| p > 0) {
            break;
        }
    }
    assert!(io.percent().is_some_and(|p| p > 0), "writing");
    let other = Key::new(6, options(), Window::new(Mode::Pass, 1000, 300), RATE);
    let mut o = None;
    for _ in 0..40 {
        feed(&mut j, Some(other), &rec);
        o = io.poll(&mut d, &mut j, ms);
        if o.is_some() {
            break;
        }
        ms += crate::decode_csv::PAGE_WAIT_MS / 8;
    }
    let o = o.expect("ended");
    assert_eq!((o.note, o.name), (FileResult::NoData, FileName::Decode));
    assert!(file(&mut d, NAME).is_none(), "partial file removed");
    assert!(io.idle());
}

/// A page that does not come within the page wait while the record is still the listed one ends the
/// export "Busy" (try again), not "No data"; the partly written file is removed.
#[test]
fn an_overdue_page_ends_the_export_busy() {
    let (rec, _) = uart_64k();
    let setup = Setup::default();
    let (mut j, mut d, mut io) = (job(&rec), ram(), DecodeCsvIo::new());
    without(&mut d, NAME);
    assert!(io.request(&j, options(), Some((&setup, setup.acq().split_i16())), 0).is_none());
    // no read of the record any more: page 0 is there, page 1 never comes
    let wait = crate::decode_csv::PAGE_WAIT_MS;
    let ends: Vec<_> =
        (0..2 * wait).step_by(100).filter_map(|t| io.poll(&mut d, &mut j, t)).collect();
    assert_eq!(ends.iter().map(|o| o.note).collect::<Vec<_>>(), [FileResult::Busy]);
    assert!(file(&mut d, NAME).is_none(), "partial file removed");
}

/// A list longer than the pages reach (I2C with edges on SDA while SCL rests high: each one is a
/// Start or a Stop) is saved up to the last page, and the result says that it is cut.
#[test]
fn a_list_past_the_last_page_is_saved_as_cut() {
    use crate::decode_csv::MAX_LISTED;
    let i2c = DecodeItem::Decode.put(DEFAULT, 2);
    let rec: Vec<[u16; 2]> =
        (0..32_768).map(|i| [lvl(!(16..32).contains(&i)), lvl(i & 1 == 0)]).collect();
    let key = Key::new(5, i2c, Window::new(Mode::Pass, 1000, 300), RATE).listing(Depth::K32);
    let feed = |j: &mut DecodeJob| {
        while let Some(t) = j.run_take(Some(key), 0, false) {
            j.run_begin(t, 0);
            j.feed_pairs(&rec[t.first as usize..(t.first + t.len) as usize]);
            j.run_end(0, 0);
        }
    };
    let mut j = DecodeJob::new();
    feed(&mut j);
    let total = j.page().expect("listed").total;
    assert!(total > MAX_LISTED, "{total} entries");
    let (mut d, mut io) = (ram(), DecodeCsvIo::new());
    without(&mut d, NAME);
    assert!(io.request(&j, i2c, Some((&Setup::default(), 0)), 0).is_none());
    let mut ms = 0;
    let o = loop {
        ms += 1;
        assert!(ms < 4000, "the export did not end");
        if let Some(o) = io.poll(&mut d, &mut j, ms) {
            break o;
        }
        feed(&mut j);
    };
    let bytes = HEADER_LINE.len() + usize::from(MAX_LISTED) * ROW;
    assert_eq!(super::save_fields(&o), format!("DECODE.CSV List cut ms {ms} bytes {bytes}"));
    assert_eq!(file(&mut d, NAME).unwrap().len(), bytes);
}
