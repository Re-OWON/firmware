//! Journal of the FAT and directory sectors: a sector write erases 4 KB first, so a power cut
//! inside it would lose the only FAT copy or a whole directory sector. The new content is therefore
//! stored in the unused flash between the partition table and the volume before the old content is
//! erased, and `recover` (once at boot, before anything else reads or writes the drive) repeats an
//! interrupted write. Layout, order of a write, rule and limits: below the imports.
use crate::crc::crc32;
use crate::{ATTR_DIR, ATTR_LFN, ATTR_VOLUME, Disk, ENTRY, Error, FREE, SECTOR, Sector, Volume};

// Layout (drive addresses): 0x1000 = the log, 256 records of 16 bytes, filled from the start
// without an erase; 0x2000 to 0x3EFFF = 61 image slots of one sector, used in turn (record n: slot
// n % 61). A record = four little-endian words: target address, slot, CRC-32 over target + slot +
// image (+ FAT, for a directory), done (all ones = the target write has not ended).
// Order of one write: image slot (erase + program), record (program), target (see below), done word
// (program to 0). A cut before the record is complete leaves the target untouched; after it, the
// last record is not done and its image is whole. Any other done value than all ones counts as
// done: a half-programmed one, and an old record whose bits a cut inside the log erase raised. The
// log is erased right after its last record is done.
//
// Rule: an open record is repeated only onto a target that our own write left broken, never onto a
// whole sector. The PC writes past the log (USB mass storage of the app, or the bootloader's
// rescue, where no app code runs), so an open record alone does not say that its image is the
// newest content. The target itself says it:
// - A target write first strikes out the head of the sector (programs zeros over the FAT's two
//   reserved entries, or over name and attributes of the first directory entry), then erases and
//   programs with one byte of the head left erased, and programs that byte last. So from the strike
//   to the last byte the head is one no PC writes (`whole`).
// - Whole = the write did not begin (old content: the write is dropped, which costs what a cut
//   between two writes costs), or it ended, or the PC wrote the sector since. In all three it stays
//   as it is.
// - A broken directory sector is repeated only while the FAT is the one it was written for (in the
//   record's CRC): after a PC repaired the FAT, the old entries could point at free or foreign
//   clusters.
// - A PC can write the log and the slots too, so a record can name any address. Only a sector that the firmware writes
//   through the journal is a target (`Volume::is_target`): the first FAT, a root sector, a cluster of a directory that
//   the root holds; never the cluster of SYSTEM/TABLE.BIN. A record for another address is marked done, nothing else
//   is written. A directory inside a directory is no target: no firmware code writes one (all its files lie in the
//   root or in SYSTEM); code that does must widen `is_target` first, or a power cut there is not repaired.
// - The first FAT, never another copy, decides which clusters belong to a directory. It is whole then: only the last
//   record is repeated, a cut FAT write is that last record itself (its target needs no FAT), and the record of a
//   directory sector counts only with the FAT it was written for (above). A PC can make a record for any FAT it wrote;
//   TABLE.BIN's cluster is known from the directory entry of the file, not from the FAT.
// What the target cannot tell:
// - Who made the record. A PC that breaks the head of the FAT or of a directory sector and adds a record for it gets
//   its image written there: nothing judges the content of an image. While the app runs, `TableGuard` lets no PC break
//   the head of a sector on the way to SYSTEM/TABLE.BIN (the same `whole`); the bootloader's rescue has no such guard.
// - A cut inside the strike itself (11 bytes, 3 in the FAT) that changed only a few bits: may count
//   as whole, the first entry of the sector stays damaged. The same for a cut inside the program of
//   the last byte.
// - The PC left a head that is no valid one while the FAT is the same as before: a directory sector
//   emptied to zeros, a repair that kept a broken first entry, or file data in the one cluster of a
//   directory it deleted. Is overwritten.
// - A directory sector without an entry yet (the root's, or one inside a larger cluster) starts with
//   zeros, so it counts as broken before its first write began: that write is made at boot.
// Cost per metadata write: one more sector erase (plus 1/256 for the log), spread over 61 sectors.
//
// Only on the device's drive layout: one partition, starting at sector 63 (`Volume::journaled`).
// Everything else is written directly, as is a write while the log has no free record (foreign
// bytes in the gap after a host partitioned the drive since boot; that write clears the log).

const LOG: u32 = 0x1000;
const RECORD: u32 = 16;
const RECORDS: u32 = SECTOR as u32 / RECORD;
const SLOTS: u32 = 0x2000;
const SLOT_COUNT: u32 = (VOLUME - SLOTS) / SECTOR as u32;
/// The partition start of the device's layout (sector 63): the end of the last image slot.
const VOLUME: u32 = 63 * SECTOR as u32;
/// Done word of a record whose target write has not ended.
const NOT_DONE: u32 = u32::MAX;

/// Bits only go from 1 to 0 without an erase: zeros fit over any content.
static STRIKE: [u8; 11] = [0; 11];

fn record_at(n: u32) -> u32 {
    LOG + n * RECORD
}

fn slot_at(slot: u32) -> u32 {
    SLOTS + slot * SECTOR as u32
}

/// `crc` = 0, or `fat_crc` for a directory sector.
fn record_crc(crc: u32, target: u32, slot: u32, image: &Sector) -> u32 {
    let crc = crc32(crc32(crc, &target.to_le_bytes()), &slot.to_le_bytes());
    crc32(crc, image)
}

/// The sector that starts with `head` is not one that `write_target` left between its strike and its last byte. Also the
/// rule of `TableGuard` for what a PC may write, so it must hold for every sector a PC writes in normal use.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub(crate) fn whole(is_fat: bool, head: &[u8; 32]) -> bool {
    if is_fat {
        // Entry 0: the media byte of a floppy or a disk. Entry 1: all ones, but for the top two bits: some systems clear
        // them while the volume is mounted, or after a disk error.
        return matches!(head[0], 0xF0 | 0xF8) && head[1] == 0xFF && head[2] | 0xC0 == 0xFF;
    }
    let dot = head[0] == b'.'; // first entry of a subdirectory: always with the directory attribute
    head[0] != 0
        && head[11] & 0xC0 == 0
        && (!dot || head[11] & ATTR_DIR != 0)
        && if head[11] == ATTR_LFN {
            head[12] == 0 && head[26..28] == [0; 2]
        } else {
            head[20..22] == [0; 2] && head[1..11].iter().all(|&c| c >= b' ')
        }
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

    /// CRC-32 of the first FAT for the record of a directory sector, 0 for the record of the FAT itself.
    #[inline(never)] // as records_used
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn fat_crc<D: Disk>(&self, disk: &mut D, target: u32) -> Result<u32, D::Error> {
        let mut crc = 0;
        if target != self.fat {
            let mut b = [0u8; 32]; // small: this frame stays below the one of records_used
            for at in (self.fat..self.fat + SECTOR as u32).step_by(b.len()) {
                disk.read(at, &mut b)?;
                crc = crc32(crc, &b);
            }
        }
        Ok(crc)
    }

    /// The target of an open record is broken: strike, erase or program did not end.
    #[inline(never)] // as records_used
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn broken<D: Disk>(&self, disk: &mut D, target: u32) -> Result<bool, D::Error> {
        let mut head = [0u8; 32];
        disk.read(target, &mut head)?;
        Ok(!whole(target == self.fat, &head))
    }

    /// `target` is a sector the firmware writes through the journal: the first FAT, a root sector, or one in a cluster of
    /// a directory that the root holds, SYSTEM/TABLE.BIN's cluster excepted (whatever entry leads there).
    #[inline(never)] // as records_used
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn is_target<D: Disk>(&self, disk: &mut D, target: u32) -> Result<bool, Error<D::Error>> {
        if !target.is_multiple_of(SECTOR as u32) {
            return Ok(false);
        }
        if target == self.fat || (self.root..self.data).contains(&target) {
            return Ok(true);
        }
        // An address before the data wraps past every cluster.
        let cluster = ((target.wrapping_sub(self.data) / SECTOR as u32)
            >> self.cluster_sectors.trailing_zeros())
            + 2;
        // A cluster is in one chain: the walks of all directories together end after `clusters` steps, on a drive whose
        // chains a PC joined or closed to rings too.
        let mut steps = self.clusters;
        let (mut at, end) = (self.root, self.root + self.root_entries * ENTRY as u32);
        let mut c = 0; // the present cluster of the present directory
        loop {
            if self.valid_cluster(c) {
                if u32::from(c) == cluster {
                    return Ok(self.kept_clusters(disk)?[0] != c);
                }
                if steps == 0 {
                    return Ok(false);
                }
                steps -= 1;
                c = self.fat_next(disk, c)?;
                continue;
            }
            let mut e = [0u8; ENTRY];
            if at < end {
                disk.read(at, &mut e)?;
            }
            if e[0] == 0 {
                return Ok(false); // the end, or the end marker: `lookup` goes no further either
            }
            if e[0] != FREE && e[11] & (ATTR_DIR | ATTR_VOLUME) == ATTR_DIR {
                c = u16::from_le_bytes([e[26], e[27]]);
            }
            at += ENTRY as u32;
        }
    }

    /// Bytes from one FAT copy to the next.
    pub(crate) fn fat_stride(&self) -> u32 {
        (self.root - self.fat) / u32::from(self.fats)
    }

    /// Write `image` to the metadata sector `target` with an open record: strike, erase + program, last byte (the rule
    /// above). The first FAT stands for every FAT copy: struck out before the others are written, whole after them.
    /// `image` loses its last byte.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn write_target<D: Disk>(
        &self,
        disk: &mut D,
        target: u32,
        image: &mut Sector,
    ) -> Result<(), D::Error> {
        let (strike, len, last, copies) =
            if target == self.fat { (0, 3, 0, u32::from(self.fats)) } else { (1, 11, 11, 1) };
        // A strike that failed does not stop the write: the erase that follows is what counts.
        let _ = disk.program(target + strike, &STRIKE[..len]);
        for k in 1..copies {
            disk.write_sector(target + k * self.fat_stride(), image)?;
        }
        let byte = core::mem::replace(&mut image[last as usize], 0xFF);
        disk.write_sector(target, image)?;
        disk.program(target + last, &[byte]).map(drop)
    }

    /// The same without an open record (no journal here, or the log is full): sector writes only.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn write_direct<D: Disk>(
        &self,
        disk: &mut D,
        target: u32,
        image: &Sector,
    ) -> Result<(), D::Error> {
        let copies = if target == self.fat { u32::from(self.fats) } else { 1 };
        for k in 0..copies {
            disk.write_sector(target + k * self.fat_stride(), image)?;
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
            let fat = self.fat_crc(disk, target).ok()?;
            let slot = n % SLOT_COUNT;
            let done = if disk.write_sector(slot_at(slot), image).is_ok() { NOT_DONE } else { 0 };
            let mut record = [0u8; RECORD as usize];
            for (to, word) in record.as_chunks_mut::<4>().0.iter_mut().zip([
                target,
                slot,
                record_crc(fat, target, slot, image),
                done,
            ]) {
                to.copy_from_slice(&word.to_le_bytes());
            }
            // A failed record does not stop the write: its CRC does not match, the caller marks it done.
            let _ = disk.program(record_at(n), &record);
        }
        Some(n)
    }

    /// Write `buf` to the FAT (`target` = the first FAT: every copy) or directory sector `target` through the journal.
    /// `buf` is not kept (the log erase uses it). A journal error never fails the write, only the target's does: that
    /// record then stays open and the next boot repeats the write, unless another metadata write came after it or the
    /// target is whole (the flash took nothing, or the PC wrote it since).
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub(crate) fn write_meta<D: Disk>(
        &self,
        disk: &mut D,
        target: u32,
        buf: &mut Sector,
    ) -> Result<(), Error<D::Error>> {
        let record = self.store(disk, target, buf);
        match record {
            Some(n) if n < RECORDS => self.write_target(disk, target, buf)?,
            _ => self.write_direct(disk, target, buf)?,
        }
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
/// starts. True = there was an open record; its sector was written again if it was broken, and the record is done now.
/// A cut in here changes nothing: the record stays open for the next boot. A record for a sector that is no target
/// (`is_target`) writes nothing there and is done now as well, so the next boot does not meet it again. A record for
/// another FAT is ignored. A log without a free record (full, or foreign bytes) is erased.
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
    let word =
        |i: usize| u32::from_le_bytes([record[i], record[i + 1], record[i + 2], record[i + 3]]);
    let (target, slot, crc, done) = (word(0), word(4), word(8), word(12));
    let mut open = done == NOT_DONE && slot < SLOT_COUNT;
    if open {
        let fat = volume.fat_crc(disk, target)?;
        disk.read(slot_at(slot), buf)?;
        open = record_crc(fat, target, slot, buf) == crc;
    }
    if open && volume.is_target(disk, target)? && volume.broken(disk, target)? {
        volume.write_target(disk, target, buf)?;
    }
    if open || used == RECORDS {
        finish(disk, used - 1, buf);
    }
    Ok(open)
}
