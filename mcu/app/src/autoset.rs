//! The AUTO key autoset run on the application: its pass timing, the passes `autoset_step` takes
//! and the entry points the keys, SCPI and the fw measure tick call (`autoset_begin`,
//! `autoset_measured`).
use crate::command::{App, Ports};
use crate::controls::menu_choices;
use crate::timers::reached;
use scope_core::acq::{Sweep, TrigQual};
use scope_core::autoset::{Autoset, Found, Seen, Step};
use scope_core::measure::{Update, counter_milli_hz};
use scope_core::{channel::ChannelId, selfcal::fresh_ms};
use ui::note::{Message, Note};

/// A running AUTO key autoset: the model and the ms its pass reads the settled measure results.
pub struct AutosetRun {
    pub(crate) model: Autoset,
    /// The ms of the key.
    pub(crate) begun_ms: u32,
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
        let (model, mut s) = Autoset::begin(&self.user, false);
        // TODO: until the looks come from the FPGA stats block alone they need records whatever
        // the signal: Auto sweep, a plain edge trigger and a timebase of 1 ms/div or faster.
        (s.trig_qual, s.sweep, s.h_pos_ps) = (TrigQual::EDGE, Sweep::Auto, 0);
        s.tb = s.tb.min(scope_core::timebase::Tb::Ms1);
        self.restart(ac, s);
        self.autoset = self.acq_setup.is_some().then(|| AutosetRun {
            model,
            begun_ms: ms,
            due_ms: ms.wrapping_add(fresh_ms(&s)),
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
    /// fresh measure updates, no `counter_unsure`): what the latest results show into the model,
    /// restart with its next Setup; the final one becomes the user Setup and its trigger choices
    /// go into the settings (`UserSettings::set_trigger`), from which the Setup's menu fields are
    /// derived again (`put_choices`). Nothing measured (no channel on) = back to the user Setup. A
    /// refused start ends the run with its reason on the note line and leaves the user Setup and
    /// the settings as they were.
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
        // TODO: the extremes of the newest record stand in for those of a level block until the
        // FPGA stats block has read rows for them and the pass waits for the counter alone.
        let seen = ChannelId::each(|ch| {
            meas_last[ch.index()].filter(|_| setup.ch[ch.index()].on).map(|u| Seen {
                max: u.levels.max,
                min: u.levels.min,
                milli_hz: counter_milli_hz(&u.stats),
            })
        });
        if seen == [None, None] {
            // nothing measured (no channel on): end without touching the user's setup.
            self.autoset = None;
            self.restart_user(ports);
            self.show_start_note(note, ms);
            return true;
        }
        let (next, found) = match r.model.step(&setup, seen, ms.wrapping_sub(r.begun_ms)) {
            Step::Again(n) => (n, None),
            Step::Done(_, Found::Nothing) => (*self.user, Some(Found::Nothing)),
            Step::Done(n, found) => (n, Some(found)),
        };
        let done = found.is_some();
        r.due_ms = ms.wrapping_add(fresh_ms(&next));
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
            let message = match found {
                Some(Found::Nothing) => Some(Message::AutoNoSignal),
                Some(Found::NoFrequency) => Some(Message::AutoNoFrequency),
                Some(Found::Signal) | None => None,
            };
            if let Some(message) = message {
                note.show(ms, message);
            }
            scope_core::user::put_choices(&mut self.user, &menu_choices(&self.settings, ports));
        }
        true
    }
}
