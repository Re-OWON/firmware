//! The acquisition side of the application layer: the port the fw's acquisition engine implements
//! (`Ports::start`, fw acquire::Acquire) and the start / restart paths the keys, SCPI, the console,
//! autoset and self-cal share. The engine's start is called from `start_shown` only; everything
//! else restarts through it.
use crate::command::{App, Ports};
use fpgamap::adc_side::BoardAdcDown;
use scope_core::setup::Setup;
use ui::note::{Message, Note};

/// Why the engine started nothing (`Ports::refused`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartRefused {
    /// The FPGA does not answer with the image of this firmware's register map.
    Image,
    /// The calibration record does not parse.
    Calibration,
    /// The start would scan the capture phase for seconds: the caller tells the user, then starts
    /// again.
    ScanDue,
    /// The ADC sends no samples: its start runs or has failed.
    AdcDown(BoardAdcDown),
}

/// What the last change of the acquisition has to tell the user (`App::take_start_note`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartNote {
    /// `restart_with` kept a changed user Setup for RUN on a held record.
    AppliesAtRun,
    /// Nothing runs; the next RUN/STOP, AUTO, setting or recall tries the start again.
    Refused(StartRefused),
}

impl StartNote {
    /// The text for the note line.
    pub fn message(self) -> Option<Message<'static>> {
        match self {
            Self::AppliesAtRun => Some(Message::AppliesAtRun),
            Self::Refused(StartRefused::Image) => Some(Message::FpgaImageBad),
            Self::Refused(StartRefused::Calibration) => Some(Message::CalibrationBad),
            Self::Refused(StartRefused::AdcDown(why)) => Some(Message::AdcDown(why)),
            Self::Refused(StartRefused::ScanDue) => None,
        }
    }
}

impl App {
    /// Start the acquisition with `setup`; the shown Setup (`acq_setup`) becomes `setup` when it
    /// started, else None. The last measure results stay (boot, FPGA reload: `restart` clears
    /// them).
    pub(crate) fn start_shown<P: Ports>(&mut self, ac: &mut P, setup: Setup) -> P::Outcome {
        let outcome = ac.start(&setup);
        self.bode.acquisition_started();
        let refused = P::refused(&outcome);
        self.start_note = refused.map(StartNote::Refused);
        self.acq_setup = refused.is_none().then_some(setup);
        self.armed_sweep = setup.sweep;
        outcome
    }

    /// What the last change of the acquisition has to tell the user goes on the note line, once.
    pub fn show_start_note(&mut self, note: &mut Note, ms: u32) {
        if let Some(message) = self.take_start_note() {
            note.show(ms, message);
        }
    }

    /// `start_shown` and the last measure results go (they belong to the record of the old setup);
    /// the user's Setup stays.
    pub(crate) fn restart<P: Ports>(&mut self, ac: &mut P, setup: Setup) -> P::Outcome {
        let outcome = self.start_shown(ac, setup);
        self.meas_last = [None; 2];
        outcome
    }

    /// A changed user Setup restarts a running acquisition with it (also an h_pos change that moves
    /// the pre/post split). A held record (RUN/STOP stopped or a finished Single) stays held: a
    /// horizontal-position-only change pans it (window registers) instead of re-arming (the record
    /// keeps its split and `user` h_pos clamps to its range, Ports::pan), and a time base inside
    /// the limits of the record changes the picture only (Ports::view); any other change keeps
    /// the held record and its shown Setup (with a note, except for the decode options: the decoder
    /// follows them at once, only a serial trigger waits) and RUN starts with the user's Setup
    /// (`run_stop_shown`; a pan-only change resumes with the new split, fw acquire::run_stop). The
    /// exception is the trigger sweep: another sweep than at the last start or STOP (`armed_sweep`)
    /// restarts even a held record (AUTO/NORMAL/SINGLE is the arm command). The same sweep chosen
    /// again is no change here: a finished Single is armed again by RUN/STOP, or by SCPI with
    /// `:TRIGger:SWEep SINGle`, which asks for RUN then. Nothing started (the last start is
    /// refused): the start is tried again. A running frequency sweep ends; a Go that waits for its
    /// first point stays (its own key can come here: the FFT view goes off). Shared by the keys and
    /// SCPI.
    pub fn restart_with<P: Ports>(&mut self, ac: &mut P) {
        if self.bode.own_acquisition() {
            self.bode_leave(ac);
        }
        let Some(shown) = self.acq_setup else {
            self.restart_user(ac);
            return;
        };
        let viewed = ac.view(&shown, self.user.tb);
        if !self.changed_in_stop() && self.armed_sweep == self.user.sweep {
            // pan-only (or no) change: a held record pans, a running one restarts
            match ac.pan(&shown, &self.user) {
                Some(h_pos_ps) => self.put_panned(shown, h_pos_ps),
                None => {
                    self.restart_user(ac);
                }
            }
        } else if ac.held(&shown) && self.armed_sweep == self.user.sweep {
            // STOP keeps STOP: the user's time base and h_pos still move the picture of the held
            // record and the decode options decode it again (its other fields wait for RUN: the
            // note)
            let Setup { tb, h_pos_ps, trig_decode, .. } = *self.user;
            let mut waits = Setup { tb, h_pos_ps, trig_decode, ..shown };
            if trig_decode != shown.trig_decode {
                // the ratio follows the options: a protocol with a clock lane reads both probes
                waits.trig_other_probe = self.user.trig_other_probe;
            }
            if !viewed || waits != *self.user {
                self.start_note = Some(StartNote::AppliesAtRun);
            }
            if viewed || shown.h_pos_ps != self.user.h_pos_ps {
                let moved = Setup { h_pos_ps: self.user.h_pos_ps, ..shown };
                if let Some(h_pos_ps) = ac.pan(&shown, &moved) {
                    self.put_panned(shown, h_pos_ps);
                }
            }
        } else {
            self.restart_user(ac);
        }
    }

    /// The record of `shown` stays, panned to `h_pos_ps` (`Ports::pan`): the shown and the user's
    /// h_pos.
    fn put_panned(&mut self, shown: Setup, h_pos_ps: i64) {
        self.acq_setup = Some(Setup { h_pos_ps, ..shown });
        self.user.h_pos_ps = h_pos_ps;
    }

    /// The user Setup differs from the shown one in more than h_pos (a change `restart_with` kept
    /// for RUN on a held record, or one not yet started).
    pub(crate) fn changed_in_stop(&self) -> bool {
        self.acq_setup.is_some_and(|a| Setup { h_pos_ps: self.user.h_pos_ps, ..a } != *self.user)
    }

    /// RUN/STOP; true = it acted. Nothing started (the last start is refused): the start is tried
    /// again, false when it is refused again.
    /// RUN on a held record while the ADC is down keeps the record, says why and returns false.
    /// Each RUN without samples also starts an ADC again that has given up.
    /// A held record with a user Setup changed in STOP resumes with that Setup (a restart: the
    /// engine's start runs); else the engine's toggle. A running record with another Setup than the
    /// user's is the pass of an autoset or of a frequency sweep this STOP ended: it is held as it
    /// is (a start with the user Setup here would leave no record to hold), and RUN takes the user
    /// Setup.
    pub(crate) fn run_stop_shown<P: Ports>(&mut self, ac: &mut P) -> bool {
        self.bode_leave(ac);
        let Some(shown) = self.acq_setup else {
            self.restart_user(ac);
            ac.retry_adc(); // after the start: its note gives the reason the ADC gave up for
            return self.acq_setup.is_some();
        };
        let differs = self.changed_in_stop() || shown.h_pos_ps != self.user.h_pos_ps;
        let held = ac.held(&shown);
        if held {
            if let Some(why) = ac.adc_down() {
                self.start_note = Some(StartNote::Refused(why));
                ac.retry_adc();
                return false;
            }
        }
        if held && differs {
            self.restart_user(ac);
        } else {
            ac.run_stop(&shown);
            if held {
                self.bode.acquisition_started(); // RUN with an equal Setup is no start
            }
            if differs {
                self.armed_sweep = self.user.sweep;
                self.start_note = Some(StartNote::AppliesAtRun);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fpga_model::RegFile;
    use fpgamap::Bus;
    use ui::menu::UserSettings;

    /// Engine model: owns its bus; `starts` counts Ports::start; a start writes one marker row
    /// (WIN_OFFSET, h_pos low bits) and reports `start_ok`; `held` = pan answers (fw Acquire::pan
    /// returns Some only on a held record).
    struct EngineModel {
        start_ok: bool,
        held: bool,
        adc_down: Option<StartRefused>,
        adc_retries: u32,
        starts: u32,
        bus: RegFile,
    }
    impl EngineModel {
        fn new(start_ok: bool, held: bool) -> EngineModel {
            EngineModel {
                start_ok,
                held,
                adc_down: None,
                adc_retries: 0,
                starts: 0,
                bus: RegFile::default(),
            }
        }
    }
    /// The other ports are not reached by these tests (restart / pan only).
    impl crate::command::FftView for EngineModel {
        fn fft_view(&self) -> Option<scope_core::fft::Fft> {
            unimplemented!()
        }
        fn set_fft_view(&mut self, _view: &scope_core::fft::Fft) {
            unimplemented!()
        }
        fn depth(&self) -> Option<scope_core::acq::Depth> {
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
        fn refused(outcome: &bool) -> Option<StartRefused> {
            (!outcome).then_some(StartRefused::Image)
        }
        fn pan(&mut self, _shown: &Setup, user: &Setup) -> Option<i64> {
            self.held.then_some(user.h_pos_ps)
        }
        fn view(&mut self, shown: &Setup, tb: scope_core::timebase::Tb) -> bool {
            self.held && scope_core::window::Window::view_fits(&shown.record_acq(0), tb)
        }
        fn record(&self) -> scope_core::record_view::RecordView {
            use scope_core::record_view::RecordView;
            RecordView { stopped: self.held, ..RecordView::RUNNING }
        }
        fn drawn_peaks<'a>(
            &'a self,
            _: &'a Setup,
        ) -> (scope_core::fft::Fft, &'a Setup, &'a scope_core::fft_peaks::ShownPeaks) {
            unimplemented!()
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
        fn adc_down(&self) -> Option<StartRefused> {
            self.adc_down
        }
        fn retry_adc(&mut self) {
            self.adc_retries += 1;
        }
        fn run_stop(&mut self, _shown: &Setup) {
            unimplemented!()
        }
        fn select_segment(&mut self, _shown: &Setup, _k: u8) -> bool {
            unimplemented!()
        }
        fn gen_cal(&self) -> Option<scope_core::gen::GenCal> {
            unimplemented!()
        }
        fn gen_ready(&mut self) -> Result<(), crate::command::GenError> {
            unimplemented!()
        }
        fn set_gen(
            &mut self,
            _g: Option<&scope_core::gen::Gen>,
        ) -> Result<(), crate::command::GenError> {
            unimplemented!()
        }
        fn retune_gen(
            &mut self,
            _g: &scope_core::gen::Gen,
        ) -> Result<(), crate::command::GenError> {
            unimplemented!()
        }
        fn cal_master(&self) -> Option<scope_core::fe::Cal> {
            unimplemented!()
        }
        fn set_correction(&mut self, _c: &scope_core::selfcal::Correction) {
            unimplemented!()
        }
    }

    #[test]
    fn restart_follows_the_outcome_and_clears_the_last_measure_results() {
        let s = Setup::default();
        for ok in [true, false] {
            let mut ac = EngineModel::new(ok, false);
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
        *app.user = user;
        // held: a pan, no start
        let mut ac = EngineModel::new(true, true);
        app.acq_setup = Some(shown);
        app.restart_with(&mut ac);
        assert_eq!((ac.starts, app.acq_setup.map(|a| a.h_pos_ps)), (0, Some(user.h_pos_ps)));
        // running: a restart with the user's setup
        let mut ac = EngineModel::new(true, false);
        app.acq_setup = Some(shown);
        app.restart_with(&mut ac);
        assert_eq!((ac.starts, app.acq_setup), (1, Some(user)));
        // nothing started: the start is tried again
        app.acq_setup = None;
        app.restart_with(&mut ac);
        assert_eq!((ac.starts, app.acq_setup), (2, Some(user)));
    }

    /// The jump of the event list on a stopped roll record: the user would find the chosen frame
    /// beside the screen centre.
    #[test]
    fn the_list_jump_centres_the_frame_on_a_stopped_roll() {
        use scope_core::acq::{AcqMode, ROLL_FROM_TB};
        for mode in [AcqMode::Sample, AcqMode::Peak] {
            let shown = Setup { tb: ROLL_FROM_TB, mode, ..Setup::default() };
            assert!(shown.roll());
            let depth = shown.acq().depth.samples();
            for sample in [0, depth / 4, depth / 2, 3 * depth / 4, depth - 1] {
                let mut app = App::new(shown, UserSettings::new());
                app.acq_setup = Some(shown);
                let mut ac = EngineModel::new(true, true);
                assert!(app.list_jump(&mut ac, sample));
                let win = scope_core::setup::display_window(&app.acq_setup.unwrap(), &ac.record());
                let (first, half) = (win.first(), win.half_span() as i32);
                // a frame less than half a screen from an end of the record: the pan limit
                let last = depth as i32 - win.span() as i32;
                let wanted = (sample as i32 - half).clamp(0, last);
                assert!(
                    (first - wanted).abs() <= 1, // Peak: whole pairs
                    "{mode:?}, sample {sample} of {depth}: centre {}, wanted {}",
                    win.centre(),
                    wanted + half
                );
            }
        }
    }

    /// Up / Down on a stopped record: a time base the picture takes at once brings no "applies at
    /// Run", one outside the limits of the record does; Run starts with the user's time base.
    #[test]
    fn a_time_base_the_held_record_shows_brings_no_note() {
        use scope_core::timebase::Tb;
        let shown = Setup { tb: Tb::Ms2, ..Setup::default() };
        let mut app = App::new(shown, UserSettings::new());
        app.acq_setup = Some(shown);
        let mut ac = EngineModel::new(true, true);
        for (tb, note) in [(Tb::Ms1, None), (Tb::Ms5, Some(Message::AppliesAtRun)), (Tb::Ms2, None)]
        {
            app.user.tb = tb;
            app.restart_with(&mut ac);
            assert_eq!(app.take_start_note(), note, "{}", tb.label());
            assert_eq!((ac.starts, app.acq_setup), (0, Some(shown)));
        }
        app.user.tb = Tb::Ms1;
        app.restart_with(&mut ac);
        assert!(app.run_stop_shown(&mut ac));
        assert_eq!((ac.starts, app.acq_setup.map(|s| s.tb)), (1, Some(Tb::Ms1)));
    }

    /// A sweep difference restarts a held record (a finished Single re-armed by choosing Single);
    /// another deferred field (coupling here) does not.
    #[test]
    fn restart_with_pans_after_a_deferred_change() {
        // held, the V/div differs (deferred to RUN) and h_pos moved: the record pans, no start, the
        // shown range stays, the note is asked
        let shown = Setup::default();
        let mut user = Setup { h_pos_ps: shown.h_pos_ps + 1000, ..shown };
        user.ch[0].range = shown.ch[0].range + 1;
        let mut app = App::new(user, UserSettings::new());
        app.acq_setup = Some(shown);
        let mut ac = EngineModel::new(true, true);
        app.restart_with(&mut ac);
        assert_eq!(ac.starts, 0);
        let now = app.acq_setup.unwrap();
        assert_eq!((now.h_pos_ps, now.ch[0].range), (user.h_pos_ps, shown.ch[0].range));
        assert_eq!(app.take_start_note(), Some(Message::AppliesAtRun));
        // RUN starts with the full user Setup
        assert!(app.changed_in_stop());
    }

    #[test]
    fn restart_with_a_sweep_difference_restarts_a_held_record() {
        use scope_core::acq::Sweep;
        let shown = Setup { sweep: Sweep::Single, ..Setup::default() };
        let mut ac = EngineModel::new(true, true);
        let mut app = App::new(shown, UserSettings::new());
        (app.acq_setup, app.armed_sweep) = (Some(shown), shown.sweep); // as after its start
        *app.user = Setup { sweep: Sweep::Auto, ..shown };
        app.restart_with(&mut ac);
        assert_eq!(
            (ac.starts, app.acq_setup),
            (1, Some(*app.user)),
            "held, sweep changed: restart"
        );
        // the same user Setup with only the h_pos moved: still a pan (sweep equal)
        app.user.h_pos_ps += 1000;
        app.restart_with(&mut ac);
        assert_eq!(ac.starts, 1, "held, h_pos only: pan, no start");
    }

    /// RUN on a held record while the ADC sends nothing: the user would lose the record, or see a
    /// line that is no signal, or not learn why nothing runs. A Setup changed in STOP waits on.
    #[test]
    fn run_with_the_adc_down_keeps_the_record_and_starts_the_adc_again() {
        let shown = Setup::default();
        for h_pos_ps in [shown.h_pos_ps, shown.h_pos_ps + 1000] {
            // `Image` stands for `AdcDown`, which has no value on a board whose ADC is never down
            let adc_down = Some(StartRefused::Image);
            let mut ac = EngineModel { adc_down, ..EngineModel::new(true, true) };
            let mut app = App::new(Setup { h_pos_ps, ..shown }, UserSettings::new());
            app.acq_setup = Some(shown);
            assert!(!app.run_stop_shown(&mut ac));
            assert_eq!((ac.starts, ac.adc_retries, app.acq_setup), (0, 1, Some(shown)));
            assert_eq!(app.take_start_note(), Some(Message::FpgaImageBad));
        }
    }

    /// `:RUN` that starts nothing is an error for the host, with and without a held record.
    #[test]
    fn a_remote_run_with_the_adc_down_is_an_error() {
        let shown = Setup::default();
        for held in [Some(shown), None] {
            let adc_down = Some(StartRefused::Image);
            let mut ac = EngineModel { adc_down, ..EngineModel::new(false, true) };
            let mut app = App::new(shown, UserSettings::new());
            app.acq_setup = held;
            let run = crate::command::Command::RunStop { stop: false };
            assert_eq!(app.apply(run, &mut ac), Err(scpi::Error::HARDWARE_MISSING));
            assert_eq!((ac.adc_retries, app.acq_setup), (1, held));
        }
    }

    #[test]
    fn autoset_begin_runs_only_on_a_started_acquisition() {
        let user = Setup::default();
        for ok in [true, false] {
            let mut ac = EngineModel::new(ok, false);
            let mut app = App::new(user, UserSettings::new());
            app.acq_setup = Some(user);
            app.autoset_begin(&mut ac, 100);
            assert_eq!((app.autoset.is_some(), app.acq_setup.is_some(), ac.starts), (ok, ok, 1));
        }
    }
}
