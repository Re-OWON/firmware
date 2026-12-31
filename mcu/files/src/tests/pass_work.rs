//! What one main-loop pass of a save asks of the drive flash: erases, page programs, bytes read,
//! counted with the rules of `drivers::drive_flash::SpiFlash::update_sector` and `program`.
use super::save::{Glass, GlassBus};
use super::{NoWait, Ram, ram, readout};
use crate::shot::ShotIo;
use crate::{FileName, FileResult, FileSave, Lend, NotLent, Pass, SECTOR, Source};
use fat::{Sector, Volume};
extern crate std;
use std::{format, println, string::String, vec, vec::Vec};

const PAGE: usize = 256;
/// The pass that opens a new file writes the FAT and a directory sector, each with a journal image.
const LONGEST_ERASES: u32 = 4;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct Work {
    erases: u32,
    programs: u32,
    read_bytes: usize,
}

/// The RAM drive behind the flash driver's rules, so that the journal of crate `fat` runs.
struct Flash {
    ram: Ram,
    work: Work,
}

impl Flash {
    fn cells(&mut self, addr: u32, len: usize) -> &mut [u8] {
        &mut self.ram.d[addr as usize..addr as usize + len]
    }
    /// The work since the last call.
    fn take(&mut self) -> Work {
        core::mem::take(&mut self.work)
    }
}

impl fat::Disk for Flash {
    type Error = ();
    fn read(&mut self, addr: u32, buf: &mut [u8]) -> Result<(), ()> {
        self.work.read_bytes += buf.len();
        buf.copy_from_slice(self.cells(addr, buf.len()));
        Ok(())
    }
    fn write_sector(&mut self, addr: u32, data: &Sector) -> Result<(), ()> {
        self.work.read_bytes += data.len(); // compare before
        let old = self.cells(addr, data.len()).to_vec();
        if old == data {
            return Ok(());
        }
        let erase = old.iter().zip(data).any(|(&old, &new)| !old & new != 0);
        if erase {
            self.cells(addr, data.len()).fill(0xFF);
            self.work.erases += 1;
        }
        for (page, at) in data.chunks(PAGE).zip((addr..).step_by(PAGE)) {
            if self.cells(at, PAGE) != page {
                self.cells(at, PAGE).copy_from_slice(page);
                self.work.programs += 1;
            }
        }
        self.work.read_bytes += 2 * data.len(); // compare of every page, verify
        Ok(())
    }
    fn program(&mut self, addr: u32, data: &[u8]) -> Result<bool, ()> {
        if !data.is_empty() {
            self.cells(addr, data.len()).iter_mut().zip(data).for_each(|(cell, &b)| *cell &= b);
            self.work.programs += 1;
            self.work.read_bytes += data.len();
        }
        Ok(true)
    }
}

impl Lend for Flash {
    fn present(&self) -> bool {
        true
    }
    fn lend<R>(&mut self, f: impl FnOnce(&mut Self, &mut Sector) -> R) -> Result<R, NotLent> {
        let mut block = vec![0u8; fat::SECTOR];
        let block: &mut Sector = block.as_mut_slice().try_into().unwrap();
        Ok(f(self, block))
    }
    fn medium_changed(&mut self) {}
    fn file_rewritten(&mut self) {}
}

/// Text of `written` bytes in a file opened with room for `room`.
struct Text {
    room: u32,
    written: u32,
    given: u32,
}

impl Source for Text {
    fn len(&mut self) -> u32 {
        self.room
    }
    fn written(&self) -> Option<u32> {
        (self.given >= self.written).then_some(self.written)
    }
    fn fill(&mut self, _: u32, out: &mut Sector) -> usize {
        let n = (self.written - self.given).min(SECTOR) as usize;
        out[..n].fill(b'1');
        self.given += n as u32;
        n
    }
}

/// WAVE1.CSV saved: the work of every pass.
fn save(flash: &mut Flash, room: u32, written: u32) -> Vec<Work> {
    let mut source = Text { room, written, given: 0 };
    let mut save = FileSave::new(FileName::Wave(0));
    save.begin(FileName::Wave(0), 0);
    save.open();
    flash.take();
    let mut passes = vec![];
    loop {
        let pass = save.poll(flash, passes.len() as u32, &mut source);
        passes.push(flash.take());
        if let Pass::End { note, len } = pass {
            assert_eq!((note, len), (FileResult::Saved, written));
            return passes;
        }
    }
}

/// A drive as a used one: every block of the data area and the journal holds old bytes; `full` =
/// free clusters for a file of `spare` blocks only.
fn used_drive(full: Option<u32>) -> Flash {
    let mut flash = Flash { ram: ram(), work: Work::default() };
    let volume = Volume::mount(&mut flash).unwrap();
    let mut block = [0u8; fat::SECTOR];
    // the image slots were written by earlier saves
    flash.cells(0x2000, 0x3D000).fill(0);
    let (first, free) = volume.largest_free_run(&mut flash, &mut block).unwrap();
    let start = volume.data + (u32::from(first) - 2) * SECTOR;
    flash.cells(start, (free * SECTOR) as usize).fill(0);
    if let Some(spare) = full {
        volume.create(&mut flash, &mut block, "", "FILL.BIN", free - spare).unwrap();
    }
    flash
}

fn row(what: &str, passes: &[Work]) -> String {
    let longest = passes.iter().max_by_key(|w| (w.erases, w.programs, w.read_bytes)).unwrap();
    let sum = |f: fn(&Work) -> u32| passes.iter().map(f).sum::<u32>();
    let read: usize = passes.iter().map(|w| w.read_bytes).sum();
    let longest_pass = passes.iter().position(|w| w == longest).unwrap();
    format!(
        "{what}: passes {} | longest #{longest_pass} erases {} programs {} read {} | whole erases {} programs {} read {read}",
        passes.len(),
        longest.erases,
        longest.programs,
        longest.read_bytes,
        sum(|w| w.erases),
        sum(|w| w.programs),
    )
}

#[test]
fn no_pass_of_a_save_erases_more_than_two_journaled_sectors() {
    for (drive, full) in [("empty", None), ("full", Some(230))] {
        let mut flash = used_drive(full);
        for (what, room, written) in [
            ("new 3 KB", 3125, 3125),
            ("replaced 3 KB, same clusters", 3281, 3281),
            ("replaced 3 KB by 6 KB", 6425, 6425),
            ("replaced 6 KB by 3 KB", 3125, 3125),
            ("64K record, first time", 220 * SECTOR, 804_934),
        ] {
            let passes = save(&mut flash, room, written);
            println!("{}", row(&format!("{drive}, {what}"), &passes));
            assert!(passes.iter().all(|w| w.erases <= LONGEST_ERASES), "{drive}, {what}");
            if passes.len() < 6 {
                println!("    {passes:?}");
            }
        }
    }
    for (drive, full) in [("empty", None), ("full", Some(230))] {
        let mut flash = used_drive(full);
        for what in ["new picture", "replaced picture"] {
            let mut glass = GlassBus::with(Glass::default());
            let mut shot = ShotIo::new();
            assert!(shot.request(1, readout()));
            let mut passes = vec![];
            flash.take();
            loop {
                let end = shot.poll(&mut glass, passes.len() as u32, &mut NoWait, &mut flash);
                passes.push(flash.take());
                if let Some(end) = end {
                    assert_eq!(end.note, FileResult::Saved);
                    break;
                }
            }
            println!("{}", row(&format!("{drive}, {what}"), &passes));
            assert!(passes.iter().all(|w| w.erases <= LONGEST_ERASES), "{drive}, {what}");
        }
    }
}
