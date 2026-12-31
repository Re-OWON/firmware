//! The walk of a plan: the steps of each take-list entry and the cursor that stands in one of them.

use super::lanes::{Read, ReadFor};
use super::{
    CHUNK_POPS, ComputeStep, DISPLAY_CHUNK_POPS, FFT_COMPUTE_STEPS, Lane, Plan, Purpose, Step,
    TIMING_CHUNK_POPS, part_window,
};

/// Pops per step of one take-list entry: TIMING_CHUNK_POPS for the Timing work (measure read 1, the
/// replay), else CHUNK_POPS. Divides CHUNK_POPS, so `first` of every step stays a multiple of
/// TIMING_CHUNK_POPS (u16 up to K64).
const fn chunk_pops(user: ReadFor, read: Read) -> u32 {
    // The decoders cost like Timing per sample (a feed per sample), so decode steps are
    // Timing-sized too
    let timing = matches!(
        (user.purpose(), read),
        (Purpose::Measure, Read::Second | Read::Replay) | (Purpose::Decode, _)
    );
    if timing { TIMING_CHUNK_POPS as u32 } else { CHUNK_POPS as u32 }
}

impl Plan {
    /// The pop geometry of the take-list entry the cursor `at` stands in.
    pub(super) fn read_shape(&self, user: ReadFor, read: Read, at: &Cursor) -> ReadShape {
        let Cursor { per_lane, lanes, .. } = *at;
        // A display read is one Pop (the display step draws the whole read in one call), except a
        // Math PASS / ZIP read: DISPLAY_CHUNK_POPS steps, the display step resumes it (the Math LPF
        // read of a ZIP window: its span + lead, up to u16::MAX). Two lanes share a step of the
        // other reads: half the points each, so a step costs the same time.
        let chunk = match user {
            ReadFor::Display
                if self.display_paired && self.cfg.display.interp_source().is_none() =>
            {
                u32::from(DISPLAY_CHUNK_POPS)
            }
            ReadFor::Display => per_lane.max(1),
            _ if read != Read::Replay && lanes.iter().all(Option::is_some) => {
                chunk_pops(user, read) / 2
            }
            _ => chunk_pops(user, read),
        };
        ReadShape { per_lane, chunk, chunks: per_lane.div_ceil(chunk), lanes }
    }

    /// Steps of one read: Take (CMD_TAKE / CMD_REWINDOW), WaitReady, Pops (all lanes together),
    /// [FFT compute steps unless the deferred read (`deferred_read`)], [Release: the last FIFO read
    /// only].
    pub(super) fn entry_steps(
        &self,
        user: ReadFor,
        read: Read,
        shape: &ReadShape,
        releases: bool,
    ) -> u32 {
        let Some(number) = read.number() else {
            return match read {
                // RAM only, lane by lane: no Take, WaitReady, Release
                Read::Replay => shape.chunks * shape.lane_count(),
                Read::LateCompute => u32::from(FFT_COMPUTE_STEPS), // arena only
                // the Pop of no points; First and Second have a number
                Read::NothingWritten | Read::First | Read::Second => 1,
            };
        };
        // FFT read 0 of an fft_codes_lane plan: its compute steps are the LateCompute entry
        let late = read == Read::First && self.fft_codes_lane().is_some();
        let compute = if user == ReadFor::Fft && self.deferred_read() != Some(number) && !late {
            u32::from(FFT_COMPUTE_STEPS)
        } else {
            0
        };
        2 + shape.chunks + compute + u32::from(releases)
    }

    /// The step at the cursor. The first FIFO read (the display) takes the record, the others
    /// re-window it, the last releases it; the one replay entry is never first and may stand before
    /// a FIFO read (measure read 1 of the other lane, the FFT reads) or after the last one (then
    /// before the late compute). A decode without a written sample stands where its read would,
    /// behind the display.
    pub(super) fn step(&self) -> Step {
        let Cursor { entry, at, steps, releases, .. } = self.cursor;
        let Some(&(user, read)) = self.take_list().get(usize::from(entry)) else {
            return Step::Done;
        };
        let shape = self.read_shape(user, read, &self.cursor);
        let purpose = user.purpose();
        let at = u32::from(at);
        let Some(read) = read.number() else {
            return match read {
                Read::Replay => {
                    // a RAM lane or the fft_codes_lane (depth 8192): per_lane <= MEASURE_MAX_POPS
                    let (lane, first, count) = shape.replay_chunk(at);
                    Step::Replay { lane, first: first as u16, count }
                }
                Read::LateCompute => Step::Compute { read: 0, step: ComputeStep::at(at) },
                // First and Second have a number
                Read::NothingWritten | Read::First | Read::Second => {
                    Step::Pop { purpose, lanes: shape.lanes, first: 0, count: 0, read: 0 }
                }
            };
        };
        match at {
            0 => self.take_step(purpose, read, entry != 0),
            1 => Step::WaitReady,
            _ if at - 2 < shape.chunks => {
                let (first, count) = shape.chunk_at(at - 2);
                Step::Pop { purpose, lanes: shape.lanes, first, count, read }
            }
            _ if releases && at + 1 == u32::from(steps) => Step::Release,
            _ => Step::Compute { read, step: ComputeStep::at(at - 2 - shape.chunks) },
        }
    }

    /// The points the FFT read of the Math stream `math` starts before `fft_start`: they settle its
    /// low-pass and are no part of the FFT. Only written samples: 0 for an FFT as long as the
    /// record.
    pub fn fft_lead(&self, math: &crate::chan_math::Math) -> u16 {
        if self.fft().is_none_or(|f| f.lane() != Lane::Math) {
            return 0;
        }
        math.settle_points().min(self.fft_start() - self.valid_start()) as u16
    }

    /// The take of a FIFO read; its window is as long as the read's pops per lane.
    pub(super) fn take_step(&self, purpose: Purpose, read: u8, rewindow: bool) -> Step {
        let part = |start| part_window(start, self.pops_per_lane(purpose));
        let window = match purpose {
            Purpose::Display => self.display_take(),
            Purpose::Measure => part(self.valid_start()),
            Purpose::Fft => part(self.fft_start()),
            Purpose::Decode => part(self.decode_part().map_or(0, |(start, _)| start)),
        };
        Step::Take { purpose, window, read, rewindow }
    }
}

/// Where a run stands: an entry of the take list and a step of it. What the steps of the entry need
/// from the whole plan is worked out once, when the cursor enters it (`Plan::enter`). 12 B: the
/// firmware's AcqState has a size limit.
#[derive(Clone, Copy, Debug)]
pub(super) struct Cursor {
    /// Points of each of `lanes` that the entry reads.
    pub(super) per_lane: u32,
    /// The step of the entry, below `steps`; behind the last entry both are 0.
    pub(super) at: u16,
    pub(super) steps: u16,
    pub(super) lanes: [Option<Lane>; 2],
    /// Index into `Plan::list`; its `list_len` = behind the last entry.
    pub(super) entry: u8,
    /// The entry is the run's last FIFO read: its last step is the Release.
    pub(super) releases: bool,
}

impl Cursor {
    /// Behind the last entry: no step (`Step::Done`).
    pub(super) const END: Cursor =
        Cursor { per_lane: 0, at: 0, steps: 0, lanes: [None; 2], entry: 0, releases: false };
}

/// The pop geometry of one take-list entry: `per_lane` points of each of `lanes` in `chunks` chunks
/// of `chunk` points.
pub(super) struct ReadShape {
    per_lane: u32,
    chunk: u32,
    chunks: u32,
    lanes: [Option<Lane>; 2],
}

impl ReadShape {
    fn lane_count(&self) -> u32 {
        self.lanes.iter().flatten().count() as u32
    }

    /// The `i`-th chunk of a FIFO read, the same for all lanes: (first point, point count).
    fn chunk_at(&self, i: u32) -> (u32, u16) {
        let first = i * self.chunk;
        (first, self.chunk.min(self.per_lane - first) as u16)
    }

    /// The `i`-th chunk of a replay, which goes lane by lane: (lane, first point, point count).
    fn replay_chunk(&self, i: u32) -> (Lane, u32, u16) {
        let lane = self
            .lanes
            .iter()
            .flatten()
            .nth((i / self.chunks) as usize)
            .copied()
            .unwrap_or(Lane::Ch1);
        let (first, count) = self.chunk_at(i % self.chunks);
        (lane, first, count)
    }
}
