//! The Self-cal run (HDS300 manual 'Automatic Correction', inputs idle): the run state over the fpgamap::selfcal model,
//! its judge and the correction each step puts in force, driven by the fw like the autoset (`App::selfcal_begin`, then
//! `App::selfcal_measured` per fresh measure update and `App::selfcal_step` per pass). The fw keeps the hardware side
//! (`Ports::cal_master`, `Ports::set_correction`), the stored correction (settings file) and the notes. Was fw
//! pass/selfcal.rs.
use crate::command::{App, Command, Ports, Start};
use fpgamap::selfcal::{Acc, Correction, Fail, Progress, Sample, SelfCal, ZERO};

/// A running Self-cal: the model, the ms from which measure updates count and their average.
pub struct SelfCalRun {
    pub(crate) model: SelfCal,
    pub(crate) due_ms: u32,
    pub(crate) acc: Acc,
    /// The averaged samples of the last step (console SCAL?).
    pub(crate) last_m: [Option<Sample>; 2],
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
#[cfg_attr(target_os = "none", optimize(size))] // FB2-D3: slow zone = cold, size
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
    #[cfg_attr(target_os = "none", optimize(size))] // FB2-D3: slow zone = cold, size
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
        self.selfcal = SelfCalState::Idle;
        ports.set_correction(&stored.unwrap_or(ZERO));
        true
    }

    /// Any key (panel, console KEY, remote) cancels a running Self-cal: its snapshot stays, the stored correction comes
    /// back and the user's acquisition restarts (`selfcal_end`). true = a run was cancelled (note Cancel).
    pub fn selfcal_key_cancel<P: Ports>(&mut self, ports: &mut P, stored: &Option<Correction>) -> bool {
        if self.selfcal.run().is_none() {
            return false;
        }
        self.selfcal.end(None);
        let _ = self.selfcal_end(ports, stored);
        true
    }
}
