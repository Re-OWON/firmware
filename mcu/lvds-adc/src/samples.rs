//! The samples and the two ways out of the model: lane bits one sample at a time (for the balls),
//! and whole words as they stand behind the input registers of the FPGA. Both take the bits from
//! `LaneStream::lanes`, faults included.
use crate::board::{Half, Lane};
use crate::setup::SetupPort;
use core::num::NonZeroU64;
use std::vec::Vec;

/// Samples of the test pattern that carry the same byte.
const PATTERN_HOLD: u64 = 5;

/// Samples per lane in one word of the FPGA.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WordSamples {
    Four = 4,
    Eight = 8,
}

/// What a wrong board, a wrong reading of the chip or a bad link would do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    LanesSwapped(Lane, Lane),
    /// Bit 7 of a sample on the lane of bit 0, and so on, in both groups.
    WeightsTurned,
    /// The samples of each word leave last one first.
    SamplesTurned,
    /// This lane carries the bit of the sample before.
    LaneLate(Lane),
    /// K3 at half its rate: the FPGA sees every second sample.
    ClockHalved,
    /// This lane carries the wrong level in sample 0 and in every `period`-th sample after it.
    WrongBit {
        lane: Lane,
        period: NonZeroU64,
    },
}

/// Codes that count up, group A and B. Sample n is `start + n * step`.
pub fn ramp(start: [u8; 2], step: [u8; 2]) -> impl Fn(u64) -> [u8; 2] {
    move |n| [0, 1].map(|g| start[g].wrapping_add(step[g].wrapping_mul(n as u8)))
}

/// Codes without a pattern, the same for the same seed (the SplitMix64 mixing of seed + n).
pub fn noise(seed: u64) -> impl Fn(u64) -> [u8; 2] {
    move |n| {
        let mut z = seed.wrapping_add(n.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        z = (z ^ z >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ z >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
        [(z >> 8) as u8, (z >> 40) as u8]
    }
}

/// `source` gives the codes of group A and B at sample n, always the same for the same n.
#[derive(Clone, Debug)]
pub struct LaneStream<S> {
    source: S,
    word: WordSamples,
    pub faults: Vec<Fault>,
}

impl<S: Fn(u64) -> [u8; 2]> LaneStream<S> {
    pub fn new(source: S, word: WordSamples) -> Self {
        LaneStream { source, word, faults: Vec::new() }
    }

    /// The 16 lanes at sample n, bit k = `LANES[k]`.
    pub fn lanes(&self, n: u64, setup: &SetupPort) -> u16 {
        let on_time = self.on_time(n, setup);
        self.faults.iter().fold(on_time, |lanes, fault| match fault {
            Fault::LaneLate(lane) => {
                let before = n.checked_sub(1).map_or(0, |n| self.on_time(n, setup));
                lanes & !lane.mask() | before & lane.mask()
            }
            Fault::WrongBit { lane, period } if n.is_multiple_of(period.get()) => {
                lanes ^ lane.mask()
            }
            _ => lanes,
        })
    }

    fn on_time(&self, n: u64, setup: &SetupPort) -> u16 {
        let word = self.word as u64;
        let turned = self.faults.contains(&Fault::SamplesTurned);
        let n = if turned { n - n % word + (word - 1 - n % word) } else { n };
        let mut codes = (self.source)(n);
        for (code, half) in codes.iter_mut().zip(Half::BOTH) {
            if let Some(bytes) = setup.pattern(half) {
                *code = bytes[usize::from(n / PATTERN_HOLD % 2 == 1)];
            }
        }
        if self.faults.contains(&Fault::WeightsTurned) {
            codes = codes.map(u8::reverse_bits);
        }
        self.faults.iter().fold(u16::from_le_bytes(codes), |lanes, fault| match fault {
            Fault::LanesSwapped(a, b) if (lanes & a.mask() == 0) != (lanes & b.mask() == 0) => {
                lanes ^ a.mask() ^ b.mask()
            }
            _ => lanes,
        })
    }

    /// Samples between two edges of K3.
    pub(crate) fn samples_per_edge(&self) -> u64 {
        if self.faults.contains(&Fault::ClockHalved) { 2 } else { 1 }
    }
}

/// The way out behind the input registers.
#[derive(Clone, Debug, Default)]
pub struct LaneWords {
    /// Samples that are gone.
    sent: u64,
}

impl LaneWords {
    /// The next word: with w samples per word, sample i of lane k is bit `w * k + i`. None = the
    /// ADC sends no clock.
    pub fn next<S: Fn(u64) -> [u8; 2]>(
        &mut self,
        stream: &LaneStream<S>,
        setup: &SetupPort,
    ) -> Option<u128> {
        if !setup.running() {
            return None;
        }
        let width = stream.word as usize;
        let mut word = 0;
        for i in 0..width {
            // an edge of K3 takes the last sample since the edge before it
            self.sent += stream.samples_per_edge();
            let lanes = stream.lanes(self.sent - 1, setup);
            for k in 0..16 {
                word |= u128::from(lanes >> k & 1) << (width * k + i);
            }
        }
        Some(word)
    }
}
