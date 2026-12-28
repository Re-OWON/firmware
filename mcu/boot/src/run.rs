//! The boot sequence after the start-up code: the inputs of `boot::sequence` from the hardware, and
//! what it says done.

use crate::chip::Hardware;
use crate::clock::{self, Clock};
use crate::gpio::{PinMode, PortA};
use crate::ports::{PortB, PortC};
use crate::power;
use boot::sequence::{self, Next};
use gd32f3::gd32f303 as pac;
use settings::crash_count;

/// System key: PC14 to GND (a direct key of mcu/fw/src/keypad.rs). PC13 = Save is the slot glitch
/// of the reset stub.
const RESCUE_KEY: u8 = 14;

/// The count of restarts in the RAM that survives a reset (settings crash_count).
const RESTARTS: *mut [u32; 2] = crash_count::ADDRESS as *mut [u32; 2];

/// Restarts by the watchdog in a row, this start included. The watchdog's reset flag stays
/// set when the app crashes before it clears the flags, so such a start counts as well. With a
/// debugger attached there is no watchdog and no count.
fn restarts(rcu: &pac::RCU) -> u32 {
    let by_watchdog = rcu.rstsck.read().fwdgtrstf().bit_is_set() && !power::debugger_attached();
    // SAFETY: aligned RAM above the bootloader's own (link.x), written by nobody else meanwhile.
    crash_count::at_start(unsafe { RESTARTS.read_volatile() }, by_watchdog)
}

fn keep_restarts(count: u32) {
    // SAFETY: as in `restarts`.
    unsafe { RESTARTS.write_volatile(crash_count::words(count)) };
}

/// The start after the rescue (or the RAM loader it started) tries the app again: no count and no
/// watchdog flag left over (the flag survives every reset but a power-on).
fn forget_restarts(rcu: &pac::RCU) {
    keep_restarts(0);
    rcu.rstsck.modify(|_, w| w.rstfc().set_bit());
}

fn rescue_key_held(rcu: &pac::RCU, port: &PortC) -> bool {
    rcu.apb2en.modify(|_, w| w.pcen().set_bit());
    port.set_pins(1 << RESCUE_KEY); // pull-up
    port.set_mode(RESCUE_KEY, PinMode::InputPull);
    cortex_m::asm::delay(clock::CYCLES_PER_MS);
    let held = port.levels() & 1 << RESCUE_KEY == 0;
    port.set_mode(RESCUE_KEY, PinMode::InputFloating);
    held
}

pub extern "C" fn run() -> ! {
    // SAFETY: the only owner of the peripherals; called once, from the start-up code.
    let (p, mut core) = unsafe { (pac::Peripherals::steal(), cortex_m::Peripherals::steal()) };
    let port_a = PortA::take(p.GPIOA, &p.RCU);
    power::start_watchdog(&p.FWDGT);
    let clock = Clock::new(p.FWDGT);
    clock.start_counter(&mut core);
    // Without the crystal the chip stays at 8 MHz: everything works, slower (no USB).
    let _ = clock::setup_120mhz(&p.RCU, &p.PMU);
    let mut chip = Hardware::new(p.CRC, &p.RCU, clock);
    let key_held = rescue_key_held(&p.RCU, &PortC::new(p.GPIOC));
    match sequence::next(&mut chip, key_held, restarts(&p.RCU)) {
        Next::App { restarts } => {
            keep_restarts(restarts);
            crate::start::jump()
        }
        Next::Port => {
            forget_restarts(&p.RCU);
            crate::rescue::run(chip, &port_a, &PortB::new(p.GPIOB), &p.RCU, clock)
        }
    }
}
