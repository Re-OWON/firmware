//! The streaming measure (meas_stream.rs) and the MCU FFT (fft_mcu.rs) against plain references
//! worked out over the whole record at once: `timing_by_definition` for the edges, the f64 spectrum
//! of `fft_ref` for the FFT. The records are random walks, noisy squares with samples on the level
//! thresholds, sines, flat input, noise and impulses, cut into the firmware's 64-pop pieces or into
//! random ones.
use crate::fft::Window;
use crate::take::FftSize;
use crate::{fft_mcu as new_fft, meas_stream as new_ms};

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u32 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) as u32
    }
    fn below(&mut self, n: u32) -> u32 {
        self.next() % n
    }
    fn code(&mut self, lo: i32, hi: i32) -> i8 {
        (lo + self.below((hi - lo + 1) as u32) as i32) as i8
    }
}

/// Record shapes: random walk, noisy square (two levels + rare samples on and next to the
/// mid/threshold codes), sine, flat, uniform noise, impulses.
fn record(r: &mut Lcg, n: usize) -> Vec<i8> {
    match r.below(6) {
        0 => {
            let mut v = i32::from(r.code(-100, 100));
            (0..n)
                .map(|_| {
                    v = (v + r.below(7) as i32 - 3).clamp(-128, 127);
                    v as i8
                })
                .collect()
        }
        1 => {
            let lo = i32::from(r.code(-128, 0));
            let hi = (lo + 2 + r.below(200) as i32).min(127);
            let p = 4 + r.below(600) as usize;
            let d = 1 + r.below(p as u32 - 1) as usize;
            (0..n)
                .map(|i| {
                    let base = if i % p < d { hi } else { lo };
                    // rare samples on every code between the levels: each threshold (hi90/lo10/mid
                    // +-fit/hyst) gets hit, also right before / after a plateau sample (the
                    // fast-path entry and exit compares)
                    let v = match r.below(24) {
                        0 => (lo + hi) / 2 + r.below(5) as i32 - 2,
                        1 => base + r.below(3) as i32 - 1,
                        2 | 3 => lo + r.below((hi - lo + 1) as u32) as i32,
                        _ => base,
                    };
                    v.clamp(-128, 127) as i8
                })
                .collect()
        }
        2 => {
            let a = 1.0 + f64::from(r.below(127));
            let p = 3.0 + f64::from(r.below(3000)) / 7.0;
            let o = f64::from(r.below(21)) - 10.0;
            (0..n)
                .map(|i| {
                    (a * libm::sin(2.0 * core::f64::consts::PI * i as f64 / p) + o)
                        .round()
                        .clamp(-128.0, 127.0) as i8
                })
                .collect()
        }
        3 => vec![r.code(-128, 127); n],
        4 => {
            let (lo, hi) = (i32::from(r.code(-128, 0)), i32::from(r.code(0, 127)));
            (0..n).map(|_| r.code(lo, hi)).collect()
        }
        _ => {
            let b = r.code(-50, 50);
            (0..n).map(|_| if r.below(400) == 0 { r.code(-128, 127) } else { b }).collect()
        }
    }
}

fn pops(x: &[i8]) -> Vec<u16> {
    x.iter().map(|&c| i16::from(c) as u16).collect()
}

fn chunks(r: &mut Lcg, p: &[u16]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    let fixed = r.below(2) == 0;
    while i < p.len() {
        let n = if fixed { 64 } else { 1 + r.below(300) as usize }.min(p.len() - i);
        out.push((i, n));
        i += n;
    }
    out
}

fn sums_of(times: &[i64]) -> new_ms::Sums {
    new_ms::Sums { sum: times.iter().sum(), count: times.len() as u32 }
}

/// The rising edges that count, and the high and the low widths, of the `edges` (rising, time) of a
/// record; `swings` = its edges that swing from 10 % to 90 %.
fn counted_edges(
    edges: &[(bool, i64)],
    hyst: i64,
    swings: usize,
) -> (Vec<i64>, new_ms::Sums, new_ms::Sums) {
    let widths = |high: bool| {
        sums_of(
            &edges
                .windows(2)
                .filter(|w| w[0].0 == high)
                .map(|w| w[1].1 - w[0].1)
                .collect::<Vec<_>>(),
        )
    };
    let mut rises: Vec<i64> = edges.iter().filter(|e| e.0).map(|e| e.1).collect();
    // Noise makes short high parts at a slow edge. Below a hyst of 8 codes, with a part of 12
    // samples or more, and when fewer edges swing from 10 % to 90 %, the edges that count are those
    // of the parts longer than 1/6 of the longest one up to them, from the last part on that is
    // longer than 6 times all before it.
    let highs: Vec<(i64, i64)> =
        edges.windows(2).filter(|w| w[0].0).map(|w| (w[0].1, w[1].1 - w[0].1)).collect();
    let longest = |parts: &[(i64, i64)]| parts.iter().map(|p| p.1).max().unwrap_or(0);
    let from = (0..highs.len()).rev().find(|&i| highs[i].1 > 6 * longest(&highs[..i])).unwrap_or(0);
    let long: Vec<i64> = (from..highs.len())
        .filter(|&i| 6 * highs[i].1 > longest(&highs[..=i]))
        .map(|i| highs[i].0)
        .collect();
    let noise = long.len() >= 2 && long.len() < highs.len() && swings <= long.len() + 1;
    // The widths are the high and the low time from the first of these edges to the last, per
    // period, unless a high part is longer than the mean period.
    let (mut high, mut low) = (widths(true), widths(false));
    if hyst < 16 && longest(&highs) >= 12 * 256 && noise {
        rises = long;
        let (first, last) = (rises[0], rises[rises.len() - 1]);
        let periods = rises.len() as i64 - 1;
        if longest(&highs) * periods <= last - first {
            let time = |up: bool| {
                let within = |t: i64| (first..last).contains(&t);
                let parts = edges.windows(2).filter(|w| w[0].0 == up && within(w[0].1));
                new_ms::Sums { sum: parts.map(|w| w[1].1 - w[0].1).sum(), count: periods as u32 }
            };
            (high, low) = (time(true), time(false));
        }
    }
    (rises, high, low)
}

/// The mean of these widths is at most 20/19 of the shortest part of the record.
fn alike(widths: new_ms::Sums, shortest: Option<i64>) -> bool {
    shortest.is_none_or(|s| 19 * widths.sum <= 20 * s * i64::from(widths.count))
}

/// The widths of uneven cycles without those that alone hold missed cycles: their mean in whole
/// percent of their shortest part is more than 11 above that of the others, which is at most 115.
fn drop_missed(widths: [new_ms::Sums; 2], shortest: [Option<i64>; 2]) -> [new_ms::Sums; 2] {
    let stretch = |i: usize| {
        let (w, least) = (widths[i], shortest[i].unwrap_or(0));
        100 * w.sum / (least * i64::from(w.count)).max(1)
    };
    [0, 1].map(|i| {
        let missed = stretch(1 - i) <= 115 && stretch(i) > stretch(1 - i) + 11;
        if missed { new_ms::Sums::default() } else { widths[i] }
    })
}

/// The times between the `edges` are uneven because the frequency varies: more than 3 of them rise,
/// no part is more than 15/8
/// of its neighbour, the mean high and low widths differ by at most 1/32 of their sum, and the
/// shortest high and low part together are longer than 2 1/16 samples.
fn frequency_varies(edges: &[(bool, i64)]) -> bool {
    let parts: Vec<i64> = edges.windows(2).map(|w| w[1].1 - w[0].1).collect();
    let (one, other): (Vec<i64>, Vec<i64>) = (
        parts.iter().copied().step_by(2).collect(),
        parts.iter().copied().skip(1).step_by(2).collect(),
    );
    let (Some(a), Some(b)) = (one.iter().min(), other.iter().min()) else {
        return false;
    };
    let (n, m) = (one.len() as i64, other.len() as i64);
    let (x, y) = (one.iter().sum::<i64>() * m, other.iter().sum::<i64>() * n);
    edges.iter().filter(|e| e.0).count() > 3
        && parts.windows(2).all(|w| 8 * w[0].max(w[1]) <= 15 * w[0].min(w[1]))
        && 32 * (x - y).abs() <= x + y
        && a + b > 2 * 256 + 16
}

/// The shortest high (`up`) or low part between the edges (rising, time).
fn shortest_part(edges: &[(bool, i64)], up: bool) -> Option<i64> {
    let parts = edges.windows(2).filter(|w| w[0].0 == up && w[1].0 != up);
    parts.map(|w| w[1].1 - w[0].1).min()
}

/// Up to 3 rising edges, all of the record, are not told from those of noise: more than two edges
/// do not swing from 10 % to 90 %, and a part is shorter than half the mean `widths` of its kind.
fn few_and_noisy(
    edges: &[(bool, i64)],
    rises: usize,
    widths: [new_ms::Sums; 2],
    swings: u32,
) -> bool {
    let short = edges.windows(2).any(|w| {
        let (width, all) = (i128::from(w[1].1 - w[0].1), widths[usize::from(w[0].0)]);
        i128::from(all.sum) * 100 / (width * i128::from(all.count)).max(1) > 200
    });
    let all = rises == edges.iter().filter(|e| e.0).count();
    all && rises <= 3 && short && edges.len() > swings as usize + 2
}

/// Before the first or after the last rising edge the record of `len` samples goes on for more than
/// eight of the mean periods that the edges which count (`rises`) give: a signal would rise there.
fn ends_without_rise(edges: &[(bool, i64)], rises: &[i64], len: usize) -> bool {
    let all: Vec<i64> = edges.iter().filter(|e| e.0).map(|e| e.1).collect();
    let (&[start, .., stop], &[first, .., last]) = (&all[..], rises) else {
        return false;
    };
    let limit = 8 * (last - first);
    [start, len as i64 * 256 - stop].iter().any(|t| t * (rises.len() as i64 - 1) > limit)
}

/// The high, the low parts are all made by noise: the piece of such a part that the record of `len`
/// samples begins or ends with is more than 5/4 of all whole ones together. Only with at most two
/// swings, and two edges or more beside them.
fn outlasted_by_an_end(edges: &[(bool, i64)], swings: u32, len: usize) -> [bool; 2] {
    let (Some(first), Some(last)) = (edges.first(), edges.last()) else {
        return [false; 2];
    };
    let ends = [(!first.0, first.1), (last.0, len as i64 * 256 - last.1)];
    [true, false].map(|high| {
        let parts = edges.windows(2).filter(|w| w[0].0 == high);
        let whole: i64 = parts.map(|w| w[1].1 - w[0].1).sum();
        let longer = ends.iter().any(|&(kind, time)| kind == high && 4 * time > 5 * whole);
        swings <= 2 && edges.len() >= swings as usize + 2 && longer
    })
}

/// The states beyond mid + hyst (true) and mid - hyst that `y` enters, each with its first sample;
/// the state the record starts in is no edge.
fn states_entered(y: &[i64], mid: i64, hyst: i64) -> Vec<(bool, usize)> {
    let mut entered: Vec<(bool, usize)> = Vec::new();
    for (i, &v) in y.iter().enumerate() {
        let up = v >= mid + hyst;
        if (up || v <= mid - hyst) && entered.last().is_none_or(|&(was, _)| was != up) {
            entered.push((up, i));
        }
    }
    entered
}

/// The variance of the times between the `rises` is above 1/even of their mean squared.
fn vary(rises: &[i64], even: i128) -> bool {
    let gaps: Vec<i128> = rises.windows(2).map(|w| i128::from(w[1] - w[0])).collect();
    let (n, sum) = (gaps.len() as i128, gaps.iter().sum::<i128>());
    let variance_n2 = n * gaps.iter().map(|g| g * g).sum::<i128>() - sum * sum;
    even * variance_n2 > sum * sum
}

/// The high, the low `widths` without those that noise makes, and without unlike ones when there is
/// one more of a kind than of the other: that shifts the mean of fewer than ten.
fn widths_with_duty(
    widths: [new_ms::Sums; 2],
    noise_made: [bool; 2],
    unlike: [bool; 2],
) -> [new_ms::Sums; 2] {
    let counts = widths.map(|w| w.count);
    let shifted = counts[0] != counts[1] && counts.iter().any(|&n| n < 10);
    [0, 1].map(|i| {
        let dropped = noise_made[i] || shifted && unlike[i];
        if dropped { new_ms::Sums::default() } else { widths[i] }
    })
}

/// The edges and times of the record `y` (codes x 2) at the levels `lv`, by their definition: an
/// edge is a change between the states beyond mid + hyst and mid - hyst; its time is where the
/// least-squares line through the band samples around it crosses mid, or the last crossing of mid
/// when the band holds fewer than four samples or slopes the wrong way, or when the signal turns
/// back inside the band before or after the edge. Times in 1/256 sample, each division rounded
/// toward 0. `even` = the divisor of the largest relative variance of even times. What the pairs of
/// a PEAK record tell of missed cycles is not in it.
fn timing_by_definition(y: &[i64], lv: &new_ms::Thresholds, even: i128) -> new_ms::TimingResult {
    let (mid, hyst, fit) = (i64::from(lv.mid), i64::from(lv.hyst), i64::from(lv.fit));
    // the crossing of `level` on the step into sample i
    let cross =
        |i: usize, level: i64| (i as i64 - 1) * 256 + (level - y[i - 1]) * 256 / (y[i] - y[i - 1]);
    let entered = states_entered(y, mid, hyst);
    // `left` = the first sample of the state the edge leaves (None: the state the record starts in)
    let edge_time = |left: Option<usize>, up: bool, at: usize| {
        let toward = |v: i64| if up { v - mid } else { mid - v };
        let far = (0..=at).rev().find(|&i| toward(y[i]) <= -fit);
        let end = (at + 1..y.len())
            .find(|&i| toward(y[i]) >= fit || toward(y[i]) <= -hyst)
            .unwrap_or(y.len());
        let k0 = far.unwrap_or(0);
        let turned_before = left.is_some_and(|l| far.is_none_or(|k| k < l));
        let turned_after = y.get(end).is_some_and(|&v| toward(v) <= -hyst);
        let band: Vec<(i128, i128)> = (k0..end)
            .filter(|&i| toward(y[i]).abs() < fit)
            .map(|i| ((i - k0) as i128, i128::from(y[i])))
            .collect();
        let sum = |f: fn(&(i128, i128)) -> i128| band.iter().map(f).sum::<i128>();
        let (n, sx, sy) = (band.len() as i128, sum(|p| p.0), sum(|p| p.1));
        let (a, b) = (n * sum(|p| p.0 * p.0) - sx * sx, n * sum(|p| p.0 * p.1) - sx * sy);
        let own = !turned_before && !turned_after;
        if own && n >= 4 && a > 0 && b != 0 && (b > 0) == up {
            let rel = 256 * (sx * b + (n * i128::from(mid) - sy) * a) / (n * b);
            (k0 as i64 * 256 + rel as i64).clamp(k0 as i64 * 256, end as i64 * 256)
        } else {
            let i = (1..=at).rev().find(|&i| toward(y[i - 1]) < 0 && toward(y[i]) >= 0);
            cross(i.unwrap(), mid)
        }
    };
    let edges: Vec<(bool, i64)> = (1..entered.len())
        .map(|e| {
            let (up, at) = entered[e];
            (up, edge_time((e > 1).then(|| entered[e - 1].1), up, at))
        })
        .collect();
    // from the last crossing of the start level to that of the end level, both within one state
    let slopes = |up: bool| {
        let (from, to) = if up { (lv.lo10, lv.hi90) } else { (lv.hi90, lv.lo10) };
        let crosses = |i: usize, level: i16| {
            let (a, x, l) = (y[i - 1], y[i], i64::from(level));
            if up { a < l && x >= l } else { a > l && x <= l }
        };
        let mut used = 0; // no crossing up to here starts a slope any more
        let mut times = Vec::new();
        for i in (1..y.len()).filter(|&i| crosses(i, to)) {
            let opposite = entered.iter().rev().find(|&&(s, at)| s != up && at < i);
            let after = opposite.map_or(0, |&(_, at)| at).max(used);
            if let Some(start) = (after + 1..=i).rev().find(|&j| crosses(j, from)) {
                times.push(cross(i, i64::from(to)) - cross(start, i64::from(from)));
                used = i;
            }
        }
        // from the distance of the two levels to 80 % of the amplitude: x (3 q - 1) / 2, q = their
        // ratio, the factor in whole 1/65536
        let (distance, amp) = (i64::from(lv.hi90 - lv.lo10), i64::from(lv.amp));
        let factor = 65536 * (24 * amp - 10 * distance) / (20 * distance);
        let swings = sums_of(&times);
        new_ms::Sums { sum: swings.sum * factor / 65536, ..swings }
    };
    let rise = slopes(true);
    // every edge counts, as from a hyst of 8 codes on
    let hyst = if frequency_varies(&edges) { 16 } else { hyst };
    let (rises, high, low) = counted_edges(&edges, hyst, rise.count as usize);
    // Below a hyst of 8 codes, when fewer than 3/4 of these edges swing from 10 % to 90 %, noise
    // made the times uneven.
    let noise = hyst < 16 && 4 * u64::from(rise.count) < 3 * rises.len() as u64;
    let shortest = |up: bool| shortest_part(&edges, up);
    let uneven = noise && vary(&rises, even);
    let swings = rise.count + slopes(false).count;
    let free_end = hyst < 16 && swings <= 2 && ends_without_rise(&edges, &rises, y.len());
    let few_noisy = hyst < 16 && few_and_noisy(&edges, rises.len(), [low, high], swings);
    let [high_kept, low_kept] =
        if uneven { drop_missed([high, low], [true, false].map(shortest)) } else { [high, low] };
    let free = uneven && !free_end;
    let alike = [free && alike(high, shortest(true)), free && alike(low, shortest(false))];
    // more than eight even rises are a burst, however long the rest of the record is
    let no_period = uneven || few_noisy || free_end && rises.len() <= 8;
    let judged = hyst < 16 && (no_period || rises.len() < 2);
    let noise_made = outlasted_by_an_end(&edges, swings, y.len()).map(|noise| noise && judged);
    let [high, low] =
        widths_with_duty([high_kept, low_kept], noise_made, alike.map(|a| no_period && !a));
    new_ms::TimingResult {
        rising: rises.len() as u32,
        first_rise: rises.first().copied().unwrap_or(0),
        last_rise: rises.last().copied().unwrap_or(0),
        high,
        low,
        rise,
        fall: slopes(false),
        no_period: no_period
            .then_some(new_ms::NoPeriod::Uneven { high_alike: alike[0], low_alike: alike[1] }),
    }
}

/// 600 records in random pieces: every number of `LevelHistogram` and `Timing` is the one its
/// definition gives.
#[test]
fn measure_equals_its_definition() {
    let mut r = Lcg(1601);
    let (mut timed, mut flat) = (0, 0);
    for case in 0..600 {
        let n = [8191usize, 4000, 1000, 2, 1][(case % 5) as usize];
        let x = record(&mut r, n);
        let p = pops(&x);
        let cs = chunks(&mut r, &p);
        let mut levels = new_ms::LevelHistogram::default();
        cs.iter().for_each(|&(i, k)| levels.add(&p[i..i + k]));
        let l = levels.finish().unwrap();
        let wide = || x.iter().map(|&c| i64::from(c));
        assert_eq!(
            (l.n as usize, l.min, l.max),
            (n, *x.iter().min().unwrap(), *x.iter().max().unwrap())
        );
        assert_eq!(
            (l.sum, l.sq),
            (wide().sum(), wide().map(|c| (c * c) as u64).sum()),
            "case {case}"
        );
        // top and base: the extreme or the most frequent code of their half, or one level for both
        let count = |c: i8| x.iter().filter(|&&v| v == c).count();
        let half = (i32::from(l.min) + i32::from(l.max)).div_euclid(2);
        let most = |upper: Option<bool>, level: i8| {
            let part = |c: &i8| upper.is_none_or(|u| (i32::from(*c) > half) == u);
            part(&level) && (l.min..=l.max).filter(part).all(|c| count(c) <= count(level))
        };
        if l.top == l.base {
            assert!(most(None, l.top), "case {case}: {l:?}");
        } else {
            assert!(l.top == l.max || most(Some(true), l.top), "case {case}: {l:?}");
            assert!(l.base == l.min || most(Some(false), l.base), "case {case}: {l:?}");
        }
        let Some(lv) = new_ms::Thresholds::of(&l) else {
            flat += 1;
            continue;
        };
        let mut t = new_ms::Timing::new(lv);
        cs.iter().for_each(|&(i, k)| t.add(&new_ms::kept_codes(&p[i..i + k])));
        let (got, y) = (t.finish(), wide().map(|c| 2 * c).collect::<Vec<_>>());
        assert_eq!(got, timing_by_definition(&y, &lv, 15), "case {case} {n} {l:?}");
        timed += usize::from(got.rising >= 2);
    }
    assert!(timed >= 150 && flat >= 50, "{timed} timed, {flat} flat");
}

/// Small sines with noise up to their own size, and some without noise whose amplitude is modulated
/// by 60 %, so that high or low widths alone hold missed cycles, or whose frequency is by 50 %, as
/// plain samples and as the (min, max) pairs of a PEAK record: `Timing` gives what the definition
/// gives for the samples, or for the middles of the pairs. These are exact below a span of 32
/// codes, where the times of the edges must be more even (1/36), and whole codes, rounded down,
/// from there on. With missed cycles the verdict of the pairs is taken as given. The offset is cut
/// so that no sample wraps in i8; the counts `even` and `uneven` hold the records the variance rule
/// judged, so that they show it has seen both kinds.
#[test]
fn timing_of_small_noisy_records_equals_its_definition() {
    let mut r = Lcg(2512);
    // records with a verdict: [plain, pairs in half codes, pairs in whole codes]
    let (mut even, mut uneven, mut missed, mut dropped) = ([0; 3], [0; 3], 0, 0);
    let mut varying = [0; 2];
    for case in 0..1500 {
        let pairs = case % 3 != 0;
        let amp = f64::from(r.below(if case % 3 == 1 { 14 } else { 40 }) + 2);
        let (noise, off) = (r.below(amp as u32 + 1) as i32, i32::from(r.code(-60, 60)));
        let (modulated, fm) = (case % 4 == 0, case % 8 == 2);
        let (noise, depth) = if modulated { (0, 0.6) } else { (noise, 0.0) };
        let (noise, deviation) = if fm { (0, 0.5) } else { (noise, 0.0) };
        // amplitude, offset and noise together stay within i8: no sample wraps
        let room = 127 - amp as i32 - noise;
        let off = off.clamp(-room, room);
        // plain samples time a varying frequency well enough to need its rule only below 8 steps
        let decades = if fm && !pairs { 5000.0 } else { 500.0 };
        let period = 10f64.powf(0.7 + f64::from(r.below(1000)) / decades);
        let mut sample = |n: usize| {
            let wave = |period: f64| (std::f64::consts::TAU * n as f64 / period).sin();
            // the phase of nine cycles per cycle of the modulation, in turns of the carrier
            let turns =
                n as f64 / period + deviation * 9.0 / std::f64::consts::TAU * wave(9.0 * period);
            let carrier = (std::f64::consts::TAU * turns).sin();
            let v = amp * (1.0 + depth * wave(700.0)) / (1.0 + depth) * carrier;
            off + v.round() as i32 + i32::from(r.code(-noise, noise))
        };
        let mut x: Vec<i8> =
            (0..2000).map(|n| i8::try_from(sample(n)).expect("a sample within i8")).collect();
        if pairs {
            x.as_chunks_mut::<2>().0.iter_mut().for_each(|p| p.sort());
        }
        let mut levels = new_ms::LevelHistogram::default();
        levels.add(&pops(&x));
        let l = levels.finish().unwrap();
        let (Some(lv), Some(mut t)) = (new_ms::Thresholds::of(&l), new_ms::Timing::of(&l, pairs))
        else {
            continue;
        };
        pops(&x).chunks(63).for_each(|c| t.add(&new_ms::kept_codes(c)));
        let got = t.finish();
        let half_codes = pairs && l.pkpk() < 32;
        let y: Vec<i64> = if pairs {
            let middle = |p: &[i8; 2]| {
                let twice = i64::from(p[0]) + i64::from(p[1]);
                [if half_codes { twice } else { twice.div_euclid(2) * 2 }; 2]
            };
            x.as_chunks::<2>().0.iter().flat_map(middle).collect()
        } else {
            x.iter().map(|&c| 2 * i64::from(c)).collect()
        };
        // 0: with missed cycles the times between the edges are not judged
        let limit = if half_codes { 36 } else { 15 };
        let limit = if got.missed().is_some() { 0 } else { limit };
        let mut want = timing_by_definition(&y, &lv, limit);
        if got.missed().is_some() {
            want.no_period = got.no_period;
            missed += 1;
        } else {
            let form = usize::from(pairs) + usize::from(pairs && !half_codes);
            // too few of its edges swing from 10 % to 90 % to tell that it is a signal
            let few_swings = 4 * got.rise.count < 3 * got.rising;
            // the variance rule judges only these (`judge_edges`; one with a frequency that varies
            // is exempt too, which is not seen from here)
            if got.no_period.is_some() {
                uneven[form] += 1;
            } else if few_swings && lv.hyst < new_ms::cold::NOISE_HYST {
                even[form] += 1;
            }
            varying[usize::from(pairs)] +=
                usize::from(fm && got.rising > 9 && few_swings && got.periods().is_some());
            dropped += usize::from(got.rising > 2 && (got.high.count == 0 || got.low.count == 0));
        }
        assert_eq!(got, want, "case {case}: pairs {pairs} period {period} noise {noise} {l:?}");
    }
    let enough = even.iter().chain(&uneven).chain([&dropped]).all(|&n| n >= 10)
        && varying.iter().all(|&n| n >= 5);
    assert!(
        enough,
        "even {even:?} uneven {uneven:?} missed {missed} dropped {dropped} varying {varying:?}"
    );
}

/// Reference columns below this level (dBFS) are the rounding floor of noiseless synthetic records;
/// the ADC floor of real records is -82..-90 dBFS.
const FFT_VISIBLE_DB: f64 = -100.0;
/// Largest amplitude error of a spectrum column vs the f64 reference (dBFS), 8K and 16K. Measured
/// over the 48 cases: -102.0 and -94.0 dBFS.
const FFT_ERR_DBFS: [f64; 2] = [-100.0, -93.0];

fn fft_new(
    size: FftSize,
    win: Window,
    p: &[u16],
    cs: &[(usize, usize)],
    start: u16,
    zoom: u8,
) -> new_fft::Spectrum {
    let mut rn = new_fft::Run::view(size, win, new_fft::Fold { start, zoom });
    let mut an = Box::new([[0i16; 2]; new_fft::M]);
    let mut lines = new_fft::Lines::EMPTY;
    for read in 0..size.reads() {
        for &(i, k) in cs {
            rn.load(read, i, &p[i..i + k], &mut an);
        }
        for step in crate::take::ComputeStep::ALL {
            rn.compute(read, step, &mut an, &mut lines);
        }
    }
    new_fft::tests::dbfs(rn.spectrum())
}

/// One of the 48 FFT cases: the record, its pop chunks and the fold.
struct FftCase {
    size: FftSize,
    win: Window,
    x: Vec<i8>,
    p: Vec<u16>,
    cs: Vec<(usize, usize)>,
    start: u16,
    zoom: u8,
}

/// The 48 FFT cases of both spectrum tests (one seed, so they judge the same records).
fn fft_cases() -> Vec<FftCase> {
    let mut r = Lcg(16011);
    (0..48)
        .map(|case| {
            let size = if case % 3 == 2 { FftSize::K16 } else { FftSize::K8 };
            let win = [Window::Rect, Window::Hann, Window::FlatTop][(case / 3 % 3) as usize];
            let x = record(&mut r, size.n() as usize);
            let p = pops(&x);
            let cs = chunks(&mut r, &p);
            let (start, zoom) = (r.below(4096) as u16, r.below(4) as u8);
            FftCase { size, win, x, p, cs, start, zoom }
        })
        .collect()
}

/// Every column of 48 spectra (random records, pop chunks, folds) against the f64 reference: the
/// amplitude error, beyond the half code a column is rounded by, stays below FFT_ERR_DBFS. An
/// amplitude limit judges strong, weak and empty columns alike: a wrong strong column and a line
/// that is not in the record both fail.
#[test]
fn fft_columns_match_f64() {
    use crate::fft_ref::{DB_PER_CODE, bin_db, fold};
    let amp = |db: f64| 10f64.powf(db / 20.0);
    for (case, FftCase { size, win, x, p, cs, start, zoom }) in fft_cases().into_iter().enumerate()
    {
        let sn = fft_new(size, win, &p, &cs, start, zoom);
        let want = fold(&bin_db(&x, win), start as usize, u32::from(zoom));
        assert_eq!(sn.cols.len(), want.len());
        let k = usize::from(size == FftSize::K16);
        for (c, (&g, &w)) in sn.cols.iter().zip(&want).enumerate() {
            let got = f64::from(g) * DB_PER_CODE;
            let (lo, hi) = (amp(w - DB_PER_CODE / 2.0), amp(w + DB_PER_CODE / 2.0));
            let err = 20.0 * (amp(got) - hi).max(lo - amp(got)).max(1e-12).log10();
            assert!(
                err <= FFT_ERR_DBFS[k],
                "case {case} {size:?} {win:?} column {c}: {got:.1} vs {w:.1} dBFS, error {err:.1} dBFS"
            );
        }
    }
}

/// The level of the tone of line `line` in dBFS: the highest one of the f64 transform of the record
/// less its mean, up to half a line to each side. Not for Flat top: its tone has the
/// level of the line.
fn tone_db(x: &[i8], win: Window, line: usize) -> f64 {
    use std::f64::consts::TAU;
    let n = x.len() as f64;
    let weight = |i: usize| match win {
        Window::Hann => 0.5 - 0.5 * (TAU * i as f64 / n).cos(),
        Window::Rect | Window::FlatTop => 1.0,
    };
    let sum_w: f64 = (0..x.len()).map(weight).sum();
    let mean = x.iter().enumerate().map(|(i, &c)| f64::from(c) * weight(i)).sum::<f64>() / sum_w;
    let level = |step: i32| {
        let turn = TAU * (line as f64 + f64::from(step) / 32.0) / n;
        let (re, im) = x.iter().enumerate().fold((0.0, 0.0), |(re, im), (i, &c)| {
            let (v, (sin, cos)) = ((f64::from(c) - mean) * weight(i), (turn * i as f64).sin_cos());
            (re + v * cos, im - v * sin)
        });
        20.0 * (re.hypot(im) / (sum_w / 2.0 * 128.0)).log10()
    };
    (-16..=16).map(level).fold(f64::MIN, f64::max)
}

/// The peak of the 8K and 16K spectra of the same cases: the strongest f64 bin in view and outside
/// the DC lobe, or one within `TOL_CODES` of it, and its level within `TOL_CODES`. A weaker bin is
/// the peak only if its tone, which lies between two bins, is the stronger one, within `TOL_CODES`.
/// A record with nothing in view has no peak to judge.
#[test]
fn fft_peak_matches_f64() {
    use crate::fft_mcu::tests::TOL_CODES;
    use crate::fft_ref::{DB_PER_CODE, bin_db};
    let mut judged = 0;
    for (case, FftCase { size, win, x, p, cs, start, zoom }) in fft_cases().into_iter().enumerate()
    {
        let got = fft_new(size, win, &p, &cs, start, zoom);
        let bins = bin_db(&x, win);
        // the DC lobe is written out here, not taken from the code under test; the view is judged
        // by `fft_mcu::tests`
        let view = new_fft::Fold { start, zoom }.columns(bins.len().ilog2());
        let end = view.bins(new_fft::COLUMNS - 1).end;
        let dc_lobe = match win {
            Window::Rect => 1,
            Window::Hann => 2,
            Window::FlatTop => 5,
        };
        assert_eq!(new_fft::dc_bins(win, 0), dc_lobe, "case {case}: the DC lobe of the code");
        let first = view.bins(0).start.max(dc_lobe);
        let line = (first..end).max_by(|&a, &b| bins[a].total_cmp(&bins[b])).expect("a view");
        let strongest = bins[line];
        if strongest < FFT_VISIBLE_DB {
            continue;
        }
        let limit = f64::from(TOL_CODES) * DB_PER_CODE;
        let at_peak = bins[usize::from(got.peak_bin)];
        let level = f64::from(got.peak_code) * DB_PER_CODE;
        assert!((first..end).contains(&usize::from(got.peak_bin)), "case {case}: peak out of view");
        let mut want = strongest;
        if strongest - at_peak > limit {
            assert!(win != Window::FlatTop, "case {case}: {at_peak} dBFS, not {strongest}");
            let [peak, other] = [usize::from(got.peak_bin), line].map(|b| tone_db(&x, win, b));
            assert!(other - peak <= limit, "case {case}: a tone of {peak} dBFS, not {other}");
            want = at_peak;
        }
        assert!((level - want).abs() <= limit, "case {case}: {level} dBFS, not {want}");
        judged += 1;
    }
    assert!(judged >= 30, "{judged} judged");
}
