//! Vector table, start-up code and the jump to the app. No interrupt is ever enabled here.

#[cfg(not(feature = "swap"))]
use boot::layout::APP_BASE;
#[cfg(not(feature = "swap"))]
use core::arch::asm;
use core::arch::global_asm;

// The reset stub, first code after reset: PA1 power hold, the Save-held slot failsafe, then
// `boot_start`. Own source.
#[cfg(not(feature = "swap"))]
global_asm!(include_str!("reset_stub.S"), options(raw));

// The installer and the restorer are entered by a bootloader, the original one with its 1 ms
// SysTick interrupt running and PRIMASK 0, or by a reset through the interim page 0. All get the
// core state of a reset: a pending interrupt would end in `fault`.
#[cfg(feature = "swap")]
global_asm!(
    ".section .text,\"ax\"",
    ".global program_entry",
    ".type program_entry,%function",
    ".thumb_func",
    "program_entry:",
    "    cpsid i",
    "    movs r1, #0",
    "    ldr r0, =0xE000E010", // SysTick CTRL
    "    str r1, [r0]",
    "    mvn r1, #0",
    "    ldr r0, =0xE000E180", // NVIC ICER0-2: every line off
    "    str r1, [r0]",
    "    str r1, [r0, #4]",
    "    str r1, [r0, #8]",
    "    ldr r0, =0xE000E280", // NVIC ICPR0-2: nothing pending
    "    str r1, [r0]",
    "    str r1, [r0, #4]",
    "    str r1, [r0, #8]",
    "    ldr r0, =0xE000ED04", // ICSR: PENDSVCLR | PENDSTCLR
    "    ldr r1, =0x0A000000",
    "    str r1, [r0]",
    "    dsb",
    "    isb",
    "    b.w boot_start",
    ".ltorg",
);

// Where the two bootloaders look for the first two vectors of the restorer: ours at the app base,
// the original one at its own.
#[cfg(feature = "restore")]
global_asm!(
    ".section .app_vectors,\"a\"",
    ".word _boot_stack_top",
    ".word _boot_reset",
    ".section .original_app_vectors,\"a\"",
    ".word _boot_stack_top",
    ".word _boot_reset",
);

// Vector table: SP, reset, 14 system exceptions (all end in `fault`: the watchdog resets). No
// interrupt vectors. `boot_start` sits at offset 0x144 (link.x), where the stub branches to it.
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

// The marker that tells the RAM loader this is our bootloader (boot::layout::is_ours): 8 bytes in
// the padding behind the vector table (link.x, BOOT_MARKER_AT). Not in the installer and the
// restorer: they run elsewhere.
#[cfg(not(feature = "swap"))]
global_asm!(
    ".section .boot_marker,\"a\"",
    ".word {first}",
    ".word {second}",
    first = const boot::layout::BOOT_MARKER[0],
    second = const boot::layout::BOOT_MARKER[1],
);

#[cfg(not(feature = "swap"))]
/// Start the app as after a reset: its stack pointer and its reset vector, nothing
/// pending of ours. PRIMASK stays 1: the app masks interrupts first and unmasks them itself.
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

#[cfg(all(feature = "rescue", not(feature = "swap")))]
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
