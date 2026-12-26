//! Taking over from the own bootloader (mcu/boot).
//!
//! Its jump (mcu/boot/src/start.rs `jump`) loads MSP and branches to the reset vector. It uses no
//! interrupt and no DMA, so nothing writes RAM while .data and .bss are set up. It leaves PRIMASK
//! 1, VTOR at its own table, the 120 MHz clock (8 MHz if the crystal failed), PA1 high and the free
//! watchdog running (~19 s, cannot be stopped; not started under a debugger). The app stops and
//! resets whatever else may be left.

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

/// Stop everything the bootloader may have left running that can raise interrupts or move data.
/// GPIO ports and AFIO are NOT reset: PA1 holds the power, and other pins may drive the FPGA or
/// charger. The backup domain (BKPI, PMU) and the watchdogs are left alone.
pub fn quiesce_bootloader_state(
    rcu: &pac::RCU,
    dma0: &pac::DMA0,
    dma1: &pac::DMA1,
    cp: &mut cortex_m::Peripherals,
) {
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
