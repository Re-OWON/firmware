//! FPGA reload (console `RELOAD [A|B]`, BUNDLE; docs/18 'Switch sequence'): float PB12-15 (the FPGA drives its
//! configuration flash during the reload), then the bounded key sequence of `fpgamap::image::reload` (host-tested:
//! 0xBE = key, 1 ms, 0xBE = 0; 0x49 leaves 1 within LEAVE_MS and is 1 for STABLE reads, all within RETURN_MS). The
//! reload address is the key's slot (key A = offset 0, key B = slot B 0x100000, `fpgamap::image::Target`); the app
//! never reloads at boot. No MCU reset afterwards (a reset switches the unit off, docs/17): every FPGA register may be
//! at its power-up value, so the caller rewrites palette, overlay and the acquisition.
use fpgamap::image::{Reloaded, Target};
use crate::ports::PortB;

// Cold (console RELOAD only): own section, kept out of the fast-flash hot patterns (fw memory.x T4).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // FB2-D3: slow zone = cold, size
pub fn reload(fpga: &mut impl fpgamap::Bus, gpiob: &PortB, target: Target, kick: &mut dyn FnMut()) -> Reloaded {
    crate::spi1_flash::release_pins(gpiob); // the FPGA drives its configuration flash during the reload
    fpgamap::image::reload(&mut *fpga, target, &mut || {
        cortex_m::asm::delay(crate::clock::CYCLES_PER_MS);
        kick();
    })
}
