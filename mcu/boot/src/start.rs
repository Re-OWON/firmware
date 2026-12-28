//! Vector table, start-up code and the jump to the app. No interrupt is ever enabled here.

use boot::layout::APP_BASE;
use core::arch::{asm, global_asm};
use settings::loader_image::{LINK_ADDR, MAX_LEN};

// The reset stub, first code after reset: PA1 power hold, the Save-held slot failsafe, then
// `boot_start`. Own source.
global_asm!(include_str!("reset_stub.S"), options(raw));

// Vector table: SP, reset, 14 system exceptions (all end in `fault`: the watchdog resets). No
// interrupt vectors. The reset stub branches to `boot_start`.
// `.data` and `.bss` may be empty.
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

// The marker that tells the RAM loader this is our bootloader: 8 bytes in
// place behind the vector table (link.x, BOOT_MARKER_AT).
global_asm!(
    ".section .boot_marker,\"a\"",
    ".word {first}",
    ".word {second}",
    first = const boot::layout::BOOT_MARKER[0],
    second = const boot::layout::BOOT_MARKER[1],
);

// The RAM the loader image is linked for, as symbols: link.x asserts that it is free.
global_asm!(
    ".global _loader_ram_start, _loader_ram_end",
    ".set _loader_ram_start, {start}",
    ".set _loader_ram_end, {end}",
    start = const LINK_ADDR,
    end = const LINK_ADDR + MAX_LEN as u32,
);

/// Start the app with its stack pointer and its reset vector. It finds the clock at 120 MHz (8 MHz
/// without a crystal), the watchdog running (not under a debugger) and no interrupt pending.
/// PRIMASK stays 1: the app masks interrupts first and unmasks them itself.
pub fn jump() -> ! {
    // SAFETY: APP_BASE is flash, always readable and word-aligned.
    let [stack, reset] = unsafe { (APP_BASE as *const [u32; 2]).read_volatile() };
    // SAFETY: the app image was checked (CRC, stack pointer, reset vector); nothing of the
    // bootloader is used after. Fixed registers: no operand can share one with another.
    unsafe {
        asm!(
            "mov lr, #-1",
            "msr msp, r0",
            "bx r1",
            in("r0") stack,
            in("r1") reset,
            options(noreturn)
        )
    }
}

/// Start the RAM loader at `entry` (a Thumb address inside the image at `LINK_ADDR`). The image
/// was checked (header, link address, CRC) and its entry sets up its own stack, vector table and
/// clocks as its first action, so the bootloader only masks interrupts and branches; PRIMASK stays
/// 1 and nothing of the bootloader is used after.
pub fn jump_loader(entry: u32) -> ! {
    // SAFETY: `entry` is a checked Thumb address in free RAM; the loader takes over the core state.
    unsafe { asm!("cpsid i", "bx {0}", in(reg) entry, options(noreturn)) }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    // The watchdog resets (a debugger that holds it finds the loop).
    loop {
        cortex_m::asm::nop();
    }
}
