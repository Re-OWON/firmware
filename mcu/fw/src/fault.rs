//! Crash handling for unattended SWD work (project rule: no watchdog reset while an ST-Link debugger is connected).
//! The free watchdog (FWDGT) cannot be stopped once the bootloader started it, and a watchdog reset
//! while the debugger is connected would end the session. So every crash path (HardFault,
//! unhandled interrupt, panic) ends in `stop_here`:
//! - debugger attached (DHCSR C_DEBUGEN): BKPT -> core halted; FWDGT is held while halted (DBGMCU_CR FWDGT_HOLD,
//!   set by openocd's stm32f1x.cfg) -> the unit stays on and the debugger sees the crash;
//! - a debugger was used this power cycle but is gone (DBGMCU_CR FWDGT_HOLD still set; DBGMCU is reset only by
//!   power-on): keep reloading FWDGT -> the unit stays on until a debugger attaches;
//! - no debugger since power-on: no reload -> FWDGT reset -> the bootloader's reset stub re-raises PA1 -> reboot; the
//!   third restart in a row ends in the USB rescue of the bootloader (settings crash_count).
//!
//! The crash is recorded in `FAULT_RECORD` (.preserved RAM 0x2000FF00, memory.x: not touched by the bootloader, survives
//! a system reset, lost at power-off; the debugger reads it by its symbol address).

use app::diag::{
    FAULT_RECORD_WORDS, FaultStatus, KIND_HARDFAULT, KIND_UNHANDLED_IRQ, frame_record, panic_calls,
    panic_record, plain_record,
};
use core::panic::PanicInfo;
use core::ptr::{addr_of_mut, read_volatile, write_volatile};
use cortex_m_rt::{ExceptionFrame, exception};
#[cfg(not(test))]
use gd32f3::gd32f303 as pac;
#[cfg(not(test))]
use settings::crash_count;

const DHCSR_C_DEBUGEN: u32 = 1 << 0;
const DBGMCU_CR: *const u32 = 0xE004_2004 as *const u32;
const DBGMCU_CR_FWDGT_HOLD: u32 = 1 << 8;

/// True while a debugger is attached (DHCSR C_DEBUGEN) or was used since power-on (DBGMCU_CR FWDGT_HOLD, reset only by
/// power-on). Used by the power key (power.rs: longer hold during SWD sessions) and console `UP?` (`dbg 0|1`).
pub fn debugger_seen() -> bool {
    debugger_attached() || debugger_used()
}

/// DHCSR C_DEBUGEN: a debugger is attached now (also console `HANG`'s refusal, console_cmd/device.rs).
pub(crate) fn debugger_attached() -> bool {
    // SAFETY: `DCB::PTR` is the core debug block; DHCSR is an always-readable register.
    unsafe { (*cortex_m::peripheral::DCB::PTR).dhcsr.read() & DHCSR_C_DEBUGEN != 0 }
}

/// DBGMCU_CR FWDGT_HOLD: a debugger was used since power-on (the watchdog counter is held in debug; also console
/// `HANG`'s refusal).
pub(crate) fn debugger_used() -> bool {
    // SAFETY: aligned read of an always-readable DBGMCU register.
    unsafe { read_volatile(DBGMCU_CR) & DBGMCU_CR_FWDGT_HOLD != 0 }
}
const FWDGT_CTL: *mut u32 = 0x4000_3000 as *mut u32;
const FWDGT_KEY_RELOAD: u32 = 0xAAAA;

/// SCB interrupt control and state register (PENDSTSET bit 26, PENDSVSET bit 28, VECTPENDING; the
/// active vector in a crash record).
pub(crate) fn scb_icsr() -> u32 {
    // SAFETY: `SCB::PTR` is the system control block; ICSR is an always-readable register.
    unsafe { (*cortex_m::peripheral::SCB::PTR).icsr.read() }
}

/// kind, stacked pc, stacked lr, stacked xpsr, CFSR, HFSR, ICSR (active vector), MMFAR, frame SP (words 7, 8 appended; the
/// order of words 0-6 is unchanged). Words 1-3 are 0 when CFSR MSTKERR/STKERR says the entry could not stack the frame
/// (app::diag::frame_record); the frame SP is the exception frame address (SP at entry minus the frame; for IRQ? and PANC
/// the MSP at the crash). MMFAR is meaningful only with CFSR MMARVALID (bit 7). A PANC record holds the
/// calls that led to the panic in words 1-5 (app::diag::panic_record). The console `CRASH?` prints the record.
#[unsafe(link_section = ".preserved.FAULT_RECORD")]
#[unsafe(no_mangle)]
// The fault dump (debugger-read over SWD after a reset). It lives in a NOLOAD section that no
// start-up code writes, so it holds the last crash's words or whatever the RAM powered up with:
// uninitialised on purpose.
pub static mut FAULT_RECORD: core::mem::MaybeUninit<[u32; FAULT_RECORD_WORDS]> =
    core::mem::MaybeUninit::uninit();

fn record(words: [u32; FAULT_RECORD_WORDS]) {
    // SAFETY: crash path only, interrupts do not return here; plain volatile stores into a static.
    unsafe {
        let rec = addr_of_mut!(FAULT_RECORD) as *mut u32;
        for (i, w) in words.iter().enumerate() {
            write_volatile(rec.add(i), *w);
        }
    }
}

fn fault_status() -> FaultStatus {
    // SAFETY: `SCB::PTR` is the system control block; these are read-only reads of fault registers.
    let scb = unsafe { &*cortex_m::peripheral::SCB::PTR };
    FaultStatus {
        cfsr: scb.cfsr.read(),
        hfsr: scb.hfsr.read(),
        icsr: scb.icsr.read(),
        mmfar: scb.mmfar.read(),
    }
}

/// The app has run for `GOOD_RUN_MS`: the bootloader's count of restarts in a row starts again at 0.
#[cfg(not(test))] // host: no preserved RAM
pub(crate) fn clear_restart_count() {
    // SAFETY: aligned RAM outside every linker section (memory.x), used by the bootloader and here.
    unsafe { write_volatile(crash_count::ADDRESS as *mut [u32; 2], crash_count::words(0)) };
}

/// Restart into the bootloader's USB drive: the count of restarts in a row is set one below the
/// rescue threshold and the watchdog is made to expire at once, so the bootloader counts this
/// start as the threshold one. Its rescue sets the count to 0 and clears the reset flags before
/// it serves the drive, so the start after the user left the drive is a normal one, not a crash.
#[cfg(not(test))] // host: no preserved RAM, no watchdog
#[expect(
    clippy::empty_loop,
    reason = "the fault path ends in a spin on purpose: the watchdog it has just reloaded to its shortest period resets the chip; no hint instruction may change the timing of that reset"
)]
pub(crate) fn restart_into_rescue() -> ! {
    // SAFETY: as in `clear_restart_count`; FWDGT: documented key sequence, then no more reloads.
    unsafe {
        write_volatile(
            crash_count::ADDRESS as *mut [u32; 2],
            crash_count::words(crash_count::RESCUE_AT - 1),
        );
        let fwdgt = &*pac::FWDGT::ptr();
        fwdgt.ctl.write(|w| w.cmd().bits(0x5555));
        fwdgt.rld.write(|w| w.bits(0));
        // the new reload value must have reached the 40 kHz domain before the reload key
        while fwdgt.stat.read().bits() & 3 != 0 {}
        fwdgt.ctl.write(|w| w.cmd().bits(FWDGT_KEY_RELOAD as u16));
    }
    loop {}
}

/// End of every crash path; see the module comment.
pub fn stop_here() -> ! {
    loop {
        if debugger_attached() {
            cortex_m::asm::bkpt();
        } else if debugger_used() {
            // SAFETY: FWDGT_CTL reload is a plain key write.
            unsafe { write_volatile(FWDGT_CTL, FWDGT_KEY_RELOAD) };
        }
    }
}

#[cfg(not(test))] // FWHOST: target only
#[exception]
unsafe fn HardFault(frame: &ExceptionFrame) -> ! {
    let frame_sp = frame as *const ExceptionFrame as u32;
    record(frame_record(
        KIND_HARDFAULT,
        [frame.pc(), frame.lr(), frame.xpsr()],
        frame_sp,
        fault_status(),
    ));
    stop_here()
}

#[cfg(not(test))]
#[exception]
unsafe fn DefaultHandler(irqn: i16) {
    cortex_m::interrupt::disable();
    record(plain_record(
        KIND_UNHANDLED_IRQ,
        irqn as u32,
        cortex_m::register::msp::read(),
        fault_status(),
    ));
    stop_here()
}

// The place in `PanicInfo` stays unread: reading it would keep the file name of every panic site in
// flash, more than is free. The recorded calls lead to the place instead.
#[cfg(not(test))]
#[panic_handler]
fn panic(_: &PanicInfo) -> ! {
    cortex_m::interrupt::disable(); // no interrupt may run on the state the record is taken from
    let sp = cortex_m::register::msp::read();
    let frame: u32;
    // SAFETY: copies r7 and touches nothing else. r7 is the frame pointer: the target keeps frame
    // pointers in every function that makes calls.
    unsafe {
        core::arch::asm!("mov {}, r7", out(reg) frame, options(nomem, nostack, preserves_flags));
    };
    // SAFETY: `panic_calls` asks only for aligned words from the stack pointer up to the stack top:
    // mapped RAM above the guard. The reads are volatile, no reference to the stack is made.
    let calls = panic_calls(frame, sp..crate::stack_guard::stack_top(), |addr| unsafe {
        read_volatile(addr as *const u32)
    });
    record(panic_record(calls, sp, fault_status()));
    stop_here()
}
