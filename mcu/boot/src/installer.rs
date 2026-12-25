//! Hardware side of `boot::install`: the user drive with writes, and our bootloader as the build put it in.

use crate::chip::Hardware;
use crate::clock::Clock;
use crate::drive_flash::{FlashError, SECTOR_SIZE, SpiFlash};
use crate::gpio::PortA;
use boot::install::{Payload, install};
use boot::{Chip, layout::ORIGINAL_APP_BASE};

/// `IMAGE` and its `CRC`, written by build.rs.
mod payload {
    include!(concat!(env!("OUT_DIR"), "/payload.rs"));
}

/// Why a file access failed at the drive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DriveError {
    /// No flash passed its ID check.
    Absent,
    Flash(FlashError),
}

impl From<FlashError> for DriveError {
    #[inline]
    fn from(error: FlashError) -> Self {
        Self::Flash(error)
    }
}

struct Drive<'a> {
    flash: Option<&'a SpiFlash>,
    port: &'a PortA,
    clock: Clock,
}

impl fat::Disk for Drive<'_> {
    type Error = DriveError;
    fn read(&mut self, address: u32, buf: &mut [u8]) -> Result<(), DriveError> {
        self.clock.kick();
        Ok(self.flash.ok_or(DriveError::Absent)?.read(self.port, address, buf)?)
    }
    fn write_sector(&mut self, address: u32, data: &fat::Sector) -> Result<(), DriveError> {
        let clock = self.clock;
        let flash = self.flash.ok_or(DriveError::Absent)?;
        Ok(flash.write_sector(self.port, address, data, &mut || clock.kick())?)
    }
    fn program(&mut self, address: u32, data: &[u8]) -> Result<bool, DriveError> {
        let (flash, clock) = (self.flash.ok_or(DriveError::Absent)?, self.clock);
        if !data.is_empty() {
            flash.program(self.port, address, data, &mut || clock.kick())?;
        }
        Ok(true)
    }
}

/// Returns only when the installation stopped; the reset after a good one starts our bootloader.
pub fn run(
    chip: &mut Hardware,
    flash: Option<&SpiFlash>,
    port: &PortA,
    clock: Clock,
    block: &mut [u8; SECTOR_SIZE],
) {
    // the installer's own vector table: what the interim page 0 must hold to start it again
    let program = [chip.word(ORIGINAL_APP_BASE), chip.word(ORIGINAL_APP_BASE + 4)];
    let payload = Payload { image: &payload::IMAGE, crc: payload::CRC };
    if install(chip, &mut Drive { flash, port, clock }, payload, program, block).is_ok() {
        cortex_m::peripheral::SCB::sys_reset();
    }
}
