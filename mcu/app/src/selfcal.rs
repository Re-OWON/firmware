//! The Self-cal run (HDS300 manual 'Automatic Correction', inputs idle): the run state over the fpgamap::selfcal model,
//! its judge and the correction each step puts in force, driven by the fw like the autoset (`App::selfcal_begin`, then
//! `App::selfcal_measured` per fresh measure update and `App::selfcal_step` per pass). The fw keeps the hardware side
//! (`Ports::cal_master`, `Ports::set_correction`), the stored correction (settings file) and the notes. Was fw
//! pass/selfcal.rs.
use crate::command::{App, Ports, Start};
use crate::timers::reached;
#[cfg(feature = "debug-cmds")]
use fpgamap::gen::Gen;
#[cfg(feature = "debug-cmds")]
use fpgamap::gen_settings::Kind;
#[cfg(feature = "debug-cmds")]
use fpgamap::half_gain::{GainFail, GainRun, GainStep, HalfGain, TONE_UHZ};
use fpgamap::selfcal::{Acc, Correction, Fail, Progress, Sample, SelfCal, ZERO};
pub use fpgamap::selfcal::{HALF_RANGE, HALF_TRIM_MAX};
#[cfg(feature = "debug-cmds")]
use fpgamap::selfcal::{HalfReading, Probe, SWEEP_POINTS, SweepPoint, SweepStep};
use ui::selfcal_note::SelfCalNote;

/// A Self-cal: the model, the ms from which measure updates count and their average. It stays in
/// place when it ends (`ended`), for the console's SCAL?.
pub struct SelfCalRun {
    pub(crate) model: SelfCal,
    pub(crate) due_ms: u32,
    pub(crate) acc: Acc,
    /// The averaged samples of the last step (console SCAL?).
    pub(crate) last_m: [Option<Sample>; 2],
    #[cfg(feature = "debug-cmds")]
    /// A sweep position that is done and not yet read by the console (`half_sweep`); the next one
    /// is then due. `Again` = none (the step type itself: no conversion in the cold step).
    pub(crate) sweep_done: SweepStep,
    /// How it ended, None while it runs.
    ended: Option<SelfCalEnd>,
}

/// The end of a Self-cal run.
#[derive(Clone, Copy)]
struct SelfCalEnd {
    /// The failing channel (0-based).
    fail_ch: Option<u8>,
}

#[cfg(feature = "debug-cmds")]
/// One position of a halves sweep as the console gets it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SweepEvent {
    /// The means of the even and of the odd samples (milli-codes).
    Point(SweepPoint),
    /// No flat signal there (position index, why).
    Failed(u8, Fail),
}

#[cfg(feature = "debug-cmds")]
impl SweepEvent {
    fn of(s: SweepStep) -> Option<SweepEvent> {
        match s {
            SweepStep::Point(p) => Some(SweepEvent::Point(p)),
            SweepStep::Failed(i, f) => Some(SweepEvent::Failed(i, f)),
            SweepStep::Again => None,
        }
    }

    pub fn idx(&self) -> u8 {
        match self {
            SweepEvent::Point(p) => p.idx,
            SweepEvent::Failed(i, _) => *i,
        }
    }
}

#[cfg(feature = "debug-cmds")]
/// Why a probe or a sweep did not start.
enum NoStart {
    Busy,
    NoCal,
    NoAcq,
}

#[cfg(feature = "debug-cmds")]
/// The answer to `App::half_sweep`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SweepAnswer {
    /// The sweep of these arguments runs, its next position is not ready.
    Run,
    /// The next position (the last one, idx SWEEP_POINTS - 1, ends the sweep).
    Event(SweepEvent),
    Busy,
    NoCal,
    NoAcq,
}

#[cfg(feature = "debug-cmds")]
/// A finished halves probe: its channel (0-based), range and the measured values or the failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HalfResult {
    pub ch: u8,
    pub range: u8,
    pub out: Result<HalfReading, Fail>,
}

#[cfg(feature = "debug-cmds")]
impl HalfResult {
    /// The offset trim (codes) of the halves this probe measured, for `SCAL TRIM`: the one the Self-cal stores at HALF_RANGE,
    /// so with the same limit (`HALF_TRIM_MAX`, else `Fail::Range`); the failure of the probe as it is.
    pub fn trim(&self) -> Result<i16, Fail> {
        let r = self.out?;
        if i64::from(r.trim).abs() > HALF_TRIM_MAX {
            return Err(Fail::Range);
        }
        Ok(r.trim as i16)
    }
}

#[cfg(feature = "debug-cmds")]
/// The answer to `App::half_probe`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HalfAnswer {
    /// The probe of these arguments runs (started now or earlier).
    Run,
    /// Its result.
    Done(HalfResult),
    /// A Self-cal, another probe or an autoset runs.
    Busy,
    /// No master calibration record.
    NoCal,
    /// The acquisition did not start.
    NoAcq,
}

#[cfg(feature = "debug-cmds")]
/// The running gain measurement of the ADC halves from the generator's sine (`App::half_gain`): not a Self-cal.
pub struct GainMeas {
    run: GainRun,
    /// The ms from which measure updates count.
    due_ms: u32,
    /// What the last update gave; until the next pass has acted on it no further update counts.
    step: GainStep,
    /// The correction in force before it.
    back: Correction,
    /// The generator output it started with.
    gen: Gen,
}

#[cfg(feature = "debug-cmds")]
impl GainMeas {
    /// Records done, percent.
    pub fn percent(&self) -> u8 {
        self.run.percent()
    }
}

#[cfg(feature = "debug-cmds")]
/// Why a gain measurement gave no ratio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GainStop {
    /// The signal does not fit.
    Signal(GainFail),
    /// The generator output was changed meanwhile.
    GenChanged,
    /// The acquisition did not start.
    NoAcq,
}

#[cfg(feature = "debug-cmds")]
/// The answer to `App::half_gain`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GainAnswer {
    /// The measurement of this channel runs (started now or earlier).
    Run,
    /// Its result, once.
    Done(Result<HalfGain, GainStop>),
    /// A Self-cal, a probe, a gain measurement of the other channel, an autoset or a frequency sweep runs.
    Busy,
    /// No master calibration record.
    NoCal,
    /// The generator output is off.
    GenOff,
    /// It gives another waveform than a sine.
    GenNotSine,
    /// Its modulation is on.
    GenModulated,
    /// Its frequency is not TONE_UHZ.
    GenFreq,
    /// The acquisition did not start.
    NoAcq,
}

impl SelfCalRun {
    fn new() -> SelfCalRun {
        SelfCalRun {
            model: SelfCal::new(),
            due_ms: 0,
            acc: Acc::default(),
            last_m: [None; 2],
            #[cfg(feature = "debug-cmds")]
            sweep_done: SweepStep::Again,
            ended: None,
        }
    }
    /// The model (position, correction reached so far, step trace).
    pub fn model(&self) -> &SelfCal {
        &self.model
    }
    /// The ms from which measure updates count for this step.
    pub fn due_ms(&self) -> u32 {
        self.due_ms
    }
    #[cfg(feature = "debug-cmds")]
    /// A probe's (channel 0-based, range): a halves probe (`App::half_probe`) is not a Self-cal.
    fn probe_of(&self) -> Option<(u8, u8)> {
        self.model.is_probe().then(|| (self.model.probe_channel(), self.model.position().0))
    }
    #[cfg(feature = "debug-cmds")]
    /// The correction in force before a probe (its halves back), None for a Self-cal.
    fn probe_back(&self) -> Option<Correction> {
        self.model.probe_back()
    }
    /// The averaged samples of the last step.
    pub fn last_samples(&self) -> [Option<Sample>; 2] {
        self.last_m
    }
    /// The channel (0-based) an ended run failed on.
    pub fn fail_ch(&self) -> Option<u8> {
        self.ended.and_then(|e| e.fail_ch)
    }
}

/// Self-cal state. One slot: a start replaces the last ended run.
#[expect(clippy::large_enum_variant, reason = "one slot in the App owner, no heap for a box")]
pub enum SelfCalState {
    Idle,
    /// The run, or the last one that ended (`run` and `last` tell them apart).
    Run(SelfCalRun),
    #[cfg(feature = "debug-cmds")]
    /// The last finished halves probe (`App::half_probe`): in the slot of the last end, which it replaces.
    Half(HalfResult),
    #[cfg(feature = "debug-cmds")]
    /// The gain measurement of the ADC halves runs (`App::half_gain`).
    Gain(GainMeas),
    #[cfg(feature = "debug-cmds")]
    /// Its channel (0-based) and result, until the console has read it.
    GainEnd(u8, Result<HalfGain, GainStop>),
}

impl SelfCalState {
    pub fn run(&self) -> Option<&SelfCalRun> {
        match self {
            SelfCalState::Run(r) if r.ended.is_none() => Some(r),
            _ => None,
        }
    }
    fn run_mut(&mut self) -> Option<&mut SelfCalRun> {
        match self {
            SelfCalState::Run(r) if r.ended.is_none() => Some(r),
            _ => None,
        }
    }
    /// The run for its own steps, which only a running one reaches (`run_mut` at every entry).
    fn step_mut(&mut self) -> Option<&mut SelfCalRun> {
        match self {
            SelfCalState::Run(r) => Some(r),
            _ => None,
        }
    }
    #[cfg(feature = "debug-cmds")]
    /// The running gain measurement of the ADC halves.
    pub fn gain(&self) -> Option<&GainMeas> {
        match self {
            SelfCalState::Gain(g) => Some(g),
            _ => None,
        }
    }
    /// A gain measurement of the ADC halves runs (`App::half_gain`).
    #[cfg(feature = "debug-cmds")]
    pub fn gain_running(&self) -> bool {
        self.gain().is_some()
    }
    /// No gain measurement without the debug commands.
    #[cfg(not(feature = "debug-cmds"))]
    pub fn gain_running(&self) -> bool {
        false
    }
    /// The percent done of a running gain measurement.
    #[cfg(feature = "debug-cmds")]
    pub fn gain_percent(&self) -> Option<u8> {
        self.gain().map(GainMeas::percent)
    }
    /// No gain measurement without the debug commands.
    #[cfg(not(feature = "debug-cmds"))]
    pub fn gain_percent(&self) -> Option<u8> {
        None
    }
    /// A Self-cal, a probe or a gain measurement owns the acquisition.
    pub fn active(&self) -> bool {
        self.run().is_some() || self.gain_running()
    }
    /// The correction in force before a probe or a gain measurement, None for a Self-cal.
    #[cfg(feature = "debug-cmds")]
    fn back(&self) -> Option<Correction> {
        match self {
            SelfCalState::Gain(g) => Some(g.back),
            _ => self.run().and_then(SelfCalRun::probe_back),
        }
    }
    /// No probe or gain measurement without the debug commands: every run is a Self-cal.
    #[cfg(not(feature = "debug-cmds"))]
    fn back(&self) -> Option<Correction> {
        None
    }
    /// The last run, ended (None while one runs or before any run).
    pub fn last(&self) -> Option<&SelfCalRun> {
        match self {
            SelfCalState::Run(r) if r.ended.is_some() => Some(r),
            _ => None,
        }
    }
    /// The run ended (key, judge).
    fn end(&mut self, fail_ch: Option<u8>) {
        if let Some(r) = self.run_mut() {
            r.ended = Some(SelfCalEnd { fail_ch });
        }
    }
}

/// What the model's step on the averaged samples decided.
enum End {
    /// The next step follows.
    Next,
    /// No master calibration record.
    NoCal,
    Done,
    /// The failure and the failing channel.
    Failed(Fail, u8),
}

/// The model's step on the averaged samples.
/// Own frame (the master record copy; the stack-frame budget check).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
fn judge<P: Ports>(r: &mut SelfCalRun, ports: &P) -> End {
    let Some(master) = ports.cal_master() else {
        return End::NoCal;
    };
    r.last_m = r.acc.result();
    match r.model.step(&master, r.last_m) {
        Progress::Again => End::Next,
        Progress::Done(_) => End::Done,
        Progress::Failed(f, ch) => End::Failed(f, ch),
    }
}

impl App {
    /// The Self-cal state (run, last end).
    pub fn selfcal(&self) -> &SelfCalState {
        &self.selfcal
    }

    /// The Self-cal menu item: a running autoset ends, the generator output goes off
    /// (`idle_for_selfcal`), the run
    /// replaces the last end and its first step starts. false = the first step did not start: no run (the caller ends
    /// it with `selfcal_end`, `SelfCalNote::NoAcquisition`).
    pub fn selfcal_begin<P: Ports>(&mut self, ports: &mut P, ms: u32) -> bool {
        self.idle_for_selfcal(ports);
        self.selfcal = SelfCalState::Run(SelfCalRun::new());
        // No master record: the engine refuses the step (`Outcome::NoCal`); stop before a
        // correction is put in force.
        if ports.cal_master().is_some() && self.selfcal_apply(ports, ms) {
            return true;
        }
        self.selfcal = SelfCalState::Idle;
        false
    }

    /// Start the model's current step (its correction in force); false when the acquisition does
    /// not
    /// start. In place (moving the run by value cost a 2660 B frame); own frame (stack-frame budget
    /// check).
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn selfcal_apply<P: Ports>(&mut self, ports: &mut P, ms: u32) -> bool {
        let Some(r) = self.selfcal.step_mut() else {
            return false;
        };
        let s = r.model.setup();
        ports.set_correction(r.model.current());
        r.due_ms = ms.wrapping_add(r.model.settle_ms());
        r.acc = Acc::default();
        let _ = self.start(Start::SelfCalStep(s), ports);
        self.acq_setup.is_some()
    }

    /// A fresh measure update: counts toward the running step once its settle time is over (the first update after a
    /// restart still shows the old level).
    pub fn selfcal_measured(&mut self, ms: u32) {
        let meas = &self.meas_last;
        let settled = |due_ms: u32| reached(ms, due_ms);
        match &mut self.selfcal {
            SelfCalState::Run(r) if r.ended.is_none() && settled(r.due_ms) => {
                r.acc.push([0, 1].map(|c| meas[c].map(|u| Sample::from(&u))));
            }
            #[cfg(feature = "debug-cmds")]
            SelfCalState::Gain(g) if settled(g.due_ms) && g.step == GainStep::More => {
                g.step = g.run.push(meas[g.run.channel() as usize].as_ref());
            }
            _ => {}
        }
    }

    /// One step once the averaged updates are in; Some((note, Done)) when the run ended (`selfcal().last()` = how it
    /// ended, its model's correction = the one to store on Done). The caller ends it with `selfcal_end`.
    pub fn selfcal_step<P: Ports>(
        &mut self,
        ports: &mut P,
        ms: u32,
    ) -> Option<(SelfCalNote, bool)> {
        #[cfg(feature = "debug-cmds")]
        {
            if self.selfcal.gain().is_some() {
                self.gain_step(ports, ms);
                return None;
            }
        }
        let r = self.selfcal.run_mut()?;
        if !r.acc.full() {
            return None;
        }
        #[cfg(feature = "debug-cmds")]
        {
            if r.model.is_probe() {
                self.half_step(ports, ms);
                return None;
            }
        }
        let (note, done, fail_ch) = match judge(r, ports) {
            End::Next => {
                if self.selfcal_apply(ports, ms) {
                    return None;
                }
                (SelfCalNote::NoAcquisition, false, None)
            }
            End::NoCal => (SelfCalNote::NoCalibration, false, None),
            End::Done => (SelfCalNote::Done, true, None),
            End::Failed(f, ch) => (SelfCalNote::Failed(f), false, Some(ch)),
        };
        self.selfcal.end(fail_ch);
        Some((note, done))
    }

    /// After a run: the stored correction (`stored`, None = none) in force and the user's acquisition back.
    pub fn selfcal_end<P: Ports>(
        &mut self,
        ports: &mut P,
        stored: &Option<Correction>,
    ) -> P::Outcome {
        ports.set_correction(&stored.unwrap_or(ZERO));
        self.start(Start::SelfCalEnd, ports)
    }

    #[cfg(feature = "debug-cmds")]
    /// A probe, sweep or gain measurement ended (its slot is set): the correction in force before
    /// it back (`back`, None = left as it is), then the user's acquisition restarts.
    fn probe_end<P: Ports>(&mut self, ports: &mut P, back: Option<Correction>) {
        if let Some(c) = back {
            ports.set_correction(&c);
        }
        let _ = self.start(Start::SelfCalEnd, ports);
    }

    /// A console / recall restart ends a running Self-cal: the stored correction back in force before the caller's
    /// restart (no last run left). true = a run was cancelled (note Cancel); no run = no change.
    pub fn selfcal_cancel<P: Ports>(&mut self, ports: &mut P, stored: &Option<Correction>) -> bool {
        let back = match self.selfcal.back() {
            Some(back) => back,
            None if self.selfcal.run().is_some() => stored.unwrap_or(ZERO),
            None => return false,
        };
        self.selfcal = SelfCalState::Idle;
        ports.set_correction(&back);
        true
    }

    /// Any key (panel, console KEY, remote) cancels a running Self-cal: the ended run stays, the
    /// stored correction comes back and the user's acquisition restarts (`selfcal_end`). true = a run was cancelled (note Cancel).
    pub fn selfcal_key_cancel<P: Ports>(
        &mut self,
        ports: &mut P,
        stored: &Option<Correction>,
    ) -> bool {
        #[cfg(feature = "debug-cmds")]
        if let Some(back) = self.selfcal.back() {
            // a probe or a gain measurement leaves no end: the correction in force before it back, the user's acquisition restarts
            self.selfcal = SelfCalState::Idle;
            self.probe_end(ports, Some(back));
            return true;
        }
        if self.selfcal.run().is_none() {
            return false;
        }
        self.selfcal.end(None);
        let _ = self.selfcal_end(ports, stored);
        true
    }

    #[cfg(feature = "debug-cmds")]
    /// Console `SCAL HALF? <ch> <range>` (ch 0-based): a run of the same arguments answers `Run`, a finished one its
    /// result once, else (no Self-cal, probe or autoset running) the probe starts on the correction in force `in_force`: the
    /// halves step of that channel at that range (HALF_SPOTS positions), nothing stored. It ends with `in_force` and the user's
    /// acquisition back (`half_step`); a key or a console restart cancels it like a Self-cal (`selfcal_cancel`).
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn half_probe<P: Ports>(
        &mut self,
        ports: &mut P,
        ms: u32,
        ch: u8,
        range: u8,
        in_force: &Correction,
    ) -> HalfAnswer {
        if let Some(r) = self.selfcal.run() {
            return if r.probe_of() == Some((ch, range)) && !r.model.is_sweep() {
                HalfAnswer::Run
            } else {
                HalfAnswer::Busy
            };
        }
        if let SelfCalState::Half(h) = self.selfcal {
            if (h.ch, h.range) == (ch, range) {
                self.selfcal = SelfCalState::Idle; // answered once: the next query measures again
                return HalfAnswer::Done(h);
            }
        }
        match self.probe_start(ports, ms, SelfCal::probe, (ch, range), in_force) {
            Ok(()) => HalfAnswer::Run,
            Err(NoStart::Busy) => HalfAnswer::Busy,
            Err(NoStart::NoCal) => HalfAnswer::NoCal,
            Err(NoStart::NoAcq) => HalfAnswer::NoAcq,
        }
    }

    #[cfg(feature = "debug-cmds")]
    /// Start a probe or a sweep (`model` = its constructor) of (channel, range) on the correction in force. The model is
    /// built in this frame only, not in the callers'.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn probe_start<P: Ports>(
        &mut self,
        ports: &mut P,
        ms: u32,
        model: fn(&Correction, u8, u8) -> SelfCal,
        of: (u8, u8),
        in_force: &Correction,
    ) -> Result<(), NoStart> {
        if self.autoset.is_some() || self.selfcal.gain().is_some() {
            return Err(NoStart::Busy);
        }
        if ports.cal_master().is_none() {
            return Err(NoStart::NoCal);
        }
        let mut run = SelfCalRun::new();
        run.model = model(in_force, of.0, of.1);
        self.selfcal = SelfCalState::Run(run);
        if self.selfcal_apply(ports, ms) {
            return Ok(());
        }
        self.selfcal = SelfCalState::Idle;
        ports.set_correction(in_force);
        Err(NoStart::NoAcq)
    }

    #[cfg(feature = "debug-cmds")]
    /// A probe's step on the averaged samples: the next position, or the end with its result in
    /// `SelfCalState::Half`.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn half_step<P: Ports>(&mut self, ports: &mut P, ms: u32) {
        let Some(r) = self.selfcal.step_mut() else {
            return;
        };
        let Some((ch, range)) = r.probe_of() else {
            return;
        };
        if r.model.is_sweep() {
            self.sweep_step(ports, ms);
            return;
        }
        r.last_m = r.acc.result();
        let out = match ports.cal_master() {
            None => Err(Fail::NoData),
            Some(master) => match r.model.probe_step(&master, r.last_m) {
                Probe::Again => {
                    if self.selfcal_apply(ports, ms) {
                        return;
                    }
                    Err(Fail::NoData)
                }
                Probe::Done(h) => Ok(h),
                Probe::Failed(f) => Err(f),
            },
        };
        let back = self.selfcal.back();
        self.selfcal = SelfCalState::Half(HalfResult { ch, range, out });
        self.probe_end(ports, back);
    }

    #[cfg(feature = "debug-cmds")]
    /// Console `SCAL GAIN <ch>` (ch 0-based): the gain ratio of the ADC halves from the generator's sine at TONE_UHZ on that
    /// channel (`fpgamap::half_gain`). The first call starts it, the same call returns `Run` until it ends, then the result
    /// once. The generator is checked and never changed: anything but that sine is refused. It ends with `in_force` and the
    /// user's acquisition back; a key or a console restart cancels it (`selfcal_cancel`). Storing is the caller's.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn half_gain<P: Ports>(
        &mut self,
        ports: &mut P,
        ms: u32,
        ch: u8,
        in_force: &Correction,
    ) -> GainAnswer {
        if self.selfcal.gain().is_some_and(|g| g.run.channel() == ch) {
            return GainAnswer::Run;
        }
        if self.selfcal.active() || self.autoset.is_some() || self.bode.active() {
            return GainAnswer::Busy;
        }
        if let SelfCalState::GainEnd(c, out) = self.selfcal {
            if c == ch {
                self.selfcal = SelfCalState::Idle; // answered once: the next call measures again
                return GainAnswer::Done(out);
            }
        }
        if ports.cal_master().is_none() {
            return GainAnswer::NoCal;
        }
        let gen = match self.gain_source() {
            Ok(g) => g,
            Err(refused) => return refused,
        };
        self.selfcal = SelfCalState::Gain(GainMeas {
            run: GainRun::new(ch),
            due_ms: 0,
            step: GainStep::More,
            back: *in_force,
            gen,
        });
        // the first record waits for the Auto timeout like the first step of a Self-cal point
        if self.gain_apply(ports, ms, fpgamap::autoset::FIRST_UPDATE_MS) {
            return GainAnswer::Run;
        }
        self.selfcal = SelfCalState::Idle;
        ports.set_correction(in_force);
        GainAnswer::NoAcq
    }

    #[cfg(feature = "debug-cmds")]
    /// The generator output if it is the sine a gain measurement needs, else the refusal.
    fn gain_source(&self) -> Result<Gen, GainAnswer> {
        let g = &self.gen;
        if !g.on {
            Err(GainAnswer::GenOff)
        } else if g.kind != Kind::Sine {
            Err(GainAnswer::GenNotSine)
        } else if g.modulation().mode() != fpgamap::gen_settings::ModMode::Off {
            Err(GainAnswer::GenModulated)
        } else if g.f_uhz() != TONE_UHZ {
            Err(GainAnswer::GenFreq)
        } else {
            Ok(g.gen())
        }
    }

    #[cfg(feature = "debug-cmds")]
    /// The words of the records due now in force and the acquisition started; updates count after `wait` ms. false = it
    /// did not start.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn gain_apply<P: Ports>(&mut self, ports: &mut P, ms: u32, wait: u32) -> bool {
        let SelfCalState::Gain(g) = &mut self.selfcal else {
            return false;
        };
        let setup = g.run.setup();
        let mut c = g.back;
        c.halves = [g.run.halves(); 2];
        ports.set_correction(&c);
        g.due_ms = ms.wrapping_add(wait);
        let _ = self.start(Start::SelfCalStep(setup), ports);
        self.acq_setup.is_some()
    }

    #[cfg(feature = "debug-cmds")]
    /// One pass of a gain measurement: the next kind of record, or the end with its result kept.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn gain_step<P: Ports>(&mut self, ports: &mut P, ms: u32) {
        let source = self.gain_source();
        let SelfCalState::Gain(g) = &mut self.selfcal else {
            return;
        };
        let (ch, back, step) = (g.run.channel(), g.back, g.step);
        let out = if source != Ok(g.gen) {
            Err(GainStop::GenChanged)
        } else {
            match step {
                GainStep::More => return,
                GainStep::Next => {
                    g.step = GainStep::More;
                    let wait = fpgamap::autoset::settle_ms(&g.run.setup());
                    if self.gain_apply(ports, ms, wait) {
                        return;
                    }
                    Err(GainStop::NoAcq)
                }
                GainStep::Done(h) => Ok(h),
                GainStep::Failed(f) => Err(GainStop::Signal(f)),
            }
        };
        self.selfcal = SelfCalState::GainEnd(ch, out);
        self.probe_end(ports, Some(back));
    }

    #[cfg(feature = "debug-cmds")]
    /// Console `SCAL HALF? <ch> <range> SWEEP` (ch 0-based): the same call returns `Run` until the next position is
    /// measured, then that position once (its index, the means of the even and of the odd samples or the failure); the
    /// following position is measured after that reply. So nothing is kept beyond one position, and the sweep waits for
    /// the console. It ends after the position SWEEP_POINTS - 1 with `in_force` and the user's acquisition back, or at a
    /// key / console restart (`selfcal_cancel`). Nothing is stored; refused while a Self-cal, probe or autoset runs.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn half_sweep<P: Ports>(
        &mut self,
        ports: &mut P,
        ms: u32,
        ch: u8,
        range: u8,
        in_force: &Correction,
    ) -> SweepAnswer {
        if let Some(r) = self.selfcal.run_mut() {
            if !r.model.is_sweep() || r.probe_of() != Some((ch, range)) {
                return SweepAnswer::Busy;
            }
            let Some(ev) = SweepEvent::of(core::mem::replace(&mut r.sweep_done, SweepStep::Again))
            else {
                return SweepAnswer::Run;
            };
            if ev.idx() + 1 < SWEEP_POINTS {
                // the position is answered; no acquisition for the next one: it ends as a failure
                // (`sweep_step`), the console's next call goes on or ends the sweep
                if !self.selfcal_apply(ports, ms) {
                    if let Some(r) = self.selfcal.step_mut() {
                        r.sweep_done = r.model.sweep_fail(Fail::NoData);
                    }
                }
                return SweepAnswer::Event(ev);
            }
            let back = self.selfcal.back();
            self.selfcal = SelfCalState::Idle;
            self.probe_end(ports, back);
            return SweepAnswer::Event(ev);
        }
        match self.probe_start(ports, ms, SelfCal::sweep, (ch, range), in_force) {
            Ok(()) => SweepAnswer::Run,
            Err(NoStart::Busy) => SweepAnswer::Busy,
            Err(NoStart::NoCal) => SweepAnswer::NoCal,
            Err(NoStart::NoAcq) => SweepAnswer::NoAcq,
        }
    }

    #[cfg(feature = "debug-cmds")]
    /// A sweep's step on the averaged samples: the next record of the position, or the position's result kept in the
    /// model until the console reads it.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn sweep_step<P: Ports>(&mut self, ports: &mut P, ms: u32) {
        let Some(r) = self.selfcal.step_mut() else {
            return;
        };
        if r.sweep_done != SweepStep::Again {
            return;
        }
        r.last_m = r.acc.result();
        let step = match ports.cal_master() {
            None => r.model.sweep_fail(Fail::NoData),
            Some(master) => r.model.sweep_step(&master, r.last_m),
        };
        r.sweep_done = step;
        let again = step == SweepStep::Again;
        // no acquisition: the position fails, the console's next call goes on or ends the sweep
        if again && !self.selfcal_apply(ports, ms) {
            if let Some(r) = self.selfcal.step_mut() {
                r.sweep_done = r.model.sweep_fail(Fail::NoData);
            }
        }
    }
}
