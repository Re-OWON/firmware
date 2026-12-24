//! Console-only write-timing measurement (`DSET <d>`, the bus write test): the one place that leaves the write timing
//! of the boot init (fpga_bus.rs `SNWTCFG0_WRITE`, data phase 10 HCLK). `WriteDset` holds the exclusive `&mut FpgaBus`
//! (+ `&mut Dma`) while another timing is active and restores the normal one on drop, so no bus access can run at another
//! timing except through it. `WriteDset::new(d)`: d = 6..=10 HCLK; reads keep their timing. No faster write setting is
//! adopted (full-sweep DSET 10 26755 us vs DSET 6 26736 us = 0.07 %). Every flash / image-load path restores the normal timing too.
use crate::dma::Dma;
use crate::fpga_bus::SNWTCFG0_WRITE;
use gd32f3::gd32f303 as pac;

/// Write data phase in HCLK in normal operation. The fpga facade takes address + data 32-40 ns
/// after NWE falls. Measured: DSET 4 passes, i.e. the data stays valid past the NWE rise; the hold
/// margin is unmeasured. Below WRITE_DSET_MIN is refused.
pub(crate) const WRITE_DSET_NORMAL: u8 = 10;
/// Lowest accepted setting. 4 and 5 passed only on the stream path (the 10^6-word write test); the other write paths
/// (direct, high word, APPLY, S, T / P rows) were not tested there, so 6 is the floor. Do not lower it
/// without a row per write path (the facade timing tb).
pub(crate) const WRITE_DSET_MIN: u8 = 6;
/// SNWTCFG0 for a write data phase of `dset` HCLK: the other fields as in SNWTCFG0_WRITE. NWE is low dset - 1 HCLK, NE0
/// one HCLK longer (GD32F30x user manual Rev 2.9, figure 21-9).
const fn snwtcfg0(dset: u8) -> u32 {
    (SNWTCFG0_WRITE & !0xFF00) | ((dset as u32 - 1) << 8)
}
const _: () = assert!(snwtcfg0(WRITE_DSET_NORMAL) == SNWTCFG0_WRITE);

/// Write data setup `dset` HCLK (clamped to WRITE_DSET_MIN..=WRITE_DSET_NORMAL).
/// Called between bus accesses only (main loop): `dma` ends a transfer still running first (the bus carries none while the
/// timing changes; a failed transfer's error is the next transfer's concern). Returns (SNCTL0, SNWTCFG0) read back.
#[cfg_attr(target_os = "none", optimize(size))]
fn apply(_bus: &mut impl fpgamap::Bus, dma: &mut Dma, dset: u8) -> (u32, u32) {
    let _ = dma.finish();
    // Safety: `_bus` is the exclusive borrow of the EXMC owner (FpgaBus), so no other code touches SNWTCFG0 now.
    let exmc = unsafe { &*pac::EXMC::ptr() };
    let dset = dset.clamp(WRITE_DSET_MIN, WRITE_DSET_NORMAL);
    // SAFETY: `dset` is clamped to WRITE_DSET_MIN..=WRITE_DSET_NORMAL above, so `snwtcfg0(dset)` is
    // a valid SNWTCFG0 word; the exclusive `_bus` borrow (see above) keeps other code off the
    // register.
    exmc.snwtcfg0.write(|w| unsafe { w.bits(snwtcfg0(dset)) });
    cortex_m::asm::dsb();
    (exmc.snctl0.read().bits(), exmc.snwtcfg0.read().bits())
}

/// Restore the normal write timing (SNWTCFG0_WRITE); returns the read-back. For paths that only restore
/// (flash / image load: the loaded image is unknown; `DSET 0`).
#[cfg_attr(target_os = "none", optimize(size))]
pub(crate) fn restore_normal(bus: &mut impl fpgamap::Bus, dma: &mut Dma) -> (u32, u32) {
    apply(bus, dma, WRITE_DSET_NORMAL)
}

/// The console `DSET <d>` command: switch the write timing and LEAVE it in force across later console commands (the
/// measurement runs are separate commands, so no guard can span them); the next `DSET 0` / `restore_normal` (also every
/// flash / image-load path and the test's guard) restores the normal timing. Returns (SNCTL0, SNWTCFG0) read back.
#[cfg_attr(target_os = "none", optimize(size))]
pub(crate) fn hold(bus: &mut impl fpgamap::Bus, dma: &mut Dma, dset: u8) -> (u32, u32) {
    apply(bus, dma, dset)
}

/// A write timing in force; holds the exclusive bus and DMA, restores the normal timing on drop.
pub(crate) struct WriteDset<'a, B: fpgamap::Bus> {
    bus: &'a mut B,
    dma: &'a mut Dma,
    /// (SNCTL0, SNWTCFG0) read back after the switch.
    pub(crate) regs: (u32, u32),
}

impl<'a, B: fpgamap::Bus> WriteDset<'a, B> {
    #[cfg_attr(target_os = "none", optimize(size))]
    pub(crate) fn new(bus: &'a mut B, dma: &'a mut Dma, dset: u8) -> Self {
        let regs = apply(bus, dma, dset);
        WriteDset { bus, dma, regs }
    }

    /// The bus and DMA, usable while the timing is in force.
    #[cfg_attr(target_os = "none", optimize(size))]
    pub(crate) fn bus(&mut self) -> (&mut B, &mut Dma) {
        (&mut *self.bus, &mut *self.dma)
    }
}

impl<B: fpgamap::Bus> Drop for WriteDset<'_, B> {
    #[cfg_attr(target_os = "none", optimize(size))]
    fn drop(&mut self) {
        apply(self.bus, self.dma, WRITE_DSET_NORMAL);
    }
}
