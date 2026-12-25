//! The saved copy of the factory calibration (SYSTEM/CALIB.BIN, settings::calib): written at boot when it is absent or
//! damaged, and the answer of the console query `CALIB?`. A failure shows nothing on the screen.
//! With it the state of the other file that holds the calibration, the original firmware's SYSTEM/TABLE.BIN (settings::table).
use crate::Lend;
use scope_core::ref_shown::Missing;
use settings::calib::{LEN, State, keep, sound};
use settings::{Error, table};

/// Why the boot could not open or write the copy (None: it could, or the calibration itself is damaged).
pub struct CalibIo {
    refused: Option<Missing>,
    /// SYSTEM/TABLE.BIN at the boot, or after its restore.
    pub table: table::State,
}

/// `CALIB?`: the state of the copy and what is behind it ("" = nothing to add).
pub type CalibText = (&'static str, &'static str);

impl CalibIo {
    #[expect(
        clippy::new_without_default,
        reason = "the constructor is const and the value is built once into a static; no caller needs Default, and the impl would be dead code in the image"
    )]
    pub const fn new() -> CalibIo {
        CalibIo { refused: None, table: table::State::NoVolume }
    }

    /// Boot only, before USB connects. `buf` = the MSC block, not yet lent; `flash` = the calibration area.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // boot only = cold, size
    pub fn open(&mut self, drive: &mut impl Lend, buf: &mut fat::Sector, flash: &[u8; LEN]) {
        self.refused = if drive.present() {
            keep(drive, buf, flash, true).err().map(|e| match e {
                Error::Fat(fat::Error::NoSpace | fat::Error::NoDirSpace) => Missing::DriveFull,
                _ => Missing::DriveError,
            })
        } else {
            Some(Missing::NoDrive)
        };
        self.table = table::keep(drive, buf, flash, false);
    }

    /// Reads the file afresh (the PC may have changed it since the boot); writes nothing.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // one console query = cold, size
    pub fn query(&self, drive: &mut impl Lend, flash: &[u8; LEN]) -> CalibText {
        if !drive.present() {
            return ("no copy", Missing::NoDrive.text());
        }
        let why = if sound(flash) {
            self.refused.map_or("", Missing::text)
        } else {
            "Calibration in the flash damaged"
        };
        match drive.lend(|d, buf| keep(d, buf, flash, false)) {
            Ok(Ok(State::Absent)) => ("no copy", why),
            Ok(Ok(State::Equal)) => ("copy equal", ""),
            Ok(Ok(State::Differs)) => ("copy differs", why),
            Ok(Ok(State::Damaged)) => ("copy damaged", why),
            Ok(Err(Error::BadFile)) => ("copy damaged", "Wrong size, delete the file"),
            Ok(Err(_)) => ("ERR", Missing::DriveError.text()),
            Err(_) => ("ERR", Missing::UsbBusy.text()),
        }
    }
}
