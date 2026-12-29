//! Code that `mcu/fw/memory.x` places in the slow flash (every module of this name). It is not
//! limited to events: `crossing_at` also runs for every INTERP display frame and sits here to
//! save fast flash.
use super::*;
use crate::window::Samples;

impl Crossing {
    /// `outputs` at `ratio` (>= MIN_RATIO) per sample: a skip less the nominal one, at most
    /// SPARE + 1 samples, so it fits.
    fn new(outputs: i32, ratio: u16) -> Crossing {
        let r = i32::from(ratio);
        Crossing((8192 * outputs + r).div_euclid(2 * r) as i16)
    }

    /// In outputs at `ratio` per sample, rounded.
    fn at(self, ratio: u16) -> i32 {
        (i32::from(self.0) * i32::from(ratio) + 2048) >> 12
    }
}

impl HeldTrace {
    /// The skip of the INTERP window `win` on the held record of `acq` with the samples `written`:
    /// nominal + the crossing of the record. `found` = the skip of `phase_of` on this read, the
    /// nominal one without a crossing. The trace stops where its first point is the first sample
    /// of the record and its last point the last sample; at `end` it stands there. The cut end of
    /// a record that a stop left incomplete is no such stop: the pan range goes on beyond it.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))]
    pub fn skip(
        &mut self,
        found: u16,
        win: &Window,
        acq: &Acq,
        written: Samples,
        ratio: u16,
    ) -> u16 {
        let (r, first) = (i32::from(ratio), win.first());
        let nominal = i32::from(nominal_skip(win, ratio));
        let crossing = *self.crossing.get_or_insert_with(|| {
            let shown = first..=first + win.span() as i32;
            let in_view = shown.contains(&acq.derive().trig_sample);
            Crossing::new(if in_view { i32::from(found) - nominal } else { 0 }, ratio)
        });
        // the skip that puts point 0 on `sample`
        let on = |sample: i32| (sample - first + i32::from(SPARE)) * r;
        let start = (written.lo == 0).then(|| on(0));
        // SINGLE: the last sample of a full ring is not certain (`TakenRecord::samples`)
        let end = (written.hi + 1 >= acq.depth.samples())
            .then(|| on(written.hi as i32 - 1) - (i32::from(win.win_len) - 1));
        let free = nominal + crossing.at(ratio);
        let skip = match (self.end, start, end) {
            (Some(RecordEnd::First), Some(start), _) => start,
            (Some(RecordEnd::Last), _, Some(end)) => end,
            _ => free.max(start.unwrap_or(free)).min(end.unwrap_or(i32::MAX)),
        };
        skip.clamp(0, 2 * i32::from(SPARE) * r) as u16
    }

    /// `skip` where no crossing is looked for: that of the record holds if it is known, else the
    /// trace is at the nominal place. None = `win` is no INTERP window.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))]
    pub fn known_skip(mut self, win: &Window, acq: &Acq, written: Samples) -> Option<u16> {
        let (_, ratio) = win.interp_source()?;
        Some(self.skip(nominal_skip(win, ratio), win, acq, written, ratio))
    }
}

/// `crossing_out` from its sample bracket `m` (`bracket`): `phase_of` finds the bracket once for
/// the crossing and the step check (flash growth). Never inlined, size-optimised and placed in
/// the cold zone: the fit's per-column glue would take fast flash; its cycles are
/// `drawn_point`'s 8-tap points (hot, one copy), the glue is a few instructions per column.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
pub(super) fn crossing_at(x: &[i8], trig: i32, m: i32, e: Edge, ratio: u16) -> i32 {
    let sg = |c: i8| if e.falling { c.saturating_neg() } else { c };
    let l = i32::from(if e.falling { -e.level } else { e.level });
    let r = i32::from(ratio);
    let y = |o: i32| drawn_point(x, e.falling, m, ratio, o);
    // the column of output o draws the outputs o - 1 and o: drawn(j) = y(j - 1), its mid point 2 x
    // = drawn(o) + drawn(o + 1)
    let drawn = |j: i32| y(j - 1);
    // the column whose span reaches the first output at or above the level (output ratio = sample
    // m is) from the one before it: the fit's reference column
    let k = (1..r).find(|&k| y(k).is_some_and(|code| code >= l)).unwrap_or(r) + 1;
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
/// in the cold zone with `ets_place` inlined into it (the sinc search is off the fast flash).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // ETS-only, once per ETS record; size over speed
pub fn with_place(p: crate::hold::EtsPhase, t: &Take, gain: i16) -> crate::hold::EtsPhase {
    let Take { x, win, acq, edge, .. } = *t;
    if !p.ok {
        return p;
    }
    let trig = trig_index(win, acq);
    match bracket(x, trig, edge).and_then(|m| ets_place(t, trig, m, gain)) {
        Some(place) => crate::hold::EtsPhase { place, ..p },
        None => crate::hold::EtsPhase { ok: false, ..p },
    }
}
