//! The list of the last finished live decode as the decode log reads it (`files::logger`).
use super::{DecodeJob, Key};
use crate::decode::list::Entry;
use crate::decode::menu::Protocol;
use crate::decode::table::time_ps;

/// The last finished live decode. In RUN each take answers a record that no take had before
/// (docs/developer/34-take-plan.md, "Display take") and a run decodes its record once; while a
/// screenshot holds the recorder no run gets a live read (`DecodeJob::run_take`, `yields`). So two
/// lists of different `count` are of different records, and records share no samples.
#[derive(Clone, Copy)]
pub struct LiveList<'a> {
    /// Live decodes finished with a list since power-up (wrapping).
    pub count: u32,
    /// What it listed: empty again once a setting or a STOP ended it.
    pub entries: &'a [Entry],
    /// The first `unsure` entries may be read out of step: the record starts inside a UART frame
    /// and the line was not idle for a frame since.
    pub unsure: usize,
    /// The time its record was found finished.
    pub ready_ms: u32,
    /// The live key it is of.
    pub key: Option<Key>,
}

impl LiveList<'_> {
    /// The bus name ("" without a key: no entries either).
    pub fn bus(&self) -> &'static str {
        self.key.map_or("", |k| k.options.get().protocol.name())
    }

    /// The start of entry `e` from the end of its record of `samples` samples, in ps (negative).
    pub fn from_end_ps(&self, e: &Entry, samples: u32) -> i64 {
        self.key.map_or(0, |k| {
            time_ps(k.origin().saturating_add(e.start), samples as i32, k.rate_milli_sps())
        })
    }
}

/// Entries of `list` before the first one that an idle line of at least its own length precedes;
/// nothing is listed before the sample `idle_from`.
fn out_of_step(list: &[Entry], mut idle_from: u32) -> usize {
    list.iter()
        .position(|e| {
            let idle = e.start.saturating_sub(idle_from);
            idle_from = e.end();
            idle >= e.end().saturating_sub(e.start)
        })
        .unwrap_or(list.len())
}

impl DecodeJob {
    #[inline(never)]
    pub fn live_list(&self) -> LiveList<'_> {
        let key = self.key.filter(|k| k.live());
        let entries = key.map_or(&[][..], |_| self.list.shown());
        // a read that starts inside the record waits for the idle line itself (`starts_inside`)
        let from_start =
            key.is_some_and(|k| k.first() == 0 && k.options.get().protocol == Protocol::Uart);
        LiveList {
            count: self.live_done,
            entries,
            unsure: key.filter(|_| from_start).map_or(0, |k| out_of_step(entries, k.left_out())),
            ready_ms: self.live_ready_ms,
            key,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::out_of_step;
    use crate::decode::list::{Entry, Fault};

    /// A record that starts inside a UART frame lists wrong bytes until the line was idle for a
    /// frame: the log would hold bytes that were never on the bus.
    #[test]
    fn entries_before_the_first_idle_frame_are_unsure() {
        let at = |start: u32| Entry::uart(start, start + 100, 0x55, Fault::None);
        assert_eq!(out_of_step(&[at(500), at(600)], 0), 0, "idle before the first frame");
        assert_eq!(out_of_step(&[at(3), at(110), at(400), at(500)], 0), 2);
        assert_eq!(out_of_step(&[at(3), at(110)], 0), 2, "no pause in the record");
        assert_eq!(out_of_step(&[], 0), 0);
        assert_eq!(out_of_step(&[at(503), at(610)], 500), 2, "frames before 500 are not listed");
    }
}
