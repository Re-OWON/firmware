//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;
use crate::autoset::seen_of;
use crate::readout_view::CounterHold;
use scope_core::fft::Fft;
use scope_core::window::Window;

impl App {
    /// The held record the horizontal position moves (`HeldRecord`); None = running, or nothing
    /// started.
    #[inline(never)]
    pub(crate) fn held_record<P: Ports>(&self, ports: &mut P) -> Option<HeldRecord> {
        let shown = self.acq_setup?;
        ports.held(&shown).then(|| HeldRecord { shown, rec: ports.record() })
    }

    /// The user's Setup as the next record starts with it: a horizontal position that a held
    /// record allowed comes back into the range of the record this Setup makes.
    #[inline(never)]
    pub(crate) fn setup_to_start(&mut self) -> Setup {
        let mut user = *self.user;
        controls::clamp_h_pos(&mut user, None);
        if user != *self.user {
            *self.user = user;
        }
        user
    }

    /// A new reading of the stats block for a pending Trigger Center wait (`CentreWait::see`). It
    /// has no extremes while the hold of a channel runs: they can be of the V/div, the position or
    /// the ADC lanes before, so the wait outlasts the hold (`CentreWait::held`). A level step
    /// changes none of them and starts no hold.
    #[inline(never)]
    pub fn centre_stats(&mut self, hold: &CounterHold, ms: u32) {
        let Some(shown) = &self.acq_setup else { return };
        let src = self.user.trig_channel();
        if hold.held(src) {
            self.centre.held(ms);
        }
        let stats = &hold.last()[src.index()];
        if let Some(seen) = seen_of(stats.extremes, stats) {
            self.centre.see(seen, shown.ch[src.index()].range, ms);
        }
    }

    /// Event list jump: the horizontal position that puts record sample `sample` of the shown
    /// record in the screen centre, clamped like every horizontal move (a held record pans, a
    /// running one restarts). false = nothing started.
    #[inline(never)]
    pub fn list_jump<P: Ports>(&mut self, ports: &mut P, sample: u32) -> bool {
        let Some(shown) = self.acq_setup else { return false };
        let acq = shown.record_acq(ports.record().split);
        let derived = acq.derive();
        // the window that `display_window` moves by the horizontal position
        let centre = if shown.roll() { Window::roll(&acq).centre() } else { derived.trig_sample };
        self.user.h_pos_ps =
            scope_core::decode::table::centre_h_pos_ps(sample, centre, derived.rate_milli_sps());
        let held = self.held_record(ports);
        controls::clamp_h_pos(&mut self.user, held.as_ref());
        self.restart_with(ports);
        true
    }

    /// A whole FFT view from the console or SCPI (`fft_view_store`), applied as a menu change: the
    /// choices carry the view, so Peak gives Sample while it is on. true = the user Setup changed
    /// and the acquisition restarted (`App::restart_with`; a running self-cal ends before the
    /// call).
    #[inline(never)]
    pub fn apply_fft_view<P: Ports>(&mut self, ports: &mut P, menu: &mut Menu, view: &Fft) -> bool {
        controls::fft_view_store(menu, &mut self.settings, view, ports);
        let means = ports.trig_means();
        let held = self.held_record(ports);
        let changed = self.menu_apply(ports, means, held.as_ref());
        if changed && self.acq_setup.is_some() {
            self.centre.clear(); // a setup change
            self.restart_with(ports);
            return true;
        }
        false
    }
}
