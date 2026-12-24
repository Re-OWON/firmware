//! Read-out interpolation on the MCU (interface v3 has no FPGA read-out interpolation; the MCU does it).
//! Bit-exact model of the FPGA resampler's interpolation mode: `ratio` outputs per input,
//! 8-tap Lanczos-4 polyphase, 16 phases, coefficients normalised to 2^14 per phase.
//! - Window w[0] oldest .. w[7] newest; the outputs of a window lie between w[3] and w[4]: output k at w[3] + phase/16.
//!   A run over inputs x[0..n] gives (n - 7) * ratio outputs; output j of input m (m >= 7) = x[m - 4] + k / ratio
//!   (the MCU starts the source take 3 samples early: `Window::interp_source`).
//! - Phase of output k = floor(16 k / ratio): the RTL's Bresenham step (q, rem) = divmod(16, ratio) (ratio > 31: 0, 16)
//!   gives exactly this sequence (err = 16 k mod ratio).
//! - Value = clamp(round_half_up(sum c * w / 2^14), -128, 127) (RTL stage 5: floor + bit 13, clamp on the 30-bit acc).

/// Taps per output.
pub const TAPS: usize = 8;
/// Phases per input interval.
pub const PHASES: u32 = 16;
/// Coefficient fraction bits.
pub const COEF_FRAC: u32 = 14;

/// Lanczos-4 coefficients per phase (tap t at distance (t - 3) - phase / 16; every row sums to
/// 2^14). Generated from the Lanczos table, checked against it by the host vectors
/// (interp_vec.txt).
pub const COEF: [[i16; TAPS]; PHASES as usize] = [
    [0, 0, 0, 16384, 0, 0, 0, 0],
    [-93, 304, -850, 16271, 990, -345, 111, -4],
    [-165, 560, -1551, 15933, 2105, -719, 238, -17],
    [-216, 762, -2100, 15385, 3326, -1110, 374, -37],
    [-247, 908, -2495, 14638, 4631, -1502, 516, -65],
    [-258, 1000, -2744, 13711, 5995, -1877, 655, -98],
    [-253, 1039, -2856, 12635, 7388, -2218, 784, -135],
    [-235, 1030, -2842, 11435, 8780, -2506, 894, -172],
    [-207, 979, -2720, 10140, 10140, -2720, 979, -207],
    [-172, 894, -2506, 8780, 11435, -2842, 1030, -235],
    [-135, 784, -2218, 7388, 12635, -2856, 1039, -253],
    [-98, 655, -1877, 5995, 13711, -2744, 1000, -258],
    [-65, 516, -1502, 4631, 14638, -2495, 908, -247],
    [-37, 374, -1110, 3326, 15385, -2100, 762, -216],
    [-17, 238, -719, 2105, 15933, -1551, 560, -165],
    [-4, 111, -345, 990, 16271, -850, 304, -93],
];

/// Phase (0..16) of output `k` (0..ratio) of a window. `ratio` >= 1. Inlined: one call per interpolated sample.
#[inline(always)]
pub fn phase(k: u16, ratio: u16) -> usize {
    (PHASES * u32::from(k) / u32::from(ratio)) as usize
}

/// One interpolated point of window `w` at phase `ph` (0..16). Inlined: one call per interpolated sample.
#[inline(always)]
pub fn point(w: &[i8; TAPS], ph: usize) -> i8 {
    let c = &COEF[ph];
    let mut acc: i32 = 0;
    for t in 0..TAPS {
        acc += i32::from(c[t]) * i32::from(w[t]);
    }
    ((acc + (1 << (COEF_FRAC - 1))) >> COEF_FRAC).clamp(-128, 127) as i8
}

/// The 8-tap input shift register of one display read-out over `L` lanes read in step (`L` = 1:
/// fpgamap::window::window_points; `L` = 2: the INTERP branch of fpgamap::spans::display_math): `push` shifts one input
/// per lane in and hands the outputs that window gives to `f`, one `[i8; L]` per phase (the lanes' points of that
/// phase): none while the first TAPS - 1 inputs fill it, then min(`ratio`, outputs left) per input until `len` outputs
/// are out (the last window of a display ends mid-window).
pub struct Shift<const L: usize> {
    /// w[lane]: window of that lane, oldest .. newest.
    w: [[i8; TAPS]; L],
    /// [31:16] inputs still to come before the first full window, [15:0] outputs still to give (one word: one store
    /// per input in the display hot loop).
    todo: u32,
    ratio: u16,
    /// Leading outputs still to drop (`with_skip`: the trigger alignment's start, trig_align::skip).
    skip: u16,
}

impl<const L: usize> Shift<L> {
    /// An empty register giving `len` outputs, `ratio` (>= 1) per input.
    #[inline(always)]
    pub fn new(ratio: u16, len: u16) -> Self {
        Self::with_skip(ratio, len, 0)
    }

    /// `new` with the first `skip` outputs of the run dropped (not counted in `len`): output j given = run output
    /// j + skip (trig_align: the source's spare samples, the trigger crossing on the trigger column).
    #[inline(always)]
    pub fn with_skip(ratio: u16, len: u16, skip: u16) -> Self {
        const { assert!(L == 1 || L == 2, "one or two lanes") };
        Self { w: [[0; TAPS]; L], todo: ((TAPS as u32 - 1) << 16) | u32::from(len), ratio, skip }
    }

    /// Shift `x` (one input per lane) in; the outputs this window gives (see `Shift`) to `f`, in order.
    #[inline(always)]
    pub fn push(&mut self, x: [i8; L], mut f: impl FnMut([i8; L])) {
        // lanes written out (L is 1 or 2): the display hot loop stays one straight copy per lane, as before Shift
        let shift = |w: &mut [i8; TAPS], x: i8| {
            w.copy_within(1.., 0);
            w[TAPS - 1] = x;
        };
        shift(&mut self.w[0], x[0]);
        if L == 2 {
            shift(&mut self.w[L - 1], x[L - 1]);
        }
        if self.todo >> 16 != 0 {
            self.todo -= 1 << 16;
            return;
        }
        let mut k0 = 0;
        if self.skip != 0 {
            k0 = self.skip.min(self.ratio);
            self.skip -= k0;
        }
        let n = (self.ratio - k0).min(self.todo as u16);
        self.todo -= u32::from(n);
        for k in k0..k0 + n {
            let ph = phase(k, self.ratio);
            let p0 = point(&self.w[0], ph);
            let p1 = if L == 2 { point(&self.w[L - 1], ph) } else { p0 };
            f(core::array::from_fn(|l| if l == 0 { p0 } else { p1 }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A run over `x` (the take starting 3 samples before the first displayed one, plus 4 after the last): for each input
    /// m >= 7, the `ratio` (>= 1) outputs of window x[m - 7..=m], phases of `ratio`; (x.len() - 7) * ratio outputs (none
    /// when x.len() < 8).
    fn run(x: &[i8], ratio: u16, mut f: impl FnMut(i8)) {
        for w in x.windows(TAPS) {
            let w: &[i8; TAPS] = w.try_into().unwrap();
            for k in 0..ratio {
                f(point(w, phase(k, ratio)));
            }
        }
    }

    /// Vectors of the emitted RTL (recorded from the removed FPGA INTERP Resampler, testbench tb_interp.v deleted, 22 ratios 1..250 incl. the > 31 step path,
    /// clamp at full-scale squares, backpressure runs): `R <ratio> N <n>` / `I <hex x n>` / `O <hex x (n-7)*ratio>`.
    #[test]
    fn rtl_vectors_bit_exact() {
        let txt = include_str!("testdata/interp_vec.txt");
        let hex = |l: &str| -> Vec<i8> {
            l.split_whitespace().skip(1).map(|h| u8::from_str_radix(h, 16).unwrap() as i8).collect()
        };
        let mut lines = txt.lines();
        let (mut runs, mut points) = (0, 0);
        while let Some(head) = lines.next() {
            if head.starts_with("END") {
                assert_eq!(head, "END runs=22");
                break;
            }
            let ratio: u16 = head.split_whitespace().nth(1).unwrap().parse().unwrap();
            let x = hex(lines.next().unwrap());
            let o = hex(lines.next().unwrap());
            let mut own = Vec::new();
            run(&x, ratio, |v| own.push(v));
            assert_eq!(own.len(), o.len(), "ratio {ratio}");
            for (j, (a, b)) in own.iter().zip(&o).enumerate() {
                assert_eq!(
                    a,
                    b,
                    "ratio {ratio} output {j} (input {}, k {})",
                    j / ratio as usize + 7,
                    j % ratio as usize
                );
            }
            runs += 1;
            points += o.len();
        }
        assert_eq!(runs, 22);
        assert!(points > 50_000, "{points}");
    }

    /// Phase 0 = the unity tap: output 0 of every window = w[3]; ratio 1 = the input delayed by 4.
    #[test]
    fn phase0_identity() {
        let x: Vec<i8> = (0..40).map(|i| (i * 37 % 256) as u8 as i8).collect();
        let mut o = Vec::new();
        run(&x, 1, |v| o.push(v));
        assert_eq!(o, x[3..x.len() - 4]);
    }

    /// The closed-form phase equals the RTL's Bresenham step (q, rem) = divmod(16, r) (r > 31: (0, 16)).
    #[test]
    fn phase_is_bresenham() {
        for r in 1..=300u16 {
            let (q, rem) = if r > 31 { (0, 16) } else { (16 / u32::from(r), 16 % u32::from(r)) };
            let (mut ph, mut err) = (0u32, 0u32);
            for k in 0..r {
                assert_eq!(phase(k, r), ph as usize, "r {r} k {k}");
                if err + rem >= u32::from(r) {
                    ph += q + 1;
                    err = err + rem - u32::from(r);
                } else {
                    ph += q;
                    err += rem;
                }
            }
        }
    }

    /// The last window of a display ends mid-window: Shift over one window (8 inputs) with `len` outputs = a prefix
    /// of that window's outputs (same phases) of `run`.
    #[test]
    fn last_window_is_prefix() {
        let x = [5, -7, 100, -128, 127, 30, -2, 9];
        let mut full = Vec::new();
        run(&x, 13, |v| full.push(v));
        assert_eq!(full.len(), 13);
        for n in 0..=20u16 {
            let mut sh = Shift::<1>::new(13, n);
            let mut part = Vec::new();
            for &v in &x {
                sh.push([v], |[o]| part.push(o));
            }
            assert_eq!(part, full[..(n as usize).min(13)]);
        }
    }

    /// Shift: the outputs of `run` cut to `len` (one lane), and two lanes give the points of each lane's own run.
    #[test]
    fn shift_is_run_prefix() {
        let xa: Vec<i8> = (0..60).map(|i| (i * 37 % 256) as u8 as i8).collect();
        let xb: Vec<i8> = (0..60).map(|i| (i * 91 + 5) as u8 as i8).collect();
        for ratio in [1u16, 2, 3, 7, 16, 33] {
            let (mut ra, mut rb) = (Vec::new(), Vec::new());
            run(&xa, ratio, |v| ra.push(v));
            run(&xb, ratio, |v| rb.push(v));
            for len in
                [0u16, 1, ratio, ratio + 1, 5 * ratio - 1, ra.len() as u16, ra.len() as u16 + 9]
            {
                let (mut one, mut two) = (Shift::<1>::new(ratio, len), Shift::<2>::new(ratio, len));
                let (mut o1, mut o2) = (Vec::new(), Vec::new());
                for (&a, &b) in xa.iter().zip(&xb) {
                    one.push([a], |[v]| o1.push(v));
                    two.push([a, b], |p| o2.push(p));
                }
                let m = (len as usize).min(ra.len());
                assert_eq!(o1, ra[..m], "ratio {ratio} len {len}");
                let pairs: Vec<[i8; 2]> =
                    ra[..m].iter().zip(&rb[..m]).map(|(&a, &b)| [a, b]).collect();
                assert_eq!(o2, pairs, "ratio {ratio} len {len}");
            }
        }
    }

    /// Every phase row has unity gain (2^14).
    #[test]
    fn unity_gain() {
        for row in COEF {
            assert_eq!(row.iter().map(|&c| i32::from(c)).sum::<i32>(), 1 << COEF_FRAC);
        }
    }
}
