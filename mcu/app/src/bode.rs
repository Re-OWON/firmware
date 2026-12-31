//! The frequency-response sweep in the app (plan scope_core::bode): Go starts it on the next
//! measure tick (its key asks `bode_refused` before the plot takes the Trend lane). It runs its
//! own acquisition (`scope_core::bode::setup`); a fresh measure update may finish a point and step
//! the generator, a file load makes it wait. Every end (the note line says why a Go or a point was
//! refused) gives the user's generator settings and Setup back (`bode_end`); a change the user
//! makes to the acquisition ends the sweep and is what runs (`bode_leave`). The fw plots the points
//! into the Trend ring (hold::Hold::trend_push); the measure Trend does not push while the plot
//! owns the lane (`bode_plot`).
use crate::command::{App, Ports};
use scope_core::bode::{Label, Point, Step};
use scope_core::channel::ChannelId;
use scope_core::gen_settings::{Field, GenSettings};
use scope_core::measure::{self, Kind};
use ui::note::{BodeRefused, Message, Note};

mod cold;

/// The measures-mask bits of the two-channel kinds (Gain, Phase, Delay).
const PAIR_KINDS: u32 =
    1 << Kind::Gain.index() | 1 << Kind::Phase.index() | 1 << Kind::Delay.index();

impl App {
    /// The tone the take-run's measure reads bin (fpgamap::take_run::TakeRunner::set_tone): the
    /// generator frequency while its output is on and a Gain / Phase / Delay type is chosen, a
    /// remote pair query is asked (`pair_asked` = `Instrument::pair_asked`, its one owner), the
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

    /// The label of the sweep's plot while it owns the Trend lane (`bode_plot`).
    #[inline]
    pub fn bode_label(&self) -> Option<Label> {
        self.bode.label().filter(|_| self.settings.trend())
    }

    /// The sweep state.
    pub fn bode(&self) -> &scope_core::bode::Sweep {
        &self.bode
    }

    /// One measure tick (`fresh` = a new update in `meas_last`): starts / stops the sweep as the
    /// run bit says, and with a fresh update maybe finishes a point (Some = plot it). `note` (at
    /// `ms`) says why a Go or a point is refused.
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
        let gain = measure::pair_gain(&self.meas_last, &setup, probe);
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
            return self.bode_acquire(ports, note, ms);
        } else {
            note.show(ms, Message::Bode(BodeRefused::Generator(self.gen_ui.state().note)));
        }
        self.bode_end(ports);
    }

    /// Ends a running sweep (Stop, output found off, a refused point, a frequency the user set,
    /// RUN, another mode, `App::idle_for_selfcal`; `bode_leave` for what starts or holds a record
    /// itself): run bit cleared, the generator back to the values from before Go (a value the user
    /// changed stays, a frequency too: then the values given back are clamped to it). Output off:
    /// the values go into the settings only (the next output-on writes it all); output on: through
    /// the generator write, which a file load refuses: then the generator stays the sweep's and the
    /// first tick after the load ends it. Never switches the output on. The acquisition is the
    /// user's again in every case.
    pub(crate) fn bode_end<P: Ports>(&mut self, ports: &mut P) {
        self.settings.set_bode_running(false); // also a Go whose first tick has not run yet
        if !(self.gen.on && ports.arb_loading()) && self.bode.stop() {
            self.bode_restore_gen(ports);
        }
        self.bode_acquisition_back(ports);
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
    use scope_core::meas_stream::{Rail, SignalLevels};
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
            rest: None,
            sum: 0,
            sq: 0,
            tone: Some(Bin { re: amp, im: 0, step }),
            rail: Rail::HIGHEST,
        };
        Some(measure::Update {
            aliased: false,
            aliased_in_math: false,
            levels,
            timing: None,
            run_mean: None,
            stats: StatsRaw::default(),
        })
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

    /// The label counts the points of a running sweep; after the last point and after Stop it gives
    /// Start and Stop; it goes with Trend. A label that stays on the count reads as a sweep that
    /// hangs.
    #[test]
    fn the_label_counts_the_points_and_ends_as_the_range() {
        let range = Some(Label::Range { start: 1, stop: 1 });
        for stop_after in [3, 50] {
            let mut u = go();
            assert_eq!(u.app.bode_label(), None, "no sweep yet");
            tick(&mut u, false);
            for done in 0..stop_after {
                assert_eq!(u.app.bode_label(), Some(Label::Running { done, points: 0 }));
                assert!(point(&mut u).is_some());
            }
            u.app.settings.set_bode_running(false);
            tick(&mut u, false);
            assert_eq!(u.app.bode_label(), range, "after {stop_after} points");
            u.app.settings.set_trend(false);
            assert_eq!(u.app.bode_label(), None, "Trend off");
        }
    }

    fn sweep_ended_at_the_user_frequency(u: &Unit) {
        assert!(!u.app.bode.active() && !u.app.settings.bode_running(), "no sweep, F1 reads Go");
        assert_eq!(u.app.gen.f_uhz(), USER_UHZ, "the frequency from before Go");
    }

    /// Measure Source Math with Math on: the runs measure the Math stream, but not during a
    /// Self-cal or a Bode sweep (they read the channel measures; fw take_run/hot.rs
    /// `loop_start`), and again after each.
    #[test]
    fn the_runs_measure_the_channels_while_a_sweep_or_a_selfcal_runs() {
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
        assert!(u.app.selfcal_begin(&mut u.engine, 0).is_ok(), "a Self-cal run starts");
        assert!(!u.app.runs_measure_math(), "Self-cal");
        u.app.selfcal = crate::selfcal::SelfCalState::Idle;
        assert!(u.app.runs_measure_math(), "after the Self-cal");
        assert!(u.app.settings.measure_math(), "the user's choice was never changed");
    }

    /// A refused Go in the menu: Math and the FFT view keep their lane, the generator is not
    /// touched, the note line names the reason. With the reason gone Go takes the lane.
    #[test]
    fn a_refused_go_keeps_math_and_fft_and_says_why() {
        use ui::menu::Key;
        type Refuse = fn(&mut Unit);
        let refusals: [(Refuse, &str); 4] = [
            (|u| u.app.settings.set_bode(0, 4), "Bode: Stop must be above Start"),
            (|u| u.app.gen.set_kind(GenKind::Dc), "Bode: DC has no frequency"),
            (|u| u.app.gen.set_mod_mode(ModMode::Am), "Bode: Mod must be Off"),
            (|u| u.engine.arb.refuse = Some(crate::command::GenError::NoCalibration), "No gen cal"),
        ];
        for (math, (refuse, why)) in
            [true, false].into_iter().flat_map(|math| refusals.map(|r| (math, r)))
        {
            let mut u = go();
            u.app.settings.set_bode_running(false);
            u.app.settings.set_trend(false);
            let good = *u.app.gen;
            refuse(&mut u);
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
            let lane = (u.app.settings.math(), fft_on(&u), u.app.settings.trend());
            assert_eq!(lane, (u8::from(math), !math, false), "Math, FFT, Trend: {why}");
            assert_eq!(u.note.text(), Some(why));
            sweep_ended_at_the_user_frequency(&u);
            *u.app.gen = good;
            u.engine.arb.refuse = None;
            u.app.settings.set_bode(0, 1); // Start 100 Hz
            u.key(Key::F1);
            tick(&mut u, false);
            assert!(u.app.bode.active() && u.app.settings.trend() && u.app.settings.math() == 0);
            assert_eq!(u.note.text(), None);
        }
    }

    /// Go while the generator plays DC (no tone) or a modulation is on (the output leaves the
    /// frequency of the point): no sweep, the generator as it was, the reason on the note line.
    #[test]
    fn go_without_a_steady_tone_leaves_the_generator_and_says_why() {
        let with = |edit: fn(&mut GenSettings)| {
            let mut g = GenSettings::new();
            edit(&mut g);
            g
        };
        let mod_on = "Bode: Mod must be Off";
        for (before, text) in [
            (with(|g| g.set_kind(GenKind::Dc)), "Bode: DC has no frequency"),
            (with(|g| g.set_mod_mode(ModMode::Sweep)), mod_on),
            (with(|g| g.set_mod_mode(ModMode::Am)), mod_on),
            (with(|g| g.set_mod_mode(ModMode::Fm)), mod_on),
            (with(|g| g.set_mod_mode(ModMode::Burst)), mod_on),
        ] {
            let mut u = go_from(before, 1, 1);
            tick(&mut u, false);
            let (mut points, mut updates) = (0, 0);
            while u.app.bode.active() {
                // DC gives no bin; a record of a modulated tone may give one
                let empty = u.app.gen.kind == GenKind::Dc;
                let f = u.app.gen.f_uhz();
                points += u32::from(feed(&mut u, if empty { f / 2 } else { f }).is_some());
                updates += 1;
            }
            let what = (before.kind, before.modulation().mode());
            assert_eq!((points, updates, u.note.text()), (0, 0, Some(text)), "{what:?}");
            assert_eq!(*u.app.gen, before, "{text}: the output stays off");
            assert!(!u.app.settings.bode_running(), "F1 reads Go");
        }
    }

    /// DC or a modulation the user chooses while a sweep runs, on the GEN screen or by SCPI: no
    /// further point (its gain would be wrong), the reason on the note line, the points stay as
    /// after Stop. The generator is what the same choice makes of it without a sweep.
    #[test]
    fn dc_or_a_modulation_chosen_mid_sweep_ends_it_and_says_why() {
        type Choose = fn(&mut GenSettings);
        let choices: [(Choose, Option<&str>, &str); 5] = [
            (|g| g.set_kind(GenKind::Dc), Some(":FUNCtion DC"), "Bode: DC has no frequency"),
            (|g| g.set_mod_mode(ModMode::Sweep), None, "Bode: Mod must be Off"),
            (|g| g.set_mod_mode(ModMode::Am), None, "Bode: Mod must be Off"),
            (|g| g.set_mod_mode(ModMode::Fm), None, "Bode: Mod must be Off"),
            (|g| g.set_mod_mode(ModMode::Burst), None, "Bode: Mod must be Off"),
        ];
        for (choose, scpi, why) in choices {
            for by_scpi in [None, scpi].into_iter().take(1 + usize::from(scpi.is_some())) {
                let mut before = GenSettings::new();
                before.set(Field::Freq, 100_000_000_000);
                before.set_mod(ModField::Dev, 5_000);
                before.on = true;
                let mut want = before;
                choose(&mut want);
                let mut u = go_from(before, 1, 1); // 100 Hz .. 10 kHz
                tick(&mut u, false);
                for _ in 0..3 {
                    assert!(point(&mut u).is_some());
                }
                match by_scpi {
                    Some(message) => _ = u.scpi(message),
                    None => user_gens(&mut u, choose),
                }
                let mut wrong = 0;
                while u.app.bode.active() && wrong < 50 {
                    wrong += u32::from(point(&mut u).is_some());
                }
                assert_eq!((wrong, u.note.text()), (0, Some(why)), "{by_scpi:?}");
                assert!(!u.app.settings.bode_running() && u.app.bode_plot(), "as after Stop");
                assert_eq!(u.app.bode.done_points(), 3);
                assert_eq!(*u.app.gen, want, "{why} {by_scpi:?}");
            }
        }
    }

    /// Go on a model without a generator: the reason on the note line, no sweep, output off.
    #[test]
    fn go_without_a_generator_says_so() {
        let mut u = go();
        u.app.set_generator(None);
        u.app.gen.on = false;
        tick(&mut u, false);
        assert!(!u.app.bode.active() && !u.app.settings.bode_running() && !u.app.gen.on);
        assert_eq!(u.note.text(), Some("No generator"));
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
        assert!(point(&mut u).is_some_and(|p| p.first && p.gain.is_some()));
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
            assert!(point(&mut u).is_some_and(|p| p.gain.is_some()));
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
        let mdb = p.gain.and_then(|g| g.measured()).unwrap();
        assert!((mdb + 6021).abs() <= 2 && p.first && p.cols == 6, "{p:?}");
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

    /// Go from 200 us/div with Peak, trigger Normal, XY, segments, a Low-pass, a horizontal
    /// position and CH2 off: every point of 1 kHz to 1 MHz is measured in a running record of the
    /// sweep's own Setup, which starts again only for another time base.
    #[test]
    fn the_sweep_runs_its_own_acquisition_and_measures_every_point() {
        use scope_core::acq::{AcqMode, Depth, Sweep};
        use scope_core::timebase::Tb;
        let mut u = go();
        u.app.settings.set_bode(0, 2); // Start 1 kHz
        u.app.settings.set_bode(1, 3); // Stop 1 MHz
        let user = &mut *u.app.user;
        (user.tb, user.depth, user.mode) = (Tb::Us200, Depth::K8, AcqMode::Peak);
        (user.sweep, user.xy, user.ch[1].on) = (Sweep::Normal, true, false);
        user.seg_lp.set_segments(2);
        user.seg_lp.set_lp(3);
        user.h_pos_ps = 40_000_000;
        let user = *u.app.user;
        u.app.restart_user(&mut u.engine);
        tick(&mut u, false);
        let (mut points, mut time_bases) = (0, std::vec::Vec::new());
        while u.app.bode.active() {
            let run = u.app.acq_setup.unwrap();
            assert!(run.ch[0].on && run.ch[1].on && !run.xy && run.h_pos_ps == 0);
            assert_eq!((run.seg_lp.segments(), run.seg_lp.lp()), (0, 0));
            assert_eq!((run.depth, run.mode), (Depth::K4, AcqMode::Sample));
            assert!(run.sweep == Sweep::Auto && !u.engine.stopped);
            assert_eq!(run.ch.map(|c| (c.range, c.pos)), user.ch.map(|c| (c.range, c.pos)));
            let rate = run.acq().derive().rate_milli_sps();
            assert!(scope_core::tone::Cfg::of(u.app.gen.f_uhz(), rate, 4000).is_some());
            if time_bases.last() != Some(&run.tb) {
                time_bases.push(run.tb);
            }
            let p = point(&mut u).expect("a point after two updates");
            assert!(p.gain.is_some());
            points += 1;
        }
        assert_eq!(points, 50);
        assert!((2..=8).contains(&time_bases.len()), "{time_bases:?}");
        assert!(time_bases.is_sorted_by(|a, b| a > b), "ever faster: {time_bases:?}");
    }

    /// A user Setup the sweep's own differs from in every field it sets, running.
    fn go_with_a_user_setup() -> Unit {
        use scope_core::acq::{AcqMode, Depth, Sweep};
        let mut u = go();
        let user = &mut *u.app.user;
        (user.tb, user.depth) = (scope_core::timebase::Tb::Ms50, Depth::K8);
        (user.mode, user.sweep, user.h_pos_ps) = (AcqMode::Peak, Sweep::Normal, 40_000_000);
        user.seg_lp.set_lp(3);
        u.app.restart_user(&mut u.engine);
        u
    }

    /// The sweep is over and the acquisition runs with the user's Setup.
    fn the_user_setup_runs(u: &Unit, user: &scope_core::setup::Setup, what: &str) {
        assert!(!u.app.settings.bode_running() && !u.app.bode.active(), "{what}: the sweep");
        assert_eq!(*u.app.user, *user, "{what}: the user's Setup");
        assert_eq!(u.app.acq_setup, Some(*user), "{what}: the one that runs");
        assert!(!u.engine.stopped, "{what}: runs");
    }

    /// A user finds the time base, Length, Acquire mode, trigger sweep, Low-pass and horizontal
    /// position of before Go after every end of the sweep, in the pass of the end; the menu choices
    /// but the run bit do not change either.
    #[test]
    fn every_end_of_the_sweep_runs_the_user_setup_again() {
        use crate::command::{GenError, Start};
        type End = fn(&mut Unit);
        let ends: [(&str, End); 9] = [
            ("last point", run_to_end),
            ("Stop", |u| {
                u.app.settings.set_bode_running(false);
                tick(u, false);
            }),
            ("Trend off", |u| {
                u.app.settings.set_trend(false);
                tick(u, false);
                u.app.settings.set_trend(true);
            }),
            ("refused generator write", |u| {
                u.engine.arb.refuse = Some(GenError::NoCalibration);
                point(u);
            }),
            ("shape limit", |u| {
                u.app.gen.set_kind(GenKind::Square);
                u.app.settings.set_bode(1, 4);
                u.app.settings.set_bode_running(false);
                tick(u, false);
                u.app.settings.set_bode_running(true);
                run_to_end(u);
                u.app.settings.set_bode(1, 1);
            }),
            ("generator off", |u| {
                u.app.gen.on = false;
                tick(u, false);
            }),
            ("Self-cal", |u| u.app.idle_for_selfcal(&mut u.engine)),
            ("image kept", |u| {
                let _ = u.app.start(Start::ImageLoaded { fresh: false }, &mut u.engine);
            }),
            ("image fresh", |u| {
                let _ = u.app.start(Start::ImageLoaded { fresh: true }, &mut u.engine);
            }),
        ];
        for (what, end) in ends {
            let mut u = go_with_a_user_setup();
            let (user, settings) = (*u.app.user, *u.app.settings);
            tick(&mut u, false);
            for _ in 0..3 {
                assert!(point(&mut u).is_some());
                assert_ne!(u.app.acq_setup, Some(user), "{what}: the sweep's own runs");
                assert_eq!((*u.app.user, *u.app.settings), (user, settings), "{what}: at a point");
            }
            end(&mut u);
            the_user_setup_runs(&u, &user, what);
            let mut after = *u.app.settings;
            after.set_bode_running(true);
            assert_eq!(after, settings, "{what}: the choices");
        }
    }

    /// The plot keeps every point while the sweep changes its time base and starts the user's Setup
    /// at its end, with every Hold that starts over at a new Setup and without one. Else a user
    /// sees only the points since the last change.
    #[test]
    fn the_plot_keeps_its_points_over_the_setup_changes_of_a_sweep() {
        use scope_core::bode::TREND_KIND;
        use scope_core::hold::{Feed, Hold, HoldMode};
        use scope_core::spans::{LaneOwner, SPAN_COLS, Span};
        for mode in [HoldMode::Normal, HoldMode::Envelope, HoldMode::Persist] {
            let mut u = go_with_a_user_setup();
            let user = *u.app.user;
            let mut hold = std::boxed::Box::new(Hold::new());
            hold.set_mode(mode);
            hold.set_trend_owner(true);
            let (mut plotted, mut starts, mut ran) = (std::vec::Vec::new(), 0, None);
            // a finished frame of the Setup that runs, its trace at row `gen`: what the hold shows
            let mut frame = |hold: &mut Hold, setup: Option<scope_core::setup::Setup>, gen: u16| {
                let row = Span { top: gen as i8, bottom: gen as i8 };
                let mut frame = [[row; SPAN_COLS]; 2];
                let feed = Feed {
                    setup: &setup.unwrap(),
                    gen: gen.into(),
                    stopped: false,
                    shot_hold: false,
                    single: false,
                    stepped: false,
                    ms: u32::from(gen) * 100,
                    lane1: LaneOwner::Trend,
                    fft: None,
                };
                hold.apply(&mut frame, feed);
                starts += u32::from(ran.replace(setup) != Some(setup));
                (frame[0][0], row)
            };
            tick(&mut u, false);
            for k in 0..50u16 {
                frame(&mut hold, u.app.acq_setup, k);
                let (setup, f) = (u.app.acq_setup.unwrap(), u.app.gen.f_uhz());
                u.app.meas_last = [16_384, 8_192 + 100 * i32::from(k)].map(|a| bins(&setup, f, a));
                assert_eq!(tick(&mut u, true), None);
                let p = tick(&mut u, true).expect("a point");
                let word = scope_core::bode::ring_word(p.gain);
                for c in 0..p.cols {
                    hold.trend_push(TREND_KIND, word, p.first && c == 0);
                    plotted.push(word);
                }
            }
            the_user_setup_runs(&u, &user, "after the last point");
            let (shown, last) = frame(&mut hold, u.app.acq_setup, 50);
            assert_eq!(shown, last, "{mode:?}: the hold started over with the user's Setup");
            assert!(starts >= 3, "{mode:?}: {starts} Setups ran");
            assert!(hold.trend_points().eq(plotted), "{mode:?}: the points of the sweep");
        }
    }

    /// Hold = Mask over a sweep whose own Setup differs from the user's and over one whose Setup is
    /// equal to it: the count, the band and the mode are those of before Go, and the user's next
    /// record is tested. A STOP mid-sweep holds the sweep's record, still untested, until RUN. A
    /// time base set mid-sweep leaves Mask as at any other time.
    #[test]
    fn a_sweep_pauses_the_mask_test() {
        use scope_core::hold::{Feed, Hold, HoldMode};
        use scope_core::setup::Setup;
        use scope_core::spans::{LaneOwner, SPAN_COLS, Span};
        use scope_core::timebase::Tb;
        // one finished frame of the record shown now, all columns at row `y`
        fn frame(u: &Unit, hold: &mut Hold, y: i8) -> (u32, u32) {
            hold.set_mask_paused(u.app.bode().own_record());
            let feed = Feed {
                setup: &u.app.acq_setup.unwrap(),
                gen: 1,
                stopped: u.engine.stopped,
                shot_hold: false,
                single: false,
                stepped: false,
                ms: 0,
                lane1: LaneOwner::Ch2,
                fft: None,
            };
            hold.apply(&mut [[Span { top: y, bottom: y }; SPAN_COLS]; 2], feed);
            (hold.mask_counts().tested, hold.mask_counts().failed)
        }
        #[derive(Clone, Copy, PartialEq)]
        enum End {
            LastPoint,
            StopAndRun,
            UserTimeBase,
        }
        for (equal, end) in [
            (false, End::LastPoint),
            (true, End::LastPoint),
            (false, End::StopAndRun),
            (true, End::StopAndRun),
            (false, End::UserTimeBase),
        ] {
            let mut u = go_with_a_user_setup();
            if equal {
                let tb = scope_core::bode::time_base(100_000_000, Tb::Ms5);
                *u.app.user = scope_core::bode::setup(&u.app.user, tb);
                u.app.restart_user(&mut u.engine);
            }
            let mut hold = std::boxed::Box::new(Hold::new());
            hold.set_mode(HoldMode::Mask);
            hold.set_on_fail_stop(true);
            assert_eq!(frame(&u, &mut hold, 0), (0, 0), "the band");
            for _ in 0..4 {
                frame(&u, &mut hold, 0);
            }
            assert_eq!(frame(&u, &mut hold, 60), (5, 1));
            assert!(hold.take_stop());
            tick(&mut u, false);
            assert_eq!(u.app.acq_setup == Some(*u.app.user), equal, "the sweep's own Setup");
            assert_eq!(frame(&u, &mut hold, 60), (5, 1), "equal {equal}");
            assert!(point(&mut u).is_some());
            assert_eq!(frame(&u, &mut hold, 60), (5, 1));
            match end {
                End::LastPoint => run_to_end(&mut u),
                End::StopAndRun => {
                    assert_eq!(u.app.apply(Command::RunStopToggle, &mut u.engine), Ok(true));
                    assert!(u.engine.stopped);
                    assert_eq!(frame(&u, &mut hold, 60), (5, 1), "the held record of the sweep");
                    assert_eq!(u.app.apply(Command::RunStopToggle, &mut u.engine), Ok(true));
                    assert!(!u.engine.stopped);
                }
                End::UserTimeBase => {
                    let s = Setup { tb: Tb::Ms1, ..*u.app.user };
                    assert_eq!(u.app.apply(Command::SetUser(s), &mut u.engine), Ok(true));
                    frame(&u, &mut hold, 0);
                    assert!(hold.take_mask_off(), "the user's change leaves Mask");
                    continue;
                }
            }
            assert!(!hold.take_stop(), "no stop asked for");
            assert_eq!(frame(&u, &mut hold, 0), (6, 1), "equal {equal}: tested again");
            assert!(hold.mode() == HoldMode::Mask && !hold.take_mask_off());
        }
    }

    /// Power goes off mid-sweep: the settings record saved then starts the unit with the user's
    /// time base, Length, Acquire mode and trigger sweep.
    #[test]
    fn a_record_saved_mid_sweep_holds_the_user_setup() {
        let mut u = go_with_a_user_setup();
        let before = u.app.saved_state();
        tick(&mut u, false);
        assert!(point(&mut u).is_some());
        assert_ne!(u.app.acq_setup, Some(before.setup));
        let mid = u.app.saved_state();
        assert_eq!((mid.setup, mid.menu), (before.setup, before.menu));
    }

    /// Stop while a file load runs: the acquisition is the user's at once, a STOP of the user then
    /// holds after the load; Go in the same load starts a new sweep with its own acquisition.
    #[test]
    fn stop_during_a_file_load_gives_the_acquisition_back_at_once() {
        for again in [false, true] {
            let mut u = go_with_a_user_setup();
            let user = *u.app.user;
            tick(&mut u, false);
            assert!(point(&mut u).is_some());
            u.engine.arb.loading = true;
            u.app.settings.set_bode_running(false);
            tick(&mut u, false);
            assert_eq!(u.app.acq_setup, Some(user), "during the load");
            if again {
                u.app.settings.set_bode_running(true);
            } else {
                assert_eq!(u.app.apply(Command::RunStopToggle, &mut u.engine), Ok(true));
            }
            tick(&mut u, false);
            u.engine.arb.loading = false;
            tick(&mut u, false);
            if again {
                let label = u.app.bode_label();
                assert_eq!(
                    label,
                    Some(Label::Running { done: 0, points: 0 }),
                    "from the first point"
                );
                assert_ne!(u.app.acq_setup, Some(user));
                assert!(point(&mut u).is_some_and(|p| p.first));
                run_to_end(&mut u);
                the_user_setup_runs(&u, &user, "the end of the second sweep");
            } else {
                assert!(u.engine.stopped, "the user's STOP holds");
            }
            sweep_ended_at_the_user_frequency(&u);
        }
    }

    /// What the user does to the acquisition mid-sweep (key, SCPI, console) ends the sweep in the
    /// same pass: no further point, no gap, the generator is back and the user's value is what
    /// runs, also with Stop in the same pass.
    #[test]
    fn what_the_user_does_to_the_acquisition_mid_sweep_ends_it_and_runs() {
        use crate::command::Start;
        use scope_core::setup::Setup;
        use scope_core::timebase::Tb;
        type Act = fn(&mut Unit);
        let acts: [(&str, Act); 7] = [
            ("time base key", |u| {
                use ui::menu::Key;
                for key in [Key::Hor, Key::Return, Key::Down] {
                    u.key(key);
                }
                assert_eq!(u.app.user.tb, Tb::Ms50.faster());
            }),
            ("SCPI time base", |u| drop(u.scpi(":HOR:SCAL 1ms"))),
            ("SCPI Single", |u| drop(u.scpi(":TRIG:SWE SING"))),
            ("SCPI RUN", |u| drop(u.scpi(":RUNN RUN"))),
            ("a changed Setup", |u| {
                let s = Setup { tb: Tb::Ms1, ..*u.app.user };
                assert_eq!(u.app.apply(Command::SetUser(s), &mut u.engine), Ok(true));
            }),
            ("restart", |u| assert!(u.app.start(Start::Restart, &mut u.engine))),
            ("console ACQ", |u| {
                let s = Setup { tb: Tb::Ms1, ..*u.app.user };
                assert!(u.app.start(Start::Acquire(s), &mut u.engine));
            }),
        ];
        for (what, act) in acts {
            for stop in [false, true] {
                // the same act without a sweep
                let mut plain = go_with_a_user_setup();
                plain.app.settings.set_bode_running(false);
                act(&mut plain);
                let want = *plain.app.user;
                let mut u = go_with_a_user_setup();
                tick(&mut u, false);
                assert!(point(&mut u).is_some());
                if stop {
                    u.app.settings.set_bode_running(false);
                }
                act(&mut u);
                the_user_setup_runs(&u, &want, what);
                sweep_ended_at_the_user_frequency(&u);
                for _ in 0..20 {
                    assert_eq!(feed(&mut u, USER_UHZ), None, "{what}: no point, no gap");
                }
                the_user_setup_runs(&u, &want, what);
            }
        }
    }

    /// RUN/STOP mid-sweep (key, SCPI) ends the sweep and holds its last record with the Setup it
    /// was made with; RUN starts the user's. AUTO ends the sweep and looks from the user's Setup.
    #[test]
    fn stop_mid_sweep_holds_the_record_and_run_starts_the_user_setup() {
        use ui::menu::Key;
        let acts: [[fn(&mut Unit); 2]; 2] = [
            [|u| _ = u.key(Key::RunStop), |u| _ = u.key(Key::RunStop)],
            [|u| drop(u.scpi(":RUNN STOP")), |u| drop(u.scpi(":RUNN RUN"))],
        ];
        for [stop, run] in acts {
            let mut u = go_with_a_user_setup();
            let user = *u.app.user;
            tick(&mut u, false);
            assert!(point(&mut u).is_some());
            let sweep = u.app.acq_setup;
            stop(&mut u);
            sweep_ended_at_the_user_frequency(&u);
            for _ in 0..20 {
                assert_eq!(tick(&mut u, true), None);
            }
            assert!(u.engine.stopped, "held");
            assert_eq!((u.app.acq_setup, *u.app.user), (sweep, user), "true for the record");
            run(&mut u);
            the_user_setup_runs(&u, &user, "RUN");
        }
        let autos: [fn(&mut Unit); 2] = [|u| _ = u.key(Key::Auto), |u| drop(u.scpi(":AUToseton"))];
        for auto in autos {
            let mut u = go_with_a_user_setup();
            tick(&mut u, false);
            assert!(point(&mut u).is_some());
            auto(&mut u);
            sweep_ended_at_the_user_frequency(&u);
            let look = u.app.acq_setup;
            assert!(u.app.autoset().is_some() && look.is_some());
            assert_eq!(tick(&mut u, true), None);
            assert_eq!(u.app.acq_setup, look, "the look goes on");
        }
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

    /// A Self-cal refused for want of the master record changes nothing: the sweep and the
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

    /// The Mode key or `:MODe` leaves the oscilloscope mid-sweep, where the take loop is held: the
    /// generator screen shows the owner's frequency, not that of a point, the plot stays and the
    /// owner's Setup runs. While a file shape loads the generator follows with the first tick after
    /// the load.
    #[test]
    fn leaving_the_oscilloscope_mode_ends_the_sweep() {
        use crate::scpi_tree::Mode;
        use ui::menu::Key;
        type Leave = fn(&mut Unit);
        let leave: [(&str, Leave); 2] =
            [("key", |u| _ = u.key(Key::Mode)), (":MODe", |u| drop(u.scpi(":MODe AG")))];
        for ((by, leave), loading) in leave.into_iter().flat_map(|l| [(l, false), (l, true)]) {
            let mut u = go_with_a_user_setup();
            let user = *u.app.user;
            tick(&mut u, false);
            for _ in 0..3 {
                assert!(point(&mut u).is_some());
            }
            u.engine.arb.loading = loading;
            leave(&mut u);
            assert_ne!(u.app.mode(), Mode::Osc, "{by}");
            assert!(!u.app.settings.bode_running(), "{by}: F1 reads Go");
            assert_eq!(u.app.acq_setup, Some(user), "{by}: the owner's Setup runs");
            if loading {
                tick(&mut u, false);
                u.engine.arb.loading = false;
                tick(&mut u, false);
            }
            sweep_ended_at_the_user_frequency(&u);
            assert!(u.app.gen.on && u.app.bode_plot(), "{by}: output and plot stay");
            assert_eq!(u.app.bode.done_points(), 3, "{by}: the points stay");
        }
    }

    /// One message ends the sweep and sets the amplitude or the frequency: the owner finds what the
    /// message set and else the generator from before Go, not the frequency and the cut Rise of the
    /// point.
    #[test]
    fn a_message_that_ends_the_sweep_and_edits_the_generator_keeps_only_its_edit() {
        let before = pulse_before();
        for end in [":MODe AG", ":RUNN RUN", ":HOR:SCAL 1ms"] {
            for (edit, field, value) in [
                (":FUNCtion:AMPLitude 2", Field::Ampl, 2_000),
                (":FUNCtion:FREQuency 3000", Field::Freq, 3_000_000_000),
            ] {
                let mut want = before;
                want.set(field, value);
                for message in [[end, edit], [edit, end]] {
                    let mut u = go_from(before, 1, 3);
                    run_above_100_khz(&mut u);
                    u.scpi(&message.join(";"));
                    tick(&mut u, false);
                    assert!(!u.app.bode.active(), "{message:?}");
                    assert_eq!(*u.app.gen, want, "{message:?}");
                }
            }
        }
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

    /// 1 kHz, Mod Off; the Burst it holds has one cycle and the shortest period the carrier allows.
    fn burst_before() -> GenSettings {
        let mut g = GenSettings::new();
        g.set(Field::Freq, 1_000_000_000);
        g.set_mod_mode(ModMode::Burst);
        g.set_mod(ModField::Cycles, 1);
        g.set_mod(ModField::Period, 1);
        g.set_mod_mode(ModMode::Off);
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

    /// Three points done, then `end` (Stop, an error): the whole generator is the same as at Go.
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

    /// A generator value the user changes during the sweep stays after it; the rest is the same as
    /// at Go.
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

    /// FM chosen during a sweep from 100 Hz cuts the Deviation of a 100 kHz carrier: the end it
    /// makes gives it back; one the user sets before that stays.
    #[test]
    fn the_deviation_is_back_after_the_sweep_unless_the_user_set_it() {
        let mut before = GenSettings::new();
        before.set(Field::Freq, 100_000_000_000);
        before.set_mod(ModField::Dev, 5_000);
        before.on = true;
        let mut want = before;
        want.set_mod_mode(ModMode::Fm);
        let fm_at_the_first_point = || {
            let mut u = go_from(before, 1, 1); // 100 Hz .. 10 kHz
            tick(&mut u, false);
            user_gens(&mut u, |g| g.set_mod_mode(ModMode::Fm));
            assert_eq!(u.app.gen.modulation().get(ModField::Dev), 99, "the point cuts it");
            u
        };
        let mut u = fm_at_the_first_point();
        run_to_end(&mut u);
        assert_eq!(*u.app.gen, want, "the end");
        let mut u = fm_at_the_first_point();
        u.scpi(":FUNCtion:FM:DEViation 50");
        run_to_end(&mut u);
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

    /// DC selected during the sweep (Go in Sine 4000 mV), the Offset set in it, Sine selected
    /// again: the generator shows 1000 mV around 2000 mV, a record written then and the generator
    /// after the end hold the same (not 2500 mV around 1250 mV).
    #[test]
    fn a_sweep_left_to_sine_keeps_the_offset_and_the_record_agrees() {
        let mut before = GenSettings::new();
        before.set_high_z(true);
        before.set(Field::Ampl, 4000);
        before.on = true;
        let mut u = go_from(before, 1, 1);
        tick(&mut u, false);
        user_gens(&mut u, |g| g.set_kind(GenKind::Dc));
        user_gens(&mut u, |g| {
            g.set(Field::Offset, 2000);
        });
        user_gens(&mut u, |g| g.set_kind(GenKind::Sine));
        let recorded = recorded_gen(&u.app);
        run_to_end(&mut u);
        let got = (u.app.gen.kind, u.app.gen.get(Field::Ampl), u.app.gen.get(Field::Offset));
        assert_eq!(got, (GenKind::Sine, 1000, 2000));
        assert_eq!(recorded_gen(&u.app), recorded, "the record after the end");
        let mut h = GenSettings::new();
        h.set_high_z(true);
        assert!(h.restore(&recorded));
        assert_eq!((h.get(Field::Ampl), h.get(Field::Offset)), (1000, 2000), "restored");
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
