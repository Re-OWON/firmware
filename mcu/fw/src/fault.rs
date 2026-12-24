//! Crash handling for unattended SWD work (project rule: no watchdog reset while an ST-Link debugger is connected).
//! The free watchdog (FWDGT) cannot be stopped once the bootloader started it, and its reset drops the power hold PA1
//! = unit off. So every crash path (HardFault, unhandled interrupt, panic) ends in `stop_here`:
//! - debugger attached (DHCSR C_DEBUGEN): BKPT -> core halted; FWDGT is held while halted (DBGMCU_CR FWDGT_HOLD,
//!   set by openocd's stm32f1x.cfg) -> the unit stays on and the debugger sees the crash;
//! - a debugger was used this power cycle but is gone (DBGMCU_CR FWDGT_HOLD still set; DBGMCU is reset only by
//!   power-on): keep reloading FWDGT -> the unit stays on until a debugger attaches;
//! - no debugger since power-on: no reload -> FWDGT reset -> the bootloader's reset stub re-raises PA1 -> reboot; a crash
//!   that repeats = reboot loop with the unit on, the key cannot switch it off (SWD recovery).
//! The crash is recorded in `FAULT_RECORD` (.preserved RAM 0x2000FF00, memory.x: not touched by the bootloader, survives
//! a system reset, lost at power-off; the debugger reads it by its symbol address).

use core::panic::PanicInfo;
use core::ptr::{addr_of_mut, read_volatile, write_volatile};
use app::diag::{
    frame_record, panic_record, plain_record, FaultStatus, FAULT_RECORD_WORDS, KIND_HARDFAULT, KIND_UNHANDLED_IRQ,
};
use cortex_m_rt::{exception, ExceptionFrame};

const DHCSR: *const u32 = 0xE000_EDF0 as *const u32;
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
    // SAFETY: aligned read of an always-readable core debug register.
    unsafe { read_volatile(DHCSR) & DHCSR_C_DEBUGEN != 0 }
}

/// DBGMCU_CR FWDGT_HOLD: a debugger was used since power-on (the watchdog counter is held in debug; also console
/// `HANG`'s refusal).
pub(crate) fn debugger_used() -> bool {
    // SAFETY: aligned read of an always-readable DBGMCU register.
    unsafe { read_volatile(DBGMCU_CR) & DBGMCU_CR_FWDGT_HOLD != 0 }
}
const FWDGT_CTL: *mut u32 = 0x4000_3000 as *mut u32;
const FWDGT_KEY_RELOAD: u32 = 0xAAAA;
const SCB_CFSR: *const u32 = 0xE000_ED28 as *const u32;
const SCB_HFSR: *const u32 = 0xE000_ED2C as *const u32;
/// SCB interrupt control and state register (PENDSTSET bit 26, PENDSVSET bit 28, VECTPENDING; the active vector in a crash record).
pub(crate) const SCB_ICSR: *const u32 = 0xE000_ED04 as *const u32;
const SCB_MMFAR: *const u32 = 0xE000_ED34 as *const u32;

/// kind, stacked pc, stacked lr, stacked xpsr, CFSR, HFSR, ICSR (active vector), MMFAR, frame SP (words 7, 8 appended; the
/// order of words 0-6 is unchanged). Words 1-3 are 0 when CFSR MSTKERR/STKERR says the entry could not stack the frame
/// (app::diag::frame_record); the frame SP is the exception frame address (SP at entry minus the frame; for IRQ? and PANC
/// the MSP at the crash). MMFAR is meaningful only with CFSR MMARVALID (bit 7). A PANC record holds the panic file path
/// address and length and the line in the pc and lr words (app::diag::panic_record); the console `CRASH?` reads it.
#[unsafe(link_section = ".preserved.FAULT_RECORD")]
#[unsafe(no_mangle)]
// static: debugger-read: the fault dump, read over SWD after a reset
pub static mut FAULT_RECORD: [u32; FAULT_RECORD_WORDS] = [0; FAULT_RECORD_WORDS];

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
    // SAFETY: read-only system control registers.
    unsafe {
        FaultStatus {
            cfsr: read_volatile(SCB_CFSR),
            hfsr: read_volatile(SCB_HFSR),
            icsr: read_volatile(SCB_ICSR),
            mmfar: read_volatile(SCB_MMFAR),
        }
    }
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
    record(frame_record(KIND_HARDFAULT, [frame.pc(), frame.lr(), frame.xpsr()], frame_sp, fault_status()));
    stop_here()
}

#[cfg(not(test))]
#[exception]
unsafe fn DefaultHandler(irqn: i16) {
    record(plain_record(KIND_UNHANDLED_IRQ, irqn as u32, cortex_m::register::msp::read(), fault_status()));
    stop_here()
}

#[cfg(not(test))]
#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    #[cfg(feature = "panic-location")]
    let (file, line) = info.location().map_or(("", 0), |l| (l.file(), l.line()));
    // Without the feature the Location constants are dead and the linker drops them: no place is recorded.
    #[cfg(not(feature = "panic-location"))]
    let (file, line, _) = ("", 0, info);
    record(panic_record(file.as_ptr() as u32, file.len(), line, cortex_m::register::msp::read(), fault_status()));
    stop_here()
}
