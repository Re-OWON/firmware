//! Cycle proxy of the take-run FFT (`fft_mcu::Run`, per read 64-pop `load` pieces, then the
//! `ComputeStep`s) for qemu-arm user mode. Build it for thumbv7em-none-eabihf with `--release
//! --features cycle-proxy` (the profile of the fw), run it under qemu-arm with one instruction per
//! translation block and count the instructions between the marker syscalls (a getpid before the
//! load of each read, before each compute step, before the trace takes the spectrum and at the end),
//! weighted with the Cortex-M4 cycle table. argv[1] = window (r / h / f), size (8 = 8K, 6 = 16K) and
//! zoom index (0 to 3), default `h60`. Prints the peak bin, the peak code and a checksum of columns.
#![cfg_attr(target_os = "none", no_std, no_main)]

#[cfg(not(target_os = "none"))]
fn main() {
    eprintln!("fft_cycles: thumbv7em only");
}

#[cfg(target_os = "none")]
#[path = "qemu_stub/mod.rs"]
mod qemu;

#[cfg(target_os = "none")]
mod thumb {
    use scope_core::fft::{Fft, Size, Window};
    use scope_core::fft_mcu::{COLUMNS, Fold, Lines, M, Run};
    use scope_core::fft_view::Trace;
    use scope_core::take::{ComputeStep, FftSize};

    use crate::qemu::{exit, mark, put, put_hex};

    /// The fw's call boundaries: `Run::load` and `Run::compute` are functions of their own in the
    /// fw ELF (not inlined into the pop / step loop), so their register allocation is not the
    /// caller's.
    #[inline(never)]
    fn load(run: &mut Run, read: u8, first: usize, pops: &[u16], arena: &mut [[i16; 2]; M]) {
        run.load(read, first, pops, arena);
    }

    #[inline(never)]
    fn compute(
        run: &mut Run,
        read: u8,
        step: ComputeStep,
        arena: &mut [[i16; 2]; M],
        lines: &mut Lines,
    ) {
        run.compute(read, step, arena, lines);
    }

    #[inline(never)]
    fn trace(run: &Run, lines: &Lines, view: &Fft) {
        let mut trace = Trace::new();
        trace.update_from(run, lines, view);
        core::hint::black_box(&trace);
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
        let arg: &[u8; 3] = if argc >= 2 { &*(*sp.add(2) as *const [u8; 3]) } else { b"h60" };
        let win = match arg[0] {
            b'r' => Window::Rect,
            b'f' => Window::FlatTop,
            _ => Window::Hann,
        };
        let size = if arg[1] == b'8' { FftSize::K8 } else { FftSize::K16 };
        let (n, reads) = (size.n() as usize, size.reads());
        let points = if arg[1] == b'8' { Size::K8 } else { Size::K16 };
        let zoom = arg[2].saturating_sub(b'0').min(3);
        let view = Fft { on: true, window: win, size: points, zoom, peaks: true, ..Fft::DEFAULT };
        let arena = &mut *core::ptr::addr_of_mut!(ARENA);
        let pops = &mut *core::ptr::addr_of_mut!(POPS);
        // A triangle of 100 codes peak, period 74 samples, + 2 codes of LCG noise; the high byte as
        // the FIFO pops carry flag bits (meas_stream::code takes the low byte).
        let mut lcg = 12345u32;
        for (i, p) in pops.iter_mut().enumerate() {
            lcg = lcg.wrapping_mul(1664525).wrapping_add(1013904223);
            let t = (i % 74) as i32;
            let tri = if t < 37 { t } else { 74 - t } * 200 / 37 - 100;
            let v = tri + (lcg >> 30) as i32 - 2;
            *p = (v as i8 as u8 as u16) | 0x0300;
        }
        let (mut run, mut lines) = (Run::view(size, win, Fold { start: 0, zoom }), [0; COLUMNS]);
        for read in 0..reads {
            mark();
            for (i, piece) in pops[..n].chunks(64).enumerate() {
                load(&mut run, read, 64 * i, piece, arena);
            }
            for step in ComputeStep::ALL {
                mark();
                compute(&mut run, read, step, arena, &mut lines);
            }
        }
        mark();
        trace(&run, &lines, &view);
        mark();
        let s = run.spectrum();
        put_hex(s.peak_bin as u32);
        put_hex(s.peak_code as u16 as u32);
        let sum =
            s.cols.iter().fold(0u32, |a, &c| a.wrapping_mul(31).wrapping_add(c as u16 as u32));
        put_hex(sum);
        put(b"\n");
        exit(0)
    }
}
