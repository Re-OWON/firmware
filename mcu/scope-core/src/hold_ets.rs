//! Equivalent-time sampling (ETS): HOR page 1 Acquisition "ETS". The FPGA
//! has no trigger-fraction register; the phase of a record against the sample clock is the
//! trig_align skip (`trig_align::phase_of`): the trace is drawn `skip` interpolated outputs late,
//! so source sample s of the take lands on output (= column) c = (s - 3) x ratio - skip (its
//! phase-0 output, `interp::point` phase 0 = the sample itself). Over records of an asynchronous
//! signal the residue skip mod ratio takes every value, so the columns between the samples of one
//! record are filled by the samples of other records.
//!
//! Storage: the Hold buffer's words (hold.rs, Hold mode Normal while ETS is chosen: the words are
//! unused then), one bin per column (2 columns when ratio > ETS_WIDE_RATIO), word = {mean i16 in
//! 1/64 code, fed-record stamp u16}. First hit = the sample, later hits mean += (v - mean) / 4; a
//! bin unhit for ETS_AGE fed records is empty. Lock = coverage (no run of more than ETS_MAX_GAP
//! adjacent trigger-lane bins is empty) and the residue histogram without excess (no entry above 4x
//! its share + 2 records; a lock is taken with no entry above half of the records + 2 and kept up
//! to 5/8 of them + 6 (`ets_locked`): an edge faster than one sample gives one residue for most
//! records and the rest scattered, so its bins can fill without a phase, and a wrong trace must
//! never be drawn; a starved entry is coverage's case); it is halved every ETS_AGE fed records.
//! Locked = both channel lanes drawn from the bin means, an empty bin linearly between its nearest
//! filled neighbours (through the caller's ColumnSpans); else the real-time trace (pixel-identical
//! to Sample). Clears: a setup change, the bin ratio changing, RUN after STOP, a running frame ETS
//! did not read (Math, XY, Single), ETS_AGE records without lock (= timeout, "ETS?"). STOP freezes
//! the bins and keeps the shown state.

use super::{Hold, SPAN_COLS};
use crate::setup::Setup;

/// Lowest INTERP ratio ETS feeds (below it the real-time trace is close to the samples).
pub const ETS_MIN_RATIO: u16 = 5;
/// Above this ratio a bin is 2 columns (fewer residue classes to fill).
pub const ETS_WIDE_RATIO: u16 = 20;
/// Fed records a bin stays filled without a hit; records without lock before the timeout clear.
pub const ETS_AGE: u16 = 256;
/// Smallest code step of the crossing's sample bracket a record is fed with (a shallow slope gives
/// no phase).
pub const ETS_MIN_STEP: i16 = 8;
/// Longest run of adjacent empty bins a locked lane may have (worst interpolation gap).
pub const ETS_MAX_GAP: usize = 3;
/// Records the histogram holds before it can tell two equally frequent residues from one for most
/// records: below it a lock is taken only on an even spread (`ets_locked`).
const ETS_JUDGE_MIN: u32 = 24;
/// Residue histogram entries.
pub const ETS_HIST: usize = 20;
/// The Acquisition option index of ETS.
pub const ACQ_ETS: u8 = crate::acq::AcqChoice::Ets as u8;

/// ETS state as the status line and `ETS?` show it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum EtsState {
    Off = 0,
    Fill = 1,
    Lock = 2,
    Timeout = 3,
}

impl EtsState {
    pub fn name(self) -> &'static str {
        ["off", "fill", "lock", "timeout"][self as usize]
    }
}

/// One record's facts for the trigger lane's read (`Hold::ets_read`).
#[derive(Clone, Copy, Debug)]
pub struct EtsRun<'a> {
    /// the setup of the record
    pub setup: &'a Setup,
    /// RUN/STOP stopped (RecordView::stopped): the bins are frozen, the shown state kept
    pub stopped: bool,
    /// the setup may feed: edge trigger, not Single, not segmented, not 64K, no XY, the display
    /// read not paired (Math)
    pub eligible: bool,
    /// the gain row of each lane in force for the record (signed 12 bit, 1024 = identity;
    /// `trig_align::code64`): the acquisition low-pass / high resolution, a GND input and the
    /// interleaved SINGLE read give 1024
    pub gain: [i16; 2],
}

/// The source samples of one lane read: `x` = the INTERP take, with the pops before `from` held
/// copies of the
/// record's first sample (`window::record_pops`).
#[derive(Clone, Copy, Debug)]
pub struct EtsSrc<'a> {
    pub x: &'a [i8],
    pub from: usize,
}

/// The trigger lane's phase of one record (`trig_align::phase_of`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EtsPhase {
    /// the drawn skip (outputs)
    pub skip: u16,
    /// the ETS placement skip (`trig_align::ets_place`: the crossing on the source samples by a
    /// 16-tap windowed sinc; the drawn skip's crossing comes from the drawn outputs, whose
    /// interpolation error near Nyquist moves it with the phase by up to +-2 columns at 0.4 cycle
    /// per sample and would smear the bins)
    pub place: u16,
    /// crossing found, skip unclamped and bracket step >= ETS_MIN_STEP
    pub ok: bool,
}

const MEAN_EMPTY: i16 = i16::MIN;
/// What the trigger lane's read (`Hold::ets_read`) leaves for the other lane's read of the same
/// record, which takes it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum OtherLane {
    /// No read of the trigger lane in this run: the other lane draws the real-time trace.
    #[default]
    NoRead,
    /// Read, not fed: the other lane may draw from the bins.
    Read,
    /// Read and fed: the other lane feeds the same record first.
    Fed,
}

fn bin_word(mean: i16, stamp: u16) -> u32 {
    (u32::from(mean as u16) << 16) | u32::from(stamp)
}

fn bin_mean(w: u32) -> i16 {
    (w >> 16) as u16 as i16
}

/// The ETS part of the Hold state (`Hold::ets`, 60 B, at most 64 B).
#[derive(Clone, Copy, Debug)]
pub(super) struct Ets {
    state: EtsState,
    /// ratio of the bins (a change clears)
    ratio: u8,
    /// this run's trigger-lane outcome, taken by the other lane's read
    run: OtherLane,
    /// the state of the shown trace (`Hold::ets_state`): `state`, but `Fill` for a lock whose trace
    /// is drawn from the record
    shown: EtsState,
    /// this run's read of the trigger lane took the record or the frozen bins (`shown` is of it)
    read: bool,
    /// the trigger lane of the bins (lock check, `ETS?`)
    lane: u8,
    /// fed records, low 16 bits: the bins' stamps
    stamp: u16,
    /// counted records since the last lock or clear (timeout at ETS_AGE)
    unlocked: u16,
    /// this run's placement skip (trigger lane, `EtsPhase::place`), used by the other lane's read
    place: u16,
    fed: u32,
    rejected: u32,
    hist: [u16; ETS_HIST],
}

impl Ets {
    pub(super) const fn new() -> Self {
        Ets {
            state: EtsState::Off,
            ratio: 0,
            run: OtherLane::NoRead,
            shown: EtsState::Off,
            read: false,
            lane: 0,
            stamp: 0,
            unlocked: 0,
            place: 0,
            fed: 0,
            rejected: 0,
            hist: [0; ETS_HIST],
        }
    }
}

/// The `ETS?` facts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EtsReport {
    pub state: EtsState,
    pub filled: u16,
    pub total: u16,
    pub fed: u32,
    pub rejected: u32,
    pub hist: [u16; ETS_HIST],
}

/// The residues r of 0..ratio with r * ETS_HIST / ratio == h (an entry of no residue has 0):
/// h * ratio <= r * ETS_HIST < (h + 1) * ratio, so ceil((h + 1) * ratio / H) - ceil(h * ratio / H).
fn hist_share(h: usize, ratio: u32) -> u32 {
    let first_of = |h: u32| (h * ratio).div_ceil(ETS_HIST as u32);
    first_of(h as u32 + 1) - first_of(h as u32)
}

/// Bins of a ratio (columns per bin 1 or 2).
fn bin_cols(ratio: u16) -> usize {
    if ratio > ETS_WIDE_RATIO { 2 } else { 1 }
}

impl Hold {
    /// Acquisition ETS chosen or not (every take-run start, as `set_mode`): a switch on starts
    /// filling with clear bins.
    pub fn set_ets(&mut self, on: bool) {
        match (on, self.ets.state) {
            (false, EtsState::Off) => {}
            (false, _) => {
                (self.ets.state, self.ets.shown) = (EtsState::Off, EtsState::Off);
                self.reset();
            }
            (true, EtsState::Off) => self.ets_clear(EtsState::Fill),
            (true, _) => {}
        }
    }

    /// The state of the shown trace: a lock whose frame is drawn from the record (Single, Math, a
    /// timebase without ETS) is `Fill`.
    pub fn ets_state(&self) -> EtsState {
        self.ets.shown
    }

    /// The frame of a run is finished (every frame, whether ETS read its record or not). `stopped`
    /// = RUN/STOP stopped: a frame ETS did not read keeps the bins, they are the held record's; a
    /// running one empties them, as the signal goes on unseen.
    pub fn ets_frame_finished(&mut self, stopped: bool) {
        // what the trigger lane's read left for the other lane's is for this frame only: a frame
        // without a trigger-lane read (its channel went off, the other came on) draws real time
        self.ets.run = OtherLane::NoRead;
        if core::mem::take(&mut self.ets.read) || self.ets.state == EtsState::Off {
            return;
        }
        self.ets_from_record();
        // a record was counted since the last clear
        if !stopped && (self.ets.state == EtsState::Lock || self.ets.unlocked != 0) {
            self.ets_clear(EtsState::Fill);
        }
    }

    /// The trace is drawn from the record: no lock is shown.
    fn ets_from_record(&mut self) {
        if self.ets.shown == EtsState::Lock {
            self.ets.shown = EtsState::Fill;
        }
    }

    /// The trigger lane's read ends with the state it has: true = locked, drawn from the bins.
    fn ets_read_done(&mut self) -> bool {
        (self.ets.shown, self.ets.read) = (self.ets.state, true);
        self.ets.state == EtsState::Lock
    }

    /// Clears the bins and the histogram and sets the state to `state` (the counts fed / rejected
    /// stay: `ETS?` totals since ETS was chosen). One out-of-line copy for its five callers (flash
    /// growth: each inlined copy carried the histogram clear and both lane fills).
    // ETS-only, once per ETS record; size over speed
    #[cfg_attr(target_os = "none", optimize(size))]
    #[inline(never)]
    fn ets_clear(&mut self, state: EtsState) {
        (self.ets.state, self.ets.shown) = (state, state);
        self.ets.hist = [0; ETS_HIST];
        self.ets.unlocked = 0;
        self.ets.run = OtherLane::NoRead;
        self.for_hold_lanes(|_, words| words.fill(bin_word(MEAN_EMPTY, 0)));
    }

    /// A Hold reset (mode change, Trend switch, a CH1+CH2 FFT frame) refilled the words: the bins
    /// start again.
    pub(super) fn ets_restart(&mut self) {
        self.ets_clear(EtsState::Fill);
    }

    /// Bin `b` of `lane` holds a mean (hit within ETS_AGE fed records).
    // ETS-only, once per ETS record; size over speed
    #[cfg_attr(target_os = "none", optimize(size))]
    fn ets_filled(&self, lane: usize, b: usize) -> bool {
        let Some(words) = self.words(lane) else { return false };
        let w = words[b];
        bin_mean(w) != MEAN_EMPTY && self.ets.stamp.wrapping_sub(w as u16) < ETS_AGE
    }

    fn ets_bins(&self) -> usize {
        SPAN_COLS / bin_cols(u16::from(self.ets.ratio))
    }

    /// Source samples `x` (the INTERP take, trig_align) drawn `skip` outputs late into the bins of
    /// `lane`; the samples before `from` (held copies of the first sample of the record) feed no
    /// bin, the index of the others stays that of `x`.
    // ETS-only, once per ETS record; size over speed
    #[cfg_attr(target_os = "none", optimize(size))]
    fn ets_feed(&mut self, lane: usize, src: EtsSrc<'_>, ratio: u16, skip: u16, gain: i16) {
        let (stamp, w) = (self.ets.stamp, bin_cols(ratio));
        let Some(words) = self.words_mut(lane) else { return };
        for (s, &v) in src.x.iter().enumerate().skip(src.from) {
            let c = (s as i32 - 3) * i32::from(ratio) - i32::from(skip);
            if !(0..SPAN_COLS as i32).contains(&c) {
                continue;
            }
            let b = c as usize / w;
            let (m, age) = (bin_mean(words[b]), stamp.wrapping_sub(words[b] as u16));
            let v64 = crate::trig_align::code64(v, gain);
            let m = if m == MEAN_EMPTY || age >= ETS_AGE { v64 } else { m + ((v64 - m + 2) >> 2) };
            words[b] = bin_word(m, stamp);
        }
    }

    /// Bins unhit for ETS_AGE fed records become empty (every ETS_AGE fed records, so a stamp never
    /// wraps unseen). The histogram is halved: it judges about the records of the bins, not the
    /// whole session, so a signal that turns to one residue loses the lock.
    fn ets_age(&mut self) {
        self.ets.hist.iter_mut().for_each(|h| *h /= 2);
        let stamp = self.ets.stamp;
        self.for_hold_lanes(|_, words| {
            for w in words.iter_mut() {
                if stamp.wrapping_sub(*w as u16) >= ETS_AGE {
                    *w = bin_word(MEAN_EMPTY, 0);
                }
            }
        });
    }

    /// No run of more than ETS_MAX_GAP empty trigger-lane bins and no histogram entry above 4x its
    /// share of the fed records + 2 records. At a small ratio (ratio < 8: 4x the share is half of
    /// the records or more; the windows give 5 (ETS from ETS_MIN_RATIO), 10, 20 and 40 only, test
    /// `interp_ratios_have_no_8`) also a limit on the share of one residue, which differs by the
    /// state and by the records in the histogram: with ETS_JUDGE_MIN records or more an unlocked
    /// lane takes the lock with no entry above half of the records + 2, and a locked one keeps it
    /// up to 5/8 of them + 6; with fewer, the lock is taken only on an even spread (no entry above
    /// a fifth of the records + 0.4: one residue per class at ratio 5) and kept up to half + 2. One
    /// residue for most records (3 of 4 and a scatter: 80 %) is the fast-edge case, no phase: it is
    /// not taken, and a lock from an earlier signal is lost when that residue passes 5/8 + 6. Two
    /// equally frequent residues (a period of n + 1/2 samples) hold half of the records each, give
    /// or take the counting noise: 1.8 % of the records at the weights the histogram reaches while
    /// it ages (256 to 512 records, halved every ETS_AGE), much more at the first records. They are
    /// locked once the records are enough and even, and the margin of the kept limit (12.5 % + 6
    /// records, over 3 standard deviations from 40 records on and 7 at 256) holds the lock; the
    /// limits are far from the 80 % of the fast edge. Only an excess is judged: a starved class is
    /// not, its bins age out and coverage judges them (`lockloss_starved_class_keeps_lock`). At
    /// ratio 7 (4x the share is 4/7 of the records + 2, under the noise of two equal phases: 231 of
    /// 1000 seeds lost the lock) a kept lock also holds a residue entry up to the kept limit above,
    /// the take limit (half + 2) is the one above: no 4x share rule decides there. No window has
    /// ratio 7 or 8 (a ratio of 8 would flicker with two equal phases): this rule is reached by the
    /// tests that feed ratio 7, not by a setting.
    // ETS-only, once per ETS record; size over speed
    #[cfg_attr(target_os = "none", optimize(size))]
    fn ets_locked(&self, lane: usize) -> bool {
        let ratio = u32::from(self.ets.ratio);
        let mut gap = 0;
        for b in 0..self.ets_bins() {
            gap = if self.ets_filled(lane, b) { 0 } else { gap + 1 };
            if gap > ETS_MAX_GAP {
                return false;
            }
        }
        if ratio == 0 {
            return false;
        }
        let total: u32 = self.ets.hist.iter().map(|&h| u32::from(h)).sum();
        let kept = self.ets.state == EtsState::Lock;
        (0..ETS_HIST).all(|h| {
            let entry = u32::from(self.ets.hist[h]);
            // 4x the share (+ 2 records); at a small ratio (one residue = 1/ratio of the records,
            // 4x it is 80 % at ratio 5) also the limit on one residue (the doc above: take / keep,
            // before / after ETS_JUDGE_MIN)
            let one_residue = match (total < ETS_JUDGE_MIN, kept) {
                (true, false) => entry * 5 <= total + 2,
                (false, true) => entry * 8 <= total * 5 + 48,
                _ => entry * 2 <= total + 4,
            };
            let share = hist_share(h, ratio);
            // ratio 7: 4x the share is 4/7 of the records, under the noise of two equal phases
            // (half each): a kept lock lets a residue entry go up to the kept limit above instead
            let wider = ratio == 7 && kept && share > 0;
            (entry * ratio <= 4 * total * share + 2 * ratio || wider) && one_residue
        })
    }

    /// The trigger lane's aligned display lane read (fpgamap spans::ets_lane) in ETS: applies the
    /// clear rules, feeds the record when it has a phase and updates the lock; the other lane's
    /// read (`ets_read_other`) feeds the same record with the same skip. true = draw this lane
    /// from the bins (`ets_points`); false = the real-time trace. `run` = the record's facts.
    /// `src` = the source samples; `gain` = the lane's gain row in force for the record (signed 12
    /// bit, 1024 = identity: `trig_align::code64`, which the bins take their means from); the
    /// `x.len() < 8` guard counts them (the phase search needs 8 taps of `x`).
    pub fn ets_read(
        &mut self,
        lane: usize,
        src: EtsSrc<'_>,
        ratio: u16,
        gain: i16,
        (run, phase): (EtsRun<'_>, EtsPhase),
    ) -> bool {
        if self.ets.state == EtsState::Off {
            return false;
        }
        self.ets.run = OtherLane::NoRead;
        let bin_ratio = u8::try_from(ratio).unwrap_or(0); // a ratio the bins cannot hold has no ETS
        if !run.eligible
            || u16::from(bin_ratio) < ETS_MIN_RATIO
            || src.x.len() < 8
            || self.words(lane).is_none()
        {
            self.ets_from_record();
            return false;
        }
        if self.adopt(run.setup) || bin_ratio != self.ets.ratio || lane as u8 != self.ets.lane {
            (self.ets.ratio, self.ets.lane) = (bin_ratio, lane as u8);
            self.ets_clear(EtsState::Fill);
        }
        if run.stopped {
            // frozen: the shown state stays (the other lane draws from the bins too)
            self.tags.stopped_seen = true;
            self.ets.run = OtherLane::Read;
            return self.ets_read_done();
        }
        if core::mem::take(&mut self.tags.stopped_seen) {
            self.ets_clear(EtsState::Fill);
        }
        self.ets.run = OtherLane::Read;
        if phase.ok {
            self.ets.stamp = self.ets.stamp.wrapping_add(1);
            self.ets.fed = self.ets.fed.wrapping_add(1);
            if self.ets.stamp.is_multiple_of(ETS_AGE) {
                self.ets_age();
            }
            // the bin class of the record: its columns' residue (-place) mod ratio (bin = column /
            // width)
            let h = ((ratio - phase.place % ratio) % ratio) as usize * ETS_HIST / ratio as usize;
            self.ets.hist[h] = self.ets.hist[h].saturating_add(1);
            self.ets.place = phase.place;
            self.ets_feed(lane, src, ratio, phase.place, gain);
            self.ets.run = OtherLane::Fed;
        } else {
            self.ets.rejected = self.ets.rejected.wrapping_add(1);
        }
        // the timeout counts every record since the last fed record that kept the lock (a rejected
        // record never renews it: gen off times out with the bins full)
        let locked = self.ets_locked(lane);
        if locked && phase.ok {
            self.ets.unlocked = 0;
        } else {
            self.ets.unlocked += 1;
        }
        self.ets.state = match (locked, self.ets.state) {
            (true, _) => EtsState::Lock,
            (false, EtsState::Lock) => EtsState::Fill,
            (false, st) => st,
        };
        if self.ets.unlocked >= ETS_AGE {
            self.ets_clear(EtsState::Timeout);
        }
        self.ets_read_done()
    }

    /// The other lane's read of the record the trigger lane's `ets_read` took (same ratio, same
    /// skip). It draws from the
    /// bins only when that read ran in ETS this run; true = draw from the bins.
    pub fn ets_read_other(&mut self, lane: usize, src: EtsSrc<'_>, ratio: u16, gain: i16) -> bool {
        if self.ets.state == EtsState::Off {
            return false;
        }
        let r = core::mem::take(&mut self.ets.run);
        if r == OtherLane::NoRead
            || self.words(lane).is_none()
            || ratio != u16::from(self.ets.ratio)
        {
            return false;
        }
        if r == OtherLane::Fed {
            self.ets_feed(lane, src, ratio, self.ets.place, gain);
        }
        self.ets.state == EtsState::Lock
    }

    /// The SPAN_COLS points of `lane` drawn from the bin means (codes): one per column; an empty
    /// bin linearly between its nearest filled neighbours (outer ones on the line of the two
    /// nearest filled bins); 2-column bins linearly between the bin centres (the first and last
    /// column extrapolated from the two outer centres).
    pub fn ets_points(&self, lane: usize, mut f: impl FnMut(i8)) {
        let words = if lane == 0 { &self.lane0 } else { &self.lane1 };
        let w = bin_cols(u16::from(self.ets.ratio));
        let n = SPAN_COLS / w;
        let mean = |b: usize| i32::from(bin_mean(words[b]));
        let before = |b: usize| (0..b).rev().find(|&p| self.ets_filled(lane, p));
        let after = |b: usize| (b + 1..n).find(|&q| self.ets_filled(lane, q));
        // the straight line through filled bins p != q, at bin b (1/64 code)
        let line = |p: usize, q: usize, b: usize| {
            mean(p) + (mean(q) - mean(p)) * (b as i32 - p as i32) / (q as i32 - p as i32)
        };
        // the value of bin b: its mean, else on the line of the nearest filled bins before and
        // after it; an outer empty bin continues the line of the two nearest filled bins (a repeat
        // drew the edge flat)
        let bin = |b: usize| {
            if self.ets_filled(lane, b) {
                return mean(b);
            }
            match (before(b), after(b)) {
                (Some(p), Some(q)) => line(p, q, b),
                (Some(e), None) => before(e).map_or(mean(e), |p| line(p, e, b)),
                (None, Some(e)) => after(e).map_or(mean(e), |q| line(e, q, b)),
                (None, None) => 0,
            }
        };
        for c in 0..SPAN_COLS {
            let b = c / w;
            let m = bin(b);
            let v = if w == 1 {
                m
            } else {
                // 3:1 towards the bin centre on this column's side (left half: bin b - 1, right
                // half: b + 1); the first and last column, with no bin on their side, extrapolate
                // 5:-1 from the bin on the other side (one formula pair for the four cases: flash
                // growth)
                let (side, other) = if c % 2 == 0 {
                    (b.wrapping_sub(1), b + 1)
                } else {
                    (b + 1, b.wrapping_sub(1))
                };
                if side < n {
                    (3 * m + bin(side)) / 4
                } else {
                    (5 * m - if other < n { bin(other) } else { m }) / 4
                }
            };
            f(((v + 32) >> 6).clamp(-128, 127) as i8);
        }
    }

    /// The `ETS?` facts.
    pub fn ets_report(&self) -> EtsReport {
        let lane = self.ets.lane as usize;
        let total = if self.ets.ratio == 0 { 0 } else { self.ets_bins() };
        let filled = (0..total).filter(|&b| self.ets_filled(lane, b)).count();
        EtsReport {
            state: self.ets_state(),
            filled: filled as u16,
            total: total as u16,
            fed: self.ets.fed,
            rejected: self.ets.rejected,
            hist: self.ets.hist,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timebase::Tb;
    extern crate std;
    use std::vec::Vec;

    /// A running record that feeds the bins; one setup per number (its trigger level).
    fn run_of(level: i32) -> EtsRun<'static> {
        let setup = Box::leak(Box::new(Setup { trig_level_px: level, ..Setup::default() }));
        EtsRun { setup, stopped: false, eligible: true, gain: [1024; 2] }
    }

    fn on() -> Hold {
        let mut h = Hold::new();
        h.set_ets(true);
        h
    }

    /// The bin mean is an i16 in 1/64 code: a full-scale swing (-128 then 127, back and forth)
    /// stays inside -8192..=8128 (the update `m + ((v - m + 2) >> 2)` takes a difference of at most
    /// 16 386 of the i16's 32 767) and never reaches the empty marker `i16::MIN`. The test profile
    /// checks overflow.
    #[test]
    fn full_scale_swing_keeps_the_bin_mean_in_range() {
        let ratio = 10;
        let mut h = on();
        let n = 300 / usize::from(ratio) + 7 + 8;
        for round in 0..40 {
            let v = if round % 2 == 0 { -128 } else { 127 };
            feed(&mut h, &vec![v; n], ratio, 23);
            for &w in &h.lane0[..300] {
                let m = bin_mean(w);
                assert!(m == MEAN_EMPTY || (-8192..=8128).contains(&m), "round {round}: mean {m}");
            }
        }
        assert!(
            (0..h.ets_bins()).any(|b| h.ets_filled(0, b)),
            "the bins hold a mean, not the empty marker"
        );
    }

    /// The residue histogram's share of an entry (closed form) = the residues counted one by one,
    /// every ratio.
    #[test]
    fn hist_share_counts_residues() {
        for ratio in 1..=255u32 {
            for h in 0..ETS_HIST {
                let counted = (0..ratio).filter(|r| (r * ETS_HIST as u32 / ratio) as usize == h);
                assert_eq!(hist_share(h, ratio), counted.count() as u32, "ratio {ratio} entry {h}");
            }
        }
    }

    /// A ramp record of `n` source samples (sample s = s - 20 codes).
    fn ramp(n: usize) -> Vec<i8> {
        (0..n).map(|s| (s as i32 - 20) as i8).collect()
    }

    fn feed(h: &mut Hold, x: &[i8], ratio: u16, skip: u16) -> bool {
        h.ets_read(
            0,
            EtsSrc { x, from: 0 },
            ratio,
            1024,
            (run_of(1), EtsPhase { skip, place: skip, ok: true }),
        )
    }

    /// The lane-0 bin words (for "bins unchanged").
    fn words(h: &Hold) -> [u32; SPAN_COLS] {
        h.lane0
    }

    /// A fed source sample s lands in the bin of column (s - 3) x ratio - skip (its phase-0
    /// output); 1 column per bin up to ratio 20, 2 above; first hit = the sample, later hits mean
    /// += (v - mean) / 4 in 1/64 code; a bin unhit for 256 fed records is empty.
    #[test]
    #[expect(
        clippy::needless_range_loop,
        reason = "the index is also a value here (sample number, address, step), so an iterator over the slice would hide the pairing the loop states"
    )]
    fn d4_sample_lands_in_its_phase0_column_bin_and_ages() {
        for ratio in [5u16, 10, 20, 40] {
            let n = 300 / ratio as usize + 7 + 8;
            let x = ramp(n);
            let mut h = on();
            let skip = 2 * ratio + 3;
            feed(&mut h, &x, ratio, skip);
            let w = if ratio > ETS_WIDE_RATIO { 2 } else { 1 };
            for s in 0..n {
                let c = (s as i32 - 3) * i32::from(ratio) - i32::from(skip);
                if (0..300).contains(&c) {
                    let b = c as usize / w;
                    assert!(h.ets_filled(0, b), "ratio {ratio} s {s}");
                    assert_eq!(
                        bin_mean(h.lane0[b]),
                        i16::from(x[s]) << 6,
                        "ratio {ratio} s {s}: first hit = the sample"
                    );
                }
            }
            let filled = h.ets_report().filled;
            assert_eq!(
                filled as usize,
                (0..n)
                    .filter(|&s| (0..300)
                        .contains(&((s as i32 - 3) * i32::from(ratio) - i32::from(skip))))
                    .count()
            );
            // a second hit of the same bins with other values: mean += (v - mean) / 4
            let x2: Vec<i8> = x.iter().map(|&v| v.saturating_add(9)).collect();
            feed(&mut h, &x2, ratio, skip);
            let c = (10 - 3) * i32::from(ratio) - i32::from(skip);
            let b = c as usize / w;
            let m0 = i16::from(x[10]) << 6;
            assert_eq!(bin_mean(h.lane0[b]), m0 + (((i16::from(x2[10]) << 6) - m0 + 2) >> 2));
            // ageing: 255 more records of another residue keep the bin; the 256th fed record after
            // its last hit empties it. A record "of another residue" must not hit bin b at all (at
            // 2-column bins the next residue does), so the residues are those whose columns miss b.
            let hits_b = |skip2: u16| {
                (0..n).any(|s| {
                    let c2 = (s as i32 - 3) * i32::from(ratio) - i32::from(skip2);
                    (0..300).contains(&c2) && c2 as usize / w == b
                })
            };
            let others: Vec<u16> = (1..ratio).map(|d| skip + d).filter(|&k| !hits_b(k)).collect();
            assert!(!others.is_empty(), "ratio {ratio}: a residue that misses bin {b}");
            for k in 0..ETS_AGE - 1 {
                feed(&mut h, &x, ratio, others[k as usize % others.len()]);
                if k < ETS_AGE - 2 {
                    assert!(h.ets_filled(0, b), "ratio {ratio} k {k}");
                }
            }
            assert!(h.ets_filled(0, b), "ratio {ratio}: 255 records unhit keep the bin");
            feed(&mut h, &x, ratio, others[0]);
            assert!(!h.ets_filled(0, b), "ratio {ratio}: unhit for 256 fed records = empty");
        }
    }

    /// Bins side: a stopped record, a not eligible setup (not Single / edge trigger / ...), a ratio
    /// below 5, a record without phase (no crossing, clamped skip, bracket step < 8: `EtsPhase::ok`
    /// false, trig_align `phase_of` tests) and the other lane without a fed trigger-lane read leave
    /// the bins unchanged.
    #[test]
    fn d3_only_a_phased_running_eligible_record_feeds() {
        let ratio = 10;
        let x = ramp(45);
        let mut h = on();
        feed(&mut h, &x, ratio, 5);
        let before = words(&h);
        let cases: [(&str, EtsRun, u16, bool); 4] = [
            ("stopped", EtsRun { stopped: true, ..run_of(1) }, ratio, true),
            (
                "not eligible (Single / not edge / segmented / 64K / XY)",
                EtsRun { eligible: false, ..run_of(1) },
                ratio,
                true,
            ),
            ("ratio < 5", run_of(1), 4, true),
            ("no phase", run_of(1), ratio, false),
        ];
        for (what, run, r, ok) in cases {
            let mut g = on();
            feed(&mut g, &x, ratio, 5);
            g.ets_read(
                0,
                EtsSrc { x: &x, from: 0 },
                r,
                1024,
                (run, EtsPhase { skip: 7, place: 7, ok }),
            );
            assert_eq!(words(&g), before, "{what}");
            // the other lane feeds only after a fed trigger-lane read of this run
            let lane1 = g.lane1;
            g.ets_read_other(1, EtsSrc { x: &x, from: 0 }, ratio, 1024);
            assert_eq!(g.lane1, lane1, "{what}: lane 1");
            g.ets_read_other(0, EtsSrc { x: &x, from: 0 }, ratio, 1024);
            assert_eq!(words(&g), before, "{what}: other lane");
        }
        // positive control: a phased record changes the bins, the other lane follows once
        feed(&mut h, &x, ratio, 7);
        assert_ne!(words(&h), before);
        let l1 = h.lane1;
        h.ets_read_other(1, EtsSrc { x: &x, from: 0 }, ratio, 1024);
        assert_ne!(h.lane1, l1, "other lane fed with the trigger lane's skip");
        let l1 = h.lane1;
        h.ets_read_other(1, EtsSrc { x: &x, from: 0 }, ratio, 1024);
        assert_eq!(h.lane1, l1, "once per trigger-lane read");
    }

    /// A frame without a trigger-lane read (its channel went off, the other came on) leaves
    /// nothing for the other lane: `ets_frame_finished` clears the hand-over of that read.
    #[test]
    fn a_finished_frame_leaves_nothing_for_the_other_lane() {
        let ratio = 10;
        let x = ramp(45);
        let mut h = on();
        feed(&mut h, &x, ratio, 5);
        h.ets_frame_finished(false);
        let lane1 = h.lane1;
        assert!(!h.ets_read_other(1, EtsSrc { x: &x, from: 0 }, ratio, 1024));
        assert_eq!(h.lane1, lane1, "no trigger-lane read in this frame");
    }

    /// Fill -> Lock when every bin is filled with balanced residues; a setup change and RUN after
    /// STOP clear the bins; 256 records without lock = Timeout with clear bins; STOP keeps the
    /// shown state.
    #[test]
    fn d6_clear_rules_and_states() {
        let ratio = 10;
        let x = ramp(45);
        let mut h = on();
        assert_eq!(h.ets_state(), EtsState::Fill);
        for k in 0..ratio {
            feed(&mut h, &x, ratio, 40 + k);
        }
        assert_eq!(
            h.ets_state(),
            EtsState::Lock,
            "precondition of the clear rules below (coverage: lock_by_coverage)"
        );
        // STOP: frozen, still drawn from the bins
        let w = words(&h);
        assert!(h.ets_read(
            0,
            EtsSrc { x: &x, from: 0 },
            ratio,
            1024,
            (EtsRun { stopped: true, ..run_of(1) }, EtsPhase { skip: 3, place: 3, ok: true })
        ));
        assert_eq!(words(&h), w);
        // RUN after STOP: cleared
        feed(&mut h, &x, ratio, 40);
        assert_eq!(h.ets_state(), EtsState::Fill);
        assert!(h.ets_report().filled < 300);
        // a setup change: cleared
        for k in 0..ratio {
            feed(&mut h, &x, ratio, 40 + k);
        }
        assert_eq!(h.ets_state(), EtsState::Lock);
        h.ets_read(
            0,
            EtsSrc { x: &x, from: 0 },
            ratio,
            1024,
            (run_of(2), EtsPhase { skip: 40, place: 40, ok: false }),
        );
        assert_eq!((h.ets_state(), h.ets_report().filled), (EtsState::Fill, 0));
        // 256 records without lock (one residue only): Timeout, bins clear
        for k in 0..ETS_AGE {
            assert!(!feed(&mut h, &x, ratio, 40), "k {k}");
        }
        assert_eq!((h.ets_state(), h.ets_report().filled), (EtsState::Timeout, 0));
        // rejected records count too (gen off)
        let mut g = on();
        for k in 0..ratio {
            feed(&mut g, &x, ratio, 40 + k);
        }
        for _ in 0..ETS_AGE - 1 {
            g.ets_read(
                0,
                EtsSrc { x: &x, from: 0 },
                ratio,
                1024,
                (run_of(1), EtsPhase { skip: 40, place: 40, ok: false }),
            );
        }
        assert_eq!(
            g.ets_state(),
            EtsState::Lock,
            "no fed record: the bins do not age, still locked"
        );
        let r = g.ets_report();
        assert_eq!((r.fed, r.rejected), (u32::from(ratio), u32::from(ETS_AGE) - 1));
        // the 256th record without a fed locked one (gen off): Timeout
        g.ets_read(
            0,
            EtsSrc { x: &x, from: 0 },
            ratio,
            1024,
            (run_of(1), EtsPhase { skip: 40, place: 40, ok: false }),
        );
        assert_eq!((g.ets_state(), g.ets_report().filled), (EtsState::Timeout, 0));
        // off: the hold words are Normal's again
        g.set_ets(false);
        assert_eq!(g.ets_state(), EtsState::Off);
        assert!(!g.ets_read(
            0,
            EtsSrc { x: &x, from: 0 },
            ratio,
            1024,
            (run_of(1), EtsPhase { skip: 40, place: 40, ok: true })
        ));
    }

    /// The lock is shown only while the trace is drawn from the bins: a record ETS does not take, a
    /// ratio below 5 or above a byte, a short read and a frame ETS never read (Math, XY) show
    /// `Fill`. The bins of a stopped record are kept: they give the lock back with the next read.
    #[test]
    fn a_lock_is_shown_only_over_a_trace_from_the_bins() {
        let (ratio, x) = (10, ramp(45));
        let stopped = EtsRun { stopped: true, ..run_of(1) };
        let read = |h: &mut Hold, run: EtsRun, ratio: u16, n: usize| {
            let phase = EtsPhase { skip: 45, place: 45, ok: true };
            let drawn = h.ets_read(0, EtsSrc { x: &x[..n], from: 0 }, ratio, 1024, (run, phase));
            let during = h.ets_state();
            h.ets_frame_finished(run.stopped);
            assert_eq!(during, h.ets_state(), "the end of the run changes nothing after a read");
            drawn
        };
        let other = EtsRun { eligible: false, ..stopped };
        for (what, run, r, n) in [
            ("not eligible", other, ratio, 45),
            ("ratio 4", stopped, 4, 45),
            ("ratio 256 + 10", stopped, 256 + ratio, 45),
            ("short read", stopped, ratio, 7),
        ] {
            let mut h = on();
            for k in 0..ratio {
                feed(&mut h, &x, ratio, 40 + k);
                h.ets_frame_finished(false);
            }
            assert_eq!(h.ets_state(), EtsState::Lock);
            assert!(!read(&mut h, run, r, n), "{what}: real-time trace");
            assert_eq!(h.ets_state(), EtsState::Fill, "{what}");
            assert_eq!(h.ets_report().state, EtsState::Fill, "{what}: console");
            assert!(read(&mut h, stopped, ratio, 45), "{what}: the bins are kept");
            assert_eq!(h.ets_state(), EtsState::Lock, "{what}: read again");
            // a run without an ETS read: the lock stays until its frame is finished
            assert_eq!(h.ets_state(), EtsState::Lock);
            h.ets_frame_finished(true);
            assert_eq!(h.ets_state(), EtsState::Fill, "no ETS read in the frame");
        }
    }

    /// Locked, then running frames ETS did not read (Math, XY, Single), then the first setup again
    /// with another signal: the bins hold nothing of the time before, stopped or running.
    #[test]
    fn running_frames_without_a_read_end_the_bins() {
        let (ratio, x) = (10, ramp(45));
        let falling: Vec<i8> = x.iter().map(|&v| -v).collect();
        for back_stopped in [false, true] {
            let mut h = on();
            for k in 0..ratio {
                feed(&mut h, &x, ratio, 40 + k);
                h.ets_frame_finished(false);
            }
            assert_eq!(h.ets_state(), EtsState::Lock);
            h.ets_frame_finished(false);
            let run = EtsRun { stopped: back_stopped, ..run_of(1) };
            let phase = EtsPhase { skip: 45, place: 45, ok: true };
            let src = EtsSrc { x: &falling, from: 0 };
            assert!(!h.ets_read(0, src, ratio, 1024, (run, phase)), "stopped {back_stopped}");
            assert_eq!(h.ets_state(), EtsState::Fill, "stopped {back_stopped}");
        }
    }

    /// `ETS?` facts: state, filled / total bins, fed and rejected counts, the 20-entry residue
    /// histogram (entry = (-place) mod ratio x 20 / ratio, the bin class).
    #[test]
    fn d9_report() {
        let x = ramp(23);
        let mut h = on();
        for skip in [80u16, 81, 81, 119] {
            feed(&mut h, &x, 40, skip);
        }
        h.ets_read(
            0,
            EtsSrc { x: &x, from: 0 },
            40,
            1024,
            (run_of(1), EtsPhase { skip: 80, place: 80, ok: false }),
        );
        let r = h.ets_report();
        assert_eq!((r.state, r.total, r.fed, r.rejected), (EtsState::Fill, 150, 4, 1));
        let mut hist = [0u16; ETS_HIST];
        // entry = bin class (-place) mod 40 x 20 / 40: places 80, 81, 81, 119 = column residues 0,
        // 39, 39, 1
        hist[0] = 2;
        hist[19] = 2;
        assert_eq!(r.hist, hist);
        assert!(r.filled > 0 && r.filled < 150);
    }

    /// The ETS state adds <= 64 B to the Hold (TakeRunBufs) size.
    #[test]
    fn d8_ets_state_size() {
        let n = core::mem::size_of::<Ets>();
        std::println!("size_of Ets = {n} B");
        assert!(n <= 64, "{n}");
    }

    /// xorshift32 (fixed seed: deterministic) in 0..n.
    fn rnd(state: &mut u32, n: u32) -> u32 {
        *state ^= *state << 13;
        *state ^= *state >> 17;
        *state ^= *state << 5;
        *state % n
    }

    /// Feeds `records` records of `ratio`, placement residue from `residue(record, rng)`; returns
    /// the states.
    fn feed_residues(
        ratio: u16,
        records: usize,
        residue: impl FnMut(usize, &mut u32) -> u16,
    ) -> (Hold, Vec<EtsState>) {
        feed_residues_of(0x2545_f491, ratio, records, residue)
    }

    /// `feed_residues` with the generator state `seed` (not 0).
    fn feed_residues_of(
        seed: u32,
        ratio: u16,
        records: usize,
        mut residue: impl FnMut(usize, &mut u32) -> u16,
    ) -> (Hold, Vec<EtsState>) {
        // spans the bins at every ratio, the code ramp inside an i8
        let x = ramp((24 * 40 / usize::from(ratio)).min(120));
        let mut h = on();
        let mut rng = seed;
        let mut states = Vec::new();
        for i in 0..records {
            feed(&mut h, &x, ratio, 160 + residue(i, &mut rng));
            states.push(h.ets_state());
        }
        (h, states)
    }

    /// Which INTERP ratios a window can have (`Window::of`: ceil(COLS x sample time / screen time)
    /// over every timebase, depth, channel set, mode and segment / low-pass choice): `ets_locked`
    /// keeps a lock beyond the share limit at ratio 7 only (`wider`): no window has 7 or 8 (the
    /// ratios of ETS are 5, 10, 20 and 40), so no ratio 8 flickers with two equal phases.
    #[test]
    fn interp_ratios_have_no_8() {
        use crate::acq::{Acq, AcqMode, Depth};
        use crate::window::Mode;
        let mut ratios = std::collections::BTreeSet::new();
        for (depth, ch_on, mode) in Depth::ALL.into_iter().flat_map(|d| {
            [[true, true], [true, false], [false, true]].into_iter().flat_map(move |c| {
                [AcqMode::Sample, AcqMode::Peak, AcqMode::HiRes].map(move |m| (d, c, m))
            })
        }) {
            for tb in Tb::ALL {
                for (seg_choice, lp) in [(0, 0), (4, 0), (0, 4), (4, 4)] {
                    let a = Acq { tb, depth, ch_on, mode, split: 0, seg_choice, lp };
                    if let Mode::Interp(r) = crate::window::Window::of(&a).mode {
                        ratios.insert(r);
                    }
                }
            }
        }
        let ets: Vec<u16> = ratios.into_iter().filter(|&r| r >= ETS_MIN_RATIO).collect();
        assert_eq!(ets, [5, 10, 20, 40]);
    }

    /// Lock loss (unit run: locked at fed 859, fill at 998, never relocked): an
    /// asynchronous source whose phase distribution starves one bin class (the unit's class 16 =
    /// placement residues 7 and 8 at ratio 40: 0 of 163 fed records, 1 of 272) but fills every
    /// other class. Its empty class leaves one empty bin in every 20 (coverage holds, ETS_MAX_GAP
    /// 3): it locks within 40 records and keeps the lock for all 1100 records.
    #[test]
    fn lockloss_starved_class_keeps_lock() {
        let (h, states) = feed_residues(40, 1100, |i, rng| {
            if i % 272 == 271 {
                7
            } else {
                // uniform over the 38 other residues
                let r = rnd(rng, 38) as u16;
                if r >= 7 { r + 2 } else { r }
            }
        });
        let first = states
            .iter()
            .position(|&s| s == EtsState::Lock)
            .unwrap_or_else(|| panic!("no lock: {:?}", h.ets_report()));
        let lost = states[first..].iter().position(|&s| s != EtsState::Lock).map(|k| first + k);
        let changes: Vec<_> = (1..states.len())
            .filter(|&i| states[i] != states[i - 1])
            .map(|i| (i + 1, states[i]))
            .collect();
        std::println!(
            "first lock at record {}, lost at {:?}, state changes {changes:?}: {:?}",
            first + 1,
            lost.map(|k| k + 1),
            h.ets_report()
        );
        assert!(first < 40, "lock after {} records", first + 1);
        assert_eq!(
            lost,
            None,
            "lock lost at record {:?}: {:?}",
            lost.map(|k| k + 1),
            h.ets_report()
        );
        assert_eq!(h.ets_report().hist[16], 1, "class 16 starved: {:?}", h.ets_report());
    }

    /// The balance rule's fast-edge case (a wrong trace must never be drawn): one residue for 3 of
    /// every 4 records (an edge faster than one sample: no sample on it, the placement collapses),
    /// the rest scattered over all residues, so every bin fills; it never locks and times out after
    /// ETS_AGE records.
    #[test]
    fn lockloss_one_residue_for_most_records_stays_unlocked() {
        for ratio in [10u16, 20, 40] {
            let (h, states) = feed_residues(ratio, 600, |i, rng| {
                if i % 4 != 3 { 20 % ratio } else { rnd(rng, u32::from(ratio)) as u16 }
            });
            assert!(
                !states.contains(&EtsState::Lock),
                "ratio {ratio}: the fast-edge case locked: {:?}",
                h.ets_report()
            );
            let t = states.iter().position(|&s| s == EtsState::Timeout).expect("no timeout");
            assert_eq!(t + 1, ETS_AGE as usize, "ratio {ratio}: timeout after ETS_AGE records");
            assert!(states[t + 1..].iter().all(|&s| s != EtsState::Lock));
        }
    }

    /// The same at ratio 5, where 4x the share is 80 % of the records: it locks only in the first
    /// records after a (re)start, while the 2 records of counting noise decide (a few of the 600
    /// records),
    /// never once the one residue holds most of 30 or more.
    #[test]
    fn lockloss_one_residue_for_most_records_stays_unlocked_at_ratio_5() {
        let (h, states) =
            feed_residues(5, 600, |i, rng| if i % 4 != 3 { 0 } else { rnd(rng, 5) as u16 });
        let locked = states.iter().filter(|&&s| s == EtsState::Lock).count();
        assert!(locked <= 12, "the fast-edge case locked {locked} times: {:?}", h.ets_report());
    }

    /// An even spread at ratio 5 (every residue by turns) still locks: the half-of-the-records
    /// limit only refuses the one-residue case.
    #[test]
    fn an_even_spread_at_ratio_5_locks() {
        let (h, states) = feed_residues(5, 600, |i, _| (i % 5) as u16);
        assert!(states.contains(&EtsState::Lock), "no lock: {:?}", h.ets_report());
    }

    /// The records after the first lock whose trace is not drawn from the bins, and the number of
    /// changes between the two traces.
    fn unlocked_after_lock(states: &[EtsState]) -> (usize, usize) {
        let first = states.iter().position(|&s| s == EtsState::Lock).expect("no lock at all");
        let after = &states[first..];
        let lost = after.iter().filter(|&&s| s != EtsState::Lock).count();
        (lost, after.windows(2).filter(|w| w[0] != w[1]).count())
    }

    /// 24 generator states, one per seed of a many-seed test (never 0).
    fn seeds() -> impl Iterator<Item = u32> {
        (1..=24u32).map(|k| (0x2545_f491 ^ k.wrapping_mul(0x9e37_79b9)) | 1)
    }

    /// A period of (n + 1/2) samples at ratio 5 gives two residues, each for half of the records at
    /// random; they cover the bins (gap <= 3), so the trace stays the one of the bins.
    #[test]
    fn two_equally_frequent_phases_at_ratio_5_keep_the_lock() {
        for seed in seeds() {
            let (h, states) =
                feed_residues_of(seed, 5, 600, |_, rng| if rnd(rng, 2) == 0 { 0 } else { 2 });
            let (lost, changes) = unlocked_after_lock(&states);
            assert_eq!((lost, changes), (0, 0), "seed {seed}: {:?}", h.ets_report());
        }
    }

    /// The same at ratio 6 (residues 0 and 3), where 4x the share is 2/3 of the records.
    #[test]
    fn two_equally_frequent_phases_at_ratio_6_keep_the_lock() {
        for seed in seeds() {
            let (h, states) =
                feed_residues_of(seed, 6, 600, |_, rng| if rnd(rng, 2) == 0 { 0 } else { 3 });
            let (lost, changes) = unlocked_after_lock(&states);
            assert_eq!((lost, changes), (0, 0), "seed {seed}: {:?}", h.ets_report());
        }
    }

    /// The same at ratio 7 (residues 0 and 4), where 4x the share is 4/7 of the records.
    #[test]
    fn two_equally_frequent_phases_at_ratio_7_keep_the_lock() {
        for seed in seeds() {
            let (h, states) =
                feed_residues_of(seed, 7, 600, |_, rng| if rnd(rng, 2) == 0 { 0 } else { 4 });
            let (lost, changes) = unlocked_after_lock(&states);
            assert_eq!((lost, changes), (0, 0), "seed {seed}: {:?}", h.ets_report());
        }
    }

    /// One residue for 3 of every 4 records (the rest scattered) at ratio 7: for every seed the
    /// lock is not taken after the first records (the count of ratios 5 and 6).
    #[test]
    fn one_residue_for_three_of_four_records_stays_unlocked_at_ratio_7() {
        for seed in seeds() {
            let (h, states) =
                feed_residues_of(
                    seed,
                    7,
                    600,
                    |i, rng| {
                        if i % 4 != 3 { 0 } else { rnd(rng, 7) as u16 }
                    },
                );
            let locked = states.iter().filter(|&&s| s == EtsState::Lock).count();
            assert!(locked <= 12, "seed {seed}: locked {locked} times: {:?}", h.ets_report());
        }
    }

    /// An asynchronous source at ratio 5: its residue jitters over all five at random. Once locked
    /// it stays locked.
    #[test]
    fn a_source_that_jitters_over_all_phases_at_ratio_5_keeps_the_lock() {
        for seed in seeds() {
            let (h, states) = feed_residues_of(seed, 5, 600, |_, rng| rnd(rng, 5) as u16);
            let (lost, changes) = unlocked_after_lock(&states);
            assert_eq!((lost, changes), (0, 0), "seed {seed}: {:?}", h.ets_report());
        }
    }

    /// One residue for 3 of every 4 records (the rest scattered) at ratio 5 and 6: for every seed
    /// the lock is not taken after the first records (the same count as the one seed above asks).
    #[test]
    fn one_residue_for_three_of_four_records_stays_unlocked_at_ratios_5_and_6() {
        for ratio in [5u16, 6] {
            for seed in seeds() {
                let (h, states) = feed_residues_of(seed, ratio, 600, |i, rng| {
                    if i % 4 != 3 { 0 } else { rnd(rng, u32::from(ratio)) as u16 }
                });
                let locked = states.iter().filter(|&&s| s == EtsState::Lock).count();
                assert!(
                    locked <= 12,
                    "ratio {ratio} seed {seed}: locked {locked} times: {:?}",
                    h.ets_report()
                );
            }
        }
    }

    /// The same at ratio 5 and 6 after 3000 balanced records, for every seed: the kept limit is
    /// wider than half of the records, so the lock is lost later than the 257 records the half
    /// limit took (480 to 540 measured), still within 3 x ETS_AGE.
    #[test]
    fn a_long_balanced_run_does_not_keep_the_lock_of_a_fast_edge_at_ratios_5_and_6() {
        const BALANCED: usize = 3000;
        for ratio in [5u16, 6] {
            for seed in seeds() {
                let (h, states) =
                    feed_residues_of(seed, ratio, BALANCED + 3 * ETS_AGE as usize, |i, rng| {
                        if i >= BALANCED && i % 4 != 3 {
                            0
                        } else {
                            rnd(rng, u32::from(ratio)) as u16
                        }
                    });
                assert_eq!(states[BALANCED - 1], EtsState::Lock);
                let lost = states[BALANCED..].iter().position(|&s| s != EtsState::Lock);
                let lost = lost
                    .unwrap_or_else(|| panic!("ratio {ratio} seed {seed}: {:?}", h.ets_report()));
                assert!(
                    lost < 3 * ETS_AGE as usize,
                    "ratio {ratio} seed {seed}: lost after {lost} records"
                );
            }
        }
    }

    /// The same at ratio 7, where the kept lock has the one-residue limit only: after 3000
    /// balanced records the lock of a fast edge is lost within 3 x ETS_AGE, for every seed.
    #[test]
    fn a_long_balanced_run_does_not_keep_the_lock_of_a_fast_edge_at_ratio_7() {
        const BALANCED: usize = 3000;
        for seed in seeds() {
            let (h, states) =
                feed_residues_of(seed, 7, BALANCED + 3 * ETS_AGE as usize, |i, rng| {
                    if i >= BALANCED && i % 4 != 3 { 0 } else { rnd(rng, 7) as u16 }
                });
            assert_eq!(states[BALANCED - 1], EtsState::Lock);
            let lost = states[BALANCED..].iter().position(|&s| s != EtsState::Lock);
            let lost = lost.unwrap_or_else(|| panic!("seed {seed}: {:?}", h.ets_report()));
            assert!(lost < 3 * ETS_AGE as usize, "seed {seed}: lost after {lost} records");
        }
    }

    /// A long balanced run, then an edge faster than one sample (one residue for 3 of every 4
    /// records): the lock is gone before ETS_AGE records of the new signal, and ETS times out. The
    /// records before weigh no more than about 2 x ETS_AGE.
    #[test]
    fn a_long_balanced_run_does_not_keep_the_lock_of_a_fast_edge() {
        const BALANCED: usize = 3000;
        let (h, states) = feed_residues(40, BALANCED + 2 * ETS_AGE as usize, |i, rng| {
            if i >= BALANCED && i % 4 != 3 { 20 } else { rnd(rng, 40) as u16 }
        });
        assert_eq!(states[BALANCED - 1], EtsState::Lock);
        let after = |st: EtsState| states[BALANCED..].iter().position(|&s| s == st);
        let lost = after(EtsState::Fill).unwrap_or_else(|| panic!("kept: {:?}", h.ets_report()));
        assert!(lost < ETS_AGE as usize, "lock lost after {lost} records");
        assert_eq!(after(EtsState::Timeout), Some(lost + ETS_AGE as usize - 1), "lost at {lost}");
    }

    /// Choosing ETS sets Hold to Normal; choosing a Hold mode sets Acquisition to Sample.
    #[test]
    fn d8_ets_and_hold_are_exclusive() {
        use crate::user::{Setting, UserSettings};
        let mut u = UserSettings::default();
        u.set_hold(2);
        u.set(Setting::Acquisition, ACQ_ETS);
        assert!(u.ets());
        assert_eq!(u.hold(), 0, "ETS -> Hold Normal");
        u.set_hold(1);
        assert_eq!(
            (u.hold(), u.ets(), u.values()[Setting::Acquisition as usize]),
            (1, false, 0),
            "Hold -> Acquisition Sample"
        );
        u.set(Setting::Acquisition, ACQ_ETS);
        assert_eq!(u.choices().mode, crate::acq::AcqMode::Sample, "ETS runs the bus as Sample");
    }

    /// One case (rise, ratio) of one `ets_meas_run`: records to Lock and to ready (1-based), the
    /// ETS and single-capture rise errors at the ready record, their rms over the `post` records
    /// from ready (errors in samples).
    #[derive(Clone, Copy, Debug)]
    struct MeasCase {
        rise: f64,
        ratio: u16,
        lock: usize,
        ready: usize,
        ets: f64,
        single: f64,
        ets_rms: f64,
        single_rms: f64,
    }

    /// erf (Abramowitz-Stegun 7.1.26, |error| < 1.5e-7)
    fn erf(x: f64) -> f64 {
        let t = 1.0 / (1.0 + 0.3275911 * x.abs());
        let y = 1.0
            - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t
                + 0.254829592)
                * t
                * (-x * x).exp();
        if x < 0.0 { -y } else { y }
    }

    /// The square wave of Gaussian-filtered edges (+-50 codes, half period 16.37 samples,
    /// asynchronous) with the 10-90 % `rise`, as a function of the time in samples.
    fn gauss_square_wave(rise: f64) -> impl Fn(f64) -> f64 {
        // 10-90 % of a Gaussian edge = 2 x 1.281552 sigma
        let (sig, amp, half) = (rise / 2.563103, 50.0f64, 16.37f64);
        let phi = move |t: f64| 0.5 * (1.0 + erf(t / (sig * core::f64::consts::SQRT_2)));
        move |t: f64| {
            let t = t.rem_euclid(2.0 * half);
            let g = phi(t) - phi(t - half) + phi(t - 2.0 * half) - phi(t - 3.0 * half)
                + phi(t + 2.0 * half)
                - phi(t + half);
            amp * (2.0 * g - 1.0)
        }
    }

    /// One 4000-sample record of the wave with 1 code rms Gaussian noise, rounded; the trigger
    /// sample (2000) lies `frac` samples after the rising crossing.
    fn noisy_record(wave: &impl Fn(f64) -> f64, frac: f64, u: &mut impl FnMut() -> f64) -> Vec<i8> {
        (0..4000)
            .map(|j| {
                let (a, b) = (u(), u());
                let noise = (-2.0 * a.ln()).sqrt() * (2.0 * core::f64::consts::PI * b).cos();
                (wave(f64::from(j) - (2000.0 - frac)) + noise).round().clamp(-128.0, 127.0) as i8
            })
            .collect()
    }

    /// The timebase of one INTERP `ratio` with its source window and bin geometry.
    struct MeasRig {
        acq: crate::acq::Acq,
        win: crate::window::Window,
        ratio: u16,
        /// trigger index and length of the INTERP source window
        ti: usize,
        n: usize,
        /// columns per bin and number of bins
        w: usize,
        bins: usize,
    }

    impl MeasRig {
        /// The fw's INTERP ratios are 40, 20, 10 (both channels) and 5 (one channel); 25 is none.
        fn of(ratio: u16) -> Self {
            use crate::acq::{Acq, AcqMode, Depth};
            use crate::window::Window;
            let acq = [[true, true], [true, false]]
                .iter()
                .flat_map(|&ch_on| {
                    Tb::ALL.into_iter().take(8).map(move |tb| Acq {
                        tb,
                        depth: Depth::K4,
                        ch_on,
                        mode: AcqMode::Sample,
                        split: 0,
                        seg_choice: 0,
                        lp: 0,
                    })
                })
                .find(|a| Window::of(a).interp_source().map(|(_, r)| r) == Some(ratio))
                .expect("a timebase of this ratio");
            let win = Window::of(&acq);
            let (src, _) = win.interp_source().unwrap();
            let (ti, n) =
                (crate::trig_align::trig_index(&win, &acq) as usize, src.win_len as usize);
            let w = bin_cols(ratio);
            MeasRig { acq, win, ratio, ti, n, w, bins: SPAN_COLS / w }
        }
    }

    /// Sum, sum of squares and count of the placement error of `with_place` against the truth.
    #[derive(Default)]
    struct PlaceErr {
        sum: f64,
        sq: f64,
        n: usize,
    }

    /// `with_place` of the record `x` (trigger `frac` samples after the rising crossing); its
    /// error against the true placement goes into `pe`, and with `exact` the placement is the
    /// true one.
    fn placed_take(rig: &MeasRig, x: &[i8], frac: f64, exact: bool, pe: &mut PlaceErr) -> EtsPhase {
        use crate::trig_align::{Edge, Take, nominal_skip, phase_of, with_place};
        let edge = Edge { level: 0, falling: false };
        let (win, acq, ratio) = (&rig.win, &rig.acq, rig.ratio);
        let take = Take { x, win, acq, ratio, edge, vectors: true };
        let mut q = with_place(phase_of(&take), &take, 1024);
        if q.ok {
            // x[s] = wave(s - ti + frac): the rising crossing (level 0) at s = ti - frac, `frac`
            // samples before the trigger sample; ets_place: (nominal_skip + vectors) - before x
            // ratio, rounded
            let truth =
                (f64::from(nominal_skip(win, ratio) + 1) - frac * f64::from(ratio) + 0.5).floor();
            pe.sum += f64::from(q.place) - truth;
            pe.sq += (f64::from(q.place) - truth).powi(2);
            pe.n += 1;
            if exact {
                q.place = truth as u16;
            }
        }
        q
    }

    /// The rise of the record's `Timing` (the single capture) and of the ETS points of `h`, each
    /// against `rise`, in samples.
    fn rise_errors(h: &Hold, full: &[i8], ratio: u16, rise: f64) -> (f64, f64) {
        use crate::meas_stream::{LevelHistogram, Thresholds, Timing};
        let pops: Vec<u16> = full.iter().map(|&v| u16::from(v as u8)).collect();
        let mut lv = LevelHistogram::default();
        lv.add(&pops);
        let l2 = Thresholds::of(&lv.finish().unwrap()).unwrap();
        let mut ts = Timing::new(l2);
        ts.add(&crate::meas_stream::kept_codes(&pops));
        let single = ts.finish().rise.mean().unwrap() as f64 / 256.0;
        let mut pts = Vec::new();
        h.ets_points(0, |v| pts.push(v as u8));
        let mut te = Timing::new(l2);
        te.add(&pts);
        let ets = te.finish().rise.mean().map_or(f64::NAN, |m| m as f64 / 256.0 / f64::from(ratio));
        (ets - rise, single - rise)
    }

    /// The run's knobs: `k` hits per trigger-lane bin, the true placement, the records after ready.
    struct MeasPlan {
        k: u16,
        exact: bool,
        post: usize,
    }

    /// One case (rise, ratio) of the run: records until ready, then the errors.
    fn ets_meas_case(
        rig: &MeasRig,
        rise: f64,
        plan: &MeasPlan,
        u: &mut impl FnMut() -> f64,
        pe: &mut PlaceErr,
    ) -> MeasCase {
        let (ratio, w, bins) = (rig.ratio, rig.w, rig.bins);
        let wave = gauss_square_wave(rise);
        let mut h = on();
        let mut hits = std::vec![0u16; bins];
        let (mut errs, mut lock, mut ready) = (Vec::new(), 0, 0);
        for rec in 0..4000 {
            let frac = u();
            let full = noisy_record(&wave, frac, u);
            let x = &full[2000 - rig.ti..2000 - rig.ti + rig.n];
            let q = placed_take(rig, x, frac, plan.exact, pe);
            let fed = h.ets.fed;
            let lk = h.ets_read(0, EtsSrc { x, from: 0 }, ratio, 1024, (run_of(1), q));
            if h.ets.state == EtsState::Timeout {
                hits.fill(0);
            }
            if h.ets.fed != fed {
                for s in 0..x.len() {
                    let c = (s as i32 - 3) * i32::from(ratio) - i32::from(q.place);
                    if (0..SPAN_COLS as i32).contains(&c) {
                        let b = c as usize / w;
                        hits[b] = hits[b].saturating_add(1);
                    }
                }
            }
            if lk && lock == 0 {
                lock = rec + 1;
            }
            if ready == 0 {
                if lock == 0
                    || plan.k > 0 && !(0..bins).all(|b| h.ets_filled(0, b) && hits[b] >= plan.k)
                {
                    continue;
                }
                ready = rec + 1;
            }
            errs.push(rise_errors(&h, &full, ratio, rise));
            if errs.len() == plan.post {
                break;
            }
        }
        assert!(
            ready != 0,
            "rise {rise} ratio {ratio} k {}: never ready {:?}",
            plan.k,
            h.ets_report()
        );
        let rms = |f: fn(&(f64, f64)) -> f64| {
            (errs.iter().map(|p| f(p) * f(p)).sum::<f64>() / errs.len() as f64).sqrt()
        };
        MeasCase {
            rise,
            ratio,
            lock,
            ready,
            ets: errs[0].0,
            single: errs[0].1,
            ets_rms: rms(|p| p.0),
            single_rms: rms(|p| p.1),
        }
    }

    /// Rise-time accuracy of `Timing` over the locked ETS points
    /// against `Timing` over the single record, one run of `seed`. A square wave of
    /// Gaussian-filtered edges (+-50 codes, half period 16.37 samples, asynchronous), 1 code rms
    /// noise, rounded; each record a uniform random trigger phase; the record (4000 samples,
    /// trigger at 2000) gives the levels (Levels2) and the single-capture rise, its source take
    /// (the INTERP window's, `trig_index`) the phase (`phase_of` + `with_place`) and the ETS feed
    /// (`ets_read`) until ready; then `Timing` with that record's levels over `ets_points` (1
    /// column = 1 / ratio sample). The display lane's codes are the measure read's: both are
    /// `meas_stream::code` of the record's FIFO pops (spans.rs `lane_skip`, meas_stream
    /// `Sample for u16`); invert and position act in the analog front end (fe.rs `front_end`)
    /// before both. Ready: Lock and, k > 0, every trigger-lane bin filled with >= k hits since the
    /// clear (the hits counted here as `ets_feed` places them); k = 0 = Lock. `exact`: the
    /// placement skip of a fed record is the true one (the edge's crossing is `frac` samples before
    /// the trigger sample, placed as `ets_place` places it), i.e. bin placement error 0 up to the
    /// column rounding. Also returns the mean and rms placement error of `with_place` against the
    /// true placement (columns) over the phased records.
    fn ets_meas_run(seed: u64, k: u16, exact: bool, post: usize) -> (Vec<MeasCase>, (f64, f64)) {
        let plan = MeasPlan { k, exact, post };
        let mut pe = PlaceErr::default();
        let mut seed = 0x0e75_3ea5_u64 ^ seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let mut u = move || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((seed >> 11) as f64 + 0.5) / (1u64 << 53) as f64
        };
        let mut out = Vec::new();
        for ratio in [5u16, 10, 20, 40] {
            let rig = MeasRig::of(ratio);
            for rise in [1.5f64, 2.5, 4.0] {
                out.push(ets_meas_case(&rig, rise, &plan, &mut u, &mut pe));
            }
        }
        (out, (pe.sum / pe.n.max(1) as f64, (pe.sq / pe.n.max(1) as f64).sqrt()))
    }

    /// The runs' table (one line per case) and the keep-rule counts over the 9 cases of ratios 5,
    /// 10, 20 (40 printed): (ETS rms error at ready <= 10 % of the rise, <= half the single-capture
    /// rms error, mean records to ready <= 2x mean records to Lock).
    fn ets_meas_judge(what: &str, runs: &[Vec<MeasCase>]) -> (u32, u32, u32) {
        let (mut within, mut half, mut recs) = (0, 0, 0);
        for c in 0..runs[0].len() {
            let (rise, ratio) = (runs[0][c].rise, runs[0][c].ratio);
            let col =
                |f: &dyn Fn(&MeasCase) -> f64| runs.iter().map(|r| f(&r[c])).collect::<Vec<f64>>();
            let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
            let rms = |v: &[f64]| (v.iter().map(|x| x * x).sum::<f64>() / v.len() as f64).sqrt();
            let (lk, rd) = (mean(&col(&|t| t.lock as f64)), mean(&col(&|t| t.ready as f64)));
            let (e_ets, e_single) = (rms(&col(&|t| t.ets)), rms(&col(&|t| t.single)));
            std::println!(
                "{what} rise {rise} ratio {ratio}: lock {lk:.1} rec, ready {rd:.1} rec ({:.2}x); ETS rms {e_ets:.3} ({:.1} %), single rms {e_single:.3} ({:.1} %), ETS/single {:.2}",
                rd / lk,
                100.0 * e_ets / rise,
                100.0 * e_single / rise,
                e_ets / e_single
            );
            if ratio != 40 {
                within += u32::from(e_ets <= 0.1 * rise);
                half += u32::from(e_ets <= 0.5 * e_single);
                recs += u32::from(rd <= 2.0 * lk);
            }
        }
        let met = within == 9 && half >= 6 && recs == 9;
        std::println!(
            "{what}: within 10 % {within}/9, <= half the single error {half}/9, ready <= 2x lock {recs}/9 -> {}",
            if met { "KEEP" } else { "fail" }
        );
        (within, half, recs)
    }

    /// Keep rule of the rise-time accuracy, 16 runs: at the first locked record ETS rise error <=
    /// 10 % of the true rise in all 9 cases and <= half the single-capture error in >= 6 of 9
    /// (ratios 5, 10, 20: 25 is no fw INTERP ratio, 40 printed). Result (rms over the runs at
    /// lock): within 10 % 9/9, half 5/9 -> NOT met, no fw change; the 64-record rms after lock
    /// meets it (8/9). A change that makes the first-locked ETS rise meet the rule fails here
    /// (re-open the question), so does an ETS steady-state rise error above 10 %.
    #[test]
    fn ets_meas_d2_rise_keep_rule() {
        let runs: Vec<Vec<MeasCase>> =
            (0..16u64).map(|s| ets_meas_run(s, 0, false, 64).0).collect();
        let (within, half, _) = ets_meas_judge("at lock", &runs);
        for c in 0..runs[0].len() {
            let (rise, ratio) = (runs[0][c].rise, runs[0][c].ratio);
            let steady = runs.iter().map(|r| r[c].ets_rms).sum::<f64>() / runs.len() as f64;
            let single = runs.iter().map(|r| r[c].single_rms).sum::<f64>() / runs.len() as f64;
            std::println!(
                "rise {rise} ratio {ratio}: 64-rec rms ETS {steady:.3} single {single:.3}"
            );
            assert!(
                steady <= 0.1 * rise,
                "rise {rise} ratio {ratio}: ETS steady rise error {steady:.3} > 10 %"
            );
        }
        assert!(
            within < 9 || half < 6,
            "rise keep rule now met at first lock ({within}/9, {half}/9): re-open the question"
        );
    }

    /// Ready variants, 16 runs per variant, judged by `ets_meas_judge`.
    /// Variant 1: ready = Lock + every trigger-lane bin hit >= k times (k = 1, 2, 4), the measured
    /// placement. Variant 2 (variant 1 fails for every k): the same with the true placement
    /// (`exact`, bin placement error 0), at lock (k = 0) and k = 1, 2, 4. Result: variant 1
    /// accuracy met for k = 1, 2, 4 (within 10 % 9/9; half the single error 6/9, 8/9, 9/9) but
    /// records to ready 3.9-5.4x (k 1), 5.8-9.6x (k 2), 10.2-14.3x (k 4) the records to Lock (0/9
    /// <= 2x: filling every residue class is a coupon collection, ~n ln n records for n classes,
    /// Lock allows 3-bin gaps) -> fail for every k. Variant 2: `with_place` placement error against
    /// the truth mean ~0, rms 0.92 columns (noise jitter); with it forced to 0 the at-lock rule is
    /// still 9/9, 5/9 (ratio 5 rise 4: ETS/single 1.14): the first-lock error is the one-hit noisy
    /// bins and the gaps, not the placement -> the rise-time question closes (no trigger-fraction
    /// register). A change that makes a variant 1 variant meet the keep rule fails here (re-open
    /// the ready variants).
    #[test]
    fn ets_meas2_ready_k_keep_rule() {
        let mut d9_met = false;
        for (exact, ks) in [(false, &[1u16, 2, 4][..]), (true, &[0u16, 1, 2, 4][..])] {
            for &k in ks {
                let (mut runs, mut pm, mut pe) = (Vec::new(), 0.0, 0.0);
                for s in 0..16u64 {
                    let (r, (m, e)) = ets_meas_run(s, k, exact, 1);
                    runs.push(r);
                    (pm, pe) = (pm + m / 16.0, pe + e / 16.0);
                }
                let what = std::format!("{} k {k}", if exact { "D10 place exact" } else { "D9" });
                std::println!(
                    "{what}: with_place placement error against the truth mean {pm:+.3} rms {pe:.3} columns"
                );
                let (within, half, recs) = ets_meas_judge(&what, &runs);
                if !exact {
                    d9_met |= within == 9 && half >= 6 && recs == 9;
                }
            }
        }
        assert!(!d9_met, "ready keep rule now met for some k: re-open the ready variants");
    }
}
