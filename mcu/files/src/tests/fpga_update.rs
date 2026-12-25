//! Host tests of the FPGA part of REOWON.UPP on the RAM drive and a model of the configuration
//! flash: a power cut at every erase and program of both slots and the start after it, each
//! refusal, a low battery, a slot that never verifies.
use super::std::{vec, vec::Vec};
use super::{Ram, file, fsck_clean, ram, without};
use crate::fpga_update::{ConfigFlash, Step, TRIES, Update, WriteError};
use crate::package::{FILE_NAME, Finish, finish_update};
use fat::{Sector, Volume};
use fpgamap::image::{
    BLOCK, EXPECTED, HEADER_BYTES, ImageId, SLOT_B, SPI1_SIZE, erase_ok, is_own_image, program_ok,
};
use scope_core::crc::crc32;
use settings::update_file::{HEADER, MAGIC, VERSION};

/// Two blocks, the last page and the last sector not full.
const LEN: usize = 0x1_0000 + 0x1234;
const APP: [u8; 5000] = [0xA5; 5000];

/// An image of `len` bytes with the header of an image of this project (`own`) or of the factory.
fn image(len: usize, seed: u32, own: bool) -> Vec<u8> {
    let mut x = seed;
    let mut image: Vec<u8> = (0..len)
        .map(|_| {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (x >> 16) as u8
        })
        .collect();
    image[..0x20].fill(0xFF);
    image[0x20..0x24].copy_from_slice(&[0xCC, 0x55, 0xAA, 0x33]);
    image[0x38..0x40].copy_from_slice(&[0xC3, 0, 0, 6, 0xD2, 0xB0, 0x4B, 0xB0 | u8::from(own)]);
    image
}

fn new_image() -> Vec<u8> {
    image(LEN, 1, true)
}

fn package(image: &[u8], ids: ImageId) -> Vec<u8> {
    let mut p = MAGIC.to_vec();
    p.extend(VERSION.to_le_bytes());
    p.extend([7; 20]);
    for word in [0x0800_6000, APP.len() as u32, crc32(0, &APP), image.len() as u32, crc32(0, image)]
    {
        p.extend(word.to_le_bytes());
    }
    p.extend(ids.id.to_le_bytes());
    p.extend(ids.map_rev.to_le_bytes());
    p.extend(crc32(0, &p).to_le_bytes());
    assert_eq!(p.len(), HEADER);
    p.extend(APP);
    p.extend(image);
    p
}

fn drive_with(bytes: &[u8]) -> Ram {
    let mut d = ram();
    without(&mut d, FILE_NAME);
    without(&mut d, "SCOPE.UPP");
    let v = Volume::mount(&mut d).unwrap();
    let mut s = [0u8; fat::SECTOR];
    let e = v.create_len(&mut d, &mut s, "", FILE_NAME, bytes.len() as u32).unwrap();
    for (i, chunk) in bytes.chunks(fat::SECTOR).enumerate() {
        let mut block: Sector = [0u8; fat::SECTOR];
        block[..chunk.len()].copy_from_slice(chunk);
        v.write_block_at(&mut d, FILE_NAME, &e, i as u32, &block).unwrap();
    }
    d
}

/// NOR flash: an erase sets a block to ones, a program only clears bits.
#[derive(Clone)]
struct Nor {
    d: Vec<u8>,
    /// Erases and programs done.
    steps: u32,
    /// The power goes in the middle of this step.
    cut: Option<u32>,
    off: bool,
    /// The unconfigured FPGA drives the bus: every write is refused.
    bus_busy: bool,
    /// Battery answers, then `true`.
    battery: Vec<bool>,
    /// Cell that stays 0.
    stuck: Option<u32>,
    erases: Vec<u32>,
    shown: Vec<(Step, u32)>,
}

impl Nor {
    fn holding(a: &[u8], b: &[u8]) -> Nor {
        let mut d = vec![0xFF; SPI1_SIZE as usize];
        d[..a.len()].copy_from_slice(a);
        d[SLOT_B as usize..][..b.len()].copy_from_slice(b);
        Nor {
            d,
            steps: 0,
            cut: None,
            off: false,
            bus_busy: false,
            battery: vec![],
            stuck: None,
            erases: vec![],
            shown: vec![],
        }
    }
    fn holds(&self, slot: u32, image: &[u8]) -> bool {
        self.d[slot as usize..][..image.len()] == *image
    }
    /// The share of a step of `len` bytes that is done: all, or half when the power goes in it.
    fn step(&mut self, len: usize) -> Result<usize, WriteError> {
        if self.off {
            return Err(WriteError::Failed);
        }
        if self.bus_busy {
            return Err(WriteError::NotStarted);
        }
        self.steps += 1;
        self.off = self.cut == Some(self.steps - 1);
        Ok(if self.off { len / 2 } else { len })
    }
    fn wear(&mut self) {
        if let Some(at) = self.stuck {
            self.d[at as usize] = 0;
        }
    }
}

impl ConfigFlash for Nor {
    fn crc(&mut self, address: u32, len: u32) -> u32 {
        let crc = crc32(0, &self.d[address as usize..][..len as usize]);
        if self.off { !crc } else { crc }
    }
    fn read(&mut self, address: u32, buf: &mut [u8]) {
        buf.copy_from_slice(&self.d[address as usize..][..buf.len()]);
    }
    fn erase(&mut self, address: u32) -> Result<(), WriteError> {
        assert!(erase_ok(address));
        let n = self.step(BLOCK as usize)?;
        self.d[address as usize..][..n].fill(0xFF);
        self.erases.push(address);
        self.wear();
        Ok(())
    }
    fn program(&mut self, address: u32, data: &[u8]) -> Result<(), WriteError> {
        assert!(program_ok(address, data.len() as u32), "{address:#x} {}", data.len());
        let n = self.step(data.len())?;
        for (cell, byte) in self.d[address as usize..].iter_mut().zip(&data[..n]) {
            *cell &= byte;
        }
        self.wear();
        Ok(())
    }
    fn battery_ok(&mut self) -> bool {
        self.battery.is_empty() || self.battery.remove(0)
    }
    fn show(&mut self, step: Step, percent: u32) {
        assert!(percent < 100);
        self.shown.push((step, percent));
    }
}

fn start(d: &mut Ram, flash: &mut Nor) -> Finish {
    finish_update(d, Some((APP.len() as u32, crc32(0, &APP))), flash)
}

fn refused(d: &mut Ram, flash: &mut Nor, why: Update) {
    let (drive, before) = (d.d.clone(), flash.d.clone());
    assert_eq!(start(d, flash), Finish::Ours(why));
    assert!(flash.d == before && flash.steps == 0, "{why:?} wrote to the flash");
    assert!(d.d == drive && d.changed == 0, "{why:?} changed the drive");
}

#[test]
fn a_factory_unit_gets_slot_b_then_slot_a_and_the_file_goes() {
    let (old, new) = (image(LEN - 700, 9, false), new_image());
    let mut d = drive_with(&package(&new, EXPECTED));
    let mut flash = Nor::holding(&old, &old);
    assert_eq!(start(&mut d, &mut flash), Finish::Ours(Update::Written));
    assert!(flash.holds(0, &new) && flash.holds(SLOT_B, &new));
    assert_eq!(flash.erases, [SLOT_B, SLOT_B + BLOCK, 0, BLOCK]);
    assert!(file(&mut d, FILE_NAME).is_none() && d.changed == 1);
    fsck_clean("after the update", &d);
    let mut steps: Vec<Step> = flash.shown.iter().map(|s| s.0).collect();
    steps.dedup();
    assert_eq!(steps, [Step::CheckFile, Step::WriteB, Step::WriteA]);
}

#[test]
fn an_own_image_in_slot_b_stays() {
    let (old, kept) = (image(LEN, 2, true), image(LEN + 5000, 3, true));
    let mut d = drive_with(&package(&new_image(), EXPECTED));
    let mut flash = Nor::holding(&old, &kept);
    assert_eq!(start(&mut d, &mut flash), Finish::Ours(Update::Written));
    assert!(flash.holds(0, &new_image()) && flash.holds(SLOT_B, &kept));
    assert_eq!(flash.erases, [0, BLOCK]);
}

#[test]
fn an_equal_image_is_not_written_and_the_file_goes() {
    let mut d = drive_with(&package(&new_image(), EXPECTED));
    let mut flash = Nor::holding(&new_image(), &[]);
    assert_eq!(start(&mut d, &mut flash), Finish::Ours(Update::Equal));
    assert_eq!((flash.steps, flash.shown.len()), (0, 0));
    assert!(file(&mut d, FILE_NAME).is_none());
}

#[test]
fn the_image_of_another_app_is_refused() {
    let old = image(LEN, 9, false);
    for ids in [
        ImageId { id: EXPECTED.id ^ 1, ..EXPECTED },
        ImageId { map_rev: EXPECTED.map_rev + 1, ..EXPECTED },
    ] {
        refused(
            &mut drive_with(&package(&new_image(), ids)),
            &mut Nor::holding(&old, &old),
            Update::WrongImage,
        );
        // also when slot A holds it already
        refused(
            &mut drive_with(&package(&new_image(), ids)),
            &mut Nor::holding(&new_image(), &old),
            Update::WrongImage,
        );
    }
}

#[test]
fn a_damaged_part_is_refused() {
    let old = image(LEN, 9, false);
    let good = package(&new_image(), EXPECTED);
    let at = HEADER + APP.len();
    let mut damaged: Vec<Vec<u8>> = [at, at + 0x3F, at + LEN / 2, good.len() - 1]
        .map(|at| {
            let mut bytes = good.clone();
            bytes[at] ^= 1;
            bytes
        })
        .to_vec();
    damaged.push(good[..good.len() - 1].to_vec());
    damaged.push([&good[..], &[0]].concat());
    // right CRC, but no bitstream with a trigger, too short, too long for slot A
    damaged.push(package(&image(LEN, 4, false), EXPECTED));
    damaged.push(package(&new_image()[..256], EXPECTED));
    damaged.push(package(&image(0xC_0001, 4, true), EXPECTED));
    for bytes in damaged {
        refused(&mut drive_with(&bytes), &mut Nor::holding(&old, &old), Update::Damaged);
    }
}

#[test]
fn a_low_battery_waits_before_each_slot() {
    let (old, new) = (image(LEN, 9, false), new_image());
    let mut d = drive_with(&package(&new, EXPECTED));
    let mut flash = Nor::holding(&old, &old);
    flash.battery = vec![false];
    refused(&mut d, &mut flash, Update::BatteryLow);
    // slot B took the rest of the battery: slot A waits, and the next start goes on there
    flash.battery = vec![true, false];
    assert_eq!(start(&mut d, &mut flash), Finish::Ours(Update::BatteryLow));
    assert!(flash.holds(0, &old) && flash.holds(SLOT_B, &new));
    flash.erases.clear();
    assert_eq!(start(&mut d, &mut flash), Finish::Ours(Update::Written));
    assert_eq!(flash.erases, [0, BLOCK]);
}

#[test]
fn a_cut_at_every_step_leaves_an_image_and_the_next_start_ends_the_update() {
    let (old, new) = (image(LEN, 9, false), new_image());
    let fresh = drive_with(&package(&new, EXPECTED));
    let mut whole = Nor::holding(&old, &old);
    assert_eq!(start(&mut copy(&fresh), &mut whole), Finish::Ours(Update::Written));
    assert_eq!(whole.steps, 2 * (2 + (LEN as u32).div_ceil(256) + 1));
    let mut open = 0;
    for cut in 0..whole.steps {
        let mut d = copy(&fresh);
        let mut flash = Nor::holding(&old, &old);
        flash.cut = Some(cut);
        start(&mut d, &mut flash);
        assert!(
            flash.off && file(&mut d, FILE_NAME).is_some(),
            "cut {cut}: the file is still needed"
        );
        (flash.off, flash.cut) = (false, None);
        let a_starts = flash.holds(0, &old) || flash.holds(0, &new);
        // the only state without an image in slot A has the new one in slot B
        assert!(a_starts || flash.holds(SLOT_B, &new), "cut {cut}: no image left");
        // slot B is judged by its header alone
        let head = flash.d[SLOT_B as usize..].first_chunk().unwrap();
        assert!(
            !is_own_image(head) || flash.holds(SLOT_B, &new),
            "cut {cut}: a broken slot B passes for an image"
        );
        if !a_starts {
            open += 1;
            // the unconfigured FPGA holds the bus: nothing is written, the file waits, slot A stays reported
            flash.bus_busy = true;
            let before = flash.d.clone();
            assert_eq!(start(&mut d, &mut flash), Finish::Ours(Update::SlotAOpen));
            assert!(flash.d == before && file(&mut d, FILE_NAME).is_some());
            flash.bus_busy = false;
        }
        let end = start(&mut d, &mut flash);
        assert!(matches!(end, Finish::Ours(Update::Written | Update::Equal)), "cut {cut}: {end:?}");
        assert!(flash.holds(0, &new) && flash.holds(SLOT_B, &new), "cut {cut}");
        assert!(file(&mut d, FILE_NAME).is_none());
    }
    // every step of slot A opens the window but at most its last one
    assert!((whole.steps / 2 - 1..=whole.steps / 2).contains(&open), "{open}");
}

/// Slot B keeps the older image of this project through the whole update: after a cut in slot A the FPGA loads it, and
/// the start on it (its register map is not looked at) ends the update.
#[test]
fn a_cut_at_every_step_over_an_older_slot_b_leaves_an_image_and_the_next_start_ends_the_update() {
    let (old, kept, new) = (image(LEN, 2, true), image(LEN + 5000, 3, true), new_image());
    let fresh = drive_with(&package(&new, EXPECTED));
    let mut whole = Nor::holding(&old, &kept);
    assert_eq!(start(&mut copy(&fresh), &mut whole), Finish::Ours(Update::Written));
    assert_eq!(whole.erases, [0, BLOCK]);
    for cut in 0..whole.steps {
        let mut d = copy(&fresh);
        let mut flash = Nor { cut: Some(cut), ..Nor::holding(&old, &kept) };
        start(&mut d, &mut flash);
        assert!(
            flash.off && flash.holds(SLOT_B, &kept),
            "cut {cut}: slot B is the only whole image"
        );
        (flash.off, flash.cut) = (false, None);
        let end = start(&mut d, &mut flash);
        assert!(matches!(end, Finish::Ours(Update::Written | Update::Equal)), "cut {cut}: {end:?}");
        assert!(
            flash.holds(0, &new) && flash.holds(SLOT_B, &kept) && file(&mut d, FILE_NAME).is_none(),
            "cut {cut}"
        );
    }
}

/// A slot B that never verifies gets no header, so the next start does not take it for the fallback and erase slot A.
#[test]
fn a_slot_b_that_failed_is_no_fallback_at_the_next_start() {
    let (old, new) = (image(LEN, 9, false), new_image());
    for at in [HEADER_BYTES as u32 + 7, new.iter().rposition(|b| *b != 0).unwrap() as u32] {
        assert!(new[at as usize] != 0);
        let mut d = drive_with(&package(&new, EXPECTED));
        let mut flash = Nor { stuck: Some(SLOT_B + at), ..Nor::holding(&old, &old) };
        for n in 0..2 {
            assert_eq!(start(&mut d, &mut flash), Finish::Ours(Update::Failed), "start {n}");
            assert!(
                !is_own_image(flash.d[SLOT_B as usize..].first_chunk().unwrap()),
                "start {n}: a broken slot B passes for an image"
            );
            assert!(flash.holds(0, &old), "start {n}: slot A was written without a fallback");
        }
    }
}

fn copy(d: &Ram) -> Ram {
    Ram { d: d.d.clone(), ..ram() }
}

#[test]
fn a_slot_that_never_verifies_is_tried_three_times() {
    let (old, new) = (image(LEN, 9, false), new_image());
    let at = new.iter().rposition(|b| *b != 0).unwrap() as u32;
    // slot B: slot A stays as it is
    let mut d = drive_with(&package(&new, EXPECTED));
    let mut flash = Nor { stuck: Some(SLOT_B + at), ..Nor::holding(&old, &old) };
    assert_eq!(start(&mut d, &mut flash), Finish::Ours(Update::Failed));
    assert!(flash.holds(0, &old));
    assert_eq!(flash.erases.iter().filter(|a| **a == SLOT_B).count(), TRIES as usize);
    // slot A: slot B holds the image, the file stays
    let mut flash = Nor { stuck: Some(at), ..Nor::holding(&old, &old) };
    assert_eq!(start(&mut d, &mut flash), Finish::Ours(Update::SlotAOpen));
    assert!(flash.holds(SLOT_B, &new));
    assert_eq!(flash.erases.iter().filter(|a| **a == 0).count(), TRIES as usize);
    assert!(file(&mut d, FILE_NAME).is_some());
}

#[test]
fn the_file_of_another_app_leaves_the_flash_alone() {
    let mut d = drive_with(&package(&new_image(), EXPECTED));
    let mut flash = Nor::holding(&image(LEN, 9, false), &[]);
    assert_eq!(finish_update(&mut d, Some((1, 2)), &mut flash), Finish::Kept);
    assert_eq!(finish_update(&mut d, None, &mut flash), Finish::Kept);
    assert_eq!(flash.steps, 0);
}

/// A cut in the write of slot A, then a start that cannot write it (low battery, no file, a file that is refused, a file
/// without an FPGA part, a host on the drive): slot A is reported open while its header is erased, and nothing is written.
#[test]
fn a_slot_a_left_open_is_reported_at_every_start() {
    let (old, kept, new) = (image(LEN, 9, false), image(LEN, 3, true), new_image());
    let good = package(&new, EXPECTED);
    let mut damaged = good.clone();
    *damaged.last_mut().unwrap() ^= 1;
    let mut other_app = good.clone();
    other_app[0x24] ^= 1;
    let mut no_part = good[..HEADER + APP.len()].to_vec();
    no_part[0x2C..0x38].fill(0);
    let crc = crc32(0, &no_part[..HEADER - 4]);
    no_part[HEADER - 4..HEADER].copy_from_slice(&crc.to_le_bytes());
    let mut held = drive_with(&good);
    held.refuse = true;
    let mut absent = drive_with(&good);
    without(&mut absent, FILE_NAME);
    let mut none = ram();
    none.present = false;
    // the start, the battery, and what it reports over a slot A that holds an image
    let starts = [
        ("low battery", drive_with(&good), false, Finish::Ours(Update::BatteryLow)),
        ("no file", absent, true, Finish::Absent),
        ("no drive", none, true, Finish::Absent),
        ("damaged", drive_with(&damaged), true, Finish::Ours(Update::Damaged)),
        (
            "map of another app",
            drive_with(&package(&new, ImageId { map_rev: EXPECTED.map_rev + 1, ..EXPECTED })),
            true,
            Finish::Ours(Update::WrongImage),
        ),
        ("file of another app", drive_with(&other_app), true, Finish::Kept),
        ("no FPGA part", drive_with(&no_part), true, Finish::Ours(Update::Equal)),
        ("host on the drive", held, true, Finish::Busy),
    ];
    let mut whole = Nor::holding(&old, &kept);
    assert_eq!(start(&mut drive_with(&good), &mut whole), Finish::Ours(Update::Written));
    // the first erase, a body page, the last page before the header
    for cut in [0, 2, whole.steps / 2, whole.steps - 2] {
        let mut flash = Nor { cut: Some(cut), ..Nor::holding(&old, &kept) };
        start(&mut drive_with(&good), &mut flash);
        assert!(flash.off && !flash.holds(0, &old) && !flash.holds(0, &new), "cut {cut}");
        (flash.off, flash.cut, flash.steps) = (false, None, 0);
        for (name, d, battery, _) in &starts {
            let mut flash = Nor { battery: vec![*battery], ..flash.clone() };
            let before = flash.d.clone();
            let mut d = Ram { present: d.present, refuse: d.refuse, ..copy(d) };
            assert_eq!(
                start(&mut d, &mut flash),
                Finish::Ours(Update::SlotAOpen),
                "cut {cut}, {name}"
            );
            assert!(flash.d == before && flash.steps == 0, "cut {cut}, {name}: wrote");
        }
        // a good file and battery end the update
        assert_eq!(
            start(&mut drive_with(&good), &mut flash),
            Finish::Ours(Update::Written),
            "cut {cut}"
        );
    }
    // an image in slot A, the factory's or an own one: as without the look at the header
    for image in [&old, &kept] {
        for (name, d, battery, end) in &starts {
            let mut flash = Nor { battery: vec![*battery], ..Nor::holding(image, &kept) };
            let mut d = Ram { present: d.present, refuse: d.refuse, ..copy(d) };
            assert_eq!(start(&mut d, &mut flash), *end, "{name}");
        }
    }
}
