//! The built-in arbitrary shapes of the generator (`Arb`): menu order, names and formulas.
use super::FULL;
use crate::wave_math;

/// ln(`FULL`) and ln(20) in f32, the values `libm::logf` gives (test `ln_constants_match_libm`):
/// the curves take them per sample.
const LN_FULL: f32 = 9.7039995;
const LN_20: f32 = 2.9957323;

/// Built-in arbitrary shapes in menu order: formulas in f32, fitted to tables recorded on the
/// device (host test `arb_formulas_match_recorded_tables`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arb {
    /// sin(90 x) growing as e^(4 (x - 1)) around mid-scale.
    AmpAlt,
    /// AmpAlt mirrored in time (decaying).
    AttAlt,
    /// 8 levels down, 1/8 period each.
    StairDn,
    /// 8 levels up then down, 1/16 period each.
    StairUd,
    /// 8 levels up, 1/8 period each.
    StairUp,
    /// Bessel J1(16.384 x).
    BesselJ,
    /// Bessel Y1(0.234 + 16.384 x) (the pole at 0 sets the low end).
    BesselY,
    /// sin(pi u) / (pi u), u = 40 (x - 1/2).
    Sinc,
    /// (16383^(1 - x) - 1) / 16382.
    ExpFall,
    /// (16383^x - 1) / 16382.
    ExpRise,
    /// e^(-12.5 (x - 1/2)^2).
    Gauss,
    /// Haversine (1 - cos 2 pi x) / 2.
    HSine,
    /// ln(1 + 19 x) / ln 20.
    Log,
    /// 1 / (1 + ((x - 1/2) / 0.02)^2).
    Lorentz,
    /// The same curve as `Log`.
    Ln,
    /// (2 x - 1)^2.
    X2,
}

impl Arb {
    pub const ALL: [Arb; 16] = [
        Arb::AmpAlt,
        Arb::AttAlt,
        Arb::StairDn,
        Arb::StairUd,
        Arb::StairUp,
        Arb::BesselJ,
        Arb::BesselY,
        Arb::Sinc,
        Arb::ExpFall,
        Arb::ExpRise,
        Arb::Gauss,
        Arb::HSine,
        Arb::Log,
        Arb::Lorentz,
        Arb::Ln,
        Arb::X2,
    ];

    /// Position in `ALL` (the declaration order).
    pub fn index(self) -> u8 {
        self as u8
    }

    /// Menu label.
    pub fn name(self) -> &'static str {
        match self {
            Arb::AmpAlt => "AmpALT",
            Arb::AttAlt => "AttALT",
            Arb::StairDn => "StairDn",
            Arb::StairUd => "StairUD",
            Arb::StairUp => "StairUp",
            Arb::BesselJ => "Besselj",
            Arb::BesselY => "Bessely",
            Arb::Sinc => "Sinc",
            Arb::ExpFall => "ExpFall",
            Arb::ExpRise => "ExpRise",
            Arb::Gauss => "Gauss",
            Arb::HSine => "HSine",
            Arb::Log => "Log",
            Arb::Lorentz => "Lorentz",
            Arb::Ln => "ln",
            Arb::X2 => "ARB_X2",
        }
    }

    /// Level 0..1 at x = phase share 0..1.
    pub fn level(self, x: f32) -> f32 {
        use core::f32::consts::PI;
        const BESSEL_SPAN: f32 = 16.384; // 500 samples per unit
        const J1_MIN: f32 = -0.346_126_2; // J1(5.3314)
        const J1_MAX: f32 = 0.581_87; // J1(1.8412)
        const Y1_X0: f32 = 0.234;
        // Y1(Y1_X0), hoisted out of the per-sample path (test y1_lo_matches)
        const Y1_LO: f32 = -2.873_225_5;
        const Y1_MAX: f32 = 0.416_73; // Y1(3.6830)
        const SINC_MIN: f32 = -0.217_23; // sinc at u = 1.4303
        let stair = |k: u32| k as f32 / 7.0;
        match self {
            Arb::AmpAlt => (1.0 + wave_math::sin(90.0 * x) * libm::expf(4.0 * (x - 1.0))) / 2.0,
            Arb::AttAlt => Arb::AmpAlt.level(1.0 - x),
            Arb::StairUp => stair(((x * 8.0) as u32).min(7)),
            Arb::StairDn => stair(7 - ((x * 8.0) as u32).min(7)),
            Arb::StairUd => {
                let k = ((x * 16.0) as u32).min(15);
                stair(if k < 8 { k } else { 15 - k })
            }
            Arb::BesselJ => (wave_math::bessel_j1(BESSEL_SPAN * x) - J1_MIN) / (J1_MAX - J1_MIN),
            Arb::BesselY => {
                (wave_math::bessel_y1(Y1_X0 + BESSEL_SPAN * x) - Y1_LO) / (Y1_MAX - Y1_LO)
            }
            Arb::Sinc => {
                let u = PI * 40.0 * (x - 0.5);
                let v = if u.abs() < 1e-6 { 1.0 } else { wave_math::sin(u) / u };
                (v - SINC_MIN) / (1.0 - SINC_MIN)
            }
            Arb::ExpFall => Arb::ExpRise.level(1.0 - x),
            Arb::ExpRise => (libm::expf(x * LN_FULL) - 1.0) / f32::from(FULL - 1),
            Arb::Gauss => libm::expf(-12.5 * (x - 0.5) * (x - 0.5)),
            Arb::HSine => (1.0 - wave_math::cos(2.0 * PI * x)) / 2.0,
            // The menu lists the curve twice (Log and ln): both play log(1 + 19 x) / log(20).
            Arb::Log | Arb::Ln => libm::logf(1.0 + 19.0 * x) / LN_20,
            Arb::Lorentz => {
                let u = (x - 0.5) / 0.02;
                1.0 / (1.0 + u * u)
            }
            Arb::X2 => (2.0 * x - 1.0) * (2.0 * x - 1.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The log curves take ln(FULL) and ln(20) as constants: they equal what `libm::logf` gives.
    #[test]
    fn ln_constants_match_libm() {
        assert_eq!(LN_FULL.to_bits(), libm::logf(f32::from(FULL)).to_bits());
        assert_eq!(LN_20.to_bits(), libm::logf(20.0).to_bits());
    }
}
