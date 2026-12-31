//! What one run reads: the take-list entry kinds, the lanes, the FFT and decode takes, the run
//! `Config` and the measure renewal pick of an FFT run.

use super::{Purpose, Window};
use crate::acq::Depth;

/// What one take-list entry does with the held record: a read of the FIFO, or work on the codes
/// that a read left in the arena.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Read {
    /// FIFO read 0: the only read of the display and the decode, the levels of the measure.
    First,
    /// FIFO read 1: the timing of the measure, the other bins of the 16K FFT.
    Second,
    /// The one-read measure (purpose Measure, `Step::Replay` steps only).
    Replay,
    /// The compute steps of FFT read 0 behind the timing replay of `Plan::fft_codes_lane` (purpose
    /// Fft, `Step::Compute` steps only): compute step 0 windows the arena in place, so the replay
    /// of its input codes runs first.
    LateCompute,
    /// No sample of the decode window is written: one `Step::Pop` of no points (purpose Decode)
    /// that begins and ends the decode without a take, so that it finishes with an empty list.
    NothingWritten,
}

impl Read {
    /// The entry reads the FIFO.
    pub(super) const fn fifo(self) -> bool {
        matches!(self, Read::First | Read::Second)
    }

    /// The number of the FIFO read, as the steps carry it; None = the entry reads no FIFO.
    pub(super) const fn number(self) -> Option<u8> {
        match self {
            Read::First => Some(0),
            Read::Second => Some(1),
            Read::Replay | Read::LateCompute | Read::NothingWritten => None,
        }
    }
}

/// Whom one take-list entry reads for: the purpose of its steps, with the measure of the Math
/// stream apart from the one of the channels, because a run may do both, one after the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReadFor {
    Display,
    Decode,
    MeasureMath,
    MeasureChannels,
    Fft,
}

impl ReadFor {
    pub(super) const fn purpose(self) -> Purpose {
        match self {
            ReadFor::Display => Purpose::Display,
            ReadFor::Decode => Purpose::Decode,
            ReadFor::MeasureMath | ReadFor::MeasureChannels => Purpose::Measure,
            ReadFor::Fft => Purpose::Fft,
        }
    }

    /// The measure `lane` belongs to.
    pub(super) const fn measure(lane: Lane) -> ReadFor {
        match lane {
            Lane::Math => ReadFor::MeasureMath,
            Lane::Ch1 | Lane::Ch2 | Lane::DecodePairs => ReadFor::MeasureChannels,
        }
    }
}

/// What a read takes from the FIFO words, each of which holds one point of both channels (in a
/// SINGLE record two points of the one channel).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lane {
    /// The points of CH1 (lane A).
    Ch1,
    /// The points of CH2 (lane B).
    Ch2,
    /// CH1 and CH2 of each word combined to one i8 code stream (chan_math::PairStream).
    Math,
    /// Each word as one pair `(CH1[k], CH2[k])`: the decode read of I2C and SPI. Never measured,
    /// never an FFT source.
    DecodePairs,
}

impl Lane {
    /// The lane of CH2 (true) or CH1 (false).
    pub const fn channel(ch2: bool) -> Lane {
        if ch2 { Lane::Ch2 } else { Lane::Ch1 }
    }

    /// The lanes with a measure result, at their `slot`.
    pub(super) const MEASURED: [Lane; 3] = [Lane::Ch1, Lane::Ch2, Lane::Math];

    /// The slot of the lane's measure result: CH1 0, CH2 1, Math 2. The decode pairs have no
    /// result; their 0 is not used.
    pub const fn slot(self) -> usize {
        match self {
            Lane::Ch1 | Lane::DecodePairs => 0,
            Lane::Ch2 => 1,
            Lane::Math => 2,
        }
    }

    /// The working state a lane is measured in (stream state and arena half of the kept codes): the
    /// channel's, and that of CH1 for the Math stream, whose measure ends before the one of the
    /// channels begins (`Plan::takes`). The decode pairs have no such state; their 0 is not used.
    pub const fn half(self) -> usize {
        match self {
            Lane::Ch2 => 1,
            Lane::Ch1 | Lane::Math | Lane::DecodePairs => 0,
        }
    }

    /// The channels the lane needs are on.
    pub(super) const fn on(self, ch_on: [bool; 2]) -> bool {
        match self {
            Lane::Ch1 => ch_on[0],
            Lane::Ch2 => ch_on[1],
            Lane::Math | Lane::DecodePairs => ch_on[0] && ch_on[1],
        }
    }
}

/// A compute step of an FFT read (`fft_mcu::Run::compute`), in run order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ComputeStep {
    /// 8K: window x code >> 8; 16K: twiddle W_N^(m r).
    Pre = 0,
    /// Pass 1 (stages 0-5 per 64-point column, per-column exponent), columns 0-31.
    Columns0 = 1,
    /// Pass 1, columns 32-63.
    Columns1 = 2,
    /// Pass 2 (stages 6-11 per row + bin powers), conjugate row pairs r = 0-8.
    Rows0 = 3,
    /// Pass 2, r = 9-16.
    Rows1 = 4,
    /// Pass 2, r = 17-24.
    Rows2 = 5,
    /// Pass 2, r = 25-32.
    Rows3 = 6,
    /// 8K: real split; 16K: bins 4k + r; folds the bins into the view columns + peak.
    Post = 7,
}

impl ComputeStep {
    pub const ALL: [ComputeStep; 8] = [
        ComputeStep::Pre,
        ComputeStep::Columns0,
        ComputeStep::Columns1,
        ComputeStep::Rows0,
        ComputeStep::Rows1,
        ComputeStep::Rows2,
        ComputeStep::Rows3,
        ComputeStep::Post,
    ];

    /// Step `k` of a read; any `k` from 7 up is the last one.
    #[inline]
    pub const fn at(k: u32) -> ComputeStep {
        match k {
            0 => ComputeStep::Pre,
            1 => ComputeStep::Columns0,
            2 => ComputeStep::Columns1,
            3 => ComputeStep::Rows0,
            4 => ComputeStep::Rows1,
            5 => ComputeStep::Rows2,
            6 => ComputeStep::Rows3,
            _ => ComputeStep::Post,
        }
    }

    /// The step after this one; None after the last.
    #[inline]
    pub const fn next(self) -> Option<ComputeStep> {
        match self {
            ComputeStep::Post => None,
            step => Some(ComputeStep::at(step as u32 + 1)),
        }
    }
}

/// Compute steps per FFT read.
pub const FFT_COMPUTE_STEPS: u8 = ComputeStep::ALL.len() as u8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FftSize {
    K8,
    K16,
}

impl FftSize {
    pub const fn n(self) -> u16 {
        match self {
            FftSize::K8 => 8192,
            FftSize::K16 => 16384,
        }
    }

    /// Reads of the held record (16K = 2: read 0 the even bins (folded 8K real FFT), read 1 the
    /// bins 4k + 1 and, by conjugate symmetry, 4k + 3).
    pub const fn reads(self) -> u8 {
        match self {
            FftSize::K8 => 1,
            FftSize::K16 => 2,
        }
    }

    /// The samples the take reads of a record of `depth`: N, or all of a 4000 / 8000 sample record
    /// into the 8K take (`fft_mcu::Run` pads it with zeros); None = the record is too short.
    #[inline(never)]
    pub const fn samples_of(self, depth: u32) -> Option<u16> {
        match self {
            _ if depth >= self.n() as u32 => Some(self.n()),
            FftSize::K8 if depth >= Depth::K4.samples() => Some(depth as u16),
            _ => None,
        }
    }
}

/// The take of a view of `points` samples over a record of `depth`: `fft_take_size`, the 8K take
/// for a record too short for the 16K one; None = too short for both.
pub const fn fft_take_of(points: u32, depth: u32) -> Option<FftSize> {
    let size = fft_take_size(points);
    if size.samples_of(depth).is_some() {
        Some(size)
    } else if FftSize::K8.samples_of(depth).is_some() {
        Some(FftSize::K8)
    } else {
        None
    }
}

/// The take size holding an FFT of `points` samples: K8 up to 8192 (the view's N = 1024 .. 8192),
/// else K16.
pub const fn fft_take_size(points: u32) -> FftSize {
    if points <= FftSize::K8.n() as u32 { FftSize::K8 } else { FftSize::K16 }
}

/// The stream an FFT take pops.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FftSource {
    Ch1,
    Ch2,
    /// The Math stream (`Lane::Math`).
    Math,
}

impl FftSource {
    /// The channel take of CH2 (true) or CH1 (false).
    pub const fn channel(ch2: bool) -> FftSource {
        if ch2 { FftSource::Ch2 } else { FftSource::Ch1 }
    }

    /// Lane B (CH2) of a channel take; false for CH1 and Math.
    pub const fn ch2(self) -> bool {
        matches!(self, FftSource::Ch2)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FftTake {
    pub size: FftSize,
    pub source: FftSource,
}

impl FftTake {
    /// The lane the FFT pops.
    pub const fn lane(self) -> Lane {
        match self.source {
            FftSource::Ch1 => Lane::Ch1,
            FftSource::Ch2 => Lane::Ch2,
            FftSource::Math => Lane::Math,
        }
    }

    /// Samples the take reads of a record of `depth` (`FftSize::samples_of`); 0 = none.
    pub(super) fn samples(self, depth: u32) -> u32 {
        self.size.samples_of(depth).map_or(0, u32::from)
    }
}

/// Samples of one decode read in RUN, the pre-roll before the window included (decode::job
/// `LIVE_PREROLL`; a held record decodes its whole window).
pub const LIVE_DECODE_MAX: u32 = 8192;

/// The decode read of a run (`Config::decode`): the samples `first.. first + len` of the record, of
/// the shown window and before it (decode::job::Key), of `lane` (a channel or `Lane::DecodePairs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodeTake {
    pub first: u32,
    pub len: u32,
    pub lane: Lane,
    /// RUN: the read stops after LIVE_DECODE_MAX samples (decode::job `LIVE_PREROLL` included);
    /// held: the whole window.
    pub live: bool,
}

/// What one take run reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// The display window as written to the FPGA; the display take reads `take_window` of it.
    pub display: Window,
    /// Samples per channel of the held record (Depth::samples).
    pub depth: u32,
    pub ch_on: [bool; 2],
    pub measure: bool,
    /// The measure source is the Math stream (`Lane::Math`, both channels on), not the channels.
    /// With `meas_age` the channels that are on are measured too, every MEAS_RENEW_MS.
    pub measure_math: bool,
    pub fft: Option<FftTake>,
    /// Deferred FFT compute: the last FFT read's compute steps (`deferred_read`) run after this
    /// plan (the fw take-run's pending FFT, overlapping the next runs): the FFT take ends with
    /// Release right after its pops. 16K (2 reads): read 0 computes in the plan (read 1 reuses the
    /// arena), read 1's compute is the deferred one.
    pub defer_compute: bool,
    /// The arena is not free at the run's start (`arena_owner` != Free: a deferred FFT compute of
    /// an earlier run) and the run has no deferred FFT take of its own: no read-0 codes are kept
    /// (`Plan::codes_in_arena` false), measure reads twice. (A deferred carrier started over a
    /// pending compute is not busy: the fw holds its FFT pops until that compute is done, then
    /// the arena is its take's.)
    pub arena_busy: bool,
    /// This run's decode read (None = no decode take).
    pub decode: Option<DecodeTake>,
    /// Age (ms) of the published measure result per lane slot (`Lane::slot`; u32::MAX = none for
    /// this setup): a run with an FFT take (Timing and levels would take a third of the run
    /// time) measures only the slot `renew_slot` picks, and a run without one
    /// measures the channels beside a Math source only when one of them is MEAS_RENEW_MS old. The
    /// others keep their published values (fw take-run done: carry). None = no thinning: every lane
    /// of the measure source and no other.
    pub meas_age: Option<[u32; 3]>,
}

/// A thinned lane's published measure result is renewed once it is this old: any lane in runs with
/// an FFT take, 16K and 8K (a run without a due lane takes no measure read), and the channels
/// beside a Math source.
pub const MEAS_RENEW_MS: u32 = 500;

/// The one lane slot an FFT run measures: of the slots in `measured`, the oldest whose result is >=
/// MEAS_RENEW_MS old (`age` u32::MAX = no published result); a tie takes CH1, CH2, then
/// Math. The renewed slot's age drops to 0, so the lanes take turns, Math last: the three results
/// stand together from the Math run until the next CH1 run. None = no slot due (no measure take
/// this run).
pub fn renew_slot(measured: [bool; 3], age: [u32; 3]) -> Option<u8> {
    let mut pick: Option<usize> = None;
    for s in [Lane::Ch1, Lane::Ch2, Lane::Math].map(Lane::slot) {
        if measured[s] && age[s] >= MEAS_RENEW_MS && pick.is_none_or(|p| age[s] > age[p]) {
            pick = Some(s);
        }
    }
    pick.map(|s| s as u8)
}
