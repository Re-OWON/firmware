//! GPIOA owner: `PortA` is `ports::Port` with a pin policy and the ONLY code that touches GPIOA.
//! It holds the PAC singleton by value, so nothing else can reach the registers; the SWD app flash
//! script refuses a build that names GPIOA outside this file. Two pins are fixed for the whole run
//! and refused by every method:
//! - PA1 = power hold: high keeps the unit on, low = unit off once the key is let go. The own
//!   bootloader's reset stub raises it; only `take` (raise) and `release_power_hold` change it.
//! - PA0 = power switch key (front-panel key #13): pull-down input, high while pressed.
//!
//! `Port` changes one pin at a time: a whole register write would rewrite PA0/PA1.

use crate::ports::Port;
use gd32f3::gd32f303 as pac;

/// Power switch key input.
const PIN_POWER_KEY: u8 = 0;
/// Power hold output.
const PIN_POWER_HOLD: u8 = 1;

/// A pin that the general methods refuse (PA0 key, PA1 power hold).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReservedPin(pub u8);

/// The pin modes this board uses. The value is the 4-bit CTLx field of one pin, CTL[1:0] << 2 |
/// MD[1:0]: MD 0 = input, 1/2/3 = output 10/2/50 MHz; CTL as input 0 analog, 1 floating, 2 pull
/// (direction = OCTL bit), as output 0 push-pull, 1 open-drain, 2 / 3 the same for an alternate
/// function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PinMode {
    InputAnalog = 0b0000,
    InputFloating = 0b0100,
    /// Pull-up with the output level high, pull-down with it low: write the level first.
    InputPull = 0b1000,
    OutputPushPull2MHz = 0b0010,
    OutputPushPull50MHz = 0b0011,
    OutputOpenDrain2MHz = 0b0110,
    AlternatePushPull50MHz = 0b1011,
}

impl PinMode {
    /// The mode in the field at bit `shift` of CTL0 / CTL1.
    pub(crate) const fn at(self, shift: u32) -> u32 {
        (self as u32) << shift
    }
}

pub struct PortA {
    port: Port<pac::GPIOA>,
}

impl PortA {
    /// Take GPIOA right after the handover: power hold first (PA1 level high BEFORE the pin becomes
    /// an output, so it never glitches low), then the key input (PA0 pull-down).
    #[inline]
    pub fn take(regs: pac::GPIOA, rcu: &pac::RCU) -> Self {
        rcu.apb2en.modify(|_, w| w.paen().set_bit()); // do not rely on the previous owner
        let port = Port::new(regs);
        port.set_level(PIN_POWER_HOLD, true);
        port.set_mode(PIN_POWER_HOLD, PinMode::OutputPushPull50MHz);
        port.set_level(PIN_POWER_KEY, false); // selects the pull-down
        port.set_mode(PIN_POWER_KEY, PinMode::InputPull);
        PortA { port }
    }

    /// True while the power switch key is pressed.
    #[cfg(not(feature = "test-support"))]
    #[inline]
    pub fn power_key_pressed(&self) -> bool {
        self.port.levels() & (1 << PIN_POWER_KEY) != 0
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
        self.port.set_level(PIN_POWER_HOLD, false);
    }

    /// FWHOST host double: the harness has no power hold (a due power-off only saves the settings).
    #[cfg(feature = "test-support")]
    #[inline]
    pub fn release_power_hold(&self) {}

    /// Configure a general pin; the level of an output or the direction of a pull is set by
    /// `set_level` (call it first to avoid a glitch).
    #[inline]
    pub fn configure(&mut self, pin: u8, mode: PinMode) -> Result<(), ReservedPin> {
        Self::check_general(pin)?;
        self.port.set_mode(pin, mode);
        Ok(())
    }

    /// Output level (or pull direction of a pull input) of a general pin.
    #[inline]
    pub fn set_level(&self, pin: u8, high: bool) -> Result<(), ReservedPin> {
        Self::check_general(pin)?;
        self.port.set_level(pin, high);
        Ok(())
    }

    #[inline]
    fn check_general(pin: u8) -> Result<(), ReservedPin> {
        if pin == PIN_POWER_KEY || pin == PIN_POWER_HOLD || pin > 15 {
            return Err(ReservedPin(pin));
        }
        Ok(())
    }
}

/// FWHOST host test double: port A without a register access (only the spi_flash host double's CS
/// closure holds it).
#[cfg(feature = "test-support")]
pub fn host_port_a() -> PortA {
    // SAFETY: host build: the PAC handle is a zero-sized token; the harness never reaches a
    // register through it.
    PortA { port: Port::new(unsafe { pac::Peripherals::steal() }.GPIOA) }
}
