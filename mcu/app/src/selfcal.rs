//! The Self-cal run (HDS300 manual 'Automatic Correction', inputs idle): the run state over the fpgamap::selfcal model,
//! its judge and the correction each step puts in force, driven by the fw like the autoset (`App::selfcal_begin`, then
//! `App::selfcal_measured` per fresh measure update and `App::selfcal_step` per pass). The fw keeps the hardware side
//! (`Ports::cal_master`, `Ports::set_correction`), the stored correction (settings file) and the notes. Was fw
//! pass/selfcal.rs.
use crate::command::{App, Command, Ports, Start};
use fpgamap::selfcal::{Acc, Correction, Fail, HalfReading, Probe, Progress, Sample, SelfCal, SweepPoint, SweepStep, SWEEP_POINTS, ZERO};

/// A running Self-cal: the model, the ms from which measure updates count and their average.
pub struct SelfCalRun {
    pub(crate) model: SelfCal,
    pub(crate) due_ms: u32,
    pub(crate) acc: Acc,
    /// The averaged samples of the last step (console SCAL?).
    pub(crate) last_m: [Option<Sample>; 2],
}

/// One position of a halves sweep as the console gets it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SweepEvent {
    /// The means of the even and of the odd samples (milli-codes).
    Point(SweepPoint),
    /// No flat signal there (position index, why).
    Failed(u8, Fail),
}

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

/// Why a probe or a sweep did not start.
enum NoStart {
    Busy,
    NoCal,
    NoAcq,
}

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

/// A finished halves probe: its channel (0-based), range and the measured values or the failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HalfResult {
    pub ch: u8,
    pub range: u8,
    pub out: Result<HalfReading, Fail>,
}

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

impl SelfCalRun {
    fn new() -> SelfCalRun {
        SelfCalRun { model: SelfCal::new(), due_ms: 0, acc: Acc::default(), last_m: [None; 2] }
    }
    /// The model (position, correction reached so far, step trace).
    pub fn model(&self) -> &SelfCal {
        &self.model
    }
    /// The ms from which measure updates count for this step.
    pub fn due_ms(&self) -> u32 {
        self.due_ms
    }
    /// A probe's (channel 0-based, range): a halves probe (`App::half_probe`) is not a Self-cal.
    fn probe_of(&self) -> Option<(u8, u8)> {
        self.model.is_probe().then(|| (self.model.probe_channel(), self.model.position().0))
    }
    /// The correction in force before a probe (its halves back), None for a Self-cal.
    fn probe_back(&self) -> Option<Correction> {
        self.model.probe_back()
    }
    fn snap(&self, fail_ch: Option<u8>) -> SelfCalSnap {
        SelfCalSnap { model: self.model, m: self.last_m, fail_ch }
    }
}

/// Self-cal state. One slot for the run and its end snapshot (they never coexist: a start drops the last end, an end
/// replaces the run).
pub enum SelfCalState {
    Idle,
    Run(SelfCalRun),
    Ended(SelfCalSnap),
    /// The last finished halves probe (`App::half_probe`): in the slot of the last end, which it replaces.
    Half(HalfResult),
}

impl SelfCalState {
    pub fn run(&self) -> Option<&SelfCalRun> {
        match self {
            SelfCalState::Run(r) => Some(r),
            _ => None,
        }
    }
    fn run_mut(&mut self) -> Option<&mut SelfCalRun> {
        match self {
            SelfCalState::Run(r) => Some(r),
            _ => None,
        }
    }
    /// How the last run ended (None while running or before any run).
    pub fn last(&self) -> Option<&SelfCalSnap> {
        match self {
            SelfCalState::Ended(l) => Some(l),
            _ => None,
        }
    }
    /// The run ended (key, judge): its snapshot replaces it. Own frame (the snapshot temporary, stack_frames.sh).
    #[inline(never)]
    fn end(&mut self, fail_ch: Option<u8>) {
        if let SelfCalState::Run(r) = self {
            let snap = r.snap(fail_ch);
            *self = SelfCalState::Ended(snap);
        }
    }
}

/// How a Self-cal run ended: the model (position, reached correction, step trace), its last samples and the failing
/// channel.
#[derive(Clone, Copy)]
pub struct SelfCalSnap {
    pub model: SelfCal,
    pub m: [Option<Sample>; 2],
    pub fail_ch: Option<u8>,
}

/// The model's step on the averaged samples: None = next step, else (note, Done, failing channel). Own frame (the
/// master record copy; toolchain/flash/stack_frames.sh).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn judge<P: Ports>(r: &mut SelfCalRun, ports: &P) -> Option<(&'static str, bool, Option<u8>)> {
    let Some(master) = ports.cal_master() else {
        return Some(("No cal", false, None));
    };
    r.last_m = r.acc.result();
    match r.model.step(&master, r.last_m) {
        Progress::Again => None,
        Progress::Done(_) => Some(("Done", true, None)),
        Progress::Failed(f, ch) => {
            let note = match f {
                Fail::Signal => "Fail sig",
                Fail::Clipped => "Fail clip",
                Fail::Range => "Fail rng",
                Fail::NoConverge => "Fail conv",
                Fail::NoData => "No data",
            };
            Some((note, false, Some(ch)))
        }
    }
}

impl App {
    /// The Self-cal state (run, last end).
    pub fn selfcal(&self) -> &SelfCalState {
        &self.selfcal
    }

    /// The Self-cal menu item: a running autoset ends, the generator output goes off (`Command::SelfCalStart`), the run
    /// replaces the last end and its first step starts. false = the first step did not start: no run (the caller ends
    /// it with `selfcal_end`, note "No acq").
    pub fn selfcal_begin<P: Ports>(&mut self, ports: &mut P, ms: u32) -> bool {
        let _ = self.apply(Command::SelfCalStart, ports);
        self.selfcal = SelfCalState::Run(SelfCalRun::new());
        if self.selfcal_apply(ports, ms) {
            return true;
        }
        self.selfcal = SelfCalState::Idle;
        false
    }

    /// Start the model's current step (its correction in force); false when the acquisition does not start.
    /// In place (moving the run by value cost a 2660 B frame); own frame (toolchain/flash/stack_frames.sh).
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn selfcal_apply<P: Ports>(&mut self, ports: &mut P, ms: u32) -> bool {
        let Some(r) = self.selfcal.run_mut() else {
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
        if let Some(r) = self.selfcal.run_mut() {
            if ms.wrapping_sub(r.due_ms) < 0x8000_0000 {
                r.acc.push([0, 1].map(|c| meas[c].map(|u| Sample::of(&u))));
            }
        }
    }

    /// One step once the averaged updates are in; Some((note, Done)) when the run ended (`selfcal().last()` = how it
    /// ended, its model's correction = the one to store on Done). The caller ends it with `selfcal_end`.
    pub fn selfcal_step<P: Ports>(&mut self, ports: &mut P, ms: u32) -> Option<(&'static str, bool)> {
        let r = self.selfcal.run_mut()?;
        if !r.acc.full() {
            return None;
        }
        if r.model.is_probe() {
            self.half_step(ports, ms);
            return None;
        }
        let (note, done, fail_ch) = match judge(r, ports) {
            None => {
                if self.selfcal_apply(ports, ms) {
                    return None;
                }
                ("No acq", false, None)
            }
            Some(end) => end,
        };
        self.selfcal.end(fail_ch);
        Some((note, done))
    }

    /// After a run: the stored correction (`stored`, None = none) in force and the user's acquisition back.
    pub fn selfcal_end<P: Ports>(&mut self, ports: &mut P, stored: &Option<Correction>) -> P::Outcome {
        ports.set_correction(&stored.unwrap_or(ZERO));
        self.start(Start::SelfCalEnd, ports)
    }

    /// A console / recall restart ends a running Self-cal: the stored correction back in force before the caller's
    /// restart (no snapshot). true = a run was cancelled (note Cancel); no run = no change.
    pub fn selfcal_cancel<P: Ports>(&mut self, ports: &mut P, stored: &Option<Correction>) -> bool {
        if self.selfcal.run().is_none() {
            return false;
        }
        let back = self.selfcal.run().and_then(SelfCalRun::probe_back).unwrap_or_else(|| stored.unwrap_or(ZERO));
        self.selfcal = SelfCalState::Idle;
        ports.set_correction(&back);
        true
    }

    /// Any key (panel, console KEY, remote) cancels a running Self-cal: its snapshot stays, the stored correction comes
    /// back and the user's acquisition restarts (`selfcal_end`). true = a run was cancelled (note Cancel).
    pub fn selfcal_key_cancel<P: Ports>(&mut self, ports: &mut P, stored: &Option<Correction>) -> bool {
        if self.selfcal.run().is_none() {
            return false;
        }
        if let Some(back) = self.selfcal.run().and_then(SelfCalRun::probe_back) {
            // a probe leaves no end: the correction in force before it back, the user's acquisition restarts
            self.selfcal = SelfCalState::Idle;
            ports.set_correction(&back);
            let _ = self.start(Start::SelfCalEnd, ports);
            return true;
        }
        self.selfcal.end(None);
        let _ = self.selfcal_end(ports, stored);
        true
    }

    /// Console `SCAL HALF? <ch> <range>` (ch 0-based): a run of the same arguments answers `Run`, a finished one its
    /// result once, else (no Self-cal, probe or autoset running) the probe starts on the correction in force `in_force`: the
    /// halves step of that channel at that range (HALF_SPOTS positions), nothing stored. It ends with `in_force` and the user's
    /// acquisition back (`half_step`); a key or a console restart cancels it like a Self-cal (`selfcal_cancel`).
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn half_probe<P: Ports>(&mut self, ports: &mut P, ms: u32, ch: u8, range: u8, in_force: &Correction) -> HalfAnswer {
        if let Some(r) = self.selfcal.run() {
            return if r.probe_of() == Some((ch, range)) && !r.model.is_sweep() { HalfAnswer::Run } else { HalfAnswer::Busy };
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

    /// Start a probe or a sweep (`model` = its constructor) of (channel, range) on the correction in force. The model is
    /// built in this frame only, not in the callers'.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn probe_start<P: Ports>(
        &mut self, ports: &mut P, ms: u32, model: fn(&Correction, u8, u8) -> SelfCal, of: (u8, u8), in_force: &Correction,
    ) -> Result<(), NoStart> {
        if self.autoset.is_some() {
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

    /// A probe's step on the averaged samples: the next position, or the end with its result kept in `half`.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn half_step<P: Ports>(&mut self, ports: &mut P, ms: u32) {
        let Some(r) = self.selfcal.run_mut() else {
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
        let back = self.selfcal.run().and_then(SelfCalRun::probe_back);
        self.selfcal = SelfCalState::Half(HalfResult { ch, range, out });
        if let Some(c) = back {
            ports.set_correction(&c);
        }
        let _ = self.start(Start::SelfCalEnd, ports);
    }

    /// Console `SCAL HALF? <ch> <range> SWEEP` (ch 0-based): the same call returns `Run` until the next position is
    /// measured, then that position once (its index, the means of the even and of the odd samples or the failure); the
    /// following position is measured after that reply. So nothing is kept beyond one position, and the sweep waits for
    /// the console. It ends after the position SWEEP_POINTS - 1 with `in_force` and the user's acquisition back, or at a
    /// key / console restart (`selfcal_cancel`). Nothing is stored; refused while a Self-cal, probe or autoset runs.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn half_sweep<P: Ports>(&mut self, ports: &mut P, ms: u32, ch: u8, range: u8, in_force: &Correction) -> SweepAnswer {
        if let Some(r) = self.selfcal.run_mut() {
            if !r.model.is_sweep() || r.probe_of() != Some((ch, range)) {
                return SweepAnswer::Busy;
            }
            let Some(ev) = r.model.sweep_take().and_then(SweepEvent::of) else {
                return SweepAnswer::Run;
            };
            if ev.idx() + 1 < SWEEP_POINTS && self.selfcal_apply(ports, ms) {
                return SweepAnswer::Event(ev);
            }
            let back = self.selfcal.run().and_then(SelfCalRun::probe_back);
            self.selfcal = SelfCalState::Idle;
            if let Some(c) = back {
                ports.set_correction(&c);
            }
            let _ = self.start(Start::SelfCalEnd, ports);
            return if ev.idx() + 1 < SWEEP_POINTS { SweepAnswer::NoAcq } else { SweepAnswer::Event(ev) };
        }
        match self.probe_start(ports, ms, SelfCal::sweep, (ch, range), in_force) {
            Ok(()) => SweepAnswer::Run,
            Err(NoStart::Busy) => SweepAnswer::Busy,
            Err(NoStart::NoCal) => SweepAnswer::NoCal,
            Err(NoStart::NoAcq) => SweepAnswer::NoAcq,
        }
    }

    /// A sweep's step on the averaged samples: the next record of the position, or the position's result kept in the
    /// model until the console reads it.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn sweep_step<P: Ports>(&mut self, ports: &mut P, ms: u32) {
        let Some(r) = self.selfcal.run_mut() else {
            return;
        };
        if r.model.sweep_pending() {
            return;
        }
        r.last_m = r.acc.result();
        let again = match ports.cal_master() {
            None => {
                r.model.sweep_fail(Fail::NoData);
                false
            }
            Some(master) => r.model.sweep_step(&master, r.last_m) == SweepStep::Again,
        };
        // no acquisition: the position fails, the console's next call goes on or ends the sweep
        if again && !self.selfcal_apply(ports, ms) {
            if let Some(r) = self.selfcal.run_mut() {
                r.model.sweep_fail(Fail::NoData);
            }
        }
    }
}
