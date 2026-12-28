//! The SPI0 user drive as the memory of the USB disk (crate `usb-disk`).

use crate::drive_flash::{CAPACITY, FlashError, SECTOR_SIZE, SpiFlash};
use crate::gpio::PortA;
use usb_disk::{BLOCK_SIZE, BlockDevice};

/// The flash with what one access needs. `kick` is called while an erase or a program runs.
pub struct UsbDrive<'a> {
    pub flash: &'a SpiFlash,
    pub port: &'a PortA,
    pub kick: &'a mut dyn FnMut(),
}

impl BlockDevice for UsbDrive<'_> {
    type Error = FlashError;
    const BLOCK_COUNT: u32 = CAPACITY / BLOCK_SIZE;
    #[inline]
    fn read(&mut self, address: u32, buf: &mut [u8]) -> Result<(), FlashError> {
        self.flash.read(self.port, address, buf)
    }
    #[inline]
    fn equals(&mut self, address: u32, data: &[u8; SECTOR_SIZE]) -> Result<bool, FlashError> {
        self.flash.equals(self.port, address, data)
    }
    #[inline]
    fn write_sector(&mut self, address: u32, data: &[u8; SECTOR_SIZE]) -> Result<(), FlashError> {
        self.flash.write_sector(self.port, address, data, self.kick)
    }
}
