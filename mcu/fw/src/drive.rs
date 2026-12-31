//! The SPI0 drive of one file access: flash + port + watchdog kick + the MSC block buffer, as one
//! argument. `Drive` is the FAT layer's byte-addressed `fat::Disk` (read kicks the watchdog;
//! write_sector = the erase and programs the sector needs + read-back verify; program = the journal
//! records of crate `fat`) and lends the MSC block (usb_disk::Disk::lend: None while a host
//! READ/WRITE holds it). `lend` hands the closure the Drive itself (as the fat::Disk) and the lent
//! sector together: the MSC reference is taken out of the Drive for the closure's run and put back
//! after it (no second borrow of the block).
use crate::drive_flash::{FlashError, SpiFlash};
use crate::gpio::PortA;
use fat::Sector;
use files::Lend as _;

/// Why `lend` did not run the closure (files::NotLent).
pub use files::NotLent;

mod cold;
pub use cold::{restore_table, table_guard_session};

/// Why a file access failed at the drive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriveError {
    /// No flash passed its ID check at start, or the PC has the unsafe drive.
    Absent,
    Flash(FlashError),
}

impl From<FlashError> for DriveError {
    #[inline]
    fn from(error: FlashError) -> Self {
        Self::Flash(error)
    }
}

pub struct Drive<'a, 'b> {
    /// None: no flash passed its ID check, or the PC has the unsafe drive (`new`).
    flash: Option<&'a SpiFlash>,
    port: &'a PortA,
    kick: &'a mut dyn FnMut(),
    /// None during a `lend` (the closure holds the block) and for the boot Drive (no MSC yet).
    msc: Option<&'a mut usb_disk::Disk<'b>>,
    /// What happened while the MSC reference was out, reported when it comes back
    /// (`usb_disk::Disk::after_access`): CHANGED = `medium_changed` was called; STALE = a
    /// `write_sector` / `program` below `data` ran (FAT, root directory, journal) or
    /// `file_rewritten` was called.
    pending: u8,
    /// `fat::Disk::table_open`: true only inside `restore_table`.
    table_open: bool,
    /// Drive address where the mounted volume's data area starts (`fat::Volume::data` of the BPB,
    /// read at each attach of the drive: `table_guard_session`; usb_disk::Disk::data_start). 0 =
    /// unknown (the boot Drive; the data start is never 0): every write then counts as metadata.
    data: u32,
}

impl<'a, 'b> Drive<'a, 'b> {
    /// The main loop's Drive (main's locals, borrowed for the call). While the PC has the unsafe
    /// drive there is no flash here: every file access ends NoDrive.
    pub fn new(
        flash: Option<&'a SpiFlash>,
        port: &'a PortA,
        kick: &'a mut dyn FnMut(),
        msc: &'a mut usb_disk::Disk<'b>,
    ) -> Self {
        Drive {
            flash: flash.filter(|_| !msc.is_unprotected()),
            port,
            kick,
            data: msc.data_start(),
            msc: Some(msc),
            pending: 0,
            table_open: false,
        }
    }

    /// Boot only, before the MSC disk exists (Saver::open / RefIo::open pass the raw block
    /// themselves): `lend` = Busy.
    pub fn boot(flash: Option<&'a SpiFlash>, port: &'a PortA, kick: &'a mut dyn FnMut()) -> Self {
        Drive { flash, port, kick, msc: None, pending: 0, table_open: false, data: 0 }
    }

    /// A firmware write at drive address `addr`: below the data start it is metadata
    /// (`Disk::after_access` at the end of `lend`).
    #[inline(never)]
    fn note_write(&mut self, addr: u32) {
        if addr < self.data || self.data == 0 {
            self.pending |= usb_disk::STALE;
        }
    }

    /// The MSC reference out of the Drive for a `lend`; None is left in its place.
    #[inline(never)] // one copy for every `lend`
    fn take_msc(&mut self) -> Result<&'a mut usb_disk::Disk<'b>, NotLent> {
        if self.flash.is_none() {
            return Err(NotLent::NoDrive);
        }
        self.msc.take().ok_or(NotLent::Busy)
    }

    /// The MSC reference back into the Drive after a `lend`, with what happened meanwhile.
    #[inline(never)] // one copy for every `lend`
    fn put_msc(&mut self, msc: &'a mut usb_disk::Disk<'b>) {
        let pending = core::mem::take(&mut self.pending);
        if pending != 0 {
            msc.after_access(pending);
        }
        self.msc = Some(msc);
    }

    /// Take the block from a half-done MSC transfer (usb_disk::Disk::flush_abort: power-off /
    /// reboot flush; the PC's command fails once).
    pub fn abort(&mut self) {
        if let Some(m) = self.msc.as_deref_mut() {
            m.flush_abort();
        }
    }

    /// usb_disk::Disk::blocks_written (host block writes so far; 0 for the boot Drive).
    pub fn blocks_written(&self) -> u32 {
        self.msc.as_deref().map_or(0, |m| m.blocks_written())
    }
}

/// The host-tested file saves (files crate) see the Drive through files::Lend.
impl files::Lend for Drive<'_, '_> {
    /// There is a flash to use (false: every file access ends NoDrive).
    fn present(&self) -> bool {
        self.flash.is_some()
    }

    /// Run `f` with the Drive (as the fat::Disk) and the lent MSC block; the read cache is dropped
    /// (usb_disk::Disk::lend).
    fn lend<R>(&mut self, f: impl FnOnce(&mut Self, &mut Sector) -> R) -> Result<R, NotLent> {
        let msc = self.take_msc()?;
        let r = msc.lend().map(|sector| f(self, sector));
        self.put_msc(msc);
        r.ok_or(NotLent::Busy)
    }

    /// The firmware changed the volume's structure (FAT / directory): UNIT ATTENTION to the host
    /// once.
    fn medium_changed(&mut self) {
        match self.msc.as_deref_mut() {
            Some(m) => m.medium_changed(),
            None => self.pending |= usb_disk::CHANGED,
        }
    }

    /// Called inside a `lend`, like the write it tells of: reported at its end (`put_msc`).
    fn file_rewritten(&mut self) {
        self.pending |= usb_disk::STALE;
    }
}

impl fat::Disk for Drive<'_, '_> {
    type Error = DriveError;
    fn read(&mut self, addr: u32, buf: &mut [u8]) -> Result<(), DriveError> {
        let f = self.flash.ok_or(DriveError::Absent)?;
        // Every fat walk is bounded; a long legal one (65536-entry directory) must not trip the
        // watchdog.
        (self.kick)();
        Ok(f.read(self.port, addr, buf)?)
    }
    fn write_sector(&mut self, addr: u32, data: &Sector) -> Result<(), DriveError> {
        let f = self.flash.ok_or(DriveError::Absent)?;
        self.note_write(addr);
        // update_sector reads back (FlashError::Verify): a failed program must not advance seq/next
        // (store sees it).
        Ok(f.update_sector(self.port, addr, data, self.kick)?)
    }
    fn program(&mut self, addr: u32, data: &[u8]) -> Result<bool, DriveError> {
        let f = self.flash.ok_or(DriveError::Absent)?;
        if !data.is_empty() {
            self.note_write(addr);
            f.program(self.port, addr, data, self.kick)?;
        }
        Ok(true)
    }
    fn table_open(&self) -> bool {
        self.table_open
    }
}

/// End a FAT or directory write that a power cut interrupted (`fat::recover`), then cut a data log
/// it left at its full length (`files::logger::recover`): once at boot, before the first file is
/// opened and before USB starts, with the later MSC block. No drive, no volume or a flash error:
/// the file opens after it meet the same and report it.
#[inline(never)] // its frame is gone before main's deep calls
pub(crate) fn recover(
    flash: Option<&SpiFlash>,
    port: &PortA,
    kick: &mut dyn FnMut(),
    block: &mut Sector,
) {
    let mut drive = Drive::boot(flash, port, kick);
    let _ = fat::recover(&mut drive, block);
    files::logger::recover(&mut drive, block);
}
