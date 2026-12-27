//! The boot sequence after the start-up code.

use crate::chip::Hardware;
use crate::clock::{self, Clock};
use crate::drive_flash::{SECTOR_SIZE, SpiFlash};
#[cfg(not(feature = "swap"))]
use crate::gpio::PinMode;
use crate::gpio::PortA;
#[cfg(not(feature = "swap"))]
use crate::ports::PortC;
use crate::power;
#[cfg(not(feature = "swap"))]
use boot::update;
use boot::{ReadFault, Source};
#[cfg(all(feature = "rescue", not(feature = "swap")))]
use boot::{ReadOnly, loader};
use gd32f3::gd32f303 as pac;
#[cfg(not(feature = "swap"))]
use settings::crash_count;
#[cfg(all(feature = "rescue", not(feature = "swap")))]
use settings::loader_image;

#[cfg(not(feature = "swap"))]
/// System key: PC14 to GND (keypad.rs direct keys). PC13 = Save is the slot glitch of the reset
/// stub.
const RESCUE_KEY: u8 = 14;

/// The user drive, read only for the update path.
pub struct Drive<'a> {
    pub flash: &'a SpiFlash,
    pub port: &'a PortA,
}

impl Source for Drive<'_> {
    fn read(&mut self, address: u32, buf: &mut [u8]) -> Result<(), ReadFault> {
        self.flash.read(self.port, address, buf).map_err(|_| ReadFault)
    }
}

/// The count of restarts in the RAM that survives a reset (settings crash_count).
#[cfg(not(feature = "swap"))]
const RESTARTS: *mut [u32; 2] = crash_count::ADDRESS as *mut [u32; 2];

/// Restarts by the watchdog in a row, this start included. The watchdog's reset flag stays
/// set when the app crashes before it clears the flags, so such a start counts as well. With a
/// debugger attached there is no watchdog and no count.
#[cfg(not(feature = "swap"))]
fn restarts(rcu: &pac::RCU) -> u32 {
    let by_watchdog = rcu.rstsck.read().fwdgtrstf().bit_is_set() && !power::debugger_attached();
    // SAFETY: aligned RAM above the bootloader's own (link.x), written by nobody else meanwhile.
    crash_count::at_start(unsafe { RESTARTS.read_volatile() }, by_watchdog)
}

#[cfg(not(feature = "swap"))]
fn keep_restarts(count: u32) {
    // SAFETY: as in `restarts`.
    unsafe { RESTARTS.write_volatile(crash_count::words(count)) };
}

/// The start after the rescue or the RAM loader tries the app again: no count and no watchdog flag
/// left over (the flag survives every reset but a power-on).
#[cfg(all(feature = "rescue", not(feature = "swap")))]
fn forget_restarts(rcu: &pac::RCU) {
    keep_restarts(0);
    rcu.rstsck.modify(|_, w| w.rstfc().set_bit());
}

#[cfg(not(feature = "swap"))]
fn rescue_key_held(rcu: &pac::RCU, port: &PortC) -> bool {
    rcu.apb2en.modify(|_, w| w.pcen().set_bit());
    port.set_pins(1 << RESCUE_KEY); // pull-up
    port.set_mode(RESCUE_KEY, PinMode::InputPull);
    cortex_m::asm::delay(clock::CYCLES_PER_MS);
    let held = port.levels() & 1 << RESCUE_KEY == 0;
    port.set_mode(RESCUE_KEY, PinMode::InputFloating);
    held
}

/// Returns only when the way back stopped; the reset after a good one starts the
/// original bootloader.
#[cfg(feature = "restore")]
fn restore(chip: &mut Hardware, drive: Drive, block: &mut [u8; SECTOR_SIZE]) {
    use boot::{Chip, layout::ORIGINAL_BOOTLOADER_END};
    // the restorer's own vector table: what the interim page 0 must hold to start it again
    let program = [chip.word(ORIGINAL_BOOTLOADER_END), chip.word(ORIGINAL_BOOTLOADER_END + 4)];
    if boot::restore::restore(chip, &mut boot::ReadOnly(drive), program, block).is_ok() {
        cortex_m::peripheral::SCB::sys_reset();
    }
}

/// Opens the SPI flash once: `spi` is taken, so a chip that did not answer is not tried again.
#[cfg(not(feature = "swap"))]
fn open_flash(
    spi: &mut Option<pac::SPI0>,
    rcu: &pac::RCU,
    port: &mut PortA,
    clock: Clock,
) -> Option<SpiFlash> {
    SpiFlash::new(spi.take()?, rcu, port, clock).ok()
}

pub extern "C" fn run() -> ! {
    // SAFETY: the only owner of the peripherals; called once, from the start-up code.
    let (p, mut core) = unsafe { (pac::Peripherals::steal(), cortex_m::Peripherals::steal()) };
    // power hold first: the programs above the bootloader have no reset stub
    let mut port_a = PortA::take(p.GPIOA, &p.RCU);
    power::start_watchdog(&p.FWDGT);
    let clock = Clock::new(p.FWDGT);
    clock.start_counter(&mut core);
    // Without the crystal the chip stays at 8 MHz: everything works, slower (no USB).
    let _ = clock::setup_120mhz(&p.RCU, &p.PMU);
    let mut chip = Hardware::new(p.FMC, p.CRC, &p.RCU, clock);
    // One flash block: package buffer, and the mass-storage block of the rescue. Static: 4 KB are
    // too large for a stack frame.
    let Some(block) = cortex_m::singleton!(BLOCK: [u8; SECTOR_SIZE] = [0; SECTOR_SIZE]) else {
        cortex_m::peripheral::SCB::sys_reset() // `run` runs once per reset
    };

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
    // The chip is opened at most once (SPI0 is consumed): by the update check below, or, when that
    // did not need the drive, before the rescue, which serves the drive whatever the app state was.
    #[cfg(not(feature = "swap"))]
    let (mut flash, mut spi) = (None, Some(p.SPI0));
    #[cfg(not(feature = "swap"))]
    if !(rescue_key_held(&p.RCU, &PortC::new(p.GPIOC)) && cfg!(feature = "rescue")) {
        // called at most once: the closure owns the borrows, so it is FnOnce and they end with it
        let borrows = (&mut flash, &mut spi, &mut port_a, &p.RCU);
        let open = move || {
            let (slot, spi, port, rcu) = borrows;
            *slot = open_flash(spi, rcu, port, clock);
            let (slot, port): (&Option<SpiFlash>, &PortA) = (slot, port);
            slot.as_ref().map(|flash| Drive { flash, port })
        };
        // without the rescue there is nothing to start instead of the app: no count
        let restarts = if cfg!(feature = "rescue") { restarts(&p.RCU) } else { 0 };
        if let Some(restarts) = update::boot(&mut chip, restarts, open, block) {
            if cfg!(feature = "rescue") {
                keep_restarts(restarts);
            }
            crate::start::jump();
        }
        // No valid app and no usable package. Before the rescue drive, try a RAM loader from
        // `1:/RAMLOAD.BIN`: read it to its link address, check header and CRC, start it. The System
        // key is not held here (the guard above), so a loader that resets at once cannot lock the
        // rescue out: holding System always serves the plain rescue drive instead. Below RESCUE_AT
        // `update::boot` returns None only without a valid app; a valid app that crashes at every
        // start gets the rescue drive, not the loader.
        #[cfg(feature = "rescue")]
        if restarts < crash_count::RESCUE_AT {
            if flash.is_none() {
                flash = open_flash(&mut spi, &p.RCU, &mut port_a, clock);
            }
            if let Some(drive) = flash.as_ref().map(|flash| Drive { flash, port: &port_a }) {
                // SAFETY: LINK_ADDR..LINK_ADDR + MAX_LEN is free RAM (link.x asserts the
                // bootloader's statics end below it and its stack stays above); written by nobody
                // else while the bootloader runs.
                let image =
                    unsafe { &mut *(loader_image::LINK_ADDR as *mut [u8; loader_image::MAX_LEN]) };
                if let Ok(entry) = loader::load(&mut chip, &mut ReadOnly(drive), image) {
                    forget_restarts(&p.RCU);
                    crate::start::jump_loader(entry);
                }
            }
        }
    }

    #[cfg(all(feature = "rescue", not(feature = "swap")))]
    {
        if flash.is_none() {
            flash = open_flash(&mut spi, &p.RCU, &mut port_a, clock);
        }
        forget_restarts(&p.RCU);
    }
    no_app(chip, flash, &port_a, p.GPIOB, &p.RCU, clock, block)
}

/// Nothing to start: no valid app and no usable package. The rescue serves the drive, whatever the
/// app state was; without it the unit waits with the power held and the power key switches off.
#[inline(always)]
fn no_app(
    chip: Hardware,
    flash: Option<SpiFlash>,
    port_a: &PortA,
    gpiob: pac::GPIOB,
    rcu: &pac::RCU,
    clock: Clock,
    block: &mut [u8; SECTOR_SIZE],
) -> ! {
    #[cfg(feature = "rescue")]
    crate::rescue::run(chip, flash, port_a, crate::ports::PortB::new(gpiob), rcu, clock, block);
    #[cfg(not(feature = "rescue"))]
    {
        let _ = (chip, flash, gpiob, rcu, block);
        let mut key = power::PowerKey::new();
        loop {
            clock.kick();
            key.poll(port_a, clock.now_cycles());
        }
    }
}
