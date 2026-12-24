//! FPGA reload (console `RELOAD [A|B]`, BUNDLE; the reload after a lost PLL lock, pass/image.rs
//! `lock_poll`): normal write timing (the image that comes is unknown), float PB12-15 (the FPGA
//! drives its configuration flash during the reload), then the bounded key sequence of
//! `fpgamap::image::reload` (host-tested: 0xBE = key, 1 ms, 0xBE = 0; 0x49 leaves 1 within
//! LEAVE_MS and is 1 for STABLE reads, all within RETURN_MS). The reload address is the key's slot
//! (key A = offset 0, key B = slot B 0x100000, `fpgamap::image::Target`); the app never reloads at
//! boot. No MCU reset afterwards (the bootloader would restart the app): every FPGA register
//! may be at its power-up value, so the caller rewrites palette, overlay and the acquisition.
use crate::dma::Dma;
use crate::ports::PortB;
use fpgamap::image::{Reloaded, Target};

#[cfg(not(test))]
// Cold (reload only): own section, kept out of the fast-flash hot patterns (fw memory.x T4).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn reload(
    fpga: &mut impl fpgamap::Bus,
    gpiob: &PortB,
    dma: &mut Dma,
    target: Target,
    kick: &mut dyn FnMut(),
) -> Reloaded {
    crate::console_cmd::dset::restore_normal(fpga, dma);
    crate::spi1_flash::release_pins(gpiob); // the FPGA drives its configuration flash during the reload
    fpgamap::image::reload(&mut *fpga, target, &mut || {
        cortex_m::asm::delay(crate::clock::CYCLES_PER_MS);
        kick();
    })
}

/// FWHOST: the key sequence without the pins, the bus timing and the 1 ms waits (no host double).
#[cfg(test)]
pub fn reload(
    fpga: &mut impl fpgamap::Bus,
    _: &PortB,
    _: &mut Dma,
    target: Target,
    kick: &mut dyn FnMut(),
) -> Reloaded {
    fpgamap::image::reload(fpga, target, kick)
}
