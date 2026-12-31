//! Crash handling for unattended SWD work (no watchdog reset while a debugger is connected). The
//! free watchdog cannot be stopped once the bootloader started it, so every crash path (HardFault,
//! unhandled interrupt, panic) ends in `stop_here`, which holds the unit, halts for a debugger or
//! lets the watchdog reset it, as the debugger state decides. The crash is recorded in
//! `FAULT_RECORD` (the `.preserved` RAM of memory.x: not touched by the bootloader, survives a
//! system reset, lost at power-off; the debugger reads it by its symbol address). The three cases
//! of `stop_here` and the third-restart rule: `mcu/fw/README.md`.

use app::crash_record::{
    FaultFrame, FaultRecord, FaultStatus, KIND_UNHANDLED_IRQ, fault_record, plain_record,
};
use core::panic::PanicInfo;
use core::ptr::{addr_of_mut, read_volatile, write_volatile};
use cortex_m_rt::{ExceptionFrame, exception};
#[cfg(not(test))]
#[cfg(not(test))]
use settings::crash_count;

const DHCSR_C_DEBUGEN: u32 = 1 << 0;
const DBGMCU_CR: *const u32 = 0xE004_2004 as *const u32;
const DBGMCU_CR_FWDGT_HOLD: u32 = 1 << 8;

/// True while a debugger is attached (DHCSR C_DEBUGEN) or was used since power-on (DBGMCU_CR
/// FWDGT_HOLD, reset only by power-on). Used by the power key (power_key.rs: longer hold during SWD
/// sessions) and console `UP?` (`dbg 0|1`).
pub fn debugger_seen() -> bool {
    debugger_attached() || debugger_used()
}

/// DHCSR C_DEBUGEN: a debugger is attached now (also console `HANG`'s refusal,
/// console_cmd/device.rs).
pub(crate) fn debugger_attached() -> bool {
    // SAFETY: `DCB::PTR` is the core debug block; DHCSR is an always-readable register.
    !cfg!(test) && unsafe { (*cortex_m::peripheral::DCB::PTR).dhcsr.read() & DHCSR_C_DEBUGEN != 0 }
}

/// DBGMCU_CR FWDGT_HOLD: a debugger was used since power-on (the watchdog counter is held in debug;
/// also console `HANG`'s refusal).
pub(crate) fn debugger_used() -> bool {
    // SAFETY: aligned read of an always-readable DBGMCU register.
    !cfg!(test) && unsafe { read_volatile(DBGMCU_CR) & DBGMCU_CR_FWDGT_HOLD != 0 }
}
const FWDGT_CTL: *mut u32 = 0x4000_3000 as *mut u32;
const FWDGT_KEY_RELOAD: u32 = 0xAAAA;

/// The last crash (`app::crash_record::FaultRecord` says what its words hold), printed by `CRASH?`.
#[unsafe(link_section = ".preserved.FAULT_RECORD")]
#[unsafe(no_mangle)]
// The fault dump (debugger-read over SWD after a reset). It lives in a NOLOAD section that no
// start-up code writes, so it holds the last crash's words or whatever the RAM powered up with:
// uninitialised on purpose.
pub static mut FAULT_RECORD: core::mem::MaybeUninit<FaultRecord> = core::mem::MaybeUninit::uninit();

#[inline(never)] // one body for the three crash paths
fn record(crash: FaultRecord) {
    // SAFETY: crash path only, interrupts do not return here; a plain volatile store into a static.
    unsafe { write_volatile(addr_of_mut!(FAULT_RECORD) as *mut FaultRecord, crash) };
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

/// The app has run for `GOOD_RUN_MS`: the bootloader's count of restarts in a row starts again at
/// 0.
#[cfg(not(test))] // host: no preserved RAM
pub(crate) fn clear_restart_count() {
    // SAFETY: aligned RAM outside every linker section (memory.x), used by the bootloader and here.
    unsafe { write_volatile(crash_count::ADDRESS as *mut [u32; 2], crash_count::words(0)) };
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

/// True when the exception entry left room for the float registers above the frame at `address`.
#[cfg(not(test))]
fn float_room(address: u32) -> bool {
    // SAFETY: `FPU::PTR` is the float context control block; these are reads of its registers. The
    // crash path uses no float register, so the entry's mark in FPCCR (LSPACT, bit 0) still stands.
    let fpu = unsafe { &*cortex_m::peripheral::FPU::PTR };
    fpu.fpccr.read() & 1 != 0 && fpu.fpcar.read() == address + 8 * 4
}

/// The addresses of the image that hold code (and constants).
#[cfg(not(test))]
fn code() -> core::ops::Range<u32> {
    unsafe extern "C" {
        /// Start of the image (static-lifetime: a linker symbol).
        static __vector_table: u32;
        /// End of its last constants (static-lifetime: a linker symbol).
        static __erodata: u32;
    }
    core::ptr::addr_of!(__vector_table) as u32..core::ptr::addr_of!(__erodata) as u32
}

/// A panic arrives here too: it ends in a trap instruction (`app::crash_record::fault_record`).
#[cfg(not(test))] // target only
#[exception]
unsafe fn HardFault(frame: &ExceptionFrame) -> ! {
    let address = frame as *const ExceptionFrame as u32;
    let (pc, lr, xpsr) = (frame.pc(), frame.lr(), frame.xpsr());
    let stacked = FaultFrame { address, pc, lr, xpsr, float_room: float_room(address) };
    let stack_top = crate::stack_guard::stack_top();
    // SAFETY: `fault_record` asks only for aligned words of the image and from the frame to the
    // stack top: flash and mapped RAM above the guard. Volatile: no reference to the stack is made.
    let read = |addr: u32| unsafe { read_volatile(addr as *const u32) };
    record(fault_record(stacked, fault_status(), stack_top, code(), read));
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

// The firmware image is built so that every panic is the trap instruction itself and nothing calls
// this. In a build without those settings (mcu/fw/.cargo/config.toml) the calls of a panic start here.
#[cfg(not(test))]
#[panic_handler]
fn panic(_: &PanicInfo) -> ! {
    // SAFETY: the trap raises the HardFault above, which does not return.
    unsafe { core::arch::asm!("udf #254", options(noreturn, nomem, nostack)) }
}
