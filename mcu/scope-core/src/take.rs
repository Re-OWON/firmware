//! Take plan of the take-run: the MCU's own read of a finished record (the held one after STOP /
//! Single, else the newest finished one) through the FPGA read-out take, in steps small enough for
//! one main-loop pass each (p99 <= 10 ms, max <= 30 ms), so keys, USB and the watchdog are served.
//! One run = ONE CMD_TAKE that claims the record, every later read re-windows it (CMD_REWINDOW: the
//! window rows as now written, no new take), ONE release at the end. A second CMD_TAKE per run
//! never gets READY when no second record follows: a run-mode take answers only a record finished
//! after the one it marked read. The reads in their order are listed at `Plan`.
//! Steps 2-4 change the read-out window registers (interface v3: no FPGA trace render shares them).

use crate::acq::Acq;

use crate::window::{Mode, Samples, Window};

/// FFT arena: 16 KB = 4096 complex points of i16 (re, im).
pub const ARENA_BYTES: usize = 16384;

pub const ARENA_POINTS: usize = ARENA_BYTES / 4;

/// Pops per Pop step (DMA ~0.14 us per pop = ~0.3 ms, + the consumer).
pub const CHUNK_POPS: u16 = 2048;

/// Pops per Timing step (measure read 1 pops and Step::Replay): Timing::add costs about 1 us per
/// sample, up to about 2.4 us on edge-rich records, so 512 bounds a Timing step to about 1.2 ms and
/// several of them fit in one pass (`app::take_loop::PASS_BUDGET_US`); a step of 2048 started near
/// the end of the pass budget would make a pass of 5 to 10 ms.
pub const TIMING_CHUNK_POPS: u16 = 512;

/// Record indices per step of a paired display read (`set_display_read`: the Math trace on, one
/// step reads both lanes and draws CH1 + Math [+ CH2]) of a PASS / ZIP window (the Math LPF read of
/// a ZIP window is its whole span + lead, up to tens of thousands of indices at about 3.3 us each),
/// so the read pops in steps of this many indices (about 1.7 ms, chained within the pass budget
/// like the Timing steps) and the display step resumes the filter and the column binning (fpgamap
/// spans::display_math_at, take-run Run::disp). Even (a PEAK record's ZIP pairs stay whole in one
/// step). An INTERP window's paired read (lead + source <= 256 + trig_align::SRC_MAX) and the
/// unpaired reads (<= take_window) stay one Pop per lane.
pub const DISPLAY_CHUNK_POPS: u16 = TIMING_CHUNK_POPS;
const _: () = assert!(DISPLAY_CHUNK_POPS % 2 == 0);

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

const _: () = assert!(
    TIMING_CHUNK_POPS > 0
        && TIMING_CHUNK_POPS % 4 == 0
        && CHUNK_POPS.is_multiple_of(TIMING_CHUNK_POPS)
);

/// One-read measure limit: a record of at most 8192 samples per lane (one 8 KB arena half) keeps
/// its read-0 codes in RAM (Step::Replay); a longer record reads twice (the limit is the replay's
/// only, measure itself reads the whole record; 8192 = one arena half).
pub const MEASURE_MAX_POPS: u16 = 8192;

// Levels takes the read-0 pops of one lane (the whole record up to MAX_N, also when fed from the
// FFT pops): exact sums need n <= LevelHistogram::MAX_N (measure_pops caps K64's 65536 at 65535);
// Timing fit sums (meas_stream.rs Fit::push_run S2, sxx) are exact i64 up to ~1.66e6 band samples.
const _: () = {
    let mut i = 0;
    while i < crate::acq::Depth::ALL.len() {
        let n = crate::acq::Depth::ALL[i].samples();
        assert!(measure_pops_of(n) <= crate::meas_stream::LevelHistogram::MAX_N && n <= 1 << 20);
        i += 1;
    }
};

/// Measure pops per lane and read of a `depth`-sample record: the whole record, at most
/// LevelHistogram::MAX_N = 65535 (a K64 record measures its first 65535 of 65536 samples; the
/// histogram bins stay u16).
pub const fn measure_pops_of(depth: u32) -> u32 {
    if depth > crate::meas_stream::LevelHistogram::MAX_N {
        crate::meas_stream::LevelHistogram::MAX_N
    } else {
        depth
    }
}

mod lanes;
mod pacer;
mod steps;

pub use lanes::{
    ComputeStep, Config, DecodeTake, FFT_COMPUTE_STEPS, FftSize, FftSource, FftTake,
    LIVE_DECODE_MAX, Lane, MEAS_RENEW_MS, fft_take_of, fft_take_size, renew_slot,
};
use lanes::{Read, ReadFor};
pub use pacer::{DeferMode, FftPacer};
pub use steps::{Error, Owner, Purpose, Step, arena_owner, part_window, record_window};

/// The reads of one run, in this order:
///  1. display: the display window (every read writes its own window first; the FPGA copies it at
///     CMD_TAKE and at CMD_REWINDOW), the shown lanes in one pass, `win_len` pops each -> spans;
///  2. decode (`Config::decode`): the shown window's samples of the decode lane(s) (`DecodeTake`;
///     RUN: at most LIVE_DECODE_MAX = 8192 samples, pre-roll included; held: the whole window), one
///     `Step::Take{rewindow:true}` right after the display read, popped in TIMING_CHUNK_POPS steps
///     (tag DECODE_TAG) into the decode job through the take-run's `DecodeSink` (one lane, or the
///     pairs A[k], B[k] for I2C / SPI). Only when decode is on and its lane is on; the fw sends it
///     at most every decode::job::LIVE_PERIOD_MS in RUN and never in a run that carries the FFT
///     take. A window without a written sample is not read: one Pop of 0 points ends the decode
///     (`Read::NothingWritten`);
///  3. measure (streaming, no sample copy): the whole record in PASS (start 0, length = depth; deep
///     records too), lane A then lane B of the channels on; two reads of the held record
///     (meas_stream::Levels read 0 -> thresholds, read 1 timing; read 1 = Step::Replay of the
///     read-0 codes when the arena holds them: `Plan::keeps_codes`, or the 8K FFT input codes of
///     `Plan::fft_codes_lane`); with a Math source the Math stream first, then, when a channel's
///     result is MEAS_RENEW_MS old, the channels the same way; a run with an FFT take (16K and 8K)
///     measures at most one lane, and only one whose published result is MEAS_RENEW_MS old
///     (`Config::meas_age`);
///  4. FFT: N consecutive samples of the source lane from the record start (the FFT row's record
///     has depth N): 8K = one read straight into the 16 KB arena (DMA: x[2k] / x[2k+1] land as re /
///     im of complex point k); 16K = two reads of the held record: read 0 folds the windowed halves
///     into the arena (`fft_mcu::fold2_add`) and runs the 8K real path (the even bins), read 1
///     accumulates the radix-4 decimation-in-frequency first stage of the bins 4k + 1
///     (`fft_mcu::dif4_add`, windowed; 4k + 3 by conjugate symmetry), then its 4096-point FFT;
///  5. release (once, after the last FIFO read).
///
/// Capacity of a take list. The kinds of entry are the first read of display, decode, measure and
/// FFT, the second read of measure and FFT, the replay of the FFT input codes and the late compute,
/// but they never occur together (a 16K take has no replay or late compute): a run that measures
/// Math and the channels has no FFT take, only display, decode and two entries for each of the two
/// measures. No plan has more than 7 (test `take_list_fits_with_decode`).
const TAKES_MAX: usize = 8;

/// Step sequence of one take run; `current` is the step to run in this pass, `done` advances after
/// it ran.
#[derive(Clone, Copy, Debug)]
pub struct Plan {
    cfg: Config,
    /// The step `current` answers.
    cursor: Cursor,
    claimed: bool,
    aborted: bool,
    /// The written samples [lo, hi) of a partly written record, from the first READY: a roll
    /// record's last `Acq::roll_filled` or a cut deep record's written part (`set_partial`); None =
    /// a complete record (or the registers not read yet). lo <= hi <= depth.
    valid: Option<Samples>,
    /// The take list (`takes`) of `cfg` and `valid`, its only inputs: built in `new` and rebuilt by
    /// `set_valid` (the one writer of `valid`; `cfg` is fixed from `new`), so it is never stale.
    /// The first `list_len` entries are used; `cursor` stands in one of them or behind the last.
    list: [(ReadFor, Read); TAKES_MAX],
    list_len: u8,
    /// The PASS window the display take reads when it is not the display window's own
    /// (`set_display_read`), as (samples it starts before `take_window(display)`, its length; 0 =
    /// none): 4 B (fw AcqState size guard).
    display_read: (u16, u16),
    /// `set_display_read` ran (the Math trace on): the display read goes in DISPLAY_CHUNK_POPS
    /// steps unless INTERP.
    display_paired: bool,
}

/// What a run does with one measure slot of the published results.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MeasureSlot {
    /// No lane is measured there.
    Off,
    /// Another run measures the lane; the published result stays.
    Kept,
    /// This run measures the lane and renews the result.
    Measured(Lane),
}

impl Plan {
    pub fn new(cfg: Config) -> Result<Plan, Error> {
        if let Some(f) = cfg.fft {
            if f.size.samples_of(cfg.depth).is_none() {
                return Err(Error::DepthBelowFft);
            }
            if !f.lane().on(cfg.ch_on) {
                return Err(Error::FftSourceOff);
            }
        }
        let mut p = Plan {
            cfg,
            cursor: Cursor::END,
            claimed: false,
            aborted: false,
            valid: None,
            list: [(ReadFor::Display, Read::First); TAKES_MAX],
            list_len: 0,
            display_read: (0, 0),
            display_paired: false,
        };
        p.cache_takes();
        Ok(p)
    }

    /// Builds the cached take list (`list`) from `cfg` and `valid` (`new`, `set_valid`) and works
    /// the cursor's entry out again: the run is in entry 0 at most, the display, which every list
    /// has.
    fn cache_takes(&mut self) {
        let (list, n) = self.takes();
        self.list = list;
        self.list_len = n as u8;
        let at = self.cursor.at;
        self.enter(0);
        self.cursor.at = at;
    }

    /// The cached take list (`list`).
    fn take_list(&self) -> &[(ReadFor, Read)] {
        &self.list[..self.list_len as usize]
    }

    /// Puts the cursor on the first step of entry `entry` of the list (behind the last: the end).
    fn enter(&mut self, entry: u8) {
        let mut cursor = Cursor { entry, ..Cursor::END };
        if let Some((&(user, read), later)) =
            self.take_list().get(usize::from(entry)..).and_then(<[_]>::split_first)
        {
            cursor.per_lane = self.pops_per_lane(user.purpose());
            cursor.lanes = self.lanes(user, read);
            // the last FIFO read releases the record; a replay or a late compute may follow
            cursor.releases = read.fifo() && !later.iter().any(|(_, read)| read.fifo());
            let shape = self.read_shape(user, read, &cursor);
            cursor.steps = self.entry_steps(user, read, &shape, cursor.releases) as u16;
        }
        self.cursor = cursor;
    }

    /// The first step of the run: its CMD_TAKE with the display window (`Step::Done` without a
    /// channel).
    pub fn first_take(&self) -> Step {
        if self.list_len == 0 { Step::Done } else { self.take_step(Purpose::Display, 0, false) }
    }

    pub fn current(&self) -> Step {
        if self.aborted {
            return if self.claimed { Step::Release } else { Step::Done };
        }
        self.step()
    }

    pub fn done(&mut self) {
        match self.current() {
            Step::Done => return,
            Step::Take { .. } => self.claimed = true,
            Step::Release => self.claimed = false,
            _ => {}
        }
        if !self.aborted {
            self.cursor.at += 1;
            if self.cursor.at == self.cursor.steps {
                self.enter(self.cursor.entry + 1);
            }
        }
    }

    /// Preemption (another readout user, a setting change, a READY deadline): the remaining steps
    /// become Release (if claimed), Done.
    pub fn abort(&mut self) {
        self.aborted = true;
    }

    /// A READY deadline on the current step means "no record yet" (outcome waiting, not a failure):
    /// the step is the WaitReady of the run's CMD_TAKE (not of a re-window: a claimed record is
    /// READY at once, so a deadline there is a failure) and the sweep is Normal (a run-mode take
    /// answers only a record finished after the previous release, and Normal makes one only on a
    /// trigger event). Auto (auto-trigger records) and Single keep the failure. That WaitReady is
    /// step 1: the run's first FIFO read (never a replay) starts with the CMD_TAKE (step 0,
    /// rewindow false), every later read re-windows (the test
    /// `normal_wait_without_trigger_is_waiting` in `mcu/fpgamap/src/tests/run_passes.rs` walks the
    /// plans). A position test, not a `current` call: this sits in TakeRunner::poll, which runs in
    /// fast flash (rule R6 of CODING.md).
    pub fn ready_timeout_waits(&self, sweep: crate::acq::Sweep) -> bool {
        sweep == crate::acq::Sweep::Normal
            && !self.aborted
            && self.cursor.entry == 0
            && self.cursor.at == 1
    }

    /// The written part of a partly written record, called once with the display take's READY (step
    /// 1: the plan's later steps are then built from the valid part), later calls and calls past
    /// the first take are ignored: a roll record is valid only in its last `Acq::roll_filled`
    /// samples (the ones before are stale data of an earlier fill; `take_len` = `regs::TAKE_LEN`,
    /// valid from take ready), a cut deep record in its written samples; measure and FFT read only
    /// those. A complete record stays whole.
    pub fn set_partial(&mut self, acq: &Acq, part: crate::setup::Partial) {
        let samples = part.samples(acq);
        let cut = matches!(part, crate::setup::Partial::Cut { .. });
        if !matches!(part, crate::setup::Partial::Whole)
            && (!cut || samples != Samples::whole(acq.depth.samples()))
        {
            self.set_valid(samples);
        }
    }

    /// The display take reads `read` (`chan_math::display_read`: the Math LPF's read of the display
    /// window). Before the first step only; a later call changes nothing. A read that is no PASS
    /// window from at most 65535 samples before the display's take on is not one of the filter's:
    /// the take stays the display window's own.
    pub fn set_display_read(&mut self, read: Window) {
        if (self.cursor.entry, self.cursor.at) != (0, 0) {
            return;
        }
        let lead = crate::window::take_window(&self.cfg.display).first() - read.first();
        self.display_read = match u16::try_from(lead) {
            Ok(lead) if read != self.cfg.display && read.mode == Mode::Pass => (lead, read.win_len),
            _ => (0, 0),
        };
        self.display_paired = true;
        self.cache_takes();
    }

    /// The window the display take writes: `set_display_read`, else `take_window` of the display
    /// window.
    fn display_take(&self) -> Window {
        let w = crate::window::take_window(&self.cfg.display);
        match self.display_read {
            (_, 0) => w,
            (lead, len) => Window::new(Mode::Pass, w.first() - i32::from(lead), len),
        }
    }

    /// The first call before the display take's READY ends sets the valid part (later calls are
    /// ignored).
    fn set_valid(&mut self, samples: Samples) {
        if self.valid.is_none() && self.cursor.entry == 0 && self.cursor.at <= 1 {
            self.valid = Some(samples);
            self.cache_takes();
        }
    }

    /// Valid samples of the record (all of them unless a roll record is partly written or a deep
    /// record cut).
    fn valid(&self) -> u32 {
        self.valid.map_or(self.cfg.depth, |s| s.hi - s.lo)
    }

    /// First valid sample of the record (0 = the whole record).
    fn valid_start(&self) -> u32 {
        self.valid.map_or(0, |s| s.lo)
    }

    /// A complete SINGLE record as large as its ring: only its last sample is missing, because the
    /// trigger is one of the two samples of its element and nobody knows which
    /// (`TakenRecord::samples`).
    fn one_short(&self) -> bool {
        self.valid == Some(Samples::whole(self.cfg.depth - 1))
    }

    /// The decode read's (start, len) in record samples: the window `first.. first + len` clipped
    /// to the valid part (roll / cut record) and, `live`, to LIVE_DECODE_MAX samples; None = no
    /// decode read (not configured, its lane off, or no valid sample in the window).
    fn decode_part(&self) -> Option<(u32, u32)> {
        let d = self.cfg.decode.filter(|_| self.decode_lane().is_some())?;
        let (lo, hi) = (self.valid_start(), self.valid_start() + self.valid());
        let start = d.first.max(lo);
        let mut end = d.first.saturating_add(d.len).min(hi);
        if d.live {
            end = end.min(start.saturating_add(LIVE_DECODE_MAX));
        }
        if end > start { Some((start, end - start)) } else { None }
    }

    /// The lane of the configured decode read, if it is on.
    fn decode_lane(&self) -> Option<Lane> {
        self.cfg.decode.map(|d| d.lane).filter(|lane| lane.on(self.cfg.ch_on))
    }

    /// The run's configured decode read (take::Config::decode; the job checks it is its key's).
    pub fn decode_take(&self) -> Option<DecodeTake> {
        self.cfg.decode
    }

    /// The run carries a decode read.
    pub fn decodes(&self) -> bool {
        self.decode_part().is_some()
    }

    /// Samples of the window before the decode read's first (the valid part starts later): the
    /// decode job shifts its entries by this to keep window sample indices. Final once the display
    /// take's READY ran.
    pub fn decode_skip(&self) -> u32 {
        match (self.cfg.decode, self.decode_part()) {
            (Some(d), Some((start, _))) => start - d.first,
            _ => 0,
        }
    }

    /// Samples per lane of the decode read (0 = none).
    pub fn decode_len(&self) -> u32 {
        self.decode_part().map_or(0, |(_, len)| len)
    }

    /// Measure takes something: on, and the record holds a valid sample.
    fn measuring(&self) -> bool {
        self.cfg.measure && self.valid() > 0
    }

    /// The FFT take of this run: the configured one when the valid part holds the samples it reads
    /// (`FftTake::samples`). If only the last sample of the record is missing (`one_short`), the
    /// FFT still takes all: in half of the records the last point is then the sample before the
    /// first one. Hann and FlatTop weigh that point with about 0; with Rect the circular FFT of N
    /// has N samples in a row, a record padded to N one point out of place.
    fn fft(&self) -> Option<FftTake> {
        self.cfg.fft.filter(|&f| self.one_short() || self.valid() >= f.samples(self.cfg.depth))
    }

    /// The N of the configured FFT take when it is dropped: a roll / cut deep record with fewer
    /// valid samples than the take reads (no FFT result this run).
    pub fn fft_skipped_n(&self) -> Option<u16> {
        self.cfg.fft.filter(|_| self.fft().is_none()).map(|f| f.size.n())
    }

    /// First sample of the FFT window: the newest valid samples of a partly written record, as many
    /// as the take reads (roll: the record end; cut deep record: the stop), the first ones of a
    /// complete record.
    fn fft_start(&self, f: FftTake) -> u32 {
        match self.valid {
            Some(s) if !self.one_short() => s.hi - f.samples(self.cfg.depth),
            _ => 0,
        }
    }

    /// Shared FFT pops: the lane whose levels (measure read 0) are fed from its FFT read 0 pops
    /// instead of an own measure read: measure and FFT on, the FFT source channel on. Same samples
    /// by construction: both reads use record_window (PASS, start 0) on the one record of the run
    /// (one take, re-windows; in run and hold alike), and the FFT pops N >= depth of them (a deep
    /// record longer than N measures with its own reads), so the first `depth` FFT pops are the
    /// measure read 0 pops. That lane has no measure read 0; FFT read 0 runs before measure read 1
    /// (timing needs the levels).
    pub fn levels_lane(&self) -> Option<Lane> {
        let f = self.fft()?;
        let lane = f.lane();
        (self.measuring()
            && self.valid_start() == 0
            && self.measured(lane)
            && u32::from(f.size.n()) >= self.cfg.depth)
            .then_some(lane)
    }

    /// The measure source is the Math stream.
    pub fn measures_math(&self) -> bool {
        self.cfg.measure_math
    }

    /// What this run does with each measure slot (`Lane::slot`). The lanes of the measure source
    /// that are on have a result: the two channels, or the Math stream and, with `meas_age`, the
    /// channels too, for the readers of a channel's level. With `meas_age` a run that takes an FFT
    /// (not a skipped one) measures only the `renew_slot` lane (the measure compute of a run beside
    /// its FFT is 17 ms); any other run measures the channels beside a Math source, both from this
    /// one record, when one of them is MEAS_RENEW_MS old.
    fn measure_slots(&self) -> [MeasureSlot; 3] {
        let math = self.cfg.measure_math;
        let on = Lane::MEASURED.map(|l| {
            let of_source = (l == Lane::Math) == math;
            l.on(self.cfg.ch_on) && (of_source || math && self.cfg.meas_age.is_some())
        });
        let due = match self.cfg.meas_age {
            Some(age) if self.fft().is_some() => {
                let due = renew_slot(on, age);
                Lane::MEASURED.map(|l| due == Some(l.slot() as u8))
            }
            Some(age) if math => {
                let channels = (0..2).any(|s| on[s] && age[s] >= MEAS_RENEW_MS);
                [channels, channels, true]
            }
            _ => [true; 3],
        };
        Lane::MEASURED.map(|l| match (on[l.slot()], due[l.slot()]) {
            (false, _) => MeasureSlot::Off,
            (true, false) => MeasureSlot::Kept,
            (true, true) => MeasureSlot::Measured(l),
        })
    }

    /// The Math result as it is after this run goes with those of the channels: the run measured
    /// CH1, and with it all three; or it takes an FFT, whose runs measure one lane each, so that
    /// the newest results stand together.
    pub fn pairs_math(&self) -> bool {
        self.fft().is_some() || self.measured(Lane::Ch1)
    }

    /// `lane` is measured in this run (`measure_slots`).
    pub fn measured(&self, lane: Lane) -> bool {
        self.measure_slots().contains(&MeasureSlot::Measured(lane))
    }

    /// The run renews the published measure result of slot `slot` (`Lane::slot`): it measures that
    /// slot's lane.
    pub fn measure_renews(&self, slot: u8) -> bool {
        self.measuring()
            && matches!(self.measure_slots().get(slot as usize), Some(MeasureSlot::Measured(_)))
    }

    /// The published result of slot `slot` stays, its lane is measured in another run.
    pub fn measure_kept(&self, slot: u8) -> bool {
        self.measuring() && self.measure_slots().get(slot as usize) == Some(&MeasureSlot::Kept)
    }

    /// Measure pops per lane and read: the whole valid part of the record, K64 65535
    /// (`measure_pops_of`).
    pub fn measure_pops(&self) -> u32 {
        measure_pops_of(self.valid())
    }

    /// One-read measure: the measure read-0 codes of `lane` (MEASURE_MAX_POPS bytes, the arena half
    /// `Lane::half`) stay in the arena and are replayed into Timing (Step::Replay) instead of a
    /// measure read 1. Only when the arena is free for them (codes_in_arena): with an FFT in the
    /// plan or `arena_busy` no lane keeps own codes (the levels lane may replay the FFT input codes
    /// instead, `fft_codes_lane`; every other measured lane reads twice).
    pub fn keeps_codes(&self, lane: Lane) -> bool {
        self.measuring()
            && self.valid() <= u32::from(MEASURE_MAX_POPS)
            && self.codes_in_arena()
            && self.measured(lane)
    }

    /// One-read measure: the arena may hold the kept codes (no FFT configured, the arena free at
    /// the start). Follows the configured FFT, not this run's `fft()`: a skipped FFT (cut / roll
    /// record) of a deferred carrier still leaves the arena to the pending FFT, so that plan reads
    /// twice.
    pub fn codes_in_arena(&self) -> bool {
        self.cfg.fft.is_none() && !self.cfg.arena_busy
    }

    /// The levels lane whose Timing (saves a second FIFO read of the record) replays the FFT input
    /// codes in the arena (Step::Replay after the FFT read-0 pops) instead of a measure read 1.
    /// Those codes are the measure read-0 samples: levels_lane (N >= depth, window start 0, so
    /// depth = N), and an 8K FFT stores code n as arena point n / 2, part n % 2
    /// (fft_mcu::Run::load, raw_store alike). Not for 16K (its arena holds the radix-4 first-stage
    /// sums, not codes) nor `arena_busy` (the arena is not this run's); a skipped FFT has no levels
    /// lane. The replay runs before compute step 0, which windows the codes in place.
    pub fn fft_codes_lane(&self) -> Option<Lane> {
        self.levels_lane()
            .filter(|_| self.fft().is_some_and(|f| f.size == FftSize::K8) && !self.cfg.arena_busy)
    }

    /// The Timing replay of `lane` reads the FFT input codes (`fft_codes_lane`), not kept read-0
    /// codes (`keeps_codes`).
    pub fn replays_fft_codes(&self, lane: Lane) -> bool {
        self.fft_codes_lane() == Some(lane)
    }

    fn lanes(&self, user: ReadFor, read: Read) -> [Option<Lane>; 2] {
        // Timing from RAM: the kept read-0 codes or the levels lane's FFT input codes
        let replayed = |l: Lane| self.keeps_codes(l) || self.replays_fft_codes(l);
        let measured = |l: Lane| {
            let reads = match read {
                Read::First => self.levels_lane() != Some(l),
                Read::Second => !replayed(l),
                Read::Replay => replayed(l),
                Read::LateCompute | Read::NothingWritten => false,
            };
            (reads && self.measured(l)).then_some(l)
        };
        match user {
            ReadFor::Fft => [self.fft().map(|f| f.lane()), None],
            ReadFor::MeasureMath => [measured(Lane::Math), None],
            ReadFor::MeasureChannels => [Lane::Ch1, Lane::Ch2].map(measured),
            ReadFor::Display => [Lane::Ch1, Lane::Ch2].map(|l| l.on(self.cfg.ch_on).then_some(l)),
            ReadFor::Decode => [self.decode_lane(), None],
        }
    }

    fn has_lanes(&self, user: ReadFor, read: Read) -> bool {
        self.lanes(user, read).iter().any(Option::is_some)
    }

    fn pops_per_lane(&self, purpose: Purpose) -> u32 {
        match purpose {
            // as `window::take_pops`: the points of the window the take writes
            Purpose::Display => u32::from(self.display_take().win_len),
            Purpose::Measure => self.measure_pops(),
            Purpose::Fft => self.fft().map_or(0, |f| f.samples(self.cfg.depth)),
            Purpose::Decode => self.decode_part().map_or(0, |(_, len)| len),
        }
    }

    /// The take list and its length. The measure of Math is over before the first read of the
    /// channels: the two use the same working state and arena half (`Lane::half`).
    fn takes(&self) -> ([(ReadFor, Read); TAKES_MAX], usize) {
        let mut t = [(ReadFor::Display, Read::First); TAKES_MAX];
        let mut n = 0;
        let mut push = |user, read| {
            t[n] = (user, read);
            n += 1;
        };
        if self.cfg.ch_on.iter().any(|&on| on) {
            push(ReadFor::Display, Read::First);
            // The decode read right after the display read (independent of Measure / FFT / Math)
            if self.decode_lane().is_some() {
                let written = self.decode_part().is_some();
                push(ReadFor::Decode, if written { Read::First } else { Read::NothingWritten });
            }
        }
        let shared = self.levels_lane().map(ReadFor::measure);
        for measure in [ReadFor::MeasureMath, ReadFor::MeasureChannels] {
            if !self.measuring() {
                break;
            }
            if self.has_lanes(measure, Read::First) {
                push(measure, Read::First);
            }
            // shared FFT pops: FFT read 0 carries the levels of levels_lane(), so it runs before
            // measure read 1
            if shared == Some(measure) {
                push(ReadFor::Fft, Read::First);
            }
            // one-read measure: the replay of the lanes with codes in the arena right behind the
            // FFT read-0 pops (the levels of fft_codes_lane are finished, its codes complete), then
            // read 1 from the FIFO for the other lanes. The replay first (early compute start): the
            // FFT input codes are free from its end, so a deferred carrier's compute may start in
            // the READY wait of that measure read 1 (fpgamap take-run: FFT_NEXT is Loaded at the
            // replay's last step). Lanes that keep their codes (no FFT) have no FIFO read 1 at all.
            if self.has_lanes(measure, Read::Replay) {
                push(measure, Read::Replay);
            }
            if self.has_lanes(measure, Read::Second) {
                push(measure, Read::Second);
            }
        }
        if let Some(f) = self.fft() {
            if shared.is_none() {
                push(ReadFor::Fft, Read::First);
            }
            if f.size.reads() > 1 {
                push(ReadFor::Fft, Read::Second);
            }
        }
        // FFT read 0's compute after the replay of its input codes (a deferred compute runs after
        // the plan anyway)
        if self.fft_codes_lane().is_some() && !self.cfg.defer_compute {
            push(ReadFor::Fft, Read::LateCompute);
        }
        (t, n)
    }

    /// The FFT read whose compute steps run after the plan (defer_compute): the last read
    /// (`FftSize::reads` - 1; 16K read 1, its read 0 computes in the plan). None = no deferred
    /// compute (or no FFT this run).
    pub fn deferred_read(&self) -> Option<u8> {
        self.fft().filter(|_| self.cfg.defer_compute).map(|f| f.size.reads() - 1)
    }

    /// The pop geometry of the take-list entry the cursor `at` stands in.
    fn read_shape(&self, user: ReadFor, read: Read, at: &Cursor) -> ReadShape {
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
    fn entry_steps(&self, user: ReadFor, read: Read, shape: &ReadShape, releases: bool) -> u32 {
        let number = match read {
            Read::First => 0,
            Read::Second => 1,
            // RAM only, lane by lane: no Take, WaitReady, Release
            Read::Replay => return shape.chunks * shape.lane_count(),
            Read::LateCompute => return u32::from(FFT_COMPUTE_STEPS), // arena only
            Read::NothingWritten => return 1,                         // the Pop of no points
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
    fn step(&self) -> Step {
        let Cursor { entry, at, steps, releases, .. } = self.cursor;
        let Some(&(user, read)) = self.take_list().get(usize::from(entry)) else {
            return Step::Done;
        };
        let shape = self.read_shape(user, read, &self.cursor);
        let purpose = user.purpose();
        let at = u32::from(at);
        let read = match read {
            Read::First => 0,
            Read::Second => 1,
            Read::Replay => {
                // a RAM lane or the fft_codes_lane (depth 8192): per_lane <= MEASURE_MAX_POPS
                let (lane, first, count) = shape.replay_chunk(at);
                return Step::Replay { lane, first: first as u16, count };
            }
            Read::LateCompute => return Step::Compute { read: 0, step: ComputeStep::at(at) },
            Read::NothingWritten => {
                return Step::Pop { purpose, lanes: shape.lanes, first: 0, count: 0, read: 0 };
            }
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

    /// The take of a FIFO read; its window is as long as the read's pops per lane.
    fn take_step(&self, purpose: Purpose, read: u8, rewindow: bool) -> Step {
        let part = |start| part_window(start, self.pops_per_lane(purpose));
        let window = match purpose {
            Purpose::Display => self.display_take(),
            Purpose::Measure => part(self.valid_start()),
            Purpose::Fft => part(self.fft().map_or(0, |f| self.fft_start(f))),
            Purpose::Decode => part(self.decode_part().map_or(0, |(start, _)| start)),
        };
        Step::Take { purpose, window, read, rewindow }
    }
}

/// Where a run stands: an entry of the take list and a step of it. What the steps of the entry need
/// from the whole plan is worked out once, when the cursor enters it (`Plan::enter`). 12 B: the
/// firmware's AcqState has a size limit.
#[derive(Clone, Copy, Debug)]
struct Cursor {
    /// Points of each of `lanes` that the entry reads.
    per_lane: u32,
    /// The step of the entry, below `steps`; behind the last entry both are 0.
    at: u16,
    steps: u16,
    lanes: [Option<Lane>; 2],
    /// Index into `Plan::list`; its `list_len` = behind the last entry.
    entry: u8,
    /// The entry is the run's last FIFO read: its last step is the Release.
    releases: bool,
}

impl Cursor {
    /// Behind the last entry: no step (`Step::Done`).
    const END: Cursor =
        Cursor { per_lane: 0, at: 0, steps: 0, lanes: [None; 2], entry: 0, releases: false };
}

/// The pop geometry of one take-list entry: `per_lane` points of each of `lanes` in `chunks` chunks
/// of `chunk` points.
struct ReadShape {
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

#[cfg(test)]
#[path = "take_walk_tests.rs"]
mod walk_tests;

#[cfg(test)]
mod tests {
    use super::walk_tests::Walked;
    use super::*;
    use crate::timebase::Tb;
    use Lane::{Ch1, Ch2, DecodePairs};

    /// A cut record with `take_len` elements that ends `after` elements before the end of the
    /// record.
    fn cut_part(acq: &Acq, take_len: u16, after: u16) -> crate::setup::Partial {
        let dom = acq.derive().sample_dom() as i32;
        let hi = acq.depth.samples() as i32 - dom * i32::from(after);
        let samples = Samples::within(hi - dom * i32::from(take_len), hi, acq.depth.samples());
        crate::setup::Partial::Cut { samples, triggered: true }
    }
    use crate::acq::AcqMode;

    fn display(win_len: u16) -> Window {
        Window::new(Mode::Zip(8), 3500, win_len)
    }

    fn run(plan: &mut Plan) -> ([u32; 3], u32, u32) {
        // (points per purpose, all lanes; compute steps; takes)
        let (mut pops, mut compute, mut takes) = ([0u32; 3], 0, 0);
        for _ in 0..10_000 {
            match plan.current() {
                Step::Done => return (pops, compute, takes),
                Step::Pop { purpose: Purpose::Decode, .. } => {}
                Step::Pop { purpose, lanes, first, count, .. } => {
                    assert!(count <= CHUNK_POPS && count > 0 && first % 2 == 0);
                    pops[purpose as usize] +=
                        lanes.iter().flatten().count() as u32 * u32::from(count);
                }
                Step::Compute { .. } => compute += 1,
                Step::Take { .. } => takes += 1,
                _ => {}
            }
            plan.done();
        }
        panic!("no Done");
    }

    /// The channels whose codes stay in the arena.
    fn ram_lanes(p: &Plan) -> [bool; 2] {
        [Ch1, Ch2].map(|l| p.keeps_codes(l))
    }

    fn cfg(depth: u32, ch_on: [bool; 2], measure: bool, fft: Option<FftTake>) -> Config {
        Config {
            display: display(600),
            depth,
            ch_on,
            measure,
            measure_math: false,
            fft,
            defer_compute: false,
            arena_busy: false,
            decode: None,
            meas_age: None,
        }
    }

    /// The steps are short, so the loop stays responsive: every Timing step (measure read 1 pops,
    /// Step::Replay) is <= TIMING_CHUNK_POPS and the steps of a lane cover its record contiguously
    /// from 0; the other pops keep CHUNK_POPS steps (levels read 0 of a deep record).
    #[test]
    fn timing_steps_are_bounded_and_cover_the_record() {
        let k8 = Some(FftTake { size: FftSize::K8, source: FftSource::Ch2 });
        let k16 = Some(FftTake { size: FftSize::K16, source: FftSource::Ch1 });
        let cases = [
            (cfg(4000, [true, true], true, None), true),
            (cfg(8192, [true, true], true, k8), true),
            (cfg(32768, [true, true], true, None), false),
            (cfg(32768, [true, false], true, k16), false),
            (cfg(65536, [true, true], true, None), false),
        ];
        for (c, replay) in cases {
            let mut p = Plan::new(c).unwrap();
            let total = p.measure_pops();
            // next expected `first` of the Timing steps per lane, levels pops > TIMING_CHUNK_POPS
            // seen
            let (mut next, mut replays, mut wide_levels) = ([0u32; 3], 0, false);
            walk_plan(&mut p, |p, _| match p.current() {
                step @ (Step::Replay { .. }
                | Step::Pop { purpose: Purpose::Measure, read: 1, .. }) => {
                    let (lanes, first, count) = match step {
                        Step::Replay { lane, first, count } => {
                            ([Some(lane), None], u32::from(first), count)
                        }
                        Step::Pop { lanes, first, count, .. } => (lanes, first, count),
                        _ => unreachable!(),
                    };
                    let samples = lanes.iter().flatten().count() as u32 * u32::from(count);
                    assert!(
                        samples > 0 && samples <= u32::from(TIMING_CHUNK_POPS),
                        "{c:?}: {:?}",
                        p.current()
                    );
                    for lane in lanes.into_iter().flatten() {
                        assert_eq!(first, next[lane.half()], "{c:?}: {:?}", p.current());
                        next[lane.half()] += u32::from(count);
                    }
                    replays += u32::from(matches!(p.current(), Step::Replay { .. }));
                }
                Step::Pop { purpose: Purpose::Measure, count, read: 0, .. } => {
                    assert!(count <= CHUNK_POPS);
                    wide_levels |= count > TIMING_CHUNK_POPS;
                }
                _ => {}
            });
            for (ch, on) in c.ch_on.iter().enumerate() {
                assert_eq!(next[ch], if *on { total } else { 0 }, "{c:?} lane {ch}");
            }
            assert_eq!(replays > 0, replay, "{c:?}");
            // levels of the FFT-shared plans come from the FFT pops (no measure read 0)
            assert!(wide_levels || c.fft.is_some(), "{c:?}");
        }
    }

    /// A FIFO word holds a point of both channels, so a read with two lanes is one pass: every step
    /// names both lanes and the steps of a read follow each other without a gap. The points of a
    /// step together stay within the chunk of one lane.
    #[test]
    fn two_lanes_are_read_in_one_pass() {
        let mut p = Plan::new(cfg(32768, [true, true], true, None)).unwrap();
        // points read so far: display, levels (read 0), timing (read 1)
        let mut next = [0u32; 3];
        walk_plan(&mut p, |p, _| {
            if let Step::Pop { purpose, lanes, first, count, read } = p.current() {
                assert_eq!(lanes, [Some(Ch1), Some(Ch2)]);
                let (k, most) = match (purpose, read) {
                    (Purpose::Display, _) => (0, 600),
                    (_, 0) => (1, 1024),
                    _ => (2, 256),
                };
                assert_eq!(first, next[k]);
                assert!(count <= most, "{purpose:?} read {read}: {count}");
                next[k] += u32::from(count);
            }
        });
        assert_eq!(next, [600, 32768, 32768]);
    }

    /// MCU interpolation: an INTERP display takes its PASS source (start - 3 - SPARE, ceil(n / i) +
    /// 7 + 2 SPARE per lane: trig_align); the display window itself is never written.
    #[test]
    fn interp_display_takes_pass_source() {
        let win = Window::new(Mode::Interp(10), 2000 - 8 - 1, 300);
        let sp = crate::trig_align::SPARE;
        let src = Window::new(Mode::Pass, 2000 - 8 - 1 - 3 - i32::from(sp), 37 + 2 * sp);
        assert_eq!(win.interp_source(), Some((src, 10)));
        let mut p =
            Plan::new(Config { display: win, ..cfg(4000, [true, true], false, None) }).unwrap();
        let mut seen = Vec::new();
        walk_plan(&mut p, |p, _| {
            seen.push(p.current());
        });
        assert!(
            seen.contains(&Step::Take {
                purpose: Purpose::Display,
                window: src,
                read: 0,
                rewindow: false
            }),
            "{seen:?}"
        );
        assert!(
            seen.contains(&Step::Pop {
                purpose: Purpose::Display,
                lanes: [Some(Ch1), Some(Ch2)],
                first: 0,
                count: 37 + 2 * sp,
                read: 0
            }),
            "{seen:?}"
        );
        assert_eq!(*seen.last().unwrap(), Step::Release);
        // PASS / ZIP displays: no source window, the take brings the display window
        assert_eq!(display(600).interp_source(), None);
        let p = Plan::new(cfg(4000, [true, false], false, None)).unwrap();
        assert_eq!(
            p.current(),
            Step::Take {
                purpose: Purpose::Display,
                window: display(600),
                read: 0,
                rewindow: false
            }
        );
    }

    /// A read that starts after the display's take, or too far before it, or is no PASS window
    /// leaves the display's own take.
    #[test]
    fn a_display_read_of_another_window_is_not_taken() {
        let win = Window::new(Mode::Zip(10), 70_000, 600);
        let plan =
            || Plan::new(Config { display: win, ..cfg(4000, [true, true], false, None) }).unwrap();
        let own = plan().display_take();
        for read in [
            Window::new(Mode::Pass, 70_001, 3000),
            Window::new(Mode::Pass, 70_000 - 65_536, 3000),
            Window::new(Mode::Zip(10), 69_000, 700),
        ] {
            let mut p = plan();
            p.set_display_read(read);
            assert_eq!(p.display_take(), own, "{read:?}");
        }
    }

    /// `set_display_read` (the Math LPF's read of a ZIP display: PASS, its span + lead) is the
    /// display take's window and pop count.
    #[test]
    fn display_read_is_taken() {
        let win = Window::new(Mode::Zip(10), 475, 600);
        let read = Window::new(Mode::Pass, 475 - 256, 3000 + 256);
        let mut p =
            Plan::new(Config { display: win, ..cfg(4000, [true, true], false, None) }).unwrap();
        p.set_display_read(read);
        let mut seen = Vec::new();
        walk_plan(&mut p, |p, _| {
            seen.push(p.current());
        });
        assert!(
            seen.contains(&Step::Take {
                purpose: Purpose::Display,
                window: read,
                read: 0,
                rewindow: false
            }),
            "{seen:?}"
        );
        // A paired read = both lanes, in DISPLAY_CHUNK_POPS steps from index 0 on
        let mut next = 0;
        for s in &seen {
            if let Step::Pop { purpose: Purpose::Display, lanes, first, count, .. } = *s {
                assert!(
                    lanes == [Some(Ch1), Some(Ch2)]
                        && first == next
                        && count > 0
                        && count <= DISPLAY_CHUNK_POPS,
                    "{s:?}"
                );
                next += u32::from(count);
            }
        }
        assert_eq!(next, 3256);
        assert_eq!(*seen.last().unwrap(), Step::Release);
    }

    /// Pops per purpose = window x lanes, measure = depth (<= 8191) x lanes x 2 reads, FFT = N x
    /// reads; takes = 1 per read.
    #[test]
    fn pops_are_window_and_depth_times_lanes_and_reads() {
        // one-read measure: no FFT = read 0 only, timing replays the kept codes
        let mut p = Plan::new(cfg(8000, [true, true], true, None)).unwrap();
        assert_eq!(run(&mut p), ([1200, 16000, 0], 0, 2));
        let k8 = Some(FftTake { size: FftSize::K8, source: FftSource::Ch2 });
        let mut p = Plan::new(cfg(8192, [true, true], true, k8)).unwrap();
        // shared FFT pops: lane 1 (FFT source) = levels from the FFT pops, timing replayed from the
        // FFT input codes in the arena (no FIFO pops); lane 0 = both measure reads
        assert_eq!(run(&mut p), ([1200, 2 * 8192, 8192], u32::from(FFT_COMPUTE_STEPS), 4));
        let k16 = Some(FftTake { size: FftSize::K16, source: FftSource::Ch1 });
        let mut p = Plan::new(cfg(16384, [true, false], false, k16)).unwrap();
        assert_eq!(run(&mut p), ([600, 0, 2 * 16384], 2 * u32::from(FFT_COMPUTE_STEPS), 3));
        // deep-depth K32 dual = the whole record, two FIFO reads per lane, no replay (32768 >
        // MEASURE_MAX_POPS)
        let mut p = Plan::new(cfg(32768, [true, true], true, None)).unwrap();
        assert_eq!(ram_lanes(&p), [false; 2]);
        assert_eq!(run(&mut p), ([1200, 2 * 2 * 32768, 0], 0, 3));
        // K32 + FFT 16K: the FFT pops cover only the first 16384, so no shared levels lane
        let mut p = Plan::new(cfg(32768, [true, false], true, k16)).unwrap();
        assert_eq!(p.levels_lane(), None);
        assert_eq!(run(&mut p), ([600, 2 * 32768, 2 * 16384], 2 * u32::from(FFT_COMPUTE_STEPS), 5));
        assert_eq!(record_window(65536).win_len, 0xFFFF);
        // deep-depth K64 (one channel = one lane; a SINGLE word holds two samples of it) = 2 reads
        // x 65535 pops (LevelHistogram::MAX_N), CH2 too; with FFT 16K no shared levels lane
        for ch_on in [[true, false], [false, true]] {
            let mut p = Plan::new(cfg(65536, ch_on, true, None)).unwrap();
            assert_eq!((p.measure_pops(), ram_lanes(&p)), (65535, [false; 2]));
            assert_eq!(run(&mut p), ([600, 2 * 65535, 0], 0, 3), "{ch_on:?}");
            let mut lanes = Vec::new();
            let mut p = Plan::new(cfg(65536, ch_on, true, None)).unwrap();
            walk_plan(&mut p, |p, _| {
                if let Step::Pop { lanes: step, .. } = p.current() {
                    lanes.extend(step.into_iter().flatten());
                }
            });
            lanes.dedup();
            assert_eq!(lanes, [Lane::channel(ch_on[1])], "one lane only");
        }
        let mut p = Plan::new(cfg(65536, [true, false], true, k16)).unwrap();
        assert_eq!(p.levels_lane(), None);
        assert_eq!(run(&mut p), ([600, 2 * 65535, 2 * 16384], 2 * u32::from(FFT_COMPUTE_STEPS), 5));
    }

    /// A deferred 16K FFT take computes read 0 in the plan (8 Compute steps right behind its pops;
    /// read 1 reuses the arena) and defers read 1's: Release directly after read 1's last Pop, no
    /// Compute step after it; the pops and takes are those of the inline plan.
    #[test]
    fn a_deferred_16k_fft_computes_only_read_0_in_the_plan() {
        for (ch_on, measure, src) in [
            ([true, false], false, FftSource::Ch1),
            ([true, false], true, FftSource::Ch1),
            ([true, true], true, FftSource::Ch2),
            ([true, true], false, FftSource::Ch1),
        ] {
            for depth in [16384, 32768, 65536] {
                let k16 = Some(FftTake { size: FftSize::K16, source: src });
                let c = cfg(depth, ch_on, measure, k16);
                let inline = run(&mut Plan::new(c).unwrap());
                let mut p = Plan::new(Config { defer_compute: true, ..c }).unwrap();
                assert_eq!(p.deferred_read(), Some(1));
                assert_eq!(Plan::new(c).unwrap().deferred_read(), None);
                let mut steps = Vec::new();
                walk_plan(&mut p, |p, _| {
                    steps.push(p.current());
                });
                let computes: Vec<_> = steps
                    .iter()
                    .filter_map(|s| match s {
                        Step::Compute { read, step } => Some((*read, *step)),
                        _ => None,
                    })
                    .collect();
                assert_eq!(computes, ComputeStep::ALL.map(|k| (0, k)).to_vec(), "{c:?}");
                let pops = |r: u8| {
                    steps.iter().rposition(|s| matches!(s, Step::Pop { purpose: Purpose::Fft, read, .. } if *read == r)).unwrap()
                };
                let first_compute =
                    steps.iter().position(|s| matches!(s, Step::Compute { .. })).unwrap();
                assert_eq!(
                    first_compute,
                    pops(0) + 1,
                    "{c:?}: read 0 computes right behind its pops"
                );
                assert_eq!(
                    steps[pops(1) + 1],
                    Step::Release,
                    "{c:?}: Release right after read 1's last pop"
                );
                assert!(steps[pops(1) + 1..].iter().all(|s| matches!(s, Step::Release)), "{c:?}");
                let (pops_d, compute_d, takes_d) =
                    run(&mut Plan::new(Config { defer_compute: true, ..c }).unwrap());
                assert_eq!(
                    (pops_d, compute_d + u32::from(FFT_COMPUTE_STEPS), takes_d),
                    inline,
                    "{c:?}"
                );
            }
        }
    }

    /// Deferred FFT compute: a deferred 8K FFT take = the same pops and takes, no Compute step; the
    /// FFT pops are followed by the replay of their codes (the FFT source lane's Timing), that by
    /// the re-window of the other lane's measure read 1 (its READY wait = a compute step of this
    /// take, early compute start), the run's one Release right after the last FIFO pop; arena_busy
    /// (no FFT) = no RAM lane, every measured lane reads twice (16K:
    /// `a_deferred_16k_fft_computes_only_read_0_in_the_plan`).
    #[test]
    fn a_deferred_8k_fft_keeps_its_pops_and_has_no_compute_step() {
        let k8 = Some(FftTake { size: FftSize::K8, source: FftSource::Ch2 });
        let mut p =
            Plan::new(Config { defer_compute: true, ..cfg(8192, [true, true], true, k8) }).unwrap();
        let (mut fft_pops_then, mut replay_then, mut last_pop_then, mut prev) =
            (None, None, None, None);
        for _ in 0..10_000 {
            let s = p.current();
            if let (Some(Step::Pop { purpose: Purpose::Fft, .. }), false) =
                (prev, matches!(s, Step::Pop { purpose: Purpose::Fft, .. }))
            {
                fft_pops_then = Some(s);
            }
            if let (Some(Step::Replay { .. }), false) = (prev, matches!(s, Step::Replay { .. })) {
                replay_then = Some(s);
            }
            if let (Some(Step::Pop { .. }), false) = (prev, matches!(s, Step::Pop { .. })) {
                last_pop_then = Some(s);
            }
            assert!(!matches!(s, Step::Compute { .. }), "deferred: no compute step");
            if s == Step::Done {
                break;
            }
            prev = Some(s);
            p.done();
        }
        assert_eq!(
            fft_pops_then,
            Some(Step::Replay { lane: Ch2, first: 0, count: TIMING_CHUNK_POPS })
        );
        assert!(
            matches!(
                replay_then,
                Some(Step::Take { purpose: Purpose::Measure, read: 1, rewindow: true, .. })
            ),
            "{replay_then:?}"
        );
        assert_eq!(last_pop_then, Some(Step::Release));
        // lane 1 (FFT source) times from the FFT input codes: lane 0's two measure reads only
        let mut p =
            Plan::new(Config { defer_compute: true, ..cfg(8192, [true, true], true, k8) }).unwrap();
        assert_eq!(run(&mut p), ([1200, 2 * 8192, 8192], 0, 4));
        // arena busy, no FFT: nothing kept, both lanes = both measure reads (display + 2 measure
        // takes)
        let busy =
            Plan::new(Config { arena_busy: true, ..cfg(8000, [true, true], true, None) }).unwrap();
        assert_eq!((ram_lanes(&busy), busy.codes_in_arena()), ([false, false], false));
        let mut b = busy;
        assert_eq!(run(&mut b), ([1200, 4 * 8000, 0], 0, 3));
        let one =
            Plan::new(Config { arena_busy: true, ..cfg(8000, [false, true], true, None) }).unwrap();
        assert_eq!(ram_lanes(&one), [false, false]);
        let mut o = one;
        assert_eq!(run(&mut o), ([600, 2 * 8000, 0], 0, 3));
        let free = Plan::new(cfg(8000, [true, true], true, None)).unwrap();
        assert_eq!((ram_lanes(&free), free.codes_in_arena()), ([true, true], true));
    }

    /// Shared FFT pops + one-read measure (replays listed as (Measure, Replay, lanes)): (takes in
    /// order as (purpose, read, lanes), levels lane). The levels lane has no measure read 0 take
    /// (none at all when it is the only lane on), FFT read 0 runs before measure read 1; without
    /// measure or FFT the order is unchanged (FFT source off = refused by Plan::new).
    #[expect(
        clippy::type_complexity,
        reason = "the tuple / closure type is the shape of one table row or callback, read once at this place; an alias used once only adds an indirection"
    )]
    fn take_list(c: Config) -> (Vec<(Purpose, Read, Vec<Lane>)>, Option<Lane>) {
        let mut p = Plan::new(c).unwrap();
        let mut v: Vec<(Purpose, Read, Vec<Lane>)> = Vec::new();
        walk_plan(&mut p, |p, _| match p.current() {
            Step::Take { purpose, read, .. } => {
                v.push((purpose, [Read::First, Read::Second][read as usize], Vec::new()));
            }
            Step::Pop { lanes, first: 0, .. } => {
                v.last_mut().unwrap().2.extend(lanes.into_iter().flatten());
            }
            Step::Replay { lane, first: 0, .. } => {
                if v.last().is_none_or(|t| t.1 != Read::Replay) {
                    v.push((Purpose::Measure, Read::Replay, Vec::new()));
                }
                v.last_mut().unwrap().2.push(lane);
            }
            _ => {}
        });
        (v, p.levels_lane())
    }

    /// Walk of a roll plan over a simulated record (`record[i]` = the code of sample i): `take_len`
    /// is given at the first READY like the fw, the pops are read from the record at the window of
    /// their take. Returns (measure read-0 levels of lane 0, measure pops, FFT take windows, FFT
    /// pops).
    fn roll_walk(
        acq: &Acq,
        take_len: u16,
        record: &[u8],
        fft: Option<FftTake>,
    ) -> (Option<crate::meas_stream::SignalLevels>, u32, Vec<Window>, u32) {
        let c = Config {
            display: Window::new(Mode::Pass, 0, 600),
            depth: acq.depth.samples(),
            ch_on: [true, false],
            measure: true,
            fft,
            measure_math: false,
            defer_compute: false,
            arena_busy: false,
            decode: None,
            meas_age: None,
        };
        let mut plan = Plan::new(c).unwrap();
        let (mut win, mut levels, mut m_pops, mut f_wins, mut f_pops) =
            (None, crate::meas_stream::LevelHistogram::default(), 0, Vec::new(), 0);
        walk_plan(&mut plan, |plan, _| match plan.current() {
            Step::Take { purpose, window, .. } => {
                win = Some(window);
                if purpose == Purpose::Fft {
                    f_wins.push(window);
                }
            }
            Step::WaitReady => plan.set_partial(acq, crate::setup::Partial::Roll { take_len }),
            Step::Pop {
                purpose: Purpose::Measure,
                lanes: [Some(Ch1), None],
                first,
                count,
                read: 0,
            } => {
                let at = win.unwrap().first() as usize + first as usize;
                let pops: Vec<u16> =
                    record[at..at + count as usize].iter().map(|&c| u16::from(c)).collect();
                levels.add(&pops);
                m_pops += u32::from(count);
            }
            Step::Pop { purpose: Purpose::Fft, count, .. } => f_pops += u32::from(count),
            _ => {}
        });
        (levels.finish(), m_pops, f_wins, f_pops)
    }

    /// Measure: a roll record is measured over its written part only (the last domain x take_len
    /// samples); the stale part (here code 100: pk-pk would be ~100) is never read; nothing written
    /// = no measure take at all.
    #[test]
    fn roll_measure_reads_the_written_part_only() {
        let a = Acq {
            tb: crate::acq::ROLL_FROM_TB,
            depth: crate::acq::Depth::K32,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        let depth = a.depth.samples() as usize;
        for take_len in [0u16, 1, 700, 9_000, 20_000, 32_768, 0xFFFF] {
            let filled = a.roll_filled(take_len) as usize;
            let record: Vec<u8> = (0..depth)
                .map(|i| if i < depth - filled { 100 } else { [255u8, 0, 1][i % 3] })
                .collect();
            let (levels, pops, _, _) = roll_walk(&a, take_len, &record, None);
            assert_eq!(
                pops as usize,
                measure_pops_of(filled as u32) as usize,
                "take_len {take_len}"
            );
            match levels {
                None => assert_eq!(filled, 0, "take_len {take_len}"),
                Some(l) => {
                    assert!(filled >= 1);
                    assert!(l.max < 100, "stale sample measured: take_len {take_len} {l:?}");
                    assert_eq!(
                        l.n as usize,
                        filled.min(measure_pops_of(depth as u32) as usize),
                        "take_len {take_len}"
                    );
                }
            }
        }
        // a record that is not roll (TAKE_LEN never given): the whole record, window start 0
        let c = cfg(depth as u32, [true, false], true, None);
        let mut plan = Plan::new(c).unwrap();
        let mut starts = Vec::new();
        walk_plan(&mut plan, |plan, _| {
            if let Step::Take { purpose: Purpose::Measure, window: w, .. } = plan.current() {
                starts.push((w.first(), w.win_len));
            }
        });
        assert_eq!(starts[0], (0, depth as u16), "the whole record from sample 0");
    }

    /// FFT: on a roll record the FFT takes the newest N samples (window start depth - N) and only
    /// when N are written; a shorter written part skips the FFT (fft_skipped_n). A non-roll record
    /// reads from sample 0.
    #[test]
    fn roll_fft_takes_the_newest_n_when_written() {
        let a = Acq {
            tb: crate::acq::ROLL_FROM_TB,
            depth: crate::acq::Depth::K32,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        let depth = a.depth.samples();
        let fft = Some(FftTake { size: FftSize::K8, source: FftSource::Ch1 });
        let record = vec![1u8; depth as usize];
        for (take_len, expect_fft) in
            [(0u16, false), (8_191, false), (8_192, true), (20_000, true), (0xFFFF, true)]
        {
            let (_, _, wins, pops) = roll_walk(&a, take_len, &record, fft);
            if expect_fft {
                assert_eq!((wins.len(), pops), (1, 8192), "take_len {take_len}");
                assert_eq!(
                    (wins[0].first(), wins[0].win_len),
                    ((depth - 8192) as i32, 8192),
                    "take_len {take_len}"
                );
            } else {
                assert_eq!((wins.len(), pops), (0, 0), "take_len {take_len}");
            }
            let mut plan = Plan::new(cfg_roll(&a, fft)).unwrap();
            plan.set_partial(&a, crate::setup::Partial::Roll { take_len });
            assert_eq!(plan.fft_skipped_n().is_some(), !expect_fft, "take_len {take_len}");
        }
        let mut plan = Plan::new(cfg(depth, [true, false], false, fft)).unwrap();
        let mut starts = Vec::new();
        walk_plan(&mut plan, |plan, _| {
            if let Step::Take { purpose: Purpose::Fft, window: w, .. } = plan.current() {
                starts.push(w.first());
            }
        });
        assert_eq!(starts, [0], "not roll: the first N samples");
    }

    fn cfg_roll(a: &Acq, fft: Option<FftTake>) -> Config {
        Config {
            display: display(600),
            depth: a.depth.samples(),
            ch_on: [true, false],
            measure: true,
            measure_math: false,
            fft,
            defer_compute: false,
            arena_busy: false,
            decode: None,
            meas_age: None,
        }
    }

    /// Walks `plan` to its end: `each` sees every step before it is done and may set the partial
    /// record. A plan that does not end panics.
    pub(super) fn walk_plan(plan: &mut Plan, mut each: impl FnMut(&mut Plan, Step)) {
        for _ in 0..10_000 {
            let step = plan.current();
            if step == Step::Done {
                return;
            }
            each(plan, step);
            plan.done();
        }
        panic!("plan without Done");
    }

    fn acq_of(tb: Tb, depth: crate::acq::Depth, ch_on: [bool; 2], mode: AcqMode) -> Acq {
        Acq { tb, depth, ch_on, mode, split: 0, seg_choice: 0, lp: 0 }
    }

    /// The deep records that a stop can cut, in the order of `CUT_ROWS`: K32 DUAL, K32 PEAK, K64
    /// SINGLE.
    fn deep_acqs() -> [Acq; 3] {
        use crate::acq::Depth;
        [
            acq_of(Tb::Us10, Depth::K32, [true, true], AcqMode::Sample),
            acq_of(Tb::Ms1, Depth::K32, [true, true], AcqMode::Peak),
            acq_of(Tb::Us10, Depth::K64, [true, false], AcqMode::Sample),
        ]
    }

    /// The written samples [lo, hi) of a cut record, as the rows (deep record, take_short,
    /// take_len, lo, hi): hi = depth - sample_dom x take_short, lo = hi - sample_dom x take_len; a
    /// saturated take_short puts the whole range below 0 (nothing written).
    const CUT_ROWS: [(usize, u16, u16, i32, i32); 45] = [
        (0, 0, 32768, 0, 32768),
        (0, 0, 16384, 16384, 32768),
        (0, 0, 9000, 23768, 32768),
        (0, 0, 1000, 31768, 32768),
        (0, 0, 0, 32768, 32768),
        (0, 8192, 32768, -8192, 24576),
        (0, 8192, 16384, 8192, 24576),
        (0, 8192, 9000, 15576, 24576),
        (0, 8192, 1000, 23576, 24576),
        (0, 8192, 0, 24576, 24576),
        (0, 65535, 32768, -65535, -32767),
        (0, 65535, 16384, -49151, -32767),
        (0, 65535, 9000, -41767, -32767),
        (0, 65535, 1000, -33767, -32767),
        (0, 65535, 0, -32767, -32767),
        (1, 0, 16384, 0, 32768),
        (1, 0, 8192, 16384, 32768),
        (1, 0, 9000, 14768, 32768),
        (1, 0, 1000, 30768, 32768),
        (1, 0, 0, 32768, 32768),
        (1, 4096, 16384, -8192, 24576),
        (1, 4096, 8192, 8192, 24576),
        (1, 4096, 9000, 6576, 24576),
        (1, 4096, 1000, 22576, 24576),
        (1, 4096, 0, 24576, 24576),
        (1, 65535, 16384, -131070, -98302),
        (1, 65535, 8192, -114686, -98302),
        (1, 65535, 9000, -116302, -98302),
        (1, 65535, 1000, -100302, -98302),
        (1, 65535, 0, -98302, -98302),
        (2, 0, 32768, 0, 65536),
        (2, 0, 16384, 32768, 65536),
        (2, 0, 9000, 47536, 65536),
        (2, 0, 1000, 63536, 65536),
        (2, 0, 0, 65536, 65536),
        (2, 8192, 32768, -16384, 49152),
        (2, 8192, 16384, 16384, 49152),
        (2, 8192, 9000, 31152, 49152),
        (2, 8192, 1000, 47152, 49152),
        (2, 8192, 0, 49152, 49152),
        (2, 65535, 32768, -131070, -65534),
        (2, 65535, 16384, -98302, -65534),
        (2, 65535, 9000, -83534, -65534),
        (2, 65535, 1000, -67534, -65534),
        (2, 65535, 0, -65534, -65534),
    ];

    /// What a plan of a cut deep record reads: the pops per measure read and lane, the FFT takes
    /// and pops, and the measure levels of the codes read in measure read 0 (stale samples are code
    /// 100).
    struct CutRead {
        plan: Plan,
        m_pops: [[u32; 2]; 2],
        f_wins: Vec<Window>,
        f_pops: u32,
        levels: [Option<crate::meas_stream::SignalLevels>; 2],
    }

    /// Walks the plan of `a` like the fw (set_partial at the display take's READY) over a simulated
    /// record whose samples outside [lo, hi) are code 100; every pop must lie inside [lo, hi).
    fn read_cut_record(a: &Acq, row: (u16, u16, i32, i32), fft: Option<FftTake>) -> CutRead {
        let (short, len, lo, hi) = row;
        let depth = a.depth.samples();
        let hi = hi.clamp(0, depth as i32) as u32;
        let lo = lo.clamp(0, hi as i32) as u32;
        let record: Vec<u8> = (0..depth)
            .map(|i| if i < lo || i >= hi { 100 } else { [255u8, 0, 1][i as usize % 3] })
            .collect();
        let ctx = std::format!("{a:?} len {len} short {short} [{lo}, {hi}) fft {fft:?}");
        let mut plan = Plan::new(cfg(depth, a.ch_on, true, fft)).unwrap();
        let mut win = None;
        let mut levels = [
            crate::meas_stream::LevelHistogram::default(),
            crate::meas_stream::LevelHistogram::default(),
        ];
        let (mut m_pops, mut f_wins, mut f_pops) = ([[0u32; 2]; 2], Vec::new(), 0u32);
        walk_plan(&mut plan, |plan, step| match step {
            Step::Take { purpose, window, .. } => {
                win = if purpose == Purpose::Display { None } else { Some(window) };
                if purpose == Purpose::Fft {
                    f_wins.push(window);
                }
            }
            Step::WaitReady => plan.set_partial(a, cut_rows_part(row, a.depth.samples())),
            Step::Pop { purpose: Purpose::Display, .. } => {}
            Step::Pop { purpose, lanes, first, count, read } => {
                let at = win.unwrap().first() as u32 + first;
                assert!(
                    at >= lo && at + u32::from(count) <= hi,
                    "{ctx}: {purpose:?} pops [{at}, +{count}) stale"
                );
                if purpose != Purpose::Measure {
                    f_pops += u32::from(count);
                    return;
                }
                for lane in lanes.into_iter().flatten().map(Lane::slot) {
                    m_pops[read.min(1) as usize][lane] += u32::from(count);
                    if read == 0 {
                        let pops: Vec<u16> = record[at as usize..][..count as usize]
                            .iter()
                            .map(|&c| u16::from(c))
                            .collect();
                        levels[lane].add(&pops);
                    }
                }
            }
            _ => {}
        });
        let levels = [levels[0].finish(), levels[1].finish()];
        CutRead { plan, m_pops, f_wins, f_pops, levels }
    }

    fn cut_rows_part(row: (u16, u16, i32, i32), depth: u32) -> crate::setup::Partial {
        let samples = Samples::within(row.2, row.3, depth);
        crate::setup::Partial::Cut { samples, triggered: true }
    }

    const FFTS: [Option<FftSize>; 3] = [None, Some(FftSize::K8), Some(FftSize::K16)];

    fn fft_take(size: Option<FftSize>) -> Option<FftTake> {
        size.map(|size| FftTake { size, source: FftSource::Ch1 })
    }

    /// Measure of a held non-roll deep record cut by a stop request reads only its written samples
    /// [lo, hi) (`CUT_ROWS`: K32 DUAL, K32 PEAK, K64 SINGLE x take_short 0 / half the post part /
    /// saturated x take_len full / half / 9000 / 1000 / 0, FFT off / 8K / 16K): every pop lies in
    /// [lo, hi), the levels never see a stale sample, and each measured lane reads the written part
    /// (K64: at most 65535 pops) in measure read 0 and again in read 1, except a lane kept in RAM.
    #[test]
    fn cut_deep_measure_reads_the_written_part_only() {
        let acqs = deep_acqs();
        for (n, short, len, lo, hi) in CUT_ROWS {
            let a = acqs[n];
            assert!(a.derive().deep() && !a.roll(crate::acq::Sweep::Normal, false), "{a:?}");
            // the register columns map to the written range as the rows say (sample_dom,
            // saturation)
            assert_eq!(
                crate::window::written_until(&a, len, short),
                (lo, hi),
                "{a:?} {len} {short}"
            );
            let valid = (hi.clamp(0, a.depth.samples() as i32) - lo.clamp(0, hi.max(0))) as u32;
            let complete = (lo, hi) == (0, a.depth.samples() as i32);
            for size in FFTS {
                let r = read_cut_record(&a, (short, len, lo, hi), fft_take(size));
                let ctx = std::format!("{a:?} len {len} short {short} [{lo}, {hi}) fft {size:?}");
                for l in r.levels.into_iter().flatten() {
                    assert!(l.max < 100 || complete, "{ctx}: stale sample measured {l:?}");
                }
                let pops = measure_pops_of(valid);
                let kept_in_ram = size.is_none() && valid <= u32::from(MEASURE_MAX_POPS);
                let mut expected = [[0u32; 2]; 2];
                for lane in (0..2).filter(|&l| a.ch_on[l] && valid > 0) {
                    expected[0][lane] = pops;
                    expected[1][lane] = if kept_in_ram { 0 } else { pops };
                }
                assert_eq!(r.m_pops, expected, "{ctx}: measure pops");
            }
        }
    }

    /// The FFT of a cut deep record takes the newest N written samples [hi - N, hi) when N are
    /// written (a complete record from 0), else it is skipped and nothing is popped for it.
    #[test]
    fn cut_deep_fft_takes_the_newest_written_samples() {
        let acqs = deep_acqs();
        let mut cut_ffts = 0;
        for (n, short, len, lo, hi) in CUT_ROWS {
            let a = acqs[n];
            let hi_w = hi.clamp(0, a.depth.samples() as i32) as u32;
            let valid = hi_w - lo.clamp(0, hi_w as i32) as u32;
            let complete = (lo, hi) == (0, a.depth.samples() as i32);
            for size in FFTS {
                let r = read_cut_record(&a, (short, len, lo, hi), fft_take(size));
                let ctx = std::format!("{a:?} len {len} short {short} [{lo}, {hi}) fft {size:?}");
                match size {
                    Some(s) if valid >= u32::from(s.n()) => {
                        let start = if complete { 0 } else { hi_w - u32::from(s.n()) };
                        assert!(
                            r.f_wins
                                .iter()
                                .all(|w| (w.first(), w.win_len) == (start as i32, s.n())),
                            "{ctx}: {:?}",
                            r.f_wins
                        );
                        assert_eq!(r.f_pops, u32::from(s.n()) * u32::from(s.reads()), "{ctx}");
                        cut_ffts += u32::from(!complete);
                    }
                    Some(_) => {
                        assert_eq!(
                            (r.f_wins.len(), r.f_pops),
                            (0, 0),
                            "{ctx}: FFT of fewer than N"
                        );
                        assert!(r.plan.fft_skipped_n().is_some(), "{ctx}");
                    }
                    None => assert!(r.f_wins.is_empty(), "{ctx}"),
                }
            }
        }
        assert!(cut_ffts > 0, "no FFT of a cut record: the FFT rows check nothing");
    }

    /// Records that fit one slot (S16K DUAL / SINGLE / PEAK) are not deep: set_partial leaves the
    /// plan whole (the same steps as without it) and no FFT is skipped.
    #[test]
    fn slot_records_are_never_cut() {
        use crate::acq::Depth;
        let single = Tb::ALL
            .into_iter()
            .map(|tb| acq_of(tb, Depth::S16K, [true, false], AcqMode::Sample))
            .find(|a| a.derive().regs.interleave)
            .unwrap();
        let s16p = acq_of(Tb::Ms1, Depth::S16K, [true, true], AcqMode::Peak);
        assert!(s16p.derive().peak_active(), "{s16p:?}");
        let slot_fit = [acq_of(Tb::Us10, Depth::S16K, [true, true], AcqMode::Sample), single, s16p];
        let mut slot_cases = 0;
        for a in slot_fit {
            assert!(!a.derive().deep() && !a.may_be_cut(), "{a:?}");
            let depth = a.depth.samples();
            let dom = a.derive().sample_dom();
            let cap = (depth / dom) as u16;
            let post = (i64::from(depth) - i64::from(a.derive().trig_sample)) as u32 / dom;
            for short in [0u16, (post / 2) as u16, 0xFFFF] {
                for len in [cap, cap / 2, 9000, 1000, 0] {
                    for size in FFTS {
                        let walk = |cut: bool| {
                            let mut plan =
                                Plan::new(cfg(depth, a.ch_on, true, fft_take(size))).unwrap();
                            let mut steps = Vec::new();
                            walk_plan(&mut plan, |plan, step| {
                                if cut && step == Step::WaitReady {
                                    let taken = crate::window::TakenRecord {
                                        len,
                                        start: 0,
                                        reference: short & 0x7FFF,
                                        triggered: true,
                                    };
                                    plan.set_partial(
                                        &a,
                                        crate::setup::Partial::of(&a, false, || taken),
                                    );
                                }
                                steps.push(plan.current());
                            });
                            (steps, plan.valid, plan.fft_skipped_n().is_some())
                        };
                        let (whole, cut) = (walk(false), walk(true));
                        let ctx = std::format!("{a:?} len {len} short {short} fft {size:?}");
                        assert_eq!(cut, whole, "{ctx}: set_partial changed the plan");
                        assert_eq!((cut.1, cut.2), (None, false), "{ctx}: cut or FFT skipped");
                        slot_cases += 1;
                    }
                }
            }
        }
        assert_eq!(slot_cases, 3 * 3 * 5 * 3); // S16K DUAL, SINGLE, PEAK
    }

    /// A record that is not deep: its part changes nothing.
    #[test]
    fn whole_part_of_a_4k_record_changes_nothing() {
        use crate::acq::Depth;
        let k4 = acq_of(Tb::Us10, Depth::K4, [true, true], AcqMode::Sample);
        let samples = k4.depth.samples();
        let mut plan = Plan::new(cfg(samples, [true, true], true, None)).unwrap();
        plan.done();
        let whole = crate::setup::Partial::of(&k4, false, || unreachable!());
        plan.set_partial(&k4, whole);
        assert_eq!((plan.valid, plan.measure_pops()), (None, samples));
    }

    #[test]
    fn the_levels_lane_takes_its_levels_from_the_fft_pops() {
        use Purpose::{Display as D, Fft as F, Measure as M};
        let k8b = Some(FftTake { size: FftSize::K8, source: FftSource::Ch2 });
        let k16a = Some(FftTake { size: FftSize::K16, source: FftSource::Ch1 });
        use Read::{First, Replay, Second};
        // The levels lane's timing = a replay of the FFT input codes right behind the FFT read
        // (before the other lane's measure read 1: the codes are free for the compute from the
        // replay's end)
        assert_eq!(
            take_list(cfg(8192, [true, true], true, k8b)),
            (
                vec![
                    (D, First, vec![Ch1, Ch2]),
                    (M, First, vec![Ch1]),
                    (F, First, vec![Ch2]),
                    (M, Replay, vec![Ch2]),
                    (M, Second, vec![Ch1])
                ],
                Some(Ch2)
            )
        );
        assert_eq!(
            take_list(cfg(8192, [false, true], true, k8b)),
            (vec![(D, First, vec![Ch2]), (F, First, vec![Ch2]), (M, Replay, vec![Ch2])], Some(Ch2))
        );
        assert_eq!(
            take_list(cfg(16384, [true, false], true, k16a)),
            (
                vec![
                    (D, First, vec![Ch1]),
                    (F, First, vec![Ch1]),
                    (M, Second, vec![Ch1]),
                    (F, Second, vec![Ch1])
                ],
                Some(Ch1)
            ),
            "16384 > MEASURE_MAX_POPS: whole record, read 1 from the FIFO (no replay)"
        );
        let k8a = Some(FftTake { size: FftSize::K8, source: FftSource::Ch1 });
        assert_eq!(
            take_list(cfg(8192, [true, true], true, k8a)),
            (
                vec![
                    (D, First, vec![Ch1, Ch2]),
                    (M, First, vec![Ch2]),
                    (F, First, vec![Ch1]),
                    (M, Replay, vec![Ch1]),
                    (M, Second, vec![Ch2])
                ],
                Some(Ch1)
            )
        );
        // arena busy: no FFT input codes of this run to replay, read 1 from the FIFO
        assert_eq!(
            take_list(Config { arena_busy: true, ..cfg(8192, [true, true], true, k8a) }),
            (
                vec![
                    (D, First, vec![Ch1, Ch2]),
                    (M, First, vec![Ch2]),
                    (F, First, vec![Ch1]),
                    (M, Second, vec![Ch1, Ch2])
                ],
                Some(Ch1)
            )
        );
        // no FFT: read 0 of both lanes, both replayed from the arena
        assert_eq!(
            take_list(cfg(8192, [true, true], true, None)),
            (
                vec![
                    (D, First, vec![Ch1, Ch2]),
                    (M, First, vec![Ch1, Ch2]),
                    (M, Replay, vec![Ch1, Ch2])
                ],
                None
            )
        );
        assert!(Plan::new(cfg(8192, [true, true], true, None)).unwrap().codes_in_arena());
        assert_eq!(
            ram_lanes(&Plan::new(cfg(8192, [true, true], true, k8a)).unwrap()),
            [false, false]
        );
        assert_eq!(
            take_list(cfg(8192, [true, true], false, k8b)),
            (vec![(D, First, vec![Ch1, Ch2]), (F, First, vec![Ch2])], None)
        );
    }

    /// A SINGLE record as large as its ring holds one sample less for certain. Its FFT is that of a
    /// whole record: N points from sample 0, also when N is the record's length; measure and its
    /// replay leave the last sample out. Table: the 16K and 8K records in segments, the 64K record.
    #[test]
    fn full_ring_record_keeps_its_fft() {
        use crate::acq::Depth;
        for (depth, seg_choice, size) in [
            (Depth::S16K, 2, FftSize::K16),
            (Depth::S16K, 2, FftSize::K8),
            (Depth::S8K, 3, FftSize::K8),
            (Depth::K64, 0, FftSize::K16),
        ] {
            let a = Tb::ALL
                .into_iter()
                .map(|tb| Acq {
                    tb,
                    depth,
                    ch_on: [true, false],
                    mode: AcqMode::Sample,
                    split: 0,
                    seg_choice,
                    lp: 0,
                })
                .find(|a| {
                    a.derive().regs.single() && 2 * a.derive().regs.ring_elems() == depth.samples()
                })
                .expect("a record as large as its ring");
            let ring = a.derive().regs.ring_elems();
            // the trigger in the middle: post = ring / 2 - 1 elements after it, a full ring from
            // the next element on
            let part = crate::setup::Partial::of(&a, false, || crate::window::TakenRecord {
                len: ring as u16,
                start: 0,
                reference: (ring / 2) as u16,
                triggered: true,
            });
            assert_eq!(part.samples(&a), Samples::whole(depth.samples() - 1));
            let fft = Some(FftTake { size, source: FftSource::Ch1 });
            let seen = steps_cut(cfg(depth.samples(), a.ch_on, true, fft), &a, part);
            let starts: Vec<_> = seen
                .iter()
                .filter_map(|s| match s {
                    Step::Take { purpose: Purpose::Fft, window, .. } => Some(window.first()),
                    _ => None,
                })
                .collect();
            assert_eq!(starts, vec![0; size.reads() as usize], "{a:?} {size:?}");
            // every row measures, by pops or (the FFT lane is the measured one) by the replay of
            // its FFT input codes; neither reaches the record's last sample
            let mut measured = 0;
            for s in seen {
                let end = match s {
                    Step::Pop { purpose: Purpose::Measure, first, count, .. } => {
                        first + u32::from(count)
                    }
                    Step::Replay { first, count, .. } => u32::from(first) + u32::from(count),
                    _ => continue,
                };
                measured += 1;
                assert!(end < depth.samples(), "{a:?} {s:?}");
            }
            assert!(measured > 0, "{a:?} {size:?}: no measure step");
        }
    }

    /// A full ring gives the sample before the first one as the last point (`Plan::fft`). Rect: the
    /// spectrum is that of N samples in a row, one sample earlier. Hann, FlatTop: that of the
    /// record with its true last sample.
    #[test]
    fn the_last_point_of_a_full_ring_does_not_change_the_spectrum() {
        use crate::fft::Window;
        use crate::fft_mcu::{Fold, M, Run};
        let cols = |size: FftSize, win, codes: &[f64]| {
            let pops: Vec<u16> = codes.iter().map(|&c| c.round() as i16 as u16).collect();
            let mut arena = std::boxed::Box::new([[0i16; 2]; M]);
            let mut r = Run::view(size, win, Fold::default());
            for read in 0..size.reads() {
                r.load(read, 0, &pops, &mut arena);
                for step in ComputeStep::ALL {
                    r.compute(read, step, &mut arena);
                }
            }
            *r.cols()
        };
        for size in [FftSize::K8, FftSize::K16] {
            let n = size.n() as usize;
            for win in [Window::Rect, Window::Hann, Window::FlatTop] {
                // no whole number of periods; line[0] is the sample before the record
                let line: Vec<f64> = (0..=n).map(|i| 100.0 * (i as f64 * 0.0371).sin()).collect();
                let mut ring = line[1..].to_vec();
                ring[n - 1] = line[0];
                let want = if win == Window::Rect { &line[..n] } else { &line[1..] };
                let want = cols(size, win, want);
                let off = |codes: &[f64]| {
                    let got = cols(size, win, codes);
                    got.iter().zip(&want).map(|(a, b)| (a - b).abs()).max().unwrap()
                };
                // 8 / 64 octave of power = 0.4 dB: rounding in the lowest columns
                assert!(off(&ring) <= 8, "{size:?} {win:?}");
                if win == Window::Rect {
                    ring[n - 1] = ring[n - 2];
                    let copied = off(&ring);
                    assert!(copied > 64, "{size:?}: a copied neighbour is worse, {copied}");
                }
            }
        }
    }

    /// The steps of a plan that learns the written part at the display take's READY.
    fn steps_cut(c: Config, a: &Acq, part: crate::setup::Partial) -> Vec<Step> {
        let (mut p, mut v) = (Plan::new(c).unwrap(), Vec::new());
        walk_plan(&mut p, |p, _| {
            if p.current() == Step::WaitReady {
                p.set_partial(a, part);
            }
            v.push(p.current());
        });
        v
    }

    /// Order: the display take first (CMD_TAKE); every later read re-windows the claimed record (no
    /// Release in between); one Release, the last step.
    #[test]
    fn display_is_first_later_reads_rewindow_and_release_is_last() {
        let k16 = Some(FftTake { size: FftSize::K16, source: FftSource::Ch1 });
        let mut p = Plan::new(cfg(16384, [true, true], true, k16)).unwrap();
        assert_eq!(
            p.current(),
            Step::Take {
                purpose: Purpose::Display,
                window: display(600),
                read: 0,
                rewindow: false
            }
        );
        assert_eq!(p.first_take(), p.current());
        let (mut claimed, mut releases, mut last) = (false, 0, Step::Done);
        walk_plan(&mut p, |p, _| {
            let s = p.current();
            match s {
                Step::Take { purpose, window, rewindow, .. } => {
                    assert_eq!(
                        claimed, rewindow,
                        "CMD_TAKE unclaimed only, CMD_REWINDOW claimed only"
                    );
                    assert_eq!(releases, 0);
                    if purpose != Purpose::Display {
                        assert_eq!((window.mode, window.first()), (Mode::Pass, 0));
                    }
                    claimed = true;
                }
                Step::Pop { .. } | Step::WaitReady | Step::Compute { .. } => assert!(claimed),
                Step::Release => {
                    claimed = false;
                    releases += 1;
                }
                _ => {}
            }
            last = s;
        });
        assert_eq!((claimed, releases, last), (false, 1, Step::Release));
    }

    /// The configs of every plan the tests walk exhaustively (those Plan::new accepts).
    pub(super) fn every_plan() -> Vec<Config> {
        let mut v = Vec::new();
        for depth in [4000, 8000, 8192, 16384, 32768, 65536] {
            for ch_on in [[true, true], [true, false], [false, true]] {
                for measure in [false, true] {
                    for fft in [None, Some(FftSize::K8), Some(FftSize::K16)] {
                        for (defer_compute, arena_busy) in
                            [(false, false), (true, false), (false, true)]
                        {
                            for source_ch2 in [false, true] {
                                let fft = fft.map(|size| FftTake {
                                    size,
                                    source: FftSource::channel(source_ch2),
                                });
                                let c = Config {
                                    defer_compute,
                                    arena_busy,
                                    ..cfg(depth, ch_on, measure, fft)
                                };
                                if Plan::new(c).is_ok() {
                                    v.push(c);
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(v.len() > 100, "{}", v.len());
        v
    }

    /// Every plan: exactly one CMD_TAKE (the first step, unclaimed), CMD_REWINDOW for every later
    /// FIFO read (claimed), exactly one Release (after the last pop, before any Replay of the end).
    #[test]
    fn one_take_one_release_everywhere() {
        for c in every_plan() {
            let mut p = Plan::new(c).unwrap();
            let (mut takes, mut rewindows, mut waits, mut releases, mut claimed, mut pops_after) =
                (0, 0, 0, 0, false, 0);
            walk_plan(&mut p, |p, _| match p.current() {
                Step::Take { rewindow, .. } => {
                    assert_eq!(rewindow, claimed, "{c:?}");
                    if rewindow {
                        rewindows += 1;
                    } else {
                        takes += 1;
                    }
                    claimed = true;
                }
                Step::Release => {
                    releases += 1;
                    claimed = false;
                }
                Step::Pop { .. } => pops_after += u32::from(releases > 0),
                Step::WaitReady => waits += 1,
                _ => {}
            });
            assert_eq!(
                (takes, rewindows, releases, pops_after, claimed),
                (1, waits - 1, 1, 0, false),
                "{c:?}"
            );
        }
    }

    /// The owner table over all 8 inputs (run, deferred, raw FFT); a REF borrow only while the
    /// arena is free.
    #[test]
    fn arena_owner_table() {
        use Owner::*;
        let rows = [
            (false, false, false, Free),
            (true, false, false, Run),
            (false, true, false, DeferredFft),
            (true, true, false, DeferredFft),
            (false, false, true, RawFft),
            (true, false, true, Run),
            (false, true, true, DeferredFft),
            (true, true, true, DeferredFft),
        ];
        for (run, deferred, raw, want) in rows {
            let owner = arena_owner(run, deferred, raw);
            assert_eq!(owner, want, "{run} {deferred} {raw}");
            assert_eq!(owner.ref_borrow().is_ok(), owner == Free, "{owner:?}");
        }
    }

    /// Per lane of a walked plan: (measure read 0 pops, measure read 1 pops, FFT read 0 pops,
    /// replayed codes).
    fn lane_reads(c: Config) -> [[u32; 4]; 2] {
        lane_reads_with(c, |_| {}).1
    }

    /// `lane_reads` of a plan walked like the fw: `at_ready` runs at every WaitReady (set_partial;
    /// the plan ignores calls past the display take's READY). Returns the plan at its end (valid
    /// part set) and the reads.
    fn lane_reads_with(c: Config, mut at_ready: impl FnMut(&mut Plan)) -> (Plan, [[u32; 4]; 2]) {
        let mut p = Plan::new(c).unwrap();
        let mut n = [[0u32; 4]; 2];
        walk_plan(&mut p, |p, _| {
            if p.current() == Step::WaitReady {
                at_ready(p);
            }
            match p.current() {
                Step::Pop { purpose: Purpose::Measure, lanes, count, read, .. } => {
                    lanes
                        .iter()
                        .flatten()
                        .for_each(|&lane| n[lane.half()][read as usize] += u32::from(count));
                }
                Step::Pop {
                    purpose: Purpose::Fft,
                    lanes: [Some(lane), None],
                    count,
                    read: 0,
                    ..
                } => n[lane.half()][2] += u32::from(count),
                Step::Replay { lane, count, .. } => n[lane.half()][3] += u32::from(count),
                _ => {}
            }
        });
        (p, n)
    }

    /// The valid-part setters the fw calls at the display take's READY: none (whole record), a roll
    /// record with 1000 written samples, a cut K32 deep record (take_len 1000, take_short 0).
    #[expect(
        clippy::type_complexity,
        reason = "the tuple / closure type is the shape of one table row or callback, read once at this place; an alias used once only adds an indirection"
    )]
    pub(super) fn ready_setters() -> [(&'static str, fn(&mut Plan)); 3] {
        use crate::acq::Depth;
        fn whole(_: &mut Plan) {}
        fn roll(p: &mut Plan) {
            p.set_partial(
                &Acq {
                    tb: crate::acq::ROLL_FROM_TB,
                    depth: Depth::K32,
                    ch_on: [true, true],
                    mode: AcqMode::Sample,
                    split: 0,
                    seg_choice: 0,
                    lp: 0,
                },
                crate::setup::Partial::Roll { take_len: 1000 },
            );
        }
        fn cut(p: &mut Plan) {
            let acq = Acq {
                tb: Tb::Us10,
                depth: Depth::K32,
                ch_on: [true, true],
                mode: AcqMode::Sample,
                split: 0,
                seg_choice: 0,
                lp: 0,
            };
            p.set_partial(&acq, cut_part(&acq, 1000, 0));
        }
        [("whole", whole), ("roll", roll), ("cut", cut)]
    }

    /// Every plan with an FFT that a roll / cut record skips (fewer than N valid samples; a
    /// deferred carrier's arena is then owned by the pending FFT): no RAM lane, no replay, and each
    /// measured lane reads measure read 0 and read 1 from the FIFO, measure_pops() each.
    #[test]
    fn skipped_fft_plans_measure_twice() {
        let mut plans = 0;
        for Row { c, name, set, skipped, .. } in
            lane_table().into_iter().filter(|r| r.c.fft.is_some())
        {
            let (p, reads) = lane_reads_with(c, set);
            if !skipped {
                continue;
            }
            assert_eq!(ram_lanes(&p), [false; 2], "{name} {c:?}");
            for (lane, [m0, m1, _, replay]) in reads.into_iter().enumerate() {
                assert_eq!(replay, 0, "{name} {c:?} lane {lane}");
                if c.measure && c.ch_on[lane] {
                    assert_eq!(
                        (m0, m1),
                        (p.measure_pops(), p.measure_pops()),
                        "{name} {c:?} lane {lane}"
                    );
                }
            }
            plans += 1;
        }
        assert!(plans > 50, "{plans}");
    }

    /// One row of the lane table: a plan config walked under one `ready_setters` entry, with what
    /// the plan must do, written from the config alone (the plan's `fft_skipped_n`, `levels_lane`,
    /// `fft_codes_lane` are not asked).
    struct Row {
        c: Config,
        name: &'static str,
        set: fn(&mut Plan),
        /// The FFT is dropped: the roll and cut setters leave 1000 valid samples, fewer than any N
        /// (8192, 16384).
        skipped: bool,
        /// The lane (slot) whose levels come from the shared FFT read-0 pops: measure on, an
        /// unskipped FFT of the lane's channel with N >= depth, the lane on, window start 0 (a
        /// whole record).
        levels: Option<usize>,
        /// The lane (slot) that replays the FFT input codes: the levels lane of an 8K FFT (its
        /// arena holds codes; 16K holds first-stage sums) with the arena not busy.
        codes: Option<usize>,
    }

    /// Every plan of `every_plan` under every ready setter with its expected lanes.
    fn lane_table() -> Vec<Row> {
        let mut rows = Vec::new();
        for c in every_plan() {
            for (name, set) in ready_setters() {
                let whole = name == "whole";
                let skipped = c.fft.is_some() && !whole;
                let levels = c
                    .fft
                    .filter(|f| {
                        let n = if f.size == FftSize::K8 { 8192 } else { 16384 };
                        whole && c.measure && n >= c.depth
                    })
                    .map(|f| usize::from(matches!(f.source, FftSource::Ch2)))
                    .filter(|&lane| c.ch_on[lane]);
                let codes = levels
                    .filter(|_| c.fft.is_some_and(|f| f.size == FftSize::K8) && !c.arena_busy);
                rows.push(Row { c, name, set, skipped, levels, codes });
            }
        }
        rows
    }

    /// The plan after its walk agrees with the table row: skipped FFT, levels lane, codes lane.
    #[test]
    fn lane_table_matches_the_plan() {
        for Row { c, name, set, skipped, levels, codes } in lane_table() {
            let (p, _) = lane_reads_with(c, set);
            let lane = |l: Option<usize>| l.map(|l| [Ch1, Ch2][l]);
            assert_eq!(p.fft_skipped_n().is_some(), skipped, "{name} {c:?}");
            assert_eq!(p.levels_lane(), lane(levels), "{name} {c:?}");
            assert_eq!(p.fft_codes_lane(), lane(codes), "{name} {c:?}");
        }
    }

    /// Every plan, cut / roll / whole: a lane replays only when the arena holds its codes: the kept
    /// read-0 codes (codes_in_arena: no FFT configured, arena not busy) or, for the levels lane of
    /// an unskipped 8K FFT, the FFT input codes (then exactly measure_pops() of them).
    #[test]
    fn replay_only_from_codes_in_arena() {
        let (mut kept, mut fft_codes) = (0, 0);
        for Row { c, name, set, codes, .. } in lane_table() {
            let (p, reads) = lane_reads_with(c, set);
            for (lane, l) in reads.iter().enumerate() {
                let replay = l[3];
                let from_fft = codes == Some(lane);
                assert!(replay == 0 || p.codes_in_arena() || from_fft, "{name} {c:?} lane {lane}");
                if from_fft {
                    assert_eq!(replay, p.measure_pops(), "{name} {c:?} lane {lane}");
                }
                kept += u32::from(replay > 0 && p.codes_in_arena());
                fft_codes += u32::from(replay > 0 && from_fft);
            }
        }
        assert!(kept > 0 && fft_codes > 0, "{kept} {fft_codes}");
    }

    /// Every plan with measure on and a levels lane: that lane times from the FFT input codes when
    /// the arena holds them (8K, not busy): no measure read 0 or 1 from the FIFO, its levels from
    /// the shared FFT read-0 pops, measure_pops() codes replayed; the other measured lane reads 0
    /// and 1 from the FIFO. A 16K FFT or a busy arena keeps the levels lane's FIFO read 1.
    #[test]
    fn levels_lane_times_from_fft_codes() {
        let (mut replayed, mut fifo) = (0, 0);
        for Row { c, levels, codes, .. } in
            lane_table().into_iter().filter(|r| r.c.measure && r.name == "whole")
        {
            let p = Plan::new(c).unwrap();
            let Some(levels) = levels else { continue };
            let total = p.measure_pops();
            for (lane, [m0, m1, f0, replay]) in lane_reads(c).into_iter().enumerate() {
                if !c.ch_on[lane] {
                    continue;
                }
                if lane != levels {
                    assert_eq!((m0, m1, replay), (total, total, 0), "{c:?} other lane {lane}");
                } else if codes == Some(lane) {
                    assert!(f0 >= total, "{c:?} lane {lane}: FFT read 0 {f0}");
                    assert_eq!((m0, m1, replay), (0, 0, total), "{c:?} levels lane {lane}");
                    replayed += 1;
                } else {
                    assert!(f0 >= total, "{c:?} lane {lane}: FFT read 0 {f0}");
                    assert_eq!(
                        (m0, m1, replay),
                        (0, total, 0),
                        "{c:?} levels lane {lane} (16K / busy)"
                    );
                    fifo += 1;
                }
            }
        }
        assert!(replayed > 0 && fifo > 0, "{replayed} {fifo}");
    }

    /// Every plan cut / roll / whole whose levels lane replays the FFT input codes: the Replay
    /// steps of that lane are one block right behind the last FFT read-0 pop (its levels finished,
    /// the codes complete) and before the first Compute step (compute step 0 windows the arena in
    /// place); a deferred carrier has no Compute step in its plan. Early compute start: a second
    /// measured lane's read 1 (its Take + READY wait) comes after the block, so the codes are free
    /// in that wait; no FFT pop follows the block (the arena is not rewritten).
    #[test]
    fn fft_codes_replay_between_fft_pops_and_compute() {
        let (mut plans, mut waits) = (0, 0);
        for Row { c, name, set, codes, .. } in lane_table().into_iter().filter(|r| r.c.measure) {
            let mut p = Plan::new(c).unwrap();
            let mut steps = Vec::new();
            walk_plan(&mut p, |p, _| {
                if p.current() == Step::WaitReady {
                    set(p);
                }
                steps.push(p.current());
            });
            let Some(lane) = codes.map(|l| [Ch1, Ch2][l]) else {
                continue;
            };
            let pos = |f: &dyn Fn(&Step) -> bool| {
                steps.iter().enumerate().filter(|(_, s)| f(s)).map(|(i, _)| i).collect::<Vec<_>>()
            };
            let fft_pops = pos(&|s| matches!(s, Step::Pop { purpose: Purpose::Fft, read: 0, .. }));
            let replays = pos(&|s| matches!(s, Step::Replay { lane: l, .. } if *l == lane));
            let computes = pos(&|s| matches!(s, Step::Compute { .. }));
            assert!(!fft_pops.is_empty() && !replays.is_empty(), "{name} {c:?}");
            assert!(
                fft_pops.last() < replays.first(),
                "{name} {c:?}: replay before the FFT pops end"
            );
            // behind the FFT pops: only the Release when the FFT read is the run's last FIFO read
            // (one lane on)
            let between = &steps[fft_pops.last().unwrap() + 1..replays[0]];
            assert!(
                between.is_empty() || (between == [Step::Release] && c.ch_on != [true, true]),
                "{name} {c:?}: {between:?}"
            );
            assert_eq!(
                replays,
                (replays[0]..=*replays.last().unwrap()).collect::<Vec<_>>(),
                "{name} {c:?}: one block"
            );
            let waits_after =
                steps[*replays.last().unwrap()..].iter().filter(|s| **s == Step::WaitReady).count();
            assert_eq!(
                waits_after,
                usize::from(c.ch_on == [true, true]),
                "{name} {c:?}: the other lane's measure read 1 wait"
            );
            waits += waits_after;
            assert_eq!(computes.is_empty(), c.defer_compute, "{name} {c:?}");
            if let Some(&first) = computes.first() {
                assert!(
                    *replays.last().unwrap() < first,
                    "{name} {c:?}: compute before the replay"
                );
                assert_eq!(computes.len(), FFT_COMPUTE_STEPS as usize, "{name} {c:?}");
            }
            plans += 1;
        }
        // depth 4000 / 8000 / 8192 (the 8K take reads the whole record) x (CH1+CH2 source A / B,
        // CH1 only, CH2 only) x defer off / on, whole records only (the roll / cut setters leave
        // fewer valid samples than the take reads: FFT skipped)
        assert_eq!((plans, waits), (3 * 8, 3 * 4));
    }

    /// Every plan with measure on and an FFT or arena_busy: no RAM lane, and each measured lane
    /// gets both measure reads (read 0 = its own measure read, or for the levels lane the shared
    /// FFT read 0 pops: the same record samples); read 1 from the FIFO, except the levels lane
    /// whose arena holds the FFT input codes (the table's `codes` lane): there read 1 = the replay
    /// of those codes.
    #[test]
    fn fft_or_busy_plans_measure_twice() {
        let mut plans = 0;
        for Row { c, levels, codes, .. } in lane_table()
            .into_iter()
            .filter(|r| r.name == "whole" && r.c.measure && (r.c.fft.is_some() || r.c.arena_busy))
        {
            let p = Plan::new(c).unwrap();
            assert_eq!(ram_lanes(&p), [false; 2], "{c:?}");
            let total = p.measure_pops();
            for (lane, [m0, m1, f0, replay]) in lane_reads(c).into_iter().enumerate() {
                if !c.ch_on[lane] {
                    continue;
                }
                let read0 =
                    if levels == Some(lane) { (m0, f0 >= total) } else { (m0, m0 == total) };
                assert!(read0.1, "{c:?} lane {lane}: read 0 {read0:?} {f0}");
                let read1 = if codes == Some(lane) { (0, total) } else { (total, 0) };
                assert_eq!((m1, replay), read1, "{c:?} lane {lane}");
            }
            plans += 1;
        }
        assert!(plans > 50, "{plans}");
    }

    /// Every plan of `every_plan`: the fw sets arena_busy = (arena_owner at the start != Free; no
    /// run is active then); codes_in_arena() is true exactly when that owner is Free and the plan
    /// has no FFT, and the replay of kept codes (RAM lanes) only then (the FFT-input-codes replay
    /// of the levels lane is not a RAM lane: `levels_lane_times_from_fft_codes`).
    #[test]
    fn codes_in_arena_iff_free_without_fft() {
        for Row { c, codes, .. } in lane_table().into_iter().filter(|r| r.name == "whole") {
            for i in 0..4u8 {
                let owner = arena_owner(false, i & 1 != 0, i & 2 != 0);
                if (owner != Owner::Free) != c.arena_busy {
                    continue; // the fw maps this owner to the other arena_busy value
                }
                let p = Plan::new(c).unwrap();
                let free_no_fft = owner == Owner::Free && c.fft.is_none();
                assert_eq!(p.codes_in_arena(), free_no_fft, "{c:?} {owner:?}");
                assert!(free_no_fft || ram_lanes(&p) == [false; 2], "{c:?} {owner:?}");
                let replayed: u32 = lane_reads(c)
                    .iter()
                    .enumerate()
                    .filter(|&(lane, _)| codes != Some(lane))
                    .map(|(_, l)| l[3])
                    .sum();
                assert!(free_no_fft || replayed == 0, "{c:?} {owner:?}");
            }
        }
    }

    /// Display only (no measure, no FFT): take, READY, one pop of the channel that is on, release.
    #[test]
    fn a_display_only_plan_pops_once_and_releases() {
        let mut p = Plan::new(cfg(4000, [false, true], false, None)).unwrap();
        let mut steps = 0;
        walk_plan(&mut p, |_, step| {
            if let Step::Pop { lanes, .. } = step {
                assert_eq!(lanes.iter().flatten().collect::<Vec<_>>(), [&Ch2]);
            }
            steps += 1;
        });
        assert_eq!(steps, 2 + 1 + 1);
    }

    /// Abort at every position: Release if claimed, then Done.
    #[test]
    fn abort_at_every_step_releases_a_claimed_record() {
        let k8 = Some(FftTake { size: FftSize::K8, source: FftSource::Ch1 });
        let c = cfg(8192, [true, true], true, k8);
        let total = {
            let mut p = Plan::new(c).unwrap();
            let mut n = 0;
            walk_plan(&mut p, |_, _| n += 1);
            n
        };
        for at in 0..total {
            let mut p = Plan::new(c).unwrap();
            let mut claimed = false;
            for _ in 0..at {
                match p.current() {
                    Step::Take { .. } => claimed = true,
                    Step::Release => claimed = false,
                    _ => {}
                }
                p.done();
            }
            p.abort();
            if claimed {
                assert_eq!(p.current(), Step::Release, "abort at {at}");
                p.done();
            }
            assert_eq!(p.current(), Step::Done, "abort at {at}");
        }
    }

    #[test]
    fn plan_new_refuses_invalid_configs() {
        let k16 = Some(FftTake { size: FftSize::K16, source: FftSource::Ch1 });
        assert_eq!(
            Plan::new(cfg(8192, [true, true], false, k16)).err(),
            Some(Error::DepthBelowFft)
        );
        let k8 = Some(FftTake { size: FftSize::K8, source: FftSource::Ch2 });
        assert_eq!(Plan::new(cfg(8192, [true, false], false, k8)).err(), Some(Error::FftSourceOff));
    }

    /// overdue (deferred compute, mode 2 burst): the age of the last finished FFT run only; runs
    /// without a finished FFT (failed, or skipped for a decode read) add their time.
    #[test]
    fn fft_pacer_overdue_is_the_result_age() {
        let mut p = FftPacer::new();
        assert!(!p.overdue());
        for _ in 0..14 {
            p.ran(35, false);
        }
        assert!(!p.overdue());
        p.ran(35, false);
        assert!(p.overdue());
        p.ran(80, true);
        assert!(!p.overdue());
        p.ran(u32::MAX, false);
        p.ran(u32::MAX, false);
        p.ran(2, false); // wrapping_add would be back at 0 here
        assert!(p.overdue(), "saturating");
    }

    /// The FFT view goes off and on again (`FFT 0`, `FFT 1`): the on edge restarts the pacing (the
    /// age of the last FFT result is dropped); staying on or going off leaves the pacer as it is.
    #[test]
    fn fft_pacer_take_on_edge_restarts_the_age() {
        let mut p = FftPacer::new();
        p.take_switched(false, true);
        p.ran(600, false);
        p.take_switched(true, true);
        assert!(p.overdue(), "staying on keeps the age");
        p.take_switched(true, false);
        assert!(p.overdue(), "off: the pacer is left as it is (no loop run is paced)");
        p.take_switched(false, true);
        assert!(!p.overdue(), "not overdue after the on edge");
    }

    /// Every step of a plan, in order.
    fn steps(c: Config, setter: Option<fn(&mut Plan)>) -> Vec<Step> {
        let mut p = Plan::new(c).unwrap();
        let mut v = Vec::new();
        loop {
            let s = p.current();
            v.push(s);
            if s == Step::Done {
                return v;
            }
            p.done();
            if let (Some(set), 1) = (setter, v.len()) {
                set(&mut p);
            }
        }
    }

    fn decode_take(first: u32, len: u32, lane: Lane, live: bool) -> DecodeTake {
        DecodeTake { first, len, lane, live }
    }

    /// `decode: None` plans carry no Decode step; with `Some` every plan gains exactly 1 Take
    /// (re-window, right after the display pops) + 1 WaitReady + ceil(len / TIMING_CHUNK_POPS) Pops
    /// of <= 512 samples each, the other steps keep their order, and the plan still ends Release
    /// (once), Done.
    #[test]
    fn decode_read_adds_one_take() {
        let mut n = 0;
        for c in every_plan() {
            let plain = steps(c, None);
            assert!(
                !plain.iter().any(|s| matches!(
                    s,
                    Step::Take { purpose: Purpose::Decode, .. }
                        | Step::Pop { purpose: Purpose::Decode, .. }
                )),
                "{c:?}"
            );
            for (lane, len, live) in [
                (Ch1, 1200u32, true),
                (Ch2, 3000, false),
                (DecodePairs, 700, true),
                (Ch1, 20000, true),
                (Ch2, 20000, false),
            ] {
                let d = decode_take(100, len, lane, live);
                if !lane.on(c.ch_on) {
                    assert_eq!(
                        steps(Config { decode: Some(d), ..c }, None),
                        plain,
                        "lane off: {c:?}"
                    );
                    continue;
                }
                let want =
                    len.min(c.depth - 100).min(if live { LIVE_DECODE_MAX } else { u32::MAX });
                let with = steps(Config { decode: Some(d), ..c }, None);
                let pos = with
                    .iter()
                    .position(|s| matches!(s, Step::Take { purpose: Purpose::Decode, .. }))
                    .expect("decode take");
                assert_eq!(
                    with[pos],
                    Step::Take {
                        purpose: Purpose::Decode,
                        window: part_window(100, want),
                        read: 0,
                        rewindow: true
                    }
                );
                assert_eq!(with[pos + 1], Step::WaitReady);
                assert!(
                    matches!(with[pos - 1], Step::Pop { purpose: Purpose::Display, .. }),
                    "{c:?}"
                );
                let pops: Vec<(u32, u16)> = with
                    .iter()
                    .filter_map(|s| match *s {
                        Step::Pop { purpose: Purpose::Decode, lanes, first, count, .. } => {
                            assert_eq!(lanes, [Some(lane), None]);
                            Some((first, count))
                        }
                        _ => None,
                    })
                    .collect();
                assert_eq!(pops.len() as u32, want.div_ceil(u32::from(TIMING_CHUNK_POPS)), "{c:?}");
                assert!(pops.iter().all(|&(_, k)| k > 0 && k <= TIMING_CHUNK_POPS));
                assert_eq!(pops.iter().map(|&(_, k)| u32::from(k)).sum::<u32>(), want);
                assert!(
                    pops.iter()
                        .enumerate()
                        .all(|(i, &(f, _))| f == i as u32 * u32::from(TIMING_CHUNK_POPS))
                );
                assert_eq!(with.len(), plain.len() + 2 + pops.len(), "{c:?}");
                // the other steps, in order
                let others: Vec<Step> = with
                    .iter()
                    .enumerate()
                    .filter(|&(i, s)| {
                        i != pos
                            && i != pos + 1
                            && !matches!(s, Step::Pop { purpose: Purpose::Decode, .. })
                    })
                    .map(|(_, s)| *s)
                    .collect();
                assert_eq!(others, plain, "{c:?}");
                assert_eq!(with.iter().filter(|s| **s == Step::Release).count(), 1);
                n += 1;
            }
        }
        assert!(n > 300, "{n}");
    }

    /// The cached take list equals a fresh `takes()` and every step equals the step of the fresh
    /// list after each mutator (`new`, `set_display_read`, `done`, `set_partial`, `abort`) over the
    /// plan matrix (measure / Math, FFT, decode, the display take with and without a paired PASS
    /// read, roll and cut valid parts set before, at and after the display take's READY).
    #[test]
    fn cached_take_list_is_never_stale() {
        fn same(p: &Walked) {
            let (fresh, n) = p.takes();
            assert_eq!(p.take_list(), &fresh[..n], "{:?}", p.cfg);
            if !p.aborted {
                assert_eq!(p.current(), p.step_in(&fresh[..n], p.pos), "{:?} pos {}", p.cfg, p.pos);
            }
        }
        let acq = |depth: u32| {
            let depth = crate::acq::Depth::ALL.into_iter().find(|d| d.samples() == depth).unwrap();
            Acq {
                tb: Tb::Ms100,
                depth,
                ch_on: [true, true],
                mode: AcqMode::Sample,
                split: 0,
                seg_choice: 0,
                lp: 0,
            }
        };
        let mut n = 0u32;
        let mut changed = 0u32;
        let mut read_taken = 0u32;
        for c in every_plan() {
            for measure_math in [false, true] {
                // without both channels on there is no Math lane: the plan is the one without
                if measure_math && c.ch_on != [true, true] {
                    continue;
                }
                let mut ffts = vec![c.fft];
                if measure_math {
                    ffts.extend(c.fft.map(|f| Some(FftTake { source: FftSource::Math, ..f })));
                }
                for (fft, decode) in ffts.into_iter().flat_map(|f| {
                    [
                        None,
                        Some(decode_take(0, 65536, Ch1, false)),
                        Some(decode_take(10, 9000, DecodePairs, true)),
                    ]
                    .map(|d| (f, d))
                }) {
                    let c = Config { measure_math, fft, decode, ..c };
                    let Ok(fresh) = Plan::new(c) else { continue };
                    let Some(a) = crate::acq::Depth::ALL
                        .iter()
                        .any(|d| d.samples() == c.depth)
                        .then(|| acq(c.depth))
                    else {
                        continue;
                    };
                    // (set at pos, the setter): roll take lens and cut parts at pos 0, 1 (the
                    // display READY) and 3 (ignored)
                    for set_at in [0u32, 1, 3] {
                        for set in 0..5u8 {
                            for (abort_at, paired) in [None, Some(2u32), Some(5)]
                                .into_iter()
                                .flat_map(|at| [(at, false), (at, true)])
                            {
                                let mut p = Walked::new(fresh);
                                same(&p);
                                if paired {
                                    let own = p.display_take();
                                    let read = Window::new(Mode::Pass, own.first() - 256, 3256);
                                    p.set_display_read(read);
                                    read_taken += u32::from(p.display_take() != own);
                                    same(&p);
                                }
                                let mut pos = 0;
                                loop {
                                    if pos == set_at {
                                        let before = p.take_list().to_vec();
                                        match set {
                                            0 => p.set_partial(
                                                &a,
                                                crate::setup::Partial::Roll { take_len: 0 },
                                            ),
                                            1 => p.set_partial(
                                                &a,
                                                crate::setup::Partial::Roll { take_len: 3000 },
                                            ),
                                            2 => p.set_partial(&a, cut_part(&a, 100, 7)),
                                            3 => p.set_partial(&a, cut_part(&a, 0xFFFF, 0)),
                                            _ => p.set_partial(
                                                &a,
                                                crate::setup::Partial::Roll { take_len: 0xFFFF },
                                            ),
                                        }
                                        changed += u32::from(p.take_list() != &before[..]);
                                        same(&p);
                                    }
                                    if abort_at == Some(pos) {
                                        p.abort();
                                        same(&p);
                                    }
                                    if p.current() == Step::Done {
                                        break;
                                    }
                                    assert!(pos <= 4000, "{:?}: no Done", p.cfg);
                                    p.done();
                                    pos += 1;
                                    same(&p);
                                    n += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(
            n > 10_000 && changed > 0 && read_taken > 0,
            "n {n} changed {changed} read_taken {read_taken}"
        );
    }

    /// The take list holds every combination (capacity 8): measure (channels or Math), FFT 8K /
    /// 16K, deferred / busy arena and a decode read.
    #[test]
    fn take_list_fits_with_decode() {
        let mut most = 0;
        for c in every_plan() {
            for measure_math in [false, true] {
                // without both channels on there is no Math lane: the plan is the one without
                if measure_math && c.ch_on != [true, true] {
                    continue;
                }
                let mut ffts = vec![c.fft];
                if measure_math {
                    ffts.extend(c.fft.map(|f| Some(FftTake { source: FftSource::Math, ..f })));
                }
                for (fft, decode) in ffts.into_iter().flat_map(|f| {
                    [
                        None,
                        Some(decode_take(0, 65536, Ch1, false)),
                        Some(decode_take(10, 9000, DecodePairs, true)),
                    ]
                    .map(|d| (f, d))
                }) {
                    let c = Config { measure_math, fft, decode, ..c };
                    let Ok(p) = Plan::new(c) else { continue };
                    let (_, n) = p.takes();
                    assert!(n <= 8, "{c:?}");
                    most = most.max(n);
                }
            }
        }
        assert_eq!(most, 7, "worst case 6 + the decode read");
    }

    /// The decode read follows the valid part of a roll / cut record (start shifted: `decode_skip`)
    /// and RUN's LIVE_DECODE_MAX; held reads the whole window; a pair read needs both channels.
    #[test]
    fn decode_read_clipped() {
        let c = |decode| Config { decode: Some(decode), ..cfg(65536, [true, true], false, None) };
        let take = |c: Config, set: Option<fn(&mut Plan)>| {
            steps(c, set).into_iter().find_map(|s| match s {
                Step::Take { purpose: Purpose::Decode, window, .. } => Some(window),
                _ => None,
            })
        };
        assert_eq!(
            take(c(decode_take(1000, 30000, Ch1, true)), None),
            Some(part_window(1000, LIVE_DECODE_MAX))
        );
        assert_eq!(
            take(c(decode_take(1000, 30000, Ch1, false)), None),
            Some(part_window(1000, 30000))
        );
        assert_eq!(
            take(c(decode_take(65000, 30000, Ch2, false)), None),
            Some(part_window(65000, 536))
        );
        // a written part [40000, 50000): the window from 30000 starts at 40000 (10000 skipped),
        // ends at 50000
        let part: fn(&mut Plan) = |p| p.set_valid(Samples { lo: 40000, hi: 50000 });
        assert_eq!(
            take(c(decode_take(30000, 30000, Ch1, false)), Some(part)),
            Some(part_window(40000, 10000))
        );
        let mut p = Plan::new(c(decode_take(30000, 30000, Ch1, true))).unwrap();
        p.done();
        part(&mut p);
        assert_eq!((p.decode_skip(), p.decode_len(), p.decodes()), (10000, LIVE_DECODE_MAX, true));
        // a window outside the written part: no decode read
        assert_eq!(take(c(decode_take(100, 1000, Ch1, false)), Some(part)), None);
        // but one Pop of no points behind the display, which ends the decode
        let mut p = Plan::new(c(decode_take(100, 1000, Ch1, false))).unwrap();
        p.done();
        part(&mut p);
        let mut decode = Vec::new();
        walk_plan(&mut p, |_, step| {
            if matches!(step, Step::Pop { purpose: Purpose::Decode, .. }) {
                decode.push(step);
            }
        });
        let (lanes, purpose) = ([Some(Ch1), None], Purpose::Decode);
        assert_eq!(decode, [Step::Pop { purpose, lanes, first: 0, count: 0, read: 0 }]);
        // pairs need both channels; one lane needs its own
        let one = |lane, ch_on| {
            Plan::new(Config {
                decode: Some(decode_take(0, 1000, lane, true)),
                ..cfg(4000, ch_on, true, None)
            })
            .unwrap()
            .decodes()
        };
        assert_eq!(
            [
                one(DecodePairs, [true, false]),
                one(DecodePairs, [true, true]),
                one(Ch2, [true, false]),
                one(Ch2, [false, true])
            ],
            [false, true, false, true]
        );
    }

    /// The K16 measure thinning rule (`renew_slot`): only slots measured and >= MEAS_RENEW_MS old,
    /// the oldest first, a tie to the lower slot.
    #[test]
    fn the_lane_with_the_oldest_value_is_renewed_when_due() {
        let m = u32::MAX;
        assert_eq!(renew_slot([true, true, false], [499, 499, m]), None);
        assert_eq!(renew_slot([true, true, false], [500, 499, m]), Some(0));
        assert_eq!(renew_slot([true, true, false], [499, 500, m]), Some(1));
        assert_eq!(renew_slot([true, true, false], [600, 700, m]), Some(1));
        assert_eq!(renew_slot([true, true, false], [m, m, m]), Some(0));
        assert_eq!(renew_slot([true, true, false], [0, m, m]), Some(1));
        assert_eq!(renew_slot([false, true, false], [m, 0, m]), None);
        assert_eq!(renew_slot([true, false, false], [m, m, m]), Some(0));
        assert_eq!(renew_slot([false, true, false], [m, 500, m]), Some(1));
        assert_eq!(renew_slot([false, false, false], [m, m, m]), None);
    }

    /// The take list of an FFT run with `due` the one lane measured (`Plan::takes`).
    fn due_lane_takes(k8: bool, due: Option<Lane>, fft_lane: Lane) -> &'static [(ReadFor, Read)] {
        use ReadFor::{Display, Fft, MeasureChannels as Measure};
        match (k8, due) {
            (false, None) => &[(Display, Read::First), (Fft, Read::First), (Fft, Read::Second)],
            (false, Some(l)) if l == fft_lane => &[
                (Display, Read::First),
                (Fft, Read::First),
                (Measure, Read::Second),
                (Fft, Read::Second),
            ],
            (false, Some(_)) => &[
                (Display, Read::First),
                (Measure, Read::First),
                (Measure, Read::Second),
                (Fft, Read::First),
                (Fft, Read::Second),
            ],
            (true, None) => &[(Display, Read::First), (Fft, Read::First)],
            (true, Some(l)) if l == fft_lane => &[
                (Display, Read::First),
                (Fft, Read::First),
                (Measure, Read::Replay),
                (Fft, Read::LateCompute),
            ],
            (true, Some(_)) => &[
                (Display, Read::First),
                (Measure, Read::First),
                (Measure, Read::Second),
                (Fft, Read::First),
            ],
        }
    }

    /// An FFT run (8K and 16K) carries the measure takes of at most one lane, the due one; none due
    /// = no measure take (Plan::takes: Display + the FFT reads); the FFT lane not measured = no
    /// shared levels pops. 16K: the FFT lane's levels ride on FFT read 0, Timing is read 1 after
    /// it. 8K: the FFT lane due = levels on FFT read 0, Timing replayed from the FFT input codes
    /// (`fft_codes_lane`), the compute behind it (LateCompute); the other lane due = its own two
    /// reads. Without `meas_age` and with a skipped FFT (cut record) the list is the unthinned one.
    #[test]
    #[expect(
        clippy::unnecessary_literal_unwrap,
        reason = "the test unwraps the value it built one line above on purpose, to keep the assertion in the form of the production call"
    )]
    fn fft_run_measures_one_due_lane() {
        use ReadFor::{Fft, MeasureChannels as Measure};
        let m = u32::MAX;
        for (size, depth, short) in [(FftSize::K8, 8192, 4000), (FftSize::K16, 16384, 8000)] {
            let k8 = size == FftSize::K8;
            for src in [FftSource::Ch1, FftSource::Ch2] {
                let fft = Some(FftTake { size, source: src });
                let fft_lane = fft.unwrap().lane();
                let c = |age: Option<[u32; 3]>| Config {
                    meas_age: age,
                    ..cfg(depth, [true, true], true, fft)
                };
                // no thinning (meas_age None): both lanes; 8K: the FFT lane replays the FFT input
                // codes
                let full = Plan::new(c(None)).unwrap();
                assert!(full.measured(Ch1) && full.measured(Ch2));
                let (_, full_n) = full.takes();
                if k8 {
                    assert_eq!(full.fft_codes_lane(), Some(fft_lane));
                }
                for (age, due) in [
                    ([m, m, m], Some(Ch1)),
                    ([0, m, m], Some(Ch2)),
                    ([600, 700, m], Some(Ch2)),
                    ([700, 600, m], Some(Ch1)),
                    ([499, 0, m], None),
                    ([0, 0, m], None),
                ] {
                    let p = Plan::new(c(Some(age))).unwrap();
                    let (list, n) = p.takes();
                    let list = &list[..n];
                    let measure_lanes: Vec<Lane> = list
                        .iter()
                        .filter(|t| t.0 == Measure)
                        .flat_map(|&(_, r)| p.lanes(Measure, r).into_iter().flatten())
                        .collect();
                    assert!(
                        measure_lanes.iter().all(|&l| Some(l) == due),
                        "{size:?} {src:?} {age:?} {measure_lanes:?}"
                    );
                    for (slot, lane) in [(0, Ch1), (1, Ch2)] {
                        assert_eq!(p.measured(lane), due == Some(lane), "{src:?} {age:?}");
                        assert_eq!(
                            (p.measure_renews(slot), p.measure_kept(slot)),
                            (due == Some(lane), due != Some(lane))
                        );
                    }
                    // the FFT lane due: levels from the FFT pops (8K: and the Timing replay of the
                    // FFT input codes)
                    let fft_due = due.filter(|&l| l == fft_lane);
                    assert_eq!(p.levels_lane(), fft_due, "{size:?} {src:?} {age:?}");
                    if k8 {
                        assert_eq!(p.fft_codes_lane(), fft_due, "{src:?} {age:?}");
                        assert_eq!(p.replays_fft_codes(fft_lane), due == Some(fft_lane));
                        assert!(!p.replays_fft_codes(Lane::channel(!src.ch2())));
                    }
                    // the FFT reads: 16K read 0 shared or own, then 1; 8K read 0, behind the codes
                    // replay its compute steps are the LateCompute entry
                    let ffts: Vec<Read> = list.iter().filter(|t| t.0 == Fft).map(|t| t.1).collect();
                    let want_ffts = match (k8, fft_due.is_some()) {
                        (false, _) => vec![Read::First, Read::Second],
                        (true, true) => vec![Read::First, Read::LateCompute],
                        (true, false) => vec![Read::First],
                    };
                    assert_eq!(ffts, want_ffts, "{size:?} {src:?} {age:?}");
                    // the due lane's takes
                    let want = due_lane_takes(k8, due, fft_lane);
                    assert_eq!(list, want, "{size:?} {src:?} {age:?}");
                    // measure pops: 16K the FFT lane due = one read, 8K none of its own (FFT pops +
                    // replay); the other lane = two reads, none due = 0
                    let (pops, _, _) = run(&mut Plan::new(c(Some(age))).unwrap());
                    let own = due.map_or(0, |l| match (l == fft_lane, k8) {
                        (true, false) => 1,
                        (true, true) => 0,
                        (false, _) => 2,
                    });
                    assert_eq!(
                        pops[Purpose::Measure as usize],
                        own * depth,
                        "{size:?} {src:?} {age:?}"
                    );
                    if k8 {
                        assert_eq!(pops[Purpose::Fft as usize], 8192, "{src:?} {age:?}");
                    }
                }
                // the unthinned 8K plan measures both: its list holds the other lane's reads too
                if k8 {
                    assert!(full_n > 4);
                }
                // a skipped FFT take (cut record, fewer than N valid samples): both lanes
                let mut cut = Plan::new(Config {
                    meas_age: Some([0, 0, m]),
                    ..cfg(32768, [true, true], true, fft)
                })
                .unwrap();
                cut.set_valid(Samples::whole(short));
                assert!(cut.fft_skipped_n().is_some() && cut.measured(Ch1) && cut.measured(Ch2));
            }
        }
    }

    fn math_source(depth: u32, fft: Option<FftTake>, age: [u32; 3]) -> Plan {
        Plan::new(Config {
            measure_math: true,
            meas_age: Some(age),
            ..cfg(depth, [true, true], true, fft)
        })
        .unwrap()
    }

    /// With a Math source an FFT run measures the one of the three lanes that is due (on a tie CH1,
    /// CH2, Math).
    #[test]
    fn fft_run_of_a_math_source_measures_one_due_lane() {
        let m = u32::MAX;
        for size in [FftSize::K8, FftSize::K16] {
            let fft = Some(FftTake { size, source: FftSource::Ch1 });
            for (age, due) in [
                ([m, m, m], Some(Ch1)),
                ([m, m, 0], Some(Ch1)),
                ([0, m, 0], Some(Ch2)),
                ([500, 600, 550], Some(Ch2)),
                ([500, 500, 500], Some(Ch1)),
                ([0, 500, 500], Some(Ch2)),
                ([0, 0, 500], Some(Lane::Math)),
                ([499, 499, 499], None),
            ] {
                let p = math_source(u32::from(size.n()), fft, age);
                for lane in Lane::MEASURED {
                    let slot = lane.slot() as u8;
                    assert_eq!(p.measured(lane), due == Some(lane), "{size:?} {age:?} {lane:?}");
                    assert_eq!(
                        (p.measure_renews(slot), p.measure_kept(slot)),
                        (due == Some(lane), due != Some(lane))
                    );
                }
            }
        }
    }

    /// Without an FFT a Math source is measured in every run, and in the same run the channels that
    /// are on when one of them is due. Math is through with the arena before the channels are read.
    #[test]
    fn math_source_measures_the_due_channels_too() {
        use ReadFor::{Display, MeasureChannels, MeasureMath};
        let m = u32::MAX;
        for (depth, timing) in [(4096, Read::Replay), (8192, Read::Replay), (32768, Read::Second)] {
            let math = [(Display, Read::First), (MeasureMath, Read::First), (MeasureMath, timing)];
            let channels = [(MeasureChannels, Read::First), (MeasureChannels, timing)];
            for (age, due) in [
                ([m, m, m], true),
                ([500, 0, 0], true),
                ([0, 500, 0], true),
                ([499, 499, m], false),
                ([0, 0, 0], false),
            ] {
                let p = math_source(depth, None, age);
                let want = if due { [&math[..], &channels].concat() } else { math.to_vec() };
                let (list, n) = p.takes();
                assert_eq!(list[..n], want, "{depth} {age:?}");
                assert_eq!(
                    [0, 1, 2].map(|s| (p.measure_renews(s), p.measure_kept(s))),
                    [(due, !due), (due, !due), (true, false)]
                );
            }
        }
        let one = Plan::new(Config {
            measure_math: true,
            meas_age: Some([m; 3]),
            ..cfg(8192, [false, true], true, None)
        })
        .unwrap();
        assert_eq!(Lane::MEASURED.map(|l| one.measured(l)), [false, true, false]);
        assert!(!one.measure_kept(0) && !one.measure_kept(2));
    }

    /// The FIFO points a run pops for its measure: a Math source costs one lane, the due channels
    /// beside it the same as a channel source.
    #[test]
    fn points_of_a_math_source_with_and_without_the_channels() {
        let measure = |mut p: Plan| run(&mut p).0[Purpose::Measure as usize];
        for (depth, reads) in [(8192, 1), (32768, 2)] {
            let channels = Plan::new(cfg(depth, [true, true], true, None)).unwrap();
            assert_eq!(measure(channels), 2 * reads * depth);
            assert_eq!(measure(math_source(depth, None, [0; 3])), reads * depth);
            assert_eq!(measure(math_source(depth, None, [500; 3])), 3 * reads * depth);
        }
    }

    /// No-FFT runs of a channel source keep their take list and steps whatever `meas_age` holds (an
    /// FFT run, K8 too, is thinned; a skipped FFT take is not).
    #[test]
    fn meas_age_leaves_no_fft_unchanged() {
        let m = u32::MAX;
        for depth in [4000, 8192, 16384, 32768, 65536] {
            for ch_on in [[true, true], [true, false], [false, true]] {
                for arena_busy in [false, true] {
                    let c = Config { arena_busy, ..cfg(depth, ch_on, true, None) };
                    let plain = steps(c, None);
                    for age in [[0, 0], [m, m], [499, 0], [0, m], [600, 700]] {
                        let age = [age[0], age[1], m];
                        assert_eq!(
                            steps(Config { meas_age: Some(age), ..c }, None),
                            plain,
                            "{c:?} {age:?}"
                        );
                    }
                }
            }
        }
    }

    /// Over a K16 loop the lanes take turns (one per run at most) and each lane's value is renewed
    /// inside 1 s, at a run time of 79.6 ms without a measure plus the time of its takes.
    #[test]
    fn k16_lanes_take_turns() {
        let k16 = Some(FftTake { size: FftSize::K16, source: FftSource::Ch1 });
        let mut renewed: [Option<u32>; 2] = [None; 2];
        let (mut ms, mut last_slot, mut renews) = (0u32, None, [0u32; 2]);
        let mut gaps = [0u32; 2];
        for _ in 0..200 {
            let age = renewed.map(|t| t.map_or(u32::MAX, |t| ms - t));
            let p = Plan::new(Config {
                meas_age: Some([age[0], age[1], u32::MAX]),
                ..cfg(16384, [true, true], true, k16)
            })
            .unwrap();
            let due: Vec<u8> = (0..2).filter(|&s| p.measure_renews(s)).collect();
            assert!(due.len() <= 1);
            ms += 80 + 20 * due.len() as u32;
            if let Some(&s) = due.first() {
                // turns: never the same slot twice in a row while the other is measured
                assert_ne!(last_slot, Some(s), "{ms}");
                if let Some(t) = renewed[s as usize] {
                    gaps[s as usize] = gaps[s as usize].max(ms - t);
                }
                renewed[s as usize] = Some(ms);
                last_slot = Some(s);
                renews[s as usize] += 1;
            }
        }
        assert!(renews[0] >= 25 && renews[1] >= 25, "{renews:?}");
        assert!(gaps.iter().all(|&g| (500..1000).contains(&g)), "{gaps:?}");
    }
}
