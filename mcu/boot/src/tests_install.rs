//! Host tests of the installer on one model of the unit: internal flash and user drive share an operation counter, so the
//! power can fail before, inside and after every flash and drive operation.

use crate::install::{Payload, Stopped, install};
use crate::layout::*;
use crate::original_backup::{self as backup, Fault};
use crate::vendor_package::{self, host_brought_package};
use crate::{Chip, FlashFault, ReadFault, ReadOnly, Source, swap};
use fat::{Disk, SECTOR, Sector, Volume};
use std::{cell::RefCell, rc::Rc, sync::LazyLock, vec, vec::Vec};

/// The first two words of the installer.
const PROGRAM: [u32; 2] = [0x2000_FF00, ORIGINAL_APP_BASE + 0x201];
pub(crate) const STATUS: usize = (STATUS_PAGE - FLASH_BASE) as usize;

/// How far the operation gets in which the power fails.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Torn {
    Before,
    Half,
    After,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Op {
    Erase(u32),
    Program(u32),
    Sector(u32),
}

#[derive(Clone)]
pub(crate) struct State {
    pub(crate) flash: Vec<u8>,
    pub(crate) drive: Vec<u8>,
    pub(crate) ops: Vec<Op>,
    pub(crate) cut: Option<(usize, Torn)>,
    dead: bool,
    /// The pages the program under test may write.
    pub(crate) writable: fn(u32) -> bool,
    /// Every program of this address stores a wrong word.
    bad_cell: Option<u32>,
    /// Erase and program below this address report a fault and do nothing (a write-protected range).
    protected_below: u32,
    /// The drive takes no more than this many sector writes.
    drive_writes_left: usize,
    crc: u32,
}

/// One scope. `chip()` and `disk()` are handles onto the same state.
pub(crate) struct Unit(pub(crate) Rc<RefCell<State>>);
pub(crate) struct Flash(Rc<RefCell<State>>);
pub(crate) struct Drive(Rc<RefCell<State>>);

impl Unit {
    fn new(drive: Vec<u8>) -> Unit {
        let mut flash = vec![0xFF; 0x80000];
        flash[..backup::CODE as usize].copy_from_slice(&KNOWN_BOOTLOADER);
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
            writable: installer_writable,
            bad_cell: None,
            protected_below: 0,
            drive_writes_left: usize::MAX,
            crc: 0,
        })))
    }
    pub(crate) fn chip(&self) -> Flash {
        Flash(self.0.clone())
    }
    pub(crate) fn disk(&self) -> Drive {
        Drive(self.0.clone())
    }
    /// The power is back: nothing fails any more, the operation log starts again.
    pub(crate) fn power_on(&self) {
        let mut state = self.0.borrow_mut();
        (state.cut, state.dead) = (None, false);
        state.ops.clear();
    }
    /// The bytes of a file in the root.
    pub(crate) fn file(&self, name: &str) -> Option<Vec<u8>> {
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

/// Polynomial 0x04C11DB7, highest bit first, eight bits per step.
const CRC_UNIT: [u32; 256] = {
    let mut table = [0; 256];
    let mut index = 0;
    while index < 256 {
        let (mut crc, mut bit) = ((index as u32) << 24, 0);
        while bit < 8 {
            crc = (crc << 1) ^ if crc >> 31 == 1 { 0x04C1_1DB7 } else { 0 };
            bit += 1;
        }
        table[index] = crc;
        index += 1;
    }
    table
};

impl Chip for Flash {
    fn word(&self, address: u32) -> u32 {
        assert!(readable(address), "read of {address:#x}");
        crate::u32_at(&self.0.borrow().flash, (address - FLASH_BASE) as usize)
    }
    fn erase(&mut self, page: u32) -> Result<(), FlashFault> {
        assert!(page.is_multiple_of(PAGE) && (self.0.borrow().writable)(page), "{page:#x}");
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
        assert!((self.0.borrow().writable)(address), "{address:#x}");
        if self.word(address) != u32::MAX {
            return Err(FlashFault); // only erased words program
        }
        let mut state = self.0.borrow_mut();
        if address < state.protected_below {
            return Err(FlashFault);
        }
        let torn = state.step(Op::Program(address)).map_err(|()| FlashFault)?;
        let word = if state.bad_cell == Some(address) { word ^ 1 } else { word };
        let count = match torn {
            Some(Torn::Before) => 0,
            Some(Torn::Half) => 2,
            _ => 4,
        };
        state.flash[(address - FLASH_BASE) as usize..][..count]
            .copy_from_slice(&word.to_le_bytes()[..count]);
        if torn.is_some() { Err(FlashFault) } else { Ok(()) }
    }
    fn crc_reset(&mut self) {
        self.0.borrow_mut().crc = u32::MAX;
    }
    fn crc_word(&mut self, word: u32) {
        let mut state = self.0.borrow_mut();
        state.crc =
            (0..4).fold(state.crc ^ word, |crc, _| (crc << 8) ^ CRC_UNIT[(crc >> 24) as usize]);
    }
    fn crc_state(&self) -> u32 {
        self.0.borrow().crc
    }
    fn crc_flash(&mut self, address: u32, words: u32) {
        for index in 0..words {
            self.crc_word(self.word(address + index * 4).reverse_bits());
        }
    }
    fn kick(&mut self) {}
}

impl Source for Drive {
    fn read(&mut self, address: u32, buf: &mut [u8]) -> Result<(), ReadFault> {
        Disk::read(self, address, buf).map_err(|()| ReadFault)
    }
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
pub(crate) fn crc_register(bytes: &[u8]) -> u32 {
    bytes.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(
            crc ^ u32::from(byte),
            |c, _| if c & 1 == 1 { c >> 1 ^ 0xEDB8_8320 } else { c >> 1 },
        )
    })
}

/// Made-up bytes with the CRC of the known bootloader: the last word is solved for it.
pub(crate) static KNOWN_BOOTLOADER: LazyLock<Vec<u8>> = LazyLock::new(|| {
    let mut code: Vec<u8> =
        (0..backup::CODE as usize - 4).map(|i| (i * 13 + i / 251) as u8).collect();
    code[4..8].copy_from_slice(&0x0800_0145u32.to_le_bytes()); // its reset vector
    let mut register = !0xD859_BAE6u32;
    for _ in 0..32 {
        register =
            if register >> 31 == 1 { (register ^ 0xEDB8_8320) << 1 | 1 } else { register << 1 };
    }
    let last = register ^ crc_register(&code);
    code.extend(last.to_le_bytes());
    code
});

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

/// Our bootloader: ten pages and a bit, the vectors of a real one.
pub(crate) static PAYLOAD: LazyLock<Vec<u8>> = LazyLock::new(|| {
    let mut image: Vec<u8> = (0..21_612).map(|i| (i * 5 + i / 256) as u8 ^ 0x33).collect();
    image[..4].copy_from_slice(&0x2000_FF00u32.to_le_bytes());
    image[4..8].copy_from_slice(&0x0800_0201u32.to_le_bytes());
    image
});
static PAYLOAD_CRC: LazyLock<u32> = LazyLock::new(|| !crc_register(&PAYLOAD));

fn run(unit: &Unit) -> Result<(), Stopped> {
    let payload = Payload { image: &PAYLOAD, crc: *PAYLOAD_CRC };
    install(&mut unit.chip(), &mut unit.disk(), payload, PROGRAM, &mut [0; SECTOR])
}

/// What a reset starts, from the vectors in page 0.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Starts {
    /// The original bootloader, and it starts the installer: its flag is clear.
    Original,
    Installer,
    Ours,
    Nothing,
}

fn starts(unit: &Unit) -> Starts {
    let flash = &unit.0.borrow().flash;
    if flash[..backup::CODE as usize] == **KNOWN_BOOTLOADER {
        Starts::Original
    } else if [crate::u32_at(flash, 0), crate::u32_at(flash, 4)] == PROGRAM {
        Starts::Installer
    } else if flash[..PAYLOAD.len()] == **PAYLOAD {
        Starts::Ours
    } else {
        Starts::Nothing
    }
}

/// Our bootloader in place, and nothing else of the flash changed.
fn assert_installed(unit: &Unit, before: &Unit) {
    let (flash, old) = (&unit.0.borrow().flash, &before.0.borrow().flash);
    let image = &**PAYLOAD;
    let end = (APP_BASE - FLASH_BASE) as usize;
    assert_eq!(flash[..image.len()], *image);
    assert!(flash[image.len()..end].iter().all(|&byte| byte == 0xFF));
    assert!(flash[end..] == old[end..], "flash above the bootloader changed");
}

fn below_app_untouched(unit: &Unit) -> bool {
    let ops = unit.0.borrow().ops.clone();
    !ops.iter().any(|op| matches!(op, Op::Erase(at) | Op::Program(at) if *at < ORIGINAL_APP_BASE))
}

/// A vendor file: head as the packer's `vendor_package` writes it (toolchain/package), `len` bytes
/// of app.
pub(crate) fn vendor_file(len: u32, seed: u8) -> Vec<u8> {
    let mut plain = vec![0; 0xC8 + len as usize];
    plain[0x14..0x1F].copy_from_slice(b"UpgradePack");
    for (at, value) in [(0x60, 1), (0x64, 0xC8), (0x68, len)] {
        plain[at..at + 4].copy_from_slice(&u32::to_le_bytes(value));
    }
    for (index, byte) in plain[0xC8..].iter_mut().enumerate() {
        *byte = index as u8 ^ seed;
    }
    seal(plain)
}

/// The CRC made right, then the key bytes added.
fn seal(mut plain: Vec<u8>) -> Vec<u8> {
    let crc = !crc_register(&plain[4..]);
    plain[..4].copy_from_slice(&crc.to_le_bytes());
    let key = [0x94, 0x94, 0x90, 0xA1, 0x91, 0x89, 0x91, 0x92u8];
    plain.iter().zip(key.iter().cycle()).map(|(byte, key)| byte.wrapping_add(*key)).collect()
}

/// The host copies a file onto the drive.
pub(crate) fn copy(unit: &Unit, name: &str, bytes: &[u8]) {
    let mut disk = fat::test_support::MemDisk::new(unit.0.borrow().drive.clone());
    let volume = Volume::mount(&mut disk).unwrap();
    let _ = fat::test_support::remove_path(&volume, &mut disk, &mut [0; SECTOR], name);
    let file =
        volume.create_len(&mut disk, &mut [0; SECTOR], "", name, bytes.len() as u32).unwrap();
    let at = volume.data as usize + (file.cluster as usize - 2) * SECTOR;
    disk.d[at..at + bytes.len()].copy_from_slice(bytes);
    unit.0.borrow_mut().drive = disk.d;
}

pub(crate) fn backup_written() -> Unit {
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
        file.read(&mut unit.disk(), at, &mut page, &mut fat::Cursor::default()).unwrap();
        let from = if at < backup::BOOTLOADER { at as usize } else { STATUS };
        assert_eq!(page[..], unit.0.borrow().flash[from..][..PAGE as usize], "{at:#x}");
    }
}

#[test]
fn damaged_or_foreign_backup_is_refused() {
    assert_eq!(open(&Unit::new(vec![0; 131 * SECTOR])), Err(Fault::NoVolume));
    assert_eq!(open(&Unit::new(drive(&[]))), Err(Fault::Missing));
    assert_eq!(
        open(&Unit::new(drive(&[("STOCKBL.BIN", backup::FILE_LEN - 1)]))),
        Err(Fault::Damaged)
    );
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
    assert_eq!(
        backup::write(&mut unit.chip(), &mut unit.disk(), &mut [0; SECTOR]),
        Err(Fault::UnknownBootloader)
    );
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

#[test]
fn install_saves_the_original_bootloader_and_puts_ours_in_place() {
    let (unit, before) = (Unit::new(drive(&[])), Unit::new(drive(&[])));
    assert_eq!(run(&unit), Ok(()));
    assert_installed(&unit, &before);
    let file = unit.file("STOCKBL.BIN").unwrap();
    assert_eq!(file[20..20 + 51_200], before.0.borrow().flash[..51_200]);
    assert_eq!(file[20 + 51_200..], before.0.borrow().flash[STATUS..][..PAGE as usize]);
    // no flash operation before the backup is whole, and page 0 twice: interim first, final last
    let ops = unit.0.borrow().ops.clone();
    let last_file_op = ops.iter().rposition(|op| matches!(op, Op::Sector(_))).unwrap();
    let flash_ops = &ops[last_file_op + 1..];
    assert!(ops[..last_file_op].iter().all(|op| matches!(op, Op::Sector(_))));
    assert_eq!(
        flash_ops[..3],
        [Op::Erase(FLASH_BASE), Op::Program(FLASH_BASE), Op::Program(FLASH_BASE + 4)]
    );
    assert_eq!(
        flash_ops[flash_ops.len() - 2..],
        [Op::Program(FLASH_BASE), Op::Program(FLASH_BASE + 4)]
    );
    let erased: Vec<u32> = flash_ops
        .iter()
        .filter_map(|op| if let Op::Erase(at) = op { Some((at - FLASH_BASE) / PAGE) } else { None })
        .collect();
    assert_eq!(erased, [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 0]);
}

/// The two open windows, as positions in the operation log of an undisturbed run: an erase of page 0 has begun, its
/// reset vector is not whole.
pub(crate) fn in_window(ops: &[Op], at: usize, torn: Torn) -> bool {
    let begun = |erase: usize| at > erase || (at == erase && torn != Torn::Before);
    let whole = |vector: usize| at > vector || (at == vector && torn == Torn::After);
    let find =
        |wanted: Op| ops.iter().enumerate().filter(move |(_, op)| **op == wanted).map(|(at, _)| at);
    find(Op::Erase(FLASH_BASE))
        .zip(find(Op::Program(FLASH_BASE + 4)))
        .any(|(erase, vector)| begun(erase) && !whole(vector))
}

#[test]
fn power_cut_anywhere_converges_outside_the_two_page_0_windows() {
    let before = Unit::new(drive(&[]));
    let whole = Unit::new(drive(&[]));
    run(&whole).unwrap();
    let ops = whole.0.borrow().ops.clone();
    let backup = whole.file("STOCKBL.BIN").unwrap();
    let mut dead = 0;
    for at in 0..ops.len() {
        // before an operation = after the one before it
        for torn in [Torn::Before, Torn::Half, Torn::After].into_iter().skip(usize::from(at > 0)) {
            let unit = Unit::new(drive(&[]));
            unit.0.borrow_mut().cut = Some((at, torn));
            assert!(run(&unit).is_err() || (at, torn) == (ops.len() - 1, Torn::After));
            unit.power_on();
            let starts = starts(&unit);
            let window = in_window(&ops, at, torn);
            assert_eq!(
                starts == Starts::Nothing,
                window,
                "operation {at} {:?} {torn:?}: {starts:?}",
                ops[at]
            );
            match starts {
                Starts::Nothing => dead += 1,
                Starts::Ours => assert_installed(&unit, &before),
                Starts::Original | Starts::Installer => {
                    assert_eq!(run(&unit), Ok(()), "operation {at} {torn:?}");
                    assert_installed(&unit, &before);
                    assert!(unit.file("STOCKBL.BIN").unwrap() == backup, "operation {at} {torn:?}");
                }
            }
        }
    }
    // interim: erase and two words; final: erase and every word that is not blank; each but the cut after the last word
    let words = PAYLOAD[..PAGE as usize].chunks(4).filter(|word| **word != [0xFF; 4]).count();
    assert_eq!(dead, 2 * (1 + 2) - 1 + 2 * (1 + words) - 1);
}

#[test]
fn second_power_cut_during_the_repeat_converges_too() {
    let before = Unit::new(drive(&[]));
    let whole = Unit::new(drive(&[]));
    run(&whole).unwrap();
    let count = whole.0.borrow().ops.len();
    for first in (0..count).step_by(97) {
        for second in (0..count).step_by(89) {
            let unit = Unit::new(drive(&[]));
            for cut in [first, second] {
                unit.0.borrow_mut().cut = Some((cut, Torn::Half));
                let _ = run(&unit);
                unit.power_on();
                if matches!(starts(&unit), Starts::Nothing | Starts::Ours) {
                    break;
                }
            }
            if matches!(starts(&unit), Starts::Original | Starts::Installer) {
                assert_eq!(run(&unit), Ok(()), "{first} {second}");
                assert_installed(&unit, &before);
            }
        }
    }
}

#[test]
fn whole_backup_of_this_flash_is_kept() {
    let unit = backup_written();
    unit.power_on();
    let kept = unit.file("STOCKBL.BIN").unwrap();
    assert_eq!(run(&unit), Ok(()));
    assert!(unit.file("STOCKBL.BIN").unwrap() == kept);
    assert!(!unit.0.borrow().ops.iter().any(|op| matches!(op, Op::Sector(_))));
}

#[test]
fn kept_backup_of_another_unit_is_written_again_while_the_original_bootloader_is_in_the_flash() {
    // a status page byte, a gap byte (erased flash between the code and the original app)
    for at in [STATUS + 0x40, backup::CODE as usize + 0x100] {
        let unit = backup_written();
        unit.power_on();
        unit.0.borrow_mut().flash[at] ^= 1;
        let stale = unit.file("STOCKBL.BIN").unwrap();
        let wanted = file_of_flash(&unit);
        assert!(wanted != stale);
        assert_eq!(run(&unit), Ok(()));
        assert!(unit.file("STOCKBL.BIN").unwrap() == wanted, "at {at:#x}");
    }
}

#[test]
fn backup_of_the_original_stays_byte_for_byte_when_our_bootloader_is_in_the_flash() {
    let unit = backup_written();
    unit.power_on();
    let kept = unit.file("STOCKBL.BIN").unwrap();
    assert_eq!(run(&unit), Ok(()));
    // install run again: our bootloader is there, the file is the only copy of the original
    unit.power_on();
    assert_eq!(starts(&unit), Starts::Ours);
    assert_eq!(run(&unit), Err(Stopped::UnknownBootloader));
    assert!(unit.file("STOCKBL.BIN").unwrap() == kept);
    assert!(!unit.0.borrow().ops.iter().any(|op| matches!(op, Op::Sector(_))));
    // a cut in the middle of an install: the installer's interim page 0 is there, other pages are already ours
    let unit = backup_written();
    unit.power_on();
    unit.0.borrow_mut().cut = Some((40, Torn::Before));
    assert_eq!(run(&unit), Err(Stopped::Flash));
    unit.power_on();
    assert_eq!(starts(&unit), Starts::Installer);
    unit.0.borrow_mut().flash[STATUS + 0x40] ^= 1; // the flash no longer matches the file
    assert_eq!(run(&unit), Ok(()));
    assert!(unit.file("STOCKBL.BIN").unwrap() == kept);
}

#[test]
fn power_cut_while_the_kept_backup_is_rewritten_leaves_the_flash_and_the_next_run_makes_the_file_whole()
 {
    let probe = backup_written();
    probe.power_on();
    probe.0.borrow_mut().flash[STATUS + 0x40] ^= 1;
    assert_eq!(run(&probe), Ok(()));
    let ops = probe.0.borrow().ops.clone();
    let writes = ops.iter().take_while(|op| matches!(op, Op::Sector(_))).count();
    assert!(writes > 2, "the rewrite writes the FAT, the directory and the clusters");
    for at in 0..writes {
        for torn in [Torn::Before, Torn::Half, Torn::After] {
            let unit = backup_written();
            unit.power_on();
            unit.0.borrow_mut().flash[STATUS + 0x40] ^= 1;
            let flash = unit.0.borrow().flash.clone();
            let wanted = file_of_flash(&unit);
            unit.0.borrow_mut().cut = Some((at, torn));
            assert!(run(&unit).is_err());
            assert!(unit.0.borrow().flash == flash, "flash changed at {at} {torn:?}");
            unit.power_on();
            assert_eq!(starts(&unit), Starts::Original);
            assert_eq!(run(&unit), Ok(()), "at {at} {torn:?}");
            assert!(unit.file("STOCKBL.BIN").unwrap() == wanted, "at {at} {torn:?}");
        }
    }
}

/// The file the flash holds now would give: header, bootloader and gap, status page.
fn file_of_flash(unit: &Unit) -> Vec<u8> {
    let flash = &unit.0.borrow().flash;
    let mut content = flash[..backup::BOOTLOADER as usize].to_vec();
    content.extend_from_slice(&flash[STATUS..][..PAGE as usize]);
    let mut file = backup::MAGIC.to_vec();
    file.extend_from_slice(&backup::VERSION.to_le_bytes());
    file.extend_from_slice(&backup::CONTENT.to_le_bytes());
    file.extend_from_slice(&(!crc_register(&content)).to_le_bytes());
    file.extend_from_slice(&content);
    file
}

#[test]
fn backup_is_not_touched_once_the_replacement_has_begun() {
    let unit = backup_written();
    unit.power_on();
    unit.0.borrow_mut().cut = Some((40, Torn::Before)); // page 1
    assert_eq!(run(&unit), Err(Stopped::Flash));
    unit.power_on();
    assert_eq!(starts(&unit), Starts::Installer);
    let drive = unit.0.borrow().drive.clone();
    assert_eq!(run(&unit), Ok(()));
    assert!(unit.0.borrow().drive == drive);
}

#[test]
fn refusals_leave_the_original_bootloader_as_it_is() {
    let full = || drive(&[("REOWON.UPP", 112 * SECTOR as u32)]); // 13 of 125 clusters free, one less than needed
    let refused = |unit: Unit, why: Stopped| {
        let before = unit.0.borrow().flash.clone();
        assert_eq!(run(&unit), Err(why));
        assert!(below_app_untouched(&unit), "{why:?}");
        assert!(unit.0.borrow().flash == before, "{why:?}");
        assert!(swap::bootloader_starts(&unit.chip()), "{why:?}");
    };
    for byte in [0, 0x4000, backup::CODE as usize - 1] {
        let unit = Unit::new(drive(&[]));
        unit.0.borrow_mut().flash[byte] ^= 1;
        refused(unit, Stopped::UnknownBootloader);
    }
    refused(Unit::new(full()), Stopped::Backup(Fault::NoRoom));
    refused(Unit::new(vec![0; 131 * SECTOR]), Stopped::Backup(Fault::NoVolume));
    for writes in 0..16 {
        let unit = Unit::new(drive(&[]));
        unit.0.borrow_mut().drive_writes_left = writes;
        refused(unit, Stopped::Backup(Fault::Write));
    }
    // the whole backup of another bootloader is not overwritten
    let other = Unit::new(drive(&[]));
    other.0.borrow_mut().flash[0x100] ^= 1;
    let _ = backup::write(&mut other.chip(), &mut other.disk(), &mut [0; SECTOR]);
    let drive_with_other = other.0.borrow().drive.clone();
    refused(Unit::new(drive_with_other), Stopped::Backup(Fault::UnknownBootloader));
    // write protection shows at the first erase
    let unit = Unit::new(drive(&[]));
    unit.0.borrow_mut().protected_below = FLASH_BASE + 2 * PAGE;
    refused(unit, Stopped::Flash);
}

#[test]
fn damaged_payload_is_refused_before_anything_is_written() {
    let mut image = PAYLOAD.clone();
    let crc = !crc_register(&image);
    let unit = Unit::new(drive(&[]));
    let go = |image: &[u8], crc| {
        install(
            &mut unit.chip(),
            &mut unit.disk(),
            Payload { image, crc },
            PROGRAM,
            &mut [0; SECTOR],
        )
    };
    image[5_000] ^= 1;
    assert_eq!(go(&image, crc), Err(Stopped::Payload));
    let long = vec![0; (APP_BASE - FLASH_BASE) as usize + 4];
    assert_eq!(go(&long, !crc_register(&long)), Err(Stopped::Payload));
    assert!(unit.0.borrow().ops.is_empty());
}

#[test]
fn worn_cell_leaves_a_unit_that_starts_the_installer_again() {
    for (bad, installer) in
        [(FLASH_BASE + 3 * PAGE, true), (FLASH_BASE + 0x40, true), (FLASH_BASE, false)]
    {
        let unit = Unit::new(drive(&[]));
        unit.0.borrow_mut().bad_cell = Some(bad);
        assert_eq!(run(&unit), Err(Stopped::Flash));
        assert_eq!(starts(&unit) == Starts::Installer, installer, "{bad:#x}");
        assert!(!swap::bootloader_starts(&unit.chip()));
    }
}

fn look(unit: &Unit, seen: &mut Option<vendor_package::Package>) -> bool {
    host_brought_package(&mut unit.chip(), &mut ReadOnly(unit.disk()), seen, &mut [0; SECTOR])
}

fn vendor_file_check(unit: &Unit) -> Option<vendor_package::Package> {
    vendor_package::check(&mut unit.chip(), &mut ReadOnly(unit.disk()), &mut [0; SECTOR]).ok()
}

#[test]
fn vendor_file_the_host_brings_is_armed() {
    let unit = Unit::new(drive(&[]));
    unit.0.borrow_mut().flash[0x100] ^= 1; // the refusal: another bootloader
    let before = unit.0.borrow().flash.clone();
    let mut seen = vendor_file_check(&unit);
    assert!(!look(&unit, &mut seen), "no file");
    copy(&unit, "SCOPE.UPP", &vendor_file(90_001, 1));
    assert!(look(&unit, &mut seen));
    vendor_package::update(&mut unit.chip(), &mut ReadOnly(unit.disk()), &mut [0; SECTOR]).unwrap();
    let mut wanted = before;
    wanted[STATUS + 8] = 1;
    assert!(unit.0.borrow().flash == wanted, "the flag and nothing else");
    assert!(below_app_untouched(&unit));
}

#[test]
fn file_that_was_there_or_is_no_good_is_not_armed() {
    let unit = Unit::new(drive(&[]));
    copy(&unit, "SCOPE.UPP", &vendor_file(9_000, 1));
    let mut seen = vendor_file_check(&unit);
    assert!(seen.is_some() && !look(&unit, &mut seen), "there before");
    copy(&unit, "SCOPE.UPP", &vendor_file(9_000, 2));
    assert!(look(&unit, &mut seen), "replaced");

    let good = vendor_file(9_000, 3);
    let plain = |edit: &dyn Fn(&mut Vec<u8>)| {
        let key = [0x94, 0x94, 0x90, 0xA1, 0x91, 0x89, 0x91, 0x92u8];
        let mut plain: Vec<u8> = good
            .iter()
            .zip(key.iter().cycle())
            .map(|(byte, key)| byte.wrapping_sub(*key))
            .collect();
        edit(&mut plain);
        seal(plain)
    };
    let mut flipped = good.clone();
    flipped[5_000] ^= 1;
    let set = |at: usize, value: u32| {
        plain(&move |p: &mut Vec<u8>| p[at..at + 4].copy_from_slice(&value.to_le_bytes()))
    };
    let bad = [
        good[..good.len() - 1].to_vec(),
        good[..0x9F].to_vec(),
        flipped,
        set(0x14, 0),                                   // no title
        set(0x60, 0),                                   // no app section
        set(0x68, 0),                                   // empty app
        set(0x68, 9_001),                               // app past the end of the file
        set(0x64, u32::MAX),                            // offset overflows
        set(0x68, STATUS_PAGE - ORIGINAL_APP_BASE + 1), // app over the status page
        b"REOWONUP".repeat(100),
    ];
    for (index, bytes) in bad.iter().enumerate() {
        copy(&unit, "SCOPE.UPP", bytes);
        assert!(!look(&unit, &mut seen) && seen.is_none(), "case {index}");
    }
    assert!(unit.0.borrow().ops.is_empty());
}

#[test]
fn nothing_is_armed_without_a_bootloader_that_would_install_it() {
    let unit = Unit::new(drive(&[]));
    for reset in [PROGRAM[1], u32::MAX] {
        unit.0.borrow_mut().flash[4..8].copy_from_slice(&reset.to_le_bytes());
        copy(&unit, "SCOPE.UPP", &vendor_file(9_000, reset as u8));
        assert!(!look(&unit, &mut None), "{reset:#x}");
    }
}

#[test]
fn power_cut_while_arming_leaves_the_flag_clear_or_the_page_whole() {
    let armed = || {
        let unit = Unit::new(drive(&[]));
        copy(&unit, "SCOPE.UPP", &vendor_file(9_000, 1));
        unit
    };
    let arm = |unit: &Unit| {
        vendor_package::update(&mut unit.chip(), &mut ReadOnly(unit.disk()), &mut [0; SECTOR])
    };
    let whole = armed();
    arm(&whole).unwrap();
    let count = whole.0.borrow().ops.len();
    for at in 0..count {
        for torn in [Torn::Before, Torn::Half, Torn::After] {
            let unit = armed();
            unit.0.borrow_mut().cut = Some((at, torn));
            let _ = arm(&unit);
            unit.power_on();
            let flag = unit.chip().word(STATUS_PAGE + 8);
            assert!(
                flag != 1 || unit.0.borrow().flash == whole.0.borrow().flash,
                "operation {at} {torn:?}"
            );
            assert_eq!(starts(&unit), Starts::Original);
        }
    }
    arm(&whole).unwrap();
    assert_eq!(whole.0.borrow().ops.len(), count, "armed already: no write");
}
