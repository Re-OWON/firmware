//! SPI0 NOR flash = the user drive `1:` (FatFs, 4096-byte sectors).
//! Chip: 8 MB, 64 Mbit NOR; this device = JEDEC 0xC84017 (GigaDevice GD25Q64, read over SWD); the stock app expects 0xC22017 (Macronix
//! MX25L64). Stock disk_initialize compares with 0xC22017 but returns OK either way (stock app 0x08031076), so both IDs are accepted;
//! any other ID (dead bus 000000/ffffff) = no drive; stock: SPI0 mode 0, master, 8 bit, APB2/8 = 15 MHz, PA4 = chip
//! select (GPIO), PA5 SCK, PA6 MISO, PA7 MOSI (default pin map, no AFIO remap).
//! Commands used: 0x9F read ID, 0x03 read, 0x05 read status (WIP = bit 0), 0x06 write enable, 0x20 4 KB sector
//! erase, 0x02 page program (256 B). Erase/program waits kick the watchdog through the `kick` callback.

use crate::gpio::{PinMode, PortA, ReservedPin};
use crate::clock::Clock;
use crate::nor::{Nor, NorError};
use gd32f3::gd32f303 as pac;

pub const SECTOR_SIZE: usize = 4096;
pub const PAGE_SIZE: usize = 256;
pub const CAPACITY: u32 = 8 * 1024 * 1024;
pub const JEDEC_MX25L64: u32 = 0xC2_20_17;
pub const JEDEC_GD25Q64: u32 = 0xC8_40_17;
/// Same command set, 4 KB sector erase, 256 B pages, 8 MB; erase/program maxima inside BUSY_TIMEOUT_CYCLES.
const KNOWN_IDS: [u32; 2] = [JEDEC_MX25L64, JEDEC_GD25Q64];

const PIN_CS: u8 = 4;
const PIN_SCK: u8 = 5;
const PIN_MISO: u8 = 6;
const PIN_MOSI: u8 = 7;
/// CTL0 PSC = 0b010: PCLK2 / 8 = 15 MHz at APB2 = 120 MHz (stock rate).
const PSC_DIV8: u8 = 0b010;

const CMD_SECTOR_ERASE_4K: u8 = 0x20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlashError {
    /// JEDEC ID read at init (not in KNOWN_IDS: the driver refuses to erase/program).
    WrongId(u32),
    Pin(ReservedPin),
    /// Write enable latch not set after 0x06.
    WriteEnable,
    OutOfRange,
    /// WIP still set after `BUSY_TIMEOUT_CYCLES` (a stuck chip must not hang the firmware).
    Timeout,
    /// Read-back after a sector write differs from the data (SpiFlash::write_sector verifies itself).
    Verify,
    /// drive::Drive without a flash (failed init); its callers check `present` first, so never seen in practice.
    NoDrive,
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
    pub fn new(spi: pac::SPI0, rcu: &pac::RCU, port: &mut PortA, clock: Clock) -> Result<Self, FlashError> {
        rcu.apb2en.modify(|_, w| w.spi0en().set_bit());
        // CS high (deselected) before the pin becomes an output.
        port.set_level(PIN_CS, true).map_err(FlashError::Pin)?;
        port.configure(PIN_CS, PinMode::OutputPushPull50MHz).map_err(FlashError::Pin)?;
        port.configure(PIN_SCK, PinMode::AlternatePushPull50MHz).map_err(FlashError::Pin)?;
        port.configure(PIN_MISO, PinMode::InputFloating).map_err(FlashError::Pin)?;
        port.configure(PIN_MOSI, PinMode::AlternatePushPull50MHz).map_err(FlashError::Pin)?;
        // Mode 0 (CKPL = 0, CKPH = 0), master, 8 bit, MSB first, software NSS held high (internal; CS is PA4 by GPIO).
        spi.ctl0.write(|w| unsafe {
            w.mstmod().set_bit().swnssen().set_bit().swnss().set_bit().psc().bits(PSC_DIV8)
        });
        spi.ctl0.modify(|_, w| w.spien().set_bit());
        let mut flash = SpiFlash { spi, id: 0, clock };
        let id = flash.read_id(port);
        if !KNOWN_IDS.contains(&id) {
            return Err(FlashError::WrongId(id));
        }
        flash.id = id;
        Ok(flash)
    }

    pub fn id(&self) -> u32 {
        self.id
    }

    pub fn read_id(&self, port: &PortA) -> u32 {
        self.nor(port).read_id()
    }

    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn read(&self, port: &PortA, address: u32, buf: &mut [u8]) -> Result<(), FlashError> {
        Self::check_range(address, buf.len())?;
        #[cfg(test)]
        host::read(address, buf);
        #[cfg(not(test))]
        self.nor(port).read(address, buf);
        Ok(())
    }

    /// True when the flash at `address` already holds `data` (a rewrite would only wear the sector).
    pub fn equals(&self, port: &PortA, address: u32, data: &[u8]) -> Result<bool, FlashError> {
        Self::check_range(address, data.len())?;
        #[cfg(test)]
        return Ok(host::equals(address, data));
        #[cfg(not(test))]
        Ok(self.nor(port).equals(address, data))
    }

    /// Erase one 4 KB sector, program it with `data` (exactly one sector; pages that are all 0xFF are skipped) and read
    /// it back (`Verify`: a failed program must not pass as written).
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn write_sector(&self, port: &PortA, address: u32, data: &[u8], kick: &mut dyn FnMut()) -> Result<(), FlashError> {
        if data.len() != SECTOR_SIZE || address as usize % SECTOR_SIZE != 0 {
            return Err(FlashError::OutOfRange);
        }
        Self::check_range(address, SECTOR_SIZE)?;
        #[cfg(test)]
        return host::write_sector(address, data);
        let nor = self.nor(port);
        nor.erase(CMD_SECTOR_ERASE_4K, address, kick)?;
        for (index, page) in data.chunks(PAGE_SIZE).enumerate() {
            if page.iter().all(|&b| b == 0xFF) {
                continue;
            }
            nor.program(address + (index * PAGE_SIZE) as u32, page, kick)?;
        }
        if nor.equals(address, data) { Ok(()) } else { Err(FlashError::Verify) }
    }

    fn check_range(address: u32, len: usize) -> Result<(), FlashError> {
        match address.checked_add(len as u32) {
            Some(end) if end <= CAPACITY => Ok(()),
            _ => Err(FlashError::OutOfRange),
        }
    }

    /// The NOR core on SPI0 with PA4 as CS (a PortA level error is ignored, as PA4 was configured at init).
    fn nor<'a>(&'a self, port: &'a PortA) -> Nor<'a, impl Fn(bool) + 'a> {
        let cs = move |high| { let _ = port.set_level(PIN_CS, high); };
        Nor { spi: &self.spi, clock: self.clock, timeout: BUSY_TIMEOUT_CYCLES, cs }
    }
}

impl SpiFlash {
    /// Program `data` inside one page without an erase (bits only go from 1 to 0) and read it back: the journal records
    /// of crate `fat`. The app's only: the bootloader has no caller.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn program(&self, port: &PortA, address: u32, data: &[u8], kick: &mut dyn FnMut()) -> Result<(), FlashError> {
        Self::check_range(address, data.len())?;
        if address as usize % PAGE_SIZE + data.len() > PAGE_SIZE {
            return Err(FlashError::OutOfRange);
        }
        #[cfg(test)]
        return host::program(address, data);
        let nor = self.nor(port);
        nor.program(address, data, kick)?;
        if nor.equals(address, data) { Ok(()) } else { Err(FlashError::Verify) }
    }
}

impl From<NorError> for FlashError {
    fn from(error: NorError) -> Self {
        match error { NorError::WriteEnable => Self::WriteEnable, NorError::Timeout => Self::Timeout }
    }
}

/// FWHOST host test double (console_cmd/host_harness.rs): the drive is a per-thread RAM image (an SPI0 dump of the unit,
/// not published); read / equals / write_sector / program work on it, nothing else is reached.
#[cfg(test)]
pub(crate) mod host {
    use std::{cell::RefCell, vec::Vec};
    std::thread_local!(static IMAGE: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) });
    pub(crate) fn load(image: Vec<u8>) {
        assert_eq!(image.len(), super::CAPACITY as usize);
        IMAGE.with(|i| *i.borrow_mut() = image);
    }
    pub(crate) fn image() -> Vec<u8> {
        IMAGE.with(|i| i.borrow().clone())
    }
    pub(crate) fn read(address: u32, buf: &mut [u8]) {
        let a = address as usize;
        IMAGE.with(|i| buf.copy_from_slice(&i.borrow()[a..a + buf.len()]));
    }
    pub(crate) fn equals(address: u32, data: &[u8]) -> bool {
        let a = address as usize;
        IMAGE.with(|i| i.borrow()[a..a + data.len()] == *data)
    }
    pub(crate) fn write_sector(address: u32, data: &[u8]) -> Result<(), super::FlashError> {
        let a = address as usize;
        IMAGE.with(|i| i.borrow_mut()[a..a + data.len()].copy_from_slice(data));
        Ok(())
    }
    pub(crate) fn program(address: u32, data: &[u8]) -> Result<(), super::FlashError> {
        let a = address as usize;
        IMAGE.with(|i| i.borrow_mut()[a..a + data.len()].iter_mut().zip(data).for_each(|(b, d)| *b &= d));
        if equals(address, data) { Ok(()) } else { Err(super::FlashError::Verify) }
    }
    /// The driver over the RAM image (an ID of the known list, no register touched).
    pub(crate) fn flash(clock: super::Clock) -> super::SpiFlash {
        // SAFETY: host build: the PAC handle is a zero-sized token; no register is ever accessed through it.
        let spi = unsafe { super::pac::Peripherals::steal() }.SPI0;
        super::SpiFlash { spi, id: super::JEDEC_GD25Q64, clock }
    }
}
