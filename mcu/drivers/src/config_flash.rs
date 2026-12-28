//! SPI1 = the FPGA configuration flash: mode 0, master, APB1/8 = 7.5 MHz, PB12 = CS (GPIO), PB13
//! SCK, PB14 MISO, PB15 MOSI. The FPGA loads itself from this flash, so the pins are borrowed per
//! operation only and floated afterwards (inputs): between operations the bus belongs to the FPGA.
//! Read only: nothing here erases or programs the chip.

use crate::clock::Clock;
use crate::gpio::PinMode;
use crate::nor::{Nor, Spi as _};
use crate::ports::{HighModes, PortB};
use gd32f3::gd32f303 as pac;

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
pub fn release_pins(gpiob: &PortB) {
    gpiob.set_high_modes(RELEASED);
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
    #[cfg(feature = "test-support")]
    pub fn host(spi: pac::SPI1, clock: Clock) -> Self {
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

    #[cfg(not(feature = "test-support"))]
    fn enable(&self) {
        self.spi.ctl0.modify(|_, w| w.spien().set_bit());
    }
    #[cfg(not(feature = "test-support"))]
    fn disable(&self) {
        crate::nor::sent(self.spi.wire()); // a stuck block is switched off all the same
        self.spi.ctl0.modify(|_, w| w.spien().clear_bit());
    }
    /// The chip double (drivers/src/nor_host.rs) has no peripheral to switch.
    #[cfg(feature = "test-support")]
    fn enable(&self) {}
    #[cfg(feature = "test-support")]
    fn disable(&self) {}

    /// The NOR core on SPI1 with PB12 as CS (only inside `with_bus`, which owns the pins).
    fn nor<'a>(&'a self, gpiob: &'a PortB) -> Nor<'a, impl Fn(bool) + 'a> {
        let cs = move |high| {
            if high { gpiob.set_pins(1 << PIN_CS) } else { gpiob.clear_pins(1 << PIN_CS) }
        };
        Nor::new(self.spi.wire(), self.clock, BUSY_TIMEOUT_CYCLES, cs)
    }
}
