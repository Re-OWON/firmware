//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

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

    #[inline(never)]
    pub(super) fn bode_tick_cold<P: Ports>(
        &mut self,
        ports: &mut P,
        note: &mut Note,
        ms: u32,
        fresh: bool,
    ) -> Option<Point> {
        let go = self.settings.bode_running();
        let range = self.settings.bode_range();
        if go && !self.bode.active() && range.is_none() {
            // before the lane check: the menu took no lane for such a Go
            self.settings.set_bode_running(false);
            note.show(ms, Message::Bode(BodeRefused::Range));
            return None;
        }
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
        // Stop, Trend off, the output went off (GEN screen, SCPI) or the user set another
        // frequency: the sweep ends here
        if !go
            || !self.settings.trend()
            || (self.bode.active() && !self.gen.on)
            || self.bode.moved(self.gen.f_uhz())
        {
            self.bode_end(ports);
            return None;
        }
        let (point, next) = match range.filter(|_| !self.bode.active()) {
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
