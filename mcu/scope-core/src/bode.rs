//! Frequency response ("Bode"): the generator steps over log-spaced frequencies; at each the
//! measure read 0 of CH1 and CH2 bins the tone (`tone`) and the gain CH2 / CH1 goes into the Trend
//! lane at a fixed range (no autoscale). Ratio only: the plot is CH2 against CH1, whatever the
//! generator's own level; a point above the generator shape's limit (`gen::Shape::max_uhz`) ends
//! the sweep. Menu: Measure > Bode (Start, Stop, Points, Go); the app runs it (`app::bode`), this
//! module is the plan. Which points count and which are gaps: `mcu/scope-core/README.md`, section
//! "bode".

use crate::acq::{AcqMode, Depth, ROLL_FROM_TB, Sweep as TriggerSweep};
use crate::gen_settings::{FreqDependent, GenSettings};
use crate::setup::{SegLp, Setup};
use crate::timebase::Tb;
use crate::tone::Gain;
use core::ops::RangeInclusive;

/// The Start options (Hz; the menu's Start item).
pub const START_HZ: [u32; 5] = [10, 100, 1_000, 10_000, 100_000];
/// The Stop options (Hz; the last = `MAX_HZ`).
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
/// The plot's fixed range (milli-dB) on the Trend rows -90..=90: 10 dB per division of 25 rows,
/// 0 dB on the grid line two divisions above the middle.
pub const PLOT_MDB: (i32, i32) = (-56_000, 16_000);
/// Largest gain of either sign that a word of the Trend ring holds (milli-dB; `ring_word`).
pub const MAX_GAIN_MDB: i32 = i32::MAX >> 1;
/// The ring's word of a point without a reading (`ring_word`; no gain gives it).
const GAP: i32 = i32::MIN;
/// The Trend ring's kind tag of the sweep's points (hold::Hold::trend_push; not a measure kind
/// index).
pub const TREND_KIND: u8 = 0xB0;
/// Fresh updates at the point's tone before one counts (the first may hold a record begun before
/// the step).
pub const SETTLE: u8 = 2;
/// Fresh updates after a point's step without a counted value: the point is a gap.
pub const GIVE_UP: u8 = 12;
/// Record length of the sweep's own acquisition.
const DEPTH: Depth = Depth::K4;
/// Whole periods of the tone in the sweep's record with which a time base is kept (`time_base`).
const KEEP_PERIODS: RangeInclusive<u64> = 8..=80;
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

/// Frequency of point `i` of `n` (uHz): start x (stop / start)^(i / (n - 1)), as start x exp(t
/// ln(stop / start)): the exp / log pair is shared with the GEN arb math, so the sweep pulls no
/// powf (and with it no software sqrt) into the image.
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
    // f32 (no double arithmetic in the image): above 16.7 MHz it holds even Hz only, fine for a
    // plot over log-spaced points
    let hz = start_hz as f32 * libm::expf(f32::from(i) / f32::from(n - 1) * libm::logf(ratio));
    let whole = hz as u32;
    u64::from(whole) * 1_000_000 + u64::from(((hz - whole as f32) * 1e6) as u32)
}

/// The tone's Q32 phase step at `rate_milli_sps` (tone::Cfg::of's step).
pub fn step_of(f_uhz: u64, rate_milli_sps: u64) -> u32 {
    u32::try_from(crate::tone::step_q32(f_uhz, rate_milli_sps.saturating_mul(1000)))
        .unwrap_or(u32::MAX)
}

/// The user's Setup changed to the sweep's own acquisition at `tb`: both channels on, `DEPTH`,
/// Sample (a record of min / max pairs has no tone bin), trigger Auto (a record comes without an
/// event), no segments, no XY, Low-pass off (it takes the highest tones below what counts as a
/// tone), horizontal position 0. The vertical settings are the user's.
pub fn setup(user: &Setup, tb: Tb) -> Setup {
    let mut s = Setup {
        tb,
        depth: DEPTH,
        mode: AcqMode::Sample,
        sweep: TriggerSweep::Auto,
        xy: false,
        seg_lp: SegLp::OFF,
        h_pos_ps: 0,
        ..*user
    };
    s.ch.iter_mut().for_each(|c| c.on = true);
    s
}

/// The sample rate of the sweep's record at `tb` (mSa/s).
fn rate_milli_sps(tb: Tb) -> u64 {
    setup(&Setup::default(), tb).acq().derive().rate_milli_sps()
}

/// Whole periods of a tone of `f_uhz` in the sweep's record at `tb`.
#[inline(never)] // at most once per time base and sweep point: one copy
fn whole_periods(f_uhz: u64, tb: Tb) -> u64 {
    let rate_uhz = rate_milli_sps(tb).saturating_mul(1000).max(1);
    crate::tone::whole_periods(f_uhz, rate_uhz, DEPTH.samples()).unwrap_or(u64::MAX)
}

/// The time base for a point at `f_uhz` while the acquisition runs at `now`: `now` as long as the
/// record holds `KEEP_PERIODS`, else the shortest one with at least as many as their start. The
/// ends: never a roll, so the slowest triggered time base has fewer periods at the lowest
/// frequencies; and none faster than the slowest one of the highest sample rate (the record gets no
/// shorter there), so that one has more at the highest.
// Use: once per sweep point.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // once per point of the sweep
pub fn time_base(f_uhz: u64, now: Tb) -> Tb {
    if now < ROLL_FROM_TB && KEEP_PERIODS.contains(&whole_periods(f_uhz, now)) {
        return now;
    }
    let highest = rate_milli_sps(Tb::FASTEST);
    let slowest = ROLL_FROM_TB.faster();
    Tb::ALL
        .into_iter()
        .take(slowest.index())
        .filter(|tb| rate_milli_sps(tb.slower(1)) < highest)
        .find(|&tb| whole_periods(f_uhz, tb) >= *KEEP_PERIODS.start())
        .unwrap_or(slowest)
}

/// The Trend ring's word of a point's `gain` (None = a gap): milli-dB x 2, bit 0 = "at most".
pub fn ring_word(gain: Option<Gain>) -> i32 {
    let (mdb, at_most) = match gain {
        None => return GAP,
        Some(Gain::Measured(mdb)) => (mdb, 0),
        Some(Gain::AtMost(mdb)) => (mdb, 1),
    };
    mdb.clamp(-MAX_GAIN_MDB, MAX_GAIN_MDB) << 1 | at_most
}

/// The gain of a point from its `ring_word`.
#[inline]
pub fn ring_gain(word: i32) -> Option<Gain> {
    let mdb = word >> 1;
    match word {
        GAP => None,
        _ if word & 1 == 0 => Some(Gain::Measured(mdb)),
        _ => Some(Gain::AtMost(mdb)),
    }
}

/// One plotted point: `gain` = as measured, not clamped to PLOT_MDB, None = a gap; repeated over
/// `cols` columns; `first` = the plot restarts with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Point {
    pub gain: Option<Gain>,
    pub cols: u16,
    pub first: bool,
}

/// What the screen says beside the plot (`Sweep::label`). The options by their places in `POINTS`,
/// `START_HZ` and `STOP_HZ`: `ui::screen::Drawn` keeps a label, so it is small.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Label {
    /// The sweep runs: `done` points are in.
    Running { done: u16, points: u8 },
    /// It ended or was stopped: the ends of the frequency axis.
    Range { start: u8, stop: u8 },
}

/// What the app does after a fresh update.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Nothing: the point is not in yet.
    Wait,
    /// Plot `point`, then set the generator to `next` uHz (None = the sweep ended: the generator
    /// back to the frequency it had at Go, `Sweep::restore_uhz`).
    Point { point: Point, next: Option<u64> },
}

/// Whose the acquisition is that started last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Acquisition {
    User,
    /// The sweep's own (`setup`) at this time base.
    Own(Tb),
    /// The sweep gave it up and no other one started: a STOP of the user holds its record.
    Left,
}

/// The sweep state (in the app's state).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sweep {
    start_hz: u32,
    stop_hz: u32,
    /// What the end, Stop and an error give back (`give_back`): the generator values a frequency
    /// step cuts, as at Go, with the user's edits since (`edited`).
    kept: FreqDependent,
    /// The frequency of the sweep's last write (`wrote`): another one is the user's (`moved`).
    written_uhz: u64,
    i: u16,
    /// The Points option: its place in `POINTS` (`n`).
    points: u8,
    /// Fresh updates since the point's step (all) / with both bins at the point's tone.
    seen: u8,
    matched: u8,
    active: bool,
    acquisition: Acquisition,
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
            kept: FreqDependent::new(),
            written_uhz: 0,
            i: 0,
            points: 0,
            seen: 0,
            matched: 0,
            active: false,
            acquisition: Acquisition::User,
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
        *self = Sweep {
            start_hz,
            stop_hz,
            kept: gen,
            written_uhz: gen.f_uhz,
            i: 0,
            points: points.min(OPTION_COUNTS[BodeItem::Points as usize] - 1),
            seen: 0,
            matched: 0,
            active: true,
            acquisition: Acquisition::User,
            plot: true,
        };
        self.point_uhz()
    }

    /// The number of points.
    fn n(&self) -> u16 {
        POINTS[usize::from(self.points)]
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
        self.written_uhz = gen.f_uhz();
    }

    /// A running sweep whose generator frequency `f_uhz` is not the one it wrote (the user's).
    pub fn moved(&self, f_uhz: u64) -> bool {
        self.active && f_uhz != self.written_uhz
    }

    /// The generator frequency the end gives back: the one at Go, or the user's since.
    pub fn restore_uhz(&self) -> u64 {
        self.kept.f_uhz
    }

    /// The user changed the generator from `before` to `now`: what the edit set is given back at
    /// the end of a running sweep. Not for the sweep's own writes.
    // Use: a generator key, a menu press or a remote message.
    #[cfg_attr(target_os = "none", optimize(size))]
    pub fn edited(&mut self, before: &GenSettings, now: &GenSettings) {
        if self.active {
            now.keep_edit(&mut self.kept, &before.freq_dependent());
        }
    }

    /// `gen` (the settings, output state as it is) gets the frequency and the values back that the
    /// sweep's steps cut: as at Go, or as the user set them since, cut to the frequency that
    /// results.
    pub fn give_back(&self, gen: &mut GenSettings) {
        gen.give_back(&self.kept);
    }

    /// `gen` is an edit of `before`, the generator at a point, that comes after the end of the
    /// sweep (one remote message ends it and edits): only what the edit set differs from the values
    /// the end gave back.
    pub fn edited_after_end(&mut self, before: &GenSettings, gen: &mut GenSettings) {
        gen.keep_edit(&mut self.kept, &before.freq_dependent());
        self.give_back(gen);
    }

    /// The time base the acquisition is to be started with (`setup`) for the current point, `user`
    /// = the user's; None = the sweep's own acquisition already runs with it.
    pub fn restart_at(&mut self, user: Tb) -> Option<Tb> {
        let now = match self.acquisition {
            Acquisition::Own(tb) => tb,
            Acquisition::User | Acquisition::Left => user,
        };
        let tb = time_base(self.point_uhz(), now);
        let own = Acquisition::Own(tb);
        (core::mem::replace(&mut self.acquisition, own) != own).then_some(tb)
    }

    /// The sweep's own acquisition ends: true = it ran, the caller starts the user's again.
    pub fn leave_acquisition(&mut self) -> bool {
        let own = self.own_acquisition();
        if own {
            self.acquisition = Acquisition::Left;
        }
        own
    }

    /// The acquisition is the sweep's own (`setup`). A running sweep without it was stopped while
    /// the generator refused the way back (a file load).
    pub fn own_acquisition(&self) -> bool {
        matches!(self.acquisition, Acquisition::Own(_))
    }

    /// An acquisition starts: the sweep's own or the user's.
    pub fn acquisition_started(&mut self) {
        if self.acquisition == Acquisition::Left {
            self.acquisition = Acquisition::User;
        }
    }

    /// The shown record is the sweep's own, also one that a STOP of the user holds: the Mask test
    /// is paused on it (`hold::Hold::set_mask_paused`).
    pub fn own_record(&self) -> bool {
        self.acquisition != Acquisition::User
    }

    /// The current point's frequency (uHz).
    pub fn point_uhz(&self) -> u64 {
        self.freq_uhz_at(self.i)
    }

    /// Points a finished or stopped sweep put in the plot (0 = none yet / running / plot released):
    /// the rows of the Bode export (files::bode_csv).
    pub fn done_points(&self) -> u16 {
        if self.plot && !self.active { self.i } else { 0 }
    }

    /// Trend ring columns one point of this sweep takes (the export reads point k at ring word k x
    /// this).
    pub fn cols(&self) -> u16 {
        COLS / self.n()
    }

    /// Frequency of point `i` of this sweep (uHz).
    pub fn freq_uhz_at(&self, i: u16) -> u64 {
        freq_uhz(self.start_hz, self.stop_hz, self.n(), i)
    }

    /// The label while the plot owns the Trend lane; None = no plot.
    pub fn label(&self) -> Option<Label> {
        if !self.plot {
            return None;
        }
        if self.active {
            return Some(Label::Running { done: self.i, points: self.points });
        }
        // Go takes both from the menu's options (`range`)
        let place = |options: &[u32], hz| options.iter().position(|&o| o == hz).map(|i| i as u8);
        let (start, stop) = (place(&START_HZ, self.start_hz)?, place(&STOP_HZ, self.stop_hz)?);
        Some(Label::Range { start, stop })
    }

    /// A fresh measure update: `steps` = the tone step of CH1's and CH2's bins (None = no bin),
    /// `rate_milli_sps` of the record, `gain` = that of this update (tone::gain; None = no ratio).
    /// A bound counts as a gain does: more updates do not bring CH2 above the tone floor.
    pub fn measured(
        &mut self,
        steps: [Option<u32>; 2],
        rate_milli_sps: u64,
        gain: Option<Gain>,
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
        let gain = gain.filter(|_| at_tone && self.matched >= SETTLE);
        if gain.is_none() && self.seen < GIVE_UP {
            return Step::Wait;
        }
        let point = Point { gain, cols: self.cols(), first: self.i == 0 };
        self.i += 1;
        self.seen = 0;
        self.matched = 0;
        let next = if self.i < self.n() {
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

    /// Every sweep point (all Start x Stop x Points options) is within 2 ppm of the `powf` form
    /// (the f32 pow of the ratio, then the same whole Hz / uHz split); the end points are exact.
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

    /// Every sweep of the menu with the time base `choose(tone, time base now)` from the user's
    /// `user`: each point has a tone bin over enough periods, no roll, few restarts. Err = the
    /// first fault.
    fn sweeps_measure_every_point(
        user: Tb,
        choose: impl Fn(u64, Tb) -> Tb,
    ) -> Result<(), std::string::String> {
        for start in START_HZ {
            for stop in STOP_HZ.into_iter().filter(|&f| f > start) {
                for n in POINTS {
                    let (mut tb, mut restarts) = (user, 1); // Go
                    for i in 0..n {
                        let f = freq_uhz(start, stop, n, i);
                        let next = choose(f, tb);
                        restarts += u32::from(i > 0 && next != tb);
                        tb = next;
                        let at = std::format!("{start}..{stop} n {n}: {f} uHz at {}", tb.label());
                        if tb >= ROLL_FROM_TB {
                            return Err(std::format!("{at}: roll"));
                        }
                        let rate = setup(&Setup::default(), tb).acq().derive().rate_milli_sps();
                        if crate::tone::Cfg::of(f, rate, DEPTH.samples()).is_none() {
                            return Err(std::format!("{at}: no tone bin"));
                        }
                        let periods = u64::from(DEPTH.samples()) * f / (rate * 1000);
                        if periods < if tb == Tb::Ms20 { 3 } else { 8 } {
                            return Err(std::format!("{at}: {periods} periods"));
                        }
                    }
                    if restarts > 8 {
                        return Err(std::format!("{start}..{stop} n {n}: {restarts} restarts"));
                    }
                }
            }
        }
        Ok(())
    }

    /// The sweep measures at every frequency from any time base of the user. A sweep that keeps
    /// 200 us/div does not: its record has too few periods at one end or no tone bin at the other.
    #[test]
    fn the_time_base_follows_the_tone_over_every_sweep() {
        for user in Tb::ALL {
            assert_eq!(sweeps_measure_every_point(user, time_base), Ok(()), "{}", user.label());
        }
        assert!(sweeps_measure_every_point(Tb::Us200, |_, now| now).is_err());
        // 1 kHz to 1 MHz in that record of 4000 samples: no bin from the upper part on
        let rate = rate_milli_sps(Tb::Us200);
        let bin = |hz: u64| crate::tone::Cfg::of(hz * 1_000_000, rate, DEPTH.samples());
        assert!(bin(1_000).is_some() && bin(1_000_000).is_none());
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

    /// A point comes out of its ring word as it went in, up to the largest gain of either sign.
    #[test]
    fn a_ring_word_keeps_the_gain_and_what_it_is() {
        for mdb in [-MAX_GAIN_MDB, -41_584, -1, 0, 1, 16_000, MAX_GAIN_MDB] {
            for gain in [Gain::Measured(mdb), Gain::AtMost(mdb)] {
                assert_eq!(ring_gain(ring_word(Some(gain))), Some(gain));
            }
        }
        assert_eq!(ring_gain(ring_word(None)), None);
    }

    /// The points come in order once SETTLE updates at the point's tone arrived; a stale tone never
    /// counts; a point without a value is a gap after GIVE_UP; the last point ends the sweep.
    #[test]
    fn sweep_steps() {
        let rate = 1_000_000_000; // 1 MSa/s
        let mut s = Sweep::new();
        assert_eq!(range(2, 0), None, "Stop 1 kHz <= Start 1 kHz");
        let f0 = s.start(range(1, 1).unwrap(), 3, 7_000_000); // 100 Hz .. 10 kHz, 300 points
        assert_eq!(f0, 100_000_000);
        let st = |f| Some(step_of(f, rate));
        let gain = Some(Gain::Measured(-3000));
        // the previous tone's bins: no count
        assert_eq!(s.measured([st(7_000_000), st(7_000_000)], rate, gain), Step::Wait);
        let first = s.measured([st(f0), st(f0)], rate, gain);
        assert_eq!(first, Step::Wait, "first at the tone: settles");
        let Step::Point { point, next } = s.measured([st(f0), st(f0)], rate, gain) else {
            panic!()
        };
        assert_eq!(point, Point { gain, cols: 1, first: true });
        let f1 = next.unwrap();
        assert!(f1 > f0);
        // a gap: GIVE_UP updates without bins
        for _ in 0..GIVE_UP - 1 {
            assert_eq!(s.measured([None, None], rate, None), Step::Wait);
        }
        let Step::Point { point, .. } = s.measured([None, None], rate, None) else { panic!() };
        assert_eq!((point.gain, point.first), (None, false));
        // CH2 below the tone floor: the bound counts after SETTLE updates, as a gain does
        let (f, bound) = (s.point_uhz(), Some(Gain::AtMost(-41_584)));
        for _ in 0..SETTLE - 1 {
            assert_eq!(s.measured([st(f), st(f)], rate, bound), Step::Wait);
        }
        let Step::Point { point, .. } = s.measured([st(f), st(f)], rate, bound) else { panic!() };
        assert_eq!(point.gain, bound);
        // a gain above the plot stays as measured, run to the end
        let (mut last, high) = (None, Some(Gain::Measured(99_000)));
        while s.active() {
            let f = s.point_uhz();
            if let Step::Point { point, next } = s.measured([st(f), st(f)], rate, high) {
                assert_eq!(point.gain, high);
                last = Some(next);
            }
        }
        assert_eq!(last, Some(None), "the last point ends the sweep");
        assert_eq!((s.done_points(), s.n()), (300, 300));
        assert!(s.plot(), "the plot stays");
        assert_eq!(s.restore_uhz(), 7_000_000);
        assert!(!s.stop(), "not running");
    }
}
