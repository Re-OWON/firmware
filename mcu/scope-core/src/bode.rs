//! Frequency response ("Bode"): the generator steps over log-spaced frequencies; at each the measure read 0
//! of CH1 and CH2 bins the tone (tone.rs) and the gain CH2 / CH1 goes into the Trend lane at a fixed range (no
//! autoscale). Ratio only: the plot is CH2 against CH1, whatever the generator's own level; a point above the
//! generator shape's limit (`gen::Shape::max_uhz`) ends the sweep. Menu: Measure > Bode (Start, Stop, Points, Go); the app runs it (app::bode), this module is
//! the plan.
//!
//! A point counts after SETTLE fresh measure updates whose two bins are at the point's tone (`tone::Bin::step` = the
//! point's phase step at the record's rate: a record of the previous tone, or one bined with the previous tone, does
//! not count); after GIVE_UP fresh updates without that it is a gap (too few periods in the record, above 0.4 x the
//! sample rate, a channel off or flat), drawn at the bottom edge of the plot.
//! The ring holds the gains as measured; the plot (hold::Hold::draw_trend) shows those outside PLOT_MDB at its edge,
//! BODE.CSV (files::bode_csv) writes them all.

use crate::gen_settings::{FreqDependent, GenSettings};

/// The Start options (Hz; the menu's Start item).
pub const START_HZ: [u32; 5] = [10, 100, 1_000, 10_000, 100_000];
/// The Stop options (Hz; the last = the generator's sine limit).
pub const STOP_HZ: [u32; 6] = [1_000, 10_000, 100_000, 1_000_000, 10_000_000, MAX_HZ];
/// The Points options: each divides the 300 trace columns (one point = 300 / n columns).
pub const POINTS: [u16; 4] = [50, 100, 150, 300];
/// A menu item of the sweep; its number indexes `OPTION_COUNTS` and `user::UserSettings::bode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BodeItem {
    Start = 0,
    Stop = 1,
    Points = 2,
}
/// Option counts of the items Start, Stop, Points (user::UserSettings::set_bode clamps to them).
pub const OPTION_COUNTS: [u8; 3] = [START_HZ.len() as u8, STOP_HZ.len() as u8, POINTS.len() as u8];
/// Highest sweep frequency.
pub const MAX_HZ: u32 = 25_000_000;
/// The plot's fixed range (milli-dB): +20 dB at the top, -60 dB at the bottom = 10 dB per division.
pub const PLOT_MDB: (i32, i32) = (-60_000, 20_000);
/// The value of a point without a gain (`Point::value`): far below any gain, so the plot draws it at its bottom.
pub const GAP: i32 = i32::MIN;
/// The Trend ring's kind tag of the sweep's points (hold::Hold::trend_push; not a measure kind index).
pub const TREND_KIND: u8 = 0xB0;
/// Fresh updates at the point's tone before one counts (the first may hold a record begun before the step).
pub const SETTLE: u8 = 2;
/// Fresh updates after a point's step without a counted value: the point is a gap.
pub const GIVE_UP: u8 = 12;
/// Trace columns of the plot.
const COLS: u16 = {
    assert!(crate::window::COLS <= u16::MAX as u32);
    crate::window::COLS as u16
};

/// Start and Stop (Hz) of the menu's option indices; None = Stop not above Start: no sweep.
pub fn range(start: u8, stop: u8) -> Option<(u32, u32)> {
    let start_hz = START_HZ[usize::from(start).min(START_HZ.len() - 1)];
    let stop_hz = STOP_HZ[usize::from(stop).min(STOP_HZ.len() - 1)];
    (stop_hz > start_hz).then_some((start_hz, stop_hz))
}

/// Frequency of point `i` of `n` (uHz): start x (stop / start)^(i / (n - 1)), as start x exp(t ln(stop / start)): the
/// exp / log pair is shared with the GEN arb math, so the sweep pulls no powf (and with it no software sqrt) into the image.
// Use: once per sweep point.
#[inline(never)]
pub fn freq_uhz(start_hz: u32, stop_hz: u32, n: u16, i: u16) -> u64 {
    if n < 2 || i == 0 {
        return u64::from(start_hz) * 1_000_000;
    }
    if i + 1 >= n {
        return u64::from(stop_hz) * 1_000_000;
    }
    let ratio = stop_hz as f32 / start_hz as f32;
    // f32 (no double arithmetic in the image): whole Hz and the fraction in uHz
    let hz = start_hz as f32 * libm::expf(f32::from(i) / f32::from(n - 1) * libm::logf(ratio));
    let whole = hz as u32;
    u64::from(whole) * 1_000_000 + u64::from(((hz - whole as f32) * 1e6) as u32)
}

/// The tone's Q32 phase step at `rate_milli_sps` (tone::Cfg::of's step).
pub fn step_of(f_uhz: u64, rate_milli_sps: u64) -> u32 {
    u32::try_from(crate::tone::step_q32(f_uhz, rate_milli_sps.saturating_mul(1000)))
        .unwrap_or(u32::MAX)
}

/// One plotted point: `value` = the measured gain in milli-dB, not clamped to PLOT_MDB, or GAP; repeated over `cols` columns;
/// `first` = the plot restarts with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Point {
    pub value: i32,
    pub cols: u16,
    pub first: bool,
}

/// What the app does after a fresh update.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Nothing: the point is not in yet.
    Wait,
    /// Plot `point`, then set the generator to `next` uHz (None = the sweep ended: the generator back to the
    /// frequency it had at Go, `Sweep::restore_uhz`).
    Point { point: Point, next: Option<u64> },
}

/// The sweep state (in the app's state; 24 B).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sweep {
    start_hz: u32,
    stop_hz: u32,
    /// The generator values a frequency step clamps, as at Go: what the end, Stop and an error give
    /// back (`give_back`).
    before: FreqDependent,
    /// The same as the sweep left them with its last write (`wrote`): another frequency is the
    /// user's (`moved`), another value is a change the user made during the sweep (`give_back`
    /// keeps it).
    written: FreqDependent,
    n: u16,
    i: u16,
    /// Fresh updates since the point's step (all) / with both bins at the point's tone.
    seen: u8,
    matched: u8,
    active: bool,
    /// The plot owns the Trend lane (from Go until Trend goes off or the next Go).
    plot: bool,
}

impl Default for Sweep {
    fn default() -> Self {
        Sweep::new()
    }
}

impl Sweep {
    pub const fn new() -> Sweep {
        Sweep {
            start_hz: 0,
            stop_hz: 0,
            before: FreqDependent::new(),
            written: FreqDependent::new(),
            n: 0,
            i: 0,
            seen: 0,
            matched: 0,
            active: false,
            plot: false,
        }
    }

    /// Go over `range` (Start, Stop in Hz: `range`) with the menu's Points option and the generator
    /// now (`&GenSettings`; a frequency alone in uHz leaves the rest of it out): the first point's
    /// frequency (uHz).
    pub fn start(
        &mut self,
        (start_hz, stop_hz): (u32, u32),
        points: u8,
        gen: impl Into<FreqDependent>,
    ) -> u64 {
        let gen = gen.into();
        let n = POINTS[usize::from(points).min(POINTS.len() - 1)];
        *self = Sweep {
            start_hz,
            stop_hz,
            before: gen,
            written: gen,
            n,
            i: 0,
            seen: 0,
            matched: 0,
            active: true,
            plot: true,
        };
        self.point_uhz()
    }

    /// The sweep runs.
    pub fn active(&self) -> bool {
        self.active
    }

    /// The plot owns the Trend lane (running or finished, until `release`).
    pub fn plot(&self) -> bool {
        self.plot
    }

    /// Trend off (or a new owner of lane 1): the plot gives the lane back.
    pub fn release(&mut self) {
        self.plot = false;
    }

    /// Ends a running sweep early (Stop): false = it was not running.
    pub fn stop(&mut self) -> bool {
        core::mem::replace(&mut self.active, false)
    }

    /// The generator `gen` as the sweep's write left it (the settings keep it, a refused write
    /// too).
    pub fn wrote(&mut self, gen: &GenSettings) {
        self.written = gen.freq_dependent();
    }

    /// A running sweep whose generator frequency `f_uhz` is not the one it wrote (the user's).
    pub fn moved(&self, f_uhz: u64) -> bool {
        self.active && f_uhz != self.written.f_uhz
    }

    /// The generator frequency at Go.
    pub fn restore_uhz(&self) -> u64 {
        self.before.f_uhz
    }

    /// The generator values from before Go while the sweep runs (None = no sweep): a settings record holds
    /// these, not the sweep's points.
    pub fn gen_before(&self) -> Option<&FreqDependent> {
        self.active.then_some(&self.before)
    }

    /// Before a step: a value the user changed since the last write is the one to give back at the
    /// end.
    pub fn adopt_user_changes(&mut self, gen: &GenSettings) {
        self.before.adopt_changes(&self.written, &gen.freq_dependent());
    }

    /// The end of the sweep: `gen` (the settings, output state as it is) gets back what the sweep's
    /// frequency steps clamped (Rise, Fall, levels, burst count and period) and the frequency. A
    /// value the user changed during the sweep stays, the frequency too; what is given back is
    /// clamped to the frequency that results.
    pub fn give_back(&self, gen: &mut GenSettings) {
        gen.give_back_freq_dependent(&self.before, &self.written);
    }

    /// The current point's frequency (uHz).
    pub fn point_uhz(&self) -> u64 {
        self.freq_uhz_at(self.i)
    }

    /// Points a finished or stopped sweep put in the plot (0 = none yet / running / plot released): the rows of the
    /// Bode export (files::bode_csv).
    pub fn done_points(&self) -> u16 {
        if self.plot && !self.active { self.i } else { 0 }
    }

    /// Trend ring columns one point of this sweep takes (the export reads point k at ring word k x this).
    pub fn cols(&self) -> u16 {
        COLS / self.n.max(1)
    }

    /// Frequency of point `i` of this sweep (uHz).
    pub fn freq_uhz_at(&self, i: u16) -> u64 {
        freq_uhz(self.start_hz, self.stop_hz, self.n, i)
    }

    /// (point index, points) for a progress readout.
    pub fn progress(&self) -> (u16, u16) {
        (self.i, self.n)
    }

    /// A fresh measure update: `steps` = the tone step of CH1's and CH2's bins (None = no bin), `rate_milli_sps` of
    /// the record, `gain_mdb` = the gain of this update (tone::gain_mdb; None = no ratio).
    pub fn measured(
        &mut self,
        steps: [Option<u32>; 2],
        rate_milli_sps: u64,
        gain_mdb: Option<i32>,
    ) -> Step {
        if !self.active {
            return Step::Wait;
        }
        let want = step_of(self.point_uhz(), rate_milli_sps);
        let at_tone = steps.iter().all(|s| *s == Some(want));
        self.seen = self.seen.saturating_add(1);
        if at_tone {
            self.matched += 1;
        }
        let value = match gain_mdb.filter(|_| at_tone && self.matched >= SETTLE) {
            Some(gain) => gain,
            None if self.seen >= GIVE_UP => GAP,
            None => return Step::Wait,
        };
        let point = Point { value, cols: self.cols(), first: self.i == 0 };
        self.i += 1;
        self.seen = 0;
        self.matched = 0;
        let next = if self.i < self.n {
            Some(self.point_uhz())
        } else {
            self.active = false;
            None
        };
        Step::Point { point, next }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;

    /// Every sweep point (all Start x Stop x Points options) is within 2 ppm of the `powf` form (the f32 pow of the
    /// ratio, then the same whole Hz / uHz split); the end points are exact.
    #[test]
    fn exp_log_form_matches_powf() {
        let pow_form = |start: u32, stop: u32, n: u16, i: u16| -> f64 {
            let hz = start as f32
                * libm::powf(stop as f32 / start as f32, f32::from(i) / f32::from(n - 1));
            let whole = hz as u32;
            f64::from(whole) * 1e6 + f64::from(((hz - whole as f32) * 1e6) as u32)
        };
        let (mut worst, mut points) = (0.0f64, 0u32);
        for start in START_HZ {
            for stop in STOP_HZ.into_iter().filter(|&f| f > start) {
                for n in POINTS {
                    assert_eq!(freq_uhz(start, stop, n, 0), u64::from(start) * 1_000_000);
                    assert_eq!(freq_uhz(start, stop, n, n - 1), u64::from(stop) * 1_000_000);
                    for i in 1..n - 1 {
                        let (got, want) =
                            (freq_uhz(start, stop, n, i) as f64, pow_form(start, stop, n, i));
                        let ppm = (got - want).abs() / want * 1e6;
                        worst = worst.max(ppm);
                        points += 1;
                        assert!(
                            ppm <= 2.0,
                            "{start}..{stop} n {n} i {i}: {got} vs {want} = {ppm} ppm"
                        );
                    }
                }
            }
        }
        std::println!("{points} sweep points, worst {worst:.3} ppm");
    }

    #[test]
    fn log_points_and_columns() {
        assert_eq!(freq_uhz(100, 100_000, 4, 0), 100_000_000);
        let f1 = freq_uhz(100, 100_000, 4, 1);
        assert!((f1 as i64 - 1_000_000_000).abs() < 1_000_000, "{f1}");
        assert_eq!(freq_uhz(100, 100_000, 4, 3), 100_000_000_000);
        assert!(
            POINTS.iter().all(|&n| COLS.is_multiple_of(n)),
            "every Points option divides the columns"
        );
        assert!(STOP_HZ.iter().all(|&f| f <= MAX_HZ));
    }

    /// The points come in order once SETTLE updates at the point's tone arrived; a stale tone never counts; a point
    /// without a value is a gap after GIVE_UP; the last point ends the sweep.
    #[test]
    fn sweep_steps() {
        let rate = 1_000_000_000; // 1 MSa/s
        let mut s = Sweep::new();
        assert_eq!(range(2, 0), None, "Stop 1 kHz <= Start 1 kHz");
        let f0 = s.start(range(1, 1).unwrap(), 3, 7_000_000); // 100 Hz .. 10 kHz, 300 points
        assert_eq!(f0, 100_000_000);
        let st = |f| Some(step_of(f, rate));
        // the previous tone's bins: no count
        assert_eq!(s.measured([st(7_000_000), st(7_000_000)], rate, Some(-3000)), Step::Wait);
        assert_eq!(
            s.measured([st(f0), st(f0)], rate, Some(-3000)),
            Step::Wait,
            "first at the tone: settles"
        );
        let Step::Point { point, next } = s.measured([st(f0), st(f0)], rate, Some(-3000)) else {
            panic!()
        };
        assert_eq!(point, Point { value: -3000, cols: 1, first: true });
        let f1 = next.unwrap();
        assert!(f1 > f0);
        // a gap: GIVE_UP updates without bins
        for _ in 0..GIVE_UP - 1 {
            assert_eq!(s.measured([None, None], rate, None), Step::Wait);
        }
        let Step::Point { point, .. } = s.measured([None, None], rate, None) else { panic!() };
        assert_eq!((point.value, point.first), (GAP, false));
        // a gain above the plot stays as measured, run to the end
        let mut last = None;
        while s.active() {
            let f = s.point_uhz();
            if let Step::Point { point, next } = s.measured([st(f), st(f)], rate, Some(99_000)) {
                assert_eq!(point.value, 99_000);
                last = Some(next);
            }
        }
        assert_eq!(last, Some(None), "the last point ends the sweep");
        assert_eq!(s.progress(), (300, 300));
        assert!(s.plot(), "the plot stays");
        assert_eq!(s.restore_uhz(), 7_000_000);
        assert!(!s.stop(), "not running");
    }
}
