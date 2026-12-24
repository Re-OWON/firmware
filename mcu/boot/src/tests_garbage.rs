//! Update package on mutated and random input: valid packages whose header fields, sizes and bytes are changed and
//! whose two checksums (file and app section) are then made right again, so the checks behind them run. The flash
//! model persists across rounds (the app of one round is the "old app" of the next). Per update: a refusal erased and
//! programmed nothing, every erase / program lies in `layout::writable`, the bytes outside it are unchanged, the
//! reads of one update stay below `READ_BUDGET`, and an accepted update leaves exactly the package's app in flash.
use crate::layout::*;
use crate::package::{check, Refused};
use crate::update::{boot, update, valid_app, Failure};
use crate::{u32_at, Chip, FlashFault, ReadOnly, Source};
use fat::test_support::MemDisk;
use fat::{Volume, SECTOR};
use std::{vec, vec::Vec};

#[path = "../../testdata/garbage.rs"]
mod garbage;

const FLASH: u32 = 0x0800_0000;
const KEY: [u8; 8] = [0x94, 0x94, 0x90, 0xA1, 0x91, 0x89, 0x91, 0x92];
/// Passes over the file in one update: header page, whole file, app section, write.
const PASSES: u32 = 4;
/// Clusters of the package file on the drive: room for the longest package (APP_MAX + header).
const CHAIN: u32 = (APP_MAX + 0xC8).div_ceil(SECTOR as u32);

/// Flash of the GD32F303 as the bootloader may use it (2 KB pages, a word programs only when erased) with the CRC
/// unit; every write is checked against `writable`, and a write can be made to fail.
struct Flash {
    mem: Vec<u8>,
    ops: u32,
    /// Operation number from which every erase / program fails.
    fail_from: Option<u32>,
    crc: u32,
}

impl Flash {
    fn new() -> Flash {
        let mut mem = vec![0xFF; 0x80000];
        mem[..(APP_BASE - FLASH) as usize].fill(0xB0);
        for (index, byte) in mem[(STATUS_PAGE - FLASH) as usize..].iter_mut().enumerate() {
            *byte = index as u8 ^ 0x5A;
        }
        // status word 2 = 0: not armed
        let flag = (STATUS_PAGE - FLASH) as usize + 8;
        mem[flag..flag + 4].copy_from_slice(&0u32.to_le_bytes());
        Flash { mem, ops: 0, fail_from: None, crc: 0 }
    }
    fn arm(&mut self, armed: bool) {
        let flag = (STATUS_PAGE - FLASH) as usize + 8;
        self.mem[flag..flag + 4].copy_from_slice(&u32::from(armed).to_le_bytes());
    }
    fn failing(&mut self) -> bool {
        self.ops += 1;
        self.fail_from.is_some_and(|from| self.ops > from)
    }
}

impl Chip for Flash {
    fn word(&self, address: u32) -> u32 {
        assert!(address % 4 == 0 && (FLASH..FLASH + 0x80000 - 3).contains(&address), "read of {address:#x}");
        u32_at(&self.mem, (address - FLASH) as usize)
    }
    fn erase(&mut self, page: u32) -> Result<(), FlashFault> {
        assert!(page % PAGE == 0 && writable(page), "erase of {page:#x} outside the writable area");
        if self.failing() {
            return Err(FlashFault);
        }
        let at = (page - FLASH) as usize;
        self.mem[at..at + PAGE as usize].fill(0xFF);
        Ok(())
    }
    fn program(&mut self, address: u32, word: u32) -> Result<(), FlashFault> {
        assert!(address % 4 == 0 && writable(address), "program of {address:#x} outside the writable area");
        if self.word(address) != u32::MAX || self.failing() {
            return Err(FlashFault);
        }
        let at = (address - FLASH) as usize;
        self.mem[at..at + 4].copy_from_slice(&word.to_le_bytes());
        Ok(())
    }
    fn crc_reset(&mut self) {
        self.crc = u32::MAX;
    }
    fn crc_word(&mut self, word: u32) {
        self.crc ^= word;
        for _ in 0..32 {
            self.crc = (self.crc << 1) ^ if self.crc >> 31 == 1 { 0x04C1_1DB7 } else { 0 };
        }
    }
    fn crc_state(&self) -> u32 {
        self.crc
    }
    fn crc_flash(&mut self, address: u32, words: u32) {
        for index in 0..words {
            let word = self.word(address + index * 4).reverse_bits();
            self.crc_word(word);
        }
    }
    fn kick(&mut self) {}
}

/// The package drive: reads are counted against `limit` and can fail from read number `fail_from` on.
struct Drive<'a> {
    disk: &'a mut MemDisk,
    reads: u32,
    limit: u32,
    fail_from: Option<u32>,
}

impl Source for Drive<'_> {
    fn read(&mut self, address: u32, buf: &mut [u8]) -> Result<(), ()> {
        self.reads += 1;
        assert!(self.reads <= self.limit, "{} reads in one update (unbounded loop?)", self.reads);
        if self.fail_from.is_some_and(|from| self.reads > from) {
            return Err(());
        }
        fat::Disk::read(self.disk, address, buf)
    }
}

/// CRC-32 (zlib form), bit by bit.
fn zlib(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |crc, &byte| (0..8).fold(crc ^ u32::from(byte), |c, _| if c & 1 == 1 { c >> 1 ^ 0xEDB8_8320 } else { c >> 1 }))
}

fn put(p: &mut [u8], at: usize, value: u32) {
    if let Some(field) = p.get_mut(at..at + 4) {
        field.copy_from_slice(&value.to_le_bytes());
    }
}

/// The container before the byte code, as the packer writes it; the checksums are right.
fn package(app: &[u8]) -> Vec<u8> {
    let mut p = vec![0u8; 0xC8];
    p[0x14..0x1F].copy_from_slice(b"UpgradePack");
    for (field, value) in [(0x24, 0xC8), (0x60, 1), (0x64, 0xC8), (0x68, app.len() as u32), (0x6C, zlib(app)), (0x70, APP_BASE)] {
        put(&mut p, field, value);
    }
    p.extend(app);
    seal_whole(&mut p);
    p
}

fn seal_whole(p: &mut [u8]) {
    if p.len() >= 4 {
        let crc = zlib(&p[4..]);
        put(p, 0, crc);
    }
}

/// App-section CRC of entry `entry` made right for the bytes it points at (left alone when it points outside the file).
fn seal_app(p: &mut [u8], entry: usize) {
    let base = 0x20 + entry * 0x40;
    if p.len() < base + 16 {
        return;
    }
    let (offset, len) = (u32_at(p, base + 4) as usize, u32_at(p, base + 8) as usize);
    if let Some(app) = offset.checked_add(len).and_then(|end| p.get(offset..end)) {
        let crc = zlib(app);
        put(p, base + 12, crc);
    }
}

/// An app image of `len` bytes; vectors right when `vectors`, else random.
fn image(rng: &mut garbage::Lcg, len: usize, vectors: bool) -> Vec<u8> {
    let mut app = rng.bytes(len);
    if vectors && len >= 8 {
        app[..4].copy_from_slice(&(RAM_START + 4 * (1 + rng.below(0x3FFF))).to_le_bytes());
        app[4..8].copy_from_slice(&((APP_BASE + 8 + rng.below(len as u32 - 7).min(len as u32 - 8)) | 1).to_le_bytes());
    }
    app
}

/// A 32-bit value at or beside a limit of the package fields, or random.
fn edge(rng: &mut garbage::Lcg, size: u32) -> u32 {
    let edges = [0, 1, 7, 8, 9, 0xC7, 0xC8, 0xC9, size.wrapping_sub(1), size, size + 1, APP_MAX - 1, APP_MAX, APP_MAX + 1, APP_BASE, u32::MAX, u32::MAX - 3];
    if rng.chance(4) {
        rng.u32()
    } else {
        *rng.pick(&edges)
    }
}

fn mutate(rng: &mut garbage::Lcg, p: &mut Vec<u8>) {
    for _ in 0..rng.below(4) {
        let entry = 0x20 + 0x40 * rng.below(2) as usize;
        match rng.below(8) {
            0..=2 => {
                // one field of a table entry: type, offset, length, CRC, load address
                let field = *rng.pick(&[0, 4, 8, 12, 16]);
                let value = edge(rng, p.len() as u32);
                put(p, entry + field, value);
            }
            3 => {
                let at = rng.below(0xC8.min(p.len() as u32)) as usize;
                p[at] ^= 1 << rng.below(8);
            }
            4 if p.len() > 0xC8 => {
                let at = 0xC8 + rng.below(p.len() as u32 - 0xC8) as usize;
                p[at] ^= 1 << rng.below(8);
            }
            5 => {
                let cut = rng.below(p.len() as u32) as usize;
                p.truncate(cut.max(1));
            }
            6 => {
                let extra = rng.below(3000) as usize;
                p.extend(rng.bytes(extra));
            }
            _ => {
                let at = 4 * rng.below(0xC8 / 4) as usize;
                put(p, at, rng.u32());
            }
        }
    }
}

#[derive(Default, Debug)]
struct Tally {
    ok: u32,
    cleared: u32,
    refused: [u32; 7],
    write_failed: u32,
}

fn kind(why: Refused) -> usize {
    match why {
        Refused::NoFile => 0,
        Refused::Read => 1,
        Refused::Format => 2,
        Refused::PackageCrc => 3,
        Refused::StackPointer => 4,
        Refused::ResetVector => 5,
        Refused::LoadAddress => 6,
    }
}

#[test]
fn update_package_mutated_and_random() {
    // one formatted drive with a package file of `CHAIN` clusters, kept across rounds; a round rewrites the file bytes
    // and the size field of its directory entry
    let mut d = vec![0u8; 2048 * SECTOR];
    d[0] = 0xEB;
    d[11..24].copy_from_slice(&[0x00, 0x10, 1, 1, 0, 1, 0x00, 0x02, 0x00, 0x08, 0xF8, 1, 0]);
    d[510..512].copy_from_slice(&[0x55, 0xAA]);
    d[SECTOR..SECTOR + 3].copy_from_slice(&[0xF8, 0xFF, 0xFF]);
    let mut disk = MemDisk::new(d);
    let volume = Volume::mount(&mut disk).unwrap();
    let entry = volume.create_len(&mut disk, &mut [0; SECTOR], "", "REOWON.UPP", CHAIN * SECTOR as u32).unwrap();
    let data = volume.data as usize + (entry.cluster as usize - 2) * SECTOR;
    let size_at = entry.at as usize + 28;

    let mut flash = Flash::new();
    let outside = [flash.mem[..(APP_BASE - FLASH) as usize].to_vec(), flash.mem[(STATUS_PAGE + PAGE - FLASH) as usize..].to_vec()];
    let mut dirty = 0usize;
    let mut tally = Tally::default();
    garbage::run("update_package", 0x55AA_0001, garbage::ROUNDS, |rng, round| {
        // the package: mostly short (the pages of one update are few), now and then the longest the file can be
        let len = if rng.chance(150) { APP_MAX as usize - rng.below(3000) as usize } else { 8 + rng.below(5000) as usize };
        let vectors = !rng.chance(4);
        let app = image(rng, len, vectors);
        let mut p = package(&app);
        mutate(rng, &mut p);
        for entry in 0..2 {
            if !rng.chance(4) {
                seal_app(&mut p, entry);
            }
        }
        if !rng.chance(5) {
            seal_whole(&mut p);
        }
        let coded: Vec<u8> = p.iter().enumerate().map(|(i, b)| b.wrapping_add(KEY[i % 8])).collect();
        let stored = if rng.chance(8) { rng.u32() % (CHAIN * SECTOR as u32 + 8192) } else { coded.len() as u32 };
        disk.d[data..data + dirty].fill(0);
        disk.d[data..data + coded.len()].copy_from_slice(&coded);
        disk.d[size_at..size_at + 4].copy_from_slice(&stored.to_le_bytes());
        dirty = coded.len();

        flash.ops = 0;
        flash.fail_from = rng.chance(6).then(|| rng.below(30));
        flash.arm(rng.chance(2));
        // a page read walks the FAT chain from the file's first cluster (Volume::nth_cluster): one read per cluster before it
        let bytes = stored.max(coded.len() as u32);
        let limit = 100 + PASSES * (bytes / PAGE + 2) * (bytes / SECTOR as u32 + 4);
        let source = Drive { disk: &mut disk, reads: 0, limit, fail_from: rng.chance(6).then(|| rng.below(40)) };
        let mut buf = [0u8; SECTOR];
        let (fail_reads, fail_flash) = (source.fail_from.is_some(), flash.fail_from.is_some());
        let before = flash.mem.clone();
        let result = if round % 3 == 0 {
            // the whole boot decision: with the flag armed or an invalid app it opens the drive and updates
            let _ = boot(&mut flash, || Some(source), &mut buf);
            None
        } else if round % 3 == 1 {
            Some(update(&mut flash, &mut ReadOnly(source), &mut buf))
        } else {
            let verdict = check(&mut flash, &mut ReadOnly(source), &mut buf).map(|_| ());
            assert_eq!(flash.mem, before, "check changed the flash");
            tally.ok += u32::from(verdict.is_ok());
            if let Err(why) = verdict {
                tally.refused[kind(why)] += 1;
            }
            None
        };
        if let Some(result) = result {
            match result {
                Ok(()) => {
                    tally.ok += 1;
                    let (len, crc) = valid_app(&mut flash).expect("accepted update leaves a valid app");
                    let app = &flash.mem[(APP_BASE - FLASH) as usize..][..len as usize];
                    assert_eq!(zlib(app), crc);
                    // the flash holds the bytes of the package's app entry
                    let entry = [0x20, 0x60].into_iter().find(|&at| u32_at(&p, at) == 1 && u32_at(&p, at + 8) == len).expect("an app entry of that length");
                    let offset = u32_at(&p, entry + 4) as usize;
                    assert_eq!(app, &p[offset..offset + len as usize], "flash differs from the package's app");
                    tally.cleared += u32::from(!fail_flash && flash.mem[(STATUS_PAGE - FLASH) as usize + 8..][..4] == [0; 4]);
                }
                Err(Failure::Refused(why)) => {
                    tally.refused[kind(why)] += 1;
                    assert_eq!(flash.mem, before, "a refusal changed the flash");
                    assert_eq!(flash.ops, 0, "a refusal erased or programmed");
                }
                Err(Failure::Write) => {
                    tally.write_failed += 1;
                    assert!(fail_flash || fail_reads, "the write failed on a healthy flash and drive");
                }
            }
        }
        assert_eq!(flash.mem[..(APP_BASE - FLASH) as usize], outside[0][..], "bytes below the app area changed");
        assert_eq!(flash.mem[(STATUS_PAGE + PAGE - FLASH) as usize..], outside[1][..], "bytes above the status page changed");
    });
    std::eprintln!("update package tally: {tally:?}");
    // reach: past the file checksum (vector refusals only come after it) and through a whole update
    assert!(tally.ok > 20, "accepted updates {}", tally.ok);
    assert!(tally.refused[kind(Refused::StackPointer)] > 0 && tally.refused[kind(Refused::ResetVector)] > 0, "{tally:?}");
    assert!(tally.refused[kind(Refused::LoadAddress)] > 0 && tally.refused[kind(Refused::PackageCrc)] > 0 && tally.refused[kind(Refused::Format)] > 0, "{tally:?}");
    assert!(tally.write_failed > 0 && tally.cleared > 0, "{tally:?}");
}
