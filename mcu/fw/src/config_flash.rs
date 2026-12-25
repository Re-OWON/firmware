//! SPI1 = the FPGA configuration flash: mode 0, master, APB1/8 = 7.5 MHz, PB12 = CS (GPIO), PB13
//! SCK, PB14 MISO, PB15 MOSI. The FPGA loads itself from this flash, so the pins are borrowed per
//! operation only and floated afterwards (inputs): between operations the bus belongs to the FPGA.
//! Writes: every erase/program address passes `fpgamap::image::erase_ok` (a 64 KiB block) /
//! `program_ok` (one page in slot A [0, 0x0C0000) or slot B [0x100000, 0x200000); block 0x0D0000 is
//! never programmed); no chip-erase command. Bus gate (`fpgamap::spi1bus::write_gate`): reg 0x49 ==
//! 1 for 20 reads in a row, or a quiet bus over 50 ms, else `BusBusy` (an FPGA without a configured
//! image may still drive the bus).

use crate::clock::Clock;
use crate::gpio::PinMode;
use crate::nor::{Nor, NorError, Spi as _};
use crate::ports::{HighModes, PortB};
use fpgamap::{image, spi1bus};
use gd32f3::gd32f303 as pac;

const CMD_BLOCK_ERASE_64K: u8 = 0xD8;
/// CTL0 PSC = 0b010: PCLK1 / 8 = 7.5 MHz at APB1 = 60 MHz.
const PSC_DIV8: u8 = 0b010;
/// 6 s at 120 MHz (64 KiB block erase max ~2 s in the GD25/MX25/W25 class, page program max 5 ms).
const BUSY_TIMEOUT_CYCLES: u32 = 720_000_000;
const PIN_CS: u8 = 12;
/// PB12..PB15 (CS, SCK, MISO, MOSI) while an operation runs.
const BUS_MODES: HighModes = HighModes::new(
    PIN_CS,
    [
        PinMode::OutputPushPull50MHz,
        PinMode::AlternatePushPull50MHz,
        PinMode::InputFloating,
        PinMode::AlternatePushPull50MHz,
    ],
);
/// The same pins between operations.
const RELEASED: HighModes = HighModes::new(PIN_CS, [PinMode::InputFloating; 4]);
/// PB12..PB15 released (the one writer): SPI1 between operations, the FPGA bus boot init, the FPGA
/// reload.
#[inline(always)]
pub(crate) fn release_pins(gpiob: &PortB) {
    gpiob.set_high_modes(RELEASED);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spi1Error {
    /// Address/length outside the writable ranges (fpgamap::image erase_ok / program_ok): refused
    /// before any bus access.
    Refused,
    /// No flash answers (ID 000000 / FFFFFF): refused before any erase/program.
    NoChip(u32),
    /// The chip refused or did not finish an erase or a program, or the SPI block is stuck.
    Nor(NorError),
    /// Gate: 0x49 not 1 for 20 reads and the bus not quiet; refused before any bus access.
    BusBusy(spi1bus::Busy),
}

impl Spi1Error {
    /// False for the refusals before any bus access (`Refused`, `BusBusy`) and for `NoChip`
    /// (no erase / program started): the flash itself was not touched.
    pub fn reached_flash(&self) -> bool {
        !matches!(self, Spi1Error::Refused | Spi1Error::NoChip(_) | Spi1Error::BusBusy(_))
    }
}

pub struct Spi1Flash {
    spi: pac::SPI1,
    clock: Clock,
}

impl Spi1Flash {
    /// Clock on, peripheral configured but disabled; the pins stay floating (FPGA bus) until an
    /// operation.
    pub fn new(spi: pac::SPI1, rcu: &pac::RCU, clock: Clock) -> Self {
        rcu.apb1en.modify(|_, w| w.spi1en().set_bit());
        // Mode 0, master, 8 bit, MSB first, software NSS held high (CS is PB12 by GPIO).
        // SAFETY: PSC_DIV8 = 0b010 is a constant of this file and fits the 3-bit PSC field; `new`
        // owns SPI1, which is still disabled.
        spi.ctl0.write(|w| unsafe {
            w.mstmod().set_bit().swnssen().set_bit().swnss().set_bit().psc().bits(PSC_DIV8)
        });
        Spi1Flash { spi, clock }
    }

    /// `new` on the chip double (drivers/src/nor_host.rs): no register write.
    #[cfg(test)]
    pub(crate) fn host(spi: pac::SPI1, clock: Clock) -> Self {
        Spi1Flash { spi, clock }
    }

    /// FFFFFF, as with no chip on the bus, when the SPI block is stuck.
    pub fn read_id(&self, gpiob: &PortB) -> u32 {
        self.with_bus(gpiob, || self.nor(gpiob).read_id()).unwrap_or(0xFF_FFFF)
    }

    /// Read any address (reading never changes the flash). All ones, as with no chip on the bus,
    /// when the SPI block is stuck: every image check refuses that.
    pub fn read(&self, gpiob: &PortB, address: u32, buf: &mut [u8]) {
        if self.with_bus(gpiob, || self.nor(gpiob).read(address, buf)).is_err() {
            buf.fill(0xFF);
        }
    }

    /// CRC-32 (zlib) of `len` bytes from `address`, read in 256-byte chunks (watchdog kicked per
    /// chunk).
    pub fn read_crc32(&self, gpiob: &PortB, address: u32, len: u32, kick: &mut dyn FnMut()) -> u32 {
        let mut crc = 0;
        let mut buf = [0u8; 256];
        let mut done = 0u32;
        while done < len {
            let n = (len - done).min(256) as usize;
            self.read(gpiob, address.wrapping_add(done), &mut buf[..n]);
            crc = scope_core::crc::crc32(crc, &buf[..n]);
            done += n as u32;
            kick();
        }
        crc
    }

    /// Erase the 64 KiB block at `address` (fpgamap::image::erase_ok); `ready` reads reg 0x49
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

    /// Program `data` at `address` (slot A or slot B, inside one page; the page must be erased);
    /// `ready` reads reg 0x49 (gate).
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
        self.with_bus(gpiob, || self.nor(gpiob).program(address, data, kick))
            .map_err(Spi1Error::from)
    }

    /// 0x49 == 1 for 20 reads, else a QUIET_MS bus sample must be quiet
    /// (fpgamap::spi1bus::write_gate).
    // Cold (console S1E / S1W only): own section, out of the fast-flash hot zone (memory.x).
    #[inline(never)]
    fn bus_gate(
        &self,
        gpiob: &PortB,
        ready: &mut dyn FnMut() -> u16,
        kick: &mut dyn FnMut(),
    ) -> Result<(), Spi1Error> {
        spi1bus::write_gate(ready, || self.sample_bus(gpiob, spi1bus::QUIET_MS, kick))
            .map(|_| ())
            .map_err(Spi1Error::BusBusy)
    }

    /// Sample PB12 / PB13 / PB15 for `ms` with PB12-15 as floating inputs (no SPI1 access, nothing
    /// driven), then put the four pins back in the mode they had (between operations: floating; an
    /// operation's `with_bus` sets the SPI alternate function again).
    // Cold (console S1E / S1W only): own section, out of the fast-flash hot zone (memory.x).
    #[inline(never)]
    pub fn sample_bus(&self, gpiob: &PortB, ms: u32, kick: &mut dyn FnMut()) -> spi1bus::BusStats {
        use spi1bus::Pin;
        let before = gpiob.high_modes(RELEASED);
        release_pins(gpiob);
        let levels = || {
            let v = gpiob.levels();
            Pin::Cs.level(v & 1 << 12 != 0)
                | Pin::Sck.level(v & 1 << 13 != 0)
                | Pin::Mosi.level(v & 1 << 15 != 0)
        };
        let stats = spi1bus::sample(
            ms,
            crate::clock::CYCLES_PER_MS,
            || self.clock.now_cycles(),
            levels,
            kick,
        );
        gpiob.set_high_modes(before);
        stats
    }

    fn check_chip(&self, gpiob: &PortB) -> Result<(), Spi1Error> {
        match self.read_id(gpiob) {
            id @ (0 | 0xFF_FFFF) => Err(Spi1Error::NoChip(id)),
            _ => Ok(()),
        }
    }

    /// Take PB12-15 (CS high first), enable SPI1, run `op`, then disable SPI1 and float the pins
    /// again.
    fn with_bus<R>(&self, gpiob: &PortB, op: impl FnOnce() -> R) -> R {
        gpiob.set_pins(1 << PIN_CS);
        gpiob.set_high_modes(BUS_MODES);
        self.enable();
        let result = op();
        self.disable();
        release_pins(gpiob);
        result
    }

    #[cfg(not(test))]
    fn enable(&self) {
        self.spi.ctl0.modify(|_, w| w.spien().set_bit());
    }
    #[cfg(not(test))]
    fn disable(&self) {
        crate::nor::sent(self.spi.wire()); // a stuck block is switched off all the same
        self.spi.ctl0.modify(|_, w| w.spien().clear_bit());
    }
    /// The chip double (drivers/src/nor_host.rs) has no peripheral to switch.
    #[cfg(test)]
    fn enable(&self) {}
    #[cfg(test)]
    fn disable(&self) {}

    /// The NOR core on SPI1 with PB12 as CS (only inside `with_bus`, which owns the pins).
    fn nor<'a>(&'a self, gpiob: &'a PortB) -> Nor<'a, impl Fn(bool) + 'a> {
        let cs = move |high| {
            if high { gpiob.set_pins(1 << PIN_CS) } else { gpiob.clear_pins(1 << PIN_CS) }
        };
        Nor::new(self.spi.wire(), self.clock, BUSY_TIMEOUT_CYCLES, cs)
    }
}

impl From<NorError> for Spi1Error {
    fn from(error: NorError) -> Self {
        Self::Nor(error)
    }
}
