//! Console-only write-timing measurement (`DSET <d>`, the bus write test): the one place that leaves the stock
//! EXMC write timing. `WriteDset` holds the exclusive `&mut FpgaBus` (+ `&mut Dma`) while a non-stock timing is
//! active and restores the stock words on drop, so no bus access can run at a non-stock timing except through it.
//!
//! Timing actually used everywhere else (docs/41 §1 'bus timing'): the boot init writes the stock mode-1
//! words (SNCTL0 0x1091, SNTCFG0 0x00010914) and nothing changes them in normal operation. No faster write setting is
//! adopted (full-sweep DSET 10 26755 us vs DSET 6 26736 us = 0.07 %). `WriteDset::new(d)` (6..=10) switches writes to
//! extended mode A (SNWTCFG0, reads keep SNTCFG0); `restore_stock` / drop restore SNCTL0 0x1091 and SNWTCFG0 0x0FFFFFFF
//! (the boot state), and every flash / image-load path restores it too.
use crate::dma::Dma;
use crate::fpga_bus::{SNCTL0_SRAM16, SNTCFG0_STOCK};
use gd32f3::gd32f303 as pac;

/// Write data setup in HCLK. Stock = SNTCFG0 DSET 10 in mode 1 (no extended mode). The fpga
/// facade takes address + data 32-40 ns after the synchronised NWE fall (facade.py WR_SAMPLE = 2). Measured: DSET 4 passes
/// i.e. the data stays valid past the NWE rise; the hold margin is unmeasured. Below WRITE_DSET_MIN is refused.
pub(crate) const WRITE_DSET_STOCK: u8 = 10;
/// Lowest accepted setting. 4 and 5 passed only on the stream path (the 10^6-word write test); the other write paths
/// (direct, COMMIT, APPLY, S, T / P rows) were not tested there, so 6 is the floor. Do not lower it
/// without a row per write path (the facade timing tb).
pub(crate) const WRITE_DSET_MIN: u8 = 6;
/// SNCTL0 with EXMODEN (bit 14): writes take SNWTCFG0, reads keep the SNTCFG0 word (../docs/24 'MCU-side fix') but its
/// ASYNCMOD A now applies: reads become mode A (NOE low only in the 10-HCLK data phase, 83.3 ns, after the 5-HCLK
/// address setup; checked with the chip testbench's read task).
const SNCTL0_SRAM16_EXT: u32 = SNCTL0_SRAM16 | (1 << 14);
/// SNWTCFG0 for a write data setup of `dset` HCLK: WASET 5 HCLK (field 4, = SNTCFG0), WAHLD field 1 (ignored in
/// mode A), WDSET field dset - 1, WBUSLAT 0 (= 1 HCLK at the end of a write; ../docs/24 proposed 1 for the stock images, the
/// synchronous fpga facade needs no turnaround), mode A. HYPOTHESIS (unmeasured): NWE is low dset - 1 HCLK and high
/// for the last data-phase HCLK (chip tb takes this shorter strobe).
#[cfg_attr(target_os = "none", optimize(size))]
const fn snwtcfg0(dset: u8) -> u32 {
    0x0000_0014 | ((dset as u32 - 1) << 8)
}
const _: () = assert!(snwtcfg0(WRITE_DSET_STOCK) & 0xFFFF == SNTCFG0_STOCK & 0xFFFF);
/// SNWTCFG0 reset value (unused in mode 1).
const SNWTCFG0_RESET: u32 = 0x0FFF_FFFF;

/// Write data setup `dset` HCLK (clamped to WRITE_DSET_MIN..=WRITE_DSET_STOCK; stock = mode 1 exactly as at boot).
/// Called between bus accesses only (main loop): `dma` ends a transfer still running first (the bus carries none while the
/// timing changes; a failed transfer's error is the next transfer's concern). Returns (SNCTL0, SNWTCFG0) read back.
#[cfg_attr(target_os = "none", optimize(size))]
fn apply(_bus: &mut impl fpgamap::Bus, dma: &mut Dma, dset: u8) -> (u32, u32) {
    let _ = dma.finish();
    // Safety: `_bus` is the exclusive borrow of the EXMC owner (FpgaBus), so no other code touches SNCTL0 / SNWTCFG0 now.
    let exmc = unsafe { &*pac::EXMC::ptr() };
    let dset = dset.clamp(WRITE_DSET_MIN, WRITE_DSET_STOCK);
    if dset == WRITE_DSET_STOCK {
        exmc.snctl0.write(|w| unsafe { w.bits(SNCTL0_SRAM16) });
        exmc.snwtcfg0.write(|w| unsafe { w.bits(SNWTCFG0_RESET) });
    } else {
        // Timing first, then the control word that selects it.
        exmc.snwtcfg0.write(|w| unsafe { w.bits(snwtcfg0(dset)) });
        exmc.snctl0.write(|w| unsafe { w.bits(SNCTL0_SRAM16_EXT) });
    }
    cortex_m::asm::dsb();
    (exmc.snctl0.read().bits(), exmc.snwtcfg0.read().bits())
}

/// Restore the stock write timing (SNCTL0 0x1091, SNWTCFG0 0x0FFFFFFF); returns the read-back. For paths that only restore
/// (flash / image load: the loaded image is unknown; `DSET 0`).
#[cfg_attr(target_os = "none", optimize(size))]
pub(crate) fn restore_stock(bus: &mut impl fpgamap::Bus, dma: &mut Dma) -> (u32, u32) {
    apply(bus, dma, WRITE_DSET_STOCK)
}

/// The console `DSET <d>` command: switch the write timing and LEAVE it in force across later console commands (the
/// measurement runs are separate commands, so no guard can span them); the next `DSET 0` / `restore_stock` (also every
/// flash / image-load path and the test's guard) restores the stock timing. Returns (SNCTL0, SNWTCFG0) read back.
#[cfg(feature = "debug-deep")]
#[cfg_attr(target_os = "none", optimize(size))]
pub(crate) fn hold(bus: &mut impl fpgamap::Bus, dma: &mut Dma, dset: u8) -> (u32, u32) {
    apply(bus, dma, dset)
}

/// A non-stock (or stock) write timing in force; holds the exclusive bus and DMA, restores the stock timing on drop.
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
        apply(self.bus, self.dma, WRITE_DSET_STOCK);
    }
}
