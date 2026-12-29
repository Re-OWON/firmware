//! The end of AUTO with a signal on both channels: CH1 above CH2, both complete on the screen and
//! at least 1 division between them.

use super::{Autoset, ChMeas, Levels, MEAN_CODES, Step, code_uv};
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
    /// That of channel `ch`, CH2 upside down: the lower trace is placed as the upper one. A signal
    /// without a period in its records can be taller than they showed (as at `TB_SLOW`): it has
    /// room for a quarter of the height they showed at each end. If they showed it on one side of
    /// GND only, that can be a small part: towards the edge of the screen it then has as much room
    /// as centred at `range`, the one that fits the part.
    fn of(ch: ChannelId, levels: Levels, range: u8) -> Trace {
        let (lo, hi) = levels.ends_uv();
        let (lo_uv, hi_uv) = if ch == ChannelId::Ch2 { (-hi, -lo) } else { (lo, hi) };
        if levels.signal {
            return Trace { lo_uv, hi_uv };
        }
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

    /// At `range` it is taller than `BOTH_PX`.
    fn tall(&self, range: u8) -> bool {
        self.hi_uv - self.lo_uv - INPUT_NOISE_UV > BOTH_PX * code_uv(range)
    }
}

/// The levels of CH1 and CH2 are those of one signal: both ends within `SAME_PX` of the smaller of
/// `ranges`. The levels as the records showed them: the room of a `Trace` lies towards another edge
/// of the screen on each channel.
fn same_signal(levels: [Levels; 2], ranges: [u8; 2]) -> bool {
    let [(lo1, hi1), (lo2, hi2)] = levels.map(|l| l.ends_uv());
    let apart_uv = lo1.abs_diff(lo2).max(hi1.abs_diff(hi2)) as i64;
    apart_uv <= SAME_PX * code_uv(ranges[0].min(ranges[1]))
}

/// The positions of the `upper` and the `lower` trace (upside down) at `ranges`: half of the free
/// height or, if that is more, `GAP_PX` between them and the rest at the edges. Where the position
/// span does not allow that, both are at the edges. None: not `GAP_PX` apart there either.
fn positions(upper: Trace, lower: Trace, ranges: [u8; 2]) -> Option<[i32; 2]> {
    let height = |(lo, hi)| hi - lo;
    let free = 2 * EDGE_PX - height(upper.px(ranges[0])) - height(lower.px(ranges[1]));
    [(free / 4).min((free - GAP_PX) / 2), MARGIN_PX].into_iter().find_map(|edge_px| {
        let up = upper.below_edge(ranges[0], edge_px)?;
        let low = lower.below_edge(ranges[1], edge_px)?;
        (up.lowest + low.lowest >= GAP_PX).then_some([up.pos as i32, -low.pos as i32])
    })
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
        let tall = same && ranges[0] < RANGE_MAX && traces.iter().all(|t| t.tall(ranges[0]));
        if let Some(pos) = positions(traces[0], traces[1], ranges).filter(|_| !tall) {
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
/// but a level (a small ripple on a rail): the larger of `ranges`. None: not one signal, or a
/// channel shows no more than an open input does.
fn one_range(levels: [Option<Levels>; 2], ranges: [u8; 2]) -> Option<u8> {
    let levels = [levels[0]?, levels[1]?];
    let on = levels.iter().all(|l| l.signal || l.move_apart() || l.off_gnd());
    (on && same_signal(levels, ranges)).then_some(ranges[0].max(ranges[1]))
}

impl Autoset {
    /// The levels of one slow signal on both channels: those of all its records on either one. None:
    /// a channel has a period or shows no more than an open input does, or the two differ.
    pub(super) fn one_slow_levels(&self) -> Option<Levels> {
        let [a, b] = ChannelId::each(|ch| self.still(ch).filter(|l| l.move_apart() || l.on_one_side()));
        a.zip(b).filter(|(a, b)| !self.differ && a.meet(b)).map(|(a, b)| a.with(b))
    }

    /// Adds the levels of the records `m` at Setup `s`; true = they are those of one slow signal on
    /// both channels, which are then fitted alike.
    pub(super) fn one_slow(&mut self, s: &Setup, m: &[Option<ChMeas>; 2]) -> bool {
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
        self.one_slow_levels().is_some()
    }

    /// The records `m`, on one slow signal without a period that only one channel shows: that is
    /// one of its noise.
    pub(super) fn one_period(&self, m: [Option<ChMeas>; 2]) -> [Option<ChMeas>; 2] {
        let noise = self.one_slow_levels().is_some()
            && m.iter().flatten().any(|cm| cm.period_ps.is_none());
        m.map(|cm| cm.map(|cm| match noise && !cm.hidden {
            true => ChMeas { period_ps: None, ..cm },
            false => cm,
        }))
    }

    /// AUTO ends with `n`, two signals apart: from their levels, without a pass more. One signal on
    /// both channels has one range, also where they are not put apart. Where that takes a larger
    /// range, the trigger level stays at the same voltage.
    pub(super) fn done(&self, mut n: Setup) -> Step {
        let levels = self.one_slow_levels().map_or(self.levels, |l| [Some(l); 2]);
        let signals = levels.map(|l| l.filter(|l| l.signal || l.move_apart()));
        let (ranges, pos) = (n.ch.map(|c| c.range), n.ch.map(|c| c.pos));
        let end = apart(signals, ranges)
            .or_else(|| one_range(self.levels, ranges).map(|range| ([range; 2], pos)));
        if let Some((ranges, pos)) = end {
            let src = n.trig_source.index();
            let level_uv = i64::from(n.trig_level_px) * code_uv(n.ch[src].range);
            n.trig_level_px = (level_uv / code_uv(ranges[src])) as i32;
            for c in 0..2 {
                (n.ch[c].range, n.ch[c].pos) = (ranges[c], pos[c]);
            }
        }
        Step::Done(n)
    }
}
