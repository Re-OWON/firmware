//! What each kind of take plan does on the FPGA bus: the register writes and the points popped
//! between them, in order. `PLANS` holds the recorded sequences as a CRC per kind, so a change of
//! the plan's types that moves one write or one pop fails here, as does a moved compute step. A
//! wanted change of the read-out changes the table.
use fpga_model::RegFile;
use fpgamap::take::write_step;
use scope_core::acq::{Acq, Depth};
use scope_core::crc::crc32;
use scope_core::readout::{Holder, ReadOut};
use scope_core::setup::Setup;
use scope_core::window::{Mode, Place, Samples, Window};
use scope_core::{
    setup::Partial,
    take::{Config, DecodeTake, FftSize, FftSource, FftTake, Lane, Plan, Step},
};

/// The channels a pop step takes from each FIFO word: bit 0 = CH1, bit 1 = CH2.
fn channels(lanes: [Option<Lane>; 2]) -> u8 {
    lanes.iter().flatten().fold(0, |m, lane| {
        m | match lane {
            Lane::Ch1 => 1,
            Lane::Ch2 => 2,
            Lane::Math | Lane::DecodePairs => 3,
        }
    })
}

const DECODES: [Lane; 3] = [Lane::Ch1, Lane::Ch2, Lane::DecodePairs];

/// The depths of fewer samples than the 8K FFT has points: that FFT fills up with zeros.
const SHORT: &[Depth] = &[Depth::K4, Depth::K8];
/// The depths that fill the 8K FFT.
const FULL: &[Depth] = &[Depth::S8K, Depth::S16K, Depth::K32, Depth::K64];

/// The bus traffic of a set of plans.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Traffic {
    plans: u32,
    writes: u32,
    points: u64,
    crc: u32,
}

impl Traffic {
    /// Runs `plan` to its end; `part` is the written part of its record, known at the first READY.
    /// Returns the number of its Pops of no points.
    fn run(&mut self, mut plan: Plan, acq: &Acq, part: Partial) -> u32 {
        let mut empty = 0;
        let (mut bus, readout) = (RegFile::default(), ReadOut::new());
        let mut claim = readout.claim(Holder::TakeRun).expect("a free read-out");
        let mut placed = false;
        for _ in 0..20_000 {
            let step = plan.current();
            write_step(step, &mut bus, Place::of(acq, false), &mut claim);
            for (reg, value) in bus.writes() {
                self.writes += 1;
                self.crc = crc32(self.crc, &[b'w', reg, value as u8, (value >> 8) as u8]);
            }
            bus.clear_log();
            match step {
                Step::Done => {
                    self.plans += 1;
                    self.crc = crc32(self.crc, b"done");
                    return empty;
                }
                Step::WaitReady if !placed => {
                    plan.set_partial(acq, part);
                    placed = true;
                }
                // a Pop of no points (a decode without a written sample) does nothing on the bus
                Step::Pop { lanes, first, count, .. } if count > 0 => {
                    self.points += u64::from(count);
                    self.crc = crc32(self.crc, &[b'p', channels(lanes)]);
                    self.crc = crc32(self.crc, &first.to_le_bytes());
                    self.crc = crc32(self.crc, &count.to_le_bytes());
                }
                Step::Pop { .. } => empty += 1,
                // no bus traffic, but its place among the pops and takes is the plan (a deferred
                // plan runs the same steps in another order)
                Step::Compute { read, step } => {
                    self.crc = crc32(self.crc, &[b'c', read, step as u8]);
                }
                _ => {}
            }
            plan.done();
        }
        panic!("the plan does not end");
    }

    /// The plans of `configs` over `depths`, channel choices, display modes and written parts.
    fn of(configs: &[Config], depths: impl Iterator<Item = Depth>) -> Traffic {
        let mut t = Traffic::default();
        for depth in depths {
            let acq = Setup { depth, ..Setup::default() }.acq();
            let n = acq.depth.samples();
            let cut =
                |lo, hi, triggered| Partial::Cut { samples: Samples::within(lo, hi, n), triggered };
            // a record cut by a stop before its trigger (not triggered) is read from its end
            let parts = [
                Partial::Whole,
                cut(0, n as i32 - 1, true),
                cut(100, n as i32, true),
                cut(0, 3000, true),
                cut(0, 0, true),
                cut(100, 2000, false),
            ];
            for ch_on in [[true, true], [true, false], [false, true], [false, false]] {
                // the record's own channels: a SINGLE record has its own window format
                let acq = Acq { ch_on, ..acq };
                for mode in [Mode::Pass, Mode::Zip(8), Mode::Interp(10)] {
                    let display = Window::new(mode, 200, 300);
                    for part in parts {
                        for c in configs {
                            // Err: a record shorter than the FFT, or a source channel that is off
                            if let Ok(plan) = Plan::new(Config { display, depth: n, ch_on, ..*c }) {
                                t.run(plan, &acq, part);
                                let mut wide = plan;
                                wide.set_display_read(Window::new(Mode::Pass, 100, 3000));
                                t.run(wide, &acq, part);
                            }
                        }
                    }
                }
            }
        }
        t
    }
}

const NONE: Config = Config {
    display: Window::new(Mode::Pass, 0, 0),
    depth: 0,
    ch_on: [false; 2],
    measure: false,
    measure_math: false,
    fft: None,
    defer_compute: false,
    arena_busy: false,
    decode: None,
    meas_age: None,
};
const MEASURE: Config = Config { measure: true, ..NONE };
const MEASURE_MATH: Config = Config { measure_math: true, ..MEASURE };

/// `base` with each FFT source.
fn ffts(base: Config, size: FftSize) -> Vec<Config> {
    [FftSource::Ch1, FftSource::Ch2, FftSource::Math]
        .map(|source| Config { fft: Some(FftTake { size, source }), ..base })
        .to_vec()
}

/// `base` with each decode read: a lane of its own or the pairs, of a running and of a held record.
fn decodes(base: Config) -> Vec<Config> {
    let take = |lane, live| Config {
        decode: Some(DecodeTake { first: 50, len: 20_000, lane, live }),
        ..base
    };
    DECODES.iter().flat_map(|&lane| [take(lane, true), take(lane, false)]).collect()
}

/// `configs` with measure results of different ages: all due, CH2 due, CH1 and Math due, none due.
fn aged(configs: Vec<Config>) -> Vec<Config> {
    let ages = [[u32::MAX; 3], [0, 700, 0], [700, 0, 700], [0; 3]];
    configs.iter().flat_map(|c| ages.map(|age| Config { meas_age: Some(age), ..*c })).collect()
}

fn deferred(configs: Vec<Config>) -> Vec<Config> {
    configs.into_iter().map(|c| Config { defer_compute: true, ..c }).collect()
}

/// Every kind of plan writes the recorded registers and pops the recorded points.
#[test]
fn every_plan_kind_keeps_its_bus_traffic() {
    use FftSize::{K8, K16};
    let busy = |c| Config { arena_busy: true, ..c };
    let kinds: Vec<(&str, Vec<Config>)> = vec![
        ("display", vec![NONE]),
        ("measure", vec![MEASURE]),
        ("measure math", vec![MEASURE_MATH]),
        ("measure math and due channels", aged(vec![MEASURE_MATH])),
        ("measure, arena busy", vec![busy(MEASURE), busy(MEASURE_MATH)]),
        ("decode", decodes(NONE)),
        ("decode, measure", decodes(MEASURE)),
        ("decode, measure math", decodes(MEASURE_MATH)),
        ("fft 8K", ffts(NONE, K8)),
        ("fft 8K, measure", ffts(MEASURE, K8)),
        ("fft 8K, measure math", ffts(MEASURE_MATH, K8)),
        ("fft 8K, measure thinned", aged(ffts(MEASURE, K8))),
        ("fft 8K, measure math thinned", aged(ffts(MEASURE_MATH, K8))),
        ("fft 8K deferred", deferred(aged(ffts(MEASURE, K8)))),
        ("fft 16K", ffts(NONE, K16)),
        ("fft 16K, measure", ffts(MEASURE, K16)),
        ("fft 16K, measure math", ffts(MEASURE_MATH, K16)),
        ("fft 16K, measure thinned", aged(ffts(MEASURE, K16))),
        ("fft 16K, measure math thinned", aged(ffts(MEASURE_MATH, K16))),
        ("fft 16K deferred", deferred(aged(ffts(MEASURE, K16)))),
        ("fft and decode", ffts(MEASURE, K8).into_iter().flat_map(decodes).collect()),
    ];
    let mut got = Vec::new();
    for (name, configs) in &kinds {
        // the reads of an 8K FFT of a short record are rows of their own
        if configs.iter().any(|c| c.fft.is_some_and(|f| f.size == K8)) {
            got.push((name.to_string(), Traffic::of(configs, FULL.iter().copied())));
            let short = Traffic::of(configs, SHORT.iter().copied());
            got.push((format!("{name}, short record"), short));
        } else {
            let all = SHORT.iter().chain(FULL).copied();
            got.push((name.to_string(), Traffic::of(configs, all)));
        }
    }
    let table: String = got
        .iter()
        .map(|(name, t)| {
            format!("    (\"{name}\", {}, {}, {}, 0x{:08X}),\n", t.plans, t.writes, t.points, t.crc)
        })
        .collect();
    let want: Vec<_> = PLANS
        .iter()
        .map(|&(name, plans, writes, points, crc)| {
            (name.to_string(), Traffic { plans, writes, points, crc })
        })
        .collect();
    assert!(got == want, "the bus traffic is now\n{table}");
}

/// (kind, plans run, registers written, points popped, CRC of the sequence).
const PLANS: [(&str, u32, u32, u64, u32); 28] = [
    ("display", 864, 3240, 1041660, 0x83E77F12),
    ("measure", 864, 6048, 15031134, 0xA47E3B30),
    ("measure math", 864, 4176, 5704818, 0x358C624D),
    ("measure math and due channels", 3456, 23256, 55461378, 0x69A6E1BD),
    ("measure, arena busy", 1728, 12240, 22888104, 0xC8CC5A5E),
    ("decode", 5184, 26640, 18871710, 0xB93F8A4A),
    ("decode, measure", 5184, 43488, 102808554, 0x1F17F2C4),
    ("decode, measure math", 5184, 32256, 46850658, 0xA52AA667),
    ("fft 8K", 720, 4920, 3860760, 0x8F7DDD9B),
    ("fft 8K, short record", 360, 2280, 1298700, 0x167118B8),
    ("fft 8K, measure", 720, 9528, 26737668, 0xAE2DA3FB),
    ("fft 8K, measure, short record", 360, 4296, 3458628, 0xFC57C3FC),
    ("fft 8K, measure math", 720, 7704, 17626224, 0xF737D917),
    ("fft 8K, measure math, short record", 360, 3528, 2652252, 0x09067927),
    ("fft 8K, measure thinned", 2880, 34512, 76895256, 0x514BF57A),
    ("fft 8K, measure thinned, short record", 1440, 16032, 12106656, 0x8E104B5D),
    ("fft 8K, measure math thinned", 2880, 36672, 78556776, 0x37356FEC),
    ("fft 8K, measure math thinned, short record", 1440, 17472, 13402656, 0xC769ACF9),
    ("fft 8K deferred", 2880, 34512, 76895256, 0xEDC07FA1),
    ("fft 8K deferred, short record", 1440, 16032, 12106656, 0xFFB55C23),
    ("fft 16K", 540, 4620, 8732370, 0xE4D065C2),
    ("fft 16K, measure", 540, 8124, 29846766, 0xBF4934BF),
    ("fft 16K, measure math", 540, 6732, 21440328, 0x1AD46660),
    ("fft 16K, measure thinned", 2160, 29856, 92075682, 0x5CCC4EEA),
    ("fft 16K, measure math thinned", 2160, 31536, 93934722, 0x37B24C75),
    ("fft 16K deferred", 2160, 29856, 92075682, 0x3A6A161C),
    ("fft and decode", 4320, 67728, 182214522, 0xB323B460),
    ("fft and decode, short record", 2160, 31056, 26731104, 0xCD6E435D),
];

/// The Pops of no points (a decode read of a record with no written sample) are in the plans: the
/// bus traffic above leaves them out, so this is the one place that sees them.
#[test]
fn a_decode_of_an_empty_record_pops_no_points() {
    let acq = Setup::default().acq();
    let n = acq.depth.samples();
    let configs = decodes(NONE);
    let run = |part| {
        let mut t = Traffic::default();
        let empty: u32 = configs
            .iter()
            .map(|&c| {
                t.run(Plan::new(Config { depth: n, ch_on: [true, true], ..c }).unwrap(), &acq, part)
            })
            .sum();
        (empty, t.points)
    };
    // no sample written: one Pop of no points per decode read (3 lanes, running and held)
    let none = Samples::within(0, 0, n);
    assert_eq!(run(Partial::Cut { samples: none, triggered: true }), (6, 0));
    // a whole record: the decode reads its points
    assert_eq!(run(Partial::Whole), (0, 23_700));
}
