//! Host tests of the CSV save on the FileSave skeleton: a RAM drive (the unit's SPI0 dump, fat::Disk) whose lends a
//! test refuses (Busy) / denies (no drive), and the fpga-model take (fpga_model::Take: CMD_TAKE claims the held record
//! at once, STATUS TAKE_READY, FIFO_A / FIFO_B pop the lane codes).
extern crate std;
use crate::csv::CsvIo;
use crate::{Lend, NotLent, Outcome, LEND_DEADLINE_MS, SECTOR};
use fat::{Sector, Volume};
use fpgamap::acquire::RecordView;
use fpgamap::readout::ReadOut;
use fpgamap::start::Setup;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::{boxed::Box, vec, vec::Vec};

#[path = "../../../testdata/garbage.rs"]
mod garbage;
mod garbage_arb;
mod arb;
mod bode_csv;
mod csv;
mod decode_csv;
mod fft_csv;
mod log;
mod logger;
mod refs;
mod save;
mod shot;

const DUMP: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../testdata/reported.bin");

/// RAM drive: the image bytes (fat tests.rs `Mem`) plus the MSC lend as drive.rs `Drive::lend` answers it: no flash
/// = NoDrive, a host transfer = Busy (`refuse`), else the closure with a block of its own.
struct Ram {
    d: Vec<u8>,
    present: bool,
    refuse: bool,
    /// Lends granted before every further one is refused (None = no limit).
    grants: Option<u32>,
    changed: u32,
}

impl fat::Disk for Ram {
    type Error = ();
    fn read(&mut self, addr: u32, buf: &mut [u8]) -> Result<(), ()> {
        let a = addr as usize;
        buf.copy_from_slice(self.d.get(a..a + buf.len()).ok_or(())?);
        Ok(())
    }
    fn write_sector(&mut self, addr: u32, data: &Sector) -> Result<(), ()> {
        assert_eq!(addr % SECTOR, 0, "unaligned sector write {addr:#x}");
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
    Ram { d: std::fs::read(DUMP).unwrap(), present: true, refuse: false, grants: None, changed: 0 }
}

/// The file's bytes on the image (None: no such file).
fn file(d: &mut Ram, name: &str) -> Option<Vec<u8>> {
    let v = Volume::mount(d).unwrap();
    let e = v.lookup(d, name).unwrap()?;
    let mut out = vec![0u8; e.size as usize];
    assert_eq!(v.read(d, &e, 0, &mut out).unwrap(), out.len());
    Some(out)
}

/// The name removed from the image (an old export from the dump), so a test starts without it.
fn without(d: &mut Ram, name: &str) {
    let v = Volume::mount(d).unwrap();
    let mut s = [0u8; fat::SECTOR];
    let _ = v.remove(d, &mut s, name);
    assert!(file(d, name).is_none());
}

type Bus = fpga_model::RegFile<fpga_model::Take>;

/// Both lanes hold `codes` (one held record: CMD_TAKE claims it at once, READY).
fn bus(codes: &[i8]) -> Bus {
    fpga_model::RegFile::with(fpga_model::Take::held(fpga_model::Take::codes([codes, codes]), 0))
}

fn codes() -> Vec<i8> {
    (0..4096).map(|i: i32| ((i * 37) % 201 - 100) as i8).collect()
}

const REC: RecordView = RecordView { stopped: false, gen: 0 };

fn readout() -> &'static ReadOut {
    Box::leak(Box::new(ReadOut::new()))
}

/// Polls every `step_ms` from `ms` until the save answers (`each`: the test's drive script before each pass).
fn run(io: &mut CsvIo, b: &mut Bus, d: &mut Ram, setup: &Setup, mut ms: u32, step_ms: u32, mut each: impl FnMut(&CsvIo, &mut Ram)) -> (Outcome, u32) {
    for _ in 0..10_000 {
        each(io, d);
        if let Some(o) = io.poll(b, ms, d, Some(setup), REC) {
            return (o, ms);
        }
        ms += step_ms;
    }
    panic!("the save never answered");
}

/// The text fpgamap::csv makes of the save's header and rows (Csv::fill per cluster, cut to Csv::len).
fn text(csv: &fpgamap::csv::Csv) -> Vec<u8> {
    let len = csv.len() as usize;
    let mut out = Vec::new();
    let mut c = 0;
    while out.len() < len {
        let mut s = [0u8; fat::SECTOR];
        let n = csv.fill(c * SECTOR, &mut s);
        out.extend_from_slice(&s[..n]);
        c += 1;
    }
    out.truncate(len);
    out
}

const VOL: usize = 0x3F000;
static TMP: AtomicU32 = AtomicU32::new(0);

/// fsck.fat -n of the volume inside the dump image.
fn fsck_clean(what: &str, d: &Ram) {
    let p = std::env::temp_dir().join(std::format!("files_gaps_{}_{}.img", std::process::id(), TMP.fetch_add(1, Ordering::Relaxed)));
    std::fs::write(&p, &d.d[VOL..]).unwrap();
    let out = Command::new("fsck.fat").arg("-n").arg(&p).output().expect("fsck.fat (dosfstools) missing");
    std::fs::remove_file(&p).unwrap();
    let text = std::string::String::from_utf8_lossy(&out.stdout).into_owned() + &std::string::String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "fsck.fat {what}: {text}");
}

/// The fields of an outcome as one line (a test dump of the files data, not the console line: the mapping onto
/// console::reply::save is tested in the filereply crate,; the dump follows the SAVE lines recorded at
/// 43f683f31 without the `SAVE ` prefix and CRLF).
fn save_fields(o: &Outcome) -> std::string::String {
    match o.tail {
        crate::SaveTail::Bytes(len) => std::format!("{} {} ms {} bytes {}", o.name, o.note, o.ms, len),
        crate::SaveTail::Ready0 { seen, missed } => std::format!("{} {} ms {} ready0 {}/{}", o.name, o.note, o.ms, seen, missed),
    }
}
