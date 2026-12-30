//! The board HDS2202: the clock chip on S32, and K3 with the lanes behind it. A wrong set-up of
//! that chip is a scope without samples.
use lvds_adc::*;
use model_library::{Ball, Design};
use std::collections::VecDeque;

/// The set-up words of the board (`docs/developer/51-lvds-board-2202.md`, "Clock chip").
const WORDS: [u32; 8] = [
    0x02D0_F087,
    0x030C_0006,
    0x0040_0005,
    0x0020_31FC,
    0x0080_801B,
    0x0006_B342,
    0x0000_7FF9,
    0x01F4_0000,
];
/// Half a bit on S32.
const HALF_BIT_PS: u64 = 1_600_000;
/// E8, D8, E7 between two frames.
const REST: ClockChipLevels = [false, false, true];
/// The slow balls of the ADC in the order of `SetupBall`: out of reset and powered.
const ADC_ON: SetupLevels = [false, false, true, true, true, false, false];
const ADC_IN_RESET: SetupLevels = [false, false, true, true, false, false, false];

#[derive(Clone, Copy, Debug)]
enum Sender {
    Right,
    LowBitFirst,
    /// The data changes with the rising clock edge.
    HalfABitLate,
    Clocks(u32),
    /// E7 stays high.
    NoFrame,
}

/// The levels of S32, a step each half bit. As the FPGA sends it: E7 falls with the first bit, the
/// data changes at the falling edge, E7 rises with the falling edge after the last bit.
fn frame(sender: Sender, word: u32) -> Vec<ClockChipLevels> {
    let word = if matches!(sender, Sender::LowBitFirst) { word.reverse_bits() } else { word };
    let clocks = if let Sender::Clocks(clocks) = sender { clocks } else { 32 };
    let select = matches!(sender, Sender::NoFrame);
    let mut steps = Vec::new();
    let mut last = false;
    for k in 0..clocks {
        let bit = word.checked_shl(k).unwrap_or(0) >> 31 == 1;
        let early = if matches!(sender, Sender::HalfABitLate) { last } else { bit };
        steps.extend([[early, false, select], [bit, true, select]]);
        last = bit;
    }
    steps.extend([REST, REST]);
    steps
}

fn frames(words: impl IntoIterator<Item = u32>) -> Vec<ClockChipLevels> {
    words.into_iter().flat_map(|word| frame(Sender::Right, word)).collect()
}

/// The slow side alone, the ADC on.
fn port() -> SetupPort {
    let mut port = SetupPort::with_clock_chip();
    port.pins(0, ADC_ON);
    port.clock_chip_pins(0, REST);
    port
}

fn send(port: &mut SetupPort, steps: &[ClockChipLevels]) {
    steps.iter().for_each(|&levels| port.clock_chip_pins(0, levels));
}

/// Only the balls of this board, J6 and K5 not among them. Sends its steps on S32 and takes the
/// lanes at every edge of K3.
struct Fpga {
    names: Vec<&'static str>,
    levels: Vec<bool>,
    now_ps: u64,
    steps: VecDeque<ClockChipLevels>,
    /// Time of each edge of K3, and the lanes before it.
    captured: Vec<(u64, u16)>,
}

impl Fpga {
    fn new(steps: Vec<ClockChipLevels>) -> Fpga {
        let s32 = ["E8", "D8", "E7"];
        let slow = SetupBall::ALL.map(SetupBall::name);
        let names = [&s32[..], &slow, &LANES, &[CAPTURE_CLOCK]].concat();
        let mut levels = [&REST[..], &ADC_ON].concat();
        levels.resize(names.len(), false);
        Fpga { names, levels, now_ps: 0, steps: steps.into(), captured: Vec::new() }
    }
}

impl Design for Fpga {
    fn find(&mut self, name: &str) -> Option<Ball> {
        self.names.iter().position(|n| *n == name).map(|n| Ball(n as i32))
    }
    fn watch(&mut self, _: Ball) {}
    fn release(&mut self, _: Ball) {}
    fn set(&mut self, ball: Ball, level: bool) {
        let ball = ball.0 as usize;
        if self.names[ball] == CAPTURE_CLOCK && self.levels[ball] != level {
            let lanes = self.levels[ball - 16..ball].iter().rev();
            let lanes = lanes.fold(0, |lanes, level| lanes << 1 | u16::from(*level));
            self.captured.push((self.now_ps, lanes));
        }
        self.levels[ball] = level;
    }
    fn get(&mut self, ball: Ball) -> bool {
        self.levels[ball.0 as usize]
    }
    fn advance(&mut self, ps: u64) -> u64 {
        let step = (self.now_ps / HALF_BIT_PS + 1) * HALF_BIT_PS;
        let next = step.min(self.now_ps + ps);
        if next == step {
            if let Some(levels) = self.steps.pop_front() {
                self.levels[..3].copy_from_slice(&levels);
            }
        }
        next - std::mem::replace(&mut self.now_ps, next)
    }
}

#[test]
fn the_board_words_start_k3_with_500_mhz_and_8_samples_of_each_channel_in_8_ns() {
    let steps = frames([WORDS, WORDS].concat());
    // the frame of the eighth word ends one half bit before its last step
    let eighth_word_ps = (steps.len() / 2 - 1) as u64 * HALF_BIT_PS;
    let end = steps.len() as u64 * HALF_BIT_PS;
    let adc = LvdsAdc::hds2202(HDS2202_SAMPLE_FS, 500, ramp([0x10, 0x80], [1, 3]));
    let mut bench = Bench::new(Fpga::new(steps), adc).unwrap();
    bench.run_ps(end).unwrap();

    let words: Vec<u32> =
        bench.adc.setup().record().clock_chip_words().map(|word| word.0).collect();
    assert_eq!(words, [WORDS, WORDS].concat());
    let captured = &bench.design.captured;
    assert_eq!(captured[0].0, eighth_word_ps + 1000);
    assert!(captured.windows(2).all(|edges| edges[1].0 - edges[0].0 == 1000));
    // the first edge has no sample before it
    let codes: Vec<[u8; 2]> = captured[1..9].iter().map(|edge| edge.1.to_le_bytes()).collect();
    let expected: Vec<[u8; 2]> = (0..8).map(|n| [0x10 + n, 0x80 + 3 * n]).collect();
    assert_eq!(codes, expected);
}

#[test]
fn with_one_word_missing_k3_stands_still_until_that_word_comes() {
    for missing in WORDS {
        let mut port = port();
        let sent = WORDS.into_iter().filter(|word| *word != missing);
        send(&mut port, &frames(sent.clone().chain(sent)));
        assert!(!port.running(), "without 0x{missing:08X}");
        let stream = LaneStream::new(noise(1), WordSamples::Eight);
        assert_eq!(LaneWords::default().next(&stream, &port), None);
        send(&mut port, &frames([missing]));
        assert!(port.running(), "0x{missing:08X} came last");
    }
}

/// A property of the model, no proof about the chip: whether the chip starts with the words sent
/// once is not known, the board gets them twice.
#[test]
fn in_the_model_the_words_sent_once_are_enough() {
    let mut port = port();
    send(&mut port, &frames(WORDS));
    assert!(port.running());
}

#[test]
fn a_wrong_sender_starts_no_clock_and_a_wrong_number_of_clocks_is_reported() {
    let cases = [
        (Sender::LowBitFirst, 8, None),
        (Sender::HalfABitLate, 8, None),
        (Sender::Clocks(31), 0, Some(31)),
        (Sender::Clocks(33), 0, Some(33)),
        (Sender::NoFrame, 0, None),
    ];
    for (sender, words, bad_bits) in cases {
        let mut port = port();
        WORDS.iter().for_each(|&word| send(&mut port, &frame(sender, word)));
        assert!(!port.running(), "{sender:?}");
        let taken: Vec<u32> = port.record().clock_chip_words().map(|word| word.0).collect();
        assert_eq!(taken.len(), words, "{sender:?}");
        assert_ne!(taken, WORDS, "{sender:?}");
        let bad = port.record().steps().filter_map(|event| match event.what {
            What::BadClockChipFrame(bits) => Some(bits),
            _ => None,
        });
        let expected: Vec<u32> = bad_bits.into_iter().flat_map(|bits| [bits; 8]).collect();
        assert_eq!(bad.collect::<Vec<_>>(), expected, "{sender:?}");
    }
}

#[test]
fn a_restart_of_the_adc_needs_no_new_clock_chip_words() {
    let mut port = port();
    send(&mut port, &frames(WORDS));
    port.pins(0, ADC_IN_RESET);
    assert!(!port.running());
    port.pins(0, ADC_ON);
    assert!(port.running());
}
