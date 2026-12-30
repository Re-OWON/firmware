//! The full-scale level of a channel: what a level in dBFS needs to read in dBV.
use crate::fe::VDIV_UV;

/// Full-scale sine (128 codes amplitude at 25 codes per div) in rms divs, in tenths of a dB: 20
/// log10(128 / 25 / sqrt 2) = 11.17 dB.
const FS_RMS_DIV_TENTHS: i32 = 112;
/// 20 log10(1..9) in tenths of a dB (the V/div mantissa is 1, 2 or 5).
const LOG20_TENTHS: [i32; 9] = [0, 60, 95, 120, 140, 156, 169, 181, 191];

/// dBV - dBFS in tenths of a dB of every range at probe 1X: 20 log10 of the full-scale sine's Vrms
/// at the BNC = 20 log10(3.620 divs x V/div) from `fe::VDIV_UV` (uV; 1 uV = -120 dB re 1 V), built
/// at compile time.
const OFFSET_1X_TENTHS: [i16; VDIV_UV.len()] = {
    let mut t = [0i16; VDIV_UV.len()];
    let mut i = 0;
    while i < t.len() {
        let (mut x, mut d, mut ten) = (VDIV_UV[i], FS_RMS_DIV_TENTHS - 1200, 1);
        let v = x;
        while x >= 10 {
            x /= 10;
            ten *= 10;
            d += 200;
        }
        // the table keeps the first digit only: a V/div such as 2.5 V would read as 2 V
        assert!(x * ten == v, "a V/div of VDIV_UV is one digit x 10^k");
        t[i] = (d + LOG20_TENTHS[x as usize - 1]) as i16;
        i += 1;
    }
    t
};

/// dBV - dBFS in tenths of a dB of a channel at `range` (fe::vdiv_uv index) with the probe factor
/// `probe` (`user::Probe::factor`, a power of ten): `OFFSET_1X_TENTHS` + 20 log10(factor). 1 Vpp
/// (-20.2 dBFS) at 1 V/div, probe 1X: 11.2 - 20.2 = -9.0 dBV.
pub fn level_offset_tenths(range: u8, probe: u16) -> i32 {
    i32::from(OFFSET_1X_TENTHS[usize::from(range).min(OFFSET_1X_TENTHS.len() - 1)])
        + 200 * (i32::from(probe >= 10) + i32::from(probe >= 100) + i32::from(probe >= 1000))
}

/// The level of the top grid line at the default reference in the dBV Unit, in tenths of a dBV:
/// the full-scale level `highest` (`level_offset_tenths`; of two spectra the higher one) up to the
/// next 10 dBV, so that the grid lines, 10 dB apart, are round and no level leaves the plot at the
/// top.
pub const fn dbv_top_tenths(highest: i32) -> i32 {
    highest + (-highest).rem_euclid(100)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1 V/div 1X = 11.2 dB, 500 mV/div = 5.2 dB, 10 mV/div = -28.8 dB (20 log10(3.620 x V/div)).
    #[test]
    fn level_offset_follows_vdiv_and_probe() {
        assert_eq!(level_offset_tenths(10, 1), 112);
        assert_eq!(level_offset_tenths(9, 1), 112 - 60);
        assert_eq!(level_offset_tenths(4, 1), 112 - 400);
        assert_eq!(level_offset_tenths(10, 10), 312);
        assert_eq!(level_offset_tenths(12, 1), 252);
        assert_eq!(level_offset_tenths(13, 1), 312);
    }
}
