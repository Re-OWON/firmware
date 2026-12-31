//! The decode event list's table, pure: the selected row's page (`decode::job::DecodeJob`
//! `set_page`), the row moves (one row, one page, first / last), the time column (ps from the
//! trigger), the jump-to-frame horizontal position, the kind / fault words and the CSV export row
//! (the file save streams page by page: one re-decode per page). No list of its own: the rows are
//! the job's page (`decode::job::Page`). Columns: "#" (entry number from 1), Time (the entry's
//! first sample from the trigger), Type (`Kind::name`), Data (`decode::text` `entry_text` in the
//! menu's Format), Error (`Fault::name`, empty = none).
use crate::decode::job::{DecodeJob, Page};
use crate::decode::list::{Entry, Fault, MAX_ENTRIES};
use crate::decode::menu::{Format, PackedOptions};
use crate::decode::text::entry_text;
use crate::text::{Text24, rounded};
use crate::window::FS;
use core::fmt::Write;

/// The event list cursor: the selected entry number (0-based, whole record). 2 B, lives in the
/// caller's state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cursor {
    pub sel: u16,
}

/// The list a selection was set in: the generation of its record and the decode options; None = in
/// no list yet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SetIn(Option<(u32, PackedOptions)>);

/// What a suspended remote message needs of the job's page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Query {
    /// No message is suspended.
    None,
    /// It waits for the page it moved the selection to.
    Page,
    /// Any other wait: its reply may be half sent from the page.
    Other,
}

/// A row move of the table keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    /// One row up / down.
    Up,
    Down,
    /// One screen of the table (the `rows` of `Cursor::moved`) up / down.
    PageUp,
    PageDown,
    /// The first / the last entry.
    First,
    Last,
}

/// Pages reachable by `DecodeJob::set_page` (a u8 page): entries past PAGES x MAX_ENTRIES are
/// counted, not listed.
pub const PAGES: u16 = 256;

/// The last entry number a list of `total` entries lists (0 entries: 0).
fn last_entry(total: u16) -> u16 {
    total.min(PAGES * MAX_ENTRIES as u16).saturating_sub(1)
}

impl Cursor {
    /// The selection on the first entry of `page` (the inverse of `page`).
    pub fn first_of(page: u8) -> Cursor {
        Cursor { sel: u16::from(page) * MAX_ENTRIES as u16 }
    }

    /// The page the selection lies on (the job's page to ask).
    pub fn page(self) -> u8 {
        (self.sel / MAX_ENTRIES as u16).min(PAGES - 1) as u8
    }

    /// The selection moved by `m` within `total` entries (clamped; 0 entries = row 0) of a
    /// table that shows `rows` rows.
    #[inline(never)]
    pub fn moved(self, m: Move, total: u16, rows: usize) -> Cursor {
        let last = last_entry(total);
        let page = u16::try_from(rows).unwrap_or(u16::MAX);
        let sel = match m {
            Move::Up => self.sel.saturating_sub(1),
            Move::Down => self.sel.saturating_add(1),
            Move::PageUp => self.sel.saturating_sub(page),
            Move::PageDown => self.sel.saturating_add(page),
            Move::First => 0,
            Move::Last => last,
        };
        Cursor { sel: sel.min(last) }
    }

    /// The selection kept inside a finished list of `total` entries: past its last entry it goes to
    /// the last one (0 entries = row 0).
    pub fn within(self, total: u16) -> Cursor {
        Cursor { sel: self.sel.min(last_entry(total)) }
    }

    /// The selection for the list of `job` on the record `gen` (`RecordView::record_gen`: a look at
    /// it with another time base keeps the list), asked in every pass: in another list than the one
    /// it was set in (another record, protocol or option) it goes to the first entry, in the same
    /// one it stays inside the finished list. A `query` that waits keeps it: a page asked belongs
    /// to the list of now, after any other wait the list is judged.
    #[inline]
    pub fn in_list(self, job: &DecodeJob, gen: u32, set_in: &mut SetIn, query: Query) -> Cursor {
        if !job.lists() || query == Query::Other {
            return self;
        }
        let before = core::mem::replace(set_in, SetIn(job.list_id().map(|(_, o)| (gen, o))));
        match query {
            Query::None if before != *set_in => Cursor::default(),
            Query::None => job.page().map_or(self, |p| self.within(p.total)),
            _ => self,
        }
    }

    /// The selected entry of a done page (`first` = its first entry number), None when the page is
    /// another one.
    pub fn entry(self, first: u16, entries: &[Entry]) -> Option<&Entry> {
        entries.get(self.sel.checked_sub(first)? as usize)
    }

    /// The selection on the next entry with a fault after it, on the done page `p` or a later one;
    /// after the last one the first of the record; no such entry = unmoved.
    pub fn next_fault(self, p: &Page<'_>) -> Cursor {
        let on_page = (p.first..)
            .zip(p.entries)
            .find(|&(n, e)| n > self.sel && e.fault != Fault::None)
            .map(|(n, _)| n);
        Cursor { sel: on_page.or(p.next_fault).unwrap_or(self.sel) }
    }

    /// The first row shown of a `rows`-row table: the selection's row kept on screen, the window
    /// moving in whole screens (row of the selection within its page).
    pub fn top(self, rows: usize) -> u16 {
        let rows = u16::try_from(rows.max(1)).unwrap_or(u16::MAX);
        self.sel - self.sel % rows
    }
}

/// Largest rate `time_ps` divides by exactly (2^40 mSa/s = 1.1 GSa/s).
const RATE_CAP: u64 = 1 << 40;

/// Time of record sample `sample` from the trigger (record sample `trig_sample`,
/// acq::AcqDerived::trig_sample), in ps, at `rate_milli_sps` (negative = before the trigger);
/// saturates at the i64 range. u64 divisions only (no i128 helper in the fast flash): |d| * FS /
/// rate = |d| * (FS / rate) + |d| * (FS % rate) / rate, the second term split in 16-bit halves of
/// |d| so every product fits u64 (rate <= RATE_CAP; a faster rate counts as RATE_CAP). The host
/// test compares it with the i128 form.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn time_ps(sample: u32, trig_sample: i32, rate_milli_sps: u64) -> i64 {
    let d = i64::from(sample) - i64::from(trig_sample);
    let q = d.unsigned_abs();
    let rate = rate_milli_sps.clamp(1, RATE_CAP);
    let (fs, rem) = (FS as u64, FS as u64 % rate);
    let t = (q >> 16) * rem;
    let low = ((t % rate) << 16) + (q & 0xFFFF) * rem;
    let frac = ((t / rate) << 16) + low / rate;
    let mag = (q.saturating_mul(fs / rate)).saturating_add(frac);
    if d < 0 { 0i64.saturating_sub_unsigned(mag) } else { i64::try_from(mag).unwrap_or(i64::MAX) }
}

/// The horizontal position (ps, `window::Window::panned`) that puts record sample `sample` in the
/// screen centre: the jump to a frame. `centre` = the sample there at position 0: the trigger
/// sample, for a roll record `window::Window::centre` of its end view. The caller clamps the
/// result to the pan range as every horizontal move does.
#[inline(never)]
pub fn centre_h_pos_ps(sample: u32, centre: i32, rate_milli_sps: u64) -> i64 {
    time_ps(sample, centre, rate_milli_sps).saturating_neg()
}

/// The column names of the CSV export; the writer of the file ends the line.
pub const CSV_HEADER: &str = "Index,Time(s),Type,Data,Error";

/// One export row of entry `number` (0-based) for the CSV file and the `:DECode:DATA?` reply (one
/// out-of-line body for both): the entry moved to its record sample (`offset` + start), its data
/// text in the screens' sink (`entry_text`, ASCII written as hex: a comma or quote byte would break
/// the row), `csv_row`.
#[inline(never)]
pub fn csv_entry(
    w: &mut dyn Write,
    number: u16,
    e: &Entry,
    offset: u32,
    format: Format,
    trig_sample: i32,
    rate_milli_sps: u64,
) -> core::fmt::Result {
    let mut e = *e;
    e.start = e.start.saturating_add(offset);
    csv_row(w, number, &e, trig_sample, rate_milli_sps, data_text(&e, format).as_str())
}

/// The data text of `e` in a CSV row (`csv_entry`).
#[inline(never)]
pub fn data_text(e: &Entry, format: Format) -> Text24 {
    let mut data = Text24::new();
    let _ = entry_text(&mut data, e, if format == Format::Ascii { Format::Hex } else { format });
    data
}

/// One CSV export row: entry number (1-based), time from the trigger in seconds (12 decimals = 1
/// ps), Type, Data (`data`: see `csv_entry`), Error. No line end: the file pads the row before it,
/// the reply writes it at once.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn csv_row(
    w: &mut dyn Write,
    number: u16,
    e: &Entry,
    trig_sample: i32,
    rate_milli_sps: u64,
    data: &str,
) -> core::fmt::Result {
    rounded(w, i64::from(number) + 1, 0, 0)?;
    w.write_char(',')?;
    rounded(w, time_ps(e.start, trig_sample, rate_milli_sps), 12, 12)?;
    entry_columns(w, e, data)
}

/// The columns Type, Data and Error of a row, each behind its comma.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn entry_columns(w: &mut dyn Write, e: &Entry, data: &str) -> core::fmt::Result {
    for column in [e.kind.name(), data, e.fault.name()] {
        w.write_char(',')?;
        w.write_str(column)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::list::Kind;
    use crate::decode::menu::Format;
    extern crate std;
    use std::string::String;

    #[test]
    fn cursor_moves_and_pages() {
        let c = Cursor::default();
        assert_eq!(c.moved(Move::Up, 100, 8).sel, 0);
        assert_eq!(c.moved(Move::Down, 100, 8).sel, 1);
        assert_eq!(c.moved(Move::PageDown, 100, 8).sel, 8);
        assert_eq!(Cursor { sel: 96 }.moved(Move::PageDown, 100, 8).sel, 99);
        assert_eq!(c.moved(Move::Last, 100, 8), Cursor { sel: 99 });
        assert_eq!(Cursor { sel: 99 }.page(), 1);
        assert_eq!(Cursor { sel: 70 }.moved(Move::PageUp, 100, 8).sel, 62);
        assert_eq!(c.moved(Move::Down, 0, 8).sel, 0, "no entries: row 0");
        assert_eq!(Cursor::first_of(2), Cursor { sel: 128 });
        assert!([0u8, 1, 17, 255].iter().all(|&p| Cursor::first_of(p).page() == p));
        assert_eq!(c.moved(Move::Last, u16::MAX, 8).page(), 255, "the last listable page");
        let e: std::vec::Vec<Entry> =
            (0..64u32).map(|i| Entry::uart(i, i + 9, i as u8, Fault::None)).collect();
        assert_eq!(Cursor { sel: 70 }.entry(64, &e).map(|e| e.byte()), Some(6));
        assert_eq!(Cursor { sel: 3 }.entry(64, &e), None);
        assert_eq!((Cursor { sel: 13 }.top(12), Cursor { sel: 11 }.top(12)), (12, 0));
    }

    #[test]
    fn last_row_at_the_page_limit() {
        // PAGES x MAX_ENTRIES = 16384 listed entries: entry 16383 is the last one and must be
        // selectable.
        let c = Cursor::default();
        let limit = PAGES * MAX_ENTRIES as u16;
        for (total, last) in [(limit - 1, limit - 2), (limit, limit - 1), (limit + 1, limit - 1)] {
            assert_eq!(c.moved(Move::Last, total, 8).sel, last, "total {total}");
            assert_eq!(
                Cursor { sel: u16::MAX }.moved(Move::Down, total, 8).sel,
                last,
                "clamp, total {total}"
            );
            assert_eq!(
                Cursor { sel: last }.moved(Move::Down, total, 8).sel,
                last,
                "Down at the end, total {total}"
            );
        }
        assert_eq!(c.moved(Move::Last, limit, 8).page(), 255);
    }

    /// A page that a remote query waits for is of the list of now, also of a new one: the
    /// selection leaves neither it nor its page, or the query would never see the page. A new
    /// list that came during another wait starts at its first entry after it.
    #[test]
    fn a_waiting_query_keeps_the_selection_of_a_new_list() {
        use crate::decode::{job::Key, menu::DEFAULT};
        use crate::window::{Mode, Window};
        let mut job = DecodeJob::new();
        let record = |job: &mut DecodeJob, gen: u32| {
            let key = Key::new(gen, DEFAULT, Window::new(Mode::Pass, 0, 300), 1_000_000);
            let _ = job.run_take(Some(key.listing(crate::acq::Depth::K64)), 0, false);
            assert!(job.lists());
        };
        let (mut set_in, asked) = (SetIn::default(), Cursor::first_of(3));
        record(&mut job, 1);
        assert_eq!(asked.in_list(&job, 1, &mut set_in, Query::Page), asked);
        assert_eq!(asked.in_list(&job, 1, &mut set_in, Query::None), asked, "answered");
        record(&mut job, 2);
        assert_eq!(asked.in_list(&job, 1, &mut set_in, Query::None), asked, "another time base");
        assert_eq!(asked.in_list(&job, 2, &mut set_in, Query::Other), asked);
        assert_eq!(asked.in_list(&job, 2, &mut set_in, Query::None), Cursor::default());
    }

    #[test]
    fn time_ps_u64_matches_the_i128_form() {
        fn wide(sample: u32, trig: i32, rate: u64) -> i64 {
            let d = i128::from(sample) - i128::from(trig);
            (d * FS / i128::from(rate.clamp(1, RATE_CAP)))
                .clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
        }
        // every rate of the instrument (125 MHz clock / RATE_DIV, x2 interleaved) plus the ends of
        // the range
        let mut rates = std::vec![
            1u64,
            2,
            3,
            999,
            1_000_000_007,
            RATE_CAP - 1,
            RATE_CAP,
            RATE_CAP + 5,
            u64::MAX
        ];
        for div in crate::acq::RATE_DIV.iter().filter(|&&d| d != 0) {
            for k in [1u64, 2] {
                rates.push(125_000_000_000 * k / u64::from(*div));
            }
        }
        // every depth (samples per channel 4096 .. 65536) and the trigger anywhere in or beside the
        // record
        let mut n = 4096u32;
        let mut checked = 0u32;
        while n <= 65536 {
            let trigs = [0i32, 1, n as i32 / 2, n as i32 - 1, n as i32, -(n as i32), 3 * n as i32];
            let samples = [0u32, 1, n / 3, n / 2, n - 1, n, u32::MAX, u32::MAX / 2];
            for &r in &rates {
                for &t in &trigs {
                    for &s in &samples {
                        assert_eq!(time_ps(s, t, r), wide(s, t, r), "sample {s} trig {t} rate {r}");
                        checked += 1;
                    }
                }
            }
            n *= 2;
        }
        // a dense walk of one fast and one slow rate over a whole record
        for r in [250_000_000_000u64, 7_000_000] {
            for s in (0..65536u32).step_by(7) {
                assert_eq!(time_ps(s, 32768, r), wide(s, 32768, r));
            }
        }
        assert!(checked > 5000);
    }

    #[test]
    fn time_and_jump() {
        // 1 MS/s, trigger at sample 32768: sample 32769 = +1 us, 32767 = -1 us
        let r = 1_000_000_000;
        assert_eq!(time_ps(32_769, 32_768, r), 1_000_000);
        assert_eq!(time_ps(32_767, 32_768, r), -1_000_000);
        // the frame 1 us after the trigger is centred by moving the trigger 1 us left of the centre
        assert_eq!(centre_h_pos_ps(32_769, 32_768, r), -1_000_000);
    }

    /// A sample so far before the trigger that its time is cut to the i64 range: the jump goes
    /// right as far as the type can say.
    #[test]
    fn jump_to_a_time_past_the_range_is_the_largest_position() {
        assert_eq!(time_ps(0, i32::MAX, 1), i64::MIN);
        assert_eq!(centre_h_pos_ps(0, i32::MAX, 1), i64::MAX);
    }

    #[test]
    fn csv_rows() {
        let mut s = String::from(CSV_HEADER) + "\n";
        let r = 1_000_000_000;
        // the caller's part: the data text (ASCII written as hex)
        let row = |s: &mut String, n, e: Entry, trig, rate, f| {
            let mut d = String::new();
            entry_text(&mut d, &e, if f == Format::Ascii { Format::Hex } else { f }).unwrap();
            csv_row(s, n, &e, trig, rate, &d).unwrap();
            s.push('\n');
        };
        row(&mut s, 0, Entry::uart(1500, 1586, 0x41, Fault::None), 1000, r, Format::Hex);
        row(&mut s, 1, Entry::uart(10, 96, 0x2C, Fault::Parity), 1000, r, Format::Ascii);
        row(
            &mut s,
            2,
            Entry::new(Kind::Address, 5, 50, 0xA1, Fault::Nak),
            0,
            250_000_000_000,
            Format::Hex,
        );
        // the ends: no time before the trigger, the last number, the time cut to the i64 range
        row(&mut s, 3, Entry::uart(7, 9, 0, Fault::None), 7, r, Format::Hex);
        row(&mut s, u16::MAX, Entry::uart(0, 9, 0, Fault::None), i32::MAX, 1, Format::Hex);
        assert_eq!(
            s,
            "Index,Time(s),Type,Data,Error\n\
                       1,0.000500000000,Data,41,\n\
                       2,-0.000990000000,Data,2C,Parity\n\
                       3,0.000000020000,Addr,50R,NAK\n\
                       4,0.000000000000,Data,00,\n\
                       65536,-9223372.036854775808,Data,00,\n"
        );
    }
}
