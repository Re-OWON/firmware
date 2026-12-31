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
/// step). An INTERP window's paired read (lead <= 256, source < window::COLS + 15) and the
/// unpaired reads (<= take_window) stay one Pop per lane.
pub const DISPLAY_CHUNK_POPS: u16 = TIMING_CHUNK_POPS;
const _: () = assert!(DISPLAY_CHUNK_POPS % 2 == 0);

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
mod walk;

pub use lanes::{
    ComputeStep, Config, DecodeTake, FFT_COMPUTE_STEPS, FftSize, FftSource, FftTake,
    LIVE_DECODE_MAX, Lane, MEAS_RENEW_MS, fft_take_of, fft_take_size, renew_slot,
};
use lanes::{Read, ReadFor};
pub use pacer::{DeferMode, FftPacer};
pub use steps::{Error, Owner, Purpose, Step, arena_owner, part_window, record_window};
use walk::Cursor;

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
///  4. FFT: N consecutive samples of the source lane from `Plan::fft_start` on: 8K = one read
///     straight into the 16 KB arena (DMA: x[2k] / x[2k+1] land as re / im of complex point k); 16K
///     = two reads of the held record: read 0 folds the windowed halves into the arena
///     (`fft_mcu::fold2_add`) and runs the 8K real path (the even bins), read 1 accumulates the
///     radix-4 decimation-in-frequency first stage of the bins 4k + 1 (`fft_mcu::dif4_add`,
///     windowed; 4k + 3 by conjugate symmetry), then its 4096-point FFT;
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

    /// CMD_TAKE is written and the release is not.
    pub fn claimed(&self) -> bool {
        self.claimed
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

    /// First sample of the FFT's: they lie around the middle of the display window, moved into the
    /// written part. A record as long as the FFT, the one a running FFT view takes
    /// (`focus::fft_depth`), leaves one place for them. Even, so that a PEAK pair stays whole,
    /// except at an odd end of the written part. 0 without an FFT take.
    pub fn fft_start(&self) -> u32 {
        let Some(f) = self.fft() else { return 0 };
        let samples = f.samples(self.cfg.depth);
        let first = self.valid_start();
        // `one_short`: the take may be one sample longer than the written part
        let last = (first + self.valid()).saturating_sub(samples);
        let window = &self.cfg.display;
        let middle = (window.first() + window.half_span() as i32).max(0) as u32;
        (middle.saturating_sub(samples / 2) & !1).min(last).max(first)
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
    #[inline(never)]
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
}

#[cfg(test)]
mod tests {
    mod decode;
    mod display;
    mod lanes;
    mod partial;
    mod renew;
    mod walk;

    use super::*;
    use crate::acq::AcqMode;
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
}
