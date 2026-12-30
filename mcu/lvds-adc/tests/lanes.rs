//! The ADC against a small lane receiver: it sends a clock on J6 and set-up frames, and takes the
//! lanes at every edge of K3. It knows only balls and levels.
use lvds_adc::*;
use model_library::{Ball, Design};
use std::collections::VecDeque;
use std::num::NonZeroU64;

const NAMES: [&str; 26] = [
    "B3", "B2", "C1", "C3", "D3", "E2", "F2", "G3", "H2", "J3", "K2", "L3", "M2", "N3", "P2", "R2",
    "K3", "J6", "K5", "T4", "P5", "T5", "P6", "R5", "R7", "P7",
];
const K3: usize = 16;
const J6: usize = 17;

#[derive(Default)]
struct Receiver {
    levels: [bool; NAMES.len()],
    now_ps: u64,
    /// Time from edge to edge of J6 and K5.
    half_period_ps: u64,
    script: VecDeque<(u64, &'static str, bool)>,
    script_end_ps: u64,
    captured: Vec<u16>,
}

fn index(name: &str) -> usize {
    NAMES.iter().position(|n| *n == name).unwrap()
}

impl Receiver {
    /// Set-up balls at rest, the chip out of reset and powered.
    fn new(half_period_ps: u64) -> Receiver {
        let mut receiver = Receiver { half_period_ps, script_end_ps: 1000, ..Receiver::default() };
        for name in ["T5", "P6", "R5"] {
            receiver.levels[index(name)] = true;
        }
        receiver
    }
    fn pin(&mut self, name: &'static str, level: bool) {
        self.script_end_ps += 10_000;
        self.script.push_back((self.script_end_ps, name, level));
    }
    /// The low `bits` bits of `value`, high bit first.
    fn frame(&mut self, select: &'static str, value: u32, bits: u32) {
        self.pin(select, false);
        for k in (0..bits).rev() {
            self.pin("P5", false);
            self.pin("T4", value >> k & 1 == 1);
            self.pin("P5", true);
        }
        self.pin(select, true);
    }
}

impl Design for Receiver {
    fn find(&mut self, name: &str) -> Option<Ball> {
        NAMES.iter().position(|n| *n == name).map(|n| Ball(n as i32))
    }
    fn watch(&mut self, _: Ball) {}
    fn release(&mut self, _: Ball) {}
    fn set(&mut self, ball: Ball, level: bool) {
        let ball = ball.0 as usize;
        if ball == K3 && self.levels[K3] != level {
            let lanes = (0..16).fold(0, |lanes, k| lanes | u16::from(self.levels[k]) << k);
            self.captured.push(lanes);
        }
        self.levels[ball] = level;
    }
    fn get(&mut self, ball: Ball) -> bool {
        self.levels[ball.0 as usize]
    }
    fn advance(&mut self, ps: u64) -> u64 {
        let clock = (self.now_ps / self.half_period_ps + 1) * self.half_period_ps;
        let script = self.script.front().map_or(u64::MAX, |step| step.0);
        let next = clock.min(script).min(self.now_ps + ps);
        if next == clock {
            self.levels[J6] ^= true;
            self.levels[J6 + 1] ^= true;
        }
        if next == script {
            let (_, name, level) = self.script.pop_front().unwrap();
            self.levels[index(name)] = level;
        }
        next - std::mem::replace(&mut self.now_ps, next)
    }
}

type Source = Box<dyn Fn(u64) -> [u8; 2]>;

/// J6 at 500 MHz, a sample at each rising edge.
fn bench(receiver: Receiver, source: Source, word: WordSamples) -> Bench<Receiver, Source> {
    let stream = LaneStream::new(source, word);
    let adc = LvdsAdc::new(SampleClock::FromFpga(SampleOn::RisingEdge), 1000, stream);
    Bench::new(receiver, adc).unwrap()
}

/// What the receiver took after the first edge of K3, which has no sample before it.
fn received(bench: &Bench<Receiver, Source>) -> &[u16] {
    &bench.design.captured[1..]
}

fn lane(ball: &str) -> Lane {
    Lane::at(ball).unwrap()
}

fn every_fault() -> [Fault; 6] {
    [
        Fault::LanesSwapped(lane("C1"), lane("P2")),
        Fault::WeightsTurned,
        Fault::SamplesTurned,
        Fault::LaneLate(lane("J3")),
        Fault::ClockHalved,
        Fault::WrongBit { lane: lane("G3"), period: NonZeroU64::new(40).unwrap() },
    ]
}

#[test]
fn the_lanes_and_the_words_carry_the_same_samples() {
    let mut cases: Vec<Vec<Fault>> = every_fault().map(|fault| vec![fault]).to_vec();
    cases.push(vec![]);
    cases.push(every_fault().to_vec());
    for word in [WordSamples::Four, WordSamples::Eight] {
        for faults in &cases {
            let mut bench = bench(Receiver::new(1000), Box::new(noise(7)), word);
            bench.adc.stream.faults = faults.clone();
            bench.run_ps(2_000_000).unwrap();
            let mut words = LaneWords::default();
            let width = word as usize;
            let from_lanes = received(&bench).chunks_exact(width);
            assert!(from_lanes.len() > 50);
            for (n, samples) in from_lanes.enumerate() {
                let mut expected = 0;
                for (i, lanes) in samples.iter().enumerate() {
                    for k in 0..16 {
                        expected |= u128::from(lanes >> k & 1) << (k * width + i);
                    }
                }
                let got = words.next(&bench.adc.stream, bench.adc.setup());
                assert_eq!(got, Some(expected), "word {n}, {word:?}, {faults:?}");
            }
        }
    }
}

#[test]
fn a_ramp_arrives_in_order_and_every_fault_breaks_it() {
    let in_order = |faults: Vec<Fault>| {
        let source = Box::new(ramp([0x10, 0x80], [1, 3]));
        let mut bench = bench(Receiver::new(1000), source, WordSamples::Four);
        bench.adc.stream.faults = faults;
        bench.run_ps(2_000_000).unwrap();
        let codes: Vec<[u8; 2]> = received(&bench).iter().map(|v| v.to_le_bytes()).collect();
        assert!(codes.len() > 400);
        codes[0] == [0x10, 0x80]
            && codes
                .windows(2)
                .all(|w| w[1][0].wrapping_sub(w[0][0]) == 1 && w[1][1].wrapping_sub(w[0][1]) == 3)
    };
    assert!(in_order(vec![]));
    for fault in every_fault() {
        assert!(!in_order(vec![fault]), "{fault:?}");
    }
}

/// The pattern switched on through the bus, on both halves.
fn pattern_on(receiver: &mut Receiver) {
    for select in ["T5", "P6"] {
        for word in [0x6C_0004, 0x70_827D, 0x1E_8127] {
            receiver.frame(select, word, 24);
        }
    }
}

#[test]
fn with_the_pattern_on_only_the_late_lane_disagrees_with_its_group() {
    for (fault, expected) in [(None, 0), (Some(Fault::LaneLate(lane("R2"))), 0x8000)] {
        let mut receiver = Receiver::new(1000);
        pattern_on(&mut receiver);
        let start = receiver.script_end_ps;
        let mut bench = bench(receiver, Box::new(noise(1)), WordSamples::Four);
        bench.adc.stream.faults.extend(fault);
        bench.run_ps(start + 10_000).unwrap();
        bench.design.captured.clear();
        bench.run_ps(400_000).unwrap();
        let taken = received(&bench);
        let edges = taken.windows(2).filter(|w| w[0] & 1 != w[1] & 1).count();
        assert_eq!(edges, taken.len() / 5);
        // each lane XOR lane 0 of its group: constant while no lane is late
        let against_lane_0 = |v: u16| {
            let [a, b] = v.to_le_bytes();
            u16::from_le_bytes([a, b].map(|g| if g & 1 == 1 { !g } else { g }))
        };
        let moved = taken.iter().fold(0, |m, v| m | against_lane_0(*v) ^ against_lane_0(taken[0]));
        assert_eq!(moved, expected);
    }
}

#[test]
fn a_frame_reaches_the_half_that_is_selected_and_only_with_24_bits() {
    let mut receiver = Receiver::new(1000);
    receiver.frame("P6", 0x29_D137, 24);
    receiver.frame("T5", 0x29_D137, 23);
    receiver.frame("T5", 0x2E_FFFF, 24);
    let end = receiver.script_end_ps;
    let mut bench = bench(receiver, Box::new(noise(1)), WordSamples::Four);
    bench.run_ps(end + 1).unwrap();
    let setup = bench.adc.setup();
    assert_eq!(setup.delays(Half::P6), Some(Delays { high: 3, low: 3 }));
    assert_eq!(setup.delays(Half::T5), None);
    let words: Vec<What> = setup
        .record()
        .steps()
        .map(|event| event.what)
        .filter(|what| !matches!(what, What::Pin(..)))
        .collect();
    assert_eq!(
        words,
        [
            What::Word(Half::P6, SetupWord { address: 0x29, value: 0xD137 }),
            What::BadFrame(Half::T5, 23),
            What::Word(Half::T5, SetupWord { address: 0x2E, value: 0xFFFF }),
        ]
    );
    let text = setup.record().to_string();
    assert_eq!(text.lines().filter(|line| line.ends_with("UNKNOWN")).count(), 1);
}

#[test]
fn a_new_delay_needs_a_restart_and_a_repeated_one_does_not() {
    let run = |steps: &[fn(&mut Receiver)]| {
        let mut receiver = Receiver::new(1000);
        steps.iter().for_each(|step| step(&mut receiver));
        let end = receiver.script_end_ps;
        let mut bench = bench(receiver, Box::new(noise(1)), WordSamples::Four);
        bench.run_ps(end + 1).unwrap();
        (bench.adc.setup().restart_needed(), bench.adc.setup().delays(Half::T5))
    };
    let first: fn(&mut Receiver) = |r: &mut Receiver| r.frame("T5", 0x29_D137, 24);
    let other: fn(&mut Receiver) = |r: &mut Receiver| r.frame("T5", 0x29_D139, 24);
    let reset: fn(&mut Receiver) = |r: &mut Receiver| {
        r.pin("R5", false);
        r.pin("R5", true);
    };
    let old = Some(Delays { high: 3, low: 3 });
    let new = Some(Delays { high: 3, low: 4 });
    assert_eq!(run(&[first, first]), (false, old));
    assert_eq!(run(&[first, other]), (true, new));
    assert_eq!(run(&[first, other, reset, other]), (false, new));
}

#[test]
fn in_reset_and_in_power_down_no_clock_comes_and_a_word_in_reset_is_lost() {
    for (ball, level) in [("R5", false), ("R7", true), ("P7", true)] {
        let mut receiver = Receiver::new(1000);
        receiver.pin(ball, level);
        receiver.frame("T5", 0x29_D137, 24);
        let end = receiver.script_end_ps;
        let mut bench = bench(receiver, Box::new(noise(1)), WordSamples::Four);
        bench.run_ps(20_000).unwrap();
        assert!(bench.design.captured.len() > 1);
        bench.design.captured.clear();
        bench.run_ps(end).unwrap();
        // the one edge is K3 going back to 0
        assert!(bench.design.captured.len() <= 1, "{ball}");
        assert!(bench.design.levels[..=K3].iter().all(|level| !level), "{ball}");
        assert_eq!(LaneWords::default().next(&bench.adc.stream, bench.adc.setup()), None);
        assert_eq!(bench.adc.setup().delays(Half::T5).is_some(), ball != "R5");
    }
}

#[test]
fn an_own_oscillator_keeps_its_offset_of_100_ppm() {
    let stream = LaneStream::new(noise(1), WordSamples::Eight);
    let clock = SampleClock::Own { sample_fs: 1_000_100 };
    let adc = LvdsAdc::new(clock, 500, stream);
    let mut bench = Bench::new(Receiver::new(500_000), adc).unwrap();
    bench.run_ps(100_010_000).unwrap();
    assert_eq!(bench.design.captured.len(), 100_000);
}

#[test]
fn both_places_of_the_gain_trim_give_the_same_trim() {
    let gain = |address, value| SetupWord { address, value }.meaning();
    let last = Meaning::Gain(Trim { coarse: 7, fine: -4 });
    assert_eq!((gain(0x02, 0x0647), gain(0x11, 0x28EE)), (last, last));
    let one = Meaning::Gain(Trim { coarse: 0, fine: 1 });
    assert_eq!((gain(0x0E, 0x0610), gain(0x11, 0x220E)), (one, one));
    assert_eq!(gain(0x08, 0xE600), Meaning::Unknown);
}
