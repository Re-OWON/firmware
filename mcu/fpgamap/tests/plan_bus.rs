//! What each kind of take plan does on the FPGA bus: the register writes and the points popped between them, in order.
//! `PLANS` holds the recorded sequences as a CRC per kind, so a change of the plan's types that moves one write or one
//! pop fails here. A wanted change of the read-out changes the table with it.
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
    fn run(&mut self, mut plan: Plan, acq: &Acq, part: Partial) {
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
                    return;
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
                _ => {}
            }
            plan.done();
        }
        panic!("the plan does not end");
    }

    /// The plans of `configs` over every depth, channel choice, display mode and written part.
    fn of(configs: &[Config]) -> Traffic {
        let mut t = Traffic::default();
        for depth in [Depth::K4, Depth::K8, Depth::S8K, Depth::S16K, Depth::K32, Depth::K64] {
            let acq = Setup { depth, ..Setup::default() }.acq();
            let n = acq.depth.samples();
            let cut =
                |lo, hi| Partial::Cut { samples: Samples::within(lo, hi, n), triggered: true };
            let parts =
                [Partial::Whole, cut(0, n as i32 - 1), cut(100, n as i32), cut(0, 3000), cut(0, 0)];
            for ch_on in [[true, true], [true, false], [false, true], [false, false]] {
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
    let got: Vec<_> = kinds.iter().map(|(name, configs)| (*name, Traffic::of(configs))).collect();
    let table: String = got
        .iter()
        .map(|(name, t)| {
            format!("    (\"{name}\", {}, {}, {}, 0x{:08X}),\n", t.plans, t.writes, t.points, t.crc)
        })
        .collect();
    let want: Vec<_> = PLANS
        .iter()
        .map(|&(name, plans, writes, points, crc)| (name, Traffic { plans, writes, points, crc }))
        .collect();
    assert!(got == want, "the bus traffic is now\n{table}");
}

/// (kind, plans run, registers written, points popped, CRC of the sequence).
const PLANS: [(&str, u32, u32, u64, u32); 21] = [
    ("display", 720, 2700, 868050, 0xB31AC557),
    ("measure", 720, 5076, 14652324, 0x417940A1),
    ("measure math", 720, 3492, 5462808, 0x51F8F4D7),
    ("measure math and due channels", 2880, 19512, 54014538, 0xC010BB9B),
    ("measure, arena busy", 1440, 10008, 21993684, 0xF8AEF92D),
    ("decode", 4320, 21960, 17146050, 0xA697CF3D),
    ("decode, measure", 4320, 36216, 99851694, 0xD0508C4B),
    ("decode, measure math", 4320, 26712, 44714598, 0xB4FE02D5),
    ("fft 8K", 600, 4320, 3667860, 0xC020C243),
    ("fft 8K, measure", 600, 7968, 26088768, 0xA596C3B9),
    ("fft 8K, measure math", 600, 6528, 17159724, 0xC63C32C8),
    ("fft 8K, measure thinned", 2400, 28272, 74299656, 0xB6F6E123),
    ("fft 8K, measure math thinned", 2400, 29472, 75505176, 0xC3F8BE2F),
    ("fft 8K deferred", 2400, 28272, 74299656, 0xB6F6E123),
    ("fft 16K", 450, 4170, 8587695, 0xD9F8FBE3),
    ("fft 16K, measure", 450, 6954, 29360091, 0xD4C918F8),
    ("fft 16K, measure math", 450, 5850, 21090453, 0xC05DB738),
    ("fft 16K, measure thinned", 1800, 25176, 90128982, 0x8BC5ACCE),
    ("fft 16K, measure math thinned", 1800, 26136, 91646022, 0x4F74F927),
    ("fft 16K deferred", 1800, 25176, 90128982, 0x8BC5ACCE),
    ("fft and decode", 3600, 56256, 177317922, 0xB1D043B3),
];
