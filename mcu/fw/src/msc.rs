//! USB mass storage = the SPI0 flash as one raw disk in the layout of the original firmware's
//! drive: block n = flash address n x 4096, no offset; FatFs drive `1:`. Every LBA is range-checked
//! and a block equal to the flash content is not rewritten.
//! SCSI over Bulk-Only (usbd-storage), one LUN, 2048 blocks of 4096 B = 8 MB.

use crate::gpio::PortA;
use crate::spi_flash::{SpiFlash, CAPACITY, SECTOR_SIZE};
use usb_device::bus::UsbBus;
use usb_device::UsbError;
use usbd_storage::subclass::scsi::{Scsi, ScsiCommand};
use usbd_storage::subclass::Command;
use usbd_storage::transport::bbb::{BulkOnly, BulkOnlyError};
use usbd_storage::transport::TransportError;

pub const BLOCK_SIZE: u32 = SECTOR_SIZE as u32;
pub const BLOCK_COUNT: u32 = CAPACITY / BLOCK_SIZE;

/// SCSI opcodes that arrive as `Unknown` and need no data phase: accepted without action (no cache, no media lock).
const OP_START_STOP_UNIT: u8 = 0x1B;
const OP_PREVENT_ALLOW_REMOVAL: u8 = 0x1E;
const OP_VERIFY_10: u8 = 0x2F;
const OP_SYNCHRONIZE_CACHE_10: u8 = 0x35;

/// Sense key / ASC (SPC-4 fixed format).
#[derive(Clone, Copy)]
struct Sense {
    key: u8,
    asc: u8,
}
const SENSE_NONE: Sense = Sense { key: 0x00, asc: 0x00 };
const SENSE_INVALID_OPCODE: Sense = Sense { key: 0x05, asc: 0x20 };
const SENSE_INVALID_FIELD: Sense = Sense { key: 0x05, asc: 0x24 };
const SENSE_LBA_OUT_OF_RANGE: Sense = Sense { key: 0x05, asc: 0x21 };
const SENSE_READ_ERROR: Sense = Sense { key: 0x03, asc: 0x11 };
const SENSE_WRITE_ERROR: Sense = Sense { key: 0x03, asc: 0x0C };
/// DATA PROTECT, WRITE PROTECTED: the PC's write would damage SYSTEM/TABLE.BIN, or an earlier one did (`TableGuard`).
#[cfg(table_guard)]
const SENSE_WRITE_PROTECTED: Sense = Sense { key: 0x07, asc: 0x27 };
/// NOT READY, MEDIUM NOT PRESENT: the SPI flash failed its ID check at start (answer, never leave the host hanging).
const SENSE_NO_MEDIUM: Sense = Sense { key: 0x02, asc: 0x3A };
/// UNIT ATTENTION, NOT READY TO READY CHANGE / MEDIUM MAY HAVE CHANGED: the firmware changed the FAT or a
/// directory (a new file) behind the host; the host drops its cached view instead of writing a stale FAT back later.
const SENSE_MEDIUM_CHANGED: Sense = Sense { key: 0x06, asc: 0x28 };

const INQUIRY: [u8; 36] = [
    0x00, // direct-access block device
    0x80, // removable
    0x04, // SPC-2
    0x02, // response data format 2
    31,   // additional length
    0x00, 0x00, 0x00, //
    b'o', b'w', b'o', b'n', b'r', b'e', b' ', b' ', // vendor (8)
    b'H', b'D', b'S', b'3', b'0', b'7', b'S', b' ', b'r', b'e', b's', b'c', b'u', b'e', b' ', b' ', // product (16)
    b'0', b'.', b'1', b' ', // revision (4)
];

type ScsiBbb<'a, B> = Scsi<BulkOnly<'a, B, &'a mut [u8]>>;
type ScsiCmd<'c, 'a, B> = Command<'c, ScsiCommand, ScsiBbb<'a, B>>;
type CmdResult = Result<(), TransportError<BulkOnlyError>>;

pub struct Disk<'b> {
    /// One block: read cache / write assembly buffer (a static: the stack guard is 1 KB).
    block: &'b mut [u8; SECTOR_SIZE],
    /// Block number held in `block` for reads (None after a write or an error).
    cached: Option<u32>,
    /// Bytes moved in the current READ/WRITE command.
    done: u32,
    sense: Sense,
    /// `medium_changed` was called: the next command other than INQUIRY / REQUEST SENSE fails with SENSE_MEDIUM_CHANGED.
    unit_attention: bool,
    /// `block` holds the status page's only good copy (a status write failed). Until a
    /// status write succeeds SCSI answers NOT READY / MEDIUM NOT PRESENT and `lend` refuses (FW RULE: no other user).
    held: bool,
    /// Counters for the CDC `STAT?` line.
    pub blocks_written: u32,
    pub blocks_skipped: u32,
    pub errors: u32,
    /// `blocks_written` as `take_host_write` last saw it.
    written_seen: u32,
    /// The guard of SYSTEM/TABLE.BIN against the PC's writes (the app only; None = the drive has none, writes pass).
    #[cfg(table_guard)]
    guard: Option<fat::TableGuard>,
    /// PC blocks the guard refused since start.
    #[cfg(table_guard)]
    pub table_refused: u32,
    /// The latch: after a refusal every PC write fails with SENSE_WRITE_PROTECTED until `arm_table_guard`.
    #[cfg(table_guard)]
    stopped: bool,
    /// The guard is to be found and armed at the next Configured, or at boot (`drive::table_guard_session`).
    #[cfg(table_guard)]
    replug: bool,
}

impl<'b> Disk<'b> {
    pub fn new(block: &'b mut [u8; SECTOR_SIZE]) -> Self {
        Disk { block, cached: None, done: 0, sense: SENSE_NONE, unit_attention: false, held: false, blocks_written: 0, blocks_skipped: 0, errors: 0, written_seen: 0,
            #[cfg(table_guard)] guard: None, #[cfg(table_guard)] table_refused: 0, #[cfg(table_guard)] stopped: false, #[cfg(table_guard)] replug: true }
    }

    /// Set the guard `find` found (None: writes pass) and clear the latch. Before the pull-up attaches the drive, and again
    /// before each later attach (`replug_due`).
    #[cfg(table_guard)]
    pub fn arm_table_guard(&mut self, guard: Option<fat::TableGuard>) {
        self.guard = guard;
        self.stopped = false;
        self.replug = false;
    }

    /// The guard after the app itself wrote the file. The latch stays: a PC that was refused still holds blocks of the drive
    /// as it wanted it.
    #[cfg(table_guard)]
    pub fn renew_table_guard(&mut self, guard: Option<fat::TableGuard>) {
        self.guard = guard;
    }

    /// The latch is set: every PC write fails until the guard is armed again.
    #[cfg(table_guard)]
    pub fn pc_writes_stopped(&self) -> bool {
        self.stopped
    }

    /// The bus is not Configured (cable out, bus reset, suspend): the drive attaches anew at the next Configured.
    #[cfg(table_guard)]
    pub fn unplugged(&mut self) {
        self.replug = true;
    }

    /// The bus is Configured again after `unplugged`: the guard is to be found and armed again (`drive::table_guard_session`).
    #[cfg(table_guard)]
    pub fn replug_due(&self) -> bool {
        self.replug
    }

    /// The USB host changed a flash block since the last call (a copy onto the drive): true once.
    pub fn take_host_write(&mut self) -> bool {
        core::mem::replace(&mut self.written_seen, self.blocks_written) != self.blocks_written
    }

    /// A READ/WRITE is between its first and its last data byte (REBOOT is refused then).
    pub fn busy(&self) -> bool {
        self.done != 0
    }

    /// Lend the block buffer to the other SPI0 user (settings save) while no READ/WRITE is in progress; the
    /// read cache is dropped (the flash may change under it). None = busy, try again on a later pass.
    pub fn lend<R>(&mut self, f: impl FnOnce(&mut [u8; SECTOR_SIZE]) -> R) -> Option<R> {
        if self.busy() || self.held {
            return None;
        }
        self.cached = None;
        Some(f(self.block))
    }

    /// Lend the block to the status page writer, also while held. `f` gets the block and `held` (the block
    /// still holds the copy of a failed write) and returns its result and the new `held`. Leaving held reports UNIT
    /// ATTENTION once (the host saw no medium). None = busy, try again on a later pass.
    pub fn lend_keep<R>(&mut self, f: impl FnOnce(&mut [u8; SECTOR_SIZE], bool) -> (R, bool)) -> Option<R> {
        if self.busy() {
            return None;
        }
        self.cached = None;
        let (r, held) = f(self.block, self.held);
        if self.held && !held {
            self.unit_attention = true;
        }
        self.held = held;
        Some(r)
    }

    /// The firmware changed the volume's structure (FAT / directory): report UNIT ATTENTION to the host once.
    pub fn medium_changed(&mut self) {
        self.cached = None;
        self.unit_attention = true;
    }

    /// Forget a command the transport dropped (bus reset, host recovery). Main calls it on every loop pass in
    /// which the command callback did not run, and whenever the device is not Configured.
    pub fn abort(&mut self) {
        self.done = 0;
        self.cached = None;
    }

    pub fn handle<B: UsbBus>(
        &mut self,
        mut cmd: ScsiCmd<'_, '_, B>,
        flash: Option<&SpiFlash>,
        port: &PortA,
        kick: &mut dyn FnMut(),
    ) -> CmdResult {
        let flash = match flash {
            Some(flash) if !self.held => flash,
            _ => return self.handle_no_medium(cmd),
        };
        if self.unit_attention && self.done == 0 && !matches!(cmd.kind, ScsiCommand::Inquiry { .. } | ScsiCommand::RequestSense { .. }) {
            self.unit_attention = false;
            return self.fail(cmd, SENSE_MEDIUM_CHANGED);
        }
        match cmd.kind {
            ScsiCommand::TestUnitReady => self.pass(cmd, 0),
            ScsiCommand::Inquiry { evpd, alloc_len, .. } => {
                if evpd {
                    return self.fail(cmd, SENSE_INVALID_FIELD);
                }
                self.reply(cmd, &INQUIRY, alloc_len as usize)
            }
            ScsiCommand::RequestSense { alloc_len, .. } => {
                let data = sense_data(self.sense);
                let len = data.len().min(alloc_len as usize);
                cmd.try_write_data_all(&data[..len])?;
                self.sense = SENSE_NONE;
                cmd.pass(len as u32);
                Ok(())
            }
            ScsiCommand::ModeSense6 { alloc_len, .. } => {
                // mode data length 3, medium type 0, no write protect, no block descriptors
                self.reply(cmd, &[3u8, 0, 0, 0], alloc_len as usize)
            }
            ScsiCommand::ModeSense10 { alloc_len, .. } => {
                self.reply(cmd, &[0u8, 6, 0, 0, 0, 0, 0, 0], alloc_len as usize)
            }
            ScsiCommand::ReadCapacity10 => {
                let mut data = [0u8; 8];
                data[..4].copy_from_slice(&(BLOCK_COUNT - 1).to_be_bytes());
                data[4..].copy_from_slice(&BLOCK_SIZE.to_be_bytes());
                self.reply(cmd, &data, data.len())
            }
            ScsiCommand::ReadCapacity16 { alloc_len } => {
                let mut data = [0u8; 32];
                data[4..8].copy_from_slice(&(BLOCK_COUNT - 1).to_be_bytes());
                data[8..12].copy_from_slice(&BLOCK_SIZE.to_be_bytes());
                self.reply(cmd, &data, alloc_len as usize)
            }
            ScsiCommand::ReadFormatCapacities { alloc_len } => {
                let mut data = [0u8; 12];
                data[3] = 8; // capacity list length
                data[4..8].copy_from_slice(&BLOCK_COUNT.to_be_bytes());
                data[8] = 0x02; // formatted media
                data[9..12].copy_from_slice(&BLOCK_SIZE.to_be_bytes()[1..]);
                self.reply(cmd, &data, alloc_len as usize)
            }
            ScsiCommand::Read { lba, len } => self.read_phase(cmd, flash, port, lba as u32, len as u32),
            ScsiCommand::Write { lba, len } => self.write_phase(cmd, flash, port, kick, lba as u32, len as u32),
            ScsiCommand::Unknown { cmd: opcode } => match opcode {
                OP_START_STOP_UNIT | OP_PREVENT_ALLOW_REMOVAL | OP_VERIFY_10 | OP_SYNCHRONIZE_CACHE_10 => self.pass(cmd, 0),
                _ => self.fail(cmd, SENSE_INVALID_OPCODE),
            },
            // ScsiCommand is #[non_exhaustive]
            _ => self.fail(cmd, SENSE_INVALID_OPCODE),
        }
    }

    /// No flash, or the block is held: INQUIRY and REQUEST SENSE answer, everything else fails with NOT READY.
    fn handle_no_medium<B: UsbBus>(&mut self, mut cmd: ScsiCmd<'_, '_, B>) -> CmdResult {
        match cmd.kind {
            ScsiCommand::Inquiry { evpd: false, alloc_len, .. } => {
                self.reply(cmd, &INQUIRY, alloc_len as usize)
            }
            ScsiCommand::RequestSense { alloc_len, .. } => {
                let data = sense_data(SENSE_NO_MEDIUM);
                let len = data.len().min(alloc_len as usize);
                cmd.try_write_data_all(&data[..len])?;
                cmd.pass(len as u32);
                Ok(())
            }
            _ => self.fail(cmd, SENSE_NO_MEDIUM),
        }
    }

    /// Send `data` (at most the host's allocation length) in the data phase, then pass with the byte count.
    fn reply<B: UsbBus>(&mut self, mut cmd: ScsiCmd<'_, '_, B>, data: &[u8], alloc_len: usize) -> CmdResult {
        let len = data.len().min(alloc_len);
        cmd.try_write_data_all(&data[..len])?;
        self.pass(cmd, len as u32)
    }

    /// READ(10/16): one block per call from flash to the host.
    fn read_phase<B: UsbBus>(&mut self, mut cmd: ScsiCmd<'_, '_, B>, flash: &SpiFlash, port: &PortA, lba: u32, len: u32) -> CmdResult {
        if !in_range(lba, len) {
            return self.fail(cmd, SENSE_LBA_OUT_OF_RANGE);
        }
        let total = len * BLOCK_SIZE;
        if self.done < total {
            let block = lba + self.done / BLOCK_SIZE;
            if self.cached != Some(block) {
                if flash.read(port, block * BLOCK_SIZE, &mut self.block[..]).is_err() {
                    return self.fail(cmd, SENSE_READ_ERROR);
                }
                self.cached = Some(block);
            }
            let offset = (self.done % BLOCK_SIZE) as usize;
            let count = cmd.write_data(&self.block[offset..])?;
            self.done += count as u32;
        }
        if self.done >= total {
            let done = self.done;
            return self.pass(cmd, done);
        }
        Ok(())
    }

    /// WRITE(10/16): one block per call from the host to flash (sector rewrite only when it differs). Cold (memory.x): a
    /// block takes a flash erase, and the guard hook's bytes stay out of the hot zone.
    #[cfg_attr(table_guard, inline(never))]
    fn write_phase<B: UsbBus>(&mut self, mut cmd: ScsiCmd<'_, '_, B>, flash: &SpiFlash, port: &PortA, kick: &mut dyn FnMut(), lba: u32, len: u32) -> CmdResult {
        if !in_range(lba, len) {
            return self.fail(cmd, SENSE_LBA_OUT_OF_RANGE);
        }
        let total = len * BLOCK_SIZE;
        if self.done < total {
            self.cached = None;
            let offset = (self.done % BLOCK_SIZE) as usize;
            let count = match cmd.read_data(&mut self.block[offset..]) {
                Ok(count) => count,
                // safety net: the transport left the data phase with bytes undrained -> visible error.
                Err(TransportError::Error(BulkOnlyError::InvalidState)) => return self.fail(cmd, SENSE_WRITE_ERROR),
                Err(error) => return Err(error),
            };
            self.done += count as u32;
            if count > 0 && self.done % BLOCK_SIZE == 0 {
                let address = (lba + self.done / BLOCK_SIZE - 1) * BLOCK_SIZE;
                #[cfg(table_guard)]
                if let Err(sense) = self.write_block(flash, port, kick, address) {
                    return self.fail(cmd, sense);
                }
                // the bootloader (no guard): the one inline body it always had, so its image does not change
                #[cfg(not(table_guard))]
                match flash.equals(port, address, &self.block[..]) {
                    Ok(true) => self.blocks_skipped += 1,
                    Ok(false) => {
                        // write_sector reads the sector back (FlashError::Verify on a mismatch).
                        if flash.write_sector(port, address, &self.block[..], kick).is_err() {
                            return self.fail(cmd, SENSE_WRITE_ERROR);
                        }
                        self.blocks_written += 1;
                    }
                    Err(_) => return self.fail(cmd, SENSE_WRITE_ERROR),
                }
            }
        }
        if self.done >= total {
            let done = self.done;
            return self.pass(cmd, done);
        }
        // no status yet -> WouldBlock makes poll_command skip its trailing transport poll, so OUT
        // packets are read only by device.poll(), which this callback always follows in the same pass (the
        // transport leaves the data phase when the last packet is READ, not drained).
        Err(TransportError::Usb(UsbError::WouldBlock))
    }

    /// One PC block (`self.block`) to flash `address`. Equal to the flash: skipped. Differing: the guard judges it (a refusal
    /// sets the latch), then `write_sector` (reads the sector back: FlashError::Verify on a mismatch). After a refusal
    /// every PC block fails with SENSE_WRITE_PROTECTED, before any flash access, until the guard is armed again.
    #[cfg(table_guard)]
    fn write_block(&mut self, flash: &SpiFlash, port: &PortA, kick: &mut dyn FnMut(), address: u32) -> Result<(), Sense> {
        #[cfg(table_guard)]
        if self.stopped {
            return Err(SENSE_WRITE_PROTECTED);
        }
        match flash.equals(port, address, &self.block[..]) {
            Ok(true) => self.blocks_skipped += 1,
            Ok(false) => {
                #[cfg(table_guard)]
                if !self.table_pass(flash, port, address) {
                    return Err(SENSE_WRITE_PROTECTED);
                }
                if flash.write_sector(port, address, &self.block[..], kick).is_err() {
                    return Err(SENSE_WRITE_ERROR);
                }
                self.blocks_written += 1;
            }
            Err(_) => return Err(SENSE_WRITE_ERROR),
        }
        Ok(())
    }

    /// The block in `self.block` differs from the flash: the guard lets it pass, or refuses it, counts it and sets the latch.
    /// No guard: it passes. A failed flash read in the guard refuses (TableGuard::check).
    #[cfg(table_guard)]
    #[inline(always)] // `check` has its own frame (inline(never)); write_phase is cold
    fn table_pass(&mut self, flash: &SpiFlash, port: &PortA, address: u32) -> bool {
        let Some(guard) = &self.guard else { return true };
        let mut read = |at: u32, buf: &mut [u8]| flash.read(port, at, buf).is_ok();
        if guard.check(address / BLOCK_SIZE, &*self.block, &mut read) == fat::Verdict::Pass {
            return true;
        }
        self.table_refused += 1;
        self.stopped = true;
        false
    }

    fn pass<B: UsbBus>(&mut self, cmd: ScsiCmd<'_, '_, B>, bytes: u32) -> CmdResult {
        self.done = 0;
        self.sense = SENSE_NONE;
        cmd.pass(bytes);
        Ok(())
    }

    fn fail<B: UsbBus>(&mut self, cmd: ScsiCmd<'_, '_, B>, sense: Sense) -> CmdResult {
        let done = self.done;
        self.done = 0;
        self.cached = None;
        self.sense = sense;
        if sense.key == SENSE_READ_ERROR.key {
            self.errors += 1;
        }
        cmd.fail(done);
        Ok(())
    }
}

/// The 18-byte fixed-format REQUEST SENSE reply: current error, the key, additional length 10, the ASC.
fn sense_data(sense: Sense) -> [u8; 18] {
    [0x70, 0, sense.key, 0, 0, 0, 0, 10, 0, 0, 0, 0, sense.asc, 0, 0, 0, 0, 0]
}

fn in_range(lba: u32, len: u32) -> bool {
    lba.checked_add(len).is_some_and(|end| end <= BLOCK_COUNT)
}

/// The auto power-off waits for a running READ/WRITE.
impl crate::task::Task for Disk<'_> {
    fn busy(&self) -> bool {
        Disk::busy(self)
    }
}

#[cfg(all(test, table_guard))]
#[path = "msc_tests.rs"]
mod tests;
