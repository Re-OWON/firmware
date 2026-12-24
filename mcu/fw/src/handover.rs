//! Taking over from the own bootloader (mcu/boot).
//!
//! Its jump (mcu/boot start.rs `jump`) loads MSP, enables interrupts (PRIMASK 0) and branches to
//! the reset vector. It uses no interrupt itself, but it leaves VTOR at its own table, the 120 MHz
//! clock (8 MHz if the crystal failed), PA1 high and the free watchdog running (~19 s, cannot be
//! stopped; not started under a debugger). The app relies on none of this: it stops and resets
//! whatever may be left.

use core::ptr::{addr_of_mut, read_volatile, write_volatile};
use gd32f3::gd32f303 as pac;

/// SCB vector table offset register.
const SCB_VTOR: u32 = 0xE000_ED08;

// First code after reset, before RAM init (cortex-m-rt calls `__pre_init`): mask interrupts BEFORE
// moving VTOR, so no bootloader interrupt can run on half-initialised app RAM and none can land in an
// app handler before the app is ready. Interrupts are enabled again by the drivers that need them.
#[cfg(not(test))] // FWHOST: Arm code, target only
core::arch::global_asm!(
    ".section .text.__pre_init,\"ax\"",
    ".global __pre_init",
    ".type __pre_init,%function",
    ".thumb_func",
    "__pre_init:",
    "    cpsid i",
    "    ldr r0, ={vtor}",
    "    ldr r1, =__vector_table",   // cortex-m-rt link.x: the start of the app region = memory.x FLASH origin
    "    str r1, [r0]",
    "    dsb",
    "    isb",
    "    bx lr",
    vtor = const SCB_VTOR,
);

/// Stop everything the bootloader may have left running that can raise interrupts or move data.
/// GPIO ports and AFIO are NOT reset: PA1 holds the power, and other pins may drive the FPGA or charger.
/// The backup domain (BKPI, PMU) and the watchdogs are left alone.
#[expect(
    clippy::needless_range_loop,
    reason = "the index is the word number written to the handover record (also its address offset), so the iterator form would hide the pairing the loop states"
)]
pub fn quiesce_bootloader_state(
    rcu: &pac::RCU,
    dma0: &pac::DMA0,
    dma1: &pac::DMA1,
    cp: &mut cortex_m::Peripherals,
) {
    // What the bootloader left pending, for the debugger (HANDOVER_PENDING): ICSR before any clear.
    // SAFETY: a read of the always-readable SCB ICSR and a plain volatile store into a static only this function writes; main has not started yet.
    unsafe {
        write_volatile(addr_of_mut!(HANDOVER_PENDING[0]), read_volatile(crate::fault::SCB_ICSR));
    };
    // SysTick off and every NVIC line disabled (GD32F303: 68 lines); the pending flags are cleared at the end.
    cp.SYST.disable_counter();
    cp.SYST.disable_interrupt();
    for word in 0..3 {
        // SAFETY: ICER is a write-1-to-disable register of the core NVIC; 0xFFFF_FFFF only disables lines (the pending flags are handled below).
        unsafe { cp.NVIC.icer[word].write(0xFFFF_FFFF) };
    }

    // DMA channels off (no bus-master writes into app RAM).
    dma0.ch0ctl.modify(|_, w| w.chen().clear_bit());
    dma0.ch1ctl.modify(|_, w| w.chen().clear_bit());
    dma0.ch2ctl.modify(|_, w| w.chen().clear_bit());
    dma0.ch3ctl.modify(|_, w| w.chen().clear_bit());
    dma0.ch4ctl.modify(|_, w| w.chen().clear_bit());
    dma0.ch5ctl.modify(|_, w| w.chen().clear_bit());
    dma0.ch6ctl.modify(|_, w| w.chen().clear_bit());
    dma1.ch0ctl.modify(|_, w| w.chen().clear_bit());
    dma1.ch1ctl.modify(|_, w| w.chen().clear_bit());
    dma1.ch2ctl.modify(|_, w| w.chen().clear_bit());
    dma1.ch3ctl.modify(|_, w| w.chen().clear_bit());
    dma1.ch4ctl.modify(|_, w| w.chen().clear_bit());

    // Pulse the reset of every interrupt-capable peripheral (USB device included: clears whatever USBD state the
    // previous owner left; the host only sees a disconnect through the D+ detach in main).
    rcu.apb2rst.modify(|_, w| {
        w.adc0rst()
            .set_bit()
            .adc1rst()
            .set_bit()
            .adc2rst()
            .set_bit()
            .timer0rst()
            .set_bit()
            .timer7rst()
            .set_bit()
            .timer8rst()
            .set_bit()
            .timer9rst()
            .set_bit()
            .timer10rst()
            .set_bit()
            .spi0rst()
            .set_bit()
            .usart0rst()
            .set_bit()
    });
    rcu.apb2rst.modify(|_, w| {
        w.adc0rst()
            .clear_bit()
            .adc1rst()
            .clear_bit()
            .adc2rst()
            .clear_bit()
            .timer0rst()
            .clear_bit()
            .timer7rst()
            .clear_bit()
            .timer8rst()
            .clear_bit()
            .timer9rst()
            .clear_bit()
            .timer10rst()
            .clear_bit()
            .spi0rst()
            .clear_bit()
            .usart0rst()
            .clear_bit()
    });
    rcu.apb1rst.modify(|_, w| {
        w.timer1rst()
            .set_bit()
            .timer2rst()
            .set_bit()
            .timer3rst()
            .set_bit()
            .timer4rst()
            .set_bit()
            .timer5rst()
            .set_bit()
            .timer6rst()
            .set_bit()
            .timer11rst()
            .set_bit()
            .timer12rst()
            .set_bit()
            .timer13rst()
            .set_bit()
            .spi1rst()
            .set_bit()
            .spi2rst()
            .set_bit()
            .usart1rst()
            .set_bit()
            .usart2rst()
            .set_bit()
            .uart3rst()
            .set_bit()
            .uart4rst()
            .set_bit()
            .i2c0rst()
            .set_bit()
            .i2c1rst()
            .set_bit()
            .usbdrst()
            .set_bit()
            .can0rst()
            .set_bit()
            .dacrst()
            .set_bit()
    });
    rcu.apb1rst.modify(|_, w| {
        w.timer1rst()
            .clear_bit()
            .timer2rst()
            .clear_bit()
            .timer3rst()
            .clear_bit()
            .timer4rst()
            .clear_bit()
            .timer5rst()
            .clear_bit()
            .timer6rst()
            .clear_bit()
            .timer11rst()
            .clear_bit()
            .timer12rst()
            .clear_bit()
            .timer13rst()
            .clear_bit()
            .spi1rst()
            .clear_bit()
            .spi2rst()
            .clear_bit()
            .usart1rst()
            .clear_bit()
            .usart2rst()
            .clear_bit()
            .uart3rst()
            .clear_bit()
            .uart4rst()
            .clear_bit()
            .i2c0rst()
            .clear_bit()
            .i2c1rst()
            .clear_bit()
            .usbdrst()
            .clear_bit()
            .can0rst()
            .clear_bit()
            .dacrst()
            .clear_bit()
    });

    // Pending flags last: the NVIC pending latch re-sets while a peripheral still asserts its line, so the ICPR write
    // follows the reset pulses above. The bootloader runs a 1 ms SysTick (RVR 119999) with TICKINT; a tick that came
    // due after `__pre_init`'s cpsid stays pending in ICSR (PENDSTSET), which neither SYST CSR nor the NVIC ICPR
    // clears. The app has no SysTick handler, so the first `cpsie` (usb::enable_interrupt) took it on DefaultHandler
    // (seen on the unit: FAULT_RECORD 'IRQ?' irqn -1). PendSV: same ICSR path, no handler either.
    for word in 0..3 {
        // SAFETY: volatile reads of NVIC ISPR into the debugger record (see above).
        unsafe {
            write_volatile(addr_of_mut!(HANDOVER_PENDING[word + 1]), cp.NVIC.ispr[word].read());
        };
    }
    for word in 0..3 {
        // SAFETY: ICPR is a write-1-to-clear register of the core NVIC; clears the pending flags after every line is disabled.
        unsafe { cp.NVIC.icpr[word].write(0xFFFF_FFFF) };
    }
    cortex_m::peripheral::SCB::clear_pendst();
    cortex_m::peripheral::SCB::clear_pendsv();
}

/// Debugger record of what the bootloader left pending (read by its nm address, never by the app):
/// word 0 = ICSR at `quiesce_bootloader_state` entry (before any clear), words 1-3 = NVIC ISPR0-2 just before the
/// final ICPR write. Zero-initialised RAM, rewritten every boot.
#[unsafe(no_mangle)]
// static: debugger-read: what the bootloader left pending, read over SWD
pub static mut HANDOVER_PENDING: [u32; 4] = [0; 4];
