//! What one run reads: the take-list entry kinds, the lanes, the FFT and decode takes, the run
//! `Config` and the measure renewal pick of an FFT run.

use super::Window;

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
}

impl Read {
    /// The entry reads the FIFO.
    pub(super) const fn fifo(self) -> bool {
        matches!(self, Read::First | Read::Second)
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

    /// The per-lane slot (measure state and result, kept codes, `Plan::ram_lanes`): the channel's,
    /// and slot 0 for the Math stream, because a run that measures it measures no channel
    /// (`Plan::measured`). The decode pairs have no state in a slot; their 0 is not used.
    pub const fn slot(self) -> usize {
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

    /// The `src` of the console `SHADOWF` line: 1 CH1, 2 CH2, 3 Math.
    pub const fn summary_src(self) -> u8 {
        match self.source {
            FftSource::Ch1 => 1,
            FftSource::Ch2 => 2,
            FftSource::Math => 3,
        }
    }
}

/// Samples of one decode read in RUN, the pre-roll before the window included (decode_job
/// `LIVE_PREROLL`; a held record decodes its whole window).
pub const LIVE_DECODE_MAX: u32 = 8192;

/// The decode read of a run (`Config::decode`): the shown window's samples `first.. first + len` of
/// the record (decode_job::Key), of `lane` (a channel or `Lane::DecodePairs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodeTake {
    pub first: u32,
    pub len: u32,
    pub lane: Lane,
    /// RUN: the read stops after LIVE_DECODE_MAX samples (decode_job `LIVE_PREROLL` included);
    /// held: the whole window.
    pub live: bool,
}

/// What one shadow run reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// The display window as written to the FPGA; the display take reads `take_window` of it.
    pub display: Window,
    /// Samples per channel of the held record (Depth::samples).
    pub depth: u32,
    pub ch_on: [bool; 2],
    pub measure: bool,
    /// Measure the Math stream (`Lane::Math`, both channels on) instead of the channels.
    pub measure_math: bool,
    pub fft: Option<FftTake>,
    /// Deferred FFT compute: the last FFT read's compute steps (`deferred_read`) run after this
    /// plan (the fw shadow's pending FFT, overlapping the next runs): the FFT take ends with
    /// Release right after its pops. 16K (2 reads): read 0 computes in the plan (read 1 reuses the
    /// arena), read 1's compute is the deferred one.
    pub defer_compute: bool,
    /// The arena is not free at the run's start (`arena_owner` != Free: a deferred FFT compute of
    /// an earlier run) and the run has no deferred FFT take of its own: no read-0 codes are kept
    /// (ram_lanes empty), measure reads twice. (A deferred carrier started over a pending compute
    /// is not busy: the fw holds its FFT pops until that compute is done, then the arena is its
    /// take's.)
    pub arena_busy: bool,
    /// This run's decode read (None = no decode take).
    pub decode: Option<DecodeTake>,
    /// Age (ms) of the published measure result per lane slot (`Lane::slot`; u32::MAX = none for
    /// this setup): a run with an FFT take (16K: Timing + levels were 36 of
    /// 116 ms/run; 8K likewise) measures only the slot `renew_slot` picks, the other keeps its
    /// published values (fw shadow done: carry). None = no thinning (every measured lane, as
    /// no-FFT runs always do).
    pub meas_age: Option<[u32; 2]>,
}

/// FFT-run measure thinning (16K and 8K): a lane's published measure result is renewed once it is
/// this old (unit check: both lanes' values renewed inside 1 s; an FFT run without a due lane takes
/// no measure read).
pub const MEAS_RENEW_MS: u32 = 500;

/// The one lane slot an FFT run measures: of the slots in `measured`, the oldest whose result is >=
/// MEAS_RENEW_MS old (`age` u32::MAX = no published result); a tie takes the lower slot. The
/// renewed slot's age drops to 0, so the lanes take turns. None = no slot due (no measure take this
/// run).
pub fn renew_slot(measured: [bool; 2], age: [u32; 2]) -> Option<u8> {
    let mut pick: Option<usize> = None;
    for s in 0..2 {
        if measured[s] && age[s] >= MEAS_RENEW_MS && pick.is_none_or(|p| age[s] > age[p]) {
            pick = Some(s);
        }
    }
    pick.map(|s| s as u8)
}
