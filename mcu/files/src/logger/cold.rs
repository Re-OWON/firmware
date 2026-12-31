//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;
use scope_core::decode::job::LiveList;
use scope_core::decode::list::LIVE_ENTRIES;
use scope_core::decode::menu::Format;
use scope_core::decode::table::{data_text, entry_columns};

/// At start, after `fat::recover`: a log that a power cut (or a PC's change of the drive) left at
/// its full length is cut to its text (`rows_end`). Known by its name, a length of whole blocks and
/// the header. A file without a 0xFF, and one the drive cannot change, stays as it is.
#[inline(never)]
pub fn recover<D: fat::Disk>(disk: &mut D, buf: &mut fat::Sector) {
    let Ok(volume) = fat::Volume::mount(disk) else { return };
    for number in 0..8 {
        let mut text = [0; 12];
        let name = FileName::Log(number).text(&mut text);
        let Ok(Some(entry)) = volume.lookup(disk, name) else { continue };
        if !entry.is_plain() || !entry.size.is_multiple_of(SECTOR) {
            continue;
        }
        if let Some(end) = rows_end(disk, buf, &volume, &entry) {
            // an error: the next start tries again
            let _ = volume.shrink_file(disk, buf, "", &entry, end);
        }
    }
}

/// Row `r`, its time written, as one that is no frame: what became of `count` frames.
fn told(mut r: Row, what: &str, count: u32) -> Row {
    let _ = write!(r, ",,{what},{count},{LINE_END}");
    r
}

impl Logger {
    /// One pass of a decode log: queue at most `DECODE_ROWS_PER_PASS` rows of `list`, the job's
    /// last live list, of a record of `samples` samples. A list is written once. Its unsure
    /// entries, and the rows of a list that the next one or a setting replaced before they were
    /// queued, are told by a row `Lost`; a full list, which may have left frames of its record out,
    /// by a row `List full`. The time of a row counts from the start of the log: the time the
    /// record was found finished less the rest of it after the entry. The log starts in the first
    /// pass after its file is open: a record that ended while the drive held the loop is found in
    /// that pass, so it is older. The entries from before the start are left out. A row `Lost` has
    /// the time of the entry that follows it: the frames it tells are older. With no entry left, it
    /// and `List full` have the time of the list's last entry (an empty list: the end of the
    /// record), so the column never steps back.
    #[inline(never)]
    pub fn push_decoded(&mut self, list: &LiveList<'_>, format: Format, samples: u32, ms: u32) {
        let entries = list.entries;
        let mut at = match self.decoded {
            Some(at) => at,
            None if self.writer.in_state(State::Starting) => return,
            None => {
                self.start_ms = ms;
                Place { list: list.count, rows: 0, next: 0, lost: 0 }
            }
        };
        let age_ms = i64::from(ms.wrapping_sub(list.ready_ms));
        let end_ps = (i64::from(self.elapsed_ms(ms)) - age_ms) * 1_000_000_000;
        let rows = entries.len() + usize::from(entries.len() >= LIVE_ENTRIES);
        if list.count != at.list || rows < at.rows {
            // the row `List full` is no frame
            let left = at.rows.min(LIVE_ENTRIES).saturating_sub(at.next);
            let lost = at.lost + (left + list.unsure) as u32;
            at = Place { list: list.count, rows, next: list.unsure, lost };
        }
        for _ in 0..DECODE_ROWS_PER_PASS {
            let Place { rows, next, lost, .. } = at;
            if lost == 0 && next >= rows {
                break;
            }
            let entry = entries.get(next);
            let timed = entry.or(entries.last());
            let time_ps = end_ps + timed.map_or(0, |e| list.from_end_ps(e, samples));
            if time_ps < 0 {
                (at.lost, at.next) = (0, rows.min(next + 1)); // before the start
                continue;
            }
            let mut r = Row::new();
            let _ = rounded(&mut r, time_ps, 12, 6);
            let row = if lost > 0 {
                told(r, "Lost", lost)
            } else if let Some(e) = entry {
                let _ = write!(r, ",{}", list.bus());
                let _ = entry_columns(&mut r, e, data_text(e, format).as_str());
                let _ = r.write_str(LINE_END);
                r
            } else {
                told(r, "List full", LIVE_ENTRIES as u32)
            };
            if !self.queue(&row, ms) {
                break;
            }
            if lost > 0 {
                at.lost = 0;
            } else {
                at.next += 1;
            }
        }
        self.decoded = Some(at);
    }
}
