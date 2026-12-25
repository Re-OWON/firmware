//! The SPI0 drive of one file access: flash + port + watchdog kick + the MSC block buffer, as one
//! argument. `Drive` is the FAT layer's byte-addressed `fat::Disk` (read kicks the watchdog; write_sector = the
//! erase and programs the sector needs + read-back verify; program = the journal records of crate `fat`) and lends the MSC block (msc::Disk::lend: None while a host READ/WRITE holds it).
//! `lend` hands the closure the Drive itself (as the fat::Disk) and the lent sector together: the MSC reference is
//! taken out of the Drive for the closure's run and put back after it (no second borrow of the block).
use crate::drive_flash::{FlashError, SpiFlash};
use crate::gpio::PortA;
use crate::msc;
use fat::Sector;
use files::Lend as _;

/// Why `lend` did not run the closure (files::NotLent).
pub use files::NotLent;

/// Why a file access failed at the drive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriveError {
    /// No flash passed its ID check at start.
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
    flash: Option<&'a SpiFlash>,
    port: &'a PortA,
    kick: &'a mut dyn FnMut(),
    /// None during a `lend` (the closure holds the block) and for the boot Drive (no MSC yet).
    msc: Option<&'a mut msc::Disk<'b>>,
    /// What happened while the MSC reference was out, reported when it comes back (`msc::Disk::after_access`): CHANGED =
    /// `medium_changed` was called; META = a `write_sector` / `program` below `data` ran (FAT, root directory, journal).
    pending: u8,
    /// `fat::Disk::table_open`: true only inside `restore_table`.
    table_open: bool,
    /// Drive address where the mounted volume's data area starts (`fat::Volume::data` of the BPB, read at each attach of the
    /// drive: `table_guard_session`; msc::Disk::data_start). 0 = unknown (the boot Drive; the data start is never 0): every write then counts as metadata.
    data: u32,
}

impl<'a, 'b> Drive<'a, 'b> {
    /// The main loop's Drive (main's locals, borrowed for the call).
    pub fn new(
        flash: Option<&'a SpiFlash>,
        port: &'a PortA,
        kick: &'a mut dyn FnMut(),
        msc: &'a mut msc::Disk<'b>,
    ) -> Self {
        Drive {
            flash,
            port,
            kick,
            data: msc.data_start(),
            msc: Some(msc),
            pending: 0,
            table_open: false,
        }
    }

    /// Boot only, before the MSC disk exists (Saver::open / RefIo::open pass the raw block themselves): `lend` = Busy.
    pub fn boot(flash: Option<&'a SpiFlash>, port: &'a PortA, kick: &'a mut dyn FnMut()) -> Self {
        Drive { flash, port, kick, msc: None, pending: 0, table_open: false, data: 0 }
    }

    /// A firmware write at drive address `addr`: below the data start it is metadata (`Disk::after_access` at the end of `lend`).
    #[inline(never)]
    fn note_write(&mut self, addr: u32) {
        if addr < self.data || self.data == 0 {
            self.pending |= msc::META;
        }
    }

    /// Take the block from a half-done MSC transfer (msc::Disk::flush_abort: power-off / reboot flush; the PC's command fails once).
    pub fn abort(&mut self) {
        if let Some(m) = self.msc.as_deref_mut() {
            m.flush_abort();
        }
    }

    /// msc::Disk::blocks_written (host block writes so far; 0 for the boot Drive).
    pub fn blocks_written(&self) -> u32 {
        self.msc.as_deref().map_or(0, |m| m.blocks_written())
    }
}

/// The guard of SYSTEM/TABLE.BIN against the PC's writes (msc::Disk). SYSTEM/TABLE.BIN and the data
/// start are looked up before the next command after a bus that was not Configured (`configured`
/// false: the drive attaches anew), after the PC closed the disk (ALLOW) and once at boot, before
/// the pull-up (`Disk::new` starts due). No file = no guard. The latch of a refusal is not cleared
/// here: a bus reset is not the end of the PC's session (msc::Disk::stopped).
/// The app's own saves go through `Drive::write_sector`, never through the guard.
#[inline(never)] // cold; the guard's buffers must not lie on the caller's frame
pub fn table_guard_session(
    configured: bool,
    flash: Option<&SpiFlash>,
    port: &PortA,
    kick: &mut dyn FnMut(),
    disk: &mut msc::Disk<'_>,
) {
    if !configured {
        disk.unplugged();
    } else if disk.replug_due() {
        disk.arm_table_guard(fat::TableGuard::find(&mut Drive::boot(flash, port, kick)));
        // the data start of the volume the host now sees (BPB): below it a firmware write is metadata (stale-mount rule)
        disk.set_data_start(
            fat::Volume::mount(&mut Drive::boot(flash, port, kick)).map_or(u32::MAX, |v| v.data),
        );
    }
}

/// Writes SYSTEM/TABLE.BIN if it is missing or differs (`settings::table::keep`) and reports the changed drive to
/// the PC. Returns what the drive then holds; an error = the drive was not free, nothing done.
/// The guard is looked up and armed again before the next command of the PC. A refusal latch stays set (it ends with the
/// PC's session: ALLOW or a replug), the new guard takes effect after it.
#[inline(never)] // cold; the drive walk must not lie on the caller's frame
pub fn restore_table(
    flash: Option<&SpiFlash>,
    port: &PortA,
    kick: &mut dyn FnMut(),
    disk: &mut msc::Disk<'_>,
    calibration: &[u8; settings::calib::LEN],
) -> Result<settings::table::State, NotLent> {
    let state = Drive::new(flash, port, kick, disk).lend(|d, buf| {
        d.table_open = true; // the drive ends with this statement
        settings::table::keep(d, buf, calibration, true)
    });
    disk.medium_changed();
    disk.unplugged();
    state
}

/// The host-tested file saves (files crate) see the Drive through files::Lend.
impl files::Lend for Drive<'_, '_> {
    /// A flash passed its ID check at start (false: every file access ends NoDrive).
    fn present(&self) -> bool {
        self.flash.is_some()
    }

    /// Run `f` with the Drive (as the fat::Disk) and the lent MSC block; the read cache is dropped
    /// (msc::Disk::lend).
    fn lend<R>(&mut self, f: impl FnOnce(&mut Self, &mut Sector) -> R) -> Result<R, NotLent> {
        if self.flash.is_none() {
            return Err(NotLent::NoDrive);
        }
        let msc = self.msc.take().ok_or(NotLent::Busy)?;
        let r = msc.lend(|sector| f(self, sector));
        let pending = core::mem::take(&mut self.pending);
        if pending != 0 {
            msc.after_access(pending);
        }
        self.msc = Some(msc);
        r.ok_or(NotLent::Busy)
    }

    /// The firmware changed the volume's structure (FAT / directory): UNIT ATTENTION to the host
    /// once.
    fn medium_changed(&mut self) {
        match self.msc.as_deref_mut() {
            Some(m) => m.medium_changed(),
            None => self.pending |= msc::CHANGED,
        }
    }
}

impl fat::Disk for Drive<'_, '_> {
    type Error = DriveError;
    fn read(&mut self, addr: u32, buf: &mut [u8]) -> Result<(), DriveError> {
        let f = self.flash.ok_or(DriveError::Absent)?;
        // Every fat walk is bounded; a long legal one (65536-entry directory) must not trip the watchdog.
        (self.kick)();
        Ok(f.read(self.port, addr, buf)?)
    }
    fn write_sector(&mut self, addr: u32, data: &Sector) -> Result<(), DriveError> {
        let f = self.flash.ok_or(DriveError::Absent)?;
        self.note_write(addr);
        // update_sector reads back (FlashError::Verify): a failed program must not advance seq/next (store sees it).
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
/// it left at its
/// full length (`files::logger::recover`): once at boot, before the first file is
/// opened and before USB starts, with the later MSC block. No drive, no volume or a flash error: the file opens
/// after it meet the same and report it.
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
