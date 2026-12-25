//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

impl App {
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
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
            // A file load refuses the frequency: Go, the points and the way back wait for its end
            return None;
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
            Some(range) => {
                (None, Some(self.bode.start(range, self.settings.bode(2), self.gen.f_uhz())))
            }
            None => match self.bode_measured(fresh)? {
                Step::Wait => return None,
                Step::Point { point, next } => (Some(point), next),
            },
        };
        match next {
            Some(f) => self.bode_point(ports, note, ms, f, point.is_none()),
            None => {
                let f = self.bode.restore_uhz();
                self.bode_gen(ports, f, false); // the output is on (checked above) and stays so
                self.settings.set_bode_running(false);
            }
        }
        if point.is_none() && !self.bode.active() {
            self.bode.release(); // no point comes: the measure Trend gets the lane
        }
        point
    }
}
