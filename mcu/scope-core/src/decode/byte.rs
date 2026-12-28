//! The byte sampler shared by the UART and the LIN, DMX and Modbus decoders: the Schmitt level, the
//! falling-edge frame start and the per-bit centre sampling of one frame.

use crate::decode::edges::Edge;
use crate::decode::level::{CfgError, MIN_SAMPLES_PER_BIT, Threshold, bit_period_q8};
use crate::decode::uart::{Bits, Config, Parity};

/// One frame the byte sampler read: first / last sample (as `Entry::uart`), the byte, the parity
/// check, the stop bit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RawFrame {
    pub start: u32,
    pub end: u32,
    pub byte: u8,
    /// Parity as configured matches (always true for `Parity::None`).
    pub parity_ok: bool,
    /// The stop bit read high.
    pub stop: bool,
}

/// The byte sampler shared by the UART and the LIN, DMX and Modbus decoders: the Schmitt level, the
/// falling-edge frame start and the per-bit centre sampling. A user feeds `step` one sample at a
/// time and reads the finished frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ByteSampler {
    th: Threshold,
    /// Samples per bit, x 256.
    period_q8: u32,
    /// Index of the next sample fed.
    idx: u32,
    /// In a frame: the sample index of the current bit's centre; while idle: the first sample of
    /// the line's high run (`idle_run_ok`).
    next: u32,
    /// Frame start, x 256 (half a sample before the first low sample: the crossing lies between the
    /// two).
    start_q8: u64,
    shift: u16,
    data_bits: u8,
    parity: Parity,
    /// Bits per frame: start + data + parity + stop.
    frame_bits: u8,
    /// Line level after the last sample (Schmitt), None before the first sample.
    level: Option<bool>,
    phase: Phase,
}

/// What the byte sampler waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// After `wait_idle`: a falling edge after a long enough idle (`idle_run_ok`).
    Unsynced,
    /// The next falling edge: it starts a frame.
    Idle,
    /// The centre of this bit of a frame (0 = start bit).
    Bit(u8),
}

// RAM bound, checked for the build target too (fw build): the state, no heap, no list
// (decode::list::EntryList).
const _: () = assert!(core::mem::size_of::<ByteSampler>() <= 32);

impl ByteSampler {
    pub(crate) fn new(cfg: Config, th: Threshold) -> Result<ByteSampler, CfgError> {
        let period_q8 = bit_period_q8(cfg.sample_rate, cfg.baud)?;
        let data_bits = match cfg.bits {
            Bits::Seven => 7,
            Bits::Eight => 8,
        };
        let frame_bits = 1 + data_bits + u8::from(cfg.parity != Parity::None) + 1;
        Ok(ByteSampler {
            th,
            period_q8,
            idx: 0,
            next: 0,
            start_q8: 0,
            shift: 0,
            data_bits,
            parity: cfg.parity,
            frame_bits,
            level: None,
            phase: Phase::Idle,
        })
    }

    pub(crate) const fn empty() -> ByteSampler {
        ByteSampler {
            th: Threshold { lo2: 0, hi2: 0 },
            period_q8: 256 * MIN_SAMPLES_PER_BIT,
            idx: 0,
            next: 0,
            start_q8: 0,
            shift: 0,
            data_bits: 8,
            parity: Parity::None,
            frame_bits: 10,
            level: None,
            phase: Phase::Idle,
        }
    }

    /// The read starts inside the record (decode::job: a live window read whose pre-roll does not
    /// reach the record's first sample): its first falling edges may be data bits of a frame cut by
    /// the read start (decode::uart test `window_start_in_burst_misframes`: up to 3 mis-framed
    /// bytes). No frame is given until a falling edge follows a high run of at least `frame_bits` -
    /// 1 bit times seen while idle (`idle_run_ok`): inside a frame the longest high run before a
    /// data bit's falling edge is `frame_bits` - 3 bits (after the start bit or a low data bit, up
    /// to the last data / parity bit), so that edge is a true start bit (2 bits of margin for the
    /// baud tolerance).
    pub(crate) fn wait_idle(&mut self) {
        self.phase = Phase::Unsynced;
    }

    /// The high run before the falling edge at `idx` is at least `frame_bits` - 1 bit times. It
    /// starts at `next`; a run cut by the read start counts only its seen part: never too long.
    fn idle_run_ok(&self) -> bool {
        (u64::from(self.idx.saturating_sub(self.next)) << 8)
            >= u64::from(self.period_q8) * (u64::from(self.frame_bits) - 1)
    }

    /// `bits` bit times in samples x 256.
    pub(crate) fn bits_q8(&self, bits: u64) -> u64 {
        u64::from(self.period_q8) * bits
    }

    /// Line level after the last sample fed (None before the first).
    pub(crate) fn level(&self) -> Option<bool> {
        self.level
    }

    /// A byte frame is being read (the line fell and its stop bit has not been sampled yet).
    pub(crate) fn in_frame(&self) -> bool {
        matches!(self.phase, Phase::Bit(_))
    }

    /// Samples fed so far (= the index of the next sample).
    pub(crate) fn samples(&self) -> u32 {
        self.idx
    }

    /// Sample index of bit `k`'s centre of the frame starting at start_q8.
    fn centre(&self, k: u8) -> u32 {
        let q = self.start_q8 + (u64::from(self.period_q8) * (2 * u64::from(k) + 1)) / 2;
        // first sample at or after the centre
        (q.div_ceil(256)).min(u64::from(u32::MAX)) as u32
    }

    /// One sample (`meas_stream::v2`); `armed` false = a falling edge starts no frame (the caller's
    /// list is full). Returns the frame finished at this sample.
    #[inline(always)]
    pub(crate) fn step(&mut self, v: i16, armed: bool) -> Option<RawFrame> {
        let prev = self.level;
        let level = self.th.level(v, prev);
        self.level = Some(level);
        if !level && !self.in_frame() {
            if prev == Some(true) && armed && (self.phase == Phase::Idle || self.idle_run_ok()) {
                self.start_q8 = (u64::from(self.idx) << 8).saturating_sub(128);
                self.phase = Phase::Bit(0);
                self.shift = 0;
                self.next = self.centre(0);
            } else {
                // low while idle: the next high run starts after this sample
                self.next = self.idx + 1;
            }
        }
        let done = match self.phase {
            Phase::Bit(k) if self.idx >= self.next => self.bit_sample(k, level),
            _ => None,
        };
        self.idx += 1;
        done
    }

    /// `step` for a line with breaks (LIN, DMX), with the level change at this sample. `since` is
    /// the first sample of the current run, which the caller keeps (0 before the first change). A
    /// break is told by its low run; its first bit times, read as a byte 0x00 without a stop bit,
    /// are no frame.
    pub(crate) fn step_breaks(
        &mut self,
        since: &mut u32,
        v: i16,
        armed: bool,
    ) -> (Option<Edge>, Option<RawFrame>) {
        let (at, before) = (self.idx, self.level);
        let frame = self.step(v, armed).filter(|f| f.stop || f.byte != 0);
        let edge = match (before, self.level) {
            (Some(before), Some(rising)) if before != rising => {
                Some(Edge { rising, at, from: core::mem::replace(since, at) })
            }
            _ => None,
        };
        (edge, frame)
    }

    /// A run of `samples` lasts at least `bits` bit times.
    pub(crate) fn lasts(&self, samples: u32, bits: u64) -> bool {
        u64::from(samples) << 8 >= self.bits_q8(bits)
    }

    /// A run of `samples` may last `bits` bit times: its true length is up to one sample more.
    pub(crate) fn may_last(&self, samples: u32, bits: u64) -> bool {
        self.lasts(samples + 1, bits)
    }

    /// The centre sample of bit `k` of the frame.
    fn bit_sample(&mut self, k: u8, level: bool) -> Option<RawFrame> {
        if k == 0 {
            if level {
                // start bit high at its centre: a glitch, wait for the next falling edge (the high
                // run counts from here)
                (self.phase, self.next) = (Phase::Idle, self.idx);
                return None;
            }
        } else if k + 1 < self.frame_bits {
            // data bits, then the parity bit, LSB first
            self.shift |= u16::from(level) << (k - 1);
        } else {
            // the stop bit's centre: a high run counts from here (from the next sample when it
            // reads low)
            (self.phase, self.next) = (Phase::Idle, self.idx.wrapping_add(u32::from(!level)));
            return Some(self.finish_frame(level));
        }
        self.phase = Phase::Bit(k + 1);
        self.next = self.centre(k + 1);
        None
    }

    /// The last sample of a frame whose first is `start` (it began half a sample before, `step`).
    pub(crate) fn frame_end(&self, start: u32) -> u32 {
        let start_q8 = (u64::from(start) << 8).saturating_sub(128);
        let end_q8 = start_q8 + self.bits_q8(u64::from(self.frame_bits));
        ((end_q8 / 256).saturating_sub(1)).min(u64::from(u32::MAX)) as u32
    }

    fn finish_frame(&self, stop: bool) -> RawFrame {
        let mask = (1u16 << self.data_bits) - 1;
        let parity_ok = match self.parity {
            Parity::None => true,
            p => {
                let ones = (self.shift & (mask | (1 << self.data_bits))).count_ones();
                (ones % 2 == 0) == (p == Parity::Even)
            }
        };
        let start = (self.start_q8.div_ceil(256)).min(u64::from(u32::MAX)) as u32;
        RawFrame {
            start,
            end: self.frame_end(start),
            byte: (self.shift & mask) as u8,
            parity_ok,
            stop,
        }
    }
}
