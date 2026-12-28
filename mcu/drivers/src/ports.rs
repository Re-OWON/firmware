//! The GPIO ports and the RCU clock port the main loop still uses. A `Port` holds its PAC block by
//! value (main builds them before the boot drivers and lends them), so the boot drivers, the pass
//! functions and the drivers reach the registers only through the operations below: BOP/BC level
//! writes (atomic), ISTAT reads and read-modify-write of the 4-bit mode fields of chosen pins.
//! Never a whole CTL0/CTL1/OCTL write. The first port has a pin policy on top: `gpio.rs`.

use core::ops::Deref;

use crate::gpio::PinMode;
use gd32f3::gd32f303 as pac;
// one register layout for all ports
use pac::gpiob::RegisterBlock;

/// One general-purpose port, `P` = its PAC block.
pub struct Port<P> {
    regs: P,
}

/// What the port types hold: the PAC singletons.
#[cfg(not(feature = "test-support"))]
mod blocks {
    pub use gd32f3::gd32f303::{
        GPIOB as BlockB, GPIOC as BlockC, GPIOD as BlockD, GPIOE as BlockE, RCU as BlockRcu,
    };
}
/// What the port types hold in the host tests: blocks in RAM (`host::block`).
#[cfg(feature = "test-support")]
mod blocks {
    use gd32f3::gd32f303 as pac;
    pub type BlockB = &'static pac::gpiob::RegisterBlock;
    pub type BlockC = BlockB;
    pub type BlockD = BlockB;
    pub type BlockE = BlockB;
    pub type BlockRcu = &'static pac::rcu::RegisterBlock;
}

/// GPIOB: external power sense (PB0), USB D+ pull-up (PB1), DMM switch lines (PB5..PB8), light of
/// the Run/Stop key (PB9, `RunLight`), SPI1 flash bus (PB12..PB15).
pub type PortB = Port<blocks::BlockB>;
/// GPIOC: keypad rows and columns, battery divider (PC5).
pub type PortC = Port<blocks::BlockC>;
/// GPIOD: EXMC FPGA bus pins, DMM switch lines (PD3, PD6).
pub type PortD = Port<blocks::BlockD>;
/// GPIOE: keypad rows, EXMC FPGA bus pins.
pub type PortE = Port<blocks::BlockE>;

/// The modes of a group of neighbouring pins 8..15: their fields in CTL1.
#[derive(Clone, Copy)]
pub struct HighModes {
    fields: u32,
    value: u32,
}

impl HighModes {
    /// `modes` on the pins from `first` (8..15) up, one pin per entry.
    pub const fn new<const N: usize>(first: u8, modes: [PinMode; N]) -> Self {
        let mut group = HighModes { fields: 0, value: 0 };
        let mut index = 0;
        while index < N {
            let shift = (first as u32 - 8 + index as u32) * 4;
            group.fields |= 0xF << shift;
            group.value |= modes[index].at(shift);
            index += 1;
        }
        group
    }
}

impl<P: Deref<Target = RegisterBlock>> Port<P> {
    #[inline]
    pub fn new(regs: P) -> Self {
        Port { regs }
    }

    /// Drive the pins of `mask` (bit n = pin n) high: BOP, atomic.
    #[inline(always)]
    pub fn set_pins(&self, mask: u16) {
        // SAFETY: BOP is write-1-to-act, every 32-bit word is valid; only the pins in `mask` change
        // (the high half of BOP would clear pins, so the mask is 16 bit).
        self.regs.bop.write(|w| unsafe { w.bits(u32::from(mask)) });
    }

    /// Drive the pins of `mask` low: BC, atomic.
    #[inline(always)]
    pub fn clear_pins(&self, mask: u16) {
        // SAFETY: BC is write-1-to-act, every 32-bit word is valid; only the pins in `mask` change.
        self.regs.bc.write(|w| unsafe { w.bits(u32::from(mask)) });
    }

    /// Drive the pins of `mask` to their bits in `levels`, all in the same write (BOP: bits 0 to 15
    /// drive high, 16 to 31 low).
    #[inline]
    pub fn write_pins(&self, mask: u16, levels: u16) {
        let (high, low) = (mask & levels, mask & !levels);
        // SAFETY: BOP is write-1-to-act, every 32-bit word is valid; only the pins in `mask`
        // change.
        self.regs.bop.write(|w| unsafe { w.bits(u32::from(low) << 16 | u32::from(high)) });
    }

    /// Drive one pin 0..15 high (BOP) or low (BC).
    #[inline]
    pub fn set_level(&self, pin: u8, high: bool) {
        debug_assert!(pin < 16);
        if high { self.set_pins(1 << pin) } else { self.clear_pins(1 << pin) }
    }

    /// The levels the pins of the host tests' port have from now on (`levels`).
    #[cfg(feature = "test-support")]
    pub fn host_set_levels(&self, levels: u16) {
        crate::host::set(&self.regs.istat, u32::from(levels));
    }

    /// Input levels of all 16 pins (ISTAT).
    #[inline(always)]
    pub fn levels(&self) -> u32 {
        self.regs.istat.read().bits()
    }

    /// Mode of one pin 0..15: read-modify-write of its field only.
    #[inline(always)]
    pub fn set_mode(&self, pin: u8, mode: PinMode) {
        debug_assert!(pin < 16);
        let shift = u32::from(pin % 8) * 4;
        let (field, value) = (0xF << shift, mode.at(shift));
        if pin < 8 { self.replace_low(field, value) } else { self.replace_high(field, value) }
    }

    /// Mode of every pin of `mask` (bit n = pin n): one read-modify-write of CTL0 (pins 0..7), then
    /// one of CTL1 (pins 8..15), each only when `mask` has pins there.
    #[inline]
    pub fn set_modes(&self, mask: u32, mode: PinMode) {
        // (field bits, value) of the pins of an 8-pin half in its 32-bit configuration register
        let fields = |half: u32| {
            (0..8)
                .filter(|p| half & (1 << p) != 0)
                .fold((0, 0), |(m, v), p| (m | 0xF << (p * 4), v | mode.at(p * 4)))
        };
        let ((m0, v0), (m1, v1)) = (fields(mask & 0xFF), fields(mask >> 8 & 0xFF));
        if m0 != 0 {
            self.replace_low(m0, v0);
        }
        if m1 != 0 {
            self.replace_high(m1, v1);
        }
    }

    /// Modes of a pin group in one read-modify-write of CTL1.
    #[inline]
    pub fn set_high_modes(&self, group: HighModes) {
        self.replace_high(group.fields, group.value);
    }

    /// CTL0 (pins 0..7): the bits of `fields` become `value`.
    #[inline(always)]
    fn replace_low(&self, fields: u32, value: u32) {
        // SAFETY: the word keeps every bit outside `fields`; the callers above pass whole 4-bit pin
        // fields and `PinMode` values shifted into them.
        self.regs.ctl0.modify(|r, w| unsafe { w.bits((r.bits() & !fields) | value) });
    }

    /// CTL1 (pins 8..15): the bits of `fields` become `value`.
    #[inline(always)]
    fn replace_high(&self, fields: u32, value: u32) {
        // SAFETY: as in `replace_low`.
        self.regs.ctl1.modify(|r, w| unsafe { w.bits((r.bits() & !fields) | value) });
    }
}

/// PB9: the two-colour light behind the Run/Stop key. A driven pin always shows one of the colours;
/// only a floating pin is dark.
const RUN_LIGHT: u8 = 9;
/// The pin level of green, as seen on the unit; the other level is red.
const GREEN_LEVEL: bool = false;

/// The colours of the Run/Stop key's light.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Light {
    Green,
    Red,
}

/// The owner of PB9: built once per firmware, from then on the pin is driven.
pub struct RunLight(());

impl RunLight {
    /// Port clock on, then the level before the pin becomes an output, so the first colour is
    /// `first`.
    #[inline]
    pub fn take(port: &PortB, rcu: &pac::rcu::RegisterBlock, first: Light) -> Self {
        rcu.apb2en.modify(|_, w| w.pben().set_bit());
        let light = RunLight(());
        light.set(port, first);
        port.set_mode(RUN_LIGHT, PinMode::OutputPushPull2MHz);
        light
    }

    #[inline]
    pub fn set(&self, port: &PortB, light: Light) {
        port.set_level(RUN_LIGHT, (light == Light::Green) == GREEN_LEVEL);
    }

    /// The driven level (output latch) and the 4-bit mode field of the pin, as the port has them.
    pub fn pin(&self, port: &PortB) -> (bool, u8) {
        let latch = port.regs.octl.read().bits() >> RUN_LIGHT & 1;
        let mode = port.regs.ctl1.read().bits() >> ((RUN_LIGHT - 8) * 4) & 0xF;
        (latch != 0, mode as u8)
    }
}

/// RCU: the clock enables the loop switches at run time.
pub struct Rcu {
    regs: blocks::BlockRcu,
}

impl Rcu {
    #[inline]
    pub fn new(regs: blocks::BlockRcu) -> Self {
        Rcu { regs }
    }

    /// GPIOB clock on (APB2EN).
    #[inline]
    pub fn enable_gpiob(&self) {
        self.regs.apb2en.modify(|_, w| w.pben().set_bit());
    }

    /// USART1 clock on (APB1EN): the DMM link.
    #[inline]
    pub fn enable_usart1(&self) {
        self.regs.apb1en.modify(|_, w| w.usart1en().set_bit());
    }
}

#[cfg(all(test, feature = "test-support"))]
mod tests {
    use super::*;

    /// A wrong level or mode shows as swapped colours or a dark light; a wrong field of CTL1 takes
    /// the pins of the configuration flash with it.
    #[test]
    fn run_light_drives_pb9_low_for_green_and_high_for_red() {
        const PB9: u32 = 1 << 9;
        // CTL1 after a reset: every pin a floating input; PB9 becomes a 2 MHz push-pull output
        const RESET_MODES: u32 = 0x4444_4444;
        const LIT_MODES: u32 = 0x4444_4424;
        for (light, high, low) in [(Light::Green, 0, PB9), (Light::Red, PB9, 0)] {
            let regs: &'static RegisterBlock = crate::host::block();
            let rcu: &'static pac::rcu::RegisterBlock = crate::host::block();
            crate::host::set(&regs.ctl1, RESET_MODES);
            RunLight::take(&PortB::new(regs), rcu, light);
            // SAFETY: the registers' own cells in the RAM blocks above (the PAC has no read of
            // the write-only BOP and BC).
            let (bop, bc) =
                unsafe { (regs.bop.as_ptr().read_volatile(), regs.bc.as_ptr().read_volatile()) };
            assert_eq!((bop, bc), (high, low), "{light:?}");
            assert_eq!(regs.ctl1.read().bits(), LIT_MODES);
            assert!(rcu.apb2en.read().pben().bit_is_set());
        }
    }
}
