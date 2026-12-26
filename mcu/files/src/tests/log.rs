//! Host tests of the data log writer (log::LogWriter) on the RAM drive (testdata/drive.rs): every
//! image is checked by fsck.fat -n (dosfstools) after start, after each flush, after stop, and
//! after a cut at every write step (the drive's write sequence recorded, the image rebuilt from
//! each prefix of it); the file read back with mtools.
extern crate std;
use super::{Ram, delete, ram};
use crate::log::{LOG_BLOCKS, LogPass, LogWriter, PENDING, Push};
use crate::logger::{LogSource, header};
use crate::{FileResult, LEND_DEADLINE_MS, Lend, NotLent, SECTOR};
use fat::{Sector, Volume};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::{format, println, string::String, vec, vec::Vec};

/// Partition 0 of the drive (fat tests: Volume.base 0x3F000).
const VOL: usize = 0x3F000;

/// The RAM drive with every sector write recorded (address, bytes) in order.
struct Rec {
    ram: Ram,
    writes: Vec<(u32, Vec<u8>)>,
    /// The drive can program without an erase (as the unit's; such writes are recorded too, shorter
    /// than a sector).
    programs: bool,
}

impl fat::Disk for Rec {
    type Error = ();
    fn read(&mut self, addr: u32, buf: &mut [u8]) -> Result<(), ()> {
        self.ram.read(addr, buf)
    }
    fn write_sector(&mut self, addr: u32, data: &Sector) -> Result<(), ()> {
        self.writes.push((addr, data.to_vec()));
        self.ram.write_sector(addr, data)
    }
    fn program(&mut self, addr: u32, data: &[u8]) -> Result<bool, ()> {
        if self.programs && !data.is_empty() {
            assert!(addr % 256 + data.len() as u32 <= 256, "past the page {addr:#x}");
            for (d, b) in self.ram.d[addr as usize..].iter_mut().zip(data) {
                *d &= b;
                assert_eq!(d, b, "programmed over data {addr:#x}");
            }
            self.writes.push((addr, data.to_vec()));
        }
        Ok(self.programs)
    }
}

impl Lend for Rec {
    fn present(&self) -> bool {
        self.ram.present
    }
    fn lend<R>(&mut self, f: impl FnOnce(&mut Self, &mut Sector) -> R) -> Result<R, NotLent> {
        if !self.ram.present {
            return Err(NotLent::NoDrive);
        }
        if self.ram.refuse {
            return Err(NotLent::Busy);
        }
        let mut block = std::boxed::Box::new([0u8; fat::SECTOR]);
        Ok(f(self, &mut block))
    }
    fn medium_changed(&mut self) {
        self.ram.changed += 1;
    }
}

fn rec() -> Rec {
    let mut r = Rec { ram: ram(), writes: vec![], programs: false };
    super::without(&mut r.ram, "LOG1.CSV");
    r
}

static TMP: AtomicU32 = AtomicU32::new(0);

fn tmp(bytes: &[u8]) -> std::path::PathBuf {
    let n = TMP.fetch_add(1, Ordering::Relaxed);
    let p = std::env::temp_dir().join(format!("files_log_{}_{n}.img", std::process::id()));
    std::fs::write(&p, bytes).unwrap();
    p
}

/// fsck.fat -n of the volume: (clean, its output).
fn fsck(vol: &[u8]) -> (bool, String) {
    let p = tmp(vol);
    let out =
        Command::new("fsck.fat").arg("-n").arg(&p).output().expect("fsck.fat (dosfstools) missing");
    std::fs::remove_file(&p).unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    (out.status.success(), text)
}

fn fsck_clean(what: &str, d: &[u8]) {
    let (ok, text) = fsck(&d[VOL..]);
    assert!(ok, "fsck.fat {what}: {text}");
}

/// The file as mtools reads it.
fn mtype(d: &[u8], path: &str) -> Vec<u8> {
    let p = tmp(&d[VOL..]);
    let out = Command::new("mcopy")
        .arg("-n")
        .arg("-i")
        .arg(&p)
        .arg(format!("::{path}"))
        .arg("-")
        .output()
        .expect("mtools missing");
    std::fs::remove_file(&p).unwrap();
    assert!(out.status.success(), "mcopy {path}: {}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}

/// Row `i` of a test log (varied length, CSV-like).
fn row(i: u32) -> Vec<u8> {
    format!("{i},{}.{:03},{}\r\n", i * 13 % 997, i % 1000, "x".repeat((i % 23) as usize))
        .into_bytes()
}

/// Polls once at `ms`, expecting no end.
fn pending(w: &mut LogWriter, d: &mut Rec, ms: u32) {
    assert_eq!(w.poll(d, ms), LogPass::Pending);
}

/// Pushes row `i` (a flush first when the buffer is full); returns false when the file is full.
fn push(w: &mut LogWriter, d: &mut Rec, i: u32, log: &mut Vec<u8>) -> bool {
    let r = row(i);
    match w.push(&r) {
        Push::Queued => {}
        Push::Wait => {
            pending(w, d, 0);
            assert_eq!(w.push(&r), Push::Queued);
        }
        Push::FileFull => return false,
        Push::Refused => panic!("push refused"),
    }
    log.extend_from_slice(&r);
    true
}

fn start(w: &mut LogWriter, d: &mut Rec) -> u32 {
    w.start("log1.csv").unwrap();
    match w.poll(d, 0) {
        LogPass::Started { capacity } => capacity,
        p => panic!("start: {p:?}"),
    }
}

fn largest_run(d: &mut Ram) -> u32 {
    let v = Volume::mount(d).unwrap();
    let mut s = [0u8; fat::SECTOR];
    v.largest_free_run(d, &mut s).unwrap().1
}

#[test]
fn log_writer_static_fits_320_bytes() {
    let n = core::mem::size_of::<LogWriter>();
    println!("LogWriter {n} B");
    assert!(n <= 320, "LogWriter {n} B");
}

#[test]
fn log_start_flush_stop_fsck_clean() {
    let mut d = rec();
    let run = largest_run(&mut d.ram);
    let mut w = LogWriter::new();
    let cap = start(&mut w, &mut d);
    assert_eq!(cap, run.min(LOG_BLOCKS) * SECTOR);
    // start: FAT, the first block, then the directory entry (full length)
    let v = Volume::mount(&mut d.ram).unwrap();
    assert_eq!(d.writes.len(), 3);
    assert_eq!(d.writes[0].0, v.fat);
    assert!(d.writes[1].0 >= v.data);
    assert!(d.writes[2].0 >= v.root && d.writes[2].0 < v.data);
    fsck_clean("start", &d.ram.d);
    assert_eq!(super::file(&mut d.ram, "LOG1.CSV").unwrap().len() as u32, cap);
    // flushes: rows over three clusters, one flush every 5 rows; each flush = data clusters only
    let mut log = vec![];
    let mut i = 0;
    while log.len() < 2 * SECTOR as usize + 500 {
        for _ in 0..5 {
            assert!(push(&mut w, &mut d, i, &mut log));
            i += 1;
        }
        let before = d.writes.len();
        pending(&mut w, &mut d, 0);
        assert_eq!(w.written() as usize, log.len());
        for (a, _) in &d.writes[before..] {
            assert!(*a >= v.data, "flush wrote metadata {a:#x}");
        }
        assert!((1..=2).contains(&(d.writes.len() - before)));
        fsck_clean("flush", &d.ram.d);
        let f = super::file(&mut d.ram, "LOG1.CSV").unwrap();
        assert_eq!(&f[..log.len()], &log[..]);
        // the rest of the current cluster: erased (nothing logged there yet)
        let end = log.len().div_ceil(SECTOR as usize) * SECTOR as usize;
        assert!(f[log.len()..end].iter().all(|&b| b == 0xFF));
    }
    // rows still waiting at stop: flushed, then the length set
    assert!(push(&mut w, &mut d, i, &mut log));
    assert!(w.stop());
    let before = d.writes.len();
    assert_eq!(
        w.poll(&mut d, 0),
        LogPass::End { note: FileResult::Saved, written: log.len() as u32 }
    );
    assert!(!w.active());
    // data cluster, then the directory, then the FAT
    let tail: Vec<u32> = d.writes[before..].iter().map(|w| w.0).collect();
    assert_eq!(tail.len(), 3);
    assert!(tail[0] >= v.data && tail[1] >= v.root && tail[1] < v.data && tail[2] == v.fat);
    fsck_clean("stop", &d.ram.d);
    assert_eq!(super::file(&mut d.ram, "LOG1.CSV").unwrap(), log);
    assert_eq!(mtype(&d.ram.d, "LOG1.CSV"), log);
    // the unused chain freed: the largest run is back
    assert_eq!(log.len().div_ceil(SECTOR as usize), 3);
    assert_eq!(largest_run(&mut d.ram), run - 3); // the log's 3 clusters came from the run's start
}

#[test]
fn log_cut_at_every_write_step_fsck() {
    let mut d = rec();
    let base = d.ram.d.clone();
    let mut w = LogWriter::new();
    let cap = start(&mut w, &mut d);
    let mut log = vec![];
    let mut i = 0;
    while log.len() < SECTOR as usize + 300 {
        for _ in 0..7 {
            assert!(push(&mut w, &mut d, i, &mut log));
            i += 1;
        }
        pending(&mut w, &mut d, 0);
    }
    assert!(push(&mut w, &mut d, i, &mut log));
    assert!(w.stop());
    assert!(matches!(w.poll(&mut d, 0), LogPass::End { note: FileResult::Saved, .. }));
    let n = d.writes.len();
    let v = Volume::mount(&mut d.ram).unwrap();
    // the image after a cut following write k (k = 0: before the start's FAT write)
    for k in 0..=n {
        let mut img = Ram { d: base.clone(), ..ram() };
        for (a, s) in &d.writes[..k] {
            img.d[*a as usize..*a as usize + SECTOR as usize].copy_from_slice(s);
        }
        let (ok, text) = fsck(&img.d[VOL..]);
        if !ok {
            println!("cut {k}/{n}: {text}");
        }
        // never an entry pointing at free clusters or past its chain (fsck's words for those cases)
        assert!(!text.contains("free cluster"), "cut {k}: {text}");
        assert!(
            !text.contains("cluster chain length is ")
                || text.contains("cluster chain length is >"),
            "cut {k}: {text}"
        );
        let entry = v.lookup(&mut img, "LOG1.CSV").unwrap();
        match k {
            0 => assert!(ok && entry.is_none(), "cut {k}: {text}"),
            // the chain allocated, no entry yet: lost clusters only (fsck reclaims them)
            1 | 2 => {
                assert!(!ok && entry.is_none() && text.contains("Reclaimed"), "cut {k}: {text}");
                assert!(!text.contains("Truncat"), "cut {k}: {text}");
            }
            // the stop's directory write done, the FAT not yet: the chain is longer than the entry
            // (fsck truncates)
            k if k == n - 1 => {
                assert_eq!(entry.unwrap().size, log.len() as u32);
                assert!(!ok && text.contains("cluster chain length is >"), "cut {k}: {text}");
            }
            k if k == n => {
                assert!(ok, "cut {k}: {text}");
                assert_eq!(entry.unwrap().size, log.len() as u32);
            }
            // created, rows flushed: a clean full-length file
            _ => {
                assert!(ok, "cut {k}: {text}");
                assert_eq!(entry.unwrap().size, cap, "cut {k}");
            }
        }
    }
}

/// Files of `chunk` clusters until no free cluster is left (FILL<n>.BIN); returns their count.
fn fill(d: &mut Ram, chunk: u32) -> u32 {
    let v = Volume::mount(d).unwrap();
    let mut s = [0u8; fat::SECTOR];
    let mut k = 0;
    loop {
        let run = v.largest_free_run(d, &mut s).unwrap().1;
        if run == 0 {
            return k;
        }
        v.create(d, &mut s, "", &format!("FILL{k}.BIN"), run.min(chunk)).unwrap();
        k += 1;
    }
}

#[test]
fn log_on_a_full_drive_notes_full_and_writes_nothing() {
    let mut d = rec();
    fill(&mut d.ram, 1000);
    let before = d.ram.d.clone();
    let mut w = LogWriter::new();
    w.start("LOG1.CSV").unwrap();
    assert_eq!(w.poll(&mut d, 0), LogPass::End { note: FileResult::Full, written: 0 });
    assert!(d.writes.is_empty() && d.ram.d == before);
    assert_eq!(w.push(b"x\r\n"), Push::Refused);
    fsck_clean("full", &d.ram.d);
}

#[test]
fn log_takes_the_largest_free_run_and_ends_full() {
    let mut d = rec();
    let files = fill(&mut d.ram, 10);
    assert!(files > 5);
    delete(&mut d.ram, "FILL3.BIN"); // the only free run: 10 clusters
    let mut w = LogWriter::new();
    assert_eq!(start(&mut w, &mut d), 10 * SECTOR);
    let mut log = vec![];
    let mut i = 0;
    while push(&mut w, &mut d, i, &mut log) {
        i += 1;
    }
    assert!(log.len() as u32 > 10 * SECTOR - 64 - PENDING as u32);
    assert!(w.stop());
    assert_eq!(
        w.poll(&mut d, 0),
        LogPass::End { note: FileResult::Saved, written: log.len() as u32 }
    );
    fsck_clean("run", &d.ram.d);
    assert_eq!(mtype(&d.ram.d, "LOG1.CSV"), log);
}

#[test]
fn log_host_change_ends_log_stopped() {
    let mut d = rec();
    let mut w = LogWriter::new();
    start(&mut w, &mut d);
    let mut log = vec![];
    assert!(push(&mut w, &mut d, 0, &mut log));
    pending(&mut w, &mut d, 0);
    // the host deletes the file over USB
    delete(&mut d.ram, "LOG1.CSV");
    let before = d.ram.d.clone();
    assert!(push(&mut w, &mut d, 1, &mut log));
    assert_eq!(
        w.poll(&mut d, 0),
        LogPass::End { note: FileResult::LogStopped, written: row(0).len() as u32 }
    );
    assert!(d.ram.d == before, "written after a failed re-check");
    fsck_clean("changed", &d.ram.d);
}

#[test]
fn log_lend_refused_for_the_deadline_ends_log_stopped() {
    let mut d = rec();
    let mut w = LogWriter::new();
    let cap = start(&mut w, &mut d);
    let mut log = vec![];
    assert!(push(&mut w, &mut d, 0, &mut log));
    d.ram.refuse = true;
    for ms in [100, 1000, 100 + LEND_DEADLINE_MS - 1] {
        pending(&mut w, &mut d, ms);
    }
    // a granted lend restarts the deadline
    d.ram.refuse = false;
    pending(&mut w, &mut d, 3200);
    assert!(push(&mut w, &mut d, 1, &mut log));
    d.ram.refuse = true;
    pending(&mut w, &mut d, 5000);
    pending(&mut w, &mut d, 5000 + LEND_DEADLINE_MS - 1);
    assert_eq!(
        w.poll(&mut d, 5000 + LEND_DEADLINE_MS),
        LogPass::End { note: FileResult::LogStopped, written: row(0).len() as u32 }
    );
    // the file stays full length, clean, as long as the drive is refused; no log starts meanwhile
    assert_eq!(super::file(&mut d.ram, "LOG1.CSV").unwrap().len() as u32, cap);
    fsck_clean("deadline", &d.ram.d);
    pending(&mut w, &mut d, 60_000);
    assert_eq!((w.active(), w.idle(), w.start("LOG2.CSV")), (false, false, Err(FileResult::Busy)));
    // the next granted lend writes the row that waited and cuts the file; the end is not told again
    d.ram.refuse = false;
    assert_eq!(w.push(b"late\r\n"), Push::Refused);
    pending(&mut w, &mut d, 60_100);
    assert!(w.idle());
    assert_eq!(super::file(&mut d.ram, "LOG1.CSV").unwrap(), log);
    fsck_clean("cut late", &d.ram.d);
    // stop's lend refused for the deadline: Log stopped too
    super::without(&mut d.ram, "LOG1.CSV");
    d.ram.refuse = false;
    start(&mut w, &mut d);
    d.ram.refuse = true;
    assert!(w.stop());
    pending(&mut w, &mut d, 0);
    assert_eq!(
        w.poll(&mut d, LEND_DEADLINE_MS),
        LogPass::End { note: FileResult::LogStopped, written: 0 }
    );
    d.ram.refuse = false;
    pending(&mut w, &mut d, 2 * LEND_DEADLINE_MS);
    assert_eq!((w.idle(), super::file(&mut d.ram, "LOG1.CSV").unwrap().len()), (true, 0));
}

/// A running log of the header and flushes of 3 rows each, at least `until` bytes; its bytes.
fn flushed_log(w: &mut LogWriter, d: &mut Rec, until: usize) -> Vec<u8> {
    let mut log = header(LogSource::Dmm, 0).bytes().to_vec();
    w.start("LOG1.CSV").unwrap();
    assert_eq!(w.push(&log), Push::Queued);
    assert!(matches!(w.poll(d, 0), LogPass::Started { .. }));
    let mut i = 0;
    while log.len() < until {
        for _ in 0..3 {
            assert!(push(w, d, i, &mut log));
            i += 1;
        }
        pending(w, d, 0);
    }
    log
}

/// The drive with old text in the free clusters (no 0xFF in it).
fn used_rec(programs: bool) -> Rec {
    let mut d = rec();
    let v = Volume::mount(&mut d.ram).unwrap();
    let mut s = [0u8; fat::SECTOR];
    let e = v.create_log(&mut d.ram, &mut s, "", "OLD.TXT", u32::MAX, &[]).unwrap();
    for k in 0..e.size / SECTOR {
        v.write_block(&mut d.ram, "", &e, k, &[b'o'; fat::SECTOR]).unwrap();
    }
    delete(&mut d.ram, "OLD.TXT");
    d.programs = programs;
    d
}

#[test]
fn a_log_cut_by_a_power_loss_ends_after_its_last_whole_row_at_the_next_start() {
    for programs in [false, true] {
        let mut d = used_rec(programs);
        let base = d.ram.d.clone();
        let mut w = LogWriter::new();
        let log = flushed_log(&mut w, &mut d, 2 * SECTOR as usize + 300);
        let mut ends = vec![];
        // after each write, and in the middle of the one after it when that one needs no erase
        for (k, half) in (0..=d.writes.len()).flat_map(|k| [(k, false), (k, true)]) {
            let mut cut = Rec { ram: Ram { d: base.clone(), ..ram() }, writes: vec![], programs };
            let torn = d.writes.get(k).filter(|w| half && w.1.len() < fat::SECTOR);
            let torn = torn.map(|(a, s)| (*a, s[..s.len() / 2].to_vec()));
            for (a, s) in d.writes[..k].iter().chain(&torn) {
                cut.ram.d[*a as usize..][..s.len()].copy_from_slice(s);
            }
            let mut s = [0u8; fat::SECTOR];
            fat::recover(&mut cut, &mut s).unwrap();
            crate::logger::recover(&mut cut, &mut s);
            let Some(f) = super::file(&mut cut.ram, "LOG1.CSV") else {
                assert!(ends.is_empty(), "cut {k}: the file is gone");
                continue;
            };
            assert!(
                log.starts_with(&f) && f.ends_with(b"\r\n"),
                "cut {k} {half}: {} bytes",
                f.len()
            );
            fsck_clean("recovered", &cut.ram.d);
            ends.push(f.len());
        }
        assert!(ends.is_sorted() && ends.last() == Some(&log.len()), "{ends:?}");
    }
}

#[test]
fn a_log_erases_each_block_once() {
    let mut d = used_rec(true);
    let mut w = LogWriter::new();
    let log = flushed_log(&mut w, &mut d, 2 * SECTOR as usize + 300);
    let data = Volume::mount(&mut d.ram).unwrap().data;
    let mut blocks: Vec<u32> =
        d.writes.iter().filter(|w| w.0 >= data && w.1.len() == fat::SECTOR).map(|w| w.0).collect();
    assert_eq!(blocks.len(), 3, "{blocks:?}");
    blocks.dedup();
    assert_eq!(blocks.len(), 3);
    assert_eq!(super::file(&mut d.ram, "LOG1.CSV").unwrap()[..log.len()], log);
}

#[test]
fn the_start_leaves_other_files_under_a_log_name_alone() {
    let text = header(LogSource::Dmm, 0);
    let whole = |fill: u8, start: &[u8]| {
        let mut b = [fill; fat::SECTOR];
        b[..start.len()].copy_from_slice(start);
        b
    };
    // no header; the header but no 0xFF (a log that filled its last block)
    for block in [whole(0xFF, b"mine\n"), whole(b'x', text.bytes())] {
        let mut d = rec();
        let v = Volume::mount(&mut d.ram).unwrap();
        let mut s = [0u8; fat::SECTOR];
        let e = v.create(&mut d.ram, &mut s, "", "LOG1.CSV", 1).unwrap();
        v.write_block(&mut d.ram, "", &e, 0, &block).unwrap();
        crate::logger::recover(&mut d, &mut s);
        assert!(d.writes.is_empty());
    }
}

/// A log at its full length whose clusters another file shares: the start cuts the log's length
/// and frees none of the other file's clusters.
#[test]
fn the_start_cut_of_a_log_that_shares_clusters_frees_none_of_the_other_file() {
    let text = header(LogSource::Dmm, 0);
    let mut d = rec();
    let v = Volume::mount(&mut d.ram).unwrap();
    let mut s = [0u8; fat::SECTOR];
    let other = v.create_filled(&mut d.ram, &mut s, "", "OTHER.BIN", 3 * fat::SECTOR as u32, b'o');
    let other = other.unwrap();
    let log = v.create(&mut d.ram, &mut s, "", "LOG1.CSV", 3).unwrap();
    v.free_chain(&mut d.ram, &mut s, log.cluster).unwrap();
    d.ram.d[log.at as usize + 26..][..2].copy_from_slice(&other.cluster.to_le_bytes());
    let mut first = [0xFF; fat::SECTOR];
    first[..text.bytes().len()].copy_from_slice(text.bytes());
    v.write_block(&mut d.ram, "", &other, 0, &first).unwrap();
    let before = super::file(&mut d.ram, "OTHER.BIN");
    crate::logger::recover(&mut d, &mut s);
    let cut = v.lookup(&mut d.ram, "LOG1.CSV").unwrap().unwrap();
    assert_eq!(cut.size as usize, text.bytes().len(), "the log is cut");
    assert_eq!(v.check_entry(&mut d.ram, "", &other), Ok(()), "clusters of the other file");
    assert!(super::file(&mut d.ram, "OTHER.BIN") == before, "bytes of the other file");
}

/// Rows cut to 128 bytes have no line end, and neither has their header; the text of such a log
/// stays.
#[test]
fn a_log_without_line_ends_keeps_its_text_at_the_next_start() {
    let single = (1u16 << scope_core::user::SINGLE_KINDS) - 1;
    let names: String =
        scope_core::measure::TYPE_NAMES[..12].iter().map(|n| format!(",{n} (V)")).collect();
    let head = format!("Elapsed s (interval 1 s){names}\r\n");
    let long = format!("1.000{}\r\n", ",0.000500000000".repeat(12));
    let short = format!("2.000{}\r\n", ",".repeat(12));
    assert!(head.len() > 128 && long.len() > 128 && single.count_ones() == 12);
    // the rows after the header: long ones, short ones with a line end, one cut by the power loss
    for (rows, torn) in [
        ("", 0),
        ("l", 0),
        ("lll", 0),
        ("s", 0),
        ("sl", 0),
        ("lsl", 0),
        ("sls", 50),
        (&*"l".repeat(60), 7),
    ] {
        let mut text = head.as_bytes()[..128].to_vec();
        for r in rows.chars() {
            let row = if r == 'l' { &long } else { &short };
            text.extend(&row.as_bytes()[..row.len().min(128)]);
        }
        text.extend(&long.as_bytes()[..torn]);
        let mut d = rec();
        let mut w = LogWriter::new();
        start(&mut w, &mut d);
        for part in text.chunks(100) {
            assert_eq!(w.push(part), Push::Queued);
            pending(&mut w, &mut d, 0);
        }
        // the power goes: the file has its full length
        let mut s = [0u8; fat::SECTOR];
        crate::logger::recover(&mut d, &mut s);
        let f = super::file(&mut d.ram, "LOG1.CSV").unwrap();
        assert!(f == text, "{rows} {torn}: {} of {} bytes left", f.len(), text.len());
        fsck_clean("kept", &d.ram.d);
    }
}

#[test]
fn log_stop_without_rows_leaves_an_empty_file() {
    let mut d = rec();
    let run = largest_run(&mut d.ram);
    let mut w = LogWriter::new();
    start(&mut w, &mut d);
    assert!(w.stop());
    assert_eq!(w.poll(&mut d, 0), LogPass::End { note: FileResult::Saved, written: 0 });
    let v = Volume::mount(&mut d.ram).unwrap();
    let e = v.lookup(&mut d.ram, "LOG1.CSV").unwrap().unwrap();
    assert_eq!((e.cluster, e.size), (0, 0));
    assert_eq!(largest_run(&mut d.ram), run);
    fsck_clean("empty", &d.ram.d);
}

#[test]
fn log_start_requests() {
    let mut d = rec();
    let mut w = LogWriter::new();
    assert_eq!(w.start("a long name.csv"), Err(FileResult::BadName));
    start(&mut w, &mut d);
    assert_eq!(w.start("LOG2.CSV"), Err(FileResult::Busy));
    assert!(w.stop());
    assert!(matches!(w.poll(&mut d, 0), LogPass::End { note: FileResult::Saved, .. }));
    // the name is taken now: Exists, nothing written
    let n = d.writes.len();
    w.start("LOG1.CSV").unwrap();
    assert_eq!(w.poll(&mut d, 0), LogPass::End { note: FileResult::Exists, written: 0 });
    assert_eq!(d.writes.len(), n);
    // a stop before the file exists: the next poll tells the end, nothing written
    w.start("LOG2.CSV").unwrap();
    assert_eq!(w.push(&row(0)), Push::Queued);
    assert!(w.stop() && w.stop() && w.active());
    assert_eq!(w.push(&row(1)), Push::Refused);
    assert_eq!(w.start("LOG2.CSV"), Err(FileResult::Busy));
    assert_eq!(w.poll(&mut d, 0), LogPass::End { note: FileResult::LogStopped, written: 0 });
    assert!(w.idle() && !w.stop());
    assert_eq!(w.poll(&mut d, 0), LogPass::Pending);
    assert_eq!(d.writes.len(), n);
    // no drive
    d.ram.present = false;
    w.start("LOG2.CSV").unwrap();
    assert_eq!(w.poll(&mut d, 0), LogPass::End { note: FileResult::NoDrive, written: 0 });
}
