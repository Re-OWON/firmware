//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

/// `crossing_out` from its sample bracket `m` (`bracket`): `phase_of` finds the bracket once for
/// the crossing and the step check (flash growth). Never inlined, size-optimised and placed in
/// the cold zone (fw memory.x): the fit's per-column glue is ~0.9 KB of fast flash; its cycles
/// are `drawn_point`'s 8-tap points (hot, one copy), the glue is a few instructions per column.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
pub(super) fn crossing_at(x: &[i8], trig: i32, m: i32, e: Edge, ratio: u16, vectors: bool) -> i32 {
    let sg = |c: i8| if e.falling { c.saturating_neg() } else { c };
    let l = i32::from(if e.falling { -e.level } else { e.level });
    let r = i32::from(ratio);
    let y = |o: i32| drawn_point(x, e.falling, m, ratio, o);
    // the column of output o draws outputs o - back and o + 1 - back (back = 1: vectors, 0: join):
    // drawn(j) = y(j - back), its mid point 2 x = drawn(o) + drawn(o + 1)
    let back_cols = i32::from(vectors);
    let drawn = |j: i32| y(j - back_cols);
    // the column whose span reaches the first output at or above the level (output ratio = sample
    // m is) from the one before it: the fit's reference column
    let k = (1..r).find(|&k| y(k).is_some_and(|code| code >= l)).unwrap_or(r) + back_cols;
    let (lo, hi) = x.iter().fold((i8::MAX, i8::MIN), |(lo, hi), &c| (lo.min(sg(c)), hi.max(sg(c))));
    let band =
        ((i32::from(hi) - i32::from(lo)) / 4).min((i32::from(hi) - l).min(l - i32::from(lo)) / 2);
    // sums of the fit: n, x, y, xx, xy (x = output - k, y = 2 x the mid point) (i32: n <= 2 ratio
    // + 2 columns, |dx| <= ratio + 1, |dy| <= 256: the sums stay below 2^31 up to ratio 600, the
    // window's 300 outputs bound it; the products below are formed in i64)
    let mut f = [0i32; 5];
    let mut add = |o: i32, value: i32| {
        let (dx, dy) = (o - k, value);
        f[0] += 1;
        f[1] += dx;
        f[2] += dy;
        f[3] += dx * dx;
        f[4] += dx * dy;
    };
    // each side walks the columns from k (side 0, up) / k - 1 (side 1, down); a column's mid
    // point is the sum of its two drawn points, one of which the previous column had: one `drawn`
    // per column. One loop body for both sides (a `for` over the two sides unrolls into two
    // copies: flash)
    let mut ends = [k, k - 1];
    let (mut side, mut o, mut last, c0) = (0usize, k, None, drawn(k));
    let mut shared = c0;
    loop {
        let step = 1 - 2 * side as i32;
        if let (Some(p), Some(q)) = (shared, drawn(o + i32::from(step > 0))) {
            let value = p + q;
            let back = last.is_some_and(|p: i32| (value - p) * step < 0);
            if (o == k || o == k - 1)
                || !((value - 2 * l).abs() > 2 * band || (o - k).abs() > r || back)
            {
                add(o, value);
                (ends[side], last, shared) = (o, Some(value), Some(q));
                o += step;
                continue;
            }
        }
        if side == 1 {
            break;
        }
        (side, o, last, shared) = (1, k - 1, None, c0);
    }
    let [n, sx, sy, sxx, sxy] = f.map(i64::from);
    let (b_num, b_den) = (n * sxy - sx * sy, n * sxx - sx * sx);
    // crossing - k = (sx + (n l - sy) b_den / b_num) / n, rounded; a flat fit (b_num <= 0:
    // ringing) = the first output
    let d = if b_num > 0 {
        let (num, den) = (sx * b_num + (n * 2 * i64::from(l) - sy) * b_den, n * b_num);
        ((2 * num + den).div_euclid(2 * den) as i32).clamp(ends[1] - k, ends[0] - k)
    } else {
        0
    };
    (m - 1 - trig) * r + k + d
}

/// `phase_of`'s phase with the ETS placement (`ets_place`; only on an ETS read: Sample never pays
/// the sinc search); no placement in range = not ok. Never inlined: once per ETS record, placed
/// in the cold zone with `ets_place` inlined into it (fw memory.x cold block, the sinc search is
/// off the fast flash).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // ETS-only, once per ETS record; size over speed
pub fn with_place(p: crate::hold::EtsPhase, t: &Take, gain: i16) -> crate::hold::EtsPhase {
    let Take { x, win, acq, ratio, edge, vectors } = *t;
    if !p.ok {
        return p;
    }
    let trig = trig_index(win, acq);
    match bracket(x, trig, edge)
        .and_then(|m| ets_place(x, trig, m, edge, win, ratio, vectors, gain))
    {
        Some(place) => crate::hold::EtsPhase { place, ..p },
        None => crate::hold::EtsPhase { ok: false, ..p },
    }
}
