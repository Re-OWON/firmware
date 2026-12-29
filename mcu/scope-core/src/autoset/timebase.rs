//! The timebase of a pass: that of the period found, else the next one of the search.

use super::{Autoset, COUNTED_CODES, ChMeas, Counted};
use crate::channel::ChannelId;
use crate::timebase::Tb;

/// At least this many periods across the 12 screen divisions.
pub const MIN_PERIODS: u64 = 2;
/// No-edge search stops here (100 ms/div). This step and the one before are roll timebases
/// (`acq::ROLL_FROM_TB`): a search that finds no edge can end in roll (Auto sweep).
pub const TB_NO_EDGE_MAX: Tb = Tb::Ms100;
/// The fastest look of the search (2 us/div): full sample rate, record 32 us or longer.
pub const TB_FAST: Tb = Tb::Us2;
/// The look between `TB_FAST` and a search that goes on far slower (100 us/div): a period too long
/// for the record of `TB_FAST` has only a few samples there, and a low record then misses cycles.
pub const TB_MIDDLE: Tb = Tb::Us100;
/// From this timebase on (10 us/div) the record can be sampled at 25 MSa/s or less: a tone at a
/// multiple of the rate looks flat.
pub const TB_UNDERSAMPLED: Tb = Tb::Us10;
/// Timebase of the pass for a signal slower than the FPGA counter measures (100 ms/div): its record
/// holds a period of 0.7 Hz and takes 1.6 s, three of them per pass. A slower signal gets the
/// range of the levels all passes showed, which can be less than its height.
/// A slower timebase that a period leads to is not measured: such a pass takes 25 s or more.
pub const TB_SLOW: Tb = Tb::Ms100;
/// Timebase when no period is found (1 ms/div).
pub const TB_DEFAULT: Tb = Tb::Ms1;
/// Timebase when the search ends on a part of a slow signal (500 ms/div): `MIN_PERIODS` periods of
/// 0.33 Hz, and at most 8 of one too long for a record at `TB_NO_EDGE_MAX`. It is not measured
/// there: that pass takes 25 s.
pub(super) const TB_PART: Tb = Tb::Ms500;

impl Autoset {
    /// The timebase after a pass at `tb` that measured the source as `cm`; true = it is fitted or
    /// still searching: a changed one measures again. false = the search is over (`end_tb`).
    #[inline(always)]
    pub(super) fn next_tb(&mut self, tb: Tb, cm: &ChMeas) -> (Tb, bool) {
        // A period of a low record that no record of the search holds is one of missed cycles.
        let held = |p: &u64| cm.periodic() || fit_tb(*p) <= TB_NO_EDGE_MAX.slower(1);
        let low = i32::from(cm.level.p2p) < COUNTED_CODES;
        match cm.period_ps.filter(held) {
            Some(p) => {
                let own = fit_tb(p);
                // A low record misses cycles of its signal, the more the slower it is sampled: its
                // period counts at the timebase that shows it. If that shows none, it was noise.
                self.resume_tb = (own < tb && !cm.periodic()).then(|| search_after(tb));
                (own, true)
            }
            // Before a slower record: a low one can hide a fast signal, and an earlier one can have
            // shown a false period.
            None if !self.fast_look
                && low
                && (TB_UNDERSAMPLED..TB_NO_EDGE_MAX).contains(&tb) =>
            {
                self.fast_look = true;
                let slower = search_after(tb);
                self.resume_tb = Some(match tb {
                    _ if tb <= TB_DEFAULT => slower.min(TB_DEFAULT.slower(1)),
                    _ => slower,
                });
                (TB_FAST, true)
            }
            // A flat record is no evidence of DC below the search end (a 200 Hz square at 10 us/div
            // shows one level), so flat and edge-less records both search slower.
            None => {
                self.fast_look |= tb <= TB_FAST;
                let resume = self.resume_tb.filter(|resume| *resume > tb);
                if low && tb == TB_FAST && resume > Some(TB_MIDDLE) {
                    return (TB_MIDDLE, true);
                }
                self.resume_tb = None;
                match resume.unwrap_or(search_after(tb)) {
                    next if next <= TB_NO_EDGE_MAX => (next, true),
                    _ => (TB_DEFAULT, false),
                }
            }
        }
    }

    /// The timebase after the last pass allowed, which measured the source `ch` as `cm` and asked
    /// for one more at `next`. A search stands at a timebase that shows nothing (`end_tb`), a pass
    /// for the range alone at the one before the period was judged.
    pub(super) fn last_tb(&self, ch: ChannelId, cm: &ChMeas, next: Tb, end_tb: Tb) -> Tb {
        match cm.period_ps.filter(|_| self.counted[ch.index()] != Counted::Unproven) {
            Some(p) if cm.periodic() => fit_tb(p),
            Some(_) => next,
            None => end_tb,
        }
    }
}

/// Where AUTO ends when the last record `m` of the source, at `tb`, shows no period. A slow one as
/// tall as the counter needs is a part of a slow signal; noise and a constant level are lower.
pub(super) fn end_tb(tb: Tb, m: Option<ChMeas>) -> Tb {
    let tall = m.is_some_and(|cm| i32::from(cm.level.p2p) >= COUNTED_CODES);
    if tall && tb > TB_DEFAULT { TB_PART } else { TB_DEFAULT }
}

/// The timebase of the search after `tb`, beyond `TB_NO_EDGE_MAX` when it is over: 3 steps slower,
/// but `TB_NO_EDGE_MAX` at once from a record of 32 ms on (2 ms/div). One there has 40 samples or
/// more in the longest period that this record is too short for.
fn search_after(tb: Tb) -> Tb {
    match tb {
        _ if tb >= TB_NO_EDGE_MAX => tb.slower(1),
        _ if tb >= Tb::Ms2 => TB_NO_EDGE_MAX,
        _ => tb.slower(3),
    }
}

/// Fastest timebase whose 12 divisions hold at least MIN_PERIODS periods of `period_ps`.
pub fn fit_tb(period_ps: u64) -> Tb {
    Tb::ALL
        .into_iter()
        .find(|tb| u64::from(crate::window::DIVS) * tb.ns() * 1000 >= MIN_PERIODS * period_ps)
        .unwrap_or(Tb::SLOWEST)
}
