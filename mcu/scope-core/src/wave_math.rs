//! f32 sine/cosine and Bessel J1/Y1 for the generator tables (own versions to keep the stack frames
//! small).
//!
//! Why not libm: libm::sinf/cosf (and j1f/y1f, which call them) enter rem_pio2f, whose 672 B frame
//! carries the huge-argument reduction (Payne-Hanek). Every caller here has a bounded argument (|x|
//! <= 90 rad: AmpAlt sin(90 x); Bessel x <= 16.7), so a three-part Cody-Waite reduction is exact
//! enough and the frames stay small. Host tests compare against f64 std/libm (`tests` below).

/// pi/2 in three f32 parts (Cody-Waite reduction; test `pio2_parts_are_half_pi` derives them):
/// the low 7 bits of P1 and P2 are 0, so k * P1 and k * P2 are exact for |k| < 128, i.e.
/// |x| < ~200 rad.
const PIO2_1: f32 = 1.570_785_5; // 0x3fc90f80
const PIO2_2: f32 = 1.080_427_3e-5; // 0x37354400
const PIO2_3: f32 = 6.077_094_4e-11; // 0x2e85a300
/// Largest argument the reduction is exact for (see PIO2_1).
pub const MAX_ARG: f32 = 200.0;

/// Taylor kernels on |r| <= pi/4 (truncation < 2e-9 relative, below f32 rounding).
fn kernel_sin(r: f32) -> f32 {
    let z = r * r;
    r + r * z * (-1.0 / 6.0 + z * (1.0 / 120.0 + z * (-1.0 / 5040.0 + z * (1.0 / 362_880.0))))
}

fn kernel_cos(r: f32) -> f32 {
    let z = r * r;
    1.0 + z
        * (-0.5
            + z * (1.0 / 24.0
                + z * (-1.0 / 720.0 + z * (1.0 / 40_320.0 + z * (-1.0 / 3_628_800.0)))))
}

/// (sin x, cos x) for |x| <= MAX_ARG.
pub fn sin_cos(x: f32) -> (f32, f32) {
    debug_assert!(x.abs() <= MAX_ARG, "wave_math argument {x}");
    let kf = x * core::f32::consts::FRAC_2_PI;
    let k = if kf >= 0.0 { (kf + 0.5) as i32 } else { (kf - 0.5) as i32 };
    let kf = k as f32;
    let r = ((x - kf * PIO2_1) - kf * PIO2_2) - kf * PIO2_3;
    let (s, c) = (kernel_sin(r), kernel_cos(r));
    match k & 3 {
        0 => (s, c),
        1 => (c, -s),
        2 => (-s, -c),
        _ => (-c, s),
    }
}

pub fn sin(x: f32) -> f32 {
    sin_cos(x).0
}

pub fn cos(x: f32) -> f32 {
    sin_cos(x).1
}

/// Euler's constant.
#[expect(
    clippy::approx_constant,
    reason = "the literal is the documented value of this table / tolerance, not the mathematical constant; the constant of std is not stable or would change the compared value"
)]
const EULER_GAMMA: f32 = 0.577_215_7;

/// The three sums of `bessel_miller`.
struct BesselSums {
    j0: f32,
    j1: f32,
    /// The odd Neumann sum.
    odd: f32,
}

/// (J0, J1, odd Neumann sum) for 0 < x <= 20 by Miller's backward recurrence b(m-1) = 2m/x b(m) -
/// b(m+1), normalised with J0 + 2 (J2 + J4 + ...) = 1. Odd sum = -J1 + sum_{k>=1} (-1)^(k+1)
/// (2k+1)/(k(k+1)) J(2k+1) (the derivative of the Neumann series of Y0, A&S 9.1.88, regrouped per
/// odd order; used by y1). Start order x + 30 (even): J(start)/J0 < 1e-9 over the range (host test
/// vs libm).
fn bessel_miller(x: f32) -> BesselSums {
    debug_assert!(x > 0.0 && x <= 20.0, "bessel argument {x}");
    let start = 2 * ((x as u32 + 30) / 2);
    let two_over_x = 2.0 / x;
    let (mut above, mut cur) = (0.0f32, 1e-30f32); // b(m+1), b(m) for m = start
    let (mut norm, mut odd, mut j1) = (0.0f32, 0.0f32, 0.0f32);
    let mut m = start;
    loop {
        if m % 2 == 0 {
            norm += if m == 0 { cur } else { 2.0 * cur };
        } else if m == 1 {
            j1 = cur;
            odd -= cur;
        } else {
            let k = (m - 1) / 2;
            let w = (2 * k + 1) as f32 / (k * (k + 1)) as f32;
            odd += if k % 2 == 1 { w * cur } else { -w * cur };
        }
        if m == 0 {
            break;
        }
        let below = m as f32 * two_over_x * cur - above;
        above = cur;
        cur = below;
        m -= 1;
        // Rescale before f32 overflow (small x: b(0)/b(start) reaches ~1e60).
        if cur.abs() > 1e15 {
            const S: f32 = 1e-15;
            cur *= S;
            above *= S;
            norm *= S;
            odd *= S;
            j1 *= S;
        }
    }
    BesselSums { j0: cur / norm, j1: j1 / norm, odd: odd / norm }
}

/// Bessel J1(x), 0 <= x <= 20.
pub fn bessel_j1(x: f32) -> f32 {
    if x == 0.0 {
        return 0.0;
    }
    bessel_miller(x).j1
}

/// Bessel Y1(x), 0 < x <= 20: Y1 = -Y0' of A&S 9.1.88, Y1 = 2/pi ((ln(x/2) + gamma) J1 - J0/x + odd
/// sum).
pub fn bessel_y1(x: f32) -> f32 {
    let BesselSums { j0, j1, odd } = bessel_miller(x);
    core::f32::consts::FRAC_2_PI * ((libm::logf(x / 2.0) + EULER_GAMMA) * j1 - j0 / x + odd)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The three parts are pi/2 cut into 24-bit pieces with 7 zero low bits in the first two (the
    /// reduction's exactness); the first two plus the third reach pi/2 to the f32 rounding of the
    /// third.
    #[test]
    fn pio2_parts_are_half_pi() {
        assert_eq!(PIO2_1.to_bits() & 0x7f, 0);
        assert_eq!(PIO2_2.to_bits() & 0x7f, 0);
        let half_pi = core::f64::consts::FRAC_PI_2;
        let rest_1 = half_pi - f64::from(PIO2_1);
        let rest_2 = rest_1 - f64::from(PIO2_2);
        assert!(rest_2.abs() < 1e-10, "P2 is the rest after P1 to P3's size");
        assert!((rest_2 / f64::from(PIO2_3) - 1.0).abs() < 1e-5, "P3 is the rest after P2");
    }

    #[test]
    fn sin_cos_vs_f64() {
        // Whole range used by gen.rs (|x| <= 90) plus margin to MAX_ARG; error in f32 ulps of the
        // result scale 1.
        let mut worst = 0.0f64;
        let mut i = -200_000;
        while i <= 200_000 {
            let x = (i as f32 * (MAX_ARG / 200_000.0)).clamp(-MAX_ARG, MAX_ARG);
            let (s, c) = sin_cos(x);
            let xd = f64::from(x);
            worst = worst.max((f64::from(s) - xd.sin()).abs()).max((f64::from(c) - xd.cos()).abs());
            i += 1;
        }
        std::println!("sin_cos worst abs error {worst:e}");
        assert!(worst < 3.0e-7, "{worst:e}");
        assert_eq!(sin(0.0), 0.0);
        assert_eq!(cos(0.0), 1.0);
    }

    #[test]
    fn bessel_vs_libm_f64() {
        let (mut wj, mut wy) = (0.0f64, 0.0f64);
        assert_eq!(bessel_j1(0.0), 0.0);
        for i in 1..=20_000 {
            let x = i as f32 * (20.0 / 20_000.0);
            let xd = f64::from(x);
            wj = wj.max((f64::from(bessel_j1(x)) - libm::j1(xd)).abs());
            if x >= 0.2 {
                wy = wy.max(
                    (f64::from(bessel_y1(x)) - libm::y1(xd)).abs() / libm::y1(xd).abs().max(1.0),
                );
            }
        }
        std::println!("J1 worst abs {wj:e}, Y1 worst (abs, rel above 1) {wy:e}");
        assert!(wj < 1.0e-6, "J1 {wj:e}");
        assert!(wy < 1.0e-6, "Y1 {wy:e}");
    }
}
