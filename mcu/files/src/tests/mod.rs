//! Host tests of the CSV save on the FileSave skeleton: a RAM drive (testdata/drive.rs, fat::Disk)
//! whose lends a test refuses (Busy) / denies (no drive), and the fpga-model take
//! (fpga_model::Take: CMD_TAKE claims the held record at once, STATUS TAKE_READY, RECORD_FIFO words
//! of the window rows the save wrote).
extern crate std;
use crate::csv::{CsvIo, Wanted};
use crate::{FileName, FileResult, LEND_DEADLINE_MS, Lend, NotLent, Outcome, SECTOR};
use fat::{Sector, Volume};
use scope_core::readout::ReadOut;
use scope_core::record_view::RecordView;
use scope_core::setup::Setup;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::{boxed::Box, vec, vec::Vec};

/// The read-back models answer at once: nothing waits, nothing needs a kick.
struct NoWait;

impl fpgamap::glass::readback::Waiter for NoWait {
    fn wait_us(&mut self, _: u32) {}
    fn kick(&mut self) {}
}

mod arb;
mod bode_csv;
mod calib;
mod csv;
mod csv_record;
mod decode_csv;
mod fft_csv;
#[path = "../../../testdata/garbage.rs"]
mod garbage;
mod garbage_arb;
mod log;
mod logger;
mod name;
mod partial;
mod pass_work;
mod refs;
mod save;
mod save_cut;
mod save_reads;
mod shared_chain;
mod shot;
mod start_reads;

/// The board of this build is the HDS2202: one channel samples at 125 MSa/s at most, so there is no
/// SINGLE record. Told by the board code, never by the constant the code under test reads.
pub(crate) fn is_hds2202() -> bool {
    fpgamap::regs::image_kind::BOARD_CODE == fpgamap::regs::board::HDS2202_LS
}

/// RAM drive: the image bytes (fat tests.rs `Mem`) plus the MSC lend as drive.rs `Drive::lend`
/// answers it: no flash = NoDrive, a host transfer = Busy (`refuse`), else the closure with a block
/// of its own.
struct Ram {
    d: Vec<u8>,
    present: bool,
    refuse: bool,
    /// Lends granted before every further one is refused (None = no limit).
    grants: Option<u32>,
    changed: u32,
    /// Sector writes done so far.
    writes: u32,
    /// Reads done so far: address, length.
    reads: Vec<(u32, usize)>,
    /// Sector writes that succeed before one fails (once; None = none fails).
    fail_after: Option<u32>,
}

impl fat::Disk for Ram {
    type Error = ();
    fn read(&mut self, addr: u32, buf: &mut [u8]) -> Result<(), ()> {
        let a = addr as usize;
        self.reads.push((addr, buf.len()));
        buf.copy_from_slice(self.d.get(a..a + buf.len()).ok_or(())?);
        Ok(())
    }
    fn write_sector(&mut self, addr: u32, data: &Sector) -> Result<(), ()> {
        assert_eq!(addr % SECTOR, 0, "unaligned sector write {addr:#x}");
        match self.fail_after {
            Some(0) => {
                self.fail_after = None;
                return Err(());
            }
            Some(n) => self.fail_after = Some(n - 1),
            None => {}
        }
        self.writes += 1;
        self.d[addr as usize..(addr + SECTOR) as usize].copy_from_slice(data);
        Ok(())
    }
}

impl Lend for Ram {
    fn present(&self) -> bool {
        self.present
    }
    fn lend<R>(&mut self, f: impl FnOnce(&mut Self, &mut Sector) -> R) -> Result<R, NotLent> {
        if !self.present {
            return Err(NotLent::NoDrive);
        }
        if self.refuse || self.grants == Some(0) {
            return Err(NotLent::Busy);
        }
        if let Some(g) = self.grants.as_mut() {
            *g -= 1;
        }
        let mut block = Box::new([0u8; fat::SECTOR]);
        Ok(f(self, &mut block))
    }
    fn medium_changed(&mut self) {
        self.changed += 1;
    }
}

fn ram() -> Ram {
    Ram {
        d: crate::test_drive::drive(),
        present: true,
        refuse: false,
        grants: None,
        changed: 0,
        writes: 0,
        reads: Vec::new(),
        fail_after: None,
    }
}

/// The file's bytes on the image (None: no such file).
fn file(d: &mut Ram, name: &str) -> Option<Vec<u8>> {
    let v = Volume::mount(d).unwrap();
    let e = v.lookup(d, name).unwrap()?;
    let mut out = vec![0u8; e.size as usize];
    assert_eq!(v.read(d, &e, 0, &mut out).unwrap(), out.len());
    Some(out)
}

/// The name removed from the image, so a test starts without it.
fn without(d: &mut Ram, name: &str) {
    if file(d, name).is_some() {
        delete(d, name);
    }
}

/// The host deletes the root file `name`.
fn delete(d: &mut Ram, name: &str) {
    let v = Volume::mount(d).unwrap();
    let e = v.lookup(d, name).unwrap().unwrap();
    v.remove(d, &mut [0; fat::SECTOR], "", &e).unwrap();
    assert!(file(d, name).is_none());
}

type Bus = fpga_model::RegFile<fpga_model::Take>;

/// The held record of the default setup (K4, DUAL, trigger at its trigger sample): both channels
/// hold `codes()` over the whole ring, one held record: CMD_TAKE claims it at once, READY.
fn bus() -> Bus {
    let acq = Setup::default().acq();
    let codes = codes();
    let record = fpga_model::Record::new(
        fpga_model::Fmt::Dual,
        acq.derive().regs.ring_log2(),
        0,
        [&codes, &codes],
        Some((acq.derive().trig_sample as usize, 0)),
    );
    fpga_model::RegFile::with(fpga_model::Take::held(vec![record], 0))
}

/// The samples of the ring of the default setup.
fn codes() -> Vec<i8> {
    let acq = Setup::default().acq();
    (0..fpga_model::Record::capacity(fpga_model::Fmt::Dual, acq.derive().regs.ring_log2()) as i32)
        .map(|i| ((i * 37) % 201 - 100) as i8)
        .collect()
}

/// The rows the window save of `setup` holds of channel 0 when the record is `codes()` (the first
/// window sample is the trigger sample + win_offset = the window's first sample; ZIP: each group of
/// `ratio` samples gives its maximum, then its minimum, and a row is the pair's mean, rounded half
/// up).
fn window_rows(setup: &Setup) -> Vec<i8> {
    let acq = setup.acq();
    let win = scope_core::window::take_window(&scope_core::setup::display_window(setup, &REC));
    let codes = codes();
    let first = win.first().rem_euclid(codes.len() as i32) as usize;
    let at = |k: usize| i16::from(codes[(first + k) % codes.len()]);
    let (zip, _) = win.ratios();
    let n = crate::csv_text::window_rows(&acq, &win).n;
    if zip == 1 {
        return (0..n).map(|k| at(k) as i8).collect();
    }
    (0..n / 2)
        .map(|g| {
            let group: Vec<i16> = (0..zip as usize).map(|k| at(g * zip as usize + k)).collect();
            ((group.iter().max().unwrap() + group.iter().min().unwrap() + 1).div_euclid(2)) as i8
        })
        .collect()
}

const REC: RecordView =
    RecordView { stopped: false, gen: 0, gain: [1024; 2], split: 0, view: None, view_steps: 0 };

/// The CSV save of channel `ch` as file `number` (0-based), probe factor 10, no measure step yet.
fn wanted(number: u8, ch: usize, setup: Option<&Setup>) -> Wanted<'_> {
    Wanted {
        number,
        ch: scope_core::channel::ChannelId::BOTH[ch],
        probe: scope_core::user::Probe::X10,
        setup,
        meas: None,
    }
}

pub(crate) fn readout() -> &'static ReadOut {
    Box::leak(Box::new(ReadOut::new()))
}

/// Polls every `step_ms` from `ms` until the save answers (`each`: the test's drive script before
/// each pass).
fn run(
    io: &mut CsvIo,
    b: &mut Bus,
    d: &mut Ram,
    setup: &Setup,
    mut ms: u32,
    step_ms: u32,
    mut each: impl FnMut(&CsvIo, &mut Ram),
) -> (Outcome, u32) {
    for _ in 0..10_000 {
        each(io, d);
        if let Some(o) = io.poll(b, ms, d, Some(setup), &REC) {
            return (o, ms);
        }
        ms += step_ms;
    }
    panic!("the save never answered");
}

/// The text crate::csv_text makes of the save's header and rows (cluster by cluster, cut to
/// Csv::len).
fn text(csv: &crate::csv_text::Csv) -> Vec<u8> {
    let len = csv.len() as usize;
    let mut out = Vec::new();
    let mut at = crate::csv_text::RowCursor::start(csv, csv.samples.len() as u32);
    while out.len() < len {
        let mut s = [0u8; fat::SECTOR];
        let n = at.fill_samples(csv, &mut s);
        out.extend_from_slice(&s[..n]);
    }
    out.truncate(len);
    out
}

const VOL: usize = 0x3F000;
static TMP: AtomicU32 = AtomicU32::new(0);

/// fsck.fat -n of the volume inside the drive image.
fn fsck_clean(what: &str, d: &Ram) {
    fsck_image(what, &d.d[VOL..]);
}

fn fsck_image(what: &str, volume: &[u8]) {
    let p = std::env::temp_dir().join(std::format!(
        "files_gaps_{}_{}.img",
        std::process::id(),
        TMP.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(&p, volume).unwrap();
    let out =
        Command::new("fsck.fat").arg("-n").arg(&p).output().expect("fsck.fat (dosfstools) missing");
    std::fs::remove_file(&p).unwrap();
    let text = std::string::String::from_utf8_lossy(&out.stdout).into_owned()
        + &std::string::String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "fsck.fat {what}: {text}");
}

/// The fields of an outcome as one line (a test dump of the files data, not the console line: the
/// mapping onto console::reply::save is tested in fw file_lines; the dump follows the console SAVE
/// lines without the `SAVE ` prefix and CRLF).
fn save_fields(o: &Outcome) -> std::string::String {
    let mut text = [0; 12];
    let name = o.name.text(&mut text);
    match o.tail {
        crate::SaveTail::Bytes(len) => {
            std::format!("{} {} ms {} bytes {}", name, o.note.word(), o.ms, len)
        }
        crate::SaveTail::None => std::format!("{} {} ms {}", name, o.note.word(), o.ms),
    }
}

/// A program finds a CSV column by its name: no name of the header line `l` has a blank before or
/// after it.
fn no_blank_at_a_cell_end(l: &str) {
    for cell in l.trim_end_matches("\r\n").split(',') {
        assert_eq!(cell, cell.trim(), "header line {l:?}");
    }
}
