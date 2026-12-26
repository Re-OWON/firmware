//! Host-test table shared by the window, span and CSV tests of a cut ZIP record: K32 DUAL, K32 PEAK
//! and K64 SINGLE at every timebase whose window is ZIP (`Window::of`, centred and at both h_pos
//! ends) x take_short 0 / 1 (odd) / half the post part / half + 1 / saturated x take_len full /
//! half / odd / 1000 / 1 / 0.
extern crate std;
use super::*;
use crate::acq::{AcqMode, Depth};
use crate::timebase::Tb;

pub struct Case {
    pub acq: Acq,
    pub win: Window,
    pub take_len: u16,
    pub take_short: u16,
    /// the written record samples [lo, hi) (`written_until`)
    pub written: (i64, i64),
}

impl Case {
    /// The record samples [b0, b1) of the (max, min) pair that window point `j` belongs to
    /// (b1 - b0 = the zip ratio): both points of a pair read the same bin, so one unwritten sample
    /// makes both stale.
    pub fn pair_bin(&self, j: usize) -> (i64, i64) {
        let Mode::Zip(z) = self.win.mode else { panic!("{:?}: not a ZIP window", self.win) };
        let b0 = i64::from(self.win.first()) + (j / 2) as i64 * i64::from(z);
        (b0, b0 + i64::from(z))
    }

    /// Window point `j` reads a bin that lies fully inside the written samples.
    pub fn point_written(&self, j: usize) -> bool {
        let (b0, b1) = self.pair_bin(j);
        b0 >= self.written.0 && b1 <= self.written.1
    }
}

pub fn all() -> std::vec::Vec<Case> {
    let mut cases = std::vec::Vec::new();
    for tb in Tb::ALL {
        let k32 = Acq {
            tb,
            depth: Depth::K32,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        let k32p = Acq {
            tb,
            depth: Depth::K32,
            ch_on: [true, true],
            mode: AcqMode::Peak,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        let k64 = Acq {
            tb,
            depth: Depth::K64,
            ch_on: [true, false],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        for acq in [k32, k32p, k64] {
            let d = acq.derive();
            if !d.deep()
                || (acq.mode.is_peak() && !d.peak_active())
                || !matches!(Window::of(&acq).mode, Mode::Zip(_))
            {
                continue;
            }
            let dom = i64::from(d.sample_dom());
            let cap = (i64::from(acq.depth.samples()) / dom) as u16;
            let post = ((i64::from(acq.depth.samples()) - i64::from(d.trig_sample)) / dom) as u16;
            let (lo_ps, hi_ps) = Window::h_range_ps(&acq);
            for win in [Window::of(&acq), Window::at(&acq, lo_ps), Window::at(&acq, hi_ps)] {
                for take_short in [0u16, 1, post / 2, post / 2 + 1, 0xFFFF] {
                    for take_len in [cap, cap / 2, cap / 2 + 1, 1000, 1, 0] {
                        let (lo, hi) = written_until(&acq, take_len, take_short);
                        let written = (i64::from(lo), i64::from(hi));
                        cases.push(Case { acq, win, take_len, take_short, written });
                    }
                }
            }
        }
    }
    cases
}
