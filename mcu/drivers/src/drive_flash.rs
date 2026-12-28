//! SPI0 NOR flash = the user drive `1:` (FatFs, 4096-byte sectors).
//! Chip: 8 MB, 64 Mbit NOR; the JEDEC IDs 0xC84017 (GigaDevice GD25Q64, read on this unit) and
//! 0xC22017 (Macronix MX25L64) are both accepted; any other ID (dead bus 000000/ffffff) = no drive.
//! SPI0 mode 0, master, 8 bit, APB2/8 = 15 MHz, PA4 = chip select (GPIO), PA5 SCK, PA6 MISO, PA7
//! MOSI (default pin map, no AFIO remap).
//! Commands used: 0x9F read ID, 0x03 read, 0x05 read status (WIP = bit 0), 0x06 write enable, 0x20
//! 4 KB sector erase, 0x02 page program (256 B). Erase/program waits kick the watchdog through the
//! `kick` callback.

use crate::clock::Clock;
use crate::gpio::{PinMode, PortA, ReservedPin};
use crate::nor::{Change, Nor, NorError, Spi as _};
use gd32f3::gd32f303 as pac;

pub const SECTOR_SIZE: usize = 4096;
pub const PAGE_SIZE: usize = crate::nor::PAGE_BYTES;
pub const CAPACITY: u32 = 8 * 1024 * 1024;
pub const JEDEC_MX25L64: u32 = 0xC2_20_17;
pub const JEDEC_GD25Q64: u32 = 0xC8_40_17;
/// Same command set, 4 KB sector erase, 256 B pages, 8 MB; erase/program maxima inside
/// BUSY_TIMEOUT_CYCLES.
const KNOWN_IDS: [u32; 2] = [JEDEC_MX25L64, JEDEC_GD25Q64];

const PIN_CS: u8 = 4;
const PIN_SCK: u8 = 5;
const PIN_MISO: u8 = 6;
const PIN_MOSI: u8 = 7;
/// CTL0 PSC = 0b010: PCLK2 / 8 = 15 MHz at APB2 = 120 MHz.
const PSC_DIV8: u8 = 0b010;
/// What `PSC_DIV8` gives.
pub const BITS_PER_SECOND: u32 = crate::clock::SYSCLK_HZ / 8;

const CMD_SECTOR_ERASE_4K: u8 = 0x20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlashError {
    /// JEDEC ID read at init (not in KNOWN_IDS: the driver refuses to erase/program).
    WrongId(u32),
    Pin(ReservedPin),
    OutOfRange,
    /// The chip refused or did not finish an erase or a program, or the SPI block is stuck.
    Nor(NorError),
    /// Read-back after a sector write differs from the data (SpiFlash::write_sector verifies
    /// itself).
    Verify,
}

/// 3 s at 120 MHz (sector erase max 300 ms, page program max 5 ms).
const BUSY_TIMEOUT_CYCLES: u32 = 360_000_000;

pub struct SpiFlash {
    spi: pac::SPI0,
    /// JEDEC ID read at init (one of KNOWN_IDS).
    id: u32,
    clock: Clock,
}

impl SpiFlash {
    #[inline]
    pub fn new(
        spi: pac::SPI0,
        rcu: &pac::RCU,
        port: &mut PortA,
        clock: Clock,
    ) -> Result<Self, FlashError> {
        rcu.apb2en.modify(|_, w| w.spi0en().set_bit());
        // CS high (deselected) before the pin becomes an output.
        port.set_level(PIN_CS, true).map_err(FlashError::Pin)?;
        port.configure(PIN_CS, PinMode::OutputPushPull50MHz).map_err(FlashError::Pin)?;
        port.configure(PIN_SCK, PinMode::AlternatePushPull50MHz).map_err(FlashError::Pin)?;
        port.configure(PIN_MISO, PinMode::InputFloating).map_err(FlashError::Pin)?;
        port.configure(PIN_MOSI, PinMode::AlternatePushPull50MHz).map_err(FlashError::Pin)?;
        // Mode 0 (CKPL = 0, CKPH = 0), master, 8 bit, MSB first, software NSS held high (internal;
        // CS is PA4 by GPIO). SAFETY: PSC_DIV8 = 0b010 is a constant of this file and fits the
        // 3-bit PSC field; `new` owns the SPI, which is still disabled.
        spi.ctl0.write(|w| unsafe {
            w.mstmod().set_bit().swnssen().set_bit().swnss().set_bit().psc().bits(PSC_DIV8)
        });
        spi.ctl0.modify(|_, w| w.spien().set_bit());
        let mut flash = SpiFlash { spi, id: 0, clock };
        let id = flash.read_id(port)?;
        if !KNOWN_IDS.contains(&id) {
            return Err(FlashError::WrongId(id));
        }
        flash.id = id;
        Ok(flash)
    }

    #[inline]
    pub fn id(&self) -> u32 {
        self.id
    }

    #[inline]
    pub fn read_id(&self, port: &PortA) -> Result<u32, FlashError> {
        Ok(self.nor(port).read_id()?)
    }

    #[inline]
    pub fn read(&self, port: &PortA, address: u32, buf: &mut [u8]) -> Result<(), FlashError> {
        Self::check_range(address, buf.len())?;
        Ok(self.nor(port).read(address, buf)?)
    }

    /// True when the flash at `address` already holds `data` (a rewrite would only wear the
    /// sector).
    #[inline]
    pub fn equals(&self, port: &PortA, address: u32, data: &[u8]) -> Result<bool, FlashError> {
        Self::check_range(address, data.len())?;
        Ok(self.nor(port).equals(address, data)?)
    }

    /// Erase one 4 KB sector, program it with `data` (exactly one sector; pages that are all 0xFF
    /// are skipped) and read it back (`Verify`: a failed program must not pass as written).
    #[inline]
    pub fn write_sector(
        &self,
        port: &PortA,
        address: u32,
        data: &[u8; SECTOR_SIZE],
        kick: &mut dyn FnMut(),
    ) -> Result<(), FlashError> {
        if !(address as usize).is_multiple_of(SECTOR_SIZE) {
            return Err(FlashError::OutOfRange);
        }
        Self::check_range(address, SECTOR_SIZE)?;
        let nor = self.nor(port);
        nor.erase(CMD_SECTOR_ERASE_4K, address, kick)?;
        for (index, page) in data.chunks(PAGE_SIZE).enumerate() {
            if page.iter().all(|&b| b == 0xFF) {
                continue;
            }
            nor.program(address + (index * PAGE_SIZE) as u32, page, kick)?;
        }
        if nor.equals(address, data)? { Ok(()) } else { Err(FlashError::Verify) }
    }

    /// Erase one 4 KB sector, no program and no read-back: the RAM loader erases each sector before
    /// it programs the host's pages into it (erase and program are separate commands). A
    /// non-sector-aligned address is `OutOfRange`.
    #[inline]
    pub fn erase_sector(
        &self,
        port: &PortA,
        address: u32,
        kick: &mut dyn FnMut(),
    ) -> Result<(), FlashError> {
        if !(address as usize).is_multiple_of(SECTOR_SIZE) {
            return Err(FlashError::OutOfRange);
        }
        Self::check_range(address, SECTOR_SIZE)?;
        self.nor(port).erase(CMD_SECTOR_ERASE_4K, address, kick)?;
        Ok(())
    }

    #[inline]
    fn check_range(address: u32, len: usize) -> Result<(), FlashError> {
        match address.checked_add(len as u32) {
            Some(end) if end <= CAPACITY => Ok(()),
            _ => Err(FlashError::OutOfRange),
        }
    }

    /// The NOR core on SPI0 with PA4 as CS (a PortA level error is ignored, as PA4 was configured
    /// at init).
    #[inline]
    fn nor<'a>(&'a self, port: &'a PortA) -> Nor<'a, impl Fn(bool) + 'a> {
        let cs = move |high| {
            let _ = port.set_level(PIN_CS, high);
        };
        Nor::new(self.spi.wire(), self.clock, BUSY_TIMEOUT_CYCLES, cs)
    }
}

impl SpiFlash {
    /// Program `data` inside one page without an erase (bits only go from 1 to 0) and read it back:
    /// the journal records of crate `fat` (the app's file writes, the bootloader's installer).
    #[inline]
    pub fn program(
        &self,
        port: &PortA,
        address: u32,
        data: &[u8],
        kick: &mut dyn FnMut(),
    ) -> Result<(), FlashError> {
        Self::check_range(address, data.len())?;
        if address as usize % PAGE_SIZE + data.len() > PAGE_SIZE {
            return Err(FlashError::OutOfRange);
        }
        let nor = self.nor(port);
        nor.program(address, data, kick)?;
        if nor.equals(address, data)? { Ok(()) } else { Err(FlashError::Verify) }
    }
}

impl SpiFlash {
    /// Bring one 4 KB sector to `data` with the least wear and read it back: nothing for an equal
    /// sector, an erase only when a bit has to be set, then the pages that differ.
    /// HYPOTHESIS: a cut erase can leave weak cells that read as erased; a sector that reads
    /// erased after a power cut in its erase and reads other bytes later would prove it.
    /// A write that only clears bits then programs onto them. FAT and directory sectors are erased
    /// all the same, by the strike of `journal::write_target`; for the second FAT copy and the data
    /// sectors the risk is accepted.
    #[inline(never)]
    pub fn update_sector(
        &self,
        port: &PortA,
        address: u32,
        data: &[u8; SECTOR_SIZE],
        kick: &mut dyn FnMut(),
    ) -> Result<(), FlashError> {
        Self::check_range(address, SECTOR_SIZE)?;
        if !(address as usize).is_multiple_of(SECTOR_SIZE) {
            return Err(FlashError::OutOfRange);
        }
        let nor = self.nor(port);
        match nor.change(address, data)? {
            Change::None => return Ok(()),
            Change::Program => {}
            Change::Erase => nor.erase(CMD_SECTOR_ERASE_4K, address, kick)?,
        }
        for (page, at) in data.chunks(PAGE_SIZE).zip((address..).step_by(PAGE_SIZE)) {
            if !nor.equals(at, page)? {
                nor.program(at, page, kick)?;
            }
        }
        if nor.equals(address, data)? { Ok(()) } else { Err(FlashError::Verify) }
    }
}

impl From<NorError> for FlashError {
    #[inline]
    fn from(error: NorError) -> Self {
        Self::Nor(error)
    }
}

/// The drive in the host tests: the driver on the chip double of `nor_host`, with cells the test
/// loads (a made-up drive from mcu/testdata/drive.rs).
#[cfg(feature = "test-support")]
pub mod host {
    use crate::nor_host::{HostSpi, Wear};
    use std::vec::Vec;
    pub fn load(image: Vec<u8>) {
        assert_eq!(image.len(), super::CAPACITY as usize);
        HostSpi::Drive.load(image);
    }
    pub fn image() -> Vec<u8> {
        HostSpi::Drive.cells()
    }
    /// Erases and programs since `load`.
    pub fn wear() -> Wear {
        HostSpi::Drive.wear()
    }
    /// From now on every write fails its read-back.
    pub fn wear_out() {
        HostSpi::Drive.wear_out();
    }
    /// The driver on the chip double (an ID of the known list, no register touched).
    pub fn flash(clock: super::Clock) -> super::SpiFlash {
        // SAFETY: host build: the PAC handle is a zero-sized token; no register is ever accessed
        // through it.
        let spi = unsafe { super::pac::Peripherals::steal() }.SPI0;
        super::SpiFlash { spi, id: super::JEDEC_GD25Q64, clock }
    }
}
