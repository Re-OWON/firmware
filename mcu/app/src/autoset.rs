//! The run of the AUTO key: it applies the Setups of `scope_core::autoset`, waits until the FPGA
//! stats block (docs/developer/37-stats.md) shows the signal at the new front end, and leaves the
//! last Setup as the user's. Records are not read, so any trigger and timebase of the user will do.
use crate::command::{App, Ports};
use crate::controls::menu_choices;
use core::num::NonZeroU16;
use scope_core::autoset::{Autoset, DEADLINE_MS, Found, Seen, Step, needs_two_blocks};
use scope_core::channel::ChannelId;
use scope_core::measure::{COUNTER_EMPTY_MS, Extremes, LEVEL_BLOCK_MS, StatsRaw, counter_milli_hz};
use scope_core::setup::Setup;
use ui::note::{Message, Note};

/// AUTO again within this time (ms) after an end without a signal or a frequency is the second
/// press, which searches longer.
const AGAIN_MS: u32 = 10_000;

/// A running AUTO.
pub struct AutosetRun {
    model: Autoset,
    /// The second press: its end asks for no third one.
    second: bool,
    /// The ms of the key.
    begun_ms: u32,
    /// From the key to the start with the Setup of this look (ms). AUTO ends after `DEADLINE_MS`:
    /// the times since the key fit 16 bits.
    applied_after_ms: u16,
    /// The extremes of each channel in the level blocks of this look (`App::autoset_stats`): the
    /// envelope of all, and from a frequency in a long look on (`Autoset::envelope_ms`) of those
    /// after it. None = no reading yet.
    extremes: Option<[Option<Extremes>; 2]>,
    /// From the key to 1 ms after the pass that saw the first reading of this look (ms).
    read_after_ms: Option<NonZeroU16>,
    /// A reading came since the look was last judged.
    fresh: bool,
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
    /// The look can be judged: it has a new reading, and its envelope is complete if it needs one.
    fn due(&self, elapsed_ms: u32) -> bool {
        let look_ms = self.model.envelope_ms().unwrap_or(0);
        self.fresh && elapsed_ms.saturating_sub(u32::from(self.applied_after_ms)) >= look_ms
    }
}

/// The end waits for the counter reading of each channel that is on, while it does not count yet
/// or, on a channel tall enough, can still come.
fn awaits_counter(
    setup: &Setup,
    seen: &[Option<Seen>; 2],
    stats: &[StatsRaw; 2],
    changed_ms: &[u32; 2],
    ms: u32,
) -> bool {
    [0, 1].into_iter().filter(|c| setup.ch[*c].on).any(|c| {
        let uncounted = seen[c].is_some_and(|s| s.uncounted(setup.ch[c].range));
        stats[c].counter_unsure() || uncounted && ms.wrapping_sub(changed_ms[c]) < COUNTER_EMPTY_MS
    })
}

pub(crate) fn envelope(a: Extremes, b: Extremes) -> Extremes {
    Extremes { min: a.min.min(b.min), max: a.max.max(b.max) }
}

pub(crate) fn seen_of(extremes: Option<Extremes>, stats: &StatsRaw) -> Option<Seen> {
    let Extremes { min, max } = extremes?;
    Some(Seen { max, min, milli_hz: counter_milli_hz(stats) })
}

impl App {
    /// AUTO key and SCPI `:AUToseton`: start the first look, with the user's Setup. A running
    /// frequency sweep ends.
    pub(crate) fn autoset_begin<P: Ports>(&mut self, ac: &mut P, ms: u32) {
        self.bode_leave(ac);
        let second = self.autoset_failed_ms.take().is_some_and(|t| ms.wrapping_sub(t) <= AGAIN_MS);
        let (model, setup) = Autoset::begin(&self.user, second);
        self.restart(ac, setup);
        self.autoset = self.acq_setup.is_some().then_some(AutosetRun {
            model,
            second,
            begun_ms: ms,
            applied_after_ms: 0,
            extremes: None,
            read_after_ms: None,
            fresh: false,
        });
    }

    /// A new reading of the stats block. The caller gives none while the hold of a channel that is
    /// on runs (`CounterHold`): it can be of the front end before.
    pub fn autoset_stats(&mut self, stats: &[StatsRaw; 2]) {
        let (Some(run), Some(setup)) = (self.autoset.as_mut(), &self.acq_setup) else { return };
        let look_ms = run.model.envelope_ms();
        run.model.watch(
            setup,
            ChannelId::each(|ch| seen_of(stats[ch.index()].extremes, &stats[ch.index()])),
        );
        run.fresh = true;
        let before = run.extremes.filter(|_| run.model.envelope_ms() == look_ms);
        run.extremes = Some(ChannelId::each(|ch| {
            let new = stats[ch.index()].extremes?;
            let before = before.and_then(|b| b[ch.index()]);
            Some(before.map_or(new, |b| envelope(b, new)))
        }));
    }

    /// Judge the look once it is due (`AutosetRun::due`): start the next one at once, or end when
    /// the counters count or the time of AUTO is over. `stats` = the last reading
    /// (`CounterHold::last`), of which the counters are used; `changed_ms` = the ms of the last
    /// change of each front end (`CounterHold::changed_ms`). A refused
    /// start ends the run with its reason on the note line; the user's Setup and the settings
    /// stay. Some = it restarted or ended (redraw).
    pub fn autoset_step<P: Ports>(
        &mut self,
        ports: &mut P,
        note: &mut Note,
        stats: &[StatsRaw; 2],
        changed_ms: &[u32; 2],
        ms: u32,
    ) -> Option<Look> {
        let (Some(run), Some(setup)) = (self.autoset.as_mut(), self.acq_setup) else {
            self.autoset = None;
            return None;
        };
        let elapsed_ms = ms.wrapping_sub(run.begun_ms);
        let after_ms = u16::try_from(elapsed_ms).unwrap_or(u16::MAX);
        if run.extremes.is_some() {
            run.read_after_ms.get_or_insert(NonZeroU16::MIN.saturating_add(after_ms));
        }
        let over = elapsed_ms >= DEADLINE_MS;
        if !over && !run.due(elapsed_ms) {
            return None;
        }
        run.fresh = false;
        let seen = ChannelId::each(|ch| {
            let read = run.extremes.filter(|_| setup.ch[ch.index()].on)?;
            seen_of(read[ch.index()], &stats[ch.index()])
        });
        let wait_ms = elapsed_ms.saturating_sub(u32::from(run.applied_after_ms));
        let mut model = run.model;
        let step = model.step(&setup, ports.record().rail, seen, elapsed_ms);
        let waits = match &step {
            Step::Again(next) => {
                run.read_after_ms.is_some_and(|t| elapsed_ms < u32::from(t.get()) + LEVEL_BLOCK_MS)
                    && needs_two_blocks(next, &setup, &seen)
            }
            Step::Done(..) => awaits_counter(&setup, &seen, stats, changed_ms, ms),
        };
        if waits && !over {
            return None;
        }
        let (setup_next, mut next) = match step {
            Step::Again(s) => (s, Next::Look),
            Step::Done(s, found) => (s, Next::End(found)),
        };
        run.model = model;
        let second = run.second;
        (run.applied_after_ms, run.extremes, run.read_after_ms) = (after_ms, None, None);
        self.restart(ports, setup_next);
        if self.acq_setup.is_none() {
            next = Next::Refused;
            self.autoset = None;
            self.show_start_note(note, ms);
        } else if let Next::End(found) = next {
            self.autoset = None;
            if found != Found::Nothing {
                self.settings.follow_autoset(&setup_next);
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
