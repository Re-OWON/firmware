//! Stack overflow guard: the stack lies BELOW the statics (memory.x `.stack`): it grows down from
//! `_stack_start` (= start of .data, ~0x20004940 today) towards `_stack_end` = the RAM base
//! 0x20000000. An MPU region with no access covers the lowest `_stack_guard_size` bytes (memory.x,
//! 1024 B), based at the RAM base = aligned to any size by construction, no rounding loss. A
//! deeper stack access faults on the guard; an access that jumps over it lands below 0x20000000
//! (outside RAM), never on the statics: they are above the stack top. The stack-frame budget check
//! in toolchain/flash fails below 14272 B stack total (= `_stack_start` - guard top; guard 1024 B).
//! MPU present on this part: MPU_TYPE 0x800 = 8 regions (read over SWD). `enable` disables every
//! region but the guard (RASR is UNKNOWN at reset on ARMv7-M, and a bootloader ran before us), the
//! count read from MPU_TYPE DREGION. The fault: data access to the guard -> MemManage (not
//! enabled) -> escalates to HardFault; HFNMIENA = 0 turns the MPU off inside HardFault, so the
//! exception entry stacks into the guard RAM and fault.rs writes FAULT_RECORD (CFSR MMFSR shows
//! DACCVIOL/MSTKERR). The guard RAM below the faulting SP is the HardFault handler's stack: a
//! frame that crosses deep into the guard leaves the handler little room.
//! HYPOTHESIS: a deep frame makes the entry stacking run below RAM; lockup until the FWDGT reset,
//! no record (a crash-reset test with a deep frame would show it wrong); the statics stay intact
//! either way.
//! `STACK_GUARD` holds the guard base for the SWD host scripts (the crash-reset stack test: SP =
//! base + `_stack_guard_size` (0x400) = the guard top, the next push faults).

use core::sync::atomic::{AtomicU32, Ordering};

const RASR_ENABLE: u32 = 1;
/// AP = 0b000: no access, privileged or not.
const RASR_AP_NO_ACCESS: u32 = 0b000 << 24;
const RASR_XN: u32 = 1 << 28;
const RBAR_VALID: u32 = 1 << 4;
const GUARD_REGION: u32 = 0;
/// MPU_TYPE DREGION field (bits 15:8): number of data regions.
const MPU_TYPE_DREGION_SHIFT: u32 = 8;
const MPU_TYPE_DREGION_MASK: u32 = 0xFF;
const CTRL_ENABLE: u32 = 1 << 0;
/// Background map = default memory map for privileged code (everything outside the guard behaves as without MPU).
const CTRL_PRIVDEFENA: u32 = 1 << 2;

#[unsafe(no_mangle)]
// static: debugger-read: stack watermark, read over SWD
pub static STACK_GUARD: AtomicU32 = AtomicU32::new(0);

unsafe extern "C" {
    /// memory.x `.stack`: lowest address the stack may use = the RAM base = the guard base.
    // static: debugger-read: linker symbol, a bound of the stack the guard reports
    static _stack_end: u32;
    /// memory.x `.stack`: initial stack pointer = start of the statics.
    // static: debugger-read: linker symbol, a bound of the stack the guard reports
    static _stack_start: u32;
    /// memory.x: guard size in bytes (the symbol's address; power of two >= 32, linker-asserted).
    // static: debugger-read: linker symbol, the guard size the guard reports
    static _stack_guard_size: u8;
}

/// End of the stack (exclusive): the initial stack pointer.
pub(crate) fn stack_top() -> u32 {
    core::ptr::addr_of!(_stack_start) as u32
}

/// Guard size in bytes (memory.x `_stack_guard_size`).
#[cfg(not(test))]
fn guard_size() -> u32 {
    core::ptr::addr_of!(_stack_guard_size) as u32
}

/// FWHOST host double (the host link has no memory.x): memory.x `_stack_guard_size = 1024`.
#[cfg(test)]
fn guard_size() -> u32 {
    1024
}

pub fn enable(mpu: &mut cortex_m::peripheral::MPU) {
    // The RAM base (memory.x asserts _stack_end == ORIGIN(RAM)): aligned to the guard size by construction.
    let base = core::ptr::addr_of!(_stack_end) as u32;
    let size = guard_size();
    // RASR SIZE field: region size = 2^(SIZE + 1) bytes.
    let rasr_size = size.trailing_zeros() - 1;
    STACK_GUARD.store(base, Ordering::Relaxed);
    // SAFETY: the guard covers only stack bytes below `base + size`, far below the current stack pointer at init.
    unsafe {
        mpu.ctrl.write(0);
        // Regions other than the guard: disabled (RNR select + RASR = 0), no stale bootloader mapping stays active.
        let regions = (mpu._type.read() >> MPU_TYPE_DREGION_SHIFT) & MPU_TYPE_DREGION_MASK;
        for region in (0..regions).filter(|&r| r != GUARD_REGION) {
            mpu.rnr.write(region);
            mpu.rasr.write(0);
        }
        mpu.rbar.write(base | RBAR_VALID | GUARD_REGION);
        mpu.rasr.write(RASR_XN | RASR_AP_NO_ACCESS | (rasr_size << 1) | RASR_ENABLE);
        mpu.ctrl.write(CTRL_ENABLE | CTRL_PRIVDEFENA);
    }
    cortex_m::asm::dsb();
    cortex_m::asm::isb();
}

/// LOOP? stack line: (never-written bytes above the guard, stack bytes above the guard). cortex-m-rt `paint-stack` fills the stack
/// with app::diag::PAINT at reset; the deepest use (main loop, interrupts, fault stacking) ends the painted run.
/// The guard itself is not read (no access: a read would fault). Scan bound = the current stack pointer; ~18 KB at
/// most = a few hundred us, so only on a `LOOP?` query.
pub fn stack_free() -> (u32, u32) {
    let base = STACK_GUARD.load(Ordering::Relaxed);
    let top = stack_top();
    if base == 0 {
        return (0, 0); // guard not enabled yet
    }
    let low = base + guard_size();
    let sp = cortex_m::register::msp::read() & !3;
    let n = (sp.saturating_sub(low) / 4) as usize;
    // SAFETY: [low, sp) is RAM above the guard and below the live stack pointer (unused stack, read only).
    let words = (0..n).map(|i| unsafe { core::ptr::read_volatile((low as *const u32).add(i)) });
    ((app::diag::painted_words(words) * 4) as u32, top - low)
}
