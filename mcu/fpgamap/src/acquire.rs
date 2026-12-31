//! Acquisition owner on the interface v3 FPGA image: the image gate of a start, the start sequence
//! with the capture phase of the loaded configuration (`phase::Choice`), the RUN/STOP state
//! (`RunState`) with the screenshot hold, the record generation (`RecordView`), the trigger
//! readings. Generic over `Bus`; the firmware parts of a start (the internal-flash calibration
//! record, the stored phase of the settings, the read-out arbiter static, the watchdog kick, the
//! DWT scan time base) come through `StartPort`. The firmware's `acquire::Acquire` = this engine +
//! its port (generator trim and live setting, self-cal correction, stored phase).
use crate::adc_side::{BoardAdcDown, PHASE_STEPPER};
use crate::phase::{self, Choice, ScanHost};
use crate::{Bus, image, regs};
use scope_core::acq::{Height, Hyst};
use scope_core::channel::ChannelId;
use scope_core::fe::{Cal, Fe};
use scope_core::meas_stream::Rail;
use scope_core::phase::{CapPhase, PhaseKey, Stored};
use scope_core::readout::{Holder, ReadOut};
use scope_core::record_view::{RecordSetup, RecordView};
use scope_core::setup::Setup;
use scope_core::timebase::Tb;

mod cold;
pub use cold::STOP_WAIT_MS;

/// RUN/STOP state of the started acquisition with the screenshot hold (Save -> Image stops a
/// running recorder for the read-back; `shot_release` resumes it). Every `start` -> `Running`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RunState {
    /// Running (the RUN/STOP key not pressed since the last start or resume).
    Running,
    /// Running for the user (top bar), the recorder stopped by a screenshot: `shot_release` resumes
    /// it.
    ShotHold,
    /// RUN/STOP pressed on a running deep record: it records on until `Acquire::finish_stop` writes
    /// the stop, and counts as running until then. `since_ms` = the first pass after the key, the
    /// low 16 bits of its ms.
    Stopping { since_ms: Option<u16> },
    /// Stopped by the RUN/STOP key. `shot` = pressed while a screenshot held the recorder and that
    /// screenshot is not yet released: a RUN/STOP resume before the release returns to `ShotHold`
    /// without a write (the release resumes once).
    Stopped { shot: bool },
}

impl RunState {
    pub fn stopped(self) -> bool {
        matches!(self, RunState::Stopped { .. })
    }
    /// The recorder runs, for the user and in fact.
    fn records(self) -> bool {
        matches!(self, RunState::Running | RunState::Stopping { .. })
    }
}

/// Result of `Acquire::start`.
pub enum Outcome {
    /// Not the image of this fw's register map, or no image answers (read image id 0xBE, map_rev
    /// 0x04 of image::Loaded): nothing written.
    NotClean {
        id: u16,
        map_rev: u16,
    },
    /// The calibration record did not parse (`StartPort::cal`): nothing written.
    NoCal,
    /// The capture phase needs its scan of several seconds (`Acquire::pause_before_scan`): without
    /// a stored phase to check nothing is written; the acquisition of a check that glitched is
    /// stopped. The next start scans.
    ScanDue,
    Started,
    /// The ADC sends no samples (`StartPort::adc_down`), a record would hold a level that is none:
    /// nothing written.
    AdcDown(BoardAdcDown),
}

/// The firmware side of a start.
pub trait StartPort {
    /// The calibration in use (master record with the self-cal correction for the 20 MHz limit
    /// state `bw_limit` per channel, Setup::bw_limit); None = it does not parse (Outcome::NoCal).
    fn cal(&self, bw_limit: [bool; 2]) -> Option<Cal>;
    /// The stored phase's use for configuration `key` (fw: settings::stored_phase_for).
    fn stored(&self, key: PhaseKey) -> Stored;
    /// The read-out arbiter: a pending phase choice claims it (Holder::Scan).
    fn readout(&self) -> &ReadOut;
    /// The scan's watchdog kick, time base and log.
    fn host(&self) -> &dyn ScanHost;
    /// Why the ADC of the board sends no samples (`AdcSide::down`); None = it does.
    fn adc_down(&self) -> Option<BoardAdcDown>;
}

/// The FPGA running trigger mean of channel `ch` (TRIG_MEAN_CH, ADC codes): signed 8.8 fixed point
/// read as its integer part (floor).
pub fn trig_mean<B: Bus>(bus: &mut B, ch: ChannelId) -> i8 {
    (bus.read_signed(regs::TRIG_MEAN_CH[ch.index()]) >> 8) as i8
}

/// The segment facts of a segmented record (`Acquire::segment_view`): the SCPI COUNt / INDex / TIME
/// rows and the menu's "Seg k/N" readout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SegmentView {
    /// Finished segments (0x1C SEG_COUNT).
    pub count: u8,
    /// The segment shown.
    pub index: u8,
    /// Its trigger time after segment 0's, in core clocks; 0 unless held with `count` > 0.
    pub time_clocks: u64,
}

/// Acquisition owner (fw: inside `acquire::Acquire`, main loop only).
pub struct Acquire {
    /// The front-end words of the last front_end() write (start): console `FE?`.
    last_fe: Option<Fe>,
    /// Running trigger means per channel (ADC codes, FPGA TRIG_MEAN_CH1 / _CH2, signed 8.8 fixed
    /// point read as its high byte = floor; over 2^25 clocks, over 2^22 for 0.4 s after a change
    /// of the front end, so up to 2^26 clocks old): the AC trigger level
    /// reference. Read by read_trig_means() every measure period.
    trig_mean: [i8; 2],
    /// The means of both channels the FPGA thresholds were placed for (start, follow_trig).
    placed_means: [i16; 2],
    /// The height that the records of each channel show (`see_heights`); it stays over a start.
    heights: [Option<Height>; 2],
    /// Trigger Force asked for the next record of this generation: a lower height in it counts at
    /// once (`see_heights`).
    forced: bool,
    /// The hysteresis of the source channel the FPGA thresholds were placed with.
    placed_hyst: Hyst,
    triggered: bool,
    /// TakeRunner checks: record generation, bumped by every start(), RUN/STOP press and screenshot
    /// stop / resume (shot_hold / shot_release): results computed from a held record (take_run.rs)
    /// belong to it only while this is unchanged (a RUN -> STOP with the same setup holds a new
    /// record).
    record_gen: u32,
    /// Of these, the ones `view` counted since the record was new (`RecordView::view_steps`).
    view_steps: u32,
    run: RunState,
    /// Capture phase of the loaded FPGA configuration (phase::Choice: chosen at the first start()
    /// after a configuration).
    choice: Choice,
    /// The configuration the current phase was chosen on (console PHASE?), None before the first
    /// choice.
    loaded: Option<PhaseKey>,
    /// A clean scan's phase with its configuration, not yet taken for the settings (take_scan).
    scanned: Option<CapPhase>,
    /// The segment `select_segment` chose (SEG_SEL is write-only), None after any other bump of the
    /// record generation (start, stop, resume, shot: SEG_SEL is the newest finished segment then).
    seg_pick: Option<u8>,
    /// The split of the record the FPGA holds or records (`RecordView::split`): set by a start and
    /// by the resume that arms.
    split: i16,
    /// The time base the held record is looked at with (`RecordView::view`): set by `view`, None
    /// again with the next start or resume.
    view: Option<Tb>,
    /// The split of the record shape (PRE / POST) a RUN/STOP inside a screenshot save wrote without
    /// an arm; None = the registers hold the shape of `split`. The next arm (`shot_release`, a
    /// RUN/STOP resume) makes it `split`.
    written_split: Option<i16>,
    /// Segments of the sequence a screenshot stopped (1 = none): the release resumes it with
    /// SEG_SEL at the newest of the new one.
    shot_segments: u8,
    /// The analog side moves after the last change that a start wrote; the started acquisition may
    /// wait for it. It stays over a STOP or a screenshot: the resume runs on without trigger events
    /// until `arm_settled`.
    settling: Option<cold::Settling>,
    /// What the records of the started acquisition are made with, None before the first start and
    /// from a phase scan to the next start.
    started: Option<RecordSetup>,
    /// The same of the newest finished record (`record_finished`).
    finished: Option<RecordSetup>,
}

impl Acquire {
    pub const fn new() -> Self {
        Acquire {
            last_fe: None,
            trig_mean: [0; 2],
            placed_means: [0; 2],
            heights: [None; 2],
            forced: false,
            placed_hyst: Hyst { codes: 0, past: 0 },
            triggered: false,
            record_gen: 0,
            view_steps: 0,
            run: RunState::Running,
            choice: Choice::new(),
            loaded: None,
            scanned: None,
            seg_pick: None,
            split: 0,
            view: None,
            written_split: None,
            shot_segments: 1,
            settling: None,
            started: None,
            finished: None,
        }
    }

    /// A new record generation; it ends the segment pick and the wait for a forced record.
    fn bump_gen(&mut self) {
        self.record_gen = self.record_gen.wrapping_add(1);
        self.view_steps = 0;
        self.seg_pick = None;
        self.forced = false;
    }

    /// The gain row (signed 12 bit, `Fe::gain` as `fe::write_fe` writes it) of each ADC group of
    /// the last start, 1024 before any: the gains in force for the record shown, which a later
    /// setting changes only by a new start.
    pub fn ets_gain(&self) -> [i16; 2] {
        self.last_fe.as_ref().map_or([1024; 2], |fe| fe.gain.map(|g| ((g << 4) as i16) >> 4))
    }

    /// The RUN/STOP state and the record generation as a copy (see `RecordView`).
    pub fn record(&self) -> RecordView {
        RecordView {
            stopped: self.run.stopped(),
            shot_hold: self.run == RunState::ShotHold,
            gen: self.record_gen,
            gain: self.ets_gain(),
            rail: self.last_fe.as_ref().map_or(Rail::HIGHEST, Rail::of),
            hyst: self.placed_hyst,
            split: self.split,
            view: self.view,
            view_steps: self.view_steps,
            other_setup: self.finished != self.started,
        }
    }

    /// The events show a finished record (`EventCounts::poll`): it is one of the started
    /// acquisition, because `start` cleared the event.
    pub fn record_finished(&mut self) {
        self.finished = self.started;
    }

    /// The split of the acquisition that a resume arms.
    fn set_split(&mut self, split: i16) {
        self.split = split;
        if let Some(started) = &mut self.started {
            started.split = split;
        }
    }

    /// The front-end words of the last start (console `FE?`), None before the first.
    pub fn last_fe(&self) -> Option<&Fe> {
        self.last_fe.as_ref()
    }

    pub fn run_state(&self) -> RunState {
        self.run
    }

    /// True while the started acquisition is held by the RUN/STOP key.
    pub fn is_stopped(&self) -> bool {
        self.run.stopped()
    }

    /// The analog side moves: `arm_settled` is due in every pass (not in a STOP, which keeps the
    /// wait of its acquisition for the next RUN).
    pub fn is_settling(&self) -> bool {
        self.settling.is_some_and(|s| !s.holds_trigger() || self.run.records())
    }

    /// Write `setup` and start the acquisition if the image of this map is loaded. A fresh
    /// configuration chooses its phase first (phase::Choice::chosen).
    pub fn start<B: Bus, P: StartPort + ?Sized>(
        &mut self,
        bus: &mut B,
        port: &P,
        setup: &Setup,
    ) -> Outcome {
        self.bump_gen();
        let before = (self.starts_from_stop(bus), self.settling.take());
        let gate = match start_gate(&mut *bus, port, setup) {
            Ok(gate) => gate,
            Err(refused) => {
                // A forced scan (rescan_phase) is spent by this start even if it returns early:
                // no pending scan for a later start().
                self.choice.drop_forced_scan();
                return refused;
            }
        };
        let p = match self.choose_phase(bus, port, setup, &gate) {
            Ok(p) => p,
            Err(paused) => return paused,
        };
        if let (Some(phase), Some(key)) = (self.choice.take_scanned(), self.loaded) {
            self.scanned = Some(CapPhase { key, phase });
        }
        self.placed_means = self.means();
        self.end_records(bus);
        self.write_start(bus, &gate.cal, setup, port.host(), before);
        self.split = setup.acq().split_i16();
        self.started = Some(RecordSetup::of(setup, self.split));
        self.view = None;
        self.written_split = None;
        if let Some(p) = p {
            phase::apply(&mut *bus, p);
        }
        // a restart runs a new acquisition: nothing for shot_release to resume
        self.run = RunState::Running;
        Outcome::Started
    }

    /// The phase of the loaded configuration: the chosen one, or a new choice. A pending choice
    /// (fresh configuration, forced scan) reads records: it claims the read-out (Holder::Scan)
    /// around the choice. A refused claim (screen wait, CSV save, screenshot, an unpreempted take
    /// run) chooses nothing, as the gate's Skip: no scan setup, no take, the phase register and the
    /// stored phase kept; the choice stays pending for a later start and a forced scan is spent (no
    /// scan pending for another path). A board without a phase stepper has nothing to choose.
    fn choose_phase<B: Bus, P: StartPort + ?Sized>(
        &mut self,
        bus: &mut B,
        port: &P,
        setup: &Setup,
        gate: &StartGate,
    ) -> Result<Option<u8>, Outcome> {
        if !PHASE_STEPPER {
            self.choice.drop_forced_scan();
            return Ok(None);
        }
        if let Some((p, _)) = self.choice.state() {
            return Ok(Some(p));
        }
        let Some(mut claim) = port.readout().claim(Holder::Scan) else {
            self.choice.drop_forced_scan();
            return Ok(None);
        };
        self.loaded = Some(gate.key);
        // the records of a scan are of its own setups
        (self.started, self.finished) = (None, None);
        let mut env = phase::ScanEnv { cal: &gate.cal, setup, host: port.host() };
        let p = self.choice.chosen(&mut *bus, &mut claim, &mut env, |_| port.stored(gate.key));
        p.map(Some).ok_or(Outcome::ScanDue)
    }

    /// A clean scan's phase with its configuration, to be stored in the settings (once: cleared
    /// here).
    pub fn take_scan(&mut self) -> Option<CapPhase> {
        self.scanned.take()
    }

    /// The next start returns `Outcome::ScanDue` in place of a scan the phase of the loaded
    /// configuration needs, so that the caller can tell the user; one-shot. A stored phase that
    /// passes its check needs no scan: that start starts.
    pub fn pause_before_scan(&mut self) {
        self.choice.pause_before_scan();
    }

    /// The configuration of the last phase choice (console PHASE?); None before the first.
    pub fn loaded_key(&self) -> Option<PhaseKey> {
        self.loaded
    }

    /// The phase choice of the loaded configuration (console PHASE?: state, check, trace, trim, log
    /// count).
    pub fn phase(&self) -> &Choice {
        &self.choice
    }

    /// The same, to drop its scan log (`Choice::forget_log`).
    pub fn phase_mut(&mut self) -> &mut Choice {
        &mut self.choice
    }

    /// The next start() scans the phase (Self-cal with the inputs open, console PHASE SCAN), the
    /// stored phase is replaced by a clean result. Called only past `console::scan_gate` (Go),
    /// directly before its start(): the forced scan is one-shot and start() drops it also on its
    /// NotClean / NoCal returns, so a refused start leaves no scan pending for a later start() from
    /// another path. A held record is NOT kept over the scan (start() runs: Running); the gate
    /// refuses PHASE SCAN under STOP and over a finished Single instead.
    pub fn rescan_phase(&mut self) {
        self.choice.rescan();
    }

    /// A new FPGA configuration is loaded (RELOAD): the next start() chooses the phase again
    /// (stored + check, or scan).
    pub fn forget_phase(&mut self) {
        self.choice.forget();
    }

    /// Console PHASE n (0..PERIOD-1, unit diagnosis): apply now and keep it until the next
    /// configuration. Without a phase stepper nothing is chosen (`PHASE none`).
    pub fn set_phase<B: Bus>(&mut self, bus: &mut B, p: u8) {
        if PHASE_STEPPER {
            self.choice.set(bus, p);
        }
    }

    pub fn read_trig_means<B: Bus>(&mut self, bus: &mut B) {
        self.trig_mean = ChannelId::each(|ch| trig_mean(bus, ch));
    }

    /// The last read mean of each channel: 8-bit codes (`trig_mean`).
    fn means(&self) -> [i16; 2] {
        self.trig_mean.map(i16::from)
    }

    /// FPGA status bit 2 (`trig_seen`) = real source edges within the auto
    /// timeout (top bar Trig / Ready / Auto). Read every measure period.
    pub fn read_trig_state<B: Bus>(&mut self, bus: &mut B) {
        self.triggered = bus.read_row(regs::STATUS) & regs::status::TRIG_SEEN != 0;
    }

    pub fn triggered(&self) -> bool {
        self.triggered
    }

    pub fn trig_means(&self) -> [i32; 2] {
        self.trig_mean.map(i32::from)
    }

    /// On a held record (RUN/STOP stopped, or a Single record finished: FPGA status stopped) a
    /// horizontal position change from the shown setup `shown` to `user` only moves the readout
    /// window over the kept record, which keeps its pre/post split (user h_pos clamps to the
    /// record's own range; `start::pan`); Some(the h_pos_ps of both) = done that way (no restart,
    /// the record stays). A running roll ignores h_pos (scope_core::setup::display_window: the
    /// window stays at the record end, no restart). None = running: the caller restarts.
    /// The read-out renders the held record again at the new window.
    pub fn pan<B: Bus>(&self, bus: &mut B, shown: &Setup, user: &Setup) -> Option<i64> {
        let held = self.held_or_stopping(bus, shown);
        crate::start::pan(shown, user, held, &self.record())
    }

    /// Look at the held record of `shown` with the time base `tb`, or at the one RUN/STOP waits
    /// for: `finish_stop` then holds it with that picture, also when the time limit cuts it. False
    /// (the picture stays) while the acquisition runs or if the record does not take `tb`
    /// (`scope_core::setup::view_allowed`). Another picture is a new record generation: the take
    /// run in flight ends and the traces are taken again.
    pub fn view<B: Bus>(&mut self, bus: &mut B, shown: &Setup, tb: Tb) -> bool {
        if !scope_core::setup::view_allowed(shown, &self.record(), tb)
            || !self.held_or_stopping(bus, shown)
        {
            return false;
        }
        let view = (tb != shown.tb).then_some(tb);
        if view != self.view {
            self.view = view;
            let steps = self.view_steps.wrapping_add(1);
            self.bump_gen();
            self.view_steps = steps;
        }
        true
    }

    /// A held record: stopped by RUN/STOP, or a finished Single (FPGA status stopped; manual
    /// 'Single: When a trigger is detected, a waveform is sampled and then stopped' -> top bar
    /// 'Stop'). The decision is `start::held`: a STOP is acknowledged at once (held on the next
    /// status read) when the record in flight is abandoned (slot mode) or a roll; a deep record
    /// (one store) finishes first and is held once the recorder is idle. Until the acknowledge the
    /// record counts as running. The read-out serves the held record by itself (the register map
    /// 0x15: the readout holds while run = 0 or a finished SINGLE record is held), so no fw mirror
    /// of the hold exists.
    pub fn held<B: Bus>(&self, bus: &mut B, setup: &Setup) -> bool {
        crate::start::held(&self.record(), setup, bus.read_row(regs::STATUS))
    }

    /// `held`, or RUN/STOP waits for the record to hold (`RunState::Stopping`): what a command of
    /// the user sees, so a setting changed in the wait is kept for RUN as in a STOP, and does not
    /// undo the key.
    pub fn held_or_stopping<B: Bus>(&self, bus: &mut B, setup: &Setup) -> bool {
        self.is_stopping() || self.held(bus, setup)
    }

    /// RUN/STOP waits for the record to hold: a host read-out waits too.
    pub fn is_stopping(&self) -> bool {
        matches!(self.run, RunState::Stopping { .. })
    }

    /// Show segment `k` of the held segmented record `setup` (`start::select_segment`) and bump the
    /// record generation once. False (nothing written, no bump) unless the record is held,
    /// segmented and `k` is finished.
    pub fn select_segment<B: Bus>(
        &mut self,
        bus: &mut B,
        setup: &Setup,
        k: u8,
        claim: &mut scope_core::readout::Claim<'_>,
    ) -> bool {
        if setup.acq().derive().segments() <= 1
            || !self.held(&mut *bus, setup)
            || !crate::start::select_segment(bus, k, claim)
        {
            return false;
        }
        self.bump_gen();
        self.seg_pick = Some(k);
        true
    }

    /// The segmented record `setup` as `:ACQuire:SEGMents:COUNt?` / `INDex?` / `TIME?` read it:
    /// a `SegmentView` (finished segments, the segment shown, its trigger time in core clocks). The
    /// shown segment is the picked one while this record generation is, else the newest finished
    /// (SEG_SEL after a start, stop or resume). The time is read only while held (SEG_SEL is the
    /// shown segment then; while filling it is not) and is 0 otherwise. All 0
    /// (`SegmentView::default()`) for a record that is not segmented.
    pub fn segment_view<B: Bus>(&self, bus: &mut B, setup: &Setup) -> SegmentView {
        if setup.acq().derive().segments() <= 1 {
            return SegmentView::default();
        }
        self.segment_view_held(bus, |bus| self.held(bus, setup))
    }

    /// `segment_view` of a record the caller knows is segmented, with its held state from `held`
    /// (read only when a segment finished): the fw's draw pass passes the STATUS read it already
    /// made (one poll).
    pub fn segment_view_held<B: Bus>(
        &self,
        bus: &mut B,
        held: impl FnOnce(&mut B) -> bool,
    ) -> SegmentView {
        let count = crate::start::segment_count(bus);
        let index = self.seg_pick.unwrap_or_else(|| count.saturating_sub(1));
        let time = if count > 0 && held(&mut *bus) {
            crate::start::segment_time_clocks(bus, index)
        } else {
            0
        };
        SegmentView { count, index, time_clocks: time }
    }

    /// The stop that RUN/STOP asked of a running deep record (`RunState::Stopping`), once per pass
    /// and at each READY of a take run: written while the read-out owns a finished record
    /// (`owns_record`), so the held record is whole; else `STOP_WAIT_MS` after the key, and the
    /// record in flight ends as far as written.
    #[inline(never)]
    pub fn finish_stop<B: Bus>(&mut self, bus: &mut B, setup: &Setup, owns_record: bool, ms: u32) {
        let RunState::Stopping { since_ms } = self.run else { return };
        let now = ms as u16; // the wait is far below one turn of 65 s
        let since = since_ms.unwrap_or(now);
        if owns_record || now.wrapping_sub(since) >= STOP_WAIT_MS {
            self.bump_gen();
            crate::start::stop(bus, setup);
            self.run = RunState::Stopped { shot: false };
        } else {
            self.run = RunState::Stopping { since_ms: Some(since) };
        }
    }

    /// RUN/STOP key on a started acquisition: running -> stopped; held (stopped or a finished
    /// Single) -> running (re-arms the Single in one press). Returns the new stopped state. The
    /// stop abandons the record in flight and freezes the last finished one except in deep mode and
    /// roll (`start::stop`). The resume of the shown `setup` re-arms with the split of its h_pos
    /// (`start::resume_setup`). The screenshot hold carries over (RunState::Stopped { shot }). A
    /// running deep record: nothing is written, `finish_stop` stops it; the key again before that
    /// takes the stop back (`view` is None then: with another time base in the user's Setup the key
    /// is a `start`).
    pub fn run_stop<B: Bus>(&mut self, bus: &mut B, setup: &Setup) -> bool {
        let stop = match self.run {
            // stopping (stop not yet acknowledged) counts as stopped here: the key then resumes
            RunState::Stopped { .. } => false,
            // the FPGA's stopped state is the screenshot's stop: for the user the scope runs
            RunState::ShotHold => true,
            RunState::Running => !self.held(&mut *bus, setup),
            // a Single that finished in the wait is held: the key re-arms it
            RunState::Stopping { .. } if self.held(&mut *bus, setup) => false,
            RunState::Stopping { .. } => {
                self.run = RunState::Running;
                return false;
            }
        };
        if stop && self.run == RunState::Running && scope_core::setup::stop_waits(setup) {
            self.run = RunState::Stopping { since_ms: None };
            return false;
        }
        let shot = matches!(self.run, RunState::ShotHold | RunState::Stopped { shot: true });
        let seg_pick = self.seg_pick;
        self.bump_gen();
        if stop {
            crate::start::stop(&mut *bus, setup);
        } else if shot {
            // the screenshot read-back still runs on the stopped recorder: no RUN / CMD_ARM (a
            // running recorder would mosaic it); the one resume is `shot_release`'s. The record and
            // its split stay as they are until that arm, and so does SEG_SEL (not written here):
            // the picked segment stays.
            let mut written = self.written_split.unwrap_or(self.split);
            crate::start::resume_prepare(&mut *bus, setup, &mut written);
            self.written_split = (written != self.split).then_some(written);
            self.seg_pick = seg_pick;
        } else {
            let mut written = self.written_split.take().unwrap_or(self.split);
            crate::start::resume_setup(&mut *bus, setup, &mut written);
            self.set_split(written);
            self.view = None;
        }
        self.run = match (stop, shot) {
            (true, _) => RunState::Stopped { shot },
            (false, true) => RunState::ShotHold,
            (false, false) => RunState::Running,
        };
        stop
    }

    /// Screenshot (a free-running trace read back window by window over seconds gives rows of
    /// different records, a mosaic): Save -> File -> Image stops a running recorder for the
    /// read-back, so the file shows the record on screen at the key press. The user's RUN/STOP
    /// state (top bar) is not touched. The stop is the RUN/STOP one (`start::stop`): the record in
    /// flight is abandoned and the last finished record read back. Roll and deep mode (one store)
    /// are not stopped (scope_core::setup::shot_stops, a stop request would cut the deep record in
    /// flight); the held screen uploads keep the picture and the record runs on. The stop (and the
    /// release's resume) bumps the record generation like RUN/STOP, so a take run in flight aborts
    /// ("record changed") instead of popping on: CMD_RUN_HOLD / CMD_ARM end the read-out in the
    /// FPGA: READY 0, the FIFO empty, the claim dropped, so CMD_REWINDOW is ignored and only a new
    /// take delivers samples again.
    pub fn shot_hold<B: Bus>(&mut self, bus: &mut B, setup: Option<&Setup>) {
        if let Some(s) = setup {
            if !(self.run.stopped() || self.held(&mut *bus, s)) && scope_core::setup::shot_stops(s)
            {
                crate::start::stop(&mut *bus, s);
                self.shot_segments = s.acq().derive().segments() as u8;
                self.run = RunState::ShotHold;
                self.bump_gen();
            }
        }
    }

    /// End of a screenshot (saved or refused): resume what shot_hold stopped, unless the user
    /// stopped it meanwhile (RUN/STOP) or a restart (start()) already runs a new acquisition.
    pub fn shot_release<B: Bus>(&mut self, bus: &mut B) {
        match self.run {
            RunState::ShotHold => {
                crate::start::resume_segments(bus, u32::from(self.shot_segments));
                let split = self.written_split.take().unwrap_or(self.split);
                self.set_split(split);
                self.run = RunState::Running;
                self.bump_gen();
            }
            RunState::Stopped { shot: true } => self.run = RunState::Stopped { shot: false },
            RunState::Running | RunState::Stopping { .. } | RunState::Stopped { shot: false } => {}
        }
    }
}

impl Default for Acquire {
    fn default() -> Self {
        Self::new()
    }
}

/// What the gate of a start lets through: the calibration and the configuration key.
struct StartGate {
    cal: Cal,
    key: PhaseKey,
}

/// BUNDLE gate of a start: on a Match the one reader has read build 0x06 and the image kind 0x05
/// too (the configuration key); the ADC must send samples and the calibration record must parse.
/// Err = the refusal, nothing written.
fn start_gate<B: Bus, P: StartPort + ?Sized>(
    bus: &mut B,
    port: &P,
    setup: &Setup,
) -> Result<StartGate, Outcome> {
    let image = image::Loaded::read(bus);
    let (true, Some((_, build)), Some(kind)) = (image.is_match(), image.v3(), image.kind()) else {
        let image::ImageId { id, map_rev } = image.id_rev();
        return Err(Outcome::NotClean { id, map_rev });
    };
    if let Some(down) = port.adc_down() {
        return Err(Outcome::AdcDown(down));
    }
    let cal = port.cal(setup.bw_limit).ok_or(Outcome::NoCal)?;
    Ok(StartGate { cal, key: PhaseKey { image: image.id(), build, kind } })
}

#[cfg(test)]
mod deep_stop_tests;
#[cfg(test)]
#[path = "acquire_tests.rs"]
pub(crate) mod tests;
