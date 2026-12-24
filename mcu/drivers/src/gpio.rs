//! GPIOA owner: `PortA` is the ONLY code that touches GPIOA. It holds the PAC singleton by value,
//! so nothing else can reach the registers; the SWD app flash script refuses a build that names
//! GPIOA outside this file. Two pins are fixed for the whole run and refused by every method:
//! - PA1 = power hold: high keeps the unit on, low = unit off once the key is let go. The own
//!   bootloader's reset stub raises it; only `take` (raise) and `release_power_hold` change it.
//! - PA0 = power switch key (front-panel key #13): pull-down input, high while pressed.
//!
//! Configuration is a read-modify-write of one 4-bit pin field (never a whole CTL0/CTL1/OCTL write,
//! which would rewrite PA0/PA1); levels go through BOP/BC (single-bit, atomic).

use gd32f3::gd32f303 as pac;

/// Power switch key input.
const PIN_POWER_KEY: u8 = 0;
/// Power hold output.
const PIN_POWER_HOLD: u8 = 1;

/// A pin that the general methods refuse (PA0 key, PA1 power hold).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReservedPin(pub u8);

/// GD32F30x port configuration nibble (CTLx field of one pin): MD[1:0] (0 = input, 1/2/3 = output
/// 10/2/50 MHz) and CTL[1:0] (input: 0 analog, 1 floating, 2 pull-up/down by OCTL; output: 0
/// push-pull, 1 open-drain, 2 AF push-pull, 3 AF open-drain).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinMode {
    InputFloating,
    InputPullDown,
    OutputPushPull50MHz,
    AlternatePushPull50MHz,
}

impl PinMode {
    /// CTL[1:0] << 2 | MD[1:0]
    #[inline]
    fn nibble(self) -> u32 {
        const MD_INPUT: u32 = 0b00;
        const MD_OUTPUT_50MHZ: u32 = 0b11;
        let (ctl, md) = match self {
            PinMode::InputFloating => (0b01, MD_INPUT),
            PinMode::InputPullDown => (0b10, MD_INPUT),
            PinMode::OutputPushPull50MHz => (0b00, MD_OUTPUT_50MHZ),
            PinMode::AlternatePushPull50MHz => (0b10, MD_OUTPUT_50MHZ),
        };
        (ctl << 2) | md
    }
}

pub struct PortA {
    regs: pac::GPIOA,
}

impl PortA {
    /// Take GPIOA right after the handover: power hold first (PA1 level high BEFORE the pin becomes
    /// an output, so it never glitches low), then the key input (PA0 pull-down).
    #[inline]
    pub fn take(regs: pac::GPIOA, rcu: &pac::RCU) -> Self {
        rcu.apb2en.modify(|_, w| w.paen().set_bit()); // do not rely on the previous owner
        let port = PortA { regs };
        port.regs.bop.write(|w| w.bop1().set_bit());
        port.write_mode_field(PIN_POWER_HOLD, PinMode::OutputPushPull50MHz);
        port.regs.bc.write(|w| w.cr0().set_bit()); // OCTL0 = 0 selects the pull-down
        port.write_mode_field(PIN_POWER_KEY, PinMode::InputPullDown);
        port
    }

    /// True while the power switch key is pressed.
    #[cfg(not(feature = "test-support"))]
    #[inline]
    pub fn power_key_pressed(&self) -> bool {
        self.regs.istat.read().istat0().bit_is_set()
    }

    /// FWHOST host double (console_cmd/host_harness.rs runs `pass_power`): the power key is never
    /// pressed.
    #[cfg(feature = "test-support")]
    #[inline]
    pub fn power_key_pressed(&self) -> bool {
        false
    }

    /// PA1 low: the power hold releases and the unit switches off once the key is let go.
    #[cfg(not(feature = "test-support"))]
    #[inline]
    pub fn release_power_hold(&self) {
        self.regs.bc.write(|w| w.cr1().set_bit());
    }

    /// FWHOST host double: the harness has no power hold (a due power-off only saves the settings).
    #[cfg(feature = "test-support")]
    #[inline]
    pub fn release_power_hold(&self) {}

    /// Configure a general pin; the output level of an output pin is set by `set_level` (call it
    /// first to avoid a glitch). Pull direction for `InputPullDown` is written here (OCTL bit).
    #[inline]
    pub fn configure(&mut self, pin: u8, mode: PinMode) -> Result<(), ReservedPin> {
        Self::check_general(pin)?;
        if mode == PinMode::InputPullDown {
            self.set_level(pin, false)?;
        }
        self.write_mode_field(pin, mode);
        Ok(())
    }

    /// Output level (or pull direction of a pull input) of a general pin, via BOP/BC.
    #[inline]
    pub fn set_level(&self, pin: u8, high: bool) -> Result<(), ReservedPin> {
        Self::check_general(pin)?;
        let bit = 1u32 << pin;
        // SAFETY: BOP/BC are write-1-to-act registers; only this pin's bit is set.
        if high {
            // SAFETY: BOP is write-1-to-act; `bit` has only this pin's bit set (`check_general`
            // refused the reserved pins above).
            self.regs.bop.write(|w| unsafe { w.bits(bit) });
        } else {
            // SAFETY: BC is write-1-to-act; `bit` has only this pin's bit set (`check_general`
            // refused the reserved pins above).
            self.regs.bc.write(|w| unsafe { w.bits(bit) });
        }
        Ok(())
    }

    #[inline]
    fn check_general(pin: u8) -> Result<(), ReservedPin> {
        if pin == PIN_POWER_KEY || pin == PIN_POWER_HOLD || pin > 15 {
            return Err(ReservedPin(pin));
        }
        Ok(())
    }

    /// Read-modify-write of exactly one pin's 4-bit field in CTL0 (pins 0-7) or CTL1 (pins 8-15).
    #[inline]
    fn write_mode_field(&self, pin: u8, mode: PinMode) {
        let shift = u32::from(pin % 8) * 4;
        let field = |old: u32| (old & !(0xF << shift)) | (mode.nibble() << shift);
        // SAFETY: only this pin's field changes; all other pins keep their configuration.
        if pin < 8 {
            // SAFETY: `field` replaces only this pin's 4-bit field in the word it just read, so
            // every other pin keeps its mode.
            self.regs.ctl0.modify(|r, w| unsafe { w.bits(field(r.bits())) });
        } else {
            // SAFETY: `field` replaces only this pin's 4-bit field in the word it just read, so
            // every other pin keeps its mode.
            self.regs.ctl1.modify(|r, w| unsafe { w.bits(field(r.bits())) });
        }
    }
}

/// FWHOST host test double: port A without a register access (only the spi_flash host double's CS
/// closure holds it).
#[cfg(feature = "test-support")]
pub fn host_port_a() -> PortA {
    // SAFETY: host build: the PAC handle is a zero-sized token; the harness never reaches a
    // register through it.
    PortA { regs: unsafe { pac::Peripherals::steal() }.GPIOA }
}
