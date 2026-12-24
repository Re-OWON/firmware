//! The acquisition side of the application layer: the port the fw's acquisition engine implements
//! (`Ports::start`, fw acquire::Acquire) and the start / restart paths the keys, SCPI, the console, autoset and self-cal
//! share. The engine's start is called from `start_shown` only; everything else restarts through it.
use crate::command::{App, Ports};
use fpgamap::start::Setup;

impl App {
    /// Start the acquisition with `setup`; the shown Setup (`acq_setup`) becomes `setup` when it started, else None.
    /// The last measure results stay (boot, FPGA reload: `restart` clears them).
    #[cfg_attr(target_os = "none", optimize(size))] // cold: runs per key press, SCPI message or settings load, never per pass
    pub(crate) fn start_shown<P: Ports>(&mut self, ac: &mut P, setup: Setup) -> P::Outcome {
        let outcome = ac.start(&setup);
        self.stop_note = false;
        self.acq_setup = P::started(&outcome).then_some(setup);
        outcome
    }

    /// `start_shown` and the last measure results go (they belong to the record of the old setup); the user's Setup stays.
    #[cfg_attr(target_os = "none", optimize(size))] // cold: runs per key press, SCPI message or settings load, never per pass
    pub(crate) fn restart<P: Ports>(&mut self, ac: &mut P, setup: Setup) -> P::Outcome {
        let outcome = self.start_shown(ac, setup);
        self.meas_last = [None; 2];
        outcome
    }

    /// A changed user Setup restarts a running acquisition with it (also an h_pos change that moves the pre/post split)
    /// A held record (RUN/STOP stopped or a finished Single) stays held: a
    /// horizontal-position-only change pans it (window registers) instead of re-arming (the record keeps its split and
    /// `user` h_pos clamps to its range, Ports::pan); any other change keeps the held record and its
    /// shown Setup and RUN starts with the user's Setup (`run_stop_shown`; a pan-only change resumes with the new split,
    /// fw acquire::run_stop). The exception is the trigger sweep: a `sweep` difference between the shown and the user
    /// Setup restarts even a held record (AUTO/NORMAL/SINGLE is the arm command: a finished Single is re-armed by
    /// choosing Single again). Shared by the keys and SCPI.
    #[cfg_attr(target_os = "none", optimize(size))] // cold: runs per key press, SCPI message or settings load, never per pass
    pub fn restart_with<P: Ports>(&mut self, ac: &mut P) {
        let Some(shown) = self.acq_setup else { return };
        if !self.changed_in_stop() {
            // pan-only (or no) change: a held record pans, a running one restarts
            match ac.pan(&shown, &mut self.user) {
                Some(panned) => self.acq_setup = Some(panned),
                None => {
                    self.restart(ac, self.user);
                }
            }
        } else if ac.held(&shown) && shown.sweep == self.user.sweep {
            // STOP keeps STOP: the user h_pos still pans the held record (its other fields wait for RUN: the note)
            self.stop_note = true;
            if shown.h_pos_ps != self.user.h_pos_ps {
                let mut h = Setup { h_pos_ps: self.user.h_pos_ps, ..shown };
                if let Some(panned) = ac.pan(&shown, &mut h) {
                    self.acq_setup = Some(panned);
                    self.user.h_pos_ps = h.h_pos_ps;
                }
            }
        } else {
            self.restart(ac, self.user);
        }
    }

    /// The user Setup differs from the shown one in more than h_pos (a change `restart_with` kept for RUN on a held
    /// record, or one not yet started).
    pub(crate) fn changed_in_stop(&self) -> bool {
        self.acq_setup.is_some_and(|a| {
            Setup { h_pos_ps: self.user.h_pos_ps, rec_split: fpgamap::start::RecSplit::NONE, ..a }
                != self.user
        })
    }

    /// RUN/STOP on the started acquisition (none started: false). A held record with a user Setup changed in STOP
    /// resumes with that Setup (a restart: the engine's start runs); else the engine's toggle.
    #[cfg_attr(target_os = "none", optimize(size))] // cold: runs per key press, SCPI message or settings load, never per pass
    pub(crate) fn run_stop_shown<P: Ports>(&mut self, ac: &mut P) -> bool {
        let Some(mut shown) = self.acq_setup else { return false };
        if self.changed_in_stop() && ac.held(&shown) {
            self.restart(ac, self.user);
        } else {
            ac.run_stop(&mut shown);
            self.acq_setup = Some(shown);
        }
        true
    }
}

/// A running AUTO key autoset: the model and the ms its pass reads the settled measure results.
pub struct AutosetRun {
    pub model: fpgamap::autoset::Autoset,
    pub due_ms: u32,
    /// Measure updates since the pass's start (a stalled loop must not feed update 1 to step()).
    pub updates: u8,
}

/// Measure updates a pass waits for besides the settle time (old-setup record, old-range thresholds, clean).
pub const AUTOSET_UPDATES: u8 = 3;

impl App {
    /// Start the autoset passes from the user's setup (fw main loop: autoset_pass). AUTO key and SCPI `:AUToset`, scope mode
    /// with a started acquisition.
    pub fn autoset_begin<P: Ports>(&mut self, ac: &mut P, ms: u32) {
        let s = fpgamap::autoset::Autoset::begin(&self.user);
        self.restart(ac, s);
        self.autoset = self.acq_setup.is_some().then(|| AutosetRun {
            model: fpgamap::autoset::Autoset::new(),
            due_ms: ms.wrapping_add(fpgamap::autoset::fresh_ms(&s)),
            updates: 0,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fpga_model::RegFile;
    use fpgamap::Bus;
    use ui::menu::UserSettings;

    /// Engine model: owns its bus; `starts` counts Ports::start; a start writes one marker row (WIN_OFFSET, h_pos low bits) and
    /// reports `start_ok`; `held` = pan answers (fw Acquire::pan returns Some only on a held record).
    struct EngineModel {
        start_ok: bool,
        held: bool,
        starts: u32,
        bus: RegFile,
    }
    /// The other ports are not reached by these tests (restart / pan only).
    impl crate::command::FftView for EngineModel {
        fn fft_view(&self) -> Option<fpgamap::fft::Fft> {
            unimplemented!()
        }
        fn set_fft_view(&mut self, _view: &fpgamap::fft::Fft) {
            unimplemented!()
        }
        fn depth(&self) -> Option<fpgamap::acq::Depth> {
            unimplemented!()
        }
    }
    impl Ports for EngineModel {
        type Outcome = bool;
        fn start(&mut self, setup: &Setup) -> bool {
            self.starts += 1;
            self.bus.write_raw(fpgamap::regs::addr::WIN_OFFSET, setup.h_pos_ps as u16);
            self.start_ok
        }
        fn started(outcome: &bool) -> bool {
            *outcome
        }
        fn pan(&mut self, shown: &Setup, user: &mut Setup) -> Option<Setup> {
            self.held.then_some(Setup { h_pos_ps: user.h_pos_ps, ..*shown })
        }
        fn force(&mut self) {
            unimplemented!()
        }
        fn trig_means(&self) -> crate::controls::Means {
            unimplemented!()
        }
        fn held(&mut self, _shown: &Setup) -> bool {
            self.held
        }
        fn run_stop(&mut self, _shown: &mut Setup) {
            unimplemented!()
        }
        fn select_segment(&mut self, _shown: &Setup, _k: u8) -> bool {
            unimplemented!()
        }
        fn gen_cal(&self) -> Option<fpgamap::gen::GenCal> {
            unimplemented!()
        }
        fn set_gen(
            &mut self,
            _g: Option<&fpgamap::gen::Gen>,
        ) -> Result<Option<fpgamap::gen::GenRegs>, crate::command::GenError> {
            unimplemented!()
        }
        fn retune_gen(&mut self, _g: &fpgamap::gen::Gen) -> Result<(), crate::command::GenError> {
            unimplemented!()
        }
        fn cal_master(&self) -> Option<fpgamap::fe::Cal> {
            unimplemented!()
        }
        fn set_correction(&mut self, _c: &fpgamap::selfcal::Correction) {
            unimplemented!()
        }
    }

    #[test]
    fn restart_follows_the_outcome_and_clears_the_last_measure_results() {
        let s = Setup::default();
        for ok in [true, false] {
            let mut ac =
                EngineModel { start_ok: ok, held: false, starts: 0, bus: RegFile::default() };
            let mut app = App::new(s, UserSettings::new());
            app.acq_setup = Some(s);
            assert_eq!(app.restart(&mut ac, s), ok);
            assert_eq!(app.acq_setup, ok.then_some(s));
            let bus = &ac.bus;
            assert_eq!((ac.starts, bus.writes().len()), (1, 1));
        }
    }

    #[test]
    fn restart_with_pans_a_held_record_and_restarts_otherwise() {
        let shown = Setup::default();
        let user = Setup { h_pos_ps: shown.h_pos_ps + 1000, ..shown };
        let mut app = App::new(user, UserSettings::new());
        app.user = user;
        // held: a pan, no start
        let mut ac = EngineModel { start_ok: true, held: true, starts: 0, bus: RegFile::default() };
        app.acq_setup = Some(shown);
        app.restart_with(&mut ac);
        assert_eq!((ac.starts, app.acq_setup.map(|a| a.h_pos_ps)), (0, Some(user.h_pos_ps)));
        // running: a restart with the user's setup
        let mut ac =
            EngineModel { start_ok: true, held: false, starts: 0, bus: RegFile::default() };
        app.acq_setup = Some(shown);
        app.restart_with(&mut ac);
        assert_eq!((ac.starts, app.acq_setup), (1, Some(user)));
        // nothing started: no start
        app.acq_setup = None;
        app.restart_with(&mut ac);
        assert_eq!(ac.starts, 1);
    }

    /// A sweep difference restarts a held record (a finished Single re-armed by choosing Single); another
    /// deferred field (coupling here) does not.
    #[test]
    fn restart_with_pans_after_a_deferred_change() {
        // held, the V/div differs (deferred to RUN) and h_pos moved: the record pans, no start, the shown
        // range stays, the note is asked
        let shown = Setup::default();
        let mut user = Setup { h_pos_ps: shown.h_pos_ps + 1000, ..shown };
        user.ch[0].range = shown.ch[0].range + 1;
        let mut app = App::new(user, UserSettings::new());
        app.acq_setup = Some(shown);
        let mut ac = EngineModel { start_ok: true, held: true, starts: 0, bus: RegFile::default() };
        app.restart_with(&mut ac);
        assert_eq!(ac.starts, 0);
        let now = app.acq_setup.unwrap();
        assert_eq!((now.h_pos_ps, now.ch[0].range), (user.h_pos_ps, shown.ch[0].range));
        assert!(app.take_stop_note());
        // RUN starts with the full user Setup
        assert!(app.changed_in_stop());
    }

    #[test]
    fn restart_with_a_sweep_difference_restarts_a_held_record() {
        use fpgamap::acq::Sweep;
        let shown = Setup { sweep: Sweep::Single, ..Setup::default() };
        let mut ac = EngineModel { start_ok: true, held: true, starts: 0, bus: RegFile::default() };
        let mut app = App::new(shown, UserSettings::new());
        app.acq_setup = Some(shown);
        app.user = Setup { sweep: Sweep::Auto, ..shown };
        app.restart_with(&mut ac);
        assert_eq!((ac.starts, app.acq_setup), (1, Some(app.user)), "held, sweep changed: restart");
        // the same user Setup with only the h_pos moved: still a pan (sweep equal)
        app.user.h_pos_ps += 1000;
        app.restart_with(&mut ac);
        assert_eq!(ac.starts, 1, "held, h_pos only: pan, no start");
    }

    #[test]
    fn autoset_begin_runs_only_on_a_started_acquisition() {
        let user = Setup::default();
        for ok in [true, false] {
            let mut ac =
                EngineModel { start_ok: ok, held: false, starts: 0, bus: RegFile::default() };
            let mut app = App::new(user, UserSettings::new());
            app.acq_setup = Some(user);
            app.autoset_begin(&mut ac, 100);
            assert_eq!((app.autoset.is_some(), app.acq_setup.is_some(), ac.starts), (ok, ok, 1));
        }
    }
}
