//! The FPGA image of the update file into the configuration flash (`ConfigFlash`), read back by
//! CRC-32.
//!
//! Slot A (offset 0) is the image power-on loads. Between its first erase and its right CRC a power
//! cut leaves no image there, and without a configured FPGA the MCU may not get the flash back. So
//! everything that can be refused is refused before that erase, slot B gets the image first when it
//! holds none of this project, and A is tried `TRIES` times. The image header of a slot is erased
//! first and written last, after the rest read back right: a slot with a header holds a whole image.
//!
//! An older image of this project stays in slot B: it comes from an earlier install, so B stays the
//! way back from a package image that loads but does not work. It serves the retry after a cut in
//! slot A: the flash access asks only the ready row (`image::read_ready`), the page
//! uses only the rows of every image (`image::written_on_any_image`), and nothing here asks for the
//! register map of the loaded image.

use crate::SECTOR;
use fat::{Cursor, Disk, Entry, Sector, Volume};
use fpgamap::image::{
    BLOCK, EXPECTED, HEADER_BYTES, ImageId, PAGE, SLOT_A_END, SLOT_B, header_erased, is_own_image,
};
use scope_core::crc::crc32;
use settings::update_file::Header;

/// Write attempts per slot.
pub const TRIES: u32 = 3;

/// What the user sees meanwhile, with a percentage each.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    CheckFile,
    WriteB,
    /// The one step a power cut makes unrepairable from the scope.
    WriteA,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WriteError {
    /// Refused before the flash saw a command: its content is unchanged.
    NotStarted,
    Failed,
}

/// The configuration flash with its battery gate and the screen.
pub trait ConfigFlash {
    fn crc(&mut self, address: u32, len: u32) -> u32;
    fn read(&mut self, address: u32, buf: &mut [u8]);
    /// Erase the 64 KiB block at `address`.
    fn erase(&mut self, address: u32) -> Result<(), WriteError>;
    /// Program `data`, inside one erased page.
    fn program(&mut self, address: u32, data: &[u8]) -> Result<(), WriteError>;
    /// The battery carries a flash write.
    fn battery_ok(&mut self) -> bool;
    fn show(&mut self, step: Step, percent: u32);
}

/// How the update ended. Only `Equal` and `Written` leave the right image in slot A.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Update {
    /// Slot A held the image already: nothing written.
    Equal,
    Written,
    /// The image of another app (id or map revision): nothing erased.
    WrongImage,
    /// Length, CRC-32 or image header are wrong, or the file cannot be read: nothing erased.
    Damaged,
    /// This start left slot A untouched; the next one tries again.
    BatteryLow,
    /// This start left slot A untouched.
    Failed,
    /// Slot A holds no image, after this start or an earlier one, with or without a usable file: only
    /// the running FPGA is left, the scope must stay on.
    SlotAOpen,
}

/// Slot A is without an image: its header is erased. A write that did not end leaves it so (`Part::write`); every whole
/// image has one, the factory's too. Not seen here: a wrong body under a header, a header cut off while it was written.
pub(crate) fn slot_a_open(flash: &mut impl ConfigFlash) -> bool {
    let mut head = [0; HEADER_BYTES];
    flash.read(0, &mut head);
    header_erased(&head)
}

/// The FPGA part of the file `entry`; `sector` is the transfer buffer.
pub(crate) fn update<D: Disk>(
    disk: &mut D,
    volume: &Volume,
    entry: &Entry,
    header: &Header,
    sector: &mut Sector,
    flash: &mut impl ConfigFlash,
) -> Update {
    let Some(fpga) = header.fpga else { return Update::Equal };
    if (ImageId { id: fpga.image_id, map_rev: fpga.map_rev }) != EXPECTED {
        return Update::WrongImage;
    }
    if fpga.len <= PAGE || fpga.len > SLOT_A_END || header.file_len() != entry.size {
        return Update::Damaged;
    }
    if flash.crc(0, fpga.len) == fpga.crc {
        return Update::Equal;
    }
    let mut part = Part {
        disk,
        volume,
        entry,
        at: header.fpga_offset(),
        len: fpga.len,
        crc: fpga.crc,
        sector,
        cursor: Cursor::default(),
    };
    if !part.is_whole(flash) {
        return Update::Damaged;
    }
    if !flash.battery_ok() {
        return Update::BatteryLow;
    }
    let mut head = [0; HEADER_BYTES];
    flash.read(SLOT_B, &mut head);
    if !is_own_image(&head) {
        if part.write(flash, SLOT_B, Step::WriteB) != Slot::Right {
            return Update::Failed;
        }
        // the write took its share of the battery
        if !flash.battery_ok() {
            return Update::BatteryLow;
        }
    }
    match part.write(flash, 0, Step::WriteA) {
        Slot::Right => Update::Written,
        Slot::Untouched => Update::Failed,
        Slot::Wrong => Update::SlotAOpen,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    Right,
    Untouched,
    Wrong,
}

struct Part<'a, D> {
    disk: &'a mut D,
    volume: &'a Volume,
    entry: &'a Entry,
    /// Offset in the file.
    at: u32,
    len: u32,
    crc: u32,
    sector: &'a mut Sector,
    /// Where the last `load` stopped in the chain: the file is only read here (no write of the drive in between).
    cursor: Cursor,
}

impl<D: Disk> Part<'_, D> {
    /// The bytes from `offset` on, one sector or the rest; None = the drive does not give them.
    fn load(&mut self, offset: u32) -> Option<&[u8]> {
        let n = (self.len - offset).min(SECTOR) as usize;
        let got = self.volume.read_from(
            self.disk,
            self.entry,
            self.at + offset,
            &mut self.sector[..n],
            &mut self.cursor,
        );
        matches!(got, Ok(g) if g == n).then_some(&self.sector[..n])
    }

    fn is_whole(&mut self, flash: &mut impl ConfigFlash) -> bool {
        let (len, mut crc) = (self.len, 0);
        for offset in (0..len).step_by(SECTOR as usize) {
            flash.show(Step::CheckFile, offset * 100 / len);
            let Some(bytes) = self.load(offset) else { return false };
            if offset == 0 && !bytes.first_chunk().is_some_and(is_own_image) {
                return false;
            }
            crc = crc32(crc, bytes);
        }
        crc == self.crc
    }

    fn write(&mut self, flash: &mut impl ConfigFlash, slot: u32, step: Step) -> Slot {
        let mut state = Slot::Untouched;
        for _ in 0..TRIES {
            match self.write_once(flash, slot, step) {
                Ok(()) if flash.crc(slot, self.len) == self.crc => return Slot::Right,
                Err(WriteError::NotStarted) => {}
                _ => state = Slot::Wrong,
            }
        }
        state
    }

    /// `NotStarted` only while nothing of the slot is erased by this attempt.
    fn write_once(
        &mut self,
        flash: &mut impl ConfigFlash,
        slot: u32,
        step: Step,
    ) -> Result<(), WriteError> {
        let len = self.len;
        flash.show(step, 0);
        flash.erase(slot)?;
        for block in (BLOCK..len).step_by(BLOCK as usize) {
            flash.erase(slot + block).map_err(|_| WriteError::Failed)?;
        }
        // the CRC of everything behind the header
        let mut body = 0;
        for offset in (0..len).step_by(SECTOR as usize) {
            flash.show(step, offset * 100 / len);
            let bytes = self.load(offset).ok_or(WriteError::Failed)?;
            let skip = if offset == 0 { HEADER_BYTES } else { 0 };
            body = crc32(body, &bytes[skip..]);
            for (page, data) in (offset..).step_by(PAGE as usize).zip(bytes.chunks(PAGE as usize)) {
                let skip = if page == 0 { HEADER_BYTES } else { 0 };
                flash
                    .program(slot + page + skip as u32, &data[skip..])
                    .map_err(|_| WriteError::Failed)?;
            }
        }
        if flash.crc(slot + HEADER_BYTES as u32, len - HEADER_BYTES as u32) != body {
            return Err(WriteError::Failed);
        }
        let bytes = self.load(0).ok_or(WriteError::Failed)?;
        flash.program(slot, &bytes[..HEADER_BYTES]).map_err(|_| WriteError::Failed)
    }
}
