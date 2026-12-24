//! USB mass storage = the SPI0 flash as one raw disk in the layout of the original firmware's
//! drive: block n = flash address n x 4096, no offset; FatFs drive `1:`. Every LBA is range-checked
//! and a block equal to the flash content is not rewritten.
//! SCSI over Bulk-Only (usbd-storage), one LUN, 2048 blocks of 4096 B = 8 MB.

use crate::gpio::PortA;
use crate::spi_flash::{CAPACITY, SECTOR_SIZE, SpiFlash};
use usb_device::UsbError;
use usb_device::bus::UsbBus;
#[cfg(feature = "table-guard")]
use usb_device::device::UsbDeviceState;
use usbd_storage::subclass::Command;
use usbd_storage::subclass::scsi::{Scsi, ScsiCommand};
use usbd_storage::transport::TransportError;
use usbd_storage::transport::bbb::{BulkOnly, BulkOnlyError};

pub const BLOCK_SIZE: u32 = SECTOR_SIZE as u32;
pub const BLOCK_COUNT: u32 = CAPACITY / BLOCK_SIZE;

/// SCSI opcodes that arrive as `Unknown` and need no data phase: accepted without action (no cache,
/// no media lock).
const OP_START_STOP_UNIT: u8 = 0x1B;
const OP_VERIFY_10: u8 = 0x2F;
const OP_SYNCHRONIZE_CACHE_10: u8 = 0x35;
/// Arrives as `ScsiCommand::PreventAllowRemoval`; the number is for the UNIT ATTENTION field `ua`.
#[cfg(feature = "table-guard")]
const OP_PREVENT_ALLOW_REMOVAL: u8 = 0x1E;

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
#[cfg(feature = "table-guard")]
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
/// PC write puts the stale FAT back and the scope's file is gone without an error). The rule that
/// protects the file is `sessionguard::SessionGuard` (`Disk::mount`): while it is stale every PC
/// WRITE fails with this sense, until the host lets go of the disk (PREVENT ALLOW prevent = 0 at
/// the unmount) or a bus reset ends a Suspend. User-visible: after a save made while the drive was
/// mounted, the PC's writes are refused until it unmounts and mounts the drive again, or the cable
/// is replugged. Reads and a sleep of the PC never clear the state.
const SENSE_MEDIUM_CHANGED: Sense = Sense { key: 0x06, asc: 0x28 };

pub const INQUIRY: [u8; 36] = [
    0x00, // direct-access block device
    0x80, // removable
    0x04, // SPC-2
    0x02, // response data format 2
    31,   // additional length
    0x00, 0x00, 0x00, //
    b'R', b'e', b':', b'O', b'W', b'O', b'N', b' ', // vendor (8)
    b'H', b'D', b'S', b'3', b'0', b'7', b'S', b' ', b' ', b' ', b' ', b' ', b' ', b' ', b' ',
    b' ', // product (16)
    b'0', b'.', b'1', b' ', // revision (4)
];

/// The stale-mount rule's state and the counters of `STAT?` (app only, like the TABLE.BIN guard:
/// the bootloader's rescue drive has no firmware save that could go stale).
#[cfg(feature = "table-guard")]
#[derive(Default)]
pub struct Mount {
    guard: sessionguard::SessionGuard,
    /// PREVENT ALLOW MEDIUM REMOVAL commands with prevent = 1 / 0 seen, USB Suspend entries.
    pub prevent: u32,
    pub allow: u32,
    pub suspend: u32,
    /// PC WRITE commands refused because the mount is stale.
    pub refused: u32,
    /// SCSI opcode of the command that took the last one-shot UNIT ATTENTION (0 = none yet).
    pub ua_opcode: u8,
    /// The bus was in Suspend at the last `bus_state` (edge detection).
    suspended: bool,
    /// Drive address where the mounted volume's data area starts (BPB), 0 = not read yet.
    data_start: u32,
}

#[cfg(feature = "table-guard")]
impl Mount {
    #[inline]
    pub fn session(&self) -> bool {
        self.guard.session()
    }
    #[inline]
    pub fn stale(&self) -> bool {
        self.guard.stale()
    }
}

/// `Drive::pending` bits for `Disk::after_access`.
pub const CHANGED: u8 = 1;
pub const META: u8 = 2;

pub type ScsiBbb<'a, B> = Scsi<BulkOnly<'a, B, &'a mut [u8]>>;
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
    /// `medium_changed` was called: the next command other than INQUIRY / REQUEST SENSE fails with
    /// SENSE_MEDIUM_CHANGED.
    pub unit_attention: bool,
    /// `block` holds the status page's only good copy (a status write failed). Until a status write
    /// succeeds SCSI answers NOT READY / MEDIUM NOT PRESENT and `lend` refuses (FW RULE: no other
    /// user).
    held: bool,
    /// Counters for the CDC `STAT?` line. `blocks_written` counts every block whose flash write
    /// began, a failed one too (`errors` counts that as well): the drive has changed. The rescue
    /// drive counts good writes only.
    pub blocks_written: u32,
    pub blocks_skipped: u32,
    pub errors: u32,
    /// `blocks_written` as `take_host_write` last saw it.
    written_seen: u32,
    /// The guard of SYSTEM/TABLE.BIN against the PC's writes (the app only; None = the drive has
    /// none, writes pass).
    #[cfg(feature = "table-guard")]
    guard: Option<fat::TableGuard>,
    /// PC blocks the guard refused since start.
    #[cfg(feature = "table-guard")]
    pub table_refused: u32,
    /// The latch: after a refusal every PC write fails with SENSE_WRITE_PROTECTED until the PC's
    /// view of the drive ends: power-up (`new`), PREVENT ALLOW with prevent = 0 (`prevent_allow`)
    /// or a replug (`bus_state`), the events that clear `mount.guard`. A bus reset or a new
    /// Configured alone does not (the PC keeps its half-written FAT / directory view).
    #[cfg(feature = "table-guard")]
    stopped: bool,
    /// The bus is not Configured (`unplugged`): a held command fails once. The app: the guard is to
    /// be found and armed at the next Configured, at boot or after the host closed the disk
    /// (`prevent_allow`) (`drive::table_guard_session`); the rescue drive: `attached` ends it.
    replug: bool,
    /// `flush_abort` took the block from a running READ / WRITE: the bytes `done` had moved (0 =
    /// none taken). The transport still holds that command, `handle` fails it once.
    #[cfg(feature = "table-guard")]
    flushed: u32,
    /// The stale-mount rule (session / stale) and its counters.
    #[cfg(feature = "table-guard")]
    pub mount: Mount,
}

impl<'b> Disk<'b> {
    #[inline]
    pub fn new(block: &'b mut [u8; SECTOR_SIZE]) -> Self {
        Disk {
            block,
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
            #[cfg(feature = "table-guard")]
            guard: None,
            #[cfg(feature = "table-guard")]
            table_refused: 0,
            #[cfg(feature = "table-guard")]
            stopped: false,
            #[cfg(feature = "table-guard")]
            flushed: 0,
            #[cfg(feature = "table-guard")]
            mount: Mount::default(),
        }
    }

    /// Set the guard `find` found (None: writes pass). Before the pull-up attaches the drive, and
    /// again before each later attach (`replug_due`). The latch `stopped` is not touched: it ends
    /// with the PC's session, not with an attach.
    #[cfg(feature = "table-guard")]
    #[inline]
    pub fn arm_table_guard(&mut self, guard: Option<fat::TableGuard>) {
        self.guard = guard;
        self.attached();
    }

    /// The latch is set: every PC write fails until the PC's session ends (ALLOW, replug).
    #[cfg(feature = "table-guard")]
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

    /// The bus is Configured (the rescue drive's `arm_table_guard`: it has no guard): commands run
    /// again.
    #[inline]
    pub fn attached(&mut self) {
        self.replug = false;
    }

    /// Set by `unplugged` and `prevent_allow`: the guard is to be found and armed again
    /// (`drive::table_guard_session`).
    #[cfg(feature = "table-guard")]
    #[inline]
    pub fn replug_due(&self) -> bool {
        self.replug
    }

    /// What a firmware file access changed (`Drive::lend`, `pending` = CHANGED | META): the
    /// structure (UNIT ATTENTION to the host once) and / or metadata below the data start (the
    /// stale-mount rule).
    #[inline(never)]
    pub fn after_access(&mut self, pending: u8) {
        if pending & CHANGED != 0 {
            self.medium_changed();
        }
        #[cfg(feature = "table-guard")]
        if pending & META != 0 {
            self.mount.guard.fw_meta_write();
        }
    }

    /// Drive address where the data area of the mounted volume starts
    /// (`drive::table_guard_session`, at each attach and after each ALLOW).
    #[cfg(feature = "table-guard")]
    #[inline]
    pub fn set_data_start(&mut self, address: u32) {
        self.mount.data_start = address;
    }

    /// The data start for `Drive::new` (0 = not read yet).
    #[inline]
    pub fn data_start(&self) -> u32 {
        #[cfg(feature = "table-guard")]
        return self.mount.data_start;
        #[cfg(not(feature = "table-guard"))]
        0
    }

    /// The bus state of this pass. A pulled cable sends no ALLOW: it is a Suspend that a bus reset
    /// ends, and then the host's session is over. A Suspend that ends in Configured is a PC that
    /// slept: it goes on with its mount and its cached FAT, so nothing is cleared.
    /// Limit: a PC that resets the bus at its wake-up looks like a replug, so a mount it kept is
    /// not refused then.
    #[cfg(feature = "table-guard")]
    #[inline(never)]
    pub fn bus_state(&mut self, state: UsbDeviceState) {
        let suspended = state == UsbDeviceState::Suspend;
        if suspended && !self.mount.suspended {
            self.mount.suspend += 1;
        }
        if self.mount.suspended && !suspended && state != UsbDeviceState::Configured {
            self.mount.guard.clear();
            self.stopped = false;
        }
        self.mount.suspended = suspended;
    }

    /// PREVENT ALLOW MEDIUM REMOVAL: prevent = 0 means the host closed the disk and dropped its
    /// cache, so it ends the stale mount. The host may have moved the volume: the data start and
    /// the guard are read again before its next command.
    #[cfg(feature = "table-guard")]
    #[inline(never)]
    pub fn prevent_allow(&mut self, prevent: bool) {
        if prevent {
            self.mount.prevent += 1;
        } else {
            self.mount.allow += 1;
            self.mount.guard.clear();
            self.stopped = false;
            self.replug = true;
        }
    }

    /// A PC READ begins: a host has the drive open. A read never clears the stale state.
    #[cfg(feature = "table-guard")]
    #[inline]
    pub fn begin_read(&mut self) {
        self.mount.guard.host_io();
    }

    /// A PC WRITE begins (before its first data byte): false = refuse it with SENSE_MEDIUM_CHANGED,
    /// the mount is stale.
    #[cfg(feature = "table-guard")]
    #[inline(never)]
    pub fn begin_write(&mut self) -> bool {
        self.mount.guard.host_io();
        let allowed = self.mount.guard.write_allowed();
        self.mount.refused += u32::from(!allowed);
        allowed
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
    pub fn lend<R>(&mut self, f: impl FnOnce(&mut [u8; SECTOR_SIZE]) -> R) -> Option<R> {
        if self.busy() || self.held {
            return None;
        }
        self.cached = None;
        Some(f(self.block))
    }

    /// Lend the block to the status page writer, also while held. `f` gets the block and `held`
    /// (the block still holds the copy of a failed write) and returns its result and the new
    /// `held`. Leaving held reports UNIT ATTENTION once (the host saw no medium). None = busy, try
    /// again on a later pass.
    pub fn lend_keep<R>(
        &mut self,
        f: impl FnOnce(&mut [u8; SECTOR_SIZE], bool) -> (R, bool),
    ) -> Option<R> {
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
        #[cfg(feature = "table-guard")]
        {
            self.flushed = 0;
        }
        self.done = 0;
        self.cached = None;
    }

    /// The power-off / reboot flush needs the block now while the unit stays powered: a READ /
    /// WRITE that has begun gives it up (`done` = 0, the drive is free) and `handle` fails it once
    /// with SENSE_ABORTED at its next data, reporting the bytes moved. Unlike `abort` the transport
    /// still holds that command, so its place must not be forgotten: the rest of a WRITE would go
    /// to the command's first block. Repeated flushes change nothing more.
    #[cfg(feature = "table-guard")]
    #[inline]
    pub fn flush_abort(&mut self) {
        // never both: the next `handle` fails a flushed command before it moves data
        self.flushed |= core::mem::take(&mut self.done);
    }

    #[expect(
        clippy::collapsible_match,
        reason = "the inner match lists the opcodes the drive accepts as no-ops and the arm below fails the rest; folding them into the outer patterns would split that one list over two places"
    )]
    pub fn handle<B: UsbBus>(
        &mut self,
        mut cmd: ScsiCmd<'_, '_, B>,
        flash: Option<&SpiFlash>,
        port: &PortA,
        kick: &mut dyn FnMut(),
    ) -> CmdResult {
        // The bus left Configured (suspend) inside this command, which the transport keeps: it
        // fails here, once, instead of holding the block (`busy`) while the PC sleeps or the cable
        // is out. After the resume the transport drops the rest of the data and sends the failed
        // status; same for a command whose block a power-off flush took (`flush_abort`, app only).
        let given_up = self.replug;
        #[cfg(feature = "table-guard")]
        let given_up = given_up | (self.flushed != 0);
        if given_up {
            return self.fail(cmd, SENSE_ABORTED);
        }
        let flash = match flash {
            Some(flash) if !self.held => flash,
            _ => return self.handle_no_medium(cmd),
        };
        // ALLOW (prevent = 0): the host closed the disk and dropped its cache, so the stale mount
        // ends even if the one-shot UNIT ATTENTION fails this command (the host ignores the
        // answer).
        #[cfg(feature = "table-guard")]
        if let ScsiCommand::PreventAllowRemoval { prevent } = cmd.kind {
            self.prevent_allow(prevent);
        }
        if self.unit_attention
            && self.done == 0
            && !matches!(cmd.kind, ScsiCommand::Inquiry { .. } | ScsiCommand::RequestSense { .. })
        {
            self.unit_attention = false;
            #[cfg(feature = "table-guard")]
            {
                self.mount.ua_opcode = opcode(&cmd.kind);
            }
            return self.fail(cmd, SENSE_MEDIUM_CHANGED);
        }
        match cmd.kind {
            ScsiCommand::Inquiry { evpd, alloc_len, .. } => {
                if evpd {
                    return self.fail(cmd, SENSE_INVALID_FIELD);
                }
                self.reply(cmd, &INQUIRY, alloc_len as usize)
            }
            ScsiCommand::RequestSense { alloc_len, .. } => {
                let data = sense_data(self.sense);
                let len = data.len().min(alloc_len as usize);
                if let Err(error) = cmd.try_write_data_all(&data[..len]) {
                    return self.unfit(cmd, error);
                }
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
            ScsiCommand::Read { lba, len } => {
                self.read_phase(cmd, flash, port, lba, u32::from(len))
            }
            ScsiCommand::Write { lba, len } => {
                self.write_phase(cmd, flash, port, kick, lba, u32::from(len))
            }
            // TestUnitReady: ready. PreventAllowRemoval: accepted without action; the app reads the
            // bit before (`prevent_allow`)
            ScsiCommand::TestUnitReady | ScsiCommand::PreventAllowRemoval { .. } => {
                self.pass(cmd, 0)
            }
            ScsiCommand::Unknown { cmd: opcode } => match opcode {
                // BYTCHK: the host sends data to compare with the drive, which the scope does not
                // do. The transport takes a read only while such data is announced.
                #[cfg(feature = "table-guard")]
                OP_VERIFY_10 if cmd.read_data(&mut []).is_ok() => {
                    self.fail(cmd, SENSE_INVALID_FIELD)
                }
                OP_START_STOP_UNIT | OP_VERIFY_10 | OP_SYNCHRONIZE_CACHE_10 => self.pass(cmd, 0),
                _ => self.fail(cmd, SENSE_INVALID_OPCODE),
            },
            // ScsiCommand is #[non_exhaustive]
            _ => self.fail(cmd, SENSE_INVALID_OPCODE),
        }
    }

    /// No flash, or the block is held: INQUIRY and REQUEST SENSE answer, everything else fails with
    /// NOT READY.
    fn handle_no_medium<B: UsbBus>(&mut self, mut cmd: ScsiCmd<'_, '_, B>) -> CmdResult {
        match cmd.kind {
            ScsiCommand::Inquiry { evpd: false, alloc_len, .. } => {
                self.reply(cmd, &INQUIRY, alloc_len as usize)
            }
            ScsiCommand::RequestSense { alloc_len, .. } => {
                let data = sense_data(SENSE_NO_MEDIUM);
                let len = data.len().min(alloc_len as usize);
                if let Err(error) = cmd.try_write_data_all(&data[..len]) {
                    return self.unfit(cmd, error);
                }
                cmd.pass(len as u32);
                Ok(())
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
    #[cfg(feature = "table-guard")]
    fn unfit<B: UsbBus>(
        &mut self,
        cmd: ScsiCmd<'_, '_, B>,
        _: TransportError<BulkOnlyError>,
    ) -> CmdResult {
        self.fail(cmd, SENSE_INVALID_FIELD)
    }

    /// The bootloader's rescue drive gives no answer then (its image stays as it is): the host's
    /// reset ends the command.
    #[cfg(not(feature = "table-guard"))]
    #[inline(always)]
    fn unfit<B: UsbBus>(
        &mut self,
        _: ScsiCmd<'_, '_, B>,
        error: TransportError<BulkOnlyError>,
    ) -> CmdResult {
        Err(error)
    }

    /// READ(10/16): one block per call from flash to the host.
    fn read_phase<B: UsbBus>(
        &mut self,
        mut cmd: ScsiCmd<'_, '_, B>,
        flash: &SpiFlash,
        port: &PortA,
        lba: u32,
        len: u32,
    ) -> CmdResult {
        if !in_range(lba, len) {
            return self.fail(cmd, SENSE_LBA_OUT_OF_RANGE);
        }
        #[cfg(feature = "table-guard")]
        if self.done == 0 {
            self.begin_read();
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

    /// WRITE(10/16): one block per call from the host to flash (sector rewrite only when it
    /// differs). Cold (memory.x): a block takes a flash erase, and the guard hook's bytes stay out
    /// of the hot zone.
    #[cfg_attr(feature = "table-guard", inline(never))]
    fn write_phase<B: UsbBus>(
        &mut self,
        mut cmd: ScsiCmd<'_, '_, B>,
        flash: &SpiFlash,
        port: &PortA,
        kick: &mut dyn FnMut(),
        lba: u32,
        len: u32,
    ) -> CmdResult {
        if !in_range(lba, len) {
            return self.fail(cmd, SENSE_LBA_OUT_OF_RANGE);
        }
        #[cfg(feature = "table-guard")]
        if self.done == 0 && !self.begin_write() {
            return self.fail(cmd, SENSE_MEDIUM_CHANGED);
        }
        let total = len * BLOCK_SIZE;
        if self.done < total {
            self.cached = None;
            let offset = (self.done % BLOCK_SIZE) as usize;
            let count = match cmd.read_data(&mut self.block[offset..]) {
                Ok(count) => count,
                // safety net: the transport left the data phase with bytes undrained -> visible
                // error.
                Err(TransportError::Error(BulkOnlyError::InvalidState)) => {
                    return self.fail(cmd, SENSE_WRITE_ERROR);
                }
                Err(error) => return Err(error),
            };
            self.done += count as u32;
            if count > 0 && self.done.is_multiple_of(BLOCK_SIZE) {
                let address = (lba + self.done / BLOCK_SIZE - 1) * BLOCK_SIZE;
                #[cfg(feature = "table-guard")]
                if let Err(sense) = self.write_block(flash, port, kick, address) {
                    return self.fail(cmd, sense);
                }
                // the bootloader (no guard): the one inline body it always had, so its image does
                // not change
                #[cfg(not(feature = "table-guard"))]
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
        // packets are read only by device.poll(), which this callback always follows in the same
        // pass (the transport leaves the data phase when the last packet is READ, not drained).
        Err(TransportError::Usb(UsbError::WouldBlock))
    }

    /// One PC block (`self.block`) to flash `address`. Equal to the flash: skipped. Differing: the
    /// guard judges it (a refusal sets the latch), then `write_sector` (reads the sector back:
    /// FlashError::Verify on a mismatch). After a refusal every PC block fails with
    /// SENSE_WRITE_PROTECTED, before any flash access, until the PC's session ends (`stopped`).
    #[cfg(feature = "table-guard")]
    #[inline]
    fn write_block(
        &mut self,
        flash: &SpiFlash,
        port: &PortA,
        kick: &mut dyn FnMut(),
        address: u32,
    ) -> Result<(), Sense> {
        #[cfg(feature = "table-guard")]
        if self.stopped {
            return Err(SENSE_WRITE_PROTECTED);
        }
        match flash.equals(port, address, &self.block[..]) {
            Ok(true) => self.blocks_skipped += 1,
            Ok(false) => {
                #[cfg(feature = "table-guard")]
                if !self.table_pass(flash, port, address) {
                    return Err(SENSE_WRITE_PROTECTED);
                }
                // before the write: a failed one has erased the sector
                self.blocks_written += 1;
                if flash.write_sector(port, address, &self.block[..], kick).is_err() {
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
    #[cfg(feature = "table-guard")]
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
        #[cfg(feature = "table-guard")]
        // a flush took the bytes moved (`flush_abort`)
        let done = self.done + core::mem::take(&mut self.flushed);
        #[cfg(not(feature = "table-guard"))]
        let done = self.done;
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

/// The SCSI opcode of a parsed command that can take the one-shot UNIT ATTENTION (the `STAT?` field
/// `ua`; 0xFF = another one).
#[cfg(feature = "table-guard")]
#[inline(never)]
fn opcode(kind: &ScsiCommand) -> u8 {
    match kind {
        ScsiCommand::TestUnitReady => 0x00,
        ScsiCommand::Read { .. } => 0x28,
        ScsiCommand::Write { .. } => 0x2A,
        ScsiCommand::PreventAllowRemoval { .. } => OP_PREVENT_ALLOW_REMOVAL,
        ScsiCommand::Unknown { cmd } => *cmd,
        // INQUIRY / REQUEST SENSE never take it; the rest (MODE SENSE, READ CAPACITY ..) = 0xFF
        _ => 0xFF,
    }
}

/// The 18-byte fixed-format REQUEST SENSE reply: current error, the key, additional length 10, the
/// ASC.
#[inline]
fn sense_data(sense: Sense) -> [u8; 18] {
    [0x70, 0, sense.key, 0, 0, 0, 0, 10, 0, 0, 0, 0, sense.asc, 0, 0, 0, 0, 0]
}

#[inline]
fn in_range(lba: u32, len: u32) -> bool {
    lba.checked_add(len).is_some_and(|end| end <= BLOCK_COUNT)
}

/// What the host tests of the PC-write guard (`mcu/fw/src/msc_tests.rs`) reach inside the drive.
#[cfg(all(feature = "test-support", feature = "table-guard"))]
impl Disk<'_> {
    /// `write_block` as `write_phase` calls it, for one whole block the PC sent.
    pub fn write_pc_block(
        &mut self,
        flash: &SpiFlash,
        port: &PortA,
        address: u32,
        bytes: &[u8],
    ) -> Result<(), Sense> {
        self.block.copy_from_slice(bytes);
        self.write_block(flash, port, &mut || {}, address)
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
