//! FPGA reload: console `RELOAD [A|B]`, and at most once per start by the app itself, when slot A
//! changed (pass/image/cold.rs `start_image`) or a PLL lost its lock (pass/image.rs `lock_poll`).
//! A slot without a whole bitstream is never asked for (`loadable`).
//! PB12-15 float (the FPGA drives its configuration flash), then the bounded key sequence of
//! `fpgamap::image::reload`. The key names the slot: A = offset 0, B = 0x100000
//! (`fpgamap::image::Target`). What it loaded is kept for the next start (`LoadedImage`). No MCU
//! reset afterwards (the bootloader would restart the app): every FPGA register may be at its
//! power-up value, so the caller rewrites palette, overlay and the acquisition.
use crate::config_flash::Spi1Flash;
use crate::loaded_image::LoadedImage;
use crate::ports::PortB;
use fpgamap::image::{Loadable, NotLoadable, Reloaded, Target};
use fpgamap::start_image::fingerprint;

/// The fingerprint of slot A as it stands. Only while an image answers (0x49 = 1): the FPGA reads
/// this flash while it configures itself.
pub(crate) fn slot_a(spi1: &Spi1Flash, gpiob: &PortB, kick: &mut dyn FnMut()) -> Option<u32> {
    fingerprint(|address, buf| spi1.read(gpiob, address, buf), crc32::crc32, kick)
}

/// The slot of `target` for `reload`, or why it cannot be loaded (`Loadable::check`).
pub(crate) fn loadable(
    fpga: &mut impl fpgamap::Bus,
    (spi1, gpiob): (&Spi1Flash, &PortB),
    target: Target,
) -> Result<Loadable, NotLoadable> {
    Loadable::check(fpga, target, |address, buf| spi1.read(gpiob, address, buf))
}

/// `sequence`, with `loaded` following it: not known from the trigger on, then slot A as it was
/// loaded; after slot B it stays unknown, so the next start loads slot A again.
#[inline(never)]
pub(crate) fn reload(
    fpga: &mut impl fpgamap::Bus,
    (spi1, gpiob): (&Spi1Flash, &PortB),
    loaded: &mut LoadedImage,
    slot: Loadable,
    kick: &mut dyn FnMut(),
) -> Reloaded {
    let target = slot.target();
    let before = loaded.get();
    loaded.keep(None);
    let reloaded = sequence(fpga, gpiob, slot, kick);
    match (reloaded, target) {
        (Reloaded::Loaded, Target::A) => loaded.keep(slot_a(spi1, gpiob, kick)),
        (Reloaded::NoTrigger, _) => loaded.keep(before),
        (Reloaded::Loaded, Target::B) | (Reloaded::Dead, _) => {}
    }
    reloaded
}

#[cfg(not(test))]
fn sequence(
    fpga: &mut impl fpgamap::Bus,
    gpiob: &PortB,
    slot: Loadable,
    kick: &mut dyn FnMut(),
) -> Reloaded {
    // the FPGA drives its configuration flash during the reload
    crate::config_flash::release_pins(gpiob);
    fpgamap::image::reload(&mut *fpga, slot, &mut || {
        cortex_m::asm::delay(crate::clock::CYCLES_PER_MS);
        kick();
    })
}

/// Host test build: the key sequence without the pins, the bus timing and the 1 ms waits.
#[cfg(test)]
fn sequence(
    fpga: &mut impl fpgamap::Bus,
    _: &PortB,
    slot: Loadable,
    kick: &mut dyn FnMut(),
) -> Reloaded {
    fpgamap::image::reload(fpga, slot, kick)
}
