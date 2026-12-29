//! The end of AUTO with a signal on both channels: CH1 above CH2, both complete on the screen and
//! at least 1 division between them.

use super::{Autoset, COUNTED_CODES, ChMeas, Levels, MEAN_CODES, Step, code_uv};
use crate::channel::ChannelId;
use crate::fe::{POS_SPAN, PX_PER_DIV, RANGE_MAX};
use crate::setup::Setup;

/// The upper edge of the screen from its centre: 4 divisions.
const EDGE_PX: i64 = 4 * PX_PER_DIV as i64;
/// How much nearer to an edge or to the other trace a trace may come than its levels say: the
/// offset of another range or position, and 1 px of rounding.
const MARGIN_PX: i64 = MEAN_CODES + 1;
/// The least distance between the levels of the two traces.
const GAP_PX: i64 = PX_PER_DIV as i64 + 2 * MARGIN_PX;
/// How far apart two records can show the same level of one signal: offset, gain error and noise of
/// both channels.
const SAME_PX: i64 = 10;
/// The tallest that one signal on both channels is shown, without its noise: 2.8 divisions, between
/// the common heights of 2.5 and 3 divisions. Two traces of 3 divisions and their noise are as tall
/// as the screen has room for: there each record would decide anew.
const BOTH_PX: i64 = 70;
/// The peak-to-peak noise of an input, which its levels include.
const INPUT_NOISE_UV: i64 = 5_000;
/// The room beside a level, to the edge and to that of the other channel: a signal below
/// `COUNTED_CODES` shows only its mean, and all of it can lie on one side of that.
const LEVEL_PX: i64 = COUNTED_CODES as i64 + MARGIN_PX;

/// The lowest and the highest level of a signal in uV from GND, as placed.
#[derive(Clone, Copy)]
struct Trace {
    lo_uv: i64,
    hi_uv: i64,
}

/// A trace placed on the screen: the GND marker and the lowest point, px from the screen centre.
struct Placed {
    pos: i64,
    lowest: i64,
}

impl Trace {
    /// The `levels` of channel `ch`, CH2 upside down: the lower trace is placed as the upper one.
    fn shown(ch: ChannelId, levels: Levels) -> Trace {
        let (lo, hi) = levels.ends_uv();
        let (lo_uv, hi_uv) = if ch == ChannelId::Ch2 { (-hi, -lo) } else { (lo, hi) };
        Trace { lo_uv, hi_uv }
    }

    /// `shown` with the room that the signal needs. One without a period in its records can be
    /// taller than they showed (as at `TB_SLOW`): it has room for a quarter of the height they
    /// showed at each end. If they showed it on one side of GND only, that can be a small part:
    /// towards the edge of the screen it then has as much room as centred at `range`, the one that
    /// fits the part.
    fn of(ch: ChannelId, levels: Levels, range: u8) -> Trace {
        let shown = Trace::shown(ch, levels);
        if levels.signal {
            return shown;
        }
        let Trace { lo_uv, hi_uv } = shown;
        let room_uv = (hi_uv - lo_uv) / 4;
        let part = lo_uv > 0 || hi_uv < 0;
        let reach_uv = if part { EDGE_PX * code_uv(range) } else { 0 };
        let hi_uv = (hi_uv + room_uv).max(lo_uv.midpoint(hi_uv) + reach_uv);
        Trace { lo_uv: lo_uv - room_uv, hi_uv }
    }

    /// Its lowest and highest point in px from GND at `range`.
    fn px(&self, range: u8) -> (i64, i64) {
        let uv = code_uv(range);
        (self.lo_uv.div_euclid(uv), -(-self.hi_uv).div_euclid(uv))
    }

    /// At `range` with its highest point `edge_px` below the upper edge, or as near to that as the
    /// position span allows. None: beyond the edge there.
    fn below_edge(&self, range: u8, edge_px: i64) -> Option<Placed> {
        let (lo, hi) = self.px(range);
        let span = i64::from(POS_SPAN);
        let pos = (EDGE_PX - edge_px - hi).clamp(-span, span);
        (pos + hi <= EDGE_PX - MARGIN_PX).then_some(Placed { pos, lowest: pos + lo })
    }

    /// At `range` it fits the upper half of the screen, with half of the gap below it.
    fn fits_half(&self, range: u8) -> bool {
        self.below_edge(range, MARGIN_PX).is_some_and(|p| 2 * p.lowest >= GAP_PX)
    }
}

/// The signal of these `levels` is taller than `BOTH_PX` at `range`, as its records showed it: the
/// room of a `Trace` is not shown.
fn tall(levels: &Levels, range: u8) -> bool {
    let (lo, hi) = levels.ends_uv();
    hi - lo - INPUT_NOISE_UV > BOTH_PX * code_uv(range)
}

/// The levels of CH1 and CH2 are those of one signal: both ends within `SAME_PX` of the smaller of
/// `ranges`. The levels as the records showed them: the room of a `Trace` lies towards another edge
/// of the screen on each channel.
fn same_signal(levels: [Levels; 2], ranges: [u8; 2]) -> bool {
    let [(lo1, hi1), (lo2, hi2)] = levels.map(|l| l.ends_uv());
    let apart_uv = lo1.abs_diff(lo2).max(hi1.abs_diff(hi2)) as i64;
    apart_uv <= SAME_PX * code_uv(ranges[0].min(ranges[1]))
}

/// The positions of CH1 and CH2 (`Trace`s, CH2 upside down) at `ranges`, each `edge_px` from its
/// edge or as near to that as the position span allows. None: less than `gap_px` apart there, or
/// one is beyond its edge.
fn at_edges(t: &[Trace; 2], ranges: [u8; 2], edge_px: i64, gap_px: i64) -> Option<[i32; 2]> {
    let up = t[0].below_edge(ranges[0], edge_px)?;
    let low = t[1].below_edge(ranges[1], edge_px)?;
    (up.lowest + low.lowest >= gap_px).then_some([up.pos as i32, -low.pos as i32])
}

/// `at_edges`, `GAP_PX` or more apart and as far from the edges as that allows, at most half of the
/// free height.
fn positions(t: &[Trace; 2], ranges: [u8; 2]) -> Option<[i32; 2]> {
    let height = |(lo, hi)| hi - lo;
    let free = 2 * EDGE_PX - height(t[0].px(ranges[0])) - height(t[1].px(ranges[1]));
    let even = (free / 4).min((free - GAP_PX) / 2);
    (MARGIN_PX..=even).rev().find_map(|edge_px| at_edges(t, ranges, edge_px, GAP_PX))
}

/// Ranges and positions that show CH1 and CH2, signals of these `levels`, apart, from `ranges`, the
/// smallest that fit each alone. Where both do not fit there, a channel that does not fit its half
/// of the screen goes up. One signal on both has one range: the larger, and both go up, also when
/// both are `tall`. None: a channel without a signal, or a DC part moves CH1 so far below GND, or
/// CH2 above it, that at `RANGE_MAX` the position span does not bring it into its half.
fn apart(levels: [Option<Levels>; 2], mut ranges: [u8; 2]) -> Option<([u8; 2], [i32; 2])> {
    let levels = [levels[0]?, levels[1]?];
    let traces = ChannelId::each(|ch| Trace::of(ch, levels[ch.index()], ranges[ch.index()]));
    loop {
        let same = same_signal(levels, ranges);
        if same {
            ranges = [ranges[0].max(ranges[1]); 2];
        }
        let tall = same && ranges[0] < RANGE_MAX && levels.iter().all(|l| tall(l, ranges[0]));
        if let Some(pos) = positions(&traces, ranges).filter(|_| !tall) {
            return Some((ranges, pos));
        }
        let up = [0, 1].map(|c| ranges[c] < RANGE_MAX && (same || !traces[c].fits_half(ranges[c])));
        if up == [false; 2] {
            return None;
        }
        ranges = [0, 1].map(|c| ranges[c] + u8::from(up[c]));
    }
}

/// The range of one signal on both channels that are not put `apart`, as one of them shows nothing
/// but a level (a small ripple on a rail): the larger of `ranges`; and the positions: CH1 at the
/// upper edge and CH2 at the lower one, or `pos` where the position span does not let them that far
/// apart. None: not one signal, or a channel shows no more than an open input does.
fn one_range(
    levels: [Option<Levels>; 2],
    ranges: [u8; 2],
    pos: [i32; 2],
) -> Option<([u8; 2], [i32; 2])> {
    let levels = [levels[0]?, levels[1]?];
    let on = levels.iter().all(|l| l.signal || l.move_apart() || l.off_gnd());
    if !(on && same_signal(levels, ranges)) {
        return None;
    }
    let ranges = [ranges[0].max(ranges[1]); 2];
    let traces = ChannelId::each(|ch| Trace::shown(ch, levels[ch.index()]));
    Some((ranges, at_edges(&traces, ranges, LEVEL_PX, LEVEL_PX).unwrap_or(pos)))
}

impl Autoset {
    /// The levels of one slow signal on both channels: those of all its records on either one.
    /// None: a channel has a period or shows no more than an open input does, or the two differ.
    pub(super) fn one_slow_levels(&self) -> Option<Levels> {
        let [a, b] = ChannelId::each(|ch| self.still(ch).filter(Levels::slow));
        a.zip(b).filter(|(a, b)| !self.differ && a.meet(b)).map(|(a, b)| a.with(b))
    }

    /// Adds the levels of the records `m` at Setup `s`; true = both channels show those of a slow
    /// signal or a rail and are fitted from them: alike if it is one signal on both, else each from
    /// its own.
    pub(super) fn both_slow(&mut self, s: &Setup, m: &[Option<ChMeas>; 2]) -> bool {
        let ([Some(a), Some(b)], [true, true]) = (*m, s.ch.map(|c| c.on)) else { return false };
        let limit = self.clip_limit();
        let [uv1, uv2] = s.ch.map(|c| code_uv(c.range));
        let mean = |cm: &ChMeas, uv: i64| i64::from(cm.level.mean_milli_code) * uv / 1000;
        let above_uv = mean(&a, uv1) - mean(&b, uv2);
        // a level that clips is only a bound: the signal is further out
        let (high, low) = if above_uv > 0 { (a, b) } else { (b, a) };
        let bound = high.level.base <= -limit || low.level.top >= limit;
        self.differ |= !bound && above_uv.abs() > SAME_PX * (uv1 + uv2) / 2;
        if a.periodic() || b.periodic() || self.levels.iter().flatten().any(|l| l.signal) {
            return false;
        }
        self.levels_move(s, ChannelId::Ch1, &a);
        self.levels_move(s, ChannelId::Ch2, &b);
        ChannelId::each(|ch| self.still(ch).is_some_and(|l| l.slow())) == [true; 2]
    }

    /// AUTO ends with `n`, two signals apart: from their levels, without a pass more. One signal on
    /// both channels has one range, also where they are not put apart. The trigger level stays at
    /// the same voltage where that takes a larger range, if an edge of the source still passes it
    /// there (`Levels::trig_level_px`).
    pub(super) fn done(&self, mut n: Setup) -> Step {
        let levels = self.one_slow_levels().map_or(self.levels, |l| [Some(l); 2]);
        let signals = levels.map(|l| l.filter(|l| l.signal || l.move_apart()));
        let (ranges, pos) = (n.ch.map(|c| c.range), n.ch.map(|c| c.pos));
        let end = apart(signals, ranges).or_else(|| one_range(self.levels, ranges, pos));
        let src = n.trig_source.index();
        let mean_uv = i64::from(n.trig_level_px) * code_uv(n.ch[src].range);
        if let Some((ranges, pos)) = end {
            for c in 0..2 {
                (n.ch[c].range, n.ch[c].pos) = (ranges[c], pos[c]);
            }
        }
        let range = n.ch[src].range;
        n.trig_level_px = (mean_uv / code_uv(range)) as i32;
        if let Some(l) = signals[src] {
            n.trig_level_px = l.trig_level_px(n.trig_level_px, range, n.bw_limit[src]);
        }
        Step::Done(n)
    }
}
