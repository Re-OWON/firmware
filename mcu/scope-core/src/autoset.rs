//! The AUTO key: finds range, position, trigger and timebase for an unknown signal. The app applies
//! a Setup, waits for settled measures, calls `Autoset::step` and repeats until `Step::Done`.
//!
//! Per pass, each channel that is on gets the smallest range that holds its signal within
//! `TARGET_DIV` divisions (clipped: 2 ranges up and again; noise: the user's range), its mean at
//! the screen centre. The trigger goes to the channel with edges, else the tallest, at its mean.
//! The timebase shows `MIN_PERIODS` periods of it (none: slower, `TB_DEFAULT` at the end). Last: a
//! channel hidden there, or too slow to count (`Levels`); then two signals are put `apart`.

use crate::acq::{Slope, Sweep, TRIG_HYST, TrigQual, edge_hyst};
use crate::channel::ChannelId;
use crate::fe::{Channel, POS_SPAN, PX_PER_DIV, RANGE_MAX, RANGE_MIN, vdiv_uv};
use crate::setup::Setup;
use crate::timebase::Tb;
use core::num::NonZeroU8;

mod apart;
mod ch_meas;
mod fit;
mod look;
mod settle;
pub use ch_meas::{ChMeas, ch_meas};
pub(crate) use fit::fit_range;
pub use fit::fits;
use look::{FLAT_FIT_RANGES, Look, MAX_LOOKS, Seen};
pub use settle::*;

/// Signal height target in divisions (8 on screen: room for the trigger marker and the readouts).
pub const TARGET_DIV: u64 = 5;
/// Below this peak-to-peak (codes) a channel counts as flat: noise, or a signal too small for its
/// range. A smaller V/div separates the two: a signal grows in codes, noise keeps its few codes.
/// An input without a signal shows less at every range from 50 mV/div on; up to `SMALL_LOOK_RANGE`
/// its noise can be taller (`least_codes`).
pub const FLAT_CODES: u8 = 8;
/// The largest range where a sine of 10 mVpp, the smallest signal AUTO takes, is `FLAT_CODES` tall
/// (20 mV/div).
const SMALL_LOOK_RANGE: u8 = RANGE_MIN + 1;

/// Peak-to-peak (codes) from where on a record at `range`, up to `SMALL_LOOK_RANGE`, shows a
/// signal: that of the trigger hysteresis, which is at least as tall as the noise. At 20 mV/div
/// that is below the 12.5 codes of a sine of 10 mVpp. No range below `RANGE_MIN` makes a signal
/// taller, so there it must be enough for the edge trigger: half of `TRIG_HYST` more is still
/// below 1 division with noise on it.
const fn least_codes(range: u8, bw_limit: bool) -> i16 {
    edge_hyst(range, bw_limit) + if range <= RANGE_MIN { TRIG_HYST / 2 } else { 0 }
}

/// A level this close to the rails counts as clipped (signed codes). The measure levels saturate at
/// +119 / -120 (the same on both channels), not at the ADC's -128..127: a limit of 120 would never
/// flag the top rail. 2 codes margin, still above the +-100 px screen edge a fitted signal stays
/// inside.
pub const CLIP_CODE: i8 = 117;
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
/// Upper bound of passes (each pass = one restart + settle in the app).
pub const MAX_PASSES: u8 = 12;
/// Timebase when no period is found (1 ms/div).
pub const TB_DEFAULT: Tb = Tb::Ms1;

/// The level results of one channel measure that the autoset and the self-cal both judge
/// (`clipped`, `flat`); the mean is relative to the reference the producer names (autoset: the GND
/// marker; self-cal: the screen centre).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LevelSample {
    /// Mean in milli-codes.
    pub mean_milli_code: i32,
    /// Peak-to-peak in codes (record max - min, meas_stream::SignalLevels::pkpk).
    pub p2p: u8,
    /// Top / base level (signed codes; clipping check).
    pub top: i8,
    pub base: i8,
}

impl LevelSample {
    /// A level at or beyond CLIP_CODE on either side.
    pub fn clipped(&self) -> bool {
        self.clipped_at(CLIP_CODE)
    }

    /// A level at or beyond `limit` on either side.
    pub fn clipped_at(&self, limit: i8) -> bool {
        self.top >= limit || self.base <= -limit
    }

    /// No signal: p2p below FLAT_CODES.
    pub fn flat(&self) -> bool {
        self.p2p < FLAT_CODES
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Apply this Setup, let the measures settle, call `step` again.
    Again(Setup),
    /// Final Setup (apply it; autoset ends).
    Done(Setup),
}

/// The passes for the channel that the trigger source's timebase hides, at the timebase of its
/// period or at `TB_SLOW`.
#[derive(Clone, Copy, Debug)]
struct HiddenFit {
    ch: ChannelId,
    /// Timebase of the source: the one AUTO ends with.
    source_tb: Tb,
}

/// The levels a channel showed in records without a period, from GND. A signal slower than
/// the FPGA counter measures is flat in a short record, but at another level in the next one; an
/// open or a grounded input and a rail stay where they are. So does a signal with a period as long
/// as a pass (about 1 s), until one pass waits longer (`UNEVEN_MS`). A record that clips shows
/// the clip level, which is only a bound of its signal: on the clipped side that is the level
/// (a rail that clips at one range and not at the next does not move), the other side of a flat
/// record is unknown (`NO_LO`, `NO_HI`).
/// Or the ends of a signal in the last record that showed its period (`signal`).
#[derive(Clone, Copy, Debug)]
struct Levels {
    /// Lowest and highest level in 1/100 codes, each of the range it was measured at.
    lo_centi_code: i16,
    hi_centi_code: i16,
    lo_range: u8,
    hi_range: u8,
    /// The smallest range measured at without a clip; `NonZeroU8::MAX` = none.
    clean_range: NonZeroU8,
    signal: bool,
}

/// How far (codes) the mean of a constant level may be off (`offset_uv` adds the half code that a
/// record without noise rounds by), each range with its own offset: beyond
/// the band self-cal ends in (`selfcal::tolerance_mc`). A larger offset makes an open input look
/// like a slow signal, which costs AUTO a pass at `TB_SLOW`.
/// HYPOTHESIS: an open input stays within this at every range; its means read at each range after
/// a self-cal would prove it.
const MEAN_CODES: i64 = 2;
/// Peak-to-peak from where on the FPGA counter gives the period of anything faster than a slow
/// signal, such as the hum of an open input: a record this tall without one is a part of it.
const COUNTED_CODES: i32 = 16;
/// Below this peak-to-peak a record may show only a part of a slower signal, and the noise on it
/// (up to `COUNTED_CODES`) as a period: one far shorter than the counter's is noise. In a taller
/// record that swings (`ch_meas`) it is that of a signal in bursts, which the counter averages over
/// the gaps.
const NOISY_CODES: u8 = 2 * COUNTED_CODES as u8;
/// The levels move when they are this far apart (codes of the smaller range of the two) beyond
/// `offset_uv` on both sides: at one range that is `COUNTED_CODES`, and no period was counted.
const MOVE_CODES: i64 = COUNTED_CODES as i64 - 2 * MEAN_CODES - 1;
/// The lowest / highest level of a flat record that clipped on the other side: none. Never scaled
/// by a range: at 10 mV/div `i16::MAX` is 131 mV, below the level of a later record.
const NO_LO: i16 = i16::MAX;
const NO_HI: i16 = i16::MIN;

impl Levels {
    /// The levels of the record `cm` measured at `range` with the GND marker at `pos`, which clips
    /// at `limit`.
    fn of(cm: &ChMeas, range: u8, pos: i32, limit: i8) -> Levels {
        let (top, base) = (cm.level.top >= limit, cm.level.base <= -limit);
        let clean_range = NonZeroU8::new(range).filter(|_| !(top || base));
        let ends = Levels {
            clean_range: clean_range.unwrap_or(NonZeroU8::MAX),
            signal: false,
            ..Levels::of_signal(cm, range, pos)
        };
        if i32::from(cm.level.p2p) >= COUNTED_CODES {
            return ends;
        }
        let mean = (cm.level.mean_milli_code / 10).clamp(i32::from(i16::MIN), i32::from(i16::MAX));
        Levels {
            lo_centi_code: if top { NO_LO } else { mean as i16 },
            hi_centi_code: if base { NO_HI } else { mean as i16 },
            ..ends
        }
    }

    /// The lowest and the highest point, noise included, of the signal in the record `cm`, which
    /// does not clip, measured at `range` with the GND marker at `pos`.
    fn of_signal(cm: &ChMeas, range: u8, pos: i32) -> Levels {
        let lo = i32::from(cm.min) - pos;
        // 100 times the most codes from GND, 128 + `POS_SPAN`, fit
        let centi_code = |code: i32| (100 * code) as i16;
        Levels {
            lo_centi_code: centi_code(lo),
            hi_centi_code: centi_code(lo + i32::from(cm.level.p2p)),
            lo_range: range,
            hi_range: range,
            clean_range: NonZeroU8::new(range).unwrap_or(NonZeroU8::MAX),
            signal: true,
        }
    }

    /// These levels and those of the record `new`; of two levels the one that is further
    /// out by more than the offset of its range.
    fn with(mut self, new: Levels) -> Levels {
        let lo = |l: &Levels| match l.lo_centi_code {
            NO_LO => i64::MAX,
            code => level_uv(code, l.lo_range) + offset_uv(l.lo_range),
        };
        let hi = |l: &Levels| match l.hi_centi_code {
            NO_HI => i64::MIN,
            code => level_uv(code, l.hi_range) - offset_uv(l.hi_range),
        };
        if lo(&new) < lo(&self) {
            (self.lo_centi_code, self.lo_range) = (new.lo_centi_code, new.lo_range);
        }
        if hi(&new) > hi(&self) {
            (self.hi_centi_code, self.hi_range) = (new.hi_centi_code, new.hi_range);
        }
        self.clean_range = self.clean_range.min(new.clean_range);
        self
    }

    /// The lowest and the highest level in uV, both the one the records showed when they showed
    /// no other.
    fn ends_uv(&self) -> (i64, i64) {
        let lo = level_uv(self.lo_centi_code, self.lo_range);
        let hi = level_uv(self.hi_centi_code, self.hi_range);
        match (self.lo_centi_code, self.hi_centi_code) {
            (NO_LO, _) => (hi, hi),
            (_, NO_HI) => (lo, lo),
            _ => (lo, hi),
        }
    }

    fn mid_uv(&self) -> i64 {
        let (lo, hi) = self.ends_uv();
        lo.midpoint(hi)
    }

    /// Position (px of the GND marker) that puts their middle at the screen centre at `range`,
    /// clamped to the position span.
    fn centre_pos(&self, range: u8) -> i32 {
        let span = i64::from(POS_SPAN);
        (-self.mid_uv() / code_uv(range)).clamp(-span, span) as i32
    }

    /// A level `FLAT_CODES` or more beyond zero, which no open or grounded input has. A slow signal
    /// around GND is `COUNTED_CODES` or more away from it half a period later, so its levels move.
    fn off_gnd(&self) -> bool {
        let centi_code = 100 * i16::from(FLAT_CODES);
        self.lo_centi_code <= -centi_code || self.hi_centi_code >= centi_code
    }

    /// The levels are further apart than the offsets of their ranges explain.
    fn move_apart(&self) -> bool {
        let off_uv = offset_uv(self.lo_range) + offset_uv(self.hi_range);
        let (lo, hi) = self.ends_uv();
        hi - lo - off_uv >= MOVE_CODES * code_uv(self.lo_range.min(self.hi_range))
    }
}

/// A level in 1/100 codes of `range` in uV.
fn level_uv(centi_code: i16, range: u8) -> i64 {
    i64::from(centi_code) * code_uv(range) / 100
}

/// One code at `range` in uV.
fn code_uv(range: u8) -> i64 {
    i64::from(vdiv_uv(range)) / i64::from(PX_PER_DIV)
}

/// A signal whose period is about the time of a pass (`fresh_ms`, 950 ms at a fast timebase) is at
/// one level in every pass, as a rail is. One pass waits this much longer (ms), half of that
/// period: it meets the signal at the other side of its mean. A signal that this longer pass meets
/// at the same level again (0.7 Hz, 1.4 Hz) moves between the other passes.
const UNEVEN_MS: u32 = 475;

/// How far the mean of a constant level at `range` may be off in uV.
fn offset_uv(range: u8) -> i64 {
    (2 * MEAN_CODES + 1) * code_uv(range) / 2
}

/// What a channel's new range asks of the next pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refit {
    /// Nothing: the range is the one it was measured at, or the one a look started from.
    Settled,
    /// A look: to be measured, at whatever timebase the source gets.
    Look,
    /// A look closer than the last one: the same, at the timebase of the last one when that is
    /// `TB_FAST` or faster, as a slower one can sample a fast tone flat.
    CloserLook,
    /// Another range: to be measured before the timebase is judged.
    Range,
}

impl Refit {
    /// The next pass has the timebase `tb` of this one, whatever the source shows.
    fn keeps_tb(self, tb: Tb) -> bool {
        self == Refit::Range || self == Refit::CloserLook && tb <= TB_FAST
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Autoset {
    pass: u8,
    /// Where the search for a period goes on after passes at a faster timebase (the look at
    /// `TB_FAST`, the period of the noise); None = from the timebase of the pass.
    resume_tb: Option<Tb>,
    /// Clip limit of the running pass (`set_top_code`); None = CLIP_CODE.
    clip: Option<i8>,
    /// Per channel: up to `SMALL_LOOK_RANGE` the counter counts the noise, as a record that would
    /// show its period did not, or was too low for a signal.
    counts_noise: [bool; 2],
    /// Per channel: a record that shows its period confirmed the range it has.
    fitted: [bool; 2],
    /// Per channel: the smallest range left for its signal (`fit_from`).
    least_range: [u8; 2],
    look: [Look; 2],
    /// Per channel: those of its records without a period, or of its signal (`Levels::signal`).
    levels: [Option<Levels>; 2],
    /// Set while the hidden channel is fitted; everything else is final then.
    hidden_fit: Option<HiddenFit>,
    /// The number of passes judged before the one that waits `UNEVEN_MS` longer.
    uneven_after: Option<NonZeroU8>,
}

impl Autoset {
    pub fn new() -> Autoset {
        Autoset::default()
    }

    /// The code the front end's ADC halves reach (`Fe::top_code` of the pass's start): the clip
    /// limit becomes 2 codes below it, at most CLIP_CODE. A one-channel record with the halves
    /// trim ends below the rail CLIP_CODE assumes.
    pub fn set_top_code(&mut self, top: i16) {
        self.clip = Some((top - 2).clamp(0, i16::from(CLIP_CODE)) as i8);
    }

    /// The Setup the first pass measures with: the user's channels and ranges, Auto sweep (records
    /// without a trigger). Also an edge trigger without holdoff: a pulse, runt or serial trigger
    /// finds nothing in a plain signal and a long holdoff hides edges, so every pass and the Setup
    /// AUTO ends with carry them.
    pub fn begin(user: &Setup) -> Setup {
        let mut s = *user;
        s.trig_qual = TrigQual::EDGE;
        s.sweep = Sweep::Auto;
        s.h_pos_ps = 0;
        // A slow user timebase would make the first pass wait minutes; the no-edge search goes
        // slower.
        s.tb = s.tb.min(TB_DEFAULT);
        s
    }

    /// Time (ms) the pass that applies `s` waits before its measures are read.
    pub fn pass_ms(&self, s: &Setup) -> u32 {
        let uneven = self.uneven_after.is_some_and(|after| after.get() == self.pass);
        fresh_ms(s).saturating_add(if uneven { UNEVEN_MS } else { 0 })
    }

    /// The source is final in `n`: true = the other channel `ch` needs another pass, at the
    /// timebase `own_tb` that shows its signal or, `beside_signal`, a longer time after this one.
    fn last_look(
        &mut self,
        ch: ChannelId,
        own_tb: Option<Tb>,
        beside_signal: bool,
        n: &mut Setup,
    ) -> bool {
        let Some(own_tb) = own_tb else {
            return beside_signal && self.uneven_look(ch, &mut n.ch[ch.index()]);
        };
        self.hidden_fit = Some(HiddenFit { ch, source_tb: n.tb });
        n.tb = own_tb;
        true
    }

    /// Once per AUTO, before it ends: true = channel `ch`, final as `fitted`, stayed at one level
    /// off GND, and gets a look that waits longer. It has the smallest range measured at, where
    /// the level on the other side of GND is the most codes away.
    fn uneven_look(&mut self, ch: ChannelId, fitted: &mut Channel) -> bool {
        let c = ch.index();
        let Some(levels) = self.still(ch).filter(|l| l.off_gnd() && self.uneven_after.is_none())
        else {
            return false;
        };
        self.uneven_after = NonZeroU8::new(self.pass);
        self.look[c] = Look { taken: MAX_LOOKS, from: Some(fitted.range) };
        // none that did not clip: the range fitted
        let range = Some(levels.clean_range.get()).filter(|r| *r <= RANGE_MAX);
        let range = range.unwrap_or(fitted.range);
        (fitted.range, fitted.pos) = (range, levels.centre_pos(range));
        true
    }

    /// The measure `cm` of channel `ch` at Setup `s` as the passes judge it: up to
    /// `SMALL_LOOK_RANGE` one below `least_codes` is that of a flat input, its period that of the
    /// noise. A taller one has the period its record shows, as the counter can count the noise on
    /// it. A counter period that the record does not show (too long for it, or perhaps an alias)
    /// is looked at first: noise only makes the counter's shorter, so a record with a shorter one
    /// yet shows the noise on a part of a slower signal.
    fn or_noise(&mut self, s: &Setup, ch: ChannelId, cm: ChMeas) -> ChMeas {
        let c = ch.index();
        if !cm.noise_counts(s, ch) {
            return cm;
        }
        let tall = i16::from(cm.level.p2p) >= least_codes(s.ch[c].range, s.bw_limit[c]);
        let own = ChMeas { period_ps: cm.record_ps, hidden: false, ..cm };
        let sampled = cm.sampled(s);
        if tall && (!cm.hidden || sampled && own.period_ps > cm.period_ps) {
            return own;
        }
        // the record would show the period of the counter, if a signal had it
        let record_ps = u64::from(s.depth.samples()) * s.acq().derive().sample_ps();
        let held = cm.period_ps.is_some_and(|counted| MIN_PERIODS * counted <= record_ps);
        let shown = cm.hidden_until(s.tb).is_none() || held && (s.tb <= TB_FAST || sampled);
        if !(shown || self.counts_noise[c]) {
            return cm;
        }
        if cm.period_ps.is_some() && !self.counts_noise[c] {
            self.counts_noise[c] = true;
            // the noise chose the timebases up to here
            self.resume_tb = Some(TB_DEFAULT);
        }
        if tall {
            return own;
        }
        ChMeas { level: LevelSample { p2p: 0, ..cm.level }, period_ps: None, ..own }
    }

    /// One pass: `s` = the Setup the measures `m` were taken with (None = channel off / no result).
    pub fn step(&mut self, s: &Setup, m: [Option<ChMeas>; 2]) -> Step {
        self.pass += 1;
        let m = ChannelId::each(|ch| m[ch.index()].map(|cm| self.or_noise(s, ch, cm)));
        if let Some(h) = self.hidden_fit {
            return self.step_hidden(s, m[h.ch.index()], h);
        }
        let mut n = *s;
        let mut refit = [Refit::Settled; 2];
        // V/div of channel `c`'s range when `m` was taken
        let old_vdiv = |c: usize| u64::from(vdiv_uv(s.ch[c].range.clamp(RANGE_MIN, RANGE_MAX)));
        let periodic = [0, 1].map(|c| s.ch[c].on && m[c].is_some_and(|cm| cm.periodic()));
        let seen = ChannelId::each(|ch| self.look[ch.index()].seen(s, ch, m[ch.index()]));
        // Beside a channel with a period: a signal too slow for the counter, fitted last.
        let mut slow = [false; 2];
        for ch in [ChannelId::Ch1, ChannelId::Ch2] {
            let c = ch.index();
            let Some(cm) = m[c].filter(|_| s.ch[c].on) else { continue };
            if periodic[c] {
                self.levels[c] = self.levels[c].filter(|l| l.signal);
            } else {
                slow[c] = self.levels_move(s, ch, &cm) && periodic[ch.other().index()];
            }
            if slow[c] {
                self.look[c].from = None;
                self.fitted[c] = false;
                (n.ch[c], refit[c]) = self.fit_slow_beside(s, ch, &cm);
            } else if periodic[ch.other().index()] && self.look_again(ch, &cm)
                || self.look_waits(s, ch, &cm, &seen)
            {
                refit[c] = Refit::Look;
            } else {
                (n.ch[c], refit[c]) = self.fit_channel(s, ch, &cm, Seen::one_look(&seen, ch));
            }
        }
        // Trigger source: a channel with edges first, before all one with a period that is not that
        // of noise, then one that needed no closer look (the hum of an open input does), then the
        // taller signal in divisions at the new ranges; a tie keeps CH1.
        let rank = |c: usize| {
            m[c].filter(|cm| s.ch[c].on && (cm.hidden || !cm.level.flat())).map(|cm| {
                (
                    u8::from(periodic[c]) + u8::from(cm.period_ps.is_some()),
                    self.look[c].taken == 0,
                    u64::from(cm.level.p2p) * old_vdiv(c) / u64::from(vdiv_uv(n.ch[c].range)),
                )
            })
        };
        let src = match (rank(0), rank(1)) {
            (Some(a), Some(b)) if b > a => ChannelId::Ch2,
            (None, Some(_)) => ChannelId::Ch2,
            (Some(_), _) => ChannelId::Ch1,
            // no signal: the user's source, unless only the other channel is on
            (None, None) => {
                let user = s.trig_source;
                let other = user.other();
                if s.ch[user.index()].on || !s.ch[other.index()].on { user } else { other }
            }
        };
        n.trig_source = src;
        // from the new GND marker: the mean is at -pos (centred)
        n.trig_level_px = match m[src.index()] {
            Some(cm) if s.ch[src.index()].on => cm.trig_level_px(s, &n, src),
            _ => 0,
        };
        let src = src.index();
        n.slope = Slope::Rising;
        n.sweep = Sweep::Auto;
        n.trig_ac = false;
        n.h_pos_ps = 0;
        // Timebase from the source's period once its range is final (a re-ranged pass repeats).
        let mut again = refit != [Refit::Settled; 2];
        if !refit.iter().any(|r| r.keeps_tb(s.tb)) {
            if let Some(cm) = m[src].filter(|_| s.ch[src].on) {
                let (tb, moves) = self.next_tb(s.tb, &self.noise_waits(s, n.trig_source, cm));
                // a look at the end of the search stays at its timebase
                if moves || !again {
                    again |= moves && tb != s.tb;
                    n.tb = tb;
                }
            }
        }
        if again {
            if self.pass < MAX_PASSES {
                return Step::Again(n);
            }
            // no pass left: a search stands at a timebase that shows nothing
            if m[src].is_some_and(|cm| cm.period_ps.is_none()) {
                n.tb = TB_DEFAULT;
            }
        } else if self.pass < MAX_PASSES {
            let ch = n.trig_source.other();
            let own_tb = m[ch.index()].filter(|_| s.ch[ch.index()].on).and_then(|cm| {
                let hidden = cm.hidden_until(s.tb).filter(|_| !self.fitted[ch.index()]);
                hidden.or(slow[ch.index()].then_some(TB_SLOW))
            });
            if self.last_look(ch, own_tb, periodic[n.trig_source.index()], &mut n) {
                return Step::Again(n);
            }
        }
        self.done(n)
    }

    /// A pass at the timebase for the hidden channel, measured as `m`: only its range and position
    /// change. The source's timebase comes back when they are final or no pass is left (the
    /// channel then keeps the range the last pass chose).
    fn step_hidden(&mut self, s: &Setup, m: Option<ChMeas>, h: HiddenFit) -> Step {
        let mut n = *s;
        if let Some(cm) = m {
            let c = h.ch.index();
            let slow = !cm.hidden && self.still(h.ch).is_some() && self.levels_move(s, h.ch, &cm);
            let refit;
            (n.ch[c], refit) = if slow {
                self.fit_slow(s, h.ch, &cm)
            } else {
                self.fit_channel(s, h.ch, &cm, true)
            };
            // the counter reads another period than before: judged at that timebase
            n.tb = cm.hidden_until(s.tb).unwrap_or(s.tb);
            if (refit, n.tb) != (Refit::Settled, s.tb) && self.pass < MAX_PASSES {
                return Step::Again(n);
            }
        }
        n.tb = h.source_tb;
        self.done(n)
    }

    /// After a look that shows channel `c` flat but off GND, so no open input: true = one more at
    /// the same range, as a slow signal leaves that level and a rail does not. The last one waits
    /// longer (`UNEVEN_MS`).
    fn look_again(&mut self, ch: ChannelId, cm: &ChMeas) -> bool {
        let look = &mut self.look[ch.index()];
        let again = look.from.is_some()
            && !cm.periodic()
            && cm.level.flat()
            && cm.off_gnd()
            && look.taken < MAX_LOOKS
            && self.pass < MAX_PASSES;
        look.taken += u8::from(again);
        if again && look.taken == MAX_LOOKS && self.uneven_after.is_none() {
            self.uneven_after = NonZeroU8::new(self.pass);
        }
        again
    }

    /// While no source shows its period (`seen`): true = the look at channel `ch`, measured as `cm`
    /// at Setup `s`, goes on at the same range until `TB_DEFAULT`. A shorter record of a small
    /// signal shows its noise only, and the counter does not see the signal or counts the noise.
    fn look_waits(&mut self, s: &Setup, ch: ChannelId, cm: &ChMeas, seen: &[Seen; 2]) -> bool {
        let c = ch.index();
        let other = seen[ch.other().index()];
        let waits = !(seen[c].real || other.shown)
            && self.look[c].from.is_some()
            && s.ch[c].range <= SMALL_LOOK_RANGE
            && s.tb < TB_DEFAULT
            && (cm.level.flat() || cm.hidden_until(s.tb).is_some())
            && self.pass < MAX_PASSES;
        if waits && !other.found {
            self.resume_tb = Some(TB_DEFAULT);
        }
        waits
    }

    /// Adds the levels of `cm`, channel `ch` at Setup `s`; true = they move from record to record.
    fn levels_move(&mut self, s: &Setup, ch: ChannelId, cm: &ChMeas) -> bool {
        let old = s.ch[ch.index()];
        let range = old.range.clamp(RANGE_MIN, RANGE_MAX);
        let new = Levels::of(cm, range, old.pos, self.clip.unwrap_or(CLIP_CODE));
        let levels = self.still(ch).map_or(new, |l| l.with(new));
        self.levels[ch.index()].insert(levels).move_apart()
    }

    /// The levels of channel `ch` in its records without a period.
    fn still(&self, ch: ChannelId) -> Option<Levels> {
        self.levels[ch.index()].filter(|l| !l.signal)
    }

    /// `fit_slow` beside a channel with a period. The pass at `TB_SLOW` comes last and measures a
    /// slow signal again, but where the counter counts the noise it can be a fast one of which the
    /// record `cm` shows no period: that is looked at first, taller at a smaller range.
    fn fit_slow_beside(&self, s: &Setup, ch: ChannelId, cm: &ChMeas) -> (Channel, Refit) {
        let (n, _) = self.fit_slow(s, ch, cm);
        let look = n.range < s.ch[ch.index()].range && cm.noise_counts(s, ch);
        (n, if look { Refit::Look } else { Refit::Settled })
    }

    /// Channel `ch` with the range and position for all levels a slow signal showed, `cm` at Setup
    /// `s` the last of them; to be measured again only when that one clips.
    fn fit_slow(&self, s: &Setup, ch: ChannelId, cm: &ChMeas) -> (Channel, Refit) {
        let mut n = s.ch[ch.index()];
        let Some(l) = self.levels[ch.index()] else { return (n, Refit::Settled) };
        let range = n.range.clamp(RANGE_MIN, RANGE_MAX);
        n.range = fit_range(l.ends_uv().1.abs_diff(l.ends_uv().0), l.mid_uv().unsigned_abs());
        let mut refit = Refit::Settled;
        if cm.level.clipped_at(self.clip.unwrap_or(CLIP_CODE)) && range < RANGE_MAX {
            n.range = n.range.max(range + 2).min(RANGE_MAX);
            refit = Refit::Range;
        }
        n.pos = l.centre_pos(n.range);
        (n, refit)
    }

    /// Channel `ch` with the range and position for its signal, measured as `cm` at Setup `s`:
    /// unchanged when the record hides the signal, 2 ranges up when it clips, back at the range the
    /// look started from when the look shows only noise. `beside_signal`, where each pass is one
    /// more for the other channel, one look must do: the closest one, at GND as the offset of a
    /// large range is many divisions there, and the one that fits the flat record when it clips.
    fn fit_channel(
        &mut self,
        s: &Setup,
        ch: ChannelId,
        cm: &ChMeas,
        beside_signal: bool,
    ) -> (Channel, Refit) {
        let c = ch.index();
        let mut n = s.ch[c];
        let range = n.range.clamp(RANGE_MIN, RANGE_MAX);
        let hidden = cm.hidden_until(s.tb).is_some();
        if let (true, Some(from)) = (hidden, self.look[c].from) {
            // The counter alone saw the signal. The first look is repeated at a timebase that shows
            // it; a later one waits for that timebase, as the other channel may set another. After
            // the last pass none comes: the range of the look was fitted to no signal.
            if self.look[c].taken == 1 || self.pass >= MAX_PASSES {
                self.look[c].from = None;
                (n.range, n.pos) = (from, 0);
            }
            return (n, Refit::Settled);
        }
        let clipped = cm.level.clipped_at(self.clip.unwrap_or(CLIP_CODE));
        if clipped {
            self.levels[c] = self.still(ch);
        }
        if clipped && range < RANGE_MAX {
            n.pos = 0;
            self.fitted[c] = false;
            // The closest look: a signal that fits the flat record is next.
            if let (Some(from), SMALL_LOOK_RANGE) = (self.look[c].from, range) {
                n.range = from.saturating_sub(FLAT_FIT_RANGES).max(range + 1);
                return (n, Refit::Look);
            }
            // The flat record held a part of a slow signal: its height is still unknown. Back at
            // the range before the look, and measured there at the timebase of the period. After
            // a closer look, which a flat one at a larger range led to, that is a few ranges up.
            if let Some(from) = self.look[c].from.take() {
                if self.look[c].taken == 1 || cm.period_ps.is_none() {
                    n.range = from;
                    let refit = if cm.period_ps.is_some() { Refit::Look } else { Refit::Settled };
                    return (n, refit);
                }
                self.look[c].taken = MAX_LOOKS;
            }
            n.range = (range + 2).min(RANGE_MAX);
            return (n, Refit::Range);
        }
        if hidden {
            return (n, Refit::Settled); // judged at a timebase that shows the signal
        }
        if cm.period_ps.is_some() && !(clipped || cm.level.flat()) {
            self.levels[c] = Some(Levels::of_signal(cm, range, s.ch[c].pos));
        }
        let vdiv = u64::from(vdiv_uv(range));
        // The range also keeps the offset on screen (else small AC on a large DC oscillates).
        let mean_uv =
            i64::from(cm.level.mean_milli_code).unsigned_abs() * vdiv / PX_PER_DIV as u64 / 1000;
        let vpp_uv = u64::from(cm.level.p2p) * vdiv / PX_PER_DIV as u64;
        let fit = self.fit_from(ch, range, clipped, vpp_uv, mean_uv);
        // A flat channel with an offset zooms in to the offset's range (a small ripple on a rail
        // shows up there and is fitted next pass); one at GND keeps its range or is looked at.
        let noise = cm.level.flat() && cm.at_gnd() && fits(0, mean_uv, range);
        // a record of 0 codes can hide a signal of up to 1 code
        let look = fit_range(vpp_uv.max(vdiv / PX_PER_DIV as u64), mean_uv);
        let from = self.look[c].from.take();
        // above that range a flat look leaves a sine of 10 mVpp possible
        let closer = from.is_some() && noise && range > SMALL_LOOK_RANGE;
        if from.is_some() && !closer {
            self.look[c].taken = MAX_LOOKS;
        }
        let refit;
        (n.range, refit) = match from {
            _ if noise
                && look < range
                && self.look[c].taken < MAX_LOOKS
                && self.pass < MAX_PASSES =>
            {
                let taken = (self.look[c].taken + 1).min(MAX_LOOKS);
                self.look[c] = Look { taken, from: from.or(Some(range)) };
                (look, if closer && !beside_signal { Refit::CloserLook } else { Refit::Look })
            }
            Some(from) if cm.level.flat() => (from, Refit::Settled),
            _ if noise || fit == range => (range, Refit::Settled),
            _ => {
                // Noise can be as tall as a small signal: the smaller range tells them apart.
                if fit < range && !cm.level.flat() && cm.noise_counts(s, ch) {
                    self.look[c] = Look { taken: MAX_LOOKS, from: from.or(Some(range)) };
                }
                (fit, Refit::Range)
            }
        };
        n.pos = centre_pos(cm.level.mean_milli_code, vdiv, u64::from(vdiv_uv(n.range)));
        self.fitted[c] = cm.period_ps.is_some() && n.range == range;
        let looks = noise && self.look[c].from.is_some();
        if looks && beside_signal && !cm.off_gnd() && n.range > SMALL_LOOK_RANGE {
            (n.range, n.pos) = (SMALL_LOOK_RANGE, 0);
        }
        (n, refit)
    }

    /// The measure `cm` of the source `ch` at Setup `s`: without a period that may be that of the
    /// noise while a slower timebase is still to be looked at.
    fn noise_waits(&self, s: &Setup, ch: ChannelId, cm: ChMeas) -> ChMeas {
        let waits = !cm.real(s, ch) && self.resume_tb.is_some_and(|resume| resume > s.tb);
        ChMeas { period_ps: cm.period_ps.filter(|_| !waits), ..cm }
    }

    /// The timebase after a pass at `tb` that measured the source as `cm`; true = it is fitted or
    /// still searching: a changed one measures again.
    #[inline(always)]
    fn next_tb(&mut self, tb: Tb, cm: &ChMeas) -> (Tb, bool) {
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

/// A mean of `mean_milli_code` (measured at `vdiv_old`) in screen px at `vdiv_new`, truncated.
fn mean_px(mean_milli_code: i32, vdiv_old: u64, vdiv_new: u64) -> i64 {
    i64::from(mean_milli_code) * vdiv_old as i64 / vdiv_new as i64 / 1000
}

/// Position (px of the GND marker) that puts a mean of `mean_milli_code` (measured at `vdiv_old`)
/// at screen centre at `vdiv_new`, clamped to the position span.
pub fn centre_pos(mean_milli_code: i32, vdiv_old: u64, vdiv_new: u64) -> i32 {
    let px = mean_px(mean_milli_code, vdiv_old, vdiv_new);
    (-px).clamp(-i64::from(POS_SPAN), i64::from(POS_SPAN)) as i32
}

/// Fastest timebase whose 12 divisions hold at least MIN_PERIODS periods of `period_ps`.
pub fn fit_tb(period_ps: u64) -> Tb {
    Tb::ALL
        .into_iter()
        .find(|tb| u64::from(crate::window::DIVS) * tb.ns() * 1000 >= MIN_PERIODS * period_ps)
        .unwrap_or(Tb::SLOWEST)
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use crate::fe::VDIV_UV;

    mod replay;

    /// The way back of the flat look (`resume_tb`) ends with a pass that finds a period: a later
    /// pass without one searches on from its own timebase, not from the flat pass's.
    #[test]
    fn a_period_ends_the_resume_of_the_flat_look() {
        let mut a = Autoset::new();
        a.pass = 1;
        assert_eq!(a.next_tb(TB_DEFAULT, &sine(0, 0, None)), (TB_FAST, true));
        a.pass = 2;
        assert!(a.next_tb(TB_FAST, &sine(60, 0, Some(1_000_000))).1);
        assert_eq!(a.next_tb(Tb::Us2, &sine(60, 0, None)), (Tb::Us20, true));
    }

    fn sine(p2p: u8, mean_mc: i32, period_ps: Option<u64>) -> ChMeas {
        let half = (p2p / 2) as i8;
        ChMeas {
            level: LevelSample { p2p, top: half, base: -half, mean_milli_code: mean_mc },
            min: -half,
            period_ps,
            record_ps: period_ps,
            hidden: false,
        }
    }

    /// A clipping ADC view of a sine of `vpp_uv` around `dc_uv` at Setup `s` channel 0 (measure
    /// levels saturate at the ADC rails, +119 / -120).
    fn adc_view(s: &Setup, dc_uv: i64, vpp_uv: i64, period_ps: u64) -> ChMeas {
        adc_view_rails(s, dc_uv, vpp_uv, period_ps, (-120, 119))
    }

    /// `adc_view` with the measure levels saturating at `rails` (low, high).
    fn adc_view_rails(
        s: &Setup,
        dc_uv: i64,
        vpp_uv: i64,
        period_ps: u64,
        rails: (i64, i64),
    ) -> ChMeas {
        let vdiv = i64::from(VDIV_UV[s.ch[0].range as usize]);
        let pos = i64::from(s.ch[0].pos);
        let raw = |uv: i64| (uv * i64::from(PX_PER_DIV) / vdiv + pos).clamp(rails.0, rails.1);
        let (top, base) = (raw(dc_uv + vpp_uv / 2), raw(dc_uv - vpp_uv / 2));
        let mean_raw = (top + base) / 2;
        let period_ps = (top - base >= i64::from(FLAT_CODES)).then_some(period_ps);
        ChMeas {
            level: LevelSample {
                p2p: (top - base) as u8,
                top: top as i8,
                base: base as i8,
                mean_milli_code: ((mean_raw - pos) * 1000) as i32,
            },
            min: base as i8,
            period_ps,
            record_ps: period_ps,
            hidden: false,
        }
    }

    #[test]
    fn small_ac_on_large_dc_converges_on_screen() {
        // 2 V DC + 0.4 Vpp at 1 V/div; 5 V rail + 1 Vpp ripple; 1 Vpp on +1 V from 200 mV/div pos 0
        // (its top sits at the +119 rail, which a clip limit of 120 would not flag: AUTO would end
        // at 200 mV/div with the signal off screen).
        let r200 = VDIV_UV.iter().position(|&v| v == 200_000).unwrap() as u8;
        let def = Setup::default().ch[0].range;
        for (dc, vpp, r0) in [
            (2_000_000i64, 400_000i64, def),
            (5_000_000, 1_000_000, def),
            (1_000_000, 1_000_000, r200),
        ] {
            let mut a = Autoset::new();
            let mut u = Setup::default();
            u.ch[0].range = r0;
            u.tb = fit_tb(1_000_000_000); // as on the unit: no timebase change gives the extra pass
            let mut s = Autoset::begin(&u);
            s.ch[1].on = false;
            let mut done = None;
            for _ in 0..MAX_PASSES {
                let m = adc_view(&s, dc, vpp, 1_000_000_000);
                match a.step(&s, [Some(m), None]) {
                    Step::Again(n) => s = n,
                    Step::Done(n) => {
                        done = Some((n, a.pass));
                        break;
                    }
                }
            }
            let (n, passes) = done.expect("bounded");
            assert!(passes < MAX_PASSES, "dc {dc} hit MAX_PASSES");
            let v = adc_view(&n, dc, vpp, 1_000_000_000);
            assert!(v.level.top < CLIP_CODE && v.level.base > -CLIP_CODE, "dc {dc} clipped {v:?}");
            assert!(
                v.level.top <= 4 * PX_PER_DIV as i8 && v.level.base >= -4 * PX_PER_DIV as i8,
                "dc {dc} off screen {v:?}"
            );
            assert_eq!(n.tb, fit_tb(1_000_000_000), "dc {} passes {} {:?}", dc, passes, n.ch[0]);
        }
    }

    /// One channel on with the halves trim: the measure levels end at +-115 (`Fe::top_code`),
    /// below CLIP_CODE. A 100 codes p2p on 140 codes of DC peaks at 190: seen as top 115 it would
    /// pass for no clip and the pass would end with the top flattened at the rail (trace top 115,
    /// off screen); the clip limit from the top code steps the range up.
    #[test]
    fn a_peak_beyond_a_low_rail_is_clipped_by_the_top_code() {
        {
            let mut u = Setup::default();
            u.ch[1].on = false;
            u.tb = fit_tb(1_000_000_000);
            let mut s = Autoset::begin(&u);
            let code_uv = i64::from(VDIV_UV[s.ch[0].range as usize]) / i64::from(PX_PER_DIV);
            let (dc, vpp) = (140 * code_uv, 100 * code_uv);
            let mut a = Autoset::new();
            a.set_top_code(115);
            let mut done = None;
            for _ in 0..MAX_PASSES {
                let m = adc_view_rails(&s, dc, vpp, 1_000_000_000, (-115, 115));
                match a.step(&s, [Some(m), None]) {
                    Step::Again(n) => s = n,
                    Step::Done(n) => {
                        done = Some(n);
                        break;
                    }
                }
            }
            let v = adc_view_rails(&done.expect("bounded"), dc, vpp, 1_000_000_000, (-115, 115));
            let on_screen =
                v.level.top <= 4 * PX_PER_DIV as i8 && v.level.base >= -4 * PX_PER_DIV as i8;
            assert!(on_screen && v.level.top < 113, "{v:?}");
        }
    }

    #[test]
    fn clip_limit_from_the_top_code() {
        let at = |top: i16| {
            let mut a = Autoset::new();
            a.set_top_code(top);
            a.clip
        };
        assert_eq!(
            [at(115), at(119), at(124), at(127)],
            [Some(113), Some(117), Some(117), Some(117)]
        );
        let l = LevelSample { mean_milli_code: 0, p2p: 0, top: 113, base: 113 };
        assert!(l.clipped_at(113) && !l.clipped());
    }

    #[test]
    fn ch_meas_counts_from_the_gnd_marker() {
        // mean relative to the GND marker: record mean 30 codes, trace at +10 -> 20 codes above
        // GND; p2p = max - min.
        let mut s = Setup::default();
        s.ch[0].pos = 10;
        let l = crate::meas_stream::SignalLevels {
            n: 600,
            min: 10,
            max: 50,
            top: 50,
            base: 10,
            sum: 600 * 30,
            sq: 0,
            tone: None,
        };
        let u = crate::measure::Update {
            levels: l,
            timing: None,
            run_mean: None,
            stats: Default::default(),
        };
        let c = ch_meas(&u, &s, ChannelId::Ch1);
        assert_eq!(
            (c.level.p2p, c.level.top, c.level.base, c.level.mean_milli_code, c.period_ps),
            (40, 50, 10, 20_000, None)
        );
        // settle: never below 3 updates + 1, grows with the record time at slow timebases.
        s.tb = Tb::Ns5;
        assert_eq!(settle_ms(&s), 400);
        let mut slow = s;
        slow.tb = TB_NO_EDGE_MAX;
        let rec = slow.acq().record_ms();
        assert!(rec > SETTLE_UPDATE_MS);
        assert_eq!(u64::from(settle_ms(&slow)), 3 * rec + SETTLE_UPDATE_MS);
        // a pass reads only after a forced record of the new setup can have come (flat input)
        assert_eq!(fresh_ms(&s), 400 + AUTO_TIMEOUT_MS as u32);
        assert!(fresh_ms(&s) > 537 + 8, "past 2^26 + 2^20 clocks at 125 MHz");
        assert_eq!(fresh_ms(&slow), settle_ms(&slow) + AUTO_TIMEOUT_MS as u32);
    }

    /// Autoset keeps the user's Acquisition (Peak stays Peak through begin and the passes).
    #[test]
    fn begin_keeps_the_users_peak() {
        for peak in [false, true] {
            let user = Setup {
                mode: if peak {
                    crate::setup::AcqMode::Peak
                } else {
                    crate::setup::AcqMode::Sample
                },
                tb: Tb::S50,
                ..Setup::default()
            };
            let s = Autoset::begin(&user);
            assert_eq!(s.mode.is_peak(), peak);
            let mut a = Autoset::new();
            match a.step(&s, [None, None]) {
                Step::Again(n) | Step::Done(n) => assert_eq!(n.mode.is_peak(), peak),
            }
        }
    }

    #[test]
    fn range_timebase_and_position_fit_the_signal() {
        // 2 Vpp -> 500 mV/div (4 div), 3 Vpp -> 1 V/div (5 div = 5 V >= 3 V; 500 mV x 5 = 2.5 V too
        // small).
        assert_eq!(VDIV_UV[fit_range(2_000_000, 0) as usize], 500_000);
        assert_eq!(VDIV_UV[fit_range(3_000_000, 0) as usize], 1_000_000);
        assert_eq!(fit_range(u64::MAX / 8, 0), RANGE_MAX);
        assert_eq!(fit_range(0, 0), RANGE_MIN);
        // 1 kHz (1 ms): 2 periods need 12 div >= 2 ms -> 200 us/div (12 x 200 us = 2.4 ms).
        assert_eq!(fit_tb(1_000_000_000).label(), "200us");
        assert_eq!(fit_tb(1), Tb::Ns5);
        // Mean +50 codes at 1 V/div, new 500 mV/div -> +100 px -> pos clamped to -75.
        assert_eq!(centre_pos(50_000, 1_000_000, 500_000), -POS_SPAN);
        assert_eq!(centre_pos(-20_000, 1_000_000, 1_000_000), 20);
    }

    #[test]
    fn sine_1khz_2vpp_converges() {
        let mut a = Autoset::new();
        let mut s = Autoset::begin(&Setup::default());
        s.ch[1].on = false;
        // Pass 1 at 1 V/div: 2 Vpp = 50 codes, 1 kHz.
        let Step::Again(n) = a.step(&s, [Some(sine(50, 0, Some(1_000_000_000))), None]) else {
            panic!("range changes")
        };
        assert_eq!(VDIV_UV[n.ch[0].range as usize], 500_000);
        assert_eq!(n.tb, s.tb, "timebase waits for the final range");
        // Pass 2 at 500 mV/div: 100 codes.
        let Step::Again(n2) = a.step(&n, [Some(sine(100, 0, Some(1_000_000_000))), None]) else {
            panic!("tb changes")
        };
        assert_eq!(n2.tb.label(), "200us");
        // Pass 3: nothing changes -> Done.
        let Step::Done(f) = a.step(&n2, [Some(sine(100, 0, Some(1_000_000_000))), None]) else {
            panic!("done")
        };
        assert_eq!(
            (f.trig_source, f.slope, f.sweep, f.trig_level_px, f.h_pos_ps),
            (ChannelId::Ch1, Slope::Rising, Sweep::Auto, 0, 0)
        );
        assert_eq!(f, n2);
    }

    #[test]
    fn clipped_steps_up_and_offset_is_centred() {
        let mut a = Autoset::new();
        let mut s = Setup::default();
        s.ch[0].range = 6; // 50 mV/div
        let clip = ChMeas {
            level: LevelSample { p2p: 250, top: 127, base: -128, mean_milli_code: 0 },
            min: -128,
            period_ps: None,
            record_ps: None,
            hidden: false,
        };
        let Step::Again(n) = a.step(&s, [Some(clip), None]) else { panic!() };
        assert_eq!(n.ch[0].range, 8, "x4 up");
        // At 200 mV/div (8 mV/code): 40 codes p2p = 320 mV with a +20-code mean (+160 mV).
        let Step::Again(n2) = a.step(&n, [Some(sine(40, 20_000, Some(10_000_000))), None]) else {
            panic!()
        };
        // 320 mVpp -> 100 mV/div (3.2 div); mean 160 mV = 40 px at 100 mV/div -> pos -40, level
        // +40.
        assert_eq!(
            (VDIV_UV[n2.ch[0].range as usize], n2.ch[0].pos, n2.trig_level_px),
            (100_000, -40, 40)
        );
    }

    #[test]
    fn no_edges_searches_slower_then_default() {
        let mut a = Autoset::new();
        let mut s = Setup::default();
        s.ch[1].on = false;
        s.tb = Tb::Ms1;
        let slow = sine(100, 0, None);
        let Step::Again(n) = a.step(&s, [Some(slow), None]) else { panic!() };
        assert_eq!(n.tb, Tb::Ms10);
        let Step::Again(n) = a.step(&n, [Some(slow), None]) else { panic!() };
        assert_eq!(n.tb, Tb::Ms100);
        let Step::Done(f) = a.step(&n, [Some(slow), None]) else {
            panic!("search ends at TB_NO_EDGE_MAX")
        };
        assert_eq!(f.tb, TB_DEFAULT);
    }

    /// The search looks at TB_NO_EDGE_MAX last from every start (a 1 Hz sine is found only there).
    #[test]
    fn no_edge_search_ends_on_tb_no_edge_max_from_every_start() {
        for (start, want) in [
            (Tb::Us200, [Some(Tb::Ms2), Some(Tb::Ms20), Some(Tb::Ms100)]),
            (Tb::Us500, [Some(Tb::Ms5), Some(Tb::Ms50), Some(Tb::Ms100)]),
            (Tb::Ms1, [Some(Tb::Ms10), Some(Tb::Ms100), None]),
        ] {
            let mut a = Autoset::new();
            let mut s = Setup::default();
            s.ch[1].on = false;
            s.tb = start;
            let slow = sine(100, 0, None);
            let mut n = s;
            let mut seen = [None; 3];
            for (i, w) in want.iter().enumerate() {
                match a.step(&n, [Some(slow), None]) {
                    Step::Again(m) => {
                        assert!(w.is_some(), "start {start:?}: look {i} past the end");
                        seen[i] = Some(m.tb);
                        n = m;
                    }
                    Step::Done(f) => {
                        assert_eq!(
                            (*w, f.tb),
                            (None, TB_DEFAULT),
                            "start {start:?}: ends after {seen:?}"
                        );
                        break;
                    }
                }
            }
            assert_eq!(seen, want, "start {start:?}");
        }
    }

    #[test]
    fn flat_record_at_a_fast_timebase_searches_slower() {
        // A 200 Hz 400 mVpp square from a 20 kHz setup (10 us/div, 1 V/div): the pass record holds
        // one level (p2p 0, mean -5 codes), so the search must go on to slower timebases.
        let mut a = Autoset::new();
        let mut s = Setup::default();
        s.ch[1].on = false;
        s.tb = Tb::Us5;
        let Step::Again(n) = a.step(&s, [Some(sine(0, -5_000, None)), None]) else {
            panic!("flat searches")
        };
        assert_eq!(n.tb, Tb::Us50);
        let mean_mc = -200_000 / vdiv_uv(n.ch[0].range) as i32 * 25_000;
        let Step::Again(n) = a.step(&n, [Some(sine(0, mean_mc, None)), None]) else { panic!() };
        assert_eq!(n.tb, Tb::Us500);
        let Step::Again(n) = a.step(&n, [Some(sine(10, 0, Some(5_000_000_000))), None]) else {
            panic!("edges: zoom")
        };
        assert_eq!(
            (n.tb, n.ch[0].range < s.ch[0].range),
            (Tb::Us500, true),
            "range first, timebase waits"
        );
        let (Step::Again(f) | Step::Done(f)) =
            a.step(&n, [Some(sine(100, 0, Some(5_000_000_000))), None]);
        assert_eq!(f.tb, fit_tb(5_000_000_000), "edges found -> period fit");
        let mut b = Autoset::new();
        let mut g = s;
        g.tb = TB_NO_EDGE_MAX;
        let Step::Again(look) = b.step(&g, [Some(sine(0, 0, None)), None]) else {
            panic!("flat: a closer look")
        };
        let Step::Done(d) = b.step(&look, [Some(sine(0, 0, None)), None]) else {
            panic!("flat at the search end = done")
        };
        assert_eq!((d.tb, d.ch[0].range), (TB_DEFAULT, g.ch[0].range));
    }

    #[test]
    fn flat_channel_keeps_range_and_source_follows_the_signal() {
        let mut a = Autoset::new();
        let s = Setup::default();
        let m = [Some(sine(2, -1_000, None)), Some(sine(100, 0, Some(1_000_000_000)))];
        let Step::Again(look) = a.step(&s, m) else { panic!("flat CH1: a closer look") };
        assert!(look.ch[0].range < s.ch[0].range && look.trig_source == ChannelId::Ch2);
        // 1 code below GND at 1 V/div, the same 2 codes of noise at the look's range
        let mean_mc = -40_000 * 25_000 / vdiv_uv(look.ch[0].range) as i32;
        let m = [Some(sine(2, mean_mc, None)), m[1]];
        // off GND at the look's range: looked at again, `MAX_LOOKS` times in all
        for _ in 1..MAX_LOOKS {
            let Step::Again(n) = a.step(&look, m) else { panic!("another look") };
            assert_eq!(n.ch[0], look.ch[0]);
        }
        let (Step::Again(f) | Step::Done(f)) = a.step(&look, m);
        assert_eq!(
            (f.ch[0].range, f.ch[0].pos, f.trig_source),
            (s.ch[0].range, 1, ChannelId::Ch2),
            "flat CH1: range kept, mean centred"
        );
    }

    #[test]
    fn source_is_the_channel_with_edges() {
        let mut a = Autoset::new();
        let s = Setup::default();
        let r = a.step(&s, [Some(sine(20, 0, None)), Some(sine(100, 0, Some(1_000_000)))]);
        let (Step::Again(n) | Step::Done(n)) = r;
        assert_eq!(n.trig_source, ChannelId::Ch2);
        assert_eq!(
            n.ch[0].range,
            s.ch[0].range - 2,
            "20 codes = 800 mV at 1 V/div -> 200 mV/div (4 div)"
        );
    }

    #[test]
    fn a_trigger_source_that_is_off_does_not_stop_the_search() {
        // CH1 on, CH2 off but the trigger source: a slow square looks flat at 10 us/div, and AUTO
        // triggers on CH1.
        let mut a = Autoset::new();
        let mut s = Setup { tb: Tb::Us5, trig_source: ChannelId::Ch2, ..Setup::default() };
        s.ch[1].on = false;
        let Step::Again(n) = a.step(&s, [Some(sine(0, -5_000, None)), None]) else {
            panic!("flat CH1 ends without a search")
        };
        assert_eq!((n.trig_source, n.tb), (ChannelId::Ch1, Tb::Us50));
        let (Step::Again(n) | Step::Done(n)) = Autoset::new().step(
            &Setup { trig_source: ChannelId::Ch2, ..Setup::default() },
            [Some(sine(0, 0, None)); 2],
        );
        assert_eq!(n.trig_source, ChannelId::Ch2, "both on and flat: the user's source stays");
    }

    /// The measure of a sine of `f_hz` and `vpp_uv` around GND on channel `ch` at Setup `s`.
    fn sine_meas(s: &Setup, ch: ChannelId, f_hz: f64, vpp_uv: f64) -> ChMeas {
        Input::sine(f_hz, vpp_uv).meas(s, ch)
    }

    /// What a channel's BNC carries.
    #[derive(Clone, Copy, Debug)]
    struct Input {
        hz: f64,
        vpp_uv: f64,
        /// Pulses between GND and `vpp_uv`, else a sine around GND.
        logic: bool,
        /// Part of the period a pulse is high.
        duty: f64,
        /// Peak-to-peak noise in codes, the same at every range.
        noise_codes: u8,
        /// More of it at `RANGE_MIN`, half of that at the next range: the amplifier's noise.
        noise_at_min: u8,
        /// Offset error in codes, above GND at every second range and below it at the others.
        offset_codes: f64,
        /// Cycles before the first pass.
        phase: f64,
        /// DC the signal rides on.
        dc_uv: f64,
    }

    impl Input {
        fn sine(hz: f64, vpp_uv: f64) -> Input {
            let (noise_codes, offset_codes, dc_uv) = (0, 0.0, 0.0);
            let (logic, duty, phase) = (false, 0.5, 0.05);
            let noise_at_min = 0;
            Input { hz, vpp_uv, logic, duty, noise_codes, noise_at_min, offset_codes, phase, dc_uv }
        }

        fn noise(noise_codes: u8) -> Input {
            Input { noise_codes, ..Input::sine(0.0, 0.0) }
        }

        /// The input `ms` later.
        fn after(self, ms: u32) -> Input {
            Input { phase: (self.phase + self.hz * f64::from(ms) / 1000.0).fract(), ..self }
        }

        /// Its measure on channel `ch` at Setup `s`: the record sampled at the rate of `s`, and the
        /// FPGA counter (full-rate edges in a 2^23-clock window, none below 16 codes or for a
        /// period above 2^26 clocks). Noise alone from 16 codes on counts as 20 MHz. On a signal,
        /// noise taller than the counter's thresholds are apart (p2p / 4) adds edges: at 10 mV/div
        /// a 1 kHz sine of 10 mVpp reads 28 to 42 us with 22 codes of noise and 217 us with 15, one
        /// of 15 mVpp 282 us to 1 ms.
        fn meas(&self, s: &Setup, ch: ChannelId) -> ChMeas {
            use crate::meas_stream::{LevelHistogram, Thresholds, Timing};
            let c = s.ch[ch.index()];
            let code_uv = f64::from(VDIV_UV[c.range as usize]) / f64::from(PX_PER_DIV);
            let amp = self.vpp_uv / 2.0 / code_uv;
            let side = if c.range % 2 == 0 { 1.0 } else { -1.0 };
            let gnd = side * self.offset_codes + f64::from(c.pos) + self.dc_uv / code_uv;
            let step = self.hz * 1000.0 / s.acq().derive().rate_milli_sps() as f64;
            let more = match c.range {
                RANGE_MIN => self.noise_at_min,
                SMALL_LOOK_RANGE => self.noise_at_min / 2,
                _ => 0,
            };
            let noise_codes = self.noise_codes + more;
            let mut random = 0x2F6E_2B1Du32;
            let mut noise = || {
                random ^= random << 13;
                random ^= random >> 17;
                random ^= random << 5;
                let n = u32::from(noise_codes);
                f64::from(random % (n + 1)) - f64::from(n / 2)
            };
            let low = (core::f64::consts::PI * self.duty).cos();
            let mut code = |n: u32| {
                let sine = (core::f64::consts::TAU * (step * f64::from(n) + self.phase)).sin();
                let wave = if self.logic { 1.0 + (sine - low).signum() } else { sine };
                (amp * wave + gnd + noise()).round().clamp(-120.0, 119.0)
            };
            let pops: std::vec::Vec<u16> =
                (0..s.depth.samples()).map(|n| code(n) as i16 as u16).collect();
            let mut l = LevelHistogram::default();
            l.add(&pops);
            let l = l.finish().unwrap();
            let t = Thresholds::of(&l).map(|lv| {
                let mut t = Timing::new(lv);
                t.add(&crate::meas_stream::kept_codes(&pops));
                t.finish()
            });
            let noise = f64::from(noise_codes);
            let beyond = (noise / ((2.0 * amp + noise) / 4.0) - 1.0).max(0.0);
            let (swing, hz) = if amp == 0.0 {
                (noise, 20e6)
            } else {
                (2.0 * amp, self.hz + 45e3 * beyond.powi(4))
            };
            let events = if swing >= 16.0 && hz * f64::from(1u32 << 26) >= 125e6 {
                (f64::from(1u32 << 23) / 125e6 * hz).max(1.0) as u32
            } else {
                0
            };
            let ticks = if events > 0 { (f64::from(events) * 125e6 / hz) as u32 } else { 0 };
            let stats = crate::measure::StatsRaw { events, ticks };
            ch_meas(&crate::measure::Update::of(Some(l), t, None, stats).unwrap(), s, ch)
        }
    }

    /// AUTO on sines (Hz, uVpp per channel; 0 Hz = channel off) from timebase `tb`: the final Setup
    /// and the passes.
    fn auto_on(tb: Tb, sig: [(f64, f64); 2]) -> (Setup, u8) {
        let mut user = Setup { tb, ..Setup::default() };
        for c in 0..2 {
            user.ch[c].on = sig[c].0 > 0.0;
        }
        let (n, passes, _) = auto_from(&user, sig);
        (n, passes)
    }

    /// AUTO on sines (Hz, uVpp per channel) from the user's setup: the final Setup, the passes and
    /// the ms they wait for their measures.
    fn auto_from(user: &Setup, sig: [(f64, f64); 2]) -> (Setup, u8, u32) {
        auto_with(user, sig.map(|(hz, vpp_uv)| Input::sine(hz, vpp_uv)))
    }

    /// AUTO on `inputs` from the user's setup, as `auto_from`.
    fn auto_with(user: &Setup, inputs: [Input; 2]) -> (Setup, u8, u32) {
        let mut a = Autoset::new();
        let mut s = Autoset::begin(user);
        let mut ms = 0;
        loop {
            ms += a.pass_ms(&s);
            let m = ChannelId::each(|ch| {
                let c = ch.index();
                s.ch[c].on.then(|| inputs[c].after(ms).meas(&s, ch))
            });
            match a.step(&s, m) {
                Step::Again(n) => s = n,
                Step::Done(n) => return (n, a.pass, ms),
            }
        }
    }

    /// Range index of a V/div in uV.
    fn range_of(uv: u32) -> u8 {
        VDIV_UV.iter().position(|&v| v == uv).expect("a V/div of the table") as u8
    }

    /// Whether `n` shows signals between the levels `uv` (lowest, highest) complete, CH1 1 division
    /// or more above CH2, with the trigger level on the source.
    fn shown_apart(n: &Setup, uv: [(f64, f64); 2]) -> bool {
        let [ch1, ch2] = [0, 1].map(|c| {
            let code_uv = f64::from(vdiv_uv(n.ch[c].range)) / f64::from(PX_PER_DIV);
            [uv[c].0, uv[c].1].map(|v| v / code_uv + f64::from(n.ch[c].pos))
        });
        let c = n.trig_source.index();
        let level = f64::from(n.ch[c].pos + n.trig_level_px);
        let on_source = [ch1, ch2][c][0] < level && level < [ch1, ch2][c][1];
        ch1[1] <= 100.0 && ch1[0] - ch2[1] >= 25.0 && ch2[0] >= -100.0 && on_source
    }

    /// The same signal on both channels, a small one beside a large one, logic, and one far below
    /// GND: AUTO ends with CH1 above CH2, each at the V/div (mV) that leaves room for both. CH1 at
    /// -60 V stays below the middle of the screen at the largest range: both end centred.
    #[test]
    fn two_signals_end_apart() {
        let sine = |vpp_uv| Input::sine(1e3, vpp_uv);
        let small = Input { noise_codes: 3, noise_at_min: 19, ..sine(10e3) };
        let logic = Input { logic: true, ..sine(3.3e6) };
        let dc = |dc_uv, vpp_uv| Input { dc_uv, ..sine(vpp_uv) };
        for (inputs, mv, apart) in [
            ([small, small], [10, 10], true),
            ([sine(1e6), sine(1e6)], [500, 500], true),
            ([small, sine(1e6)], [10, 500], true),
            ([logic, logic], [2_000, 2_000], true),
            ([dc(-5e6, 2e6), sine(2e6)], [2_000, 1_000], true),
            ([dc(-60e6, 10e6), sine(2e6)], [10_000, 500], false),
        ] {
            let (n, passes, _) = auto_with(&user_at(1_000_000, TB_DEFAULT, [true; 2]), inputs);
            let at = std::format!("{inputs:?}: {passes} passes {n:?}");
            assert_eq!(n.ch.map(|c| vdiv_uv(c.range) / 1000), mv, "{at}");
            let uv = inputs.map(|i| {
                let low = if i.logic { 0.0 } else { i.dc_uv - i.vpp_uv / 2.0 };
                (low, low + i.vpp_uv)
            });
            assert_eq!(shown_apart(&n, uv), apart, "{at}");
            assert!(apart || n.ch[0].pos == POS_SPAN && n.ch[1].pos.abs() <= 2, "{at}");
        }
    }

    /// 5 divisions of a range (1 Vpp at 200 mV/div) read 126 codes there, 1 more than fits beside
    /// another signal, and at the next one a height that fits the smaller. AUTO ends at the smaller
    /// for a signal alone and at the larger beside another one or for a rail 7 divisions from GND,
    /// not after all passes between the two.
    #[test]
    fn a_signal_at_the_limit_of_a_range_does_not_flip_between_two() {
        let small = Input { noise_codes: 3, noise_at_min: 19, ..Input::sine(1e3, 10e3) };
        for range in RANGE_MIN..RANGE_MAX {
            let vdiv = vdiv_uv(range);
            let sine = Input::sine(1e3, f64::from(5 * vdiv));
            let rail =
                Input { offset_codes: 0.7, dc_uv: f64::from(7 * vdiv), ..Input::sine(0.0, 0.0) };
            for (input, pair) in [(sine, false), (sine, true), (rail, false)] {
                let user = user_at(vdiv_uv(range + 1), TB_DEFAULT, [true, pair]);
                let (n, passes, _) = auto_with(&user, [input, small]);
                let at = std::format!("{vdiv} uV/div {input:?} pair {pair}: {passes} passes {n:?}");
                assert!(passes <= 7, "{at}");
                assert!((range..=range + 1).contains(&n.ch[0].range), "{at}");
            }
        }
    }

    /// AUTO on two 2 Vpp sines around GND, both channels on at `vdiv` (uV) and off centre, from
    /// timebase `tb`: both end at 1 V/div and apart, with the timebase and the trigger of
    /// channel `src`.
    fn both_channels_fitted(hz: [f64; 2], vdiv: [u32; 2], tb: Tb, src: ChannelId) {
        let mut user = Setup { tb, ..Setup::default() };
        for c in 0..2 {
            user.ch[c].on = true;
            user.ch[c].range = range_of(vdiv[c]);
            user.ch[c].pos = 40;
        }
        let (n, passes, ms) = auto_from(&user, hz.map(|f| (f, 2e6)));
        let at =
            std::format!("{hz:?} Hz at {vdiv:?} uV/div, tb {tb:?}: {passes} passes {ms} ms {n:?}");
        assert_eq!([n.ch[0].range, n.ch[1].range], [range_of(1_000_000); 2], "range: {at}");
        assert!(shown_apart(&n, [(-1e6, 1e6); 2]), "position: {at}");
        let period = (1e12 / hz[src.index()]) as u64;
        assert_eq!((n.tb, n.trig_source), (fit_tb(period), src), "{at}");
        assert!(n.trig_level_px.abs() <= 5 && passes < MAX_PASSES, "{at}");
    }

    #[test]
    fn fast_ch1_and_slow_ch2_are_both_fitted() {
        both_channels_fitted([1e6, 100.0], [2_000_000; 2], Tb::Us5, ChannelId::Ch1);
    }

    #[test]
    fn slow_ch1_and_fast_ch2_are_both_fitted() {
        both_channels_fitted([100.0, 1e6], [2_000_000; 2], Tb::Us5, ChannelId::Ch2);
    }

    /// 2 Vpp at 200 mV/div reaches the rails: the short records show a part of the slow signal
    /// that does not clip, the whole of it does. At 50 mV/div the short records clip too.
    #[test]
    fn a_slow_channel_that_clips_is_fitted() {
        for v in [200_000, 50_000] {
            both_channels_fitted([1e6, 100.0], [2_000_000, v], Tb::Us5, ChannelId::Ch1);
            both_channels_fitted([100.0, 1e6], [v, 2_000_000], Tb::Us5, ChannelId::Ch2);
        }
    }

    /// The slowest period the counter measures (2^26 clocks, 1.87 Hz) beside a fast channel: a few
    /// passes at 100 ms/div.
    #[test]
    fn the_slowest_counted_signal_is_fitted_beside_a_fast_one() {
        let slowest_hz = 1.87;
        both_channels_fitted([1e6, slowest_hz], [2_000_000; 2], Tb::Us5, ChannelId::Ch1);
        let mut user = Setup { tb: Tb::Us5, ..Setup::default() };
        (user.ch[1].on, user.ch[1].range) = (true, range_of(2_000_000));
        let (_, passes, ms) = auto_from(&user, [(1e6, 2e6), (slowest_hz, 2e6)]);
        assert!(passes <= 6 && ms <= 20_000, "{passes} passes {ms} ms");
    }

    /// From a timebase that shows the slow channel it is fitted before that of the source, the
    /// taller trace, hides it: no pass goes back for it.
    #[test]
    fn a_channel_fitted_before_it_is_hidden_is_not_measured_again() {
        let mut s = Setup { tb: fit_tb(10_000_000_000), ..Setup::default() };
        s.ch[1].on = true;
        (s.ch[0].range, s.ch[1].range) = (range_of(500_000), range_of(2_000_000));
        let mut a = Autoset::new();
        let end = loop {
            let m = [(1.000_3e6, 2e6), (100.0, 3e6)];
            let m = ChannelId::each(|ch| {
                let (f_hz, vpp_uv) = m[ch.index()];
                Some(sine_meas(&s, ch, f_hz, vpp_uv))
            });
            match a.step(&s, m) {
                Step::Again(n) => s = n,
                Step::Done(n) => break n,
            }
            assert!(a.hidden_fit.is_none(), "pass {}: {s:?}", a.pass);
        };
        assert_eq!([end.ch[0].range, end.ch[1].range], [range_of(1_000_000); 2]);
        assert_eq!((end.tb, end.trig_source), (fit_tb(999_700), ChannelId::Ch1));
    }

    /// A channel that clips in every record of its own timebase, or whose period reads differently
    /// in each pass: AUTO ends at the largest range or after `MAX_PASSES`, at the source's
    /// timebase.
    #[test]
    fn a_hidden_channel_that_never_settles_ends_at_the_sources_timebase() {
        let fast = sine(100, 0, Some(1_000_000));
        let slow = |period_ps| ChMeas { hidden: true, ..sine(20, 0, Some(period_ps)) };
        let clipped = LevelSample { p2p: 20, top: 119, base: 99, mean_milli_code: 109_000 };
        for clips in [true, false] {
            let mut a = Autoset::new();
            let mut s = Setup { tb: fit_tb(1_000_000), ..Setup::default() };
            s.ch[1].on = true;
            let end = loop {
                let m = if clips && a.hidden_fit.is_some() {
                    ChMeas { level: clipped, hidden: false, ..slow(10_000_000_000) }
                } else if a.pass % 2 == 0 || clips {
                    slow(10_000_000_000)
                } else {
                    slow(100_000_000_000)
                };
                match a.step(&s, [Some(fast), Some(m)]) {
                    Step::Again(n) => s = n,
                    Step::Done(n) => break n,
                }
            };
            let ends_at_limit =
                if clips { end.ch[1].range == RANGE_MAX } else { a.pass == MAX_PASSES };
            assert!(ends_at_limit, "clips {clips}: {} passes {end:?}", a.pass);
            assert_eq!((end.tb, end.trig_source), (fit_tb(1_000_000), ChannelId::Ch1));
        }
    }

    /// A channel that is flat off GND in its first two closer looks, and from then on hidden with a
    /// period that reads differently in each pass (bursts): AUTO does not end at the range of the
    /// look, which nothing was fitted to.
    #[test]
    fn a_channel_hidden_to_the_last_pass_does_not_keep_the_range_of_a_look() {
        let fast = sine(100, 0, Some(1_000_000));
        let user_range = range_of(2_000_000);
        let mut kept = std::vec::Vec::new();
        for off_gnd in 1..=20 {
            let mut a = Autoset::new();
            let mut s = Setup { tb: fit_tb(1_000_000), ..Setup::default() };
            (s.ch[1].on, s.ch[1].range) = (true, user_range);
            let end = loop {
                let slow = |period_ps| ChMeas { hidden: true, ..sine(20, 0, Some(period_ps)) };
                let m = match a.pass {
                    0 => sine(0, 0, None),
                    1 => sine(0, 1000 * off_gnd, None),
                    n if n % 2 == 0 => slow(10_000_000_000),
                    _ => slow(100_000_000_000),
                };
                match a.step(&s, [Some(fast), Some(m)]) {
                    Step::Again(n) => s = n,
                    Step::Done(n) => break n,
                }
            };
            if a.pass == MAX_PASSES && end.ch[1].range < user_range {
                kept.push((off_gnd, a.look[1].taken, end.ch[1].range));
            }
        }
        assert_eq!(kept, [], "(level of the looks in codes, looks, end range)");
    }

    /// A tone at a multiple of the sample rate is a flat record or a slow alias at the user's
    /// timebase; AUTO still ends on its own period and height. 500 us/div samples at 500 kSa/s.
    #[test]
    fn a_tone_above_the_sample_rate_is_found() {
        for (f, vpp) in [
            (1e6, 2e6),
            (1e7, 2e6),
            (1.000_1e6, 2e6),
            (1e6, 4e5),
            (1e7, 4e5),
            (1.000_1e6, 4e5),
            (3e7, 6e6),
        ] {
            for tb in [TB_DEFAULT, Tb::Us500, Tb::Us50, Tb::Ns200] {
                let (n, passes) = auto_on(tb, [(f, vpp), (0.0, 0.0)]);
                let at = std::format!(
                    "{f} Hz {vpp} uV from tb {tb:?}: tb {:?} range {} passes {passes}",
                    n.tb,
                    n.ch[0].range
                );
                assert_eq!(
                    (n.tb, n.ch[0].range),
                    (fit_tb((1e12 / f) as u64), fit_range(vpp as u64, 0)),
                    "{at}"
                );
                let p = sine_meas(&n, ChannelId::Ch1, f, vpp).period_ps.expect("a period") as f64;
                assert!((p * f / 1e12 - 1.0).abs() < 0.01 && passes <= 5, "{at}: period {p} ps");
            }
        }
    }

    /// The user's setup with the channels of `on` at `uv` V/div and timebase `tb`.
    fn user_at(uv: u32, tb: Tb, on: [bool; 2]) -> Setup {
        let mut user = Setup { tb, ..Setup::default() };
        for c in 0..2 {
            (user.ch[c].on, user.ch[c].range) = (on[c], range_of(uv));
        }
        user
    }

    /// AUTO on `input` from `from_uv` V/div ends at `fit_uv` V/div with two periods across: alone,
    /// beside a channel with noise and, a range up for two traces, with the same signal on both.
    fn small_signal_is_fitted(input: Input, from_uv: u32, fit_uv: u32) {
        let period = (1e12 / input.hz) as u64;
        for tb in [Tb::Ms10, TB_DEFAULT, Tb::Us200, Tb::Us5, Tb::Ns200] {
            for (on, other) in [
                ([true, false], input),
                ([true, true], input),
                ([true, true], Input::noise(2)),
                ([true, true], Input::noise(4)),
            ] {
                let user = user_at(from_uv, tb, on);
                let (n, passes, ms) = auto_with(&user, [input, other]);
                let at = std::format!("tb {tb:?} {on:?} {other:?}: {passes} passes {ms} ms {n:?}");
                let two = on[1] && other.hz > 0.0;
                let fit = range_of(fit_uv) + u8::from(two);
                assert_eq!((n.ch[0].range, n.tb), (fit, fit_tb(period)), "{at}");
                let ch2 = if two { fit } else { range_of(from_uv) };
                assert!(!on[1] || n.ch[1].range == ch2, "CH2: {at}");
                assert!(n.trig_source == ChannelId::Ch1 && passes < MAX_PASSES, "{at}");
            }
        }
    }

    /// 6 codes at 1 V/div.
    #[test]
    fn a_small_sine_near_gnd_is_fitted() {
        small_signal_is_fitted(Input::sine(1e3, 240e3), 1_000_000, 50_000);
    }

    /// 4.5 codes at 10 V/div, the mean 2 codes above GND.
    #[test]
    fn logic_at_a_large_range_is_fitted() {
        let logic = Input { logic: true, ..Input::sine(1e3, 1.8e6) };
        small_signal_is_fitted(logic, 10_000_000, 500_000);
        small_signal_is_fitted(Input { noise_codes: 2, ..logic }, 10_000_000, 500_000);
    }

    /// Noise has the same codes at every range: AUTO ends at the user's, on one or both channels.
    #[test]
    fn noise_keeps_the_users_range() {
        for r in RANGE_MIN..=RANGE_MAX {
            for codes in [2, 3, 4] {
                for on in [[true, false], [false, true], [true, true]] {
                    let user = user_at(VDIV_UV[r as usize], TB_DEFAULT, on);
                    let (n, passes, _) = auto_with(&user, [Input::noise(codes); 2]);
                    let at = std::format!("{codes} codes {on:?}: {passes} passes {n:?}");
                    assert_eq!([n.ch[0].range, n.ch[1].range], [r; 2], "{at}");
                    assert!(n.ch.iter().all(|c| c.pos.abs() <= 2), "{at}");
                }
            }
        }
    }

    /// Both signals 5 codes at 10 V/div, the slow one flat at the timebase of the fast one.
    #[test]
    fn two_small_signals_of_different_speed_are_both_fitted() {
        for tb in [TB_DEFAULT, Tb::Us50, Tb::Us5, Tb::Ns200] {
            for hz in [[100.0, 1e6], [1e6, 100.0]] {
                let user = user_at(10_000_000, tb, [true, true]);
                let (n, passes, _) = auto_from(&user, hz.map(|f| (f, 2e6)));
                let at = std::format!("{hz:?} Hz tb {tb:?}: {passes} passes {n:?}");
                assert_eq!([n.ch[0].range, n.ch[1].range], [range_of(1_000_000); 2], "{at}");
                let period = (1e12 / hz[n.trig_source.index()]) as u64;
                assert!(n.tb == fit_tb(period) && passes < MAX_PASSES, "{at}");
            }
        }
    }

    /// The closer look costs a signal of 8 codes or more no pass, alone or beside a channel with
    /// noise: the most passes each took from three timebases when a flat channel kept its range.
    #[test]
    fn a_normal_signal_takes_no_pass_for_the_closer_look() {
        for (hz, vpp_uv, from_uv, most) in [
            (10.0, 2e6, 1_000_000, [3, 3, 3]),
            (1e3, 2e6, 1_000_000, [3, 3, 3]),
            (1e6, 2e6, 1_000_000, [3, 3, 3]),
            (1e3, 2e6, 100_000, [3, 3, 3]),
            (10.0, 6e6, 10_000_000, [5, 6, 8]),
            (1e3, 6e6, 10_000_000, [3, 4, 6]),
            (1e6, 6e6, 10_000_000, [4, 3, 3]),
        ] {
            for (tb, most) in [TB_DEFAULT, Tb::Us2, Tb::Ns50].into_iter().zip(most) {
                for ch2 in [None, Some(2), Some(4)] {
                    let user = user_at(from_uv, tb, [true, ch2.is_some()]);
                    let inputs = [Input::sine(hz, vpp_uv), Input::noise(ch2.unwrap_or(0))];
                    let (n, passes, _) = auto_with(&user, inputs);
                    let at = std::format!("{hz} Hz {vpp_uv} uV tb {tb:?} CH2 {ch2:?}: {n:?}");
                    assert_eq!(n.ch[0].range, fit_range(vpp_uv as u64, 0), "{at}");
                    assert_eq!((n.ch[1].range, n.trig_source), (range_of(from_uv), ChannelId::Ch1));
                    assert!(passes <= most, "{passes} passes, not {most}: {at}");
                }
            }
        }
    }

    /// Bursts: flat in every record at the user's range, beyond the rails in every closer look.
    #[test]
    fn a_signal_that_clips_in_every_look_ends_at_the_users_range() {
        let clipped = LevelSample { p2p: 239, top: 119, base: -120, mean_milli_code: 0 };
        for period_ps in [None, Some(1_000_000_000)] {
            let mut a = Autoset::new();
            let user = user_at(1_000_000, fit_tb(1_000_000_000), [true, false]);
            let mut s = Autoset::begin(&user);
            let end = loop {
                let seen = s.ch[0].range < user.ch[0].range;
                let m = if seen {
                    ChMeas { level: clipped, ..sine(0, 0, period_ps) }
                } else {
                    sine(3, 0, period_ps)
                };
                match a.step(&s, [Some(m), None]) {
                    Step::Again(n) => s = n,
                    Step::Done(n) => break n,
                }
            };
            assert_eq!(end.ch[0].range, user.ch[0].range, "{period_ps:?}");
            assert!(a.pass <= 2 * MAX_LOOKS + 1, "{period_ps:?}: {} passes", a.pass);
        }
    }

    /// A slow sine from a fast timebase, and two channels whose signals need different timebases.
    #[test]
    fn slow_and_mixed_sines_converge() {
        for f in [5.0, 200.0, 1e3, 2e4] {
            for tb in [Tb::Us500, Tb::Us5, Tb::Ns20] {
                let (n, passes) = auto_on(tb, [(f, 2e6), (0.0, 0.0)]);
                assert_eq!(
                    (n.tb, n.ch[0].range),
                    (fit_tb((1e12 / f) as u64), fit_range(2_000_000, 0)),
                    "{f} Hz from tb {tb:?}, {passes} passes"
                );
                assert!(passes <= 6, "{f} Hz from tb {tb:?}: {passes} passes");
            }
        }
        for tb in [Tb::Us500, Tb::Us5] {
            let (n, passes) = auto_on(tb, [(1e6, 2e6), (100.0, 2e6)]);
            assert!(
                passes < MAX_PASSES
                    && [1e6, 100.0].map(|f| fit_tb((1e12 / f) as u64)).contains(&n.tb),
                "tb {:?} {passes} passes",
                n.tb
            );
        }
    }

    /// Five clipped passes from the smallest range and the fit leave the search no passes to reach
    /// its end: the timebase is then the one of no period, not where the search stood.
    #[test]
    fn passes_used_up_without_a_period_end_at_the_default_timebase() {
        let mut a = Autoset::new();
        let mut s = Setup::default();
        s.ch[1].on = false;
        (s.ch[0].range, s.tb) = (RANGE_MIN, Tb::Ns5);
        let end = loop {
            let m = ChMeas { period_ps: None, ..adc_view(&s, 0, 40_000_000, 0) };
            match a.step(&s, [Some(m), None]) {
                Step::Again(n) => s = n,
                Step::Done(n) => break n,
            }
        };
        assert_eq!((a.pass, end.tb), (MAX_PASSES, TB_DEFAULT));
    }

    #[test]
    fn passes_are_bounded() {
        let mut a = Autoset::new();
        let mut s = Setup::default();
        s.ch[1].on = false;
        let (mut done, mut final_tb) = (false, Tb::Ns5);
        for i in 0..MAX_PASSES {
            // Alternating periods: never stable.
            let p = if i % 2 == 0 { 1_000_000 } else { 1_000_000_000 };
            match a.step(&s, [Some(sine(100, 0, Some(p))), None]) {
                Step::Again(n) => s = n,
                Step::Done(f) => {
                    done = true;
                    final_tb = f.tb;
                    break;
                }
            }
        }
        assert!(done, "Done by MAX_PASSES");
        assert!(
            [1_000_000, 1_000_000_000].map(fit_tb).contains(&final_tb),
            "the end keeps one of the two fitted timebases: {final_tb:?}"
        );
    }

    /// Beside a small fast signal (5 codes at 1 V/div) and a normal one, a sine of `codes` and
    /// `hz`, slower than the counter measures, ends whole on the screen and at least 1 division
    /// tall after `most_ms` or less. In 1 of 20 starts at most, every pass meets it near one
    /// level, as it would a rail.
    fn slow_signal_is_fitted_beside_a_fast_one(hz: f64, codes: f64, noise: [u8; 3], most_ms: u32) {
        for fast_uv in [200e3, 2e6] {
            let mut missed = std::vec![];
            for start in 0..40 {
                let (tb, phase) = ([TB_DEFAULT, Tb::Us5][start % 2], start as f64 / 40.0);
                let noise_codes = noise[start % 3];
                let vpp_uv = codes * 40e3;
                let slow = Input { phase, noise_codes, ..Input::sine(hz, vpp_uv) };
                let user = user_at(1_000_000, tb, [true, true]);
                let (n, passes, ms) = auto_with(&user, [Input::sine(1e3, fast_uv), slow]);
                let at = std::format!("tb {tb:?} phase {phase}: {passes} passes {ms} ms {n:?}");
                assert_eq!((n.trig_source, n.tb), (ChannelId::Ch1, fit_tb(1_000_000_000)), "{at}");
                let fast = fit_range(fast_uv as u64, 0);
                assert!((fast..=fast + 1).contains(&n.ch[0].range), "{at}");
                assert!(passes < MAX_PASSES && ms <= most_ms, "{at}");
                let px = vpp_uv * 25.0 / f64::from(vdiv_uv(n.ch[1].range));
                if px < 25.0 || px / 2.0 + f64::from(n.ch[1].pos.abs()) > 100.0 {
                    missed.push(phase);
                }
            }
            let at = std::format!("{codes} codes {hz} Hz beside {fast_uv} uV");
            assert!(missed.len() <= 2, "{at}: missed from phases {missed:?}");
        }
    }

    #[test]
    fn a_signal_too_slow_for_the_counter_is_fitted_beside_a_fast_one() {
        for (hz, codes) in [(1.8, 8.0), (1.3, 14.0), (0.7, 8.0), (0.7, 80.0), (0.4, 30.0)] {
            slow_signal_is_fitted_beside_a_fast_one(hz, codes, [2, 3, 4], 20_000);
        }
    }

    /// The passes at even distances meet it at one level, the longer one at another. It can clip in
    /// two passes at `TB_SLOW` before the one that fits it. Without noise of 4 codes, which can
    /// read as a period (then `MAX_PASSES` ends AUTO).
    #[test]
    fn a_signal_with_a_period_of_one_pass_is_fitted_beside_a_fast_one() {
        for (hz, codes) in [(1.1, 14.0), (1.0526, 14.0), (1.0526, 190.0), (1.0, 30.0), (1.0, 80.0)]
        {
            slow_signal_is_fitted_beside_a_fast_one(hz, codes, [0, 2, 3], 22_000);
        }
    }

    /// Whether the edge trigger of `s` fires on a signal `vpp_uv` tall around GND; the rounding of
    /// the level may take a code, less than the noise adds.
    fn triggers(s: &Setup, vpp_uv: f64) -> bool {
        let c = s.ch[s.trig_source.index()];
        let [hi, lo] = s.trig().levels_within(s.trig_source, 127, 0).map(i32::from);
        let amp = vpp_uv / 2.0 * f64::from(PX_PER_DIV) / f64::from(vdiv_uv(c.range)) + 1.0;
        f64::from(hi - c.pos) < amp && f64::from(lo - c.pos) > -amp
    }

    /// The noise both inputs have, at 10 mV/div 22 and 15 codes (with the bandwidth limit 6), is
    /// counted too: AUTO ends with the period of the sine, both channels at 10 mV/div, 35 mVpp
    /// for two traces at 20 mV/div, and a trigger
    /// on every sine from 10 mVpp on, whatever the noise adds. Beside 1 Vpp it is found, too.
    #[test]
    fn a_small_signal_shown_at_10_mv_div_triggers() {
        for (limit, at_min) in [(false, [19, 12]), (true, [3, 3])] {
            for vpp_uv in [10e3, 15e3, 19e3, 25e3, 35e3] {
                for from_uv in [10_000, 100_000, 1_000_000, 10_000_000] {
                    let mut user = user_at(from_uv, TB_DEFAULT, [true, true]);
                    user.bw_limit = [limit; 2];
                    let sine = Input { noise_codes: 3, ..Input::sine(1e3, vpp_uv) };
                    // 3 codes ask for a look at 50 mV/div first, where 10 mVpp are flat
                    let inputs = at_min.map(|noise_at_min| Input { noise_at_min, ..sine });
                    let (n, passes, _) = auto_with(&user, inputs);
                    let at = std::format!("{vpp_uv} uV limit {limit} from {from_uv}: {n:?}");
                    let end = (n.ch.map(|c| c.range), n.tb);
                    let range = RANGE_MIN + u8::from(vpp_uv == 35e3);
                    assert_eq!(end, ([range; 2], fit_tb(1_000_000_000)), "{passes} {at}");
                    assert!(triggers(&n, vpp_uv) && passes < MAX_PASSES, "{passes} {at}");
                    let larger = Input { vpp_uv: 1e6, ..sine };
                    let (n, passes, _) = auto_with(&user, [inputs[0], larger]);
                    let end = (n.ch[0].range, n.tb);
                    assert_eq!(end, (RANGE_MIN, fit_tb(1_000_000_000)), "{passes} beside: {at}");
                }
            }
        }
    }

    /// The noise of 10 and 20 mV/div is no signal, though it is taller than `FLAT_CODES` and the
    /// counter counts it: AUTO ends at the user's range and the default timebase, and beside a
    /// signal on the other channel at that one's.
    #[test]
    fn the_noise_of_the_small_ranges_is_no_signal() {
        let open = Input { noise_at_min: 24, ..Input::noise(2) };
        for from_uv in [10_000, 20_000, 100_000, 1_000_000, 10_000_000] {
            for tb in [TB_DEFAULT, Tb::Us5, Tb::Ns200] {
                let user = user_at(from_uv, tb, [true, false]);
                let (n, passes, ms) = auto_with(&user, [open; 2]);
                let at = std::format!("{from_uv} uV {tb:?}: {passes} passes {ms} ms {n:?}");
                assert_eq!((n.ch[0].range, n.tb), (user.ch[0].range, TB_DEFAULT), "{at}");
                assert!(passes < MAX_PASSES, "{at}");
                let both = user_at(from_uv, tb, [true, true]);
                let (n, passes, _) = auto_with(&both, [open, Input::sine(1e3, 2e6)]);
                let end = (n.ch[0].range, n.trig_source, n.tb);
                let want = (user.ch[0].range, ChannelId::Ch2, fit_tb(1_000_000_000));
                assert_eq!(end, want, "{passes} passes beside a signal: {at}");
            }
        }
    }

    /// A fast signal beside an open or a grounded input, noise and an offset of its own at each
    /// range: the passes and ms from three timebases are those of the fast signal's fit, and one
    /// more where that fit ends in the pass of the first look.
    #[test]
    fn an_open_input_costs_no_pass_and_no_time() {
        for (hz, vpp_uv, most) in [
            (1e6, 200e3, [(4, 3_800), (3, 2_850), (3, 2_850)]),
            (1e3, 2e6, [(3, 2_850); 3]),
            (10.0, 2e6, [(3, 4_170); 3]),
        ] {
            for (tb, most) in [TB_DEFAULT, Tb::Us5, Tb::Ns200].into_iter().zip(most) {
                for noise_codes in [0, 2, 3, 4] {
                    for offset_codes in [0.0, 1.0, -1.0, 2.0, -2.0] {
                        let open = Input { offset_codes, ..Input::noise(noise_codes) };
                        let user = user_at(1_000_000, tb, [true, true]);
                        let (n, passes, ms) = auto_with(&user, [Input::sine(hz, vpp_uv), open]);
                        let at =
                            std::format!("{hz} Hz {vpp_uv} uV tb {tb:?} beside {open:?}: {n:?}");
                        assert_eq!(n.ch[1].range, user.ch[1].range, "{at}");
                        assert!(passes <= most.0 && ms <= most.1, "{passes} passes {ms} ms: {at}");
                    }
                }
            }
        }
    }

    /// A rail beside a fast signal: AUTO ends with it centred at the range of its voltage or, flat
    /// near GND, at the user's, after one longer pass more at most than the fit of both takes.
    #[test]
    fn a_rail_costs_one_longer_pass_at_most() {
        for (rail_uv, end_uv, passes_of_fit) in [
            (3.3e6, 500_000, [4, 3, 2]),
            (-3.3e6, 500_000, [4, 3, 2]),
            (200e3, 1_000_000, [4, 4, 4]),
        ] {
            for (tb, most) in [TB_DEFAULT, Tb::Us5, Tb::Ns200].into_iter().zip(passes_of_fit) {
                for noise_codes in [0, 2, 3] {
                    // a quarter of a cycle that never moves on: the crest
                    let dc = Input { phase: 0.25, ..Input::sine(0.0, 2.0 * rail_uv) };
                    let rail = Input { noise_codes, ..dc };
                    let user = user_at(1_000_000, tb, [true, true]);
                    let (n, passes, ms) = auto_with(&user, [Input::sine(1e6, 200e3), rail]);
                    let at =
                        std::format!("tb {tb:?} beside {rail:?}: {passes} passes {ms} ms {n:?}");
                    let end = range_of(end_uv);
                    let centred = centre_pos((rail_uv / 40.0) as i32, 1_000_000, u64::from(end_uv));
                    assert_eq!(n.ch[1].range, end, "{at}");
                    assert!((n.ch[1].pos - centred).abs() <= 1, "{centred} px: {at}");
                    assert!(passes <= most + 1 && ms <= u32::from(most) * 950 + 1425, "{at}");
                }
            }
        }
    }

    /// AUTO beside a fast signal on `other`, `rail` on the other channel `c`: its end and the
    /// timebases of the passes.
    fn auto_beside_rail(user_range: u8, c: usize, rail: Input) -> (Setup, u32, std::vec::Vec<Tb>) {
        let mut user = user_at(1_000_000, TB_DEFAULT, [true, true]);
        user.ch[0].range = user_range;
        user.ch[1].range = user_range;
        let mut inputs = [Input::sine(1e3, 2e6); 2];
        inputs[c] = rail;
        let (mut a, mut s) = (Autoset::new(), Autoset::begin(&user));
        let (mut ms, mut tbs) = (0, std::vec::Vec::new());
        loop {
            (ms, tbs) = (ms + a.pass_ms(&s), [tbs, std::vec![s.tb]].concat());
            let m = ChannelId::each(|ch| Some(inputs[ch.index()].meas(&s, ch)));
            match a.step(&s, m) {
                Step::Again(n) => s = n,
                Step::Done(n) => return (n, ms, tbs),
            }
        }
    }

    /// AUTO from `user_range` beside a fast signal, a `rail_uv` rail on channel `c`: it ends at the
    /// range of the rail, centred, with no pass at `TB_SLOW`.
    fn rail_is_fitted(rail_uv: f64, c: usize, user_range: u8) {
        let dc = Input { phase: 0.25, ..Input::sine(0.0, 2.0 * rail_uv) };
        let (n, ms, tbs) = auto_beside_rail(user_range, c, dc);
        let at =
            std::format!("{rail_uv} uV on ch{c} from range {user_range}: {n:?}, {ms} ms {tbs:?}");
        // 0.33 div at 10 V/div is flat near GND: the range stays, as at 1 V/div with 200 mV
        // (`a_rail_costs_one_longer_pass_at_most`)
        let end = if user_range == RANGE_MAX { RANGE_MAX } else { range_of(500_000) };
        assert_eq!(n.ch[c].range, end, "{at}");
        let centred = centre_pos((rail_uv / 40.0) as i32, 1_000_000, u64::from(vdiv_uv(end)));
        assert!((n.ch[c].pos - centred).abs() <= 1, "{centred} px: {at}");
        // one pass per range up, the last at 500 mV/div, and one longer pass
        assert!(!tbs.contains(&TB_SLOW) && ms <= 7_125, "{at}");
    }

    /// A rail clips at the user's range and at the next ones: the records show the clip level, not
    /// the rail, and that is no slow signal (before: AUTO ended at 1 V/div, after a pass at
    /// 100 ms/div).
    #[test]
    fn a_rail_from_100_mv_div_is_no_slow_signal() {
        rail_is_fitted(3.3e6, 1, range_of(100_000));
    }

    #[test]
    fn a_rail_from_10_mv_div_is_no_slow_signal() {
        rail_is_fitted(3.3e6, 1, RANGE_MIN);
    }

    #[test]
    fn a_rail_that_clips_is_no_slow_signal() {
        for rail_uv in [3.3e6, -3.3e6] {
            for c in [0, 1] {
                for user_range in RANGE_MIN..=RANGE_MAX {
                    rail_is_fitted(rail_uv, c, user_range);
                }
            }
        }
    }

    /// A signal too slow for the counter that never comes near GND, beside a fast one: a record
    /// that clips at a small range tells nothing of its low level, so that is the one of a later
    /// record. It ends on the screen from every range.
    #[test]
    fn a_slow_signal_off_gnd_that_clips_first_is_fitted() {
        for hz in [1.5, 1.23, 0.9, 0.7, 0.4, 0.23, 0.11] {
            for (dc_uv, c) in [(2e6, 0), (-2e6, 1), (3e6, 0)] {
                for user_range in RANGE_MIN..=RANGE_MAX {
                    let mut user = user_at(1_000_000, Tb::Us5, [true, true]);
                    user.ch[c].range = user_range;
                    let mut inputs = [Input::sine(1e6, 2e6); 2];
                    inputs[c] = Input { dc_uv, ..Input::sine(hz, 2e6) };
                    let end = auto_with(&user, inputs).0.ch[c];
                    let code_uv = f64::from(vdiv_uv(end.range)) / f64::from(PX_PER_DIV);
                    let ends = [-1e6, 1e6].map(|v| (dc_uv + v) / code_uv + f64::from(end.pos));
                    let at = std::format!("{hz} Hz at {dc_uv} uV, ch{c} from range {user_range}");
                    assert!(ends.iter().all(|px| px.abs() <= 100.0), "{at}: {end:?} {ends:?}");
                }
            }
        }
    }

    /// Levels that move and then clip in every record: up to the largest range, then done at the
    /// timebase of the source.
    #[test]
    fn a_slow_signal_that_always_clips_ends_at_the_largest_range() {
        let fast = sine(100, 0, Some(1_000_000));
        let clipped = LevelSample { p2p: 2, top: 119, base: 117, mean_milli_code: 118_000 };
        let mut a = Autoset::new();
        let mut s = user_at(100_000, fit_tb(1_000_000), [true, true]);
        let mut slow_passes = 0;
        let end = loop {
            let level = if a.pass == 0 { sine(2, 0, None).level } else { clipped };
            let slow = ChMeas { level, ..sine(2, 0, None) };
            slow_passes += u8::from(s.tb == TB_SLOW);
            match a.step(&s, [Some(fast), Some(slow)]) {
                Step::Again(n) => s = n,
                Step::Done(n) => break n,
            }
        };
        assert!(a.pass <= MAX_PASSES && slow_passes >= 1, "{} passes, {slow_passes} slow", a.pass);
        assert_eq!((end.ch[1].range, end.tb), (RANGE_MAX, fit_tb(1_000_000)));
    }

    /// A 1 kHz sine of 5 codes on CH1 and 80 codes of 1.05 Hz with 4 codes of noise on CH2, which
    /// is all that a record at a fast timebase shows of it.
    #[test]
    fn noise_on_a_slow_signal_does_not_become_the_source() {
        let fast = Input::sine(1e3, 20e3);
        for (tb, phase) in [(Tb::Ms1, 0.405), (Tb::Ms1, 0.905), (Tb::Us5, 0.405), (Tb::Us5, 0.905)]
        {
            let slow = Input { phase, noise_codes: 4, ..Input::sine(1.0526, 320e3) };
            let (n, passes, ms) = auto_with(&user_at(100_000, tb, [true, true]), [fast, slow]);
            let at = std::format!("tb {tb:?} phase {phase}: {passes} passes {ms} ms {n:?}");
            assert_eq!((n.trig_source, n.tb), (ChannelId::Ch1, fit_tb(1_000_000_000)), "{at}");
            assert_eq!(n.ch[1].range, fit_range(320_000, 0) + 1, "{at}");
            assert!(passes < MAX_PASSES, "{at}");
        }
    }

    /// The counter sees the slow signal; the records at the user's timebase show its noise.
    #[test]
    fn noise_does_not_hide_the_period_of_a_counted_signal() {
        for (hz, uv, tb) in
            [(1.9, 2e6, Tb::Us5), (1.9, 2e6, Tb::Ms1), (7.0, 240e3, Tb::Us5), (50.0, 2e6, Tb::Us5)]
        {
            let input = Input { noise_codes: 4, ..Input::sine(hz, uv) };
            let (n, passes, ms) = auto_with(&user_at(1_000_000, tb, [true, false]), [input; 2]);
            let at = std::format!("{hz} Hz {uv} uV tb {tb:?}: {passes} passes {ms} ms {n:?}");
            assert_eq!(n.tb, fit_tb((1e12 / hz) as u64), "{at}");
            assert!(passes <= 5, "{at}");
        }
        // the closest look at 1 kHz: a record at 2 us/div shows a part of it, with noise on it
        let s = user_at(vdiv_uv(SMALL_LOOK_RANGE), Tb::Us2, [true; 2]);
        let (period_ps, record_ps) = (Some(1_000_000_000), Some(551_312));
        let part = ChMeas { period_ps, record_ps, hidden: true, ..sine(31, 0, None) };
        assert_eq!(Autoset::new().or_noise(&s, ChannelId::Ch2, part), part);
    }

    #[test]
    fn a_real_period_is_not_taken_for_noise() {
        let mut user = user_at(10_000, Tb::Ms1, [true, false]);
        user.bw_limit[0] = true;
        let pulse = Input { logic: true, duty: 0.1, ..Input::sine(1e3, 40e3) };
        for (name, input) in [
            ("24 codes", Input::sine(1e3, 9_600.0)),
            ("slow", Input::sine(1.9, 40e3)),
            ("noisy", Input { noise_codes: 4, ..Input::sine(1e3, 40e3) }),
            ("low and noisy", Input { noise_codes: 4, ..Input::sine(1e3, 9_600.0) }),
            ("pulse", pulse),
            ("low pulse", Input { vpp_uv: 9_600.0, noise_codes: 2, ..pulse }),
        ] {
            let period = 1e12 / input.hz;
            let s = Setup { tb: fit_tb(period as u64), ..user };
            let read = input.meas(&s, ChannelId::Ch1).period_ps.map(|p| p as f64 / period);
            assert!(read.is_some_and(|r| (0.98..1.02).contains(&r)), "{name}: {read:?} periods");
            let (n, passes, _) = auto_with(&user, [input; 2]);
            assert_eq!(n.tb, fit_tb(period as u64), "{name}: {passes} passes");
        }
    }

    /// A record of 33 us from 10 mV/div holds up to 70 codes of the slope of a 1 kHz sine of
    /// 250 mVpp, and the noise crosses its middle more than once: AUTO does not end there.
    #[test]
    fn noise_on_the_slope_of_a_tall_signal_is_no_period() {
        let open = Input { noise_at_min: 19, ..Input::noise(0) };
        for phase in 0..40 {
            let phase = 0.96 + f64::from(phase) / 1000.0;
            let sine = Input { noise_at_min: 8, phase, ..Input::sine(1e3, 250e3) };
            let (n, passes, _) = auto_with(&user_at(10_000, Tb::Ns200, [true; 2]), [open, sine]);
            let at = std::format!("phase {phase}: {passes} passes {n:?}");
            assert_eq!((n.trig_source, n.tb), (ChannelId::Ch2, fit_tb(1_000_000_000)), "{at}");
            let fit = fit_range(250_000, 0);
            assert!((fit..=fit + 1).contains(&n.ch[1].range), "{at}");
        }
    }

    /// 10 mVpp beside 200 mVpp, both 1 kHz. The noise can hide the period of the small one in a
    /// record at 20 mV/div. Taken for a slow signal it would get room for more height than it has,
    /// and the tall one 100 mV/div.
    #[test]
    fn a_small_signal_without_a_period_in_one_record_is_not_a_slow_one() {
        let khz = Some(1_000_000_000);
        let noise = ChMeas { period_ps: Some(28_061_395), hidden: true, ..sine(22, 0, None) };
        let mut user = user_at(50_000, Tb::Us200, [true; 2]);
        user.ch[0].range = SMALL_LOOK_RANGE;
        let mut a = Autoset::new();
        let Step::Again(s) = a.step(&Autoset::begin(&user), [Some(noise), Some(sine(102, 0, khz))])
        else {
            panic!("the small signal is measured again");
        };
        assert_eq!((s.ch[0].range, s.tb), (RANGE_MIN, Tb::Us200));
        let Step::Done(n) = a.step(&s, [Some(sine(40, 0, khz)), Some(sine(97, 0, khz))]) else {
            panic!("both are fitted");
        };
        assert_eq!(n.ch.map(|c| vdiv_uv(c.range)), [10_000, 50_000]);
    }

    /// Ten cycles of 1 kHz in 100 ms: the counter gives their mean rate, a tall record the period.
    /// Noise on a part of a slope is as tall, but its levels are 2 codes apart: with its period
    /// AUTO would end at 50 ns/div.
    #[test]
    fn a_tall_burst_keeps_the_period_of_its_cycles() {
        use crate::meas_stream::{SignalLevels, Sums, TimingResult};
        let s = Setup::default();
        let step_ps = 1_000_000_000_000_000 / s.acq().derive().rate_milli_sps();
        let last_rise = (9 * 1_000_000_000 / step_ps * 256) as i64;
        let rise = Sums { sum: 0, count: 10 };
        let update = |max: i8, top: i8| crate::measure::Update {
            levels: SignalLevels {
                n: 600,
                min: -max,
                max,
                top,
                base: -top,
                sum: 0,
                sq: 0,
                tone: None,
            },
            timing: Some(TimingResult { rising: 10, last_rise, rise, ..TimingResult::default() }),
            run_mean: None,
            stats: crate::measure::StatsRaw { events: 10, ticks: 12_500_000 },
        };
        let tall = ch_meas(&update(50, 50), &s, ChannelId::Ch1);
        assert!(
            !tall.hidden && tall.period_ps.is_some_and(|p| p.abs_diff(1_000_000_000) < 1_000_000)
        );
        for (max, top) in [(10, 10), (16, 1)] {
            let noise = ch_meas(&update(max, top), &s, ChannelId::Ch1);
            assert_eq!((noise.hidden, noise.period_ps), (true, Some(10_000_000_000)), "{max}");
        }
    }
}
