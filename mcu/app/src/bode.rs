//! The frequency-response sweep in the app (plan scope_core::bode): Go starts it on the next
//! measure tick (the menu sets `UserSettings::bode_running` and takes the Trend lane); each fresh
//! measure update may finish a point (gain CH2 / CH1 of the tone bins, measure::pair_value), the
//! generator steps to the next frequency; at the end or on Stop / Trend off the generator goes back
//! to its frequency at Go (its output stays on; one found off mid-sweep ends it, staying off). A Go
//! or point the generator cannot play ends with its reason in the note line; while a file load runs
//! the sweep waits. The fw plots the returned points into the Trend ring (hold::Hold::trend_push)
//! and stops the measure Trend pushing while the plot owns the lane (`bode_plot`).
use crate::command::{App, Ports};
use scope_core::bode::{Point, Step};
use scope_core::channel::ChannelId;
use scope_core::gen_settings::{Field, GenSettings};
use scope_core::measure::{self, Kind, Value};
use ui::note::{BodeRefused, Message, Note};

mod cold;

/// The measures-mask bits of the two-channel kinds (Gain, Phase, Delay).
const PAIR_KINDS: u32 =
    1 << Kind::Gain.index() | 1 << Kind::Phase.index() | 1 << Kind::Delay.index();

impl App {
    /// The tone the take-run's measure reads bin (fpgamap::take_run::TakeRunner::set_tone): the
    /// generator frequency while its output is on and a Gain / Phase / Delay type is chosen, a
    /// remote pair query was asked (`pair_asked` = `Instrument::pair_asked`, its one owner), the
    /// sweep or the gain measurement of the ADC halves (`half_gain`) runs; else None (no per-sample
    /// cost).
    pub fn tone_uhz(&self, pair_asked: bool) -> Option<u64> {
        (self.gen.on
            && (pair_asked
                || self.settings.measures() & PAIR_KINDS != 0
                || self.bode.active()
                || self.selfcal.gain_running()))
        .then(|| self.gen.f_uhz())
    }

    /// The sweep's plot owns the Trend lane (running or finished, while Trend is on): the measure
    /// Trend does not push.
    pub fn bode_plot(&self) -> bool {
        self.bode.plot() && self.settings.trend()
    }

    /// The sweep state (progress readout, tests).
    pub fn bode(&self) -> &scope_core::bode::Sweep {
        &self.bode
    }

    /// One measure tick (`fresh` = a new update in `meas_last`): starts / stops the sweep as the
    /// run bit says, and with a fresh update maybe finishes a point (Some = plot it). `note` (at
    /// `ms`) says why a Go or a point was refused.
    #[inline]
    pub fn bode_tick<P: Ports>(
        &mut self,
        ports: &mut P,
        note: &mut Note,
        ms: u32,
        fresh: bool,
    ) -> Option<Point> {
        // hot check (every tick): no run bit, no sweep, no plot to release (Trend off): nothing
        if !self.settings.bode_running()
            && !self.bode.active()
            && !(self.bode.plot() && !self.settings.trend())
        {
            return None;
        }
        self.bode_tick_cold(ports, note, ms, fresh)
    }

    /// What the running sweep makes of the newest measure update; None = no fresh one.
    #[inline(always)] // one caller, cold
    fn bode_measured(&mut self, fresh: bool) -> Option<Step> {
        let setup = self.acq_setup.filter(|_| fresh)?;
        let steps = [0, 1].map(|c| {
            self.meas_last[c]
                .filter(|_| setup.ch[c].on)
                .and_then(|u| u.levels.tone)
                .map(|b| b.step.get())
        });
        let probe = ChannelId::each(|c| self.settings.probe(c));
        let gain = match measure::pair_value(&self.meas_last, &setup, probe, Kind::Gain) {
            Some(Value::MilliDb(m)) => Some(m as i32),
            _ => None,
        };
        Some(self.bode.measured(steps, setup.acq().derive().rate_milli_sps(), gain))
    }

    /// The generator steps to a point of the sweep (`on`: the first one switches the output on). A
    /// frequency above the shape's limit or a refused write ends the sweep; the note says why.
    #[inline(always)] // one caller, cold
    fn bode_point<P: Ports>(
        &mut self,
        ports: &mut P,
        note: &mut Note,
        ms: u32,
        f_uhz: u64,
        on: bool,
    ) {
        let max_uhz = self.gen.shape().max_uhz();
        if f_uhz > max_uhz {
            note.show(ms, Message::GenFreqMax { max_uhz, shape: self.gen.kind.name() });
        } else if self.bode_gen(ports, f_uhz, on) {
            return;
        } else {
            note.show(ms, Message::Bode(BodeRefused::Generator(self.gen_ui.state().note)));
        }
        self.bode_end(ports);
    }

    /// Ends a running sweep (Stop, output found off, a refused point, a frequency the user set,
    /// `App::idle_for_selfcal`, `Start::ImageLoaded`): run bit cleared, the generator back to the
    /// values from before Go (a value the user changed stays, a frequency too: then the values
    /// given back are clamped to it). Output off: the values go into the settings only (the next
    /// output-on writes it all); output on: through the generator write, which a file load refuses:
    /// then the sweep stays and the first tick after the load ends it. Never switches the output
    /// on.
    pub(crate) fn bode_end<P: Ports>(&mut self, ports: &mut P) {
        self.settings.set_bode_running(false); // also a Go whose first tick has not run yet
        if self.gen.on && ports.arb_loading() {
            return;
        }
        if self.bode.stop() {
            self.bode_restore_gen(ports);
        }
    }

    /// What a settings record holds of the generator: while a sweep runs the values from before Go,
    /// not the sweep's points.
    pub fn saved_gen_bytes(&self) -> scope_core::gen_settings::GenSaved {
        let mut gen = *self.gen;
        if self.bode.active() {
            self.bode.give_back(&mut gen);
        }
        gen.saved_bytes()
    }

    /// The generator back to the settings from before Go (the user's changes during the sweep stay,
    /// `Sweep::give_back`); the output state as it is.
    pub(super) fn bode_restore_gen<P: Ports>(&mut self, ports: &mut P) {
        let mut end = *self.gen;
        self.bode.give_back(&mut end);
        if self.gen.on {
            self.bode_write(ports, end);
        } else {
            *self.gen = end;
        }
    }

    /// The generator at `f_uhz` (output on with `on`, else as it is); false = refused (a file load
    /// runs, write failed).
    fn bode_gen<P: Ports>(&mut self, ports: &mut P, f_uhz: u64, on: bool) -> bool {
        let mut next = *self.gen;
        next.set(Field::Freq, f_uhz as i64);
        next.on |= on;
        self.bode_write(ports, next)
    }

    /// The generator becomes `next`; false = refused.
    fn bode_write<P: Ports>(&mut self, ports: &mut P, next: GenSettings) -> bool {
        let before = *self.gen;
        let written = self.gen_put(ports, &before, next).is_ok();
        // a refused write leaves its settings: still the sweep's
        self.bode.wrote(&self.gen);
        written
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use crate::command::{Command, FftView};
    use crate::command_tests::Unit;
    use core::num::NonZeroU32;
    use scope_core::bode::step_of;
    use scope_core::gen_settings::{GenSettings, Kind as GenKind, ModField, ModMode};
    use scope_core::meas_stream::SignalLevels;
    use scope_core::measure::StatsRaw;
    use scope_core::tone::Bin;

    /// A measure update whose two-channel bin sits at `f_uhz` (CH2 half the amplitude of CH1, in
    /// phase).
    fn bins(setup: &scope_core::setup::Setup, f_uhz: u64, amp: i32) -> Option<measure::Update> {
        let step = NonZeroU32::new(step_of(f_uhz, setup.acq().derive().rate_milli_sps())).unwrap();
        let levels = SignalLevels {
            n: 1000,
            min: -10,
            max: 10,
            top: 8,
            base: -8,
            sum: 0,
            sq: 0,
            tone: Some(Bin { re: amp, im: 0, step }),
        };
        Some(measure::Update { levels, timing: None, run_mean: None, stats: StatsRaw::default() })
    }

    /// A unit with the generator on at 7 kHz, both channels shown, Trend on and Go pressed (Start
    /// 100 Hz, Stop 10 kHz, 50 points).
    fn go() -> Unit {
        let mut u = Unit::boot();
        let mut setup = u.app.acq_setup.unwrap();
        setup.ch[0].on = true;
        setup.ch[1].on = true;
        u.app.acq_setup = Some(setup);
        u.app.gen.on = true;
        u.app.gen.set(Field::Freq, 7_000_000_000);
        u.app.settings.set_trend(true);
        u.app.settings.set_bode(0, 1);
        u.app.settings.set_bode(1, 1);
        u.app.settings.set_bode(2, 0);
        u.app.settings.set_bode_running(true);
        u
    }

    fn feed(u: &mut Unit, f_uhz: u64) -> Option<Point> {
        let setup = u.app.acq_setup.unwrap();
        u.app.meas_last = [bins(&setup, f_uhz, 16384), bins(&setup, f_uhz, 8192)];
        tick(u, true)
    }

    /// One measure tick of the unit (fw pass/measure.rs `bode_tick`).
    fn tick(u: &mut Unit, fresh: bool) -> Option<Point> {
        u.app.bode_tick(&mut u.engine, &mut u.note, 0, fresh)
    }

    /// Two fresh updates at the generator's frequency: the point of an unhindered sweep.
    fn point(u: &mut Unit) -> Option<Point> {
        let f = u.app.gen.f_uhz();
        feed(u, f);
        feed(u, f)
    }

    const USER_UHZ: u64 = 7_000_000_000;

    fn sweep_ended_at_the_user_frequency(u: &Unit) {
        assert!(!u.app.bode.active() && !u.app.settings.bode_running(), "no sweep, F1 reads Go");
        assert_eq!(u.app.gen.f_uhz(), USER_UHZ, "the frequency from before Go");
    }

    /// Measure Source Math with Math on: the runs measure the Math stream, but not during an
    /// autoset, a Self-cal or a Bode sweep (they read the channel measures; fw take_run/hot.rs
    /// `loop_start`), and again after each.
    #[test]
    fn the_runs_measure_the_channels_while_a_sweep_an_autoset_or_a_selfcal_runs() {
        let mut u = go();
        u.app.settings.set_bode_running(false);
        u.app.settings.set_math(1);
        u.app
            .settings
            .set(scope_core::user::Setting::MeasureSource, scope_core::user::MEASURE_SOURCE_MATH);
        assert!(u.app.runs_measure_math(), "idle: the user's Math source");
        u.app.settings.set_bode_running(true);
        assert!(!u.app.runs_measure_math(), "Bode sweep");
        u.app.settings.set_bode_running(false);
        assert!(u.app.runs_measure_math(), "the setting is used again after the sweep");
        u.app.autoset_begin(&mut u.engine, 0);
        assert!(u.app.autoset().is_some(), "an autoset runs");
        assert!(!u.app.runs_measure_math(), "autoset");
        u.app.autoset = None;
        assert!(u.app.runs_measure_math(), "after the autoset");
        assert!(u.app.selfcal_begin(&mut u.engine, 0).is_ok(), "a Self-cal run starts");
        assert!(!u.app.runs_measure_math(), "Self-cal");
        u.app.selfcal = crate::selfcal::SelfCalState::Idle;
        assert!(u.app.runs_measure_math(), "after the Self-cal");
        assert!(u.app.settings.measure_math(), "the user's choice was never changed");
    }

    /// Go in the menu with Stop not above Start: Math and the FFT view keep their lane, the
    /// generator is not touched, the note line names the reason. With a good range Go takes the
    /// lane.
    #[test]
    fn go_with_stop_not_above_start_keeps_math_and_fft_and_says_why() {
        use ui::menu::Key;
        for math in [true, false] {
            let mut u = go();
            u.app.settings.set_bode_running(false);
            u.app.settings.set_trend(false);
            u.app.settings.set_bode(0, 4); // Start 100 kHz, Stop 10 kHz
            let mut keys = [Key::Measure, Key::F4, Key::F2, Key::F4].to_vec();
            if math {
                u.app.settings.set_math(1);
            } else {
                keys.splice(0..0, [Key::Measure, Key::F3, Key::F1]); // the FFT view on
            }
            for k in keys {
                u.key(k);
            }
            let fft_on = |u: &Unit| u.engine.fft_view().is_some_and(|v| v.on);
            assert_eq!(fft_on(&u), !math, "the lane before Go");
            u.key(Key::F1);
            tick(&mut u, false);
            assert_eq!(u.app.settings.math(), u8::from(math), "Math keeps the lane");
            assert_eq!(fft_on(&u), !math, "the FFT view stays");
            assert!(!u.app.settings.trend(), "no Trend lane for a sweep that does not run");
            assert_eq!(u.note.text(), Some("Bode: Stop must be above Start"));
            sweep_ended_at_the_user_frequency(&u);
            u.app.settings.set_bode(0, 1); // Start 100 Hz
            u.key(Key::F1);
            tick(&mut u, false);
            assert!(u.app.bode.active() && u.app.settings.trend() && u.app.settings.math() == 0);
            assert_eq!(u.note.text(), None);
        }
    }

    /// A generator frequency the user sets mid-sweep (key, SCPI: `Command::Gen`) ends the sweep: no
    /// gap point, and neither the next point nor the way back writes over it. Stop in the same pass
    /// as the change keeps it too.
    #[test]
    fn a_frequency_the_user_sets_mid_sweep_ends_it_and_stays() {
        let set_freq = |u: &mut Unit, f: i64| {
            let mut next = *u.app.gen;
            next.set(Field::Freq, f);
            assert_eq!(u.app.apply(Command::Gen(next), &mut u.engine), Ok(true));
        };
        let mut u = go();
        tick(&mut u, false);
        assert!(point(&mut u).is_some());
        set_freq(&mut u, 3_000_000_000);
        for _ in 0..3 {
            assert_eq!(feed(&mut u, 3_000_000_000), None, "no point, no gap");
        }
        assert!(!u.app.bode.active() && !u.app.settings.bode_running(), "the sweep ended");
        assert_eq!(u.app.gen.f_uhz(), 3_000_000_000, "the user's frequency stays");
        let mut u = go();
        tick(&mut u, false);
        assert!(point(&mut u).is_some());
        set_freq(&mut u, 3_000_000_000);
        u.app.settings.set_bode_running(false);
        tick(&mut u, false);
        assert_eq!(
            u.app.gen.f_uhz(),
            3_000_000_000,
            "Stop in the same pass: not the one before Go"
        );
    }

    /// Stop while a file load runs: the generator refuses the way back until the load ends; then
    /// the first tick writes it.
    #[test]
    fn stop_during_a_file_load_restores_after_it() {
        let mut u = go();
        tick(&mut u, false);
        assert!(point(&mut u).is_some());
        u.engine.arb.loading = true;
        u.app.settings.set_bode_running(false);
        for _ in 0..5 {
            tick(&mut u, false);
        }
        u.engine.arb.loading = false;
        tick(&mut u, false);
        sweep_ended_at_the_user_frequency(&u);
        assert!(u.app.gen.on);
    }

    /// Go on a file waveform with the output off starts its load, and Go may come while one runs:
    /// the sweep waits (no point, no gap) and goes on after the load.
    #[test]
    fn the_sweep_waits_for_a_file_load() {
        let mut u = go();
        u.engine.arb.loading = true;
        tick(&mut u, false);
        assert!(!u.app.bode.active() && u.app.settings.bode_running(), "Go waits");
        u.engine.arb.loading = false;
        tick(&mut u, false);
        assert!(u.app.bode.active());
        u.engine.arb.loading = true;
        for _ in 0..30 {
            assert_eq!(feed(&mut u, USER_UHZ), None, "no gap while the file loads");
        }
        u.engine.arb.loading = false;
        assert!(point(&mut u).is_some_and(|p| p.first && p.value != scope_core::bode::GAP));
        assert!(u.app.bode.active() && u.app.settings.bode_running());
    }

    /// A generator write refused at Go or at a later point: the note names the reason, the
    /// frequency is the user's; a Go without a point gives the lane back to the measure Trend.
    #[test]
    fn a_refused_generator_write_ends_the_sweep_with_its_reason() {
        use crate::command::GenError;
        for (why, text) in [
            (GenError::NoCalibration, "No gen cal"),
            (GenError::OtherImage { id: 0xBE }, "Not clean image"),
        ] {
            for points in [0, 1] {
                let mut u = go();
                if points == 1 {
                    tick(&mut u, false);
                } else {
                    u.app.gen.on = false;
                }
                u.engine.arb.refuse = Some(why);
                assert_eq!(point(&mut u).is_some(), points == 1);
                assert_eq!(u.note.text(), Some(text));
                sweep_ended_at_the_user_frequency(&u);
                assert!(!u.app.gen.on);
                assert_eq!(u.app.bode_plot(), points == 1, "the Trend lane");
            }
        }
    }

    /// Square plays up to 6 MHz: the sweep to 10 MHz ends at the last point below it, no gaps, and
    /// the note names the limit.
    #[test]
    fn a_point_above_the_shape_limit_ends_the_sweep() {
        let mut u = go();
        u.app.gen.set_kind(scope_core::gen_settings::Kind::Square);
        u.app.settings.set_bode(1, 4); // Stop 10 MHz
        tick(&mut u, false);
        let mut top = 0;
        while u.app.bode.active() {
            top = u.app.gen.f_uhz();
            assert!(point(&mut u).is_some_and(|p| p.value != scope_core::bode::GAP));
        }
        assert!((4_500_000_000_000..6_000_000_000_000).contains(&top), "{top}");
        assert_eq!(u.note.text(), Some("Max 6.000MHz for Square"));
        sweep_ended_at_the_user_frequency(&u);
        assert!(u.app.gen.on && u.app.bode_plot(), "the points stay on the screen");
    }

    /// Go: the first tick writes the first point's frequency to the generator (output on); two
    /// fresh updates at the tone make the point (CH2 half of CH1 = -6 dB), the generator steps on;
    /// the last point restores the 7 kHz.
    #[test]
    fn go_steps_the_generator_and_plots_the_gain() {
        let mut u = go();
        assert_eq!(tick(&mut u, false), None);
        assert!(u.app.bode.active() && u.app.gen.on);
        assert_eq!(u.app.gen.f_uhz(), 100_000_000, "Start 100 Hz");
        assert!(u.app.bode_plot());
        // an update still at the previous tone (7 kHz) does not count
        assert_eq!(feed(&mut u, 7_000_000_000), None);
        assert_eq!(feed(&mut u, 100_000_000), None, "the first at the tone settles");
        let p = feed(&mut u, 100_000_000).unwrap();
        assert!((p.value + 6021).abs() <= 2 && p.first && p.cols == 6, "{p:?}");
        assert!(u.app.gen.f_uhz() > 100_000_000, "the generator stepped on");
        let mut n = 1;
        while u.app.bode.active() {
            let f = u.app.gen.f_uhz();
            feed(&mut u, f);
            if let Some(p) = feed(&mut u, f) {
                assert!(!p.first);
                n += 1;
            }
        }
        assert_eq!(n, 50, "Points 50");
        assert_eq!(u.app.gen.f_uhz(), 7_000_000_000, "the generator frequency at Go is back");
        assert!(u.app.gen.on, "its output stays on");
        assert!(!u.app.settings.bode_running(), "the run bit is cleared");
        assert!(u.app.bode_plot(), "the plot stays until Trend goes off");
        u.app.settings.set_trend(false);
        tick(&mut u, false);
        assert!(!u.app.bode_plot());
    }

    /// Stop (run bit cleared) mid-sweep restores the generator frequency; Stop not above Start
    /// never starts.
    #[test]
    fn stop_restores_and_a_bad_range_does_not_start() {
        let mut u = go();
        tick(&mut u, false);
        feed(&mut u, 100_000_000);
        feed(&mut u, 100_000_000);
        assert_ne!(u.app.gen.f_uhz(), 7_000_000_000);
        u.app.settings.set_bode_running(false);
        assert_eq!(tick(&mut u, false), None);
        assert!(!u.app.bode.active());
        assert_eq!(u.app.gen.f_uhz(), 7_000_000_000);
        // Start 100 kHz, Stop 10 kHz
        let mut u = go();
        u.app.settings.set_bode(0, 4);
        tick(&mut u, false);
        assert!(!u.app.bode.active() && !u.app.settings.bode_running());
        assert_eq!(u.app.gen.f_uhz(), 7_000_000_000, "the generator was not touched");
        // Trend off while running: stops, restores
        let mut u = go();
        tick(&mut u, false);
        u.app.settings.set_trend(false);
        tick(&mut u, false);
        assert!(!u.app.bode.active() && !u.app.settings.bode_running());
        assert_eq!(u.app.gen.f_uhz(), 7_000_000_000);
    }

    /// The tone the measure reads: the generator frequency while its output is on and a pair type
    /// or the sweep asks.
    #[test]
    fn tone_follows_the_generator_only_when_asked() {
        let mut u = go();
        assert_eq!(
            u.app.tone_uhz(false),
            None,
            "no pair type chosen and the sweep not started: no bin"
        );
        tick(&mut u, false);
        assert_eq!(u.app.tone_uhz(false), Some(100_000_000));
        u.app.gen.on = false;
        assert_eq!(u.app.tone_uhz(false), None, "output off");
        // a remote Gain / Phase / Delay query asks for the tone without a pair type or the sweep
        let mut u = go();
        assert_eq!(u.app.tone_uhz(true), Some(u.app.gen.f_uhz()), "remote ask");
        u.app.gen.on = false;
        assert_eq!(u.app.tone_uhz(true), None, "remote ask, output off");
    }

    /// A sweep running mid-way (two points done), then `end` happens; 20 further fresh ticks (each
    /// fed at the generator's frequency, as a unit that still sweeps would) leave the output off,
    /// the Go frequency and no sweep.
    fn ends_with(end: impl FnOnce(&mut Unit)) {
        let mut u = go();
        tick(&mut u, false);
        feed(&mut u, 100_000_000);
        feed(&mut u, 100_000_000);
        assert!(u.app.bode.active() && u.app.gen.on && u.app.gen.f_uhz() != 7_000_000_000);
        end(&mut u);
        for _ in 0..20 {
            let f = u.app.gen.f_uhz();
            feed(&mut u, f);
        }
        assert!(!u.app.gen.on, "the output stays off");
        assert_eq!(u.app.gen.f_uhz(), 7_000_000_000, "the frequency from before Go");
        assert!(!u.app.bode.active() && !u.app.settings.bode_running());
    }

    /// APP-146: a Self-cal refused for want of the master record changes nothing: the sweep and the
    /// generator output go on, a running autoset too, the correction and the last run's end stay.
    #[test]
    fn a_selfcal_refused_without_a_master_record_changes_nothing() {
        let mut u = go();
        assert!(u.app.selfcal_begin(&mut u.engine, 0).is_ok() && !u.app.gen.on);
        assert!(u.app.selfcal_key_cancel(&mut u.engine, &None));
        u.app.gen.on = true;
        u.app.settings.set_bode_running(true);
        tick(&mut u, true);
        let sweeps =
            |u: &Unit| u.app.gen.on && u.app.bode.active() && u.app.settings.bode_running();
        assert!(sweeps(&u) && u.app.selfcal().last().is_some());
        u.engine.correction[scope_core::channel::ChannelId::Ch1][0][0] = 7;
        let correction = u.engine.correction;
        u.engine.master = false;
        assert!(
            u.app.selfcal_begin(&mut u.engine, 100)
                == Err(ui::selfcal_note::SelfCalNote::NoCalibration)
        );
        assert!(sweeps(&u), "the sweep and its output go on");
        assert!(u.app.selfcal().last().is_some(), "the last run's end stays");
        assert_eq!(u.engine.correction, correction);

        let mut u = Unit::boot();
        u.app.autoset_begin(&mut u.engine, 0);
        u.engine.master = false;
        assert!(
            u.app.selfcal_begin(&mut u.engine, 100)
                == Err(ui::selfcal_note::SelfCalNote::NoCalibration)
        );
        assert!(u.app.autoset().is_some() && !u.app.selfcal().active(), "the autoset goes on");
    }

    /// The output switched off mid-sweep (GEN screen / SCPI = `Command::Gen` with the output off):
    /// the sweep ends on the next tick and nothing switches the output on again.
    #[test]
    fn output_off_mid_sweep_ends_it() {
        ends_with(|u| {
            let mut off = *u.app.gen;
            off.on = false;
            assert!(u.app.apply(Command::Gen(off), &mut u.engine).is_ok());
        });
    }

    /// Self-cal starts mid-sweep: the sweep ends in the command, before any further tick.
    #[test]
    fn self_cal_start_ends_the_sweep() {
        ends_with(|u| {
            u.app.idle_for_selfcal(&mut u.engine);
            assert!(!u.app.bode.active() && !u.app.gen.on);
        });
    }

    /// Self-cal starts between Go and the first tick: no sweep starts afterwards and the output
    /// stays off.
    #[test]
    fn self_cal_start_cancels_a_go_not_yet_ticked() {
        let mut u = go();
        u.app.idle_for_selfcal(&mut u.engine);
        for _ in 0..20 {
            feed(&mut u, 7_000_000_000);
        }
        assert!(!u.app.gen.on && !u.app.bode.active() && !u.app.settings.bode_running());
        assert_eq!(u.app.gen.f_uhz(), 7_000_000_000);
    }

    /// A reloaded image (fresh configuration: generator off) ends the sweep in the start sequence.
    #[test]
    fn image_loaded_ends_the_sweep() {
        ends_with(|u| {
            let _ = u.app.start(crate::command::Start::ImageLoaded { fresh: true }, &mut u.engine);
            assert!(!u.app.bode.active() && !u.app.gen.on);
        });
    }

    /// A reloaded image that keeps the generator: the sweep ends, the Go frequency is written back,
    /// the output stays on.
    #[test]
    fn image_loaded_not_fresh_restores_and_keeps_the_output() {
        let mut u = go();
        tick(&mut u, false);
        feed(&mut u, 100_000_000);
        feed(&mut u, 100_000_000);
        let _ = u.app.start(crate::command::Start::ImageLoaded { fresh: false }, &mut u.engine);
        assert!(!u.app.bode.active() && !u.app.settings.bode_running());
        assert!(u.app.gen.on);
        assert_eq!(u.app.gen.f_uhz(), 7_000_000_000);
    }

    /// Pulse 1 kHz, Rise and Fall 100 us, output on.
    fn pulse_before() -> GenSettings {
        let mut g = GenSettings::new();
        g.set_kind(GenKind::Pulse);
        g.set(Field::Freq, 1_000_000_000);
        g.set(Field::Rise, 100_000);
        g.set(Field::Fall, 100_000);
        g.on = true;
        assert_eq!(
            (g.get(Field::Rise), g.get(Field::Fall)),
            (100_000, 100_000),
            "Rise and Fall in ns"
        );
        g
    }

    /// Burst of one cycle at 1 kHz with the shortest burst period the carrier allows.
    fn burst_before() -> GenSettings {
        let mut g = GenSettings::new();
        g.set(Field::Freq, 1_000_000_000);
        g.set_mod_mode(ModMode::Burst);
        g.set_mod(ModField::Cycles, 1);
        g.set_mod(ModField::Period, 1);
        g.on = true;
        assert_eq!(g.modulation().burst_period_us(), g.modulation().burst_min_us(1_000_000_000));
        g
    }

    /// Go with `before` as the generator and the menu's Start / Stop option indices.
    fn go_from(before: GenSettings, start: u8, stop: u8) -> Unit {
        let mut u = go();
        *u.app.gen = before;
        u.app.settings.set_bode(0, start);
        u.app.settings.set_bode(1, stop);
        u
    }

    /// Ticks until the sweep is over (each point fed at the generator's frequency).
    fn run_to_end(u: &mut Unit) {
        tick(u, false);
        for _ in 0..400 {
            if !u.app.bode.active() {
                return;
            }
            point(u);
        }
        panic!("the sweep does not end");
    }

    /// Three points done, then `end` (Stop, an error): the whole generator is as before Go.
    fn midway_then(before: GenSettings, start: u8, stop: u8, end: impl FnOnce(&mut Unit)) {
        let mut u = go_from(before, start, stop);
        tick(&mut u, false);
        for _ in 0..3 {
            point(&mut u);
        }
        assert_ne!(u.app.gen.f_uhz(), before.f_uhz(), "the sweep is on its way");
        end(&mut u);
        assert!(!u.app.bode.active() && !u.app.settings.bode_running());
        // a refused write turns the output off (`App::apply`); nothing else differs
        let mut after = *u.app.gen;
        after.on = before.on;
        assert_eq!(after, before);
    }

    /// The sweep clamps Rise, Fall and the burst period with each frequency; none of it stays after
    /// the end, Stop or an error.
    #[test]
    fn the_whole_generator_is_as_before_go_after_the_end_stop_and_an_error() {
        // Pulse 100 Hz .. 1 MHz
        let before = pulse_before();
        let mut u = go_from(before, 1, 3);
        run_to_end(&mut u);
        assert_eq!(*u.app.gen, before, "the end");
        midway_then(before, 1, 3, |u| {
            u.app.settings.set_bode_running(false);
            tick(u, false);
        });
        midway_then(before, 1, 3, |u| {
            u.engine.arb.refuse = Some(crate::command::GenError::NoCalibration);
            point(u);
        });
        // a short burst period, Start 10 Hz (the period clamps up to 100 ms and more)
        let before = burst_before();
        let mut u = go_from(before, 0, 0);
        run_to_end(&mut u);
        assert_eq!(*u.app.gen, before, "burst: the end");
        midway_then(before, 0, 0, |u| {
            u.app.settings.set_bode_running(false);
            tick(u, false);
        });
    }

    /// A generator value the user changes during the sweep stays after it (the same as before the
    /// fix); the rest is as before Go.
    #[test]
    fn a_value_the_user_changes_during_the_sweep_stays_after_it() {
        let before = pulse_before();
        let mut u = go_from(before, 1, 3);
        tick(&mut u, false);
        for _ in 0..3 {
            point(&mut u);
        }
        let mut next = *u.app.gen;
        next.set(Field::Rise, 20_000);
        assert_eq!(u.app.apply(Command::Gen(next), &mut u.engine), Ok(true));
        for _ in 0..3 {
            point(&mut u);
        }
        u.app.settings.set_bode_running(false);
        tick(&mut u, false);
        let mut want = before;
        want.set(Field::Rise, 20_000);
        assert_eq!(*u.app.gen, want);
    }

    /// A sweep from 100 Hz cuts the FM Deviation of a 100 kHz carrier: the end and Stop give it
    /// back; one the user sets during the sweep stays.
    #[test]
    fn the_deviation_is_back_after_the_sweep_unless_the_user_set_it() {
        let mut before = GenSettings::new();
        before.set(Field::Freq, 100_000_000_000);
        before.set_mod_mode(ModMode::Fm);
        before.set_mod(ModField::Dev, 5_000);
        before.on = true;
        let mut u = go_from(before, 1, 1); // 100 Hz .. 10 kHz
        tick(&mut u, false);
        assert_eq!(u.app.gen.modulation().get(ModField::Dev), 99, "the first point cuts it");
        run_to_end(&mut u);
        assert_eq!(*u.app.gen, before, "the end");
        midway_then(before, 1, 1, |u| {
            u.app.settings.set_bode_running(false);
            tick(u, false);
        });
        let mut u = go_from(before, 1, 1);
        tick(&mut u, false);
        u.scpi(":FUNCtion:FM:DEViation 50");
        run_to_end(&mut u);
        let mut want = before;
        want.set_mod(ModField::Dev, 50);
        assert_eq!(*u.app.gen, want, "the user's");
    }

    /// What the settings saver records of the generator (`Saver::note`).
    fn recorded_gen(app: &App) -> scope_core::gen_settings::GenSaved {
        app.saved_gen_bytes()
    }

    /// A settings record written mid-sweep holds the generator from before Go; so does the one
    /// after the end.
    #[test]
    fn a_record_written_during_a_sweep_holds_the_generator_from_before_go() {
        let before = pulse_before();
        let mut u = go_from(before, 1, 3);
        tick(&mut u, false);
        for _ in 0..3 {
            point(&mut u);
            assert_eq!(recorded_gen(&u.app), before.saved_bytes());
        }
        run_to_end(&mut u);
        assert_eq!(recorded_gen(&u.app), before.saved_bytes());
    }

    /// The user sets the generator as a key does (`Command::Gen`) while the sweep runs.
    fn user_gens(u: &mut Unit, edit: impl FnOnce(&mut GenSettings)) {
        let mut next = *u.app.gen;
        edit(&mut next);
        assert_eq!(u.app.apply(Command::Gen(next), &mut u.engine), Ok(true));
    }

    /// DC selected during the sweep (Sine 4000 mV at High Z, peak 2500 mV), the Offset set in it:
    /// a record written then and the generator after the end hold the same levels, the Offset the
    /// user set (not the High clipped to the peak: 1250 mV, 2500 mV amplitude).
    #[test]
    fn a_sweep_ending_in_dc_keeps_the_offset_and_the_record_agrees() {
        for (offset, want) in [(Some(2000), 2000), (None, 0)] {
            let mut before = GenSettings::new();
            before.set_high_z(true);
            before.set(Field::Ampl, 4000);
            before.on = true;
            let mut u = go_from(before, 1, 1);
            tick(&mut u, false);
            user_gens(&mut u, |g| g.set_kind(GenKind::Dc));
            if let Some(o) = offset {
                user_gens(&mut u, |g| {
                    g.set(Field::Offset, o);
                });
            }
            let recorded = recorded_gen(&u.app);
            run_to_end(&mut u);
            assert_eq!(recorded_gen(&u.app), recorded, "the record after the end, {offset:?}");
            assert_eq!(
                (u.app.gen.kind, u.app.gen.get(Field::Offset), u.app.gen.get(Field::Ampl)),
                (GenKind::Dc, want, 10),
                "{offset:?}"
            );
            let mut h = GenSettings::new();
            assert!(h.restore(&recorded));
            assert_eq!(h.get(Field::Offset), want, "restored, {offset:?}");
        }
    }

    /// DC selected during the sweep (Go in Sine 4000 mV, or in DC with 4000 mV held), the Offset
    /// set in it, Sine selected again: the generator shows 1000 mV around 2000 mV, a record
    /// written then and the generator after the end hold the same (not 2500 mV around 1250 mV).
    #[test]
    fn a_sweep_left_to_sine_keeps_the_offset_and_the_record_agrees() {
        for go_in_dc in [false, true] {
            let mut before = GenSettings::new();
            before.set_high_z(true);
            before.set(Field::Ampl, 4000);
            if go_in_dc {
                before.set_kind(GenKind::Dc);
            }
            before.on = true;
            let mut u = go_from(before, 1, 1);
            tick(&mut u, false);
            if !go_in_dc {
                user_gens(&mut u, |g| g.set_kind(GenKind::Dc));
            }
            user_gens(&mut u, |g| {
                g.set(Field::Offset, 2000);
            });
            user_gens(&mut u, |g| g.set_kind(GenKind::Sine));
            let recorded = recorded_gen(&u.app);
            run_to_end(&mut u);
            let got = (u.app.gen.kind, u.app.gen.get(Field::Ampl), u.app.gen.get(Field::Offset));
            assert_eq!(got, (GenKind::Sine, 1000, 2000), "dc {go_in_dc}");
            assert_eq!(recorded_gen(&u.app), recorded, "the record after the end, dc {go_in_dc}");
            let mut h = GenSettings::new();
            h.set_high_z(true);
            assert!(h.restore(&recorded));
            assert_eq!((h.get(Field::Ampl), h.get(Field::Offset)), (1000, 2000), "restored");
        }
    }

    /// Go in DC with 1000 mV held before it, Sine selected during the sweep: the end gives 1000 mV.
    #[test]
    fn a_sweep_left_to_sine_from_dc_gives_the_amplitude_held() {
        let mut before = GenSettings::new();
        before.set(Field::Ampl, 1000);
        before.set_kind(GenKind::Dc);
        before.on = true;
        let mut u = go_from(before, 1, 1);
        tick(&mut u, false);
        user_gens(&mut u, |g| g.set_kind(GenKind::Sine));
        let recorded = recorded_gen(&u.app);
        run_to_end(&mut u);
        assert_eq!((u.app.gen.kind, u.app.gen.get(Field::Ampl)), (GenKind::Sine, 1000));
        assert_eq!(recorded_gen(&u.app), recorded, "the record after the end");
        let mut h = GenSettings::new();
        assert!(h.restore(&recorded));
        assert_eq!(h.get(Field::Ampl), 1000, "restored");
    }

    /// Points until the sweep's frequency is above 100 kHz: Rise, Fall and the burst period are
    /// clamped by it.
    fn run_above_100_khz(u: &mut Unit) {
        tick(u, false);
        for _ in 0..400 {
            if u.app.gen.f_uhz() > 100_000_000_000 {
                return;
            }
            point(u);
        }
        panic!("the sweep does not get above 100 kHz");
    }

    /// The user sets 3 kHz as a key does (`Command::Gen`, the values as shown) or as SCPI does.
    fn user_sets_3_khz(u: &mut Unit, by_scpi: bool) {
        if by_scpi {
            u.scpi(":FUNCtion:FREQuency 3000");
        } else {
            let mut next = *u.app.gen;
            next.set(Field::Freq, 3_000_000_000);
            assert_eq!(u.app.apply(Command::Gen(next), &mut u.engine), Ok(true));
        }
        assert_eq!(u.app.gen.f_uhz(), 3_000_000_000, "the user's frequency is in");
        tick(u, false); // the sweep sees it and ends
        assert!(!u.app.bode.active() && !u.app.settings.bode_running(), "the sweep ended");
    }

    /// A frequency the user sets during the sweep ends it: Rise, Fall and the burst period the
    /// sweep clamped come back (they fit 3 kHz), the user's frequency stays.
    #[test]
    fn a_frequency_the_user_sets_during_the_sweep_gets_the_clamped_values_back() {
        for by_scpi in [false, true] {
            let before = pulse_before();
            let mut u = go_from(before, 1, 3);
            run_above_100_khz(&mut u);
            assert!(u.app.gen.get(Field::Rise) < 100_000, "the sweep clamped Rise");
            user_sets_3_khz(&mut u, by_scpi);
            let mut want = before;
            want.set(Field::Freq, 3_000_000_000);
            want.set(Field::Rise, 100_000);
            want.set(Field::Fall, 100_000);
            assert_eq!(
                (u.app.gen.get(Field::Rise), u.app.gen.get(Field::Fall)),
                (100_000, 100_000),
                "scpi {by_scpi}: Rise and Fall as before Go"
            );
            assert_eq!(*u.app.gen, want, "scpi {by_scpi}");

            let before = burst_before();
            let mut u = go_from(before, 0, 0);
            tick(&mut u, false);
            for _ in 0..3 {
                point(&mut u);
            }
            let swept = u.app.gen.modulation().burst_period_us();
            assert_ne!(swept, before.modulation().burst_period_us(), "the sweep clamped it");
            user_sets_3_khz(&mut u, by_scpi);
            assert_eq!(
                u.app.gen.modulation().burst_period_us(),
                before.modulation().burst_period_us(),
                "scpi {by_scpi}: the burst period as before Go"
            );
            let mut want = before;
            want.set(Field::Freq, 3_000_000_000);
            assert_eq!(*u.app.gen, want, "scpi {by_scpi}");
        }
    }

    /// Go with `before` from 100 Hz to 1 MHz, the messages of the user above 100 kHz (each one an
    /// edit, with points between them), then Stop.
    fn swept_with_edits(before: GenSettings, edits: &[&str]) -> GenSettings {
        let mut u = go_from(before, 1, 3);
        run_above_100_khz(&mut u);
        for edit in edits {
            let shown = *u.app.gen;
            u.scpi(edit);
            assert_ne!(*u.app.gen, shown, "{edit}");
            point(&mut u);
        }
        assert!(u.app.bode.active(), "the sweep goes on");
        u.app.settings.set_bode_running(false);
        tick(&mut u, false);
        *u.app.gen
    }

    /// A Duty the user sets during the sweep cuts both edges at the point, a Rise the Fall: only
    /// the value set is the user's, the cut ones come back as far as the carrier allows.
    #[test]
    fn a_value_cut_by_an_edit_during_the_sweep_comes_back() {
        let before = pulse_before(); // 1 kHz, Rise = Fall = 100 us
        let mut want = before;
        want.set(Field::Duty, 100);
        assert_eq!(swept_with_edits(before, &[":FUNC:DTYC 100"]), want, "Duty 10 %");
        assert_eq!((want.get(Field::Rise), want.get(Field::Fall)), (100_000, 100_000));
        let edits = [":FUNC:DTYC 100", ":FUNC:DTYC 500"];
        assert_eq!(swept_with_edits(before, &edits), before, "there and back");
        // the Rise takes the room of the Fall at the point (4 us of 5 us)
        let mut want = before;
        want.set(Field::Rise, 1_000);
        let edits = [":FUNC:DTYC 200", ":FUNC:RIS 0.000001", ":FUNC:DTYC 500"];
        assert_eq!(swept_with_edits(before, &edits), want, "Rise 1 us");
    }

    /// Duty 30 % leaves both edges 600 us at 1 kHz: a Rise the user sets during the sweep fits
    /// alone, not with the edge from before Go. That one gives way, as in an edit without a sweep.
    #[test]
    fn an_edge_set_during_the_sweep_is_not_cut_in_favour_of_the_other() {
        for (edit, set, other) in [
            (":FUNC:RIS 0.0004", Field::Rise, Field::Fall),
            (":FUNC:FAL 0.0004", Field::Fall, Field::Rise),
        ] {
            let mut before = pulse_before();
            before.set(Field::Duty, 300);
            before.set(set, 0);
            before.set(other, 450_000);
            let mut u = go_from(before, 1, 3);
            tick(&mut u, false);
            u.scpi(edit); // at 100 Hz both fit
            assert_eq!((u.app.gen.get(set), u.app.gen.get(other)), (400_000, 450_000));
            point(&mut u);
            u.app.settings.set_bode_running(false);
            tick(&mut u, false);
            assert_eq!((u.app.gen.get(set), u.app.gen.get(other)), (400_000, 200_000), "{edit}");
        }
    }

    /// The user changes Rise and the frequency during the sweep: both stay, Fall comes back.
    #[test]
    fn a_rise_and_a_frequency_the_user_sets_during_the_sweep_stay() {
        let before = pulse_before();
        let mut u = go_from(before, 1, 3);
        run_above_100_khz(&mut u);
        let mut next = *u.app.gen;
        next.set(Field::Rise, 2_000);
        assert_eq!(u.app.apply(Command::Gen(next), &mut u.engine), Ok(true));
        user_sets_3_khz(&mut u, false);
        let mut want = before;
        want.set(Field::Freq, 3_000_000_000);
        want.set(Field::Rise, 2_000);
        assert_eq!(*u.app.gen, want);
    }
}
