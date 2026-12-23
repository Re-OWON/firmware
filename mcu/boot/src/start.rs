//! Vector table, start-up code and the jump to the app. No interrupt is ever enabled here.

use boot::layout::APP_BASE;
use core::arch::{asm, global_asm};

// The reset stub: assembled unchanged, first code after reset (the trial build is entered by the stock bootloader,
// whose own stub has run already).
#[cfg(not(feature = "trial"))]
global_asm!(include_str!("../../../toolchain/flash/blpatch/bl_patch.S"), options(raw));

// Vector table: SP, reset, 14 system exceptions (all end in `fault`: the watchdog resets). No interrupt vectors.
// `boot_start` sits at offset 0x144, the address the stub continues at. `.data` and `.bss` may be empty.
global_asm!(
    ".section .boot_vectors,\"a\"",
    ".global BOOT_VECTORS",
    "BOOT_VECTORS:",
    "    .word _boot_stack_top",
    "    .word _boot_reset",
    "    .rept 14",
    "    .word fault",
    "    .endr",
    ".section .boot_start,\"ax\"",
    ".global boot_start",
    ".type boot_start,%function",
    ".thumb_func",
    "boot_start:",
    "    cpsid i",
    "    ldr r0, =0xE000ED08", // VTOR
    "    ldr r1, =BOOT_VECTORS",
    "    str r1, [r0]",
    "    ldr r0, =_boot_stack_top",
    "    mov sp, r0",
    "    ldr r0, =_sdata",
    "    ldr r1, =_edata",
    "    ldr r2, =_sidata",
    "1:  cmp r0, r1",
    "    itt lo",
    "    ldrlo r3, [r2], #4",
    "    strlo r3, [r0], #4",
    "    blo 1b",
    "    ldr r0, =_sbss",
    "    ldr r1, =_ebss",
    "    movs r3, #0",
    "2:  cmp r0, r1",
    "    it lo",
    "    strlo r3, [r0], #4",
    "    blo 2b",
    "    bl {run}",
    ".type fault,%function",
    ".thumb_func",
    "fault:",
    "    b fault",
    ".ltorg",
    run = sym crate::run::run,
);

/// Start the app as after a reset: its stack pointer, its reset vector, PRIMASK 0 with nothing pending of ours.
pub fn jump() -> ! {
    // SAFETY: the app image was checked (CRC, stack pointer, reset vector); nothing of the bootloader is used after.
    unsafe {
        asm!(
            "ldr r1, [{base}]",
            "ldr r2, [{base}, #4]",
            "mov lr, #-1",
            "msr msp, r1",
            "cpsie i",
            "bx r2",
            base = in(reg) APP_BASE,
            options(noreturn)
        )
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    // The watchdog resets (a debugger that holds it finds the loop).
    loop {
        cortex_m::asm::nop();
    }
}
