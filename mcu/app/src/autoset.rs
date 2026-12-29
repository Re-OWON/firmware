//! The run of the AUTO key: it applies the Setups of `scope_core::autoset`, waits until the FPGA
//! stats block (docs/developer/37-stats.md) shows the signal at the new front end, and leaves the
//! last Setup as the user's. Records are not read, so any trigger and timebase of the user will do.
use crate::command::{App, Ports};
use crate::controls::menu_choices;
use scope_core::autoset::{Autoset, DEADLINE_MS, Found, Seen, Step};
use scope_core::channel::ChannelId;
use scope_core::measure::{Extremes, StatsRaw, counter_milli_hz};
use scope_core::setup::Setup;
use ui::note::{Message, Note};

/// AUTO again within this time (ms) after an end without a signal or a frequency is the second
/// press, which searches longer.
const AGAIN_MS: u32 = 10_000;

/// A running AUTO.
pub struct AutosetRun {
    model: Autoset,
    /// The ms of the key.
    begun_ms: u32,
    /// The ms of the start with the Setup of this look.
    applied_ms: u32,
    /// The extremes of each channel in the level blocks of this look (`App::autoset_stats`): the
    /// newest block, or in the second press the envelope of all. None = no reading yet.
    extremes: Option<[Option<Extremes>; 2]>,
}

/// A look that `App::autoset_step` judged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    /// The time since the key and since the start with the Setup of this look (ms).
    pub elapsed_ms: u32,
    pub wait_ms: u32,
    /// The ranges it was taken with.
    pub ranges: [u8; 2],
    /// None = the channel is off or has no reading.
    pub seen: [Option<Seen>; 2],
    pub next: Next,
}

/// What follows a look.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    Look,
    End(Found),
    /// AUTO ended: the acquisition does not start.
    Refused,
}

impl AutosetRun {
    /// The look can be judged: the counter reading of every channel that is on counts and the
    /// envelope of the second press is complete, or the time of AUTO is over.
    fn due(&self, setup: &Setup, stats: &[StatsRaw; 2], ms: u32) -> bool {
        let unsure = |c: &ChannelId| setup.ch[c.index()].on && stats[c.index()].counter_unsure();
        let look_ms = self.model.envelope_ms().unwrap_or(0);
        let complete = ms.wrapping_sub(self.applied_ms) >= look_ms;
        self.extremes.is_some() && complete && !ChannelId::BOTH.iter().any(unsure)
            || ms.wrapping_sub(self.begun_ms) >= DEADLINE_MS
    }
}

fn envelope(a: Extremes, b: Extremes) -> Extremes {
    Extremes { min: a.min.min(b.min), max: a.max.max(b.max) }
}

impl App {
    /// AUTO key and SCPI `:AUToseton`: start the first look, with the user's Setup.
    pub(crate) fn autoset_begin<P: Ports>(&mut self, ac: &mut P, ms: u32) {
        let long = self.autoset_failed_ms.take().is_some_and(|t| ms.wrapping_sub(t) <= AGAIN_MS);
        let (model, setup) = Autoset::begin(&self.user, long);
        self.restart(ac, setup);
        self.autoset = self.acq_setup.is_some().then_some(AutosetRun {
            model,
            begun_ms: ms,
            applied_ms: ms,
            extremes: None,
        });
    }

    /// A new reading of the stats block. The caller gives none while the hold of a channel that is
    /// on runs (`CounterHold`): it can be of the front end before.
    pub fn autoset_stats(&mut self, stats: &[StatsRaw; 2]) {
        let Some(run) = self.autoset.as_mut() else { return };
        let before = run.extremes.filter(|_| run.model.envelope_ms().is_some());
        run.extremes = Some(ChannelId::each(|ch| {
            let new = stats[ch.index()].extremes?;
            let before = before.and_then(|b| b[ch.index()]);
            Some(before.map_or(new, |b| envelope(b, new)))
        }));
    }

    /// Judge the look once it is due (`AutosetRun::due`): start the next one or end. `stats` = the
    /// last reading (`CounterHold::last`), of which the counters are used. A refused
    /// start ends the run with its reason on the note line; the user's Setup and the settings
    /// stay. Some = it restarted or ended (redraw).
    pub fn autoset_step<P: Ports>(
        &mut self,
        ports: &mut P,
        note: &mut Note,
        stats: &[StatsRaw; 2],
        ms: u32,
    ) -> Option<Look> {
        let (Some(run), Some(setup)) = (self.autoset.as_mut(), self.acq_setup) else {
            self.autoset = None;
            return None;
        };
        if !run.due(&setup, stats, ms) {
            return None;
        }
        let seen = ChannelId::each(|ch| {
            let read = run.extremes.filter(|_| setup.ch[ch.index()].on)?;
            let Extremes { min, max } = read[ch.index()]?;
            Some(Seen { max, min, milli_hz: counter_milli_hz(&stats[ch.index()]) })
        });
        let (elapsed_ms, wait_ms) =
            (ms.wrapping_sub(run.begun_ms), ms.wrapping_sub(run.applied_ms));
        let (setup_next, mut next) = match run.model.step(&setup, seen, elapsed_ms) {
            Step::Again(s) => (s, Next::Look),
            Step::Done(s, found) => (s, Next::End(found)),
        };
        let second = run.model.envelope_ms().is_some();
        (run.applied_ms, run.extremes) = (ms, None);
        self.restart(ports, setup_next);
        if self.acq_setup.is_none() {
            next = Next::Refused;
            self.autoset = None;
            self.show_start_note(note, ms);
        } else if let Next::End(found) = next {
            self.autoset = None;
            if found != Found::Nothing {
                let s = &setup_next;
                self.settings.set_trigger(s.trig_source, s.slope, s.sweep, s.trig_ac, s.trig_qual);
                *self.user = setup_next;
                // the menu fields of the Setup follow the settings
                scope_core::user::put_choices(&mut self.user, &menu_choices(&self.settings, ports));
            }
            self.autoset_failed_ms = (found != Found::Signal && !second).then_some(ms);
            let message = match found {
                Found::Signal => None,
                Found::NoFrequency => (!second).then_some(Message::AutoNoFrequency),
                Found::Nothing if second => Some(Message::NoSignal),
                Found::Nothing => Some(Message::AutoNoSignal),
            };
            if let Some(message) = message {
                note.show(ms, message);
            }
        }
        Some(Look { elapsed_ms, wait_ms, ranges: setup.ch.map(|c| c.range), seen, next })
    }
}
