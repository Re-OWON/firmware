//! The frequency-response sweep in the app (plan fpgamap::bode): Go (the menu sets
//! `UserSettings::bode_running` and takes the Trend lane) starts it on the next measure tick, every fresh measure
//! update may finish a point (gain CH2 / CH1 from the tone bins, measure::pair_value), the generator steps to the
//! next frequency; at the end or on Stop / Trend off the generator goes back to the frequency it had at Go (its
//! output stays on; an output found off mid-sweep ends it, the output stays off). The fw plots the returned points into the Trend ring (hold::Hold::trend_push) and keeps the
//! measure Trend from pushing while the plot owns the lane (`bode_plot`).
use crate::command::{App, Command, Ports};
use fpgamap::bode::{Point, Step};
use fpgamap::gen_settings::Field;
use fpgamap::measure::{self, Kind, Value};

/// The measures-mask bits of the two-channel kinds (Gain, Phase, Delay).
const PAIR_KINDS: u16 =
    1 << Kind::Gain.index() | 1 << Kind::Phase.index() | 1 << Kind::Delay.index();

impl App {
    /// The tone the shadow's measure reads bin (fpgamap::shadow::Shadow::set_tone): the generator frequency while its
    /// output is on and a Gain / Phase / Delay type is chosen, a remote pair query asked, the sweep or the gain measurement of the ADC halves
    /// (`half_gain`) runs; else None (no per-sample cost).
    pub fn tone_uhz(&self) -> Option<u64> {
        (self.gen.on
            && (self.pair_asked
                || self.settings.measures() & PAIR_KINDS != 0
                || self.bode.active()
                || self.selfcal.gain().is_some()))
        .then(|| self.gen.f_uhz())
    }

    /// The remote pair-query flag (fw `scpi_after` copies `Instrument::pair_asked` after each message).
    pub fn set_pair_asked(&mut self, asked: bool) {
        self.pair_asked = asked;
    }

    /// The sweep's plot owns the Trend lane (running or finished, while Trend is on): the measure Trend does not push.
    pub fn bode_plot(&self) -> bool {
        self.bode.plot() && self.settings.trend()
    }

    /// The sweep state (progress readout, tests).
    pub fn bode(&self) -> &fpgamap::bode::Sweep {
        &self.bode
    }

    /// One measure tick (`fresh` = a new update in `meas_last`): starts / stops the sweep as the run bit says, and with
    /// a fresh update maybe finishes a point (Some = plot it).
    #[inline]
    pub fn bode_tick<P: Ports>(&mut self, ports: &mut P, fresh: bool) -> Option<Point> {
        // hot check (every tick): no run bit, no sweep, no plot to release (Trend off): nothing
        if !self.settings.bode_running()
            && !self.bode.active()
            && !(self.bode.plot() && !self.settings.trend())
        {
            return None;
        }
        self.bode_tick_cold(ports, fresh)
    }

    // Cold (only while a sweep runs, ends or its plot is released): own symbol, see fw memory.x.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn bode_tick_cold<P: Ports>(&mut self, ports: &mut P, fresh: bool) -> Option<Point> {
        if !self.settings.trend() {
            self.bode.release();
        }
        if !(self.settings.bode_running() && self.settings.trend()) {
            self.settings.set_bode_running(false);
            if let Some(f) = self.bode.stop() {
                self.bode_gen(ports, f, false);
            }
            return None;
        }
        if !self.bode.active() {
            let opts = [0, 1, 2].map(|i| self.settings.bode(i));
            let first = self.bode.start(opts, self.gen.f_uhz());
            // Stop not above Start, or the generator refused the write: nothing runs
            if !first.is_some_and(|f| self.bode_gen(ports, f, true)) {
                self.bode.stop();
                self.settings.set_bode_running(false);
            }
            return None;
        }
        if !self.gen.on {
            // the output went off mid-sweep (GEN screen, SCPI, Self-cal): the sweep ends here, the output stays off
            self.bode_end(ports);
            return None;
        }
        let setup = self.acq_setup.filter(|_| fresh)?;
        let steps = [0, 1].map(|c| {
            self.meas_last[c]
                .filter(|_| setup.ch[c].on)
                .and_then(|u| u.levels.tone)
                .map(|b| b.step.get())
        });
        let probe = [0, 1].map(|c| u64::from(self.settings.probe_factor(c)));
        let gain = match measure::pair_value(&self.meas_last, &setup, probe, Kind::Gain) {
            Some(Value::MilliDb(m)) => Some(m as i32),
            _ => None,
        };
        match self.bode.measured(steps, setup.acq().rate_milli_sps(), gain) {
            Step::Wait => None,
            Step::Point { point, next } => {
                match next {
                    Some(f) => {
                        if !self.bode_gen(ports, f, false) {
                            self.settings.set_bode_running(false); // stops (and restores) on the next tick
                        }
                    }
                    None => {
                        let f = self.bode.restore_uhz();
                        self.bode_gen(ports, f, false); // the output is on (checked above) and stays so
                        self.settings.set_bode_running(false);
                    }
                }
                Some(point)
            }
        }
    }

    /// Ends a running sweep at once (output found off, `Command::SelfCalStart`, `Start::ImageLoaded`): run bit cleared, the
    /// Go frequency back. Output off: the frequency goes into the settings only (no write, and a file load cannot refuse
    /// it; the next output-on writes it all); output on: through the generator write like Stop. Never switches the output on.
    pub(crate) fn bode_end<P: Ports>(&mut self, ports: &mut P) {
        self.settings.set_bode_running(false); // also a Go whose first tick has not run yet
        if let Some(f) = self.bode.stop() {
            if self.gen.on {
                self.bode_gen(ports, f, false);
            } else {
                self.gen.set(Field::Freq, f as i64);
            }
        }
    }

    /// The generator at `f_uhz` (output on with `on`, else as it is); false = refused (a file load runs, write failed).
    fn bode_gen<P: Ports>(&mut self, ports: &mut P, f_uhz: u64, on: bool) -> bool {
        let mut next = self.gen;
        next.set(Field::Freq, f_uhz as i64);
        next.on |= on;
        self.apply(Command::Gen(next), ports).error.is_none()
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use crate::command_tests::Unit;
    use core::num::NonZeroU32;
    use fpgamap::bode::step_of;
    use fpgamap::meas_stream::LevelResult;
    use fpgamap::measure::StatsRaw;
    use fpgamap::tone::Bin;

    /// A measure update whose two-channel bin sits at `f_uhz` (CH2 half the amplitude of CH1, in phase).
    fn bins(setup: &fpgamap::start::Setup, f_uhz: u64, amp: i32) -> Option<measure::Update> {
        let step = NonZeroU32::new(step_of(f_uhz, setup.acq().rate_milli_sps())).unwrap();
        let levels = LevelResult {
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

    /// A unit with the generator on at 7 kHz, both channels shown, Trend on and Go pressed (Start 100 Hz, Stop 10 kHz,
    /// 50 points).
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
        u.app.bode_tick(&mut u.engine, true)
    }

    /// Go: the first tick writes the first point's frequency to the generator (output on); two fresh updates at the
    /// tone make the point (CH2 half of CH1 = -6 dB), the generator steps on; the last point restores the 7 kHz.
    #[test]
    fn go_steps_the_generator_and_plots_the_gain() {
        let mut u = go();
        assert_eq!(u.app.bode_tick(&mut u.engine, false), None);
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
        u.app.bode_tick(&mut u.engine, false);
        assert!(!u.app.bode_plot());
    }

    /// Stop (run bit cleared) mid-sweep restores the generator frequency; Stop not above Start never starts.
    #[test]
    fn stop_restores_and_a_bad_range_does_not_start() {
        let mut u = go();
        u.app.bode_tick(&mut u.engine, false);
        feed(&mut u, 100_000_000);
        feed(&mut u, 100_000_000);
        assert_ne!(u.app.gen.f_uhz(), 7_000_000_000);
        u.app.settings.set_bode_running(false);
        assert_eq!(u.app.bode_tick(&mut u.engine, false), None);
        assert!(!u.app.bode.active());
        assert_eq!(u.app.gen.f_uhz(), 7_000_000_000);
        // Start 100 kHz, Stop 10 kHz
        let mut u = go();
        u.app.settings.set_bode(0, 4);
        u.app.bode_tick(&mut u.engine, false);
        assert!(!u.app.bode.active() && !u.app.settings.bode_running());
        assert_eq!(u.app.gen.f_uhz(), 7_000_000_000, "the generator was not touched");
        // Trend off while running: stops, restores
        let mut u = go();
        u.app.bode_tick(&mut u.engine, false);
        u.app.settings.set_trend(false);
        u.app.bode_tick(&mut u.engine, false);
        assert!(!u.app.bode.active() && !u.app.settings.bode_running());
        assert_eq!(u.app.gen.f_uhz(), 7_000_000_000);
    }

    /// The tone the measure reads: the generator frequency while its output is on and a pair type or the sweep asks.
    #[test]
    fn tone_follows_the_generator_only_when_asked() {
        let mut u = go();
        assert_eq!(u.app.tone_uhz(), None, "no pair type chosen and the sweep not started: no bin");
        u.app.bode_tick(&mut u.engine, false);
        assert_eq!(u.app.tone_uhz(), Some(100_000_000));
        u.app.gen.on = false;
        assert_eq!(u.app.tone_uhz(), None, "output off");
        // a remote Gain / Phase / Delay query asks for the tone without a pair type or the sweep
        let mut u = go();
        u.app.set_pair_asked(true);
        assert_eq!(u.app.tone_uhz(), Some(u.app.gen.f_uhz()), "remote ask");
        u.app.gen.on = false;
        assert_eq!(u.app.tone_uhz(), None, "remote ask, output off");
    }

    /// A sweep running mid-way (two points done), then `end` happens; 20 further fresh ticks (each fed at the generator's
    /// frequency, as a unit that still sweeps would) leave the output off, the Go frequency and no sweep.
    fn ends_with(end: impl FnOnce(&mut Unit)) {
        let mut u = go();
        u.app.bode_tick(&mut u.engine, false);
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

    /// The output switched off mid-sweep (GEN screen / SCPI = `Command::Gen` with the output off): the sweep ends on the
    /// next tick and nothing switches the output on again.
    #[test]
    fn output_off_mid_sweep_ends_it() {
        ends_with(|u| {
            let mut off = u.app.gen;
            off.on = false;
            assert!(u.app.apply(Command::Gen(off), &mut u.engine).error.is_none());
        });
    }

    /// Self-cal starts mid-sweep: the sweep ends in the command, before any further tick.
    #[test]
    fn self_cal_start_ends_the_sweep() {
        ends_with(|u| {
            let _ = u.app.apply(Command::SelfCalStart, &mut u.engine);
            assert!(!u.app.bode.active() && !u.app.gen.on);
        });
    }

    /// Self-cal starts between Go and the first tick: no sweep starts afterwards and the output stays off.
    #[test]
    fn self_cal_start_cancels_a_go_not_yet_ticked() {
        let mut u = go();
        let _ = u.app.apply(Command::SelfCalStart, &mut u.engine);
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

    /// A reloaded image that keeps the generator: the sweep ends, the Go frequency is written back, the output stays on.
    #[test]
    fn image_loaded_not_fresh_restores_and_keeps_the_output() {
        let mut u = go();
        u.app.bode_tick(&mut u.engine, false);
        feed(&mut u, 100_000_000);
        feed(&mut u, 100_000_000);
        let _ = u.app.start(crate::command::Start::ImageLoaded { fresh: false }, &mut u.engine);
        assert!(!u.app.bode.active() && !u.app.settings.bode_running());
        assert!(u.app.gen.on);
        assert_eq!(u.app.gen.f_uhz(), 7_000_000_000);
    }
}
