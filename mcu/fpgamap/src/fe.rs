//! The bus sequences of `scope_core::fe` (the model and the pure parts are there; re-exported here).
pub use scope_core::fe::*;

use crate::{Bus, regs};

/// The DMM auxiliary row: [0] DMM power, [1] pattern line.
/// Written only on the image of this register map: the write gate of the bus (`image::Gated`).
pub fn write_dmm_aux<B: Bus>(bus: &mut B, power: bool, aux1: bool) {
    bus.set(regs::DMM_AUX, regs::dmm_aux::pack(u16::from(power), u16::from(aux1)));
}

/// The front-end rows of the register bus.
pub trait WriteFe {
    /// Write all front-end rows (interface v3).
    fn write<B: Bus>(&self, bus: &mut B, bw_limit: [bool; 2]);
}

impl WriteFe for Fe {
    #[expect(
        clippy::needless_range_loop,
        reason = "the index is also a value here (sample number, address, step), so an iterator over the slice would hide the pairing the loop states"
    )]
    fn write<B: Bus>(&self, bus: &mut B, bw_limit: [bool; 2]) {
        // each row group of both channels in turn (CH1 / lane A first): the order of the bus words is the tests' order
        for c in 0..2 {
            bus.set(regs::FE_CH[c], self.front_end_word(c, bw_limit[c]).word());
        }
        for c in 0..2 {
            bus.set(regs::OFFSET_CH[c], self.offset[c]);
        }
        for c in 0..2 {
            bus.set(regs::GAIN[c], self.gain[c] & 0xFFF);
        }
        for c in 0..2 {
            bus.set(regs::ADC_OFS[c], self.adc_ofs[c] & 0xFF);
        }
        // thresholds on the pad code + the clamp values, from the same Fe words (v3_clamp_rows, k5_tests).
        let k5 = self.v3_clamp_rows();
        for c in 0..2 {
            bus.set(regs::OVER_THR[c], k5.over_thr[c]);
        }
        for c in 0..2 {
            bus.set(regs::UNDER_THR[c], k5.under_thr[c]);
        }
        for c in 0..2 {
            bus.set(regs::CLAMP_VALS[c], k5.clamp_vals[c]);
        }
        for c in 0..2 {
            bus.set(regs::GND_POS[c], self.gnd_pos[c] & 0xFF);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fpga_model::RegFile;

    use crate::test_record::TABLE;

    #[test]
    fn clean_writes_take_the_slices() {
        let cal = Cal::parse(TABLE).unwrap();
        let ch = [
            Channel { on: true, coupling: Coupling::Gnd, range: 9, pos: -10, invert: false },
            Channel { on: false, coupling: Coupling::Dc, range: 4, pos: 0, invert: false },
        ];
        let fe = front_end(&cal, &ch);
        let mut bus = RegFile::default();
        fe.write(&mut bus, [false, true]);
        assert_eq!(bus.writes().len(), 16);
        // ch1 only: both groups GND code 2, ch1 atten 1 + gain code 3, ch2 own range 4 bits.
        assert_eq!(bus.writes()[0], (regs::addr::FE_CH1, 2 | 1 << 2 | 3 << 4));
        assert_eq!(bus.writes()[1], (regs::addr::FE_CH2, 2 | 1 << 3 | 3 << 4));
        assert_eq!(bus.writes()[14], (regs::addr::GND_POS_A, (-10i32 as u16) & 0xFF));
        assert_eq!(bus.writes()[10], (regs::addr::UNDER_THR_A, fe.v3_clamp_rows().under_thr[0]));
        assert_eq!(bus.writes()[12], (regs::addr::CLAMP_VALS_A, fe.v3_clamp_rows().clamp_vals[0]));
    }

    #[test]
    fn scan_offsets_are_the_written_offsets_at_scan_range() {
        // centring trims from the DAC row start() writes; span at SCAN_RANGE
        let cal = Cal::parse(TABLE).unwrap();
        let mut user = crate::start::Setup::default();
        user.ch[0].range = 5;
        user.ch[1].pos = 40;
        let scan = crate::phase::scan_setup(&user);
        let ofs = crate::phase::scan_offsets(&cal, &scan);
        let r = crate::phase::SCAN_RANGE as usize;
        for c in 0..2 {
            let (lo, hi) = (i32::from(cal.dac_lo[c][r]), i32::from(cal.dac_hi[c][r]));
            assert_eq!(ofs.span[c], hi - lo);
            assert_eq!(ofs.dac[c], front_end(&cal, &scan.ch).offset[c]);
            assert_eq!(i32::from(ofs.dac[c]), lo + (hi - lo) / 2);
            assert_eq!(ofs.trimmed(c, 0), ofs.dac[c]);
            assert_eq!(
                i32::from(ofs.trimmed(c, 2 * POS_SPAN * 1000)),
                i32::from(ofs.dac[c]) + hi - lo
            );
        }
    }
}
