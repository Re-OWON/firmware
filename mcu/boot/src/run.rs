//! The boot sequence after the start-up code.

use crate::chip::Hardware;
use crate::clock::{self, Clock};
use crate::gpio::PortA;
#[cfg(not(feature = "swap"))]
use crate::ports::PortC;
use crate::spi_flash::{SpiFlash, SECTOR_SIZE};
#[cfg(not(feature = "swap"))]
use boot::update;
use boot::Source;
use gd32f3::gd32f303 as pac;

#[cfg(not(feature = "swap"))]
/// System key: PC14 to GND (keypad.rs direct keys). PC13 = Save is the slot glitch of the reset stub.
const RESCUE_KEY: u32 = 14;
#[cfg(not(feature = "swap"))]
const CFG_INPUT_PULL: u32 = 0b1000;
#[cfg(not(feature = "swap"))]
const CFG_INPUT_FLOATING: u32 = 0b0100;
/// FWDGT: 40 kHz / 256, 3000 counts = 19.2 s, the span the app is built for (HYPOTHESIS: the stock reload value is
/// not read, only its measured ~19 s).
const WATCHDOG_DIV_256: u32 = 6;
const WATCHDOG_RELOAD: u32 = 3000 - 1;
const DHCSR: *const u32 = 0xE000_EDF0 as *const u32;
const C_DEBUGEN: u32 = 1;
/// Power key held this long without a valid app = off.
const POWER_OFF_CYCLES: u32 = clock::SYSCLK_HZ;

/// One flash block: package buffer, and the mass-storage block of the rescue.
// static: 4 KB, too large for a stack frame; borrowed once by `run`
static mut BLOCK: [u8; SECTOR_SIZE] = [0; SECTOR_SIZE];

/// The user drive, read only for the update path.
pub struct Drive<'a> {
    pub flash: &'a SpiFlash,
    pub port: &'a PortA,
}

impl Source for Drive<'_> {
    fn read(&mut self, address: u32, buf: &mut [u8]) -> Result<(), ()> {
        self.flash.read(self.port, address, buf).map_err(|_| ())
    }
}

/// Start the watchdog, except under a debugger (as the installed stub does): a halted core must not be reset.
fn start_watchdog(fwdgt: &pac::FWDGT) {
    // SAFETY: DHCSR is always readable.
    if unsafe { DHCSR.read_volatile() } & C_DEBUGEN != 0 {
        return;
    }
    // SAFETY: documented key values and field ranges.
    unsafe {
        fwdgt.ctl.write(|w| w.bits(0xCCCC)); // start (switches the 40 kHz oscillator on)
        fwdgt.ctl.write(|w| w.bits(0x5555)); // allow PSC / RLD
        fwdgt.psc.write(|w| w.bits(WATCHDOG_DIV_256));
        fwdgt.rld.write(|w| w.bits(WATCHDOG_RELOAD));
        // both values must have reached the 40 kHz domain before the reload, else it reloads the old one
        // (some 100 us each; bounded: a watchdog that does not answer must not stop the boot)
        for _ in 0..100_000 {
            if fwdgt.stat.read().bits() & 3 == 0 {
                break;
            }
        }
        fwdgt.ctl.write(|w| w.bits(0xAAAA));
    }
}

#[cfg(not(feature = "swap"))]
fn rescue_key_held(rcu: &pac::RCU, port: &PortC) -> bool {
    rcu.apb2en.modify(|_, w| w.pcen().set_bit());
    port.set_pins(1 << RESCUE_KEY); // pull-up
    port.set_pin_config(RESCUE_KEY, CFG_INPUT_PULL);
    cortex_m::asm::delay(clock::CYCLES_PER_MS);
    let held = port.levels() & 1 << RESCUE_KEY == 0;
    port.set_pin_config(RESCUE_KEY, CFG_INPUT_FLOATING);
    held
}

/// Switches the unit off on a new press of the power key (the press that switched it on does not count).
pub struct PowerKey {
    released: bool,
    since: u32,
}

impl PowerKey {
    pub fn new() -> Self {
        PowerKey { released: false, since: 0 }
    }

    pub fn poll(&mut self, port: &PortA, now: u32) {
        if !port.power_key_pressed() {
            self.released = true;
            self.since = now;
        } else if self.released && now.wrapping_sub(self.since) > POWER_OFF_CYCLES {
            port.release_power_hold();
        }
    }
}

/// Returns only when the way back stopped; the reset after a good one starts the stock bootloader.
#[cfg(feature = "restore")]
fn restore(chip: &mut Hardware, drive: Drive, block: &mut [u8; SECTOR_SIZE]) {
    use boot::{layout::STOCK_BOOTLOADER_END, Chip};
    // the restorer's own vector table: what the interim page 0 must hold to start it again
    let program = [chip.word(STOCK_BOOTLOADER_END), chip.word(STOCK_BOOTLOADER_END + 4)];
    if boot::restore::restore(chip, &mut boot::ReadOnly(drive), program, block).is_ok() {
        cortex_m::peripheral::SCB::sys_reset();
    }
}

pub extern "C" fn run() -> ! {
    // SAFETY: the only owner of the peripherals; called once, from the start-up code.
    let (p, mut core) = unsafe { (pac::Peripherals::steal(), cortex_m::Peripherals::steal()) };
    let mut port_a = PortA::take(p.GPIOA, &p.RCU); // power hold first: the programs above the bootloader have no reset stub
    start_watchdog(&p.FWDGT);
    let clock = Clock::new(p.FWDGT);
    clock.start_counter(&mut core);
    // Without the crystal the chip stays at 8 MHz: everything works, slower (no USB).
    let _ = clock::setup_120mhz(&p.RCU, &p.PMU);
    let mut chip = Hardware::new(p.FMC, p.CRC, &p.RCU, clock);
    // SAFETY: borrowed once, here.
    let block = unsafe { &mut *core::ptr::addr_of_mut!(BLOCK) };

    #[cfg(feature = "swap")]
    let flash = {
        let flash = SpiFlash::new(p.SPI0, &p.RCU, &mut port_a, clock).ok();
        #[cfg(feature = "install")]
        crate::installer::run(&mut chip, flash.as_ref(), &port_a, clock, block);
        #[cfg(feature = "restore")]
        if let Some(flash) = &flash {
            restore(&mut chip, Drive { flash, port: &port_a }, block);
        }
        flash
    };
    #[cfg(not(feature = "swap"))]
    let mut flash = None;
    #[cfg(not(feature = "swap"))]
    if !(rescue_key_held(&p.RCU, &PortC::new(p.GPIOC)) && cfg!(feature = "rescue")) {
        let open = || {
            flash = SpiFlash::new(p.SPI0, &p.RCU, &mut port_a, clock).ok();
            flash.as_ref().map(|flash| Drive { flash, port: &port_a })
        };
        if update::boot(&mut chip, open, block) {
            crate::start::jump();
        }
    } else {
        #[cfg(feature = "rescue")]
        {
            flash = SpiFlash::new(p.SPI0, &p.RCU, &mut port_a, clock).ok();
        }
    }

    #[cfg(feature = "rescue")]
    crate::rescue::run(chip, flash, &port_a, crate::ports::PortB::new(p.GPIOB), &p.RCU, clock, block);
    // No valid app and no usable package: wait with the power held; the power key switches off.
    #[cfg(not(feature = "rescue"))]
    {
        let mut key = PowerKey::new();
        loop {
            clock.kick();
            key.poll(&port_a, clock.now_cycles());
        }
    }
}
