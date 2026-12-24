//! Journal of the FAT and directory sectors: a sector write erases 4 KB first, so a power cut inside it would lose the
//! only FAT copy or a whole directory sector. The new content is therefore stored in the unused flash between the
//! partition table and the volume before the old content is erased, and `recover` (once at boot, before anything else
//! reads or writes the drive) repeats an interrupted write.
//!
//! Layout (drive addresses): 0x1000 = the log, 256 records of 16 bytes, filled from the start without an erase; 0x2000 to
//! 0x3EFFF = 61 image slots of one sector, used in turn (record n: slot n % 61). A record = four little-endian words:
//! target address, slot, CRC-32 over target + slot + image, done (all ones = the target write has not ended).
//! Order of one write: image slot (erase + program), record (program), target (erase + program), done word (program to
//! 0). A cut before the record is complete leaves the target untouched; after it, the last record is not done and its
//! image is whole. Any other done value than all ones counts as done: a half-programmed one, and an old record
//! whose bits a cut inside the log erase raised. The log is erased right after its last record is done.
//! Cost per metadata write: one more sector erase (plus 1/256 for the log), spread over 61 sectors.
//!
//! Only on the stock layout: one partition, starting at sector 63 (`Volume::journaled`). Everything else is written
//! directly, as is a write while the log has no free record (foreign bytes in the gap after a host partitioned the
//! drive since boot; that write clears the log).
use crate::crc::crc32;
use crate::{Disk, Error, Sector, Volume, SECTOR};

const LOG: u32 = 0x1000;
const RECORD: u32 = 16;
const RECORDS: u32 = SECTOR as u32 / RECORD;
const SLOTS: u32 = 0x2000;
const SLOT_COUNT: u32 = (VOLUME - SLOTS) / SECTOR as u32;
/// The partition start of the stock format (sector 63): the end of the last image slot.
const VOLUME: u32 = 63 * SECTOR as u32;
/// Done word of a record whose target write has not ended.
const NOT_DONE: u32 = u32::MAX;

fn record_at(n: u32) -> u32 {
    LOG + n * RECORD
}

fn slot_at(slot: u32) -> u32 {
    SLOTS + slot * SECTOR as u32
}

fn record_crc(target: u32, slot: u32, image: &Sector) -> u32 {
    let crc = crc32(crc32(0, &target.to_le_bytes()), &slot.to_le_bytes());
    crc32(crc, image)
}

/// The number of the record after the last one that is not blank (0..=RECORDS). From the end, so that foreign bytes
/// behind a blank stretch are never taken for the last record.
#[inline(never)] // its buffer must not lie on the stack below the flash writes
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
fn records_used<D: Disk>(disk: &mut D) -> Result<u32, D::Error> {
    let mut b = [0u8; 64];
    let mut at = LOG + SECTOR as u32;
    while at > LOG {
        at -= b.len() as u32;
        disk.read(at, &mut b)?;
        if let Some(i) = b.iter().rposition(|&x| x != 0xFF) {
            return Ok((at - LOG + i as u32) / RECORD + 1);
        }
    }
    Ok(0)
}

impl Volume {
    /// The drive has the gap the journal lives in: the partition table's only entry starts at sector 63 and is this
    /// volume; and the disk can program without an erase.
    #[inline(never)] // as records_used
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn journaled<D: Disk>(&self, disk: &mut D) -> bool {
        let mut table = [0u8; 64];
        self.base == VOLUME
            && matches!(disk.program(LOG, &[]), Ok(true))
            && disk.read(446, &mut table).is_ok()
            && table[8..12] == (VOLUME / SECTOR as u32).to_le_bytes()
            && table[4] != 0
            && [table[20], table[36], table[52]] == [0; 3]
    }

    /// Write `image` to the metadata sector `target`; the first FAT stands for every FAT copy.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn write_target<D: Disk>(&self, disk: &mut D, target: u32, image: &Sector) -> Result<(), D::Error> {
        let copies = if target == self.fat { self.fats } else { 1 };
        for k in 0..copies {
            disk.write_sector(target + k * SECTOR as u32, image)?;
        }
        Ok(())
    }

    /// Image and record of the write of `image` to `target`. The record's number, RECORDS = the log is full (nothing
    /// stored), None = no journal on this drive. A failed slot gets a record that is done already: this write is not
    /// protected, the next one takes the next slot.
    #[inline(never)] // its frame is gone before the target is written
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn store<D: Disk>(&self, disk: &mut D, target: u32, image: &Sector) -> Option<u32> {
        if !self.journaled(disk) {
            return None;
        }
        let n = records_used(disk).ok()?;
        if n < RECORDS {
            let slot = n % SLOT_COUNT;
            let done = if disk.write_sector(slot_at(slot), image).is_ok() { NOT_DONE } else { 0 };
            let mut record = [0u8; RECORD as usize];
            for (to, word) in record.chunks_exact_mut(4).zip([target, slot, record_crc(target, slot, image), done]) {
                to.copy_from_slice(&word.to_le_bytes());
            }
            // A failed record does not stop the write: its CRC does not match, the caller marks it done.
            let _ = disk.program(record_at(n), &record);
        }
        Some(n)
    }

    /// Write `buf` to the FAT (`target` = the first FAT: every copy) or directory sector `target` through the journal.
    /// `buf` is not kept (the log erase uses it). A journal error never fails the write, only the target's does: that
    /// record then stays open and the next boot repeats the write, unless another metadata write came after it.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub(crate) fn write_meta<D: Disk>(&self, disk: &mut D, target: u32, buf: &mut Sector) -> Result<(), Error<D::Error>> {
        let record = self.store(disk, target, buf);
        self.write_target(disk, target, buf)?;
        if let Some(n) = record {
            finish(disk, n, buf);
        }
        Ok(())
    }
}

/// Mark record `n` done and erase the log after its last record. The target is written, so an error here is not
/// reported: the next metadata write takes the next record or erases the full log.
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
fn finish<D: Disk>(disk: &mut D, n: u32, buf: &mut Sector) {
    if n < RECORDS {
        let _ = disk.program(record_at(n) + 12, &[0; 4]);
    }
    if n + 1 >= RECORDS {
        buf.fill(0xFF);
        let _ = disk.write_sector(LOG, buf);
    }
}

/// Repeat the metadata write a power cut interrupted: call once at boot, before the drive is used and before USB
/// starts. True = a sector was written again. A cut in here changes nothing: the record stays open for the next boot.
/// A log without a free record (full, or foreign bytes) is erased.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn recover<D: Disk>(disk: &mut D, buf: &mut Sector) -> Result<bool, Error<D::Error>> {
    let volume = Volume::mount(disk)?;
    if !volume.journaled(disk) {
        return Ok(false);
    }
    let used = records_used(disk)?;
    if used == 0 {
        return Ok(false);
    }
    let mut record = [0u8; RECORD as usize];
    disk.read(record_at(used - 1), &mut record)?;
    let word = |i: usize| u32::from_le_bytes([record[i], record[i + 1], record[i + 2], record[i + 3]]);
    let (target, slot, crc, done) = (word(0), word(4), word(8), word(12));
    let end = volume.data + volume.clusters * SECTOR as u32;
    let mut open = done == NOT_DONE && slot < SLOT_COUNT && target % SECTOR as u32 == 0 && (volume.fat..end).contains(&target);
    if open {
        disk.read(slot_at(slot), buf)?;
        open = record_crc(target, slot, buf) == crc;
    }
    if open {
        volume.write_target(disk, target, buf)?;
    }
    if open || used == RECORDS {
        finish(disk, used - 1, buf);
    }
    Ok(open)
}
