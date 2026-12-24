//! Host tests of the installer on one model of the unit: internal flash and user drive share an operation counter, so the
//! power can fail before, inside and after every flash and drive operation.

use crate::layout::*;
use crate::stock_backup::{self as backup, Fault};
use crate::{Chip, FlashFault};
use fat::{Disk, Sector, Volume, SECTOR};
use std::{cell::RefCell, rc::Rc, vec, vec::Vec};

const STATUS: usize = (STATUS_PAGE - FLASH_BASE) as usize;

/// How far the operation gets in which the power fails.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Torn {
    Before,
    Half,
    After,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
    Erase(u32),
    Program(u32),
    Sector(u32),
}

#[derive(Clone)]
struct State {
    flash: Vec<u8>,
    drive: Vec<u8>,
    ops: Vec<Op>,
    cut: Option<(usize, Torn)>,
    dead: bool,
    /// Erase and program below this address report a fault and do nothing (a write-protected range).
    protected_below: u32,
    /// The drive takes no more than this many sector writes.
    drive_writes_left: usize,
    crc: u32,
}

/// One scope. `chip()` and `disk()` are handles onto the same state.
struct Unit(Rc<RefCell<State>>);
struct Flash(Rc<RefCell<State>>);
struct Drive(Rc<RefCell<State>>);

impl Unit {
    fn new(drive: Vec<u8>) -> Unit {
        let mut flash = vec![0xFF; 0x80000];
        flash[..backup::CODE as usize].copy_from_slice(&known_bootloader());
        // status page and calibration pages: any change shows
        for (index, byte) in flash[STATUS..].iter_mut().enumerate() {
            *byte = index as u8 ^ 0x5A;
        }
        flash[STATUS + 8..STATUS + 12].fill(0);
        Unit(Rc::new(RefCell::new(State {
            flash,
            drive,
            ops: vec![],
            cut: None,
            dead: false,
            protected_below: 0,
            drive_writes_left: usize::MAX,
            crc: 0,
        })))
    }
    fn chip(&self) -> Flash {
        Flash(self.0.clone())
    }
    fn disk(&self) -> Drive {
        Drive(self.0.clone())
    }
    /// The power is back: nothing fails any more, the operation log starts again.
    fn power_on(&self) {
        let mut state = self.0.borrow_mut();
        (state.cut, state.dead) = (None, false);
        state.ops.clear();
    }
    /// The bytes of a file in the root.
    fn file(&self, name: &str) -> Option<Vec<u8>> {
        let disk = &mut self.disk();
        let volume = Volume::mount(disk).unwrap();
        let entry = volume.lookup(disk, name).unwrap()?;
        let mut bytes = vec![0; entry.size as usize];
        assert_eq!(volume.read(disk, &entry, 0, &mut bytes), Ok(bytes.len()));
        Some(bytes)
    }
}

impl State {
    /// The part of the operation that is done; Err = the power is gone already.
    fn step(&mut self, op: Op) -> Result<Option<Torn>, ()> {
        if self.dead {
            return Err(());
        }
        self.ops.push(op);
        match self.cut {
            Some((at, torn)) if at == self.ops.len() - 1 => {
                self.dead = true;
                Ok(Some(torn))
            }
            _ => Ok(None),
        }
    }
}

impl Chip for Flash {
    fn word(&self, address: u32) -> u32 {
        assert_eq!(address % 4, 0);
        crate::u32_at(&self.0.borrow().flash, (address - FLASH_BASE) as usize)
    }
    fn erase(&mut self, page: u32) -> Result<(), FlashFault> {
        assert_eq!(page % PAGE, 0);
        let mut state = self.0.borrow_mut();
        if page < state.protected_below {
            return Err(FlashFault);
        }
        let torn = state.step(Op::Erase(page)).map_err(|()| FlashFault)?;
        let count = match torn {
            Some(Torn::Before) => 0,
            Some(Torn::Half) => PAGE as usize / 2,
            _ => PAGE as usize,
        };
        state.flash[(page - FLASH_BASE) as usize..][..count].fill(0xFF);
        if torn.is_some() { Err(FlashFault) } else { Ok(()) }
    }
    fn program(&mut self, address: u32, word: u32) -> Result<(), FlashFault> {
        if self.word(address) != u32::MAX {
            return Err(FlashFault); // only erased words program
        }
        let mut state = self.0.borrow_mut();
        if address < state.protected_below {
            return Err(FlashFault);
        }
        let torn = state.step(Op::Program(address)).map_err(|()| FlashFault)?;
        let count = match torn {
            Some(Torn::Before) => 0,
            Some(Torn::Half) => 2,
            _ => 4,
        };
        state.flash[(address - FLASH_BASE) as usize..][..count].copy_from_slice(&word.to_le_bytes()[..count]);
        if torn.is_some() { Err(FlashFault) } else { Ok(()) }
    }
    fn crc_reset(&mut self) {
        self.0.borrow_mut().crc = u32::MAX;
    }
    fn crc_word(&mut self, word: u32) {
        let mut state = self.0.borrow_mut();
        state.crc = (0..32).fold(state.crc ^ word, |crc, _| (crc << 1) ^ if crc >> 31 == 1 { 0x04C1_1DB7 } else { 0 });
    }
    fn crc_state(&self) -> u32 {
        self.0.borrow().crc
    }
    fn crc_flash(&mut self, address: u32, words: u32) {
        for index in 0..words {
            let word = self.word(address + index * 4).reverse_bits();
            self.crc_word(word);
        }
    }
    fn kick(&mut self) {}
}

impl Disk for Drive {
    type Error = ();
    fn read(&mut self, address: u32, buf: &mut [u8]) -> Result<(), ()> {
        let at = address as usize;
        buf.copy_from_slice(self.0.borrow().drive.get(at..at + buf.len()).ok_or(())?);
        Ok(())
    }
    fn write_sector(&mut self, address: u32, data: &Sector) -> Result<(), ()> {
        assert_eq!(address as usize % SECTOR, 0);
        let mut state = self.0.borrow_mut();
        state.drive_writes_left = state.drive_writes_left.checked_sub(1).ok_or(())?;
        let torn = state.step(Op::Sector(address))?;
        let sector = &mut state.drive[address as usize..][..SECTOR];
        match torn {
            Some(Torn::Before) => {}
            Some(Torn::Half) => {
                sector.fill(0xFF);
                sector[..SECTOR / 2].copy_from_slice(&data[..SECTOR / 2]);
            }
            _ => sector.copy_from_slice(data),
        }
        if torn.is_some() { Err(()) } else { Ok(()) }
    }
}

/// CRC-32 (zlib form) register over `bytes`, without the final inversion.
fn crc_register(bytes: &[u8]) -> u32 {
    bytes.iter().fold(u32::MAX, |crc, &byte| (0..8).fold(crc ^ u32::from(byte), |c, _| if c & 1 == 1 { c >> 1 ^ 0xEDB8_8320 } else { c >> 1 }))
}

/// Made-up bytes with the CRC of the known bootloader: the last word is solved for it.
fn known_bootloader() -> Vec<u8> {
    let mut code: Vec<u8> = (0..backup::CODE as usize - 4).map(|i| (i * 13 + i / 251) as u8).collect();
    let mut register = !0xD859_BAE6u32;
    for _ in 0..32 {
        register = if register >> 31 == 1 { (register ^ 0xEDB8_8320) << 1 | 1 } else { register << 1 };
    }
    let last = register ^ crc_register(&code);
    code.extend(last.to_le_bytes());
    code
}

/// A drive of 128 clusters with one FAT; `files` = name and length, contents zero.
fn drive(files: &[(&str, u32)]) -> Vec<u8> {
    let mut d = vec![0u8; 131 * SECTOR];
    d[0] = 0xEB;
    d[11..24].copy_from_slice(&[0x00, 0x10, 1, 1, 0, 1, 0x00, 0x02, 131, 0, 0xF8, 1, 0]);
    d[510..512].copy_from_slice(&[0x55, 0xAA]);
    d[SECTOR..SECTOR + 3].copy_from_slice(&[0xF8, 0xFF, 0xFF]);
    let mut disk = fat::test_support::MemDisk::new(d);
    let volume = Volume::mount(&mut disk).unwrap();
    for (name, len) in files {
        volume.create_len(&mut disk, &mut [0; SECTOR], "", name, *len).unwrap();
    }
    disk.d
}

fn backup_written() -> Unit {
    let unit = Unit::new(drive(&[]));
    backup::write(&mut unit.chip(), &mut unit.disk(), &mut [0; SECTOR]).unwrap();
    unit
}

fn open(unit: &Unit) -> Result<backup::Backup, Fault> {
    backup::open(&mut unit.chip(), &mut unit.disk(), &mut [0; SECTOR])
}

#[test]
fn backup_layout_is_header_then_bootloader_then_status_page() {
    let unit = backup_written();
    let file = unit.file("STOCKBL.BIN").unwrap();
    assert_eq!(file.len(), 20 + 51_200 + 2_048);
    assert_eq!(&file[..8], b"REOWONBL");
    let field = |at| crate::u32_at(&file, at);
    assert_eq!([field(8), field(12), field(16)], [1, 53_248, !crc_register(&file[20..])]);
    let flash = &unit.0.borrow().flash;
    assert_eq!(file[20..20 + 51_200], flash[..51_200]);
    assert_eq!(file[20 + 51_200..], flash[0x7D000..0x7D800]);
}

#[test]
fn backup_reads_back_by_content_offset() {
    let unit = backup_written();
    let file = open(&unit).unwrap();
    let mut page = [0; PAGE as usize];
    for at in (0..backup::CONTENT).step_by(PAGE as usize) {
        file.read(&mut unit.disk(), at, &mut page).unwrap();
        let from = if at < backup::BOOTLOADER { at as usize } else { STATUS };
        assert_eq!(page[..], unit.0.borrow().flash[from..][..PAGE as usize], "{at:#x}");
    }
}

#[test]
fn damaged_or_foreign_backup_is_refused() {
    assert_eq!(open(&Unit::new(vec![0; 131 * SECTOR])), Err(Fault::NoVolume));
    assert_eq!(open(&Unit::new(drive(&[]))), Err(Fault::Missing));
    assert_eq!(open(&Unit::new(drive(&[("STOCKBL.BIN", backup::FILE_LEN - 1)]))), Err(Fault::Damaged));
    assert_eq!(open(&Unit::new(drive(&[("STOCKBL.BIN", backup::FILE_LEN)]))), Err(Fault::Damaged));
    let unit = backup_written();
    let first = 6 * SECTOR; // boot sector, FAT, four of root directory
    for at in [0, 7, 8, 12, 16, 19, 20, 20 + 51_200, backup::FILE_LEN as usize - 1] {
        unit.0.borrow_mut().drive[first + at] ^= 1;
        assert_eq!(open(&unit), Err(Fault::Damaged), "byte {at:#x}");
        unit.0.borrow_mut().drive[first + at] ^= 1;
    }
    open(&unit).unwrap();
}

#[test]
fn backup_of_an_unknown_bootloader_is_refused() {
    let unit = Unit::new(drive(&[]));
    unit.0.borrow_mut().flash[0x100] ^= 1;
    assert_eq!(backup::write(&mut unit.chip(), &mut unit.disk(), &mut [0; SECTOR]), Err(Fault::UnknownBootloader));
}

#[test]
fn power_cut_while_the_backup_is_written_leaves_none_or_a_whole_one() {
    let whole = backup_written();
    let ops = whole.0.borrow().ops.len();
    assert_eq!(ops, 2 + 14, "FAT, directory, 14 clusters");
    for at in 0..ops {
        for torn in [Torn::Before, Torn::Half, Torn::After] {
            let unit = Unit::new(drive(&[]));
            unit.0.borrow_mut().cut = Some((at, torn));
            assert!(backup::write(&mut unit.chip(), &mut unit.disk(), &mut [0; SECTOR]).is_err());
            unit.power_on();
            if open(&unit).is_ok() {
                assert_eq!(at, ops - 1, "{torn:?}");
            }
        }
    }
}
