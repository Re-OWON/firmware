//! The ADC at its balls: levels in, levels out, both with their time.
use crate::board::{ClockChipLevels, SetupLevels};
use crate::samples::{LaneStream, WordSamples};
use crate::setup::SetupPort;
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleOn {
    RisingEdge,
    BothEdges,
}

/// What makes the ADC sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleClock {
    /// The FPGA, on J6.
    FromFpga(SampleOn),
    /// An oscillator of the board: femtoseconds per sample, so that 1 ppm of 1 ns can be set.
    Own { sample_fs: u64 },
    /// The clock chip of the HDS2202 board, `sample_fs` as for `Own`: it runs only after its set-up
    /// words on S32.
    ClockChip { sample_fs: u64 },
}

/// The levels at the inputs of the ADC. `sample_clocks` = J6, K5.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputLevels {
    pub setup: SetupLevels,
    pub sample_clocks: [bool; 2],
}

/// The levels at the outputs of the ADC. Bit k of `lanes` = `LANES[k]`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Outputs {
    pub capture_clock: bool,
    pub lanes: u16,
}

/// The oscillator or clock chip of the board while the ADC runs.
#[derive(Clone, Copy, Debug)]
struct OwnClock {
    start_ps: u64,
    samples: u64,
    sample_fs: u64,
}

impl OwnClock {
    /// Counted from the start, so that the rounding to ps does not add up.
    fn next_ps(&self) -> u64 {
        self.start_ps + (self.samples + 1) * self.sample_fs / 1000
    }
}

#[derive(Debug)]
pub struct LvdsAdc<S> {
    clock: SampleClock,
    /// Time from an edge of K3 to the change of the lanes.
    lane_delay_ps: u64,
    pub stream: LaneStream<S>,
    setup: SetupPort,
    samples: u64,
    own: Option<OwnClock>,
    clock_levels: Option<[bool; 2]>,
    clock_edges: [u64; 2],
    /// Lane levels on their way, with the time they reach the balls.
    on_the_way: VecDeque<(u64, u16)>,
    out: Outputs,
}

impl<S: Fn(u64) -> [u8; 2]> LvdsAdc<S> {
    /// The ADC of the board HDS2202: 8 samples per lane in a word of the FPGA, the clock from the
    /// clock chip. `sample_fs` is `HDS2202_SAMPLE_FS`, or a value beside it for a drift.
    pub fn hds2202(sample_fs: u64, lane_delay_ps: u64, source: S) -> Self {
        let stream = LaneStream::new(source, WordSamples::Eight);
        LvdsAdc::new(SampleClock::ClockChip { sample_fs }, lane_delay_ps, stream)
    }

    pub fn new(clock: SampleClock, lane_delay_ps: u64, stream: LaneStream<S>) -> Self {
        let setup = match clock {
            SampleClock::ClockChip { .. } => SetupPort::with_clock_chip(),
            SampleClock::FromFpga(_) | SampleClock::Own { .. } => SetupPort::default(),
        };
        LvdsAdc {
            clock,
            lane_delay_ps,
            stream,
            setup,
            samples: 0,
            own: None,
            clock_levels: None,
            clock_edges: [0; 2],
            on_the_way: VecDeque::new(),
            out: Outputs::default(),
        }
    }

    pub fn sample_clock(&self) -> SampleClock {
        self.clock
    }
    pub fn setup(&self) -> &SetupPort {
        &self.setup
    }
    /// Edges of both directions seen on J6 and K5.
    pub fn clock_edges(&self) -> [u64; 2] {
        self.clock_edges
    }

    /// When the outputs change next if no input does; None = never.
    pub fn next_event_ps(&self) -> Option<u64> {
        let lanes = self.on_the_way.front().map(|&(at_ps, _)| at_ps);
        lanes.into_iter().chain(self.own.map(|own| own.next_ps())).min()
    }

    /// The levels of S32 from `now_ps` on. Call it at each change, before `update` for that time.
    pub fn clock_chip_pins(&mut self, now_ps: u64, levels: ClockChipLevels) {
        self.setup.clock_chip_pins(now_ps, levels);
    }

    /// The input levels from `now_ps` on; gives the outputs at that time. Call it at each change
    /// of an input and at each `next_event_ps`.
    pub fn update(&mut self, now_ps: u64, inputs: &InputLevels) -> Outputs {
        self.setup.pins(now_ps, inputs.setup);
        let clocks_before = self.clock_levels.replace(inputs.sample_clocks);
        let edges = [0, 1]
            .map(|k| clocks_before.is_some_and(|before| before[k] != inputs.sample_clocks[k]));
        for (count, edge) in self.clock_edges.iter_mut().zip(edges) {
            *count += u64::from(edge);
        }
        if !self.setup.running() {
            self.own = None;
            self.on_the_way.clear();
            self.out = Outputs::default();
            return self.out;
        }
        match self.clock {
            SampleClock::FromFpga(on) => {
                if edges[0] && (on == SampleOn::BothEdges || inputs.sample_clocks[0]) {
                    self.sample(now_ps);
                }
            }
            SampleClock::Own { sample_fs } | SampleClock::ClockChip { sample_fs } => {
                let start = OwnClock { start_ps: now_ps, samples: 0, sample_fs };
                let mut own = self.own.unwrap_or(start);
                while own.next_ps() <= now_ps {
                    self.sample(own.next_ps());
                    own.samples += 1;
                }
                self.own = Some(own);
            }
        }
        let arrived = self.on_the_way.partition_point(|&(at_ps, _)| at_ps <= now_ps);
        if let Some((_, lanes)) = self.on_the_way.drain(..arrived).next_back() {
            self.out.lanes = lanes;
        }
        self.out
    }

    /// An edge of K3 takes the sample that stands on the lanes; the next one follows it.
    fn sample(&mut self, at_ps: u64) {
        if self.samples.is_multiple_of(self.stream.samples_per_edge()) {
            self.out.capture_clock = !self.out.capture_clock;
        }
        let lanes = self.stream.lanes(self.samples, &self.setup);
        self.on_the_way.push_back((at_ps + self.lane_delay_ps, lanes));
        self.samples += 1;
    }
}
