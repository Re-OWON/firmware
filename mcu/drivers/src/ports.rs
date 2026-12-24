//! GPIOB / GPIOC / GPIOD / GPIOE ports and the RCU clock port the main loop still uses. Like
//! `gpio::PortA` each port holds its PAC block by value (main builds them before the boot drivers
//! and lends them), so the boot drivers, the pass functions and the drivers reach the registers
//! only through the operations below: BOP/BC level writes (atomic), ISTAT reads and
//! read-modify-write of the 4-bit pin configuration nibbles of one pin or of a pin mask, or of a
//! mask of the high configuration register (CTL1, pins 8..15). Never a whole CTL0/CTL1/OCTL write.

use gd32f3::gd32f303 as pac;

/// One general-purpose port: the operations the keypad, the USB pull-up, the SPI1 flash bus, the
/// FPGA bus, the battery ADC and the DMM switch lines use.
macro_rules! general_port {
    ($name:ident, $regs:ident, $doc:literal) => {
        #[doc = $doc]
        pub struct $name {
            regs: pac::$regs,
        }

        impl $name {
            #[inline]
            pub fn new(regs: pac::$regs) -> Self {
                $name { regs }
            }

            /// Drive the pins of `mask` (bit n = pin n) high: BOP, atomic.
            #[inline(always)]
            pub fn set_pins(&self, mask: u16) {
                // SAFETY: BOP is write-1-to-act, every 32-bit word is valid; only the pins in
                // `mask` change (the high half of BOP would clear pins, so the mask is 16 bit).
                self.regs.bop.write(|w| unsafe { w.bits(u32::from(mask)) });
            }

            /// Drive the pins of `mask` low: BC, atomic.
            #[inline(always)]
            pub fn clear_pins(&self, mask: u16) {
                // SAFETY: BC is write-1-to-act, every 32-bit word is valid; only the pins in `mask`
                // change.
                self.regs.bc.write(|w| unsafe { w.bits(u32::from(mask)) });
            }

            /// Drive one pin 0..15 high (BOP) or low (BC).
            #[inline]
            pub fn set_level(&self, pin: u8, high: bool) {
                debug_assert!(pin < 16);
                if high { self.set_pins(1 << pin) } else { self.clear_pins(1 << pin) }
            }

            /// Input levels of all 16 pins (ISTAT).
            #[inline(always)]
            pub fn levels(&self) -> u32 {
                self.regs.istat.read().bits()
            }

            /// Configuration nibble (CTL[1:0] << 2 | MD[1:0]) of one pin 0..15: read-modify-write
            /// of its nibble only.
            #[inline(always)]
            pub fn set_pin_config(&self, pin: u32, nibble: u32) {
                let shift = (pin % 8) * 4;
                if pin < 8 {
                    // SAFETY: the word keeps all fields but this pin's; the contract is `pin` < 16
                    // and `nibble` <= 0xF (callers pass constants).
                    self.regs.ctl0.modify(|r, w| unsafe {
                        w.bits((r.bits() & !(0xF << shift)) | (nibble << shift))
                    });
                } else {
                    // SAFETY: the word keeps all fields but this pin's; the contract is `pin` < 16
                    // and `nibble` <= 0xF (callers pass constants).
                    self.regs.ctl1.modify(|r, w| unsafe {
                        w.bits((r.bits() & !(0xF << shift)) | (nibble << shift))
                    });
                }
            }

            /// Configuration nibble of every pin of `mask` (bit n = pin n): one read-modify-write
            /// of CTL0 (pins 0..7), then one of CTL1 (pins 8..15), each only when `mask` has pins
            /// there.
            #[inline]
            pub fn set_pins_config(&self, mask: u32, nibble: u32) {
                // (field bits, value) of the pins of an 8-pin half in its 32-bit configuration
                // register
                let fields = |half: u32| {
                    (0..8)
                        .filter(|p| half & (1 << p) != 0)
                        .fold((0, 0), |(m, v), p| (m | 0xF << (p * 4), v | nibble << (p * 4)))
                };
                let ((m0, v0), (m1, v1)) = (fields(mask & 0xFF), fields(mask >> 8 & 0xFF));
                if m0 != 0 {
                    // SAFETY: the word keeps all fields but those of the pins in `mask`; the
                    // contract is `nibble` <= 0xF (callers pass constants).
                    self.regs.ctl0.modify(|r, w| unsafe { w.bits((r.bits() & !m0) | v0) });
                }
                if m1 != 0 {
                    // SAFETY: the word keeps all fields but those of the pins in `mask`; the
                    // contract is `nibble` <= 0xF (callers pass constants).
                    self.regs.ctl1.modify(|r, w| unsafe { w.bits((r.bits() & !m1) | v1) });
                }
            }

            /// The configuration register of pins 8..15 (CTL1), raw bits.
            #[inline]
            pub fn high_config(&self) -> u32 {
                self.regs.ctl1.read().bits()
            }

            /// Replace the bits of `mask` in the configuration register of pins 8..15 (CTL1) by
            /// `value & mask`.
            #[inline]
            pub fn replace_high_config(&self, mask: u32, value: u32) {
                self.regs
                    .ctl1
                    // SAFETY: only the bits of `mask` change; the caller chooses a valid pin
                    // configuration for them.
                    .modify(|r, w| unsafe { w.bits((r.bits() & !mask) | (value & mask)) });
            }
        }
    };
}

general_port!(
    PortB,
    GPIOB,
    "GPIOB: external power sense (PB0), USB D+ pull-up (PB1), DMM switch lines (PB5..PB8), SPI1 flash bus (PB12..PB15)."
);
general_port!(PortC, GPIOC, "GPIOC: keypad rows and columns, battery divider (PC5).");
general_port!(PortD, GPIOD, "GPIOD: EXMC FPGA bus pins, DMM switch lines (PD3, PD6).");
general_port!(PortE, GPIOE, "GPIOE: keypad rows, EXMC FPGA bus pins.");

/// RCU: the clock enables the loop switches at run time.
pub struct Rcu {
    regs: pac::RCU,
}

impl Rcu {
    #[inline]
    pub fn new(regs: pac::RCU) -> Self {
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
