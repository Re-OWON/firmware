//! Cycle proxy of the PEAK Timing measure (meas_stream::Timing, the fw's call order: a Levels pass over the lane's
//! pops, then `Timing::with_pairs(.., true)` fed 64 u8 codes at a time like fpgamap shadow `feed_timing`, then
//! `finish`), as a thumbv7em-none-eabihf program for qemu-arm user mode (fft_cycles.rs is the FFT twin).
//! A script of the authors builds it, runs it one instruction per translation block and counts the executed
//! instructions between the marker syscalls (getpid), weighted with the Cortex-M4 cycle table.
//! Workload: a PEAK record of a sine, 2 lanes (lane 0: 100 codes peak; lane 1: 60 codes peak, +10 offset, a
//! quarter period late), each pair = (min, max) of 8 sub-samples of its two nominal steps + 2 codes of LCG noise.
//! argv[1] = sine period in pops (decimal, default 100 = 10 kHz at 1 us per pop), argv[2] = pairs per lane
//! (default 8192). Prints per lane: zone changes of the (m, m) stream, rising edges, period (1/256 steps), a result
//! checksum (same before / after a bit-exact change).
#![cfg_attr(target_os = "none", no_std, no_main)]

#[cfg(not(target_os = "none"))]
fn main() {
    eprintln!("timing_cycles: thumbv7em only");
}

#[cfg(target_os = "none")]
mod thumb {
    use scope_core::meas_stream::{Levels, Levels2, Timing, TimingResult};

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

    /// The fw's call boundaries: `Timing::add` (one u8 instance) and `finish` are called from the shadow pop step, not
    /// inlined into this program's loop.
    #[inline(never)]
    fn add(t: &mut Timing, codes: &[u8]) {
        t.add(codes);
    }

    #[inline(never)]
    fn finish(t: &Timing) -> TimingResult {
        t.finish()
    }

    /// Pops per lane at most (8192 pairs).
    const MAX_POPS: usize = 16384;
    static mut POPS: [[u16; MAX_POPS]; 2] = [[0; MAX_POPS]; 2];

    /// sin(2 pi num / den) in Q14 (Bhaskara's rational form, <= 0.2 % off: the shape only matters).
    fn sin_q14(num: u32, den: u32) -> i32 {
        let ph = (num % den) as i64;
        let (half, neg) = (den as i64, 2 * ph >= den as i64);
        let x = if neg { 2 * ph - half } else { 2 * ph }; // x / half = t in [0, 1): sin(pi t)
        let p = x * (half - x);
        let s = (16 * p * 16384 / (5 * half * half - 4 * p)) as i32;
        if neg { -s } else { s }
    }

    fn decimal(arg: *const u8, default: u32) -> u32 {
        if arg.is_null() {
            return default;
        }
        let (mut v, mut i) = (0u32, 0);
        unsafe {
            while (*arg.add(i)).is_ascii_digit() {
                v = v * 10 + (*arg.add(i) - b'0') as u32;
                i += 1;
            }
        }
        if i == 0 { default } else { v }
    }

    /// Zone index of `v` among the Timing thresholds (2 x the thresholds below + 1 on one): the `add_samples` fast
    /// path runs while it stays, so its changes count the full `sample` steps.
    fn zone(l: &Levels2, v: i16) -> u32 {
        let th =
            [l.lo10, l.mid - l.fit, l.mid - l.hyst, l.mid, l.mid + l.hyst, l.mid + l.fit, l.hi90];
        th.iter()
            .map(|&t| {
                if t < v {
                    2
                } else if t == v {
                    1
                } else {
                    0
                }
            })
            .sum()
    }

    #[unsafe(naked)]
    #[no_mangle]
    unsafe extern "C" fn _start() -> ! {
        core::arch::naked_asm!("mov r0, sp", "bl {main}", "udf #0", main = sym main)
    }

    unsafe extern "C" fn main(sp: *const u32) -> ! {
        let argc = *sp;
        let period =
            decimal(if argc >= 2 { *sp.add(2) as *const u8 } else { core::ptr::null() }, 100)
                .max(4);
        let pairs =
            (decimal(if argc >= 3 { *sp.add(3) as *const u8 } else { core::ptr::null() }, 8192)
                as usize)
                .clamp(1, MAX_POPS / 2);
        let pops = &mut *core::ptr::addr_of_mut!(POPS);
        let mut lcg = 12345u32;
        for (lane, lane_pops) in pops.iter_mut().enumerate() {
            let (amp, off, late) = if lane == 0 { (100, 0, 0) } else { (60, 10, period) };
            for (j, pair) in lane_pops[..2 * pairs].chunks_mut(2).enumerate() {
                let (mut lo, mut hi) = (i32::MAX, i32::MIN);
                for s in 0..8u32 {
                    lcg = lcg.wrapping_mul(1664525).wrapping_add(1013904223);
                    // sub-sample s of the pair's two nominal steps: phase (2 j + s / 4) pops = (8 j + s) / (4 period)
                    let v = (amp * sin_q14(8 * j as u32 + s + 4 * period - late, 4 * period) >> 14)
                        + off
                        + (lcg >> 30) as i32
                        - 2;
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
                // the high byte as the FIFO pops carry flag bits (meas_stream::code takes the low byte)
                pair[0] = (lo.clamp(-127, 127) as i8 as u8 as u16) | 0x0300;
                pair[1] = (hi.clamp(-127, 127) as i8 as u8 as u16) | 0x0300;
            }
        }
        // read 0: the Levels pass (CHUNK_POPS pieces as take.rs), both lanes
        mark();
        let mut l2 = [None; 2];
        for (lane, lane_pops) in pops.iter().enumerate() {
            let mut lv = Levels::default();
            for piece in lane_pops[..2 * pairs].chunks(2048) {
                lv.add(piece);
            }
            l2[lane] = lv.finish().as_ref().and_then(Levels2::of);
        }
        // read 1: Timing, one marked step per lane (64 u8 codes per `add` as feed_timing, + finish)
        let mut res = [TimingResult::default(); 2];
        for (lane, lane_pops) in pops.iter().enumerate() {
            mark();
            let Some(l2) = l2[lane] else { continue };
            let mut t = Timing::with_pairs(l2, true);
            let mut stage = [0u8; 64];
            for piece in lane_pops[..2 * pairs].chunks(64) {
                for (d, &p) in stage.iter_mut().zip(piece) {
                    *d = p as u8;
                }
                add(&mut t, &stage[..piece.len()]);
            }
            res[lane] = finish(&t);
        }
        mark();
        for (lane, lane_pops) in pops.iter().enumerate() {
            let Some(l2) = l2[lane] else { continue };
            let (mut zones, mut last) = (0u32, u32::MAX);
            for pair in lane_pops[..2 * pairs].chunks(2) {
                let m = ((pair[0] as u8 as i8 as i16 + pair[1] as u8 as i8 as i16) >> 1) * 2;
                let z = zone(&l2, m);
                zones += (z != last) as u32;
                last = z;
            }
            let r = &res[lane];
            put_hex(zones);
            put_hex(r.rising);
            put_hex(r.period().unwrap_or(-1) as u32);
            let words = [
                r.rising as i64,
                r.first_rise,
                r.last_rise,
                r.high.sum,
                r.high.count as i64,
                r.low.sum,
                r.low.count as i64,
                r.rise.sum,
                r.rise.count as i64,
                r.fall.sum,
                r.fall.count as i64,
            ];
            let sum = words.iter().fold(0u32, |a, &w| {
                a.wrapping_mul(31)
                    .wrapping_add(w as u32)
                    .wrapping_mul(31)
                    .wrapping_add((w >> 32) as u32)
            });
            put_hex(sum);
        }
        put(b"\n");
        exit(0)
    }
}
