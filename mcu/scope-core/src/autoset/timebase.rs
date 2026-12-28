//! The timebase of a pass: that of the period found, else the next one of the search.

use super::{Autoset, ChMeas};
use crate::timebase::Tb;

/// At least this many periods across the 12 screen divisions.
pub const MIN_PERIODS: u64 = 2;
/// No-edge search stops here (100 ms/div). This step and the one before are roll timebases
/// (`acq::ROLL_FROM_TB`): a search that finds no edge can end in roll (Auto sweep).
pub const TB_NO_EDGE_MAX: Tb = Tb::Ms100;
/// The fastest look of the search (2 us/div): full sample rate, record 32 us or longer.
pub const TB_FAST: Tb = Tb::Us2;
/// From this timebase on (10 us/div) the record can be sampled at 25 MSa/s or less: a tone at a
/// multiple of the rate looks flat.
pub const TB_UNDERSAMPLED: Tb = Tb::Us10;
/// Timebase of the pass for a signal slower than the FPGA counter measures (100 ms/div): its record
/// holds a period of 0.7 Hz and takes 1.6 s, three of them per pass. A slower signal gets the
/// range of the levels all passes showed, which can be less than its height.
pub const TB_SLOW: Tb = Tb::Ms100;
/// Timebase when no period is found (1 ms/div).
pub const TB_DEFAULT: Tb = Tb::Ms1;

impl Autoset {
    /// The timebase after a pass at `tb` that measured the source as `cm`; true = it is fitted or
    /// still searching: a changed one measures again.
    #[inline(always)]
    pub(super) fn next_tb(&mut self, tb: Tb, cm: &ChMeas) -> (Tb, bool) {
        match cm.period_ps {
            Some(p) => {
                self.resume_tb = None; // a period ends the flat look's way back
                (fit_tb(p), true)
            }
            None if self.pass == 1
                && cm.level.flat()
                && (TB_UNDERSAMPLED..=TB_DEFAULT).contains(&tb) =>
            {
                self.resume_tb = Some(tb.slower(3));
                (TB_FAST, true)
            }
            // A flat record is no evidence of DC below the search end (a 200 Hz square at 10 us/div
            // shows one level), so flat and edge-less records both search slower.
            // Steps of 3, the last one clamped: TB_NO_EDGE_MAX is looked at from every start.
            None if tb < TB_NO_EDGE_MAX => {
                let resume = self.resume_tb.take().filter(|resume| *resume > tb);
                (resume.unwrap_or(tb.slower(3)).min(TB_NO_EDGE_MAX), true)
            }
            None => (TB_DEFAULT, false),
        }
    }
}

/// Fastest timebase whose 12 divisions hold at least MIN_PERIODS periods of `period_ps`.
pub fn fit_tb(period_ps: u64) -> Tb {
    Tb::ALL
        .into_iter()
        .find(|tb| u64::from(crate::window::DIVS) * tb.ns() * 1000 >= MIN_PERIODS * period_ps)
        .unwrap_or(Tb::SLOWEST)
}
