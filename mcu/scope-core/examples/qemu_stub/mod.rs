//! The qemu-arm user-mode stub of the cycle-proxy examples (fft_cycles.rs, timing_cycles.rs): Linux
//! syscalls, the step marker the script counts between, the output and the panic handler of a
//! `no_std` thumbv7em program.

/// Linux syscall `nr` (r7) with three arguments.
unsafe fn sys(nr: u32, a: u32, b: u32, c: u32) -> u32 {
    let r;
    core::arch::asm!("push {{r7}}", "mov r7, {nr}", "svc 0", "pop {{r7}}",
        nr = in(reg) nr, inout("r0") a => r, in("r1") b, in("r2") c);
    r
}

pub(crate) fn exit(code: u32) -> ! {
    unsafe { sys(1, code, 0, 0) };
    loop {}
}

/// The step marker in the qemu log (-strace): getpid.
#[inline(never)]
pub(crate) fn mark() {
    unsafe { sys(20, 0, 0, 0) };
}

pub(crate) fn put(s: &[u8]) {
    unsafe { sys(4, 1, s.as_ptr() as u32, s.len() as u32) };
}

pub(crate) fn put_hex(v: u32) {
    let mut b = [0u8; 9];
    for (i, c) in b.iter_mut().take(8).enumerate() {
        *c = b"0123456789abcdef"[(v >> (28 - 4 * i) & 15) as usize];
    }
    b[8] = b' ';
    put(&b);
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    put(b"panic\n");
    exit(101)
}
