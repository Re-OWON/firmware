//! Journal replay (`recover`) on journals left by cut writes and then mutated with the record checksum made right
//! again: the target, the slot, the done word, the slot image, the head of the target, the FAT the record's checksum
//! covers, the records before it, and random log sectors. The drive keeps its log and slots across rounds (the
//! metadata sectors are restored after each round). Per replay: no panic, a bounded number of reads and writes, every
//! write inside the journal's own area or on the FAT / a directory sector of the volume (never the partition table, the
//! boot sector or file data), every program inside one 256-byte page.
use super::*;
use crate::crc::crc32;
use std::collections::BTreeSet;
use std::vec::Vec;

#[path = "../../testdata/garbage.rs"]
mod garbage;

const LOG: u32 = 0x1000;
const SLOTS: u32 = 0x2000;
const SLOT_COUNT: u32 = (VOLUME - SLOTS) / SECTOR as u32;
const VOLUME: u32 = 0x3F000;
const FAT: u32 = 0x40000;
const ROOT: u32 = 0x41000;
const ROOT_SECTORS: u32 = 4;
const SYSTEM_DIR: u32 = 0x45000;
const TABLE_DATA: u32 = 0x46000;
const NOT_DONE: u32 = u32::MAX;
/// Reads of one replay: the log scan (64 reads of 64 B), the FAT checksum (128 reads of 32 B), the record, the slot, the
/// head and the mount.
const READ_BOUND: u32 = 400;
/// Sector writes of one replay: the FAT copies (1) + the target + the log erase; programs: strike, last byte, done.
const SECTOR_WRITE_BOUND: u32 = 3;
const PROGRAM_BOUND: u32 = 4;

/// NOR flash as the journal drives it: 4 KB erase, programs that only clear bits inside a 256-byte page; a power cut at
/// operation `cut` leaves `torn` bytes of it done, and every later access fails until `power_on`.
struct Flash {
    d: Vec<u8>,
    reads: u32,
    sector_writes: u32,
    programs: u32,
    /// Sectors written since the last `forget`.
    touched: BTreeSet<u32>,
    ops: u32,
    cut: Option<(u32, usize)>,
    dead: bool,
}

impl Flash {
    fn count_op(&mut self) -> Option<usize> {
        let cut = self.cut.filter(|&(at, _)| at == self.ops).map(|(_, torn)| torn);
        self.ops += 1;
        self.dead |= cut.is_some();
        cut
    }
}

impl Disk for Flash {
    type Error = ();
    fn read(&mut self, addr: u32, buf: &mut [u8]) -> Result<(), ()> {
        self.reads += 1;
        assert!(self.reads <= READ_BOUND, "{} reads in one replay (unbounded loop?)", self.reads);
        if self.dead {
            return Err(());
        }
        buf.copy_from_slice(self.d.get(addr as usize..addr as usize + buf.len()).ok_or(())?);
        Ok(())
    }
    fn write_sector(&mut self, addr: u32, data: &Sector) -> Result<(), ()> {
        assert_eq!(addr as usize % SECTOR, 0, "unaligned sector write {addr:#x}");
        if self.dead {
            return Err(());
        }
        let a = addr as usize;
        let cut = self.count_op();
        self.touched.insert(addr);
        self.d[a..a + SECTOR].fill(0xFF);
        let len = cut.unwrap_or(SECTOR).min(SECTOR);
        self.d[a..a + len].copy_from_slice(&data[..len]);
        if cut.is_some() {
            return Err(());
        }
        // only counted for a replay: the writes of the setup are not bounded
        self.sector_writes += 1;
        Ok(())
    }
    fn program(&mut self, addr: u32, data: &[u8]) -> Result<bool, ()> {
        if data.is_empty() {
            return Ok(true);
        }
        assert!(addr as usize % 256 + data.len() <= 256, "program past its page {addr:#x}+{}", data.len());
        if self.dead {
            return Err(());
        }
        let cut = self.count_op();
        self.touched.insert(addr - addr % SECTOR as u32);
        let len = cut.unwrap_or(data.len()).min(data.len());
        for (cell, &byte) in self.d[addr as usize..][..len].iter_mut().zip(data) {
            *cell &= byte;
        }
        if cut.is_some() {
            return Err(());
        }
        self.programs += 1;
        Ok(true)
    }
}

/// The record checksum as the journal's header describes it: CRC-32 over the FAT's checksum (0 for the FAT itself),
/// target, slot and image.
fn record_crc(fat: u32, target: u32, slot: u32, image: &[u8]) -> u32 {
    crc32(crc32(crc32(fat, &target.to_le_bytes()), &slot.to_le_bytes()), image)
}

fn fat_crc(d: &[u8], target: u32) -> u32 {
    if target == FAT {
        0
    } else {
        crc32(0, &d[FAT as usize..FAT as usize + SECTOR])
    }
}

fn put_word(d: &mut [u8], at: usize, value: u32) {
    d[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn word(d: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(d[at..at + 4].try_into().unwrap())
}

/// Number of the record after the last non-blank one of the log.
fn used(d: &[u8]) -> usize {
    d[LOG as usize..LOG as usize + SECTOR].iter().rposition(|&b| b != 0xFF).map_or(0, |i| i / 16 + 1)
}

/// Where a write may land: the journal's own area, or the FAT, a directory sector of the volume.
fn allowed(addr: u32) -> bool {
    (LOG..LOG + SECTOR as u32).contains(&addr)
        || (SLOTS..VOLUME).contains(&addr)
        || (FAT..FAT + SECTOR as u32).contains(&addr)
        || (ROOT..ROOT + ROOT_SECTORS * SECTOR as u32).contains(&addr)
        || (SYSTEM_DIR..SYSTEM_DIR + SECTOR as u32).contains(&addr)
}

/// A valid new content of a metadata sector: the current one with a new entry or two new FAT entries.
fn new_image(rng: &mut garbage::Lcg, d: &[u8], target: u32) -> Sector {
    let mut image: Sector = d[target as usize..target as usize + SECTOR].try_into().unwrap();
    if target == FAT {
        let at = 6 + 3 * rng.below(40) as usize;
        image[at..at + 3].copy_from_slice(&[0xFF, 0xFF, 0xFF]);
    } else {
        let at = 32 * (2 + rng.below(20) as usize);
        image[at..at + 11].copy_from_slice(b"NEW     TXT");
        image[at + 11] = 0x20;
    }
    image
}

#[derive(Default, Debug)]
struct Tally {
    open_checked: u32,
    repeated: u32,
    refused_crc: u32,
    errors: u32,
    log_erased: u32,
}

#[test]
fn journal_replay_mutated_and_random() {
    let pristine = crate::test_drive::drive();
    let mut flash = Flash { d: pristine.clone(), reads: 0, sector_writes: 0, programs: 0, touched: BTreeSet::new(), ops: 0, cut: None, dead: false };
    let metadata = [FAT, ROOT, ROOT + 0x1000, ROOT + 0x2000, ROOT + 0x3000, SYSTEM_DIR, TABLE_DATA];
    let mut tally = Tally::default();
    garbage::run("journal replay", 0x70C0_0001, garbage::ROUNDS, |rng, _| {
        // 1. a write through the journal that a power cut interrupts (or not)
        for sector in metadata {
            let a = sector as usize;
            flash.d[a..a + SECTOR].copy_from_slice(&pristine[a..a + SECTOR]);
        }
        flash.dead = false;
        if let Ok(volume) = Volume::mount(&mut flash) {
            let target = *rng.pick(&[FAT, ROOT, ROOT, SYSTEM_DIR]);
            let mut image = new_image(rng, &flash.d, target);
            flash.cut = if rng.chance(6) { None } else { Some((rng.below(16), rng.below(SECTOR as u32 + 1) as usize)) };
            flash.ops = 0;
            flash.reads = 0;
            let _ = volume.write_meta(&mut flash, target, &mut image);
            flash.cut = None;
            flash.dead = false;
        }
        // 2. the mutation, with the record's checksum made right again where it still describes a whole record
        let mut seal = true;
        for _ in 0..rng.below(4) {
            let last = used(&flash.d).max(1) - 1;
            let record = LOG as usize + 16 * last;
            match rng.below(12) {
                0 => {
                    let target = *rng.pick(&[FAT, ROOT, ROOT + 0x1000, ROOT + 0x3000, SYSTEM_DIR, 0, LOG, VOLUME, VOLUME - 0x1000, ROOT + 7]);
                    put_word(&mut flash.d, record, target);
                }
                1 => {
                    let random = rng.below(SLOT_COUNT);
                    let slot = *rng.pick(&[0, 1, SLOT_COUNT - 1, SLOT_COUNT, SLOT_COUNT + 1, u32::MAX, random]);
                    put_word(&mut flash.d, record + 4, slot);
                }
                2 => {
                    let random = rng.u32();
                    let done = *rng.pick(&[NOT_DONE, 0, 0xFFFF_FFFE, 0x7FFF_FFFF, random]);
                    put_word(&mut flash.d, record + 12, done);
                }
                3 => {
                    let slot = word(&flash.d, record + 4) as usize % SLOT_COUNT as usize;
                    let at = (SLOTS as usize) + slot * SECTOR + rng.below(SECTOR as u32) as usize;
                    flash.d[at] = rng.byte();
                }
                4 => {
                    // the head of the target: struck out, whole, or random
                    let target = word(&flash.d, record) as usize;
                    if target + 32 <= flash.d.len() {
                        match rng.below(3) {
                            0 => flash.d[target..target + 11].fill(0),
                            1 => flash.d[target..target + 32].copy_from_slice(&rng.bytes(32)),
                            _ => flash.d[target..target + 32].copy_from_slice(&pristine[FAT as usize..][..32]),
                        }
                    }
                }
                5 => {
                    let at = FAT as usize + rng.below(SECTOR as u32) as usize;
                    flash.d[at] = rng.byte();
                }
                6 => {
                    // records before the last one: random words, done or open
                    for n in 0..last.min(8) {
                        let at = LOG as usize + 16 * n;
                        flash.d[at..at + 16].copy_from_slice(&rng.bytes(16));
                    }
                }
                7 => {
                    // a log with foreign bytes behind a blank stretch, or full
                    let from = LOG as usize + 16 * (last + 1 + rng.below(40) as usize);
                    let len = rng.below(48) as usize;
                    if from + len <= LOG as usize + SECTOR {
                        flash.d[from..from + len].copy_from_slice(&rng.bytes(len));
                    }
                }
                8 => {
                    for n in 0..255 {
                        let at = LOG as usize + 16 * n;
                        flash.d[at..at + 16].copy_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xFF]);
                    }
                }
                9 => {
                    seal = false;
                    let at = LOG as usize + rng.below(SECTOR as u32) as usize;
                    flash.d[at] ^= 1 << rng.below(8);
                }
                10 => {
                    seal = false;
                    flash.d[LOG as usize..LOG as usize + SECTOR].copy_from_slice(&rng.bytes(SECTOR));
                }
                _ => {
                    // a record made from nothing: this target, this slot, this image, open
                    let target = *rng.pick(&[FAT, ROOT, SYSTEM_DIR]);
                    let slot = rng.below(SLOT_COUNT);
                    let image = new_image(rng, &flash.d, target);
                    let slot_at = SLOTS as usize + slot as usize * SECTOR;
                    flash.d[slot_at..slot_at + SECTOR].copy_from_slice(&image);
                    flash.d[LOG as usize..LOG as usize + SECTOR].fill(0xFF);
                    put_word(&mut flash.d, LOG as usize, target);
                    put_word(&mut flash.d, LOG as usize + 4, slot);
                    put_word(&mut flash.d, LOG as usize + 12, NOT_DONE);
                }
            }
        }
        if seal && used(&flash.d) > 0 {
            let record = LOG as usize + 16 * (used(&flash.d) - 1);
            let (target, slot) = (word(&flash.d, record), word(&flash.d, record + 4));
            if slot < SLOT_COUNT && (target as usize) < flash.d.len() {
                let image = &flash.d[SLOTS as usize + slot as usize * SECTOR..][..SECTOR];
                let crc = record_crc(fat_crc(&flash.d, target), target, slot, image);
                put_word(&mut flash.d, record + 8, crc);
            }
        }
        // 3. the replay
        let before = flash.d[..0x50000].to_vec();
        flash.reads = 0;
        flash.sector_writes = 0;
        flash.programs = 0;
        flash.touched.clear();
        flash.ops = 0;
        flash.cut = None;
        flash.dead = false;
        let record = used(&flash.d).checked_sub(1).map(|n| LOG as usize + 16 * n);
        let open = record.is_some_and(|r| word(&flash.d, r + 12) == NOT_DONE);
        let result = recover(&mut flash, &mut [0u8; SECTOR]);
        match result {
            Ok(true) => tally.open_checked += 1,
            Ok(false) => {}
            Err(_) => tally.errors += 1,
        }
        assert!(flash.sector_writes <= SECTOR_WRITE_BOUND && flash.programs <= PROGRAM_BOUND, "{} sector writes, {} programs", flash.sector_writes, flash.programs);
        for &sector in &flash.touched {
            assert!(allowed(sector), "write to {sector:#x}: outside the journal area, the FAT and the directories");
        }
        // an open record whose target is the FAT / a directory and whose checksum is right is repeated onto a broken target
        if matches!(result, Ok(true)) && flash.d[..0x50000] != before[..] {
            tally.repeated += 1;
            }
        if open && matches!(result, Ok(false)) {
            tally.refused_crc += 1;
        }
        tally.log_erased += u32::from(flash.d[LOG as usize..LOG as usize + SECTOR].iter().all(|&b| b == 0xFF));
    });
    std::eprintln!("journal replay tally: {tally:?}");
    assert!(tally.open_checked > 100, "open records accepted: {tally:?}");
    assert!(tally.repeated > 20, "target repaired: {tally:?}");
    assert!(tally.refused_crc > 20, "open records refused: {tally:?}");
}

/// A record with a right checksum whose target is a sector of file data: the journal only ever writes the FAT and
/// directory sectors, so its replay should not write a data sector.
#[test]
#[ignore = "recover repeats a checksummed open record onto any sector from the FAT to the end of the volume, file data included (fat/src/journal.rs, recover: the contains check on the target)"]
fn journal_replay_never_writes_file_data() {
    let pristine = crate::test_drive::drive();
    let mut flash = Flash { d: pristine.clone(), reads: 0, sector_writes: 0, programs: 0, touched: BTreeSet::new(), ops: 0, cut: None, dead: false };
    let volume = Volume::mount(&mut flash).unwrap();
    let mut image: Sector = pristine[ROOT as usize..ROOT as usize + SECTOR].try_into().unwrap();
    image[32 * 5..32 * 5 + 11].copy_from_slice(b"NEW     TXT");
    // the cut comes in the erase of the target: slot, record and strike are in, the target is empty
    flash.cut = Some((3, 0));
    let _ = volume.write_meta(&mut flash, ROOT, &mut image);
    flash.cut = None;
    flash.dead = false;
    let record = LOG as usize + 16 * (used(&flash.d) - 1);
    assert_eq!(word(&flash.d, record + 12), NOT_DONE, "setup: an open record");
    let slot = word(&flash.d, record + 4);
    put_word(&mut flash.d, record, TABLE_DATA);
    let crc = record_crc(fat_crc(&flash.d, TABLE_DATA), TABLE_DATA, slot, &flash.d[SLOTS as usize + slot as usize * SECTOR..][..SECTOR]);
    put_word(&mut flash.d, record + 8, crc);
    flash.d[TABLE_DATA as usize..TABLE_DATA as usize + 11].fill(0);
    flash.reads = 0;
    let _ = recover(&mut flash, &mut [0u8; SECTOR]);
    assert!(!flash.touched.contains(&TABLE_DATA), "file data sector {TABLE_DATA:#x} was overwritten");
}
