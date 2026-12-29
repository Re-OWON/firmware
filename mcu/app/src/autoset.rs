//! The AUTO key autoset run on the application: its pass timing, the passes `autoset_step` takes
//! and the entry points the keys, SCPI and the fw measure tick call (`autoset_begin`,
//! `autoset_measured`).
use crate::command::{App, Ports};
use crate::controls::menu_choices;
use crate::timers::reached;
use scope_core::{channel::ChannelId, measure::Update};
use ui::note::Note;

/// A running AUTO key autoset: the model and the ms its pass reads the settled measure results.
pub struct AutosetRun {
    pub(crate) model: scope_core::autoset::Autoset,
    pub(crate) due_ms: u32,
    /// Measure updates since the pass's start (a stalled loop must not feed update 1 to step()).
    pub(crate) updates: u8,
}

/// Measure updates a pass waits for besides the settle time (old-setup record, old-range
/// thresholds, clean).
pub const AUTOSET_UPDATES: u8 = 3;

impl App {
    /// Start the autoset passes from the user's setup (fw main loop: autoset_pass). AUTO key and
    /// SCPI `:AUToseton`, scope mode with a started acquisition.
    pub fn autoset_begin<P: Ports>(&mut self, ac: &mut P, ms: u32) {
        let s = scope_core::autoset::Autoset::begin(&self.user);
        self.restart(ac, s);
        self.autoset = self.acq_setup.is_some().then(|| AutosetRun {
            model: scope_core::autoset::Autoset::new(),
            due_ms: ms.wrapping_add(scope_core::autoset::fresh_ms(&s)),
            updates: 0,
        });
    }

    /// A fresh measure update: counts toward the running autoset's pass (`AUTOSET_UPDATES`).
    pub fn autoset_measured(&mut self) {
        if let Some(r) = self.autoset.as_mut() {
            r.updates = r.updates.saturating_add(1);
        }
    }

    /// One autoset pass once the running setup has settled (`due_ms` passed, `AUTOSET_UPDATES`
    /// fresh measure updates, no `counter_unsure`): the latest results into the model, restart with
    /// its next Setup; the final one becomes the user Setup and its trigger choices go into the
    /// settings (`UserSettings::set_trigger`), from which the Setup's menu fields are derived again
    /// (`put_choices`). Nothing measured (no channel on) = back to the user Setup. A refused start
    /// ends the run with its reason on the note line and leaves the user Setup and the settings as
    /// they were.
    /// true = it restarted or ended (redraw).
    pub fn autoset_step<P: Ports>(&mut self, ports: &mut P, note: &mut Note, ms: u32) -> bool {
        let (Some(r), Some(setup)) = (self.autoset.as_mut(), self.acq_setup) else {
            self.autoset = None;
            return false;
        };
        let unsure = || self.meas_last.iter().flatten().any(Update::counter_unsure);
        if !reached(ms, r.due_ms) || r.updates < AUTOSET_UPDATES || unsure() {
            return false;
        }
        let meas_last = &self.meas_last;
        let m = ChannelId::each(|ch| {
            meas_last[ch.index()]
                .filter(|_| setup.ch[ch.index()].on)
                .map(|u| scope_core::autoset::ch_meas(&u, &setup, ch))
        });
        if m == [None, None] {
            // nothing measured (no channel on): end without touching the user's setup.
            self.autoset = None;
            self.restart_user(ports);
            self.show_start_note(note, ms);
            return true;
        }
        if let Some(top) = ports.top_code() {
            r.model.set_top_code(top);
        }
        let (next, done) = match r.model.step(&setup, m) {
            scope_core::autoset::Step::Again(n) => (n, false),
            scope_core::autoset::Step::Done(n) => (n, true),
        };
        r.due_ms = ms.wrapping_add(r.model.pass_ms(&next));
        r.updates = 0;
        self.restart(ports, next);
        let refused = self.acq_setup.is_none();
        if done || refused {
            self.autoset = None;
        }
        if refused {
            self.show_start_note(note, ms);
        } else if done {
            self.settings.set_trigger(
                next.trig_source,
                next.slope,
                next.sweep,
                next.trig_ac,
                next.trig_qual,
            );
            *self.user = next;
            scope_core::user::put_choices(&mut self.user, &menu_choices(&self.settings, ports));
        }
        true
    }
}
