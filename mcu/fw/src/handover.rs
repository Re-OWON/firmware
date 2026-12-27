//! Two handovers of the core state: taking over from the own bootloader at boot, and handing over
//! to the rescue RAM loader when a staged image is started.
//!
//! The bootloader leaves PRIMASK 1, VTOR at its table, the clock up, PA1 high and the free watchdog
//! running (from bare reset `main` starts it, `power::start_watchdog`); the app stops and resets
//! whatever else may be left (`quiesce`). The RAM-loader start runs that same `quiesce`, then
//! copies the staged image to its link address and branches to its entry (`start_loader`,
//! `copy_and_jump`); the loader brings the core to a reset-clean
//! state itself (mcu/ramloader/src/start.rs), so this path only detaches USB, masks, quiesces and
//! jumps.

use core::ptr::write_volatile;
use gd32f3::gd32f303 as pac;

/// SCB vector table offset register.
const SCB_VTOR: u32 = 0xE000_ED08;

// First code after reset, before RAM init (cortex-m-rt calls `__pre_init`): mask interrupts BEFORE
// moving VTOR, so no bootloader interrupt can run on half-initialised app RAM and none can land in
// an app handler before the app is ready. Interrupts are enabled again by the drivers that need
// them.
#[cfg(not(test))] // Arm code, target only
core::arch::global_asm!(
    ".section .text.__pre_init,\"ax\"",
    ".global __pre_init",
    ".type __pre_init,%function",
    ".thumb_func",
    "__pre_init:",
    "    cpsid i",
    "    ldr r0, ={vtor}",
    // cortex-m-rt link.x: the start of the app region = memory.x FLASH origin
    "    ldr r1, =__vector_table",
    "    str r1, [r0]",
    "    dsb",
    "    isb",
    "    bx lr",
    vtor = const SCB_VTOR,
);

/// APB2RST bits of every interrupt-capable peripheral the bootloader may have left running: ADC0
/// (9), ADC1 (10), TIMER0 (11),
/// SPI0 (12), TIMER7 (13), USART0 (14), ADC2 (15), TIMER8-10 (19-21). Positions: gd32f3 PAC
/// `rcu::apb2rst` field docs.
const APB2_PERIPHERALS: u32 = 0x0038_FE00;
/// APB1RST bits of the same kind: TIMER1-6 (0-5), TIMER11-13 (6-8), SPI1-2 (14-15), USART1-2 and
/// UART3-4 (17-20), I2C0-1 (21-22),
/// USBD (23), CAN0 (25), DAC (29); not WWDGT (11), BKPI (27), PMU (28). Positions: gd32f3 PAC
/// `rcu::apb1rst` field docs.
const APB1_PERIPHERALS: u32 = 0x22FE_C1FF;
/// DMA channel count: GD32F303 DMA0 has 7, DMA1 has 5.
const DMA0_CHANNELS: usize = 7;
const DMA1_CHANNELS: usize = 5;
/// Register distance of two DMA channel control registers (CHxCTL, CHxCNT, CHxPADDR, CHxMADDR, one
/// reserved word: 0x14 bytes).
const DMA_CHANNEL_STRIDE_WORDS: usize = 5;
/// CHxCTL bit 0: channel enable.
const DMA_CHEN: u32 = 1;

/// Clear CHEN of the first `count` channels of one DMA controller.
fn dma_channels_off(first_ctl: *mut u32, count: usize) {
    for channel in 0..count {
        // SAFETY: `first_ctl` is CH0CTL of a DMA controller and `count` its channel number: every
        // CHxCTL lies `DMA_CHANNEL_STRIDE_WORDS`
        // words after the one before (gd32f3 PAC `dma0` register block: 0x08, 0x1c, 0x30, ...); the
        // access is a plain read-modify-write of CHEN.
        unsafe {
            let ctl = first_ctl.add(channel * DMA_CHANNEL_STRIDE_WORDS);
            write_volatile(ctl, core::ptr::read_volatile(ctl) & !DMA_CHEN);
        }
    }
}

/// Pulse the reset of the peripherals in `mask` (set, then clear; the other bits keep their value).
fn pulse_reset<SPEC>(reg: &gd32f3::Reg<SPEC>, mask: u32)
where
    SPEC: gd32f3::RegisterSpec<Ux = u32> + gd32f3::Readable + gd32f3::Writable,
{
    reg.modify(|r, w| {
        // SAFETY: the masks above name reset bits of the register only; a reset bit is a plain
        // read/write level.
        unsafe { w.bits(r.bits() | mask) }
    });
    reg.modify(|r, w| {
        // SAFETY: as above: only the reset bits of `mask` change.
        unsafe { w.bits(r.bits() & !mask) }
    });
}

/// Stop everything a previous owner (the bootloader at boot, or the app before a RAM-loader start)
/// may have left running that can raise interrupts or move data. GPIO ports and AFIO are NOT reset:
/// PA1 holds the power, and other pins may drive the FPGA or charger. The backup domain (BKPI, PMU)
/// and the watchdogs are left alone.
pub fn quiesce(rcu: &pac::RCU, dma0: &pac::DMA0, dma1: &pac::DMA1, cp: &mut cortex_m::Peripherals) {
    // SysTick off and every NVIC line disabled (GD32F303: 68 lines); the pending flags are cleared
    // at the end.
    cp.SYST.disable_counter();
    cp.SYST.disable_interrupt();
    for icer in cp.NVIC.icer.iter().take(3) {
        // SAFETY: ICER is a write-1-to-disable register of the core NVIC; 0xFFFF_FFFF only disables
        // lines (the pending flags are handled below).
        unsafe { icer.write(0xFFFF_FFFF) };
    }

    // DMA channels off (no bus-master writes into app RAM).
    dma_channels_off(dma0.ch0ctl.as_ptr(), DMA0_CHANNELS);
    dma_channels_off(dma1.ch0ctl.as_ptr(), DMA1_CHANNELS);

    // Pulse the reset of every interrupt-capable peripheral (USB device included: clears whatever
    // USBD state the previous owner left; the host only sees a disconnect through the D+ detach in
    // main).
    pulse_reset(&rcu.apb2rst, APB2_PERIPHERALS);
    pulse_reset(&rcu.apb1rst, APB1_PERIPHERALS);

    // Pending flags last: the NVIC pending latch re-sets while a peripheral still asserts its line,
    // so the ICPR write follows the reset pulses above. A SysTick tick that came due before
    // `__pre_init`'s cpsid (the own bootloader runs none) would stay pending in ICSR (PENDSTSET),
    // which neither SYST CSR nor the NVIC ICPR clears. The app has no SysTick handler, so the first
    // `cpsie` (usb::enable_interrupt) took it on DefaultHandler (seen on the unit: FAULT_RECORD
    // 'IRQ?' irqn -1). PendSV: same ICSR path, no handler either.
    for icpr in cp.NVIC.icpr.iter().take(3) {
        // SAFETY: ICPR is a write-1-to-clear register of the core NVIC; clears the pending flags
        // after every line is disabled.
        unsafe { icpr.write(0xFFFF_FFFF) };
    }
    cortex_m::peripheral::SCB::clear_pendst();
    cortex_m::peripheral::SCB::clear_pendsv();
}

/// The machine steps of a RAM-loader start, in the one order they run (`run_loader_start`): detach
/// USB so the host sees a disconnect, mask interrupts, quiesce every interrupt/DMA source, kick the
/// watchdog, then copy the image and branch. On the target each step touches hardware; a host
/// double records the order. `copy_and_jump` never returns: nothing of the app runs after it.
pub(crate) trait LoaderStart {
    /// USB detach (pull-up off), held 100 ms so the host registers the disconnect.
    fn detach(&mut self);
    /// Mask interrupts (PRIMASK = 1) before anything else is torn down.
    fn mask_interrupts(&mut self);
    /// Everything that can raise an interrupt or move data, off (`quiesce`).
    fn quiesce(&mut self);
    /// Reload the free watchdog so the copy and branch have its full window.
    fn kick_watchdog(&mut self);
    /// Copy `words` words forward from `src` to `dst` (registers only, no push) and branch to the
    /// Thumb address `entry`.
    fn copy_and_jump(self, src: *const u32, dst: *mut u32, words: usize, entry: u32) -> !;
}

/// Run the RAM-loader start steps in order and hand control to the loader. ONE behaviour: from the
/// checked image in the staging buffer (`src`, `words` words) to the loader's entry. `dst` is the
/// link address `settings::loader_image::LINK_ADDR`; the source lies at or above it (memory.x), so
/// the forward word copy is correct.
pub(crate) fn run_loader_start(
    mut s: impl LoaderStart,
    src: *const u32,
    words: usize,
    entry: u32,
) -> ! {
    s.detach();
    s.mask_interrupts();
    s.quiesce();
    s.kick_watchdog();
    s.copy_and_jump(src, settings::loader_image::LINK_ADDR as *mut u32, words, entry)
}

/// The target steps: USB on `gpiob`, the watchdog kicked through `kick`, the peripherals stolen for
/// the one-way `quiesce` (nothing of the app runs after the jump).
#[cfg(not(test))]
struct TargetStart<'a> {
    gpiob: &'a crate::ports::PortB,
    kick: &'a mut dyn FnMut(),
}

#[cfg(not(test))]
impl LoaderStart for TargetStart<'_> {
    fn detach(&mut self) {
        crate::usb::detach(self.gpiob, self.kick);
    }
    fn mask_interrupts(&mut self) {
        cortex_m::interrupt::disable();
    }
    fn quiesce(&mut self) {
        // SAFETY: the start is the point of no return (nothing of the app runs after the jump), so
        // taking the peripherals a second time cannot alias a live owner; `quiesce` only disables
        // and resets, with interrupts already masked.
        let (dp, mut cp) = unsafe { (pac::Peripherals::steal(), cortex_m::Peripherals::steal()) };
        quiesce(&dp.RCU, &dp.DMA0, &dp.DMA1, &mut cp);
    }
    fn kick_watchdog(&mut self) {
        (self.kick)();
    }
    fn copy_and_jump(self, src: *const u32, dst: *mut u32, words: usize, entry: u32) -> ! {
        copy_and_jump(src, dst, words, entry)
    }
}

/// Start the staged RAM-loader image: detach, mask, quiesce, kick, then copy it to its link address
/// and branch to `entry` (a Thumb address = `LINK_ADDR + entry_offset`). `src` is the staging
/// buffer (`pass::state::staging_start`), `words` = the image length rounded up to words. Never
/// returns.
#[cfg(not(test))]
pub(crate) fn start_loader(
    gpiob: &crate::ports::PortB,
    kick: &mut dyn FnMut(),
    src: *const u32,
    words: usize,
    entry: u32,
) -> ! {
    run_loader_start(TargetStart { gpiob, kick }, src, words, entry)
}

/// Host double of `start_loader`: no hardware, the harness catches the panic. The order is proven
/// by `run_loader_start` with a recording `LoaderStart` (the test below).
#[cfg(test)]
pub(crate) fn start_loader(
    _gpiob: &crate::ports::PortB,
    _kick: &mut dyn FnMut(),
    _src: *const u32,
    _words: usize,
    _entry: u32,
) -> ! {
    panic!("ram loader start")
}

/// Copy `words` words forward from `src` to `dst`, then branch to the Thumb address `entry`.
/// Registers only: no push and no memory access but the copy, so the app's stack under `dst` is not
/// touched and the running code (from flash) needs no stack. The loader at `entry` sets up its own
/// stack, vector table and clocks as its first action.
#[cfg(not(test))] // Arm asm, target only
fn copy_and_jump(src: *const u32, dst: *mut u32, words: usize, entry: u32) -> ! {
    // SAFETY: `src` (STAGING) lies at or above `dst` (LINK_ADDR, memory.x assert), both word
    // aligned; `words` spans the checked image; `entry` is a checked Thumb address in the image.
    // Nothing of the app is used after the branch.
    // `noreturn` allows no outputs: the counters `src`, `dst` and `n` are passed as `in` and
    // written back in place (post-indexed load/store, `subs`), which is sound because nothing reads
    // them after the branch; `w` is a zeroed input used only as the copy scratch register.
    unsafe {
        core::arch::asm!(
            "1:",
            "  ldr {w}, [{src}], #4",
            "  str {w}, [{dst}], #4",
            "  subs {n}, {n}, #1",
            "  bne 1b",
            "  bx {entry}",
            src = in(reg) src,
            dst = in(reg) dst,
            n = in(reg) words,
            entry = in(reg) entry,
            w = in(reg) 0u32,
            options(noreturn),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{rc::Rc, vec::Vec};

    /// A `LoaderStart` that records each step; `copy_and_jump` records "start" and diverges.
    struct Recorder(Rc<core::cell::RefCell<Vec<&'static str>>>);
    impl Recorder {
        fn put(&self, step: &'static str) {
            self.0.borrow_mut().push(step);
        }
    }
    impl LoaderStart for Recorder {
        fn detach(&mut self) {
            self.put("detach");
        }
        fn mask_interrupts(&mut self) {
            self.put("mask");
        }
        fn quiesce(&mut self) {
            self.put("quiesce");
        }
        fn kick_watchdog(&mut self) {
            self.put("kick");
        }
        fn copy_and_jump(self, _: *const u32, _: *mut u32, _: usize, _: u32) -> ! {
            self.put("start");
            panic!("ram loader start")
        }
    }

    #[test]
    fn host_the_start_detaches_masks_quiesces_kicks_then_jumps() {
        let log = Rc::new(core::cell::RefCell::new(Vec::new()));
        let rec = Recorder(log.clone());
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_loader_start(rec, core::ptr::null(), 8, settings::loader_image::LINK_ADDR | 1)
        }));
        assert_eq!(r.unwrap_err().downcast_ref::<&str>(), Some(&"ram loader start"));
        assert_eq!(*log.borrow(), ["detach", "mask", "quiesce", "kick", "start"]);
    }
}
