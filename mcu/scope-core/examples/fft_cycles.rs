//! Cycle proxy: the shadow FFT (fft_mcu::Run, the fw's call order: 64-pop `load` pieces, then
//! `compute` steps 0..FFT_COMPUTE_STEPS per read) as a thumbv7em-none-eabihf program for qemu-arm user mode. The
//! same crate, release profile and Thumb-2 code generation as the fw; `work/main/fft_cycles.py` builds it, runs it
//! one instruction per translation block and counts the executed instructions between the marker syscalls (one
//! getpid before every load / compute step), weighted with the Cortex-M4 cycle table.
//! argv[1] = window (r / h / f) + size (8 = 8K, 6 = 16K), e.g. `h6`. Prints the peak bin, peak code and a column
//! checksum (same before / after a bit-exact change).
#![cfg_attr(target_os = "none", no_std, no_main)]

#[cfg(not(target_os = "none"))]
fn main() {
    eprintln!("fft_cycles: thumbv7em only (work/main/fft_cycles.py)");
}

#[cfg(target_os = "none")]
mod thumb {
    use scope_core::fft::Window;
    use scope_core::fft_mcu::{Fold, Run, M};
    use scope_core::take::{FftSize, FFT_COMPUTE_STEPS};

    /// Linux syscall `nr` (r7) with three arguments.
    unsafe fn sys(nr: u32, a: u32, b: u32, c: u32) -> u32 {
        let r;
        core::arch::asm!("push {{r7}}", "mov r7, {nr}", "svc 0", "pop {{r7}}",
            nr = in(reg) nr, inout("r0") a => r, in("r1") b, in("r2") c);
        r
    }

    fn exit(code: u32) -> ! {
        unsafe { sys(1, code, 0, 0) };
        loop {}
    }

    /// The step marker in the qemu log (-strace): getpid.
    #[inline(never)]
    fn mark() {
        unsafe { sys(20, 0, 0, 0) };
    }

    fn put(s: &[u8]) {
        unsafe { sys(4, 1, s.as_ptr() as u32, s.len() as u32) };
    }

    fn put_hex(v: u32) {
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

    /// The fw's call boundaries: `Run::load` and `Run::compute` are functions of their own in the fw ELF (not inlined
    /// into the pop / step loop), so their register allocation is not the caller's.
    #[inline(never)]
    fn load(run: &mut Run, read: u8, first: usize, pops: &[u16], arena: &mut [[i16; 2]; M]) {
        run.load(read, first, pops, arena);
    }

    #[inline(never)]
    fn compute(run: &mut Run, read: u8, step: u8, arena: &mut [[i16; 2]; M]) {
        run.compute(read, step, arena);
    }

    static mut ARENA: [[i16; 2]; M] = [[0; 2]; M];
    static mut POPS: [u16; 16384] = [0; 16384];

    #[unsafe(naked)]
    #[no_mangle]
    unsafe extern "C" fn _start() -> ! {
        core::arch::naked_asm!("mov r0, sp", "bl {main}", "udf #0", main = sym main)
    }

    unsafe extern "C" fn main(sp: *const u32) -> ! {
        let argc = *sp;
        let arg: &[u8; 2] = if argc >= 2 { &*(*sp.add(2) as *const [u8; 2]) } else { b"h6" };
        let win = match arg[0] {
            b'r' => Window::Rect,
            b'f' => Window::FlatTop,
            _ => Window::Hann,
        };
        let size = if arg[1] == b'8' { FftSize::K8 } else { FftSize::K16 };
        let (n, reads) = (size.n() as usize, size.reads());
        let arena = &mut *core::ptr::addr_of_mut!(ARENA);
        let pops = &mut *core::ptr::addr_of_mut!(POPS);
        // A triangle of 100 codes peak, period 74 samples, + 2 codes of LCG noise; the high byte as the FIFO pops carry
        // flag bits (meas_stream::code takes the low byte).
        let mut lcg = 12345u32;
        for (i, p) in pops.iter_mut().enumerate() {
            lcg = lcg.wrapping_mul(1664525).wrapping_add(1013904223);
            let t = (i % 74) as i32;
            let tri = if t < 37 { t } else { 74 - t } * 200 / 37 - 100;
            let v = tri + (lcg >> 30) as i32 - 2;
            *p = (v as i8 as u8 as u16) | 0x0300;
        }
        let mut run = Run::view(size, win, Fold::default(), true);
        for read in 0..reads {
            mark();
            for (i, piece) in pops[..n].chunks(64).enumerate() {
                load(&mut run, read, 64 * i, piece, arena);
            }
            for step in 0..FFT_COMPUTE_STEPS {
                mark();
                compute(&mut run, read, step, arena);
            }
        }
        mark();
        let s = run.spectrum();
        put_hex(s.peak_bin as u32);
        put_hex(s.peak_code as u16 as u32);
        let sum = s.cols.iter().fold(0u32, |a, &c| a.wrapping_mul(31).wrapping_add(c as u16 as u32));
        put_hex(sum);
        put(b"\n");
        exit(0)
    }
}
