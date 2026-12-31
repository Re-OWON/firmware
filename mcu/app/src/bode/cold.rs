//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;
use crate::command::generator::gen_result;
use scope_core::gen_settings::{Kind as GenKind, ModMode};
use ui::gen_screen::GenNote;

impl App {
    /// The sweep's own acquisition for its current point (`bode::setup`): a restart where another
    /// time base is due. A refused one ends the sweep with its reason on the note line. The user's
    /// Setup is not touched.
    #[inline(never)]
    pub(super) fn bode_acquire<P: Ports>(&mut self, ports: &mut P, note: &mut Note, ms: u32) {
        let Some(tb) = self.bode.restart_at(self.user.tb) else { return };
        self.restart(ports, scope_core::bode::setup(&self.user, tb));
        if self.acq_setup.is_none() {
            self.show_start_note(note, ms);
            self.bode_end(ports);
        }
    }

    /// The user's Setup runs again, if the acquisition is the sweep's own. Not judged by comparing
    /// the Setups: the user may hold a record of another one by now.
    #[inline(never)]
    pub(super) fn bode_acquisition_back<P: Ports>(&mut self, ports: &mut P) {
        if self.bode.leave_acquisition() {
            self.restart_user(ports);
        }
    }

    /// The user restarts or holds the acquisition (a changed Setup, RUN/STOP, AUTO, a recall): the
    /// sweep, also a Go that waits, ends without a start of its own; what the user asked for
    /// follows in the caller.
    #[inline(never)]
    pub(crate) fn bode_leave<P: Ports>(&mut self, ports: &mut P) {
        self.bode.leave_acquisition();
        self.bode_end(ports);
    }

    /// The output has no steady tone, so no point gives a gain at its frequency.
    fn no_tone(&self) -> Option<BodeRefused> {
        if self.gen.kind == GenKind::Dc {
            Some(BodeRefused::Dc)
        } else if self.gen.modulation().mode() != ModMode::Off {
            Some(BodeRefused::Modulation)
        } else {
            None
        }
    }

    /// Why no sweep may start now, None = Go may: asked by its key before the plot takes lane 1,
    /// and by the first tick (a file load can lie between them).
    #[inline(never)]
    pub(crate) fn bode_refused<P: Ports>(&mut self, ports: &mut P) -> Option<BodeRefused> {
        if self.settings.bode_range().is_none() {
            return Some(BodeRefused::Range);
        }
        self.no_tone().or_else(|| {
            if self.generator.is_none() {
                self.gen_ui.set_note(GenNote::NoGenerator);
            } else {
                gen_result(&mut self.gen, &mut self.gen_ui, ports.gen_ready())?;
            }
            Some(BodeRefused::Generator(self.gen_ui.state().note))
        })
    }

    #[inline(never)]
    pub(super) fn bode_tick_cold<P: Ports>(
        &mut self,
        ports: &mut P,
        note: &mut Note,
        ms: u32,
        fresh: bool,
    ) -> Option<Point> {
        let go = self.settings.bode_running();
        if (go || self.bode.active()) && ports.arb_loading() {
            // A file load refuses the frequency: Go, the points and the generator's way back wait
            // for its end; Stop and Trend off give the acquisition back at once
            if self.bode.active() && !(go && self.settings.trend()) {
                self.bode_end(ports);
            }
            return None;
        }
        if go && self.bode.active() && !self.bode.own_acquisition() {
            // Stop and Go in one file load: the old sweep ends, a new one starts below
            self.bode.stop();
            self.bode_restore_gen(ports);
        }
        if !self.settings.trend() {
            self.bode.release();
        }
        // Stop, Trend off or the output went off (GEN screen, SCPI): the sweep ends here
        if !go || !self.settings.trend() || (self.bode.active() && !self.gen.on) {
            self.bode_end(ports);
            return None;
        }
        // so it does where the user chose DC or a modulation, which can move the frequency too
        let why = if self.bode.active() { self.no_tone() } else { self.bode_refused(ports) };
        if let Some(why) = why {
            note.show(ms, Message::Bode(why));
        }
        if why.is_some() || self.bode.moved(self.gen.f_uhz()) {
            self.bode_end(ports);
            return None;
        }
        let (point, next) = match self.settings.bode_range().filter(|_| !self.bode.active()) {
            Some(range) => (None, Some(self.bode.start(range, self.settings.bode(2), &*self.gen))),
            None => match self.bode_measured(fresh)? {
                Step::Wait => return None,
                Step::Point { point, next } => (Some(point), next),
            },
        };
        match next {
            Some(f) => self.bode_point(ports, note, ms, f, point.is_none()),
            None => {
                self.bode_restore_gen(ports); // the output is on (checked above) and stays so
                self.settings.set_bode_running(false);
                self.bode_acquisition_back(ports);
            }
        }
        if point.is_none() && !self.bode.active() {
            self.bode.release(); // no point comes: the measure Trend gets the lane
        }
        point
    }
}
