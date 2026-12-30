//! USB mass storage = the user drive as one raw disk in the layout of the original firmware's
//! drive: block n = drive address n x 4096, no offset; FatFs drive `1:`. Every LBA is range-checked
//! and a block equal to the drive's content is not rewritten.
//! SCSI over Bulk-Only (usbmsc), one LUN. The memory behind it is a `BlockDevice`.
#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

use fat::{SECTOR, Sector};
use usb_device::UsbError;
use usb_device::bus::UsbBus;
use usb_device::device::UsbDeviceState;
use usbmsc::subclass::Command;
use usbmsc::subclass::scsi::{Scsi, ScsiCommand};
use usbmsc::transport::TransportError;
use usbmsc::transport::bbb::{BulkOnly, BulkOnlyError};

mod cold;
mod mount;
use mount::BusPhase;
pub use mount::Mount;

/// The memory the PC sees as a disk; addresses are in bytes. It is given to each call, as the
/// firmware's own file accesses use the same memory between two commands.
pub trait BlockDevice {
    type Error;
    /// Size of the disk in blocks of `BLOCK_SIZE`.
    const BLOCK_COUNT: u32;
    fn read(&mut self, address: u32, buf: &mut [u8]) -> Result<(), Self::Error>;
    /// True when the memory at `address` already holds `data`.
    fn equals(&mut self, address: u32, data: &Sector) -> Result<bool, Self::Error>;
    /// Replace one sector. Ok only when the memory holds `data` then.
    fn write_sector(&mut self, address: u32, data: &Sector) -> Result<(), Self::Error>;
}

pub const BLOCK_SIZE: u32 = SECTOR as u32;

/// SCSI opcodes that arrive as `Unknown` and need no data phase: accepted without action (no cache,
/// no media lock).
const OP_START_STOP_UNIT: u8 = 0x1B;
const OP_VERIFY_10: u8 = 0x2F;
const OP_SYNCHRONIZE_CACHE_10: u8 = 0x35;

/// Sense key / ASC (SPC-4 fixed format).
#[derive(Clone, Copy)]
pub struct Sense {
    pub key: u8,
    pub asc: u8,
}
const SENSE_NONE: Sense = Sense { key: 0x00, asc: 0x00 };
const SENSE_INVALID_OPCODE: Sense = Sense { key: 0x05, asc: 0x20 };
const SENSE_INVALID_FIELD: Sense = Sense { key: 0x05, asc: 0x24 };
pub const SENSE_LBA_OUT_OF_RANGE: Sense = Sense { key: 0x05, asc: 0x21 };
/// Sense key MEDIUM ERROR: the read and the write error below carry it; `errors` counts it.
const KEY_MEDIUM_ERROR: u8 = 0x03;
const SENSE_READ_ERROR: Sense = Sense { key: KEY_MEDIUM_ERROR, asc: 0x11 };
const SENSE_WRITE_ERROR: Sense = Sense { key: KEY_MEDIUM_ERROR, asc: 0x0C };
/// DATA PROTECT, WRITE PROTECTED: the PC's write would damage SYSTEM/TABLE.BIN, or an earlier one
/// did (`TableGuard`).
const SENSE_WRITE_PROTECTED: Sense = Sense { key: 0x07, asc: 0x27 };
/// ABORTED COMMAND: the bus stopped inside the command. A PC sends the whole command again (Linux:
/// scsi_check_sense retries this key; not measured).
const SENSE_ABORTED: Sense = Sense { key: 0x0B, asc: 0x00 };
/// NOT READY, MEDIUM NOT PRESENT: the SPI flash failed its ID check at start (answer, never leave
/// the host hanging).
const SENSE_NO_MEDIUM: Sense = Sense { key: 0x02, asc: 0x3A };
/// UNIT ATTENTION, NOT READY TO READY CHANGE / MEDIUM MAY HAVE CHANGED: the firmware changed the
/// FAT or a directory (a new file) behind the host. As a one-shot signal it does NOT make a Linux
/// mount drop its cached FAT and directory (measured on the unit: the media poll takes it, the next
/// PC write puts the stale FAT back). The rule that protects the file is `fat::SessionGuard`
/// (`Disk::mount`): while the mount is stale every PC WRITE fails with this sense.
const SENSE_MEDIUM_CHANGED: Sense = Sense { key: 0x06, asc: 0x28 };

/// The INQUIRY data without the product.
const INQUIRY: [u8; 36] = [
    0x00, // direct-access block device
    0x80, // removable
    0x04, // SPC-2
    0x02, // response data format 2
    31,   // additional length
    0x00, 0x00, 0x00, //
    b'R', b'e', b':', b'O', b'W', b'O', b'N', b' ', // vendor (8)
    b' ', b' ', b' ', b' ', b' ', b' ', b' ', b' ', b' ', b' ', b' ', b' ', b' ', b' ', b' ',
    b' ', // product (16)
    b'0', b'.', b'1', b' ', // revision (4)
];

/// The INQUIRY data with `product`, which is cut at the end of its field.
fn inquiry(product: &str) -> [u8; 36] {
    let mut data = INQUIRY;
    data[16..32].iter_mut().zip(product.bytes()).for_each(|(to, from)| *to = from);
    data
}

/// `Drive::pending` bits for `Disk::after_access`.
pub const CHANGED: u8 = 1;
pub const META: u8 = 2;

pub type ScsiBbb<'a, B> = Scsi<BulkOnly<'a, B, &'a mut [u8]>>;
type ScsiCmd<'c, 'a, B> = Command<'c, ScsiCommand, ScsiBbb<'a, B>>;
type CmdResult = Result<(), TransportError<BulkOnlyError>>;

pub struct Disk<'b> {
    /// One block: read cache / write assembly buffer (a static: the stack guard is 1 KB).
    block: &'b mut Sector,
    /// The name of this scope's model: the PC shows it as the name of the drive.
    product: &'static str,
    /// Block number held in `block` for reads (None after a write or an error).
    cached: Option<u32>,
    /// Bytes moved in the current READ/WRITE command.
    done: u32,
    sense: Sense,
    /// `medium_changed` was called: the next command other than INQUIRY / REQUEST SENSE fails with
    /// SENSE_MEDIUM_CHANGED.
    pub unit_attention: bool,
    /// `block` holds the status page's only good copy (a status write failed). Until a status write
    /// succeeds SCSI answers NOT READY / MEDIUM NOT PRESENT and `lend` refuses (no other user).
    held: bool,
    /// Counters for the CDC `STAT?` line. `blocks_written` counts every block whose flash write
    /// began, a failed one too (`errors` counts that as well): the drive has changed.
    blocks_written: u32,
    blocks_skipped: u32,
    pub errors: u32,
    /// `blocks_written` as `take_host_write` last saw it.
    written_seen: u32,
    /// The guard of SYSTEM/TABLE.BIN against the PC's writes (None = the drive has none, writes
    /// pass).
    guard: Option<fat::TableGuard>,
    /// PC blocks the guard refused since start.
    pub table_refused: u32,
    /// The latch: after a refusal every PC write fails with SENSE_WRITE_PROTECTED until the PC's
    /// view of the drive ends: power-up (`new`), PREVENT ALLOW with prevent = 0 (`prevent_allow`)
    /// or a replug (`bus_state`), the events that clear `mount.guard`. A bus reset or a new
    /// Configured alone does not (the PC keeps its half-written FAT / directory view).
    stopped: bool,
    /// The unsafe drive (`serve_unprotected`): until the restart the PC alone uses the flash. Every
    /// write of it passes, and a firmware file access finds no drive (fw `Drive::new`).
    unprotected: bool,
    /// The bus is not Configured (`unplugged`): a held command fails once, and the guard is to
    /// be found and armed at the next Configured, at boot or after the host closed the disk
    /// (`prevent_allow`) (fw `drive::table_guard_session`). `arm_table_guard` ends it.
    replug: bool,
    /// `flush_abort` took the block from a running READ / WRITE: the bytes `done` had moved (0 =
    /// none taken). The transport still holds that command, `handle` fails it once.
    flushed: u32,
    /// The stale-mount rule (session / stale) and its counters.
    pub mount: Mount,
}

impl<'b> Disk<'b> {
    #[inline]
    pub fn new(block: &'b mut Sector, product: &'static str) -> Self {
        Disk {
            block,
            product,
            cached: None,
            done: 0,
            sense: SENSE_NONE,
            unit_attention: false,
            held: false,
            blocks_written: 0,
            blocks_skipped: 0,
            errors: 0,
            written_seen: 0,
            replug: true,
            guard: None,
            table_refused: 0,
            stopped: false,
            unprotected: false,
            flushed: 0,
            mount: Mount::default(),
        }
    }

    /// Set the guard `find` found (None: writes pass); commands run again. Before the pull-up
    /// attaches the drive, and again before each later attach (`replug_due`). The latch `stopped`
    /// is not touched: it ends with the PC's session, not with an attach.
    #[inline]
    pub fn arm_table_guard(&mut self, guard: Option<fat::TableGuard>) {
        self.guard = guard;
        self.replug = false;
    }

    /// Give the whole flash to the PC until the restart: no guard, no latch, no stale mount. While
    /// the pull-up is off: the PC's session has ended, so nothing of it is left to protect.
    pub fn serve_unprotected(&mut self) {
        self.unprotected = true;
        self.guard = None;
        self.stopped = false;
        self.mount.guard.clear();
        self.unplugged();
    }

    /// `serve_unprotected` ran: the firmware keeps off the flash.
    #[inline]
    pub fn is_unprotected(&self) -> bool {
        self.unprotected
    }

    /// The latch is set: every PC write fails until the PC's session ends (ALLOW, replug).
    #[inline]
    pub fn pc_writes_stopped(&self) -> bool {
        self.stopped
    }

    /// The bus is not Configured (cable out, bus reset, suspend): the drive attaches anew at the
    /// next Configured.
    #[inline]
    pub fn unplugged(&mut self) {
        self.replug = true;
    }

    /// Set by `unplugged` and `prevent_allow`: the guard is to be found and armed again
    /// (fw `drive::table_guard_session`).
    #[inline]
    pub fn replug_due(&self) -> bool {
        self.replug
    }

    /// What a firmware file access changed (`Drive::lend`, `pending` = CHANGED | META): the
    /// structure (UNIT ATTENTION to the host once) and / or metadata below the data start (the
    /// stale-mount rule).
    pub fn after_access(&mut self, pending: u8) {
        if pending & CHANGED != 0 {
            self.medium_changed();
        }
        if pending & META != 0 {
            self.mount.guard.fw_meta_write();
        }
    }

    /// Drive address where the data area of the mounted volume starts
    /// (fw `drive::table_guard_session`, at each attach and after each ALLOW).
    #[inline]
    pub fn set_data_start(&mut self, address: u32) {
        self.mount.data_start = address;
    }

    /// The data start for `Drive::new` (0 = not read yet).
    #[inline]
    pub fn data_start(&self) -> u32 {
        self.mount.data_start
    }

    /// The bus state after each `UsbDevice::poll`. A pulled cable sends no ALLOW: it is a Suspend
    /// that a bus reset ends, and then the host's session is over. The bus driver reports one event
    /// per poll and a wake-up before a reset, so that reset shows as Suspend, Configured, Default
    /// or as Suspend, Default. A Suspend that ends in Configured and stays there is a PC that
    /// slept: it goes on with its mount and its cached FAT, so nothing is cleared.
    /// Limit: a PC that resets the bus at its wake-up looks like a replug, so a mount it kept is
    /// not refused then.
    #[inline(never)]
    pub fn bus_state(&mut self, state: UsbDeviceState) {
        let last = self.mount.bus;
        self.mount.bus = match state {
            UsbDeviceState::Suspend => BusPhase::Suspended,
            UsbDeviceState::Configured if last == BusPhase::Suspended => BusPhase::Woken,
            UsbDeviceState::Configured => BusPhase::Running,
            UsbDeviceState::Default | UsbDeviceState::Addressed => {
                if last != BusPhase::Running {
                    self.mount.guard.clear();
                    self.stopped = false;
                }
                BusPhase::Running
            }
        };
    }

    /// PREVENT ALLOW MEDIUM REMOVAL: prevent = 0 means the host closed the disk and dropped its
    /// cache, so it ends the stale mount. The host may have moved the volume: the data start and
    /// the guard are read again before its next command.
    #[inline(never)]
    pub fn prevent_allow(&mut self, prevent: bool) {
        if !prevent {
            self.mount.guard.clear();
            self.stopped = false;
            self.replug = true;
        }
    }

    /// A PC READ begins: a host has the drive open. A read never clears the stale state.
    #[inline]
    pub fn begin_read(&mut self) {
        self.mount.guard.host_io();
    }

    /// A PC WRITE begins (before its first data byte): false = refuse it with SENSE_MEDIUM_CHANGED,
    /// the mount is stale.
    #[inline(never)]
    pub fn begin_write(&mut self) -> bool {
        self.mount.guard.host_io();
        let allowed = self.mount.guard.write_allowed();
        self.mount.refused += u32::from(!allowed);
        allowed
    }

    /// Host block writes so far (see the field).
    #[inline]
    pub fn blocks_written(&self) -> u32 {
        self.blocks_written
    }

    /// Host block writes that found the flash equal and wrote nothing.
    #[inline]
    pub fn blocks_skipped(&self) -> u32 {
        self.blocks_skipped
    }

    /// Test double of a PC write that changed one flash block.
    #[cfg(feature = "test-support")]
    pub fn count_host_write(&mut self) {
        self.blocks_written += 1;
    }

    /// Test double: a READ/WRITE is (not) in progress, so `busy` / `lend` / `lend_keep` behave as
    /// during (after) a host transfer.
    #[cfg(feature = "test-support")]
    pub fn host_set_busy(&mut self, busy: bool) {
        self.done = u32::from(busy);
    }

    /// The USB host changed a flash block since the last call (a copy onto the drive): true once.
    #[inline]
    pub fn take_host_write(&mut self) -> bool {
        core::mem::replace(&mut self.written_seen, self.blocks_written) != self.blocks_written
    }

    /// A READ/WRITE is between its first and its last data byte (REBOOT is refused then).
    #[inline]
    pub fn busy(&self) -> bool {
        self.done != 0
    }

    /// Lend the block buffer to the other SPI0 user (settings save) while no READ/WRITE is in
    /// progress; the read cache is dropped (the flash may change under it). None = busy, try again
    /// on a later pass.
    #[inline(never)] // one copy for every file access
    pub fn lend(&mut self) -> Option<&mut Sector> {
        if self.busy() || self.held {
            return None;
        }
        self.cached = None;
        Some(self.block)
    }

    /// Lend the block to the status page writer, also while held. `f` gets the block and `held`
    /// (the block still holds the copy of a failed write) and returns its result and the new
    /// `held`. Leaving held reports UNIT ATTENTION once (the host saw no medium). None = busy, try
    /// again on a later pass.
    pub fn lend_keep<R>(&mut self, f: impl FnOnce(&mut Sector, bool) -> (R, bool)) -> Option<R> {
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

    /// The firmware changed the volume's structure (FAT / directory): report UNIT ATTENTION to the
    /// host once.
    #[inline]
    pub fn medium_changed(&mut self) {
        self.cached = None;
        self.unit_attention = true;
    }

    /// Forget a command the transport dropped (bus reset, host recovery). Main calls it on every
    /// loop pass in which the command callback did not run, and whenever the device is not
    /// Configured.
    #[inline]
    pub fn abort(&mut self) {
        self.flushed = 0;
        self.done = 0;
        self.cached = None;
    }

    /// The power-off / reboot flush needs the block now while the unit stays powered: a READ /
    /// WRITE that has begun gives it up (`done` = 0, the drive is free) and `handle` fails it once
    /// with SENSE_ABORTED at its next data, reporting the bytes moved. Unlike `abort` the transport
    /// still holds that command, so its place must not be forgotten: the rest of a WRITE would go
    /// to the command's first block. Repeated flushes change nothing more.
    #[inline]
    pub fn flush_abort(&mut self) {
        // never both: the next `handle` fails a flushed command before it moves data
        self.flushed |= core::mem::take(&mut self.done);
    }

    /// One step of the command the transport holds, at most one block. `device` = None: the memory
    /// failed its check at start.
    pub fn handle<B: UsbBus, D: BlockDevice>(
        &mut self,
        cmd: ScsiCmd<'_, '_, B>,
        device: Option<&mut D>,
    ) -> CmdResult {
        // The bus left Configured (suspend) inside this command, which the transport keeps: it
        // fails here, once, instead of holding the block (`busy`) while the PC sleeps or the cable
        // is out. After the resume the transport drops the rest of the data and sends the failed
        // status; same for a command whose block a power-off flush took (`flush_abort`).
        if self.replug || self.flushed != 0 {
            return self.fail(cmd, SENSE_ABORTED);
        }
        let device = device.filter(|_| !self.held);
        if let ScsiCommand::RequestSense { alloc_len, .. } = cmd.kind {
            return self.request_sense(cmd, device.is_some(), alloc_len as usize);
        }
        let Some(device) = device else { return self.handle_no_medium(cmd) };
        // ALLOW (prevent = 0): the host closed the disk and dropped its cache, so the stale mount
        // ends even if the one-shot UNIT ATTENTION fails this command (the host ignores the
        // answer).
        if let ScsiCommand::PreventAllowRemoval { prevent } = cmd.kind {
            self.prevent_allow(prevent);
        }
        if self.unit_attention && self.done == 0 && !matches!(cmd.kind, ScsiCommand::Inquiry { .. })
        {
            self.unit_attention = false;
            return self.fail(cmd, SENSE_MEDIUM_CHANGED);
        }
        match cmd.kind {
            ScsiCommand::Inquiry { evpd, alloc_len, .. } => {
                if evpd {
                    return self.fail(cmd, SENSE_INVALID_FIELD);
                }
                self.reply(cmd, &inquiry(self.product), alloc_len as usize)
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
                data[..4].copy_from_slice(&(D::BLOCK_COUNT - 1).to_be_bytes());
                data[4..].copy_from_slice(&BLOCK_SIZE.to_be_bytes());
                self.reply(cmd, &data, data.len())
            }
            ScsiCommand::ReadCapacity16 { alloc_len } => {
                let mut data = [0u8; 32];
                data[4..8].copy_from_slice(&(D::BLOCK_COUNT - 1).to_be_bytes());
                data[8..12].copy_from_slice(&BLOCK_SIZE.to_be_bytes());
                self.reply(cmd, &data, alloc_len as usize)
            }
            ScsiCommand::ReadFormatCapacities { alloc_len } => {
                let mut data = [0u8; 12];
                data[3] = 8; // capacity list length
                data[4..8].copy_from_slice(&D::BLOCK_COUNT.to_be_bytes());
                data[8] = 0x02; // formatted media
                data[9..12].copy_from_slice(&BLOCK_SIZE.to_be_bytes()[1..]);
                self.reply(cmd, &data, alloc_len as usize)
            }
            ScsiCommand::Read { lba, len } => self.read_phase(cmd, device, lba, u32::from(len)),
            ScsiCommand::Write { lba, len } => self.write_phase(cmd, device, lba, u32::from(len)),
            // TestUnitReady: ready. PreventAllowRemoval: accepted without action; its bit is read
            // before (`prevent_allow`)
            ScsiCommand::TestUnitReady | ScsiCommand::PreventAllowRemoval { .. } => {
                self.pass(cmd, 0)
            }
            ScsiCommand::Unknown { cmd: opcode } => self.no_op(cmd, opcode),
            // ScsiCommand is #[non_exhaustive]
            _ => self.fail(cmd, SENSE_INVALID_OPCODE),
        }
    }

    /// The opcodes the drive accepts without action; every other one fails.
    #[inline(always)] // one caller
    fn no_op<B: UsbBus>(&mut self, cmd: ScsiCmd<'_, '_, B>, opcode: u8) -> CmdResult {
        match opcode {
            // BYTCHK: the host sends data to compare with the drive, which the drive does not do.
            OP_VERIFY_10 if cmd.takes_host_data() => self.fail(cmd, SENSE_INVALID_FIELD),
            OP_START_STOP_UNIT | OP_VERIFY_10 | OP_SYNCHRONIZE_CACHE_10 => self.pass(cmd, 0),
            _ => self.fail(cmd, SENSE_INVALID_OPCODE),
        }
    }

    /// REQUEST SENSE: why the last command failed, told once. Without a medium the answer is NOT
    /// READY and the stored reason stays.
    fn request_sense<B: UsbBus>(
        &mut self,
        mut cmd: ScsiCmd<'_, '_, B>,
        medium: bool,
        alloc_len: usize,
    ) -> CmdResult {
        let sense =
            if medium { core::mem::replace(&mut self.sense, SENSE_NONE) } else { SENSE_NO_MEDIUM };
        let data = sense_data(sense);
        let len = data.len().min(alloc_len);
        if let Err(error) = cmd.try_write_data_all(&data[..len]) {
            return self.unfit(cmd, error);
        }
        cmd.pass(len as u32);
        Ok(())
    }

    /// No memory, or the block is held: INQUIRY answers (`handle` answered REQUEST SENSE),
    /// everything else fails with NOT READY.
    fn handle_no_medium<B: UsbBus>(&mut self, cmd: ScsiCmd<'_, '_, B>) -> CmdResult {
        match cmd.kind {
            ScsiCommand::Inquiry { evpd: false, alloc_len, .. } => {
                self.reply(cmd, &inquiry(self.product), alloc_len as usize)
            }
            _ => self.fail(cmd, SENSE_NO_MEDIUM),
        }
    }

    /// Send `data` (at most the host's allocation length) in the data phase, then pass with the
    /// byte count.
    fn reply<B: UsbBus>(
        &mut self,
        mut cmd: ScsiCmd<'_, '_, B>,
        data: &[u8],
        alloc_len: usize,
    ) -> CmdResult {
        let len = data.len().min(alloc_len);
        if let Err(error) = cmd.try_write_data_all(&data[..len]) {
            return self.unfit(cmd, error);
        }
        self.pass(cmd, len as u32)
    }

    /// The data for the host does not fit the length or the direction it announced: the command
    /// ends with an error, so the host goes on and the drive is free.
    fn unfit<B: UsbBus>(
        &mut self,
        cmd: ScsiCmd<'_, '_, B>,
        _: TransportError<BulkOnlyError>,
    ) -> CmdResult {
        self.fail(cmd, SENSE_INVALID_FIELD)
    }

    /// READ(10/16): one block per call from the memory to the host.
    fn read_phase<B: UsbBus, D: BlockDevice>(
        &mut self,
        mut cmd: ScsiCmd<'_, '_, B>,
        device: &mut D,
        lba: u32,
        len: u32,
    ) -> CmdResult {
        if !in_range::<D>(lba, len) {
            return self.fail(cmd, SENSE_LBA_OUT_OF_RANGE);
        }
        if self.done == 0 {
            self.begin_read();
        }
        let total = len * BLOCK_SIZE;
        if self.done < total {
            let block = lba + self.done / BLOCK_SIZE;
            if self.cached != Some(block) {
                if device.read(block * BLOCK_SIZE, &mut self.block[..]).is_err() {
                    return self.fail(cmd, SENSE_READ_ERROR);
                }
                self.cached = Some(block);
            }
            let offset = (self.done % BLOCK_SIZE) as usize;
            let count = match cmd.write_data(&self.block[offset..]) {
                Ok(count) => count,
                Err(error) => return self.unfit(cmd, error),
            };
            self.done += count as u32;
        }
        if self.done >= total {
            let done = self.done;
            return self.pass(cmd, done);
        }
        Ok(())
    }

    /// One PC block (`self.block`) to drive `address`. Equal to the drive: skipped. Differing: the
    /// guard judges it (a refusal sets the latch), then `write_sector`. After a refusal every PC
    /// block fails with SENSE_WRITE_PROTECTED, before any access to the memory, until the PC's
    /// session ends (`stopped`).
    #[inline]
    fn write_block<D: BlockDevice>(&mut self, device: &mut D, address: u32) -> Result<(), Sense> {
        if self.stopped {
            return Err(SENSE_WRITE_PROTECTED);
        }
        match device.equals(address, self.block) {
            Ok(true) => self.blocks_skipped += 1,
            Ok(false) => {
                if !self.table_pass(device, address) {
                    return Err(SENSE_WRITE_PROTECTED);
                }
                // before the write: a failed one has erased the sector
                self.blocks_written += 1;
                if device.write_sector(address, self.block).is_err() {
                    return Err(SENSE_WRITE_ERROR);
                }
            }
            Err(_) => return Err(SENSE_WRITE_ERROR),
        }
        Ok(())
    }

    /// The block in `self.block` differs from the flash: the guard lets it pass, or refuses it,
    /// counts it and sets the latch. No guard: it passes. A failed flash read in the guard refuses
    /// (TableGuard::check).
    #[inline(always)] // `check` has its own frame (inline(never)); write_phase is cold
    fn table_pass<D: BlockDevice>(&mut self, device: &mut D, address: u32) -> bool {
        let Some(guard) = &self.guard else { return true };
        let mut read = |at: u32, buf: &mut [u8]| device.read(at, buf).is_ok();
        if guard.check(address, &*self.block, &mut read) == fat::Verdict::Pass {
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
        // a flush took the bytes moved (`flush_abort`)
        let done = self.done + core::mem::take(&mut self.flushed);
        self.done = 0;
        self.cached = None;
        self.sense = sense;
        if sense.key == KEY_MEDIUM_ERROR {
            self.errors += 1;
        }
        cmd.fail(done);
        Ok(())
    }
}

/// The 18-byte fixed-format REQUEST SENSE reply: current error, the key, additional length 10, the
/// ASC.
#[inline]
fn sense_data(sense: Sense) -> [u8; 18] {
    [0x70, 0, sense.key, 0, 0, 0, 0, 10, 0, 0, 0, 0, sense.asc, 0, 0, 0, 0, 0]
}

#[inline]
fn in_range<D: BlockDevice>(lba: u32, len: u32) -> bool {
    lba.checked_add(len).is_some_and(|end| end <= D::BLOCK_COUNT)
}

/// What the host tests here and in `fw` reach inside the drive.
#[cfg(any(test, feature = "test-support"))]
impl Disk<'_> {
    /// `write_block` as `write_phase` calls it, for one whole block the PC sent.
    pub fn write_pc_block<D: BlockDevice>(
        &mut self,
        device: &mut D,
        address: u32,
        bytes: &[u8],
    ) -> Result<(), Sense> {
        self.block.copy_from_slice(bytes);
        self.write_block(device, address)
    }

    /// The scope saves a file: its own access to the drive, with a write of metadata.
    pub fn firmware_saves(&mut self) {
        self.mount.guard.host_io();
        self.mount.guard.fw_meta_write();
    }

    /// The scope saves a file: a write of metadata, whether or not a host has the drive open.
    pub fn firmware_saves_metadata(&mut self) {
        self.mount.guard.fw_meta_write();
    }
}

#[cfg(test)]
#[path = "../../testdata/drive.rs"]
mod test_drive;
#[cfg(test)]
mod tests;
