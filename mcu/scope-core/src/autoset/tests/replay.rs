//! AUTO replayed over many starts, to compare two versions of it: `grid` on recorded codes, `model`
//! on the inputs of the other tests, `pulses` on narrow pulses. They print; none judges. With
//! `TRACE=1` they print every pass (Setup, measures, state of `Autoset`), the same bytes for the
//! same behaviour. Run one with
//! `cargo test --target <host> -p scope-core --lib autoset::tests::replay::<name> -- --ignored
//! --nocapture`.

use super::*;
use crate::meas_stream::{LevelHistogram, Thresholds, Timing, kept_codes};
use crate::measure::{StatsRaw, Update};
use std::format;
use std::string::String;
use std::vec::Vec;

/// The value of the environment variable `name`, `default` when it is not set.
fn env(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or(default.into())
}

/// Prints `cell(0)` to `cell(cells - 1)` in this order, computed on 6 threads.
fn print_cells(cells: usize, cell: impl Fn(usize) -> String + Sync) {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let texts = std::sync::Mutex::new(std::collections::BTreeMap::new());
    std::thread::scope(|scope| {
        for _ in 0..6 {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if i >= cells {
                        break;
                    }
                    let text = cell(i);
                    texts.lock().unwrap().insert(i, text);
                }
            });
        }
    });
    for text in texts.into_inner().unwrap().values() {
        std::println!("{text}");
    }
}

/// AUTO from the user's setup on what `meas` gives for a Setup and the ms since the start: the
/// final Setup, the passes and the ms. Every pass is added to `trace`.
fn auto_traced(
    user: &Setup,
    top_code: Option<i16>,
    trace: &mut Option<String>,
    mut meas: impl FnMut(&Setup, u32) -> [Option<ChMeas>; 2],
) -> (Setup, u8, u32) {
    let mut a = Autoset::new();
    if let Some(top) = top_code {
        a.set_top_code(top);
    }
    let (mut s, mut ms) = (Autoset::begin(user), 0);
    loop {
        ms += a.pass_ms(&s);
        let m = meas(&s, ms);
        let step = a.step(&s, m);
        if let Some(text) = trace {
            let trig = (s.trig_source, s.trig_level_px);
            *text += &format!("  {ms} ms {:?} {:?} {trig:?} {m:?} -> {a:?}\n", s.tb, s.ch);
        }
        match step {
            Step::Again(n) => s = n,
            Step::Done(n) => {
                if let Some(text) = trace {
                    *text += &format!("  done {n:?}\n");
                }
                return (n, a.pass, ms);
            }
        }
    }
}

/// An empty trace with `TRACE` set.
fn new_trace() -> Option<String> {
    std::env::var("TRACE").is_ok().then(String::new)
}

/// One record of an input at 10 mV/div: a 1 kHz sine of `mvpp`, 0 = open.
struct Record {
    mvpp: u32,
    tb_ns: u64,
    c: usize,
    codes: Vec<i8>,
}

/// The records of the file `REPLAY`, one per line: mVpp, ns/div, channel (1 or 2), number of the
/// record, codes.
fn records() -> Vec<Record> {
    let path = std::env::var("REPLAY").expect("REPLAY = the file of the records");
    let text = std::fs::read_to_string(path).expect("the file REPLAY");
    let record = |line: &str| {
        let v: Vec<i64> = line.split(' ').map(|n| n.parse().expect("a number")).collect();
        let codes = v[4..].iter().map(|&code| code as i8).collect();
        Record { mvpp: v[0] as u32, tb_ns: v[1] as u64, c: v[2] as usize - 1, codes }
    };
    text.lines().map(record).collect()
}

/// Sines of `hz` with the noise of the records; `random` is the state of the generator that picks
/// records, phases and the noise the records do not have.
struct Recorded<'a> {
    records: &'a [Record],
    hz: f64,
    random: u32,
}

impl Recorded<'_> {
    fn below(&mut self, n: usize) -> usize {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 17;
        self.random ^= self.random << 5;
        self.random as usize % n
    }

    /// The codes of one of the records of `mvpp` at `tb_ns` on channel `c`.
    fn pick(&mut self, mvpp: u32, tb_ns: u64, c: usize) -> &[i8] {
        let fits = |r: &&Record| (r.mvpp, r.tb_ns, r.c) == (mvpp, tb_ns, c);
        let all: Vec<&Record> = self.records.iter().filter(fits).collect();
        assert!(!all.is_empty(), "no record of {mvpp} mVpp at {tb_ns} ns/div on channel {c}");
        &all[self.below(all.len())].codes
    }

    /// The codes of a sine of `mvpp` on channel `c` at Setup `s`: a record where there is one, else
    /// computed. Above 20 mV/div each has an offset up to 0.9 codes and noise of 0.35 to 0.5 codes
    /// (sigma); below, the noise of the open input's records.
    fn codes(&mut self, s: &Setup, c: usize, mvpp: u32) -> Vec<i8> {
        let (tb_ns, channel) = (s.tb.ns(), s.ch[c]);
        let recorded = [50_000, 100_000, 200_000, 500_000, 1_000_000, 2_000_000].contains(&tb_ns)
            && (mvpp == 0 || self.hz == 1e3 && [10, 15].contains(&mvpp));
        if channel.range == RANGE_MIN && recorded {
            let at_pos = |&code: &i8| (i32::from(code) + channel.pos).clamp(-120, 119) as i8;
            return self.pick(mvpp, tb_ns, c).iter().map(at_pos).collect();
        }
        let code_uv = f64::from(vdiv_uv(channel.range)) / f64::from(PX_PER_DIV);
        let step = self.hz * 1000.0 / s.acq().derive().rate_milli_sps() as f64;
        let phase = self.below(1000) as f64 / 1000.0;
        let open = self.pick(0, if tb_ns < 100_000 { 50_000 } else { 1_000_000 }, c).to_vec();
        let large = channel.range > SMALL_LOOK_RANGE;
        let sigma = if large { 0.35 + self.below(151) as f64 / 1000.0 } else { 0.5 };
        let offset = if large { (self.below(1801) as f64 - 900.0) / 1000.0 } else { 0.0 };
        // the mean of the records in uV, of the open input in codes
        let dc_uv = if mvpp == 0 { 0.6 * 400.0 } else { 8.5 * 400.0 };
        let open_mean = [0.6, 1.7][c];
        let code = |k: usize| {
            let input = f64::from(open[k % open.len()]) - open_mean;
            let gauss = (0..12).map(|_| self.below(10_000) as f64 / 10_000.0).sum::<f64>() - 6.0;
            let noise = match channel.range {
                RANGE_MIN => input,
                _ if large => sigma * gauss + offset,
                range => input * 10_000.0 / f64::from(vdiv_uv(range)) + sigma * gauss,
            };
            let sine = (core::f64::consts::TAU * (step * k as f64 + phase)).sin();
            let uv = f64::from(mvpp) * 500.0 * sine + dc_uv;
            (uv / code_uv + f64::from(channel.pos) + noise).round().clamp(-120.0, 119.0) as i8
        };
        (0..s.depth.samples() as usize).map(code).collect()
    }

    /// Edges and ticks of the FPGA counter on a sine of `mvpp` at `range`, `p2p` codes tall in the
    /// record: at the small ranges as read on the inputs of the records, the noise counted too.
    fn counter(&mut self, range: u8, c: usize, mvpp: u32, p2p: u8) -> StatsRaw {
        let own = |ticks_1khz: f64| (66, (ticks_1khz * 1e3 / self.hz) as u32);
        let quiet = range == SMALL_LOOK_RANGE && !(p2p >= 16 && mvpp < 25);
        let (events, ticks) = if range > SMALL_LOOK_RANGE || quiet {
            let codes = f64::from(mvpp) * 1000.0 / (f64::from(vdiv_uv(range)) / 25.0);
            if codes >= 16.0 { own(8_249_931.0) } else { (0, 0) }
        } else {
            let read: &[(u32, u32)] = match (mvpp, c) {
                (0, _) => &[(335_000, 8_388_000), (180_000, 8_388_000)],
                (5, _) => &[(100_000, 8_388_000), (30_000, 8_388_000)],
                (10, 0) if self.hz == 1e3 => &[(2389, 8_379_834), (1597, 8_316_575)],
                (10, _) if self.hz == 1e3 => &[(308, 8_312_749)],
                (15, 0) if self.hz == 1e3 => &[(236, 8_313_615), (131, 8_249_484)],
                _ => &[own(8_249_937.0)],
            };
            read[self.below(read.len())]
        };
        StatsRaw { events, ticks }
    }

    fn meas(&mut self, s: &Setup, ch: ChannelId, mvpp: u32) -> ChMeas {
        let codes = self.codes(s, ch.index(), mvpp);
        let pops: Vec<u16> = codes.iter().map(|&code| i16::from(code) as u16).collect();
        let mut histogram = LevelHistogram::default();
        histogram.add(&pops);
        let levels = histogram.finish().unwrap();
        let times = Thresholds::of(&levels).map(|thresholds| {
            let mut timing = Timing::new(thresholds);
            timing.add(&kept_codes(&pops));
            timing.finish()
        });
        let counter = self.counter(s.ch[ch.index()].range, ch.index(), mvpp, levels.pkpk());
        ch_meas(&Update::of(Some(levels), times, None, counter).unwrap(), s, ch)
    }
}

/// AUTO on two sines of `HZ`, `GRID` = their mVpp as `ch1/ch2,ch1/ch2,..`, from both channels at
/// each V/div of `FROM` (mV) and 6 timebases, `RUNS` times each. One line per cell: the runs where
/// a channel misses the range of its signal (or the next), the passes, the ms and the runs per pair
/// of end ranges (mV/div).
#[test]
#[ignore = "needs REPLAY, a file of recorded codes; prints, judges nothing"]
fn grid() {
    let records = records();
    let hz: f64 = env("HZ", "1000").parse().expect("Hz");
    let runs: usize = env("RUNS", "30").parse().expect("a number of runs");
    let numbers = |list: &str, separator| -> Vec<u32> {
        list.split(separator).map(|n| n.parse().expect("a number")).collect()
    };
    let from_mv = numbers(&env("FROM", "10,20,50,100,200,500,1000,2000,5000,10000"), ',');
    let cells: Vec<([u32; 2], u32)> = env("GRID", "0/0,10/0,60/0,60/10,60/250")
        .split(',')
        .map(|pair| numbers(pair, '/').try_into().expect("mVpp of CH1/CH2"))
        .flat_map(|mvpp| from_mv.iter().map(move |&from| (mvpp, from)))
        .collect();
    print_cells(cells.len(), |i| {
        let (mvpp, from_mv) = cells[i];
        let mut input = Recorded { records: &records, hz, random: 0x2F6E_2B1D };
        let (mut misses, mut missed_runs) = ([0; 2], 0);
        let (mut passes, mut times_ms) = (Vec::new(), Vec::new());
        let mut ends = std::collections::BTreeMap::new();
        let mut trace = new_trace();
        for tb in [Tb::Ns200, Tb::Us5, Tb::Us50, Tb::Us200, Tb::Ms1, Tb::Ms10] {
            for _ in 0..runs {
                let user = user_at(from_mv * 1000, tb, [true, true]);
                let (n, passes_run, ms) = auto_traced(&user, None, &mut trace, |s, _| {
                    ChannelId::each(|ch| Some(input.meas(s, ch, mvpp[ch.index()])))
                });
                let miss = [0, 1].map(|c| {
                    let fit = fit_range(u64::from(mvpp[c]) * 1000, 0);
                    let range = n.ch[c].range;
                    if mvpp[c] == 0 {
                        range != user.ch[c].range
                    } else {
                        range.wrapping_sub(fit) > 1
                    }
                });
                *ends.entry(n.ch.map(|c| vdiv_uv(c.range) / 1000)).or_insert(0) += 1;
                for c in 0..2 {
                    misses[c] += u32::from(miss[c]);
                }
                missed_runs += u32::from(miss != [false; 2]);
                passes.push(passes_run);
                times_ms.push(ms);
            }
        }
        passes.sort();
        times_ms.sort();
        let ([ch1, ch2], [miss1, miss2], mid) = (mvpp, misses, passes.len() / 2);
        let mean = passes.iter().map(|&p| f64::from(p)).sum::<f64>() / passes.len() as f64;
        format!(
            "{}R {ch1}/{ch2} from {from_mv}: miss {missed_runs} ({miss1}/{miss2}) p{}-{} med {} \
             mean {mean:.2} ms {} ends {ends:?}",
            trace.unwrap_or_default(),
            passes[0],
            passes[passes.len() - 1],
            passes[mid],
            times_ms[mid],
        )
    });
}

/// AUTO on inputs of the test model, each on CH1 and on CH2 beside every partner, from 3 ranges and
/// 3 timebases: small, slow, clipped and off GND, the clip limit with and without a top code. One
/// line per run: the end, the passes and the ms.
#[test]
#[ignore = "prints 3888 runs to compare, judges nothing"]
fn model() {
    let sine = Input::sine;
    let noisy = |noise_codes, input| Input { noise_codes, noise_at_min: 19, ..input };
    let inputs = [
        Input { offset_codes: 2.0, ..noisy(3, sine(0.0, 0.0)) },
        noisy(3, sine(1e3, 10e3)),
        sine(1e3, 250e3),
        sine(50.0, 2e6),
        noisy(4, sine(1.05, 3.2e6)),
        noisy(2, sine(0.7, 400e3)),
        Input { dc_uv: 5e6, ..noisy(2, sine(0.0, 0.0)) },
        Input { dc_uv: -300e3, ..sine(0.3, 200e3) },
        Input { dc_uv: 3.3e6, ..noisy(3, sine(1e3, 60e3)) },
        Input { logic: true, duty: 0.02, ..sine(200.0, 5e6) },
        Input { logic: true, ..sine(1e6, 3.3e6) },
        sine(4e6, 60e6),
    ];
    let partners = [
        None,
        Some(noisy(3, sine(0.0, 0.0))),
        Some(noisy(2, sine(1e6, 200e3))),
        Some(sine(1e3, 2e6)),
        Some(noisy(3, sine(2.5, 1e6))),
        Some(Input { dc_uv: -1.2e6, ..sine(0.0, 0.0) }),
    ];
    let mut runs = Vec::new();
    for input in inputs {
        for partner in partners {
            for pair in [[Some(input), partner], [partner, Some(input)]] {
                for from_uv in [10_000, 1_000_000, 10_000_000] {
                    for tb in [Tb::Ms1, Tb::Us5, Tb::Ns200] {
                        for top_code in [None, Some(116), Some(60)] {
                            runs.push((pair, from_uv, tb, top_code));
                        }
                    }
                }
            }
        }
    }
    print_cells(runs.len(), |i| {
        let (pair, from_uv, tb, top_code) = runs[i];
        let mut trace = new_trace();
        let user = user_at(from_uv, tb, pair.map(|input| input.is_some()));
        let (n, passes, ms) = auto_traced(&user, top_code, &mut trace, |s, ms| {
            ChannelId::each(|ch| pair[ch.index()].map(|input| input.after(ms).meas(s, ch)))
        });
        let end = (n.tb, n.ch.map(|c| (vdiv_uv(c.range) / 1000, c.pos)), n.trig_source);
        format!("{}R {i}: {end:?} passes {passes} ms {ms}", trace.unwrap_or_default())
    });
}

/// AUTO on pulses, narrow ones of either polarity: around GND, from GND up, and on a DC part;
/// on CH1, on both channels and on CH2 beside a sine on CH1. One line per run: the pulse, the end
/// (`triggers` on the source, how far inside it the thresholds are in codes) and the passes.
#[test]
#[ignore = "prints 8820 runs to compare, judges nothing"]
fn pulses() {
    let mut runs = Vec::new();
    for duty in [0.01, 0.02, 0.05, 0.1, 0.9, 0.95, 0.99] {
        for hz in [20.0, 50.0, 200.0, 1e3, 5e3, 20e3, 100e3] {
            for vpp_uv in [30e3, 100e3, 300e3, 1e6, 3e6] {
                for dc_uv in [-vpp_uv / 2.0, 0.0, 2e6, -1.3e6] {
                    for beside in ["alone", "both", "sine"] {
                        for from_uv in [10_000, 1_000_000, 10_000_000] {
                            runs.push((duty, hz, vpp_uv, dc_uv, beside, from_uv));
                        }
                    }
                }
            }
        }
    }
    print_cells(runs.len(), |i| {
        let (duty, hz, vpp_uv, dc_uv, beside, from_uv) = runs[i];
        let noisy = |input| Input { noise_codes: 3, noise_at_min: 19, ..input };
        let pulse = noisy(Input { logic: true, duty, dc_uv, ..Input::sine(hz, vpp_uv) });
        let sine = noisy(Input::sine(1e3, 200e3));
        let inputs = if beside == "sine" { [sine, pulse] } else { [pulse; 2] };
        let user = user_at(from_uv, Tb::Ms1, [true, beside != "alone"]);
        let mut trace = new_trace();
        let (n, passes, _) = auto_traced(&user, None, &mut trace, |s, ms| {
            ChannelId::each(|ch| {
                let c = ch.index();
                s.ch[c].on.then(|| inputs[c].after(ms).meas(s, ch))
            })
        });
        let on_sine = beside == "sine" && n.trig_source == ChannelId::Ch1;
        let uv = if on_sine { (-100e3, 100e3) } else { (dc_uv, dc_uv + vpp_uv) };
        let ends = n.ch.map(|c| (vdiv_uv(c.range) / 1000, c.pos));
        format!(
            "{}R {} % {hz} Hz {} mVpp dc {} {beside} from {}: {:?} {ends:?} {:?} level {} trig {} \
             margin {:.1} passes {passes}",
            trace.unwrap_or_default(),
            duty * 100.0,
            vpp_uv / 1e3,
            dc_uv / 1e3,
            from_uv / 1000,
            n.tb,
            n.trig_source,
            n.trig_level_px,
            triggers(&n, uv),
            trigger_margin(&n, uv),
        )
    });
}

/// AUTO on two slow sines, 100 mVpp, 300 mVpp and 1 Vpp each beside each and alone, from 4 V/div
/// at 40 phases. One line per cell: the runs that end with a trace under 1 division, one cut off
/// or the same signal at two V/div, the mean passes and ms. With `PATHS=1` the passes of each such
/// run follow, with `PATHS=all` those of every run.
#[test]
#[ignore = "prints 11520 runs to compare, judges nothing"]
fn slow_pairs() {
    let vpp = [100e3, 300e3, 1e6];
    let mut pairs: Vec<[f64; 2]> = vpp.iter().flat_map(|&a| vpp.map(|b| [a, b])).collect();
    pairs.extend(vpp.map(|a| [a, 0.0]));
    let mut cells = Vec::new();
    for hz in [0.7, 1.0, 1.4, 2.0, 2.5, 3.0] {
        for from_uv in [500_000, 2_000_000, 5_000_000, 10_000_000] {
            cells.extend(pairs.iter().map(|&pair| (hz, from_uv, pair)));
        }
    }
    let paths = env("PATHS", "");
    print_cells(cells.len(), |i| {
        let (hz, from_uv, pair) = cells[i];
        let on = pair.map(|vpp_uv| vpp_uv > 0.0);
        let (mut bad, mut passes, mut all_ms, mut text) = ([0; 3], 0, 0, String::new());
        for step in 0..40 {
            let phase = f64::from(step) / 40.0;
            let inputs = pair.map(|v| Input {
                phase,
                noise_codes: 2,
                noise_at_min: 19,
                ..Input::sine(hz, v)
            });
            let mut path = String::new();
            let user = user_at(from_uv, Tb::Ms1, on);
            let (n, p, ms) = auto_traced(&user, None, &mut None, |s, ms| {
                let m = ChannelId::each(|ch| {
                    on[ch.index()].then(|| inputs[ch.index()].after(ms).meas(s, ch))
                });
                path += &format!(" > {:?}", s.tb);
                for (cm, c) in m.iter().zip(&s.ch) {
                    if let Some(cm) = cm {
                        let kind = match cm.period_ps {
                            None => '-',
                            Some(_) if cm.hidden => 'c',
                            Some(_) => 'r',
                        };
                        path += &format!(" {}:{}{kind}", vdiv_uv(c.range) / 1000, cm.level.p2p);
                    }
                }
                m
            });
            let shown = [0, 1].map(|c| {
                let px = pair[c] / f64::from(vdiv_uv(n.ch[c].range)) * f64::from(PX_PER_DIV);
                (px, px / 2.0 + f64::from(n.ch[c].pos.abs()))
            });
            let is_bad = [
                (0..2).any(|c| on[c] && shown[c].0 < 25.0),
                (0..2).any(|c| on[c] && shown[c].1 > 104.0),
                pair[0] == pair[1] && n.ch[0].range != n.ch[1].range,
            ];
            for (count, is) in bad.iter_mut().zip(is_bad) {
                *count += u32::from(is);
            }
            (passes, all_ms) = (passes + u32::from(p), all_ms + ms);
            if paths == "all" || !paths.is_empty() && is_bad != [false; 3] {
                let ends = n.ch.map(|c| (vdiv_uv(c.range) / 1000, c.pos));
                text += &format!("\n  {step}{path} > end {:?} {ends:?} {ms} ms", n.tb);
            }
        }
        let [flat, cut, two] = bad;
        format!(
            "R {hz} Hz {:?} mVpp from {}: flat {flat} cut {cut} two {two} passes {} ms {}{text}",
            pair.map(|v| v / 1e3),
            from_uv / 1000,
            f64::from(passes) / 40.0,
            all_ms / 40,
        )
    });
}
