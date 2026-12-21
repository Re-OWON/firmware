//! SPI1 = the FPGA configuration flash (../docs/10 'SPI1' row, docs/18 layout): SPI1 0x40003800, mode 0, master, 8 bit,
//! APB1/8 = 7.5 MHz (stock rate), PB12 = CS (GPIO), PB13 SCK, PB14 MISO, PB15 MOSI. The FPGA loads itself from this
//! flash, so the pins are borrowed per operation only and floated afterwards (stock floats PB12-15 before any reload,
//! docs/18 'MCU prerequisites'): between operations the bus belongs to the FPGA.
//! Writes: every erase/program address passes `fpgamap::image::erase_ok` (any 64 KiB block of the chip) /
//! `program_ok` (one page in slot A [0, 0x0C0000), the one image, or slot B [0x100000, 0x200000), the A/B target; the
//! jump-record block 0x0D0000 is never programmed). There is no chip-erase command in this file.
//! Bus gate (recovery review, fpgamap::spi1bus::write_gate): after the address check and before any bus access an
//! erase/program needs reg 0x49 == 1 for 20 reads in a row, or a quiet bus over 50 ms (PB12 high, no PB13 edge) sampled
//! with PB12-15 as floating inputs; else `BusBusy` (console `ERR bus busy ...`): an FPGA without a configured image may
//! still drive this bus. `sample_bus` is also the read-only console probe `S1BUS? <ms>`.
//! Commands: 0x9F ID, 0x03 read, 0x05 status (WIP bit 0, WEL bit 1), 0x06 write enable, 0xD8 64 KiB block erase,
//! 0x02 page program. Busy waits kick the watchdog and time out (a stuck chip must not hang the firmware).

use fpgamap::{image, spi1bus};
use crate::clock::Clock;
use crate::nor::{Nor, NorError};
use crate::ports::PortB;
use gd32f3::gd32f303 as pac;

const CMD_BLOCK_ERASE_64K: u8 = 0xD8;
/// CTL0 PSC = 0b010: PCLK1 / 8 = 7.5 MHz at APB1 = 60 MHz (stock rate).
const PSC_DIV8: u8 = 0b010;
/// 6 s at 120 MHz (64 KiB block erase max ~2 s in the GD25/MX25/W25 class, page program max 5 ms).
const BUSY_TIMEOUT_CYCLES: u32 = 720_000_000;
/// GPIOB CTL1 nibbles of PB12..PB15 (bits 16..31): CS output push-pull 50 MHz, SCK AF push-pull, MISO input floating,
/// MOSI AF push-pull; released = all four input floating (0b0100, the stock state).
const CTL1_PB12_15_SPI: u32 = 0b1011_0100_1011_0011 << 16;
const CTL1_PB12_15_MASK: u32 = 0xFFFF << 16;
const PIN_CS: u32 = 12;
/// PB12..PB15 released (the one writer): SPI1 between operations, the FPGA bus boot init, the FPGA reload.
#[inline(always)]
pub(crate) fn release_pins(gpiob: &PortB) { gpiob.replace_high_config(CTL1_PB12_15_MASK, 0b0100_0100_0100_0100 << 16) }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spi1Error {
    /// Address/length outside the writable ranges (fpgamap::image erase_ok / program_ok): refused before any bus access.
    Refused,
    /// No flash answers (ID 000000 / FFFFFF): refused before any erase/program.
    NoChip(u32),
    WriteEnable,
    Timeout,
    /// Gate: 0x49 not 1 for 20 reads and the bus not quiet; refused before any bus access.
    BusBusy(spi1bus::Busy),
}

pub struct Spi1Flash {
    spi: pac::SPI1,
    clock: Clock,
}

impl Spi1Flash {
    /// Clock on, peripheral configured but disabled; the pins stay floating (FPGA bus) until an operation.
    pub fn new(spi: pac::SPI1, rcu: &pac::RCU, clock: Clock) -> Self {
        rcu.apb1en.modify(|_, w| w.spi1en().set_bit());
        // Mode 0, master, 8 bit, MSB first, software NSS held high (CS is PB12 by GPIO).
        spi.ctl0.write(|w| unsafe { w.mstmod().set_bit().swnssen().set_bit().swnss().set_bit().psc().bits(PSC_DIV8) });
        Spi1Flash { spi, clock }
    }

    /// FWHOST host double of `new` (console_cmd/host_harness.rs `Hw`): no register write; no harness line reaches SPI1.
    #[cfg(test)]
    pub(crate) fn host(spi: pac::SPI1, clock: Clock) -> Self {
        Spi1Flash { spi, clock }
    }

    #[cfg_attr(target_os = "none", optimize(size))] // FB2-D3: slow zone = cold, size
    pub fn read_id(&self, gpiob: &PortB) -> u32 {
        self.with_bus(gpiob, || self.nor(gpiob).read_id())
    }

    /// Read any address (reading never changes the flash).
    pub fn read(&self, gpiob: &PortB, address: u32, buf: &mut [u8]) {
        self.with_bus(gpiob, || self.nor(gpiob).read(address, buf))
    }

    /// CRC-32 (zlib) of `len` bytes from `address`, read in 256-byte chunks (watchdog kicked per chunk).
    pub fn read_crc32(&self, gpiob: &PortB, address: u32, len: u32, kick: &mut dyn FnMut()) -> u32 {
        let mut crc = 0;
        let mut buf = [0u8; 256];
        let mut done = 0u32;
        while done < len {
            let n = (len - done).min(256) as usize;
            self.read(gpiob, address.wrapping_add(done), &mut buf[..n]);
            crc = fpgamap::crc::crc32(crc, &buf[..n]);
            done += n as u32;
            kick();
        }
        crc
    }

    /// Erase the 64 KiB block at `address` (any block of the chip, fpgamap::image::erase_ok); `ready` reads reg 0x49
    /// (gate).
    pub fn erase_block(
        &self,
        gpiob: &PortB,
        address: u32,
        ready: &mut dyn FnMut() -> u16,
        kick: &mut dyn FnMut(),
    ) -> Result<(), Spi1Error> {
        if !image::erase_ok(address) {
            return Err(Spi1Error::Refused);
        }
        self.bus_gate(gpiob, ready, kick)?;
        self.check_chip(gpiob)?;
        let erase = || self.nor(gpiob).erase(CMD_BLOCK_ERASE_64K, address, kick);
        self.with_bus(gpiob, erase).map_err(Spi1Error::from)
    }

    /// Program `data` at `address` (slot A or slot B, inside one page; the page must be erased); `ready` reads reg 0x49
    /// (gate).
    pub fn program(
        &self,
        gpiob: &PortB,
        address: u32,
        data: &[u8],
        ready: &mut dyn FnMut() -> u16,
        kick: &mut dyn FnMut(),
    ) -> Result<(), Spi1Error> {
        if !image::program_ok(address, data.len() as u32) {
            return Err(Spi1Error::Refused);
        }
        self.bus_gate(gpiob, ready, kick)?;
        self.check_chip(gpiob)?;
        self.with_bus(gpiob, || self.nor(gpiob).program(address, data, kick)).map_err(Spi1Error::from)
    }

    /// 0x49 == 1 for 20 reads, else a QUIET_MS bus sample must be quiet (fpgamap::spi1bus::write_gate).
    // Cold (console S1E / S1W / S1BUS? only): own section, out of the fast-flash hot zone (memory.x).
    #[inline(never)]
    fn bus_gate(&self, gpiob: &PortB, ready: &mut dyn FnMut() -> u16, kick: &mut dyn FnMut()) -> Result<(), Spi1Error> {
        spi1bus::write_gate(ready, || self.sample_bus(gpiob, spi1bus::QUIET_MS, kick)).map(|_| ()).map_err(Spi1Error::BusBusy)
    }

    /// Sample PB12 / PB13 / PB15 for `ms` with PB12-15 as floating inputs (no SPI1 access, nothing driven),
    /// then put the four pins back in the mode they had (between operations: floating; an operation's `with_bus` sets
    /// the SPI alternate function again).
    // Cold (console S1E / S1W / S1BUS? only): own section, out of the fast-flash hot zone (memory.x).
    #[inline(never)]
    pub fn sample_bus(&self, gpiob: &PortB, ms: u32, kick: &mut dyn FnMut()) -> spi1bus::BusStats {
        let before = gpiob.high_config() & CTL1_PB12_15_MASK;
        release_pins(gpiob);
        let levels = || {
            let v = gpiob.levels();
            ((v >> 12 & 1) << spi1bus::CS | (v >> 13 & 1) << spi1bus::SCK | (v >> 15 & 1) << spi1bus::MOSI) as u8
        };
        let stats = spi1bus::sample(ms, crate::clock::CYCLES_PER_MS, || self.clock.now_cycles(), levels, || kick());
        gpiob.replace_high_config(CTL1_PB12_15_MASK, before);
        stats
    }

    fn check_chip(&self, gpiob: &PortB) -> Result<(), Spi1Error> {
        match self.read_id(gpiob) {
            id @ (0 | 0xFF_FFFF) => Err(Spi1Error::NoChip(id)),
            _ => Ok(()),
        }
    }

    /// Take PB12-15 (CS high first), enable SPI1, run `op`, then disable SPI1 and float the pins again.
    fn with_bus<R>(&self, gpiob: &PortB, op: impl FnOnce() -> R) -> R {
        gpiob.set_pins(1 << PIN_CS);
        gpiob.replace_high_config(CTL1_PB12_15_MASK, CTL1_PB12_15_SPI);
        self.spi.ctl0.modify(|_, w| w.spien().set_bit());
        let result = op();
        while self.spi.stat.read().trans().bit_is_set() {}
        self.spi.ctl0.modify(|_, w| w.spien().clear_bit());
        release_pins(gpiob);
        result
    }

    /// The NOR core on SPI1 with PB12 as CS (only inside `with_bus`, which owns the pins).
    fn nor<'a>(&'a self, gpiob: &'a PortB) -> Nor<'a, impl Fn(bool) + 'a> {
        let cs = move |high| if high { gpiob.set_pins(1 << PIN_CS) } else { gpiob.clear_pins(1 << PIN_CS) };
        Nor { spi: &self.spi, clock: self.clock, timeout: BUSY_TIMEOUT_CYCLES, cs }
    }
}

impl From<NorError> for Spi1Error {
    fn from(error: NorError) -> Self {
        match error { NorError::WriteEnable => Self::WriteEnable, NorError::Timeout => Self::Timeout }
    }
}
