//! The FPGA events register (0x0F): read once per main-loop pass, the read bits cleared (write 1
//! clears a bit), the record-done sightings and the two error events counted.
//!
//! Bits 0, 1 and 2 (record done, record ready, span swap taken) are no errors: they are read and
//! cleared with the rest so the register stays a rolling 'since the last pass' word; only bit 0 and
//! the two error bits are counted. The clear writes back exactly the bits that were read: an event that sets a bit between
//! the read and the write is kept for the next pass (a write of 1 to a bit that is 0 changes
//! nothing).
use crate::readout::{HOLDERS, Holder, ReadOut};
use crate::{Bus, regs};

/// Every defined event bit (record done .. stream overrun): the mask of the clear write.
pub const DEFINED: u16 = regs::events::RECORD_DONE
    | regs::events::RECORD_READY
    | regs::events::SPAN_SWAP
    | regs::events::FIFO_UNDERRUN
    | regs::events::STREAM_OVERRUN;

/// Largest count `LOOP?` prints per counter (5 digits: the reply line is nearly full, console::LINE_CAP); a counter at
/// this value means 'at least'.
pub const SHOWN_MAX: u32 = 99_999;

/// Largest count `LOOP?` prints per holder of the underrun attribution (2 digits: the reply line has no room for 10
/// five-digit counts, console::LINE_CAP); a count at this value means 'at least'.
pub const BY_SHOWN_MAX: u32 = 99;

/// Slots of `EventCounts::underrun_by`: one per read-out `Holder` (`Holder as usize`) + the last one = nobody held.
pub const BY_SLOTS: usize = HOLDERS.len() + 1;
/// Slot of 'no holder held the read-out at the poll'.
pub const BY_NONE: usize = HOLDERS.len();
/// `LOOP?` names of the `underrun_by` slots (`Holder as usize`, then none).
pub const BY_NAMES: [&str; BY_SLOTS] = {
    let mut names = ["none"; BY_SLOTS];
    let mut i = 0;
    while i < HOLDERS.len() {
        names[HOLDERS[i] as usize] = holder_name(HOLDERS[i]);
        i += 1;
    }
    names
};

/// The `LOOP?` name of a holder (a new `Holder` is a compile error here).
const fn holder_name(h: Holder) -> &'static str {
    match h {
        Holder::Screen => "scr",
        Holder::Csv => "csv",
        Holder::Shot => "shot",
        Holder::RefSave => "ref",
        Holder::Shadow => "shd",
        Holder::ShadowLoop => "shl",
        Holder::Console => "con",
        Holder::Scan => "scan",
    }
}

/// How many times each error event was read set since boot (`LOOP?` 'ev underrun/overrun').
/// One count per pass that read the bit set: two events of one kind between two passes count once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EventCounts {
    /// bit 3: read of an empty FIFO
    pub fifo_underrun: u32,
    /// bit 4: a pointer row written beyond its stream
    pub stream_overrun: u32,
    /// Bit 0 (record done) sightings: one per pass that read it set, wrapping (the host reads it
    /// before and after an action and judges 'a record finished' by the count rising; the register bit itself is
    /// cleared by `poll` within one pass, so `REG? 15` almost never shows it). Not shown in `LOOP?` (no room): `LOOP EV?`.
    pub record_done: u32,
    /// The fifo underrun sightings by the read-out holder at that poll (slot = `Holder as usize`,
    /// `BY_NONE` = nobody held). The poll runs once per main-loop pass, so a holder here held across the pass boundary
    /// in which the bit was read. Holders may coexist (readout::rule): each held one is counted, so the slots can sum
    /// to more than `fifo_underrun`.
    pub underrun_by: [u32; BY_SLOTS],
}

impl EventCounts {
    pub const fn new() -> Self {
        EventCounts {
            fifo_underrun: 0,
            stream_overrun: 0,
            record_done: 0,
            underrun_by: [0; BY_SLOTS],
        }
    }

    /// (underrun, overrun) as `LOOP?` prints them, each at most `SHOWN_MAX`.
    pub fn shown(&self) -> (u32, u32) {
        (self.fifo_underrun.min(SHOWN_MAX), self.stream_overrun.min(SHOWN_MAX))
    }

    /// The underrun sightings per holder as `LOOP?` prints them (slots of `BY_NAMES`), each at most `BY_SHOWN_MAX`.
    pub fn underrun_by_shown(&self) -> [u32; BY_SLOTS] {
        self.underrun_by.map(|n| n.min(BY_SHOWN_MAX))
    }

    /// Count the error bits of one read events word seen while `readout` was held as it is now; returns the bits to
    /// write back to clear them (0 = no write).
    pub fn count(&mut self, word: u16, readout: &ReadOut) -> u16 {
        let seen = word & DEFINED;
        if seen & regs::events::FIFO_UNDERRUN != 0 {
            let mut any = false;
            for h in HOLDERS.into_iter().filter(|&h| readout.is_held(h)) {
                self.underrun_by[h as usize] = self.underrun_by[h as usize].saturating_add(1);
                any = true;
            }
            if !any {
                self.underrun_by[BY_NONE] = self.underrun_by[BY_NONE].saturating_add(1);
            }
        }
        self.record_done =
            self.record_done.wrapping_add(u32::from(seen & regs::events::RECORD_DONE != 0));
        self.fifo_underrun =
            self.fifo_underrun.saturating_add(u32::from(seen & regs::events::FIFO_UNDERRUN != 0));
        self.stream_overrun =
            self.stream_overrun.saturating_add(u32::from(seen & regs::events::STREAM_OVERRUN != 0));
        seen
    }

    /// One pass: read 0x0F, count, write the read bits back (one read, at most one write). `readout` = the arbiter,
    /// for the underrun attribution.
    pub fn poll<B: Bus>(&mut self, bus: &mut B, readout: &ReadOut) {
        let clear = self.count(bus.read_events(regs::EVENTS), readout);
        if clear != 0 {
            bus.clear_events(regs::EVENTS, clear);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readout::Holder;
    use fpga_model::{Events, RegFile};

    /// Events register model of the register map: set by the block, a write of 1 clears the bit.
    fn model(events: u16) -> RegFile<Events> {
        RegFile::with(Events { pending: events })
    }

    /// The old model's check: only the events row is accessed.
    fn only_events(m: &RegFile<Events>) -> bool {
        m.log().iter().all(|a| a.1 == regs::addr::EVENTS)
    }

    /// The values of the clearing writes.
    fn clears(m: &RegFile<Events>) -> Vec<u16> {
        m.writes().iter().map(|w| w.1).collect()
    }

    #[test]
    fn bits_match_docs_46() {
        assert_eq!((regs::events::FIFO_UNDERRUN, regs::events::STREAM_OVERRUN), (1 << 3, 1 << 4));
        // [1] record_ready: one event per take
        assert_eq!(regs::events::RECORD_READY, 1 << 1);
        assert_eq!(DEFINED, 0x1F);
    }

    #[test]
    fn idle_pass_reads_once_and_writes_nothing() {
        let (mut c, mut m) = (EventCounts::new(), model(0));
        c.poll(&mut m, &ReadOut::new());
        assert_eq!(
            (m.reads_of(regs::addr::EVENTS), m.writes().len(), c),
            (1, 0, EventCounts::new())
        );
        assert!(only_events(&m));
    }

    #[test]
    fn each_error_bit_counts_into_its_own_counter() {
        let mut c = EventCounts::new();
        for bit in [3u16, 4, 4] {
            c.poll(&mut model(1 << bit), &ReadOut::new());
        }
        assert_eq!((c.fifo_underrun, c.stream_overrun), (1, 2));
    }

    #[test]
    fn non_error_bits_are_cleared_but_not_counted() {
        // span swap: cleared, no counter (record done has its own count, the next test)
        let (mut c, mut m) = (EventCounts::new(), model(0b000_100));
        c.poll(&mut m, &ReadOut::new());
        assert_eq!((c, clears(&m), m.pending), (EventCounts::new(), vec![0b100], 0));
        assert!(only_events(&m));
    }

    #[test]
    fn record_done_sightings_are_counted_one_per_pass() {
        let mut c = EventCounts::new();
        for word in [0b000_001, 0, 0b000_101, 0b000_001] {
            let mut m = model(word);
            c.poll(&mut m, &ReadOut::new());
            assert_eq!(m.pending, 0, "the read bits are cleared");
        }
        assert_eq!((c.record_done, c.fifo_underrun, c.stream_overrun), (3, 0, 0));
        // wraps (a host difference of two reads stays right across 2^32)
        c.record_done = u32::MAX;
        c.poll(&mut model(1), &ReadOut::new());
        assert_eq!(c.record_done, 0);
    }

    #[test]
    fn clear_writes_back_only_the_read_bits() {
        // bit 4 sets between the read and the write: the write carries bits 3 and 0 only, bit 4 is read next pass
        let (mut c, mut m) = (EventCounts::new(), model(0b001001));
        let clear = c.count(m.read_events(regs::EVENTS), &ReadOut::new());
        m.pending |= 1 << 4;
        m.clear_events(regs::EVENTS, clear);
        assert_eq!((clear, m.pending), (0b001001, 1 << 4));
        c.poll(&mut m, &ReadOut::new());
        assert_eq!((c.fifo_underrun, c.stream_overrun, m.pending), (1, 1, 0));
        assert!(only_events(&m));
    }

    #[test]
    fn undefined_bits_are_neither_counted_nor_written() {
        let (mut c, mut m) = (EventCounts::new(), model(!DEFINED));
        c.poll(&mut m, &ReadOut::new());
        assert_eq!((c, m.writes().len()), (EventCounts::new(), 0));
    }

    #[test]
    fn counters_saturate() {
        let mut c = EventCounts { fifo_underrun: u32::MAX, ..EventCounts::new() };
        assert_eq!(c.count(1 << 3, &ReadOut::new()), 1 << 3);
        assert_eq!(c.fifo_underrun, u32::MAX);
    }

    #[test]
    fn shown_counts_stop_at_five_digits() {
        let c = EventCounts { fifo_underrun: 7, stream_overrun: u32::MAX, ..EventCounts::new() };
        assert_eq!(c.shown(), (7, 99_999));
    }

    #[test]
    fn underrun_is_attributed_to_the_holder_at_the_poll() {
        let (mut c, ro) = (EventCounts::new(), ReadOut::new());
        {
            let _shot = ro.claim(Holder::Shot).unwrap();
            c.poll(&mut model(1 << 3), &ro);
            c.poll(&mut model(1 << 3), &ro);
        }
        {
            let _csv = ro.claim(Holder::Csv).unwrap();
            c.poll(&mut model(1 << 3), &ro);
        }
        c.poll(&mut model(1 << 3), &ro);
        assert_eq!(c.fifo_underrun, 4);
        let by = c.underrun_by;
        assert_eq!((by[Holder::Shot as usize], by[Holder::Csv as usize], by[BY_NONE]), (2, 1, 1));
        assert_eq!(by.iter().sum::<u32>(), c.fifo_underrun);
    }

    #[test]
    fn coexisting_holders_each_count() {
        let (mut c, ro) = (EventCounts::new(), ReadOut::new());
        let _screen = ro.claim(Holder::Screen).unwrap();
        let _shot = ro.claim(Holder::Shot).unwrap();
        c.poll(&mut model(1 << 3), &ro);
        assert_eq!(
            (
                c.fifo_underrun,
                c.underrun_by[Holder::Screen as usize],
                c.underrun_by[Holder::Shot as usize],
                c.underrun_by[BY_NONE]
            ),
            (1, 1, 1, 0)
        );
    }

    #[test]
    fn other_bits_and_idle_polls_attribute_nothing() {
        let (mut c, ro) = (EventCounts::new(), ReadOut::new());
        let _shot = ro.claim(Holder::Shot).unwrap();
        c.poll(&mut model(0), &ro);
        c.poll(&mut model((1 << 4) | 0b101), &ro);
        assert_eq!(c.underrun_by, [0; BY_SLOTS]);
        assert_eq!((c.stream_overrun, c.record_done), (1, 1));
    }

    #[test]
    fn by_names_follow_the_holder_order() {
        assert_eq!(BY_NAMES.len(), HOLDERS.len() + 1);
        for (i, h) in HOLDERS.iter().enumerate() {
            assert_eq!(*h as usize, i);
            // exhaustive: a new Holder breaks this build until it has a name
            let want = match h {
                Holder::Screen => "scr",
                Holder::Csv => "csv",
                Holder::Shot => "shot",
                Holder::RefSave => "ref",
                Holder::Shadow => "shd",
                Holder::ShadowLoop => "shl",
                Holder::Console => "con",
                Holder::Scan => "scan",
            };
            assert_eq!(BY_NAMES[i], want);
        }
        assert_eq!(BY_NAMES[BY_NONE], "none");
    }

    #[test]
    fn by_counts_stop_at_two_digits() {
        let mut c = EventCounts::new();
        c.underrun_by[Holder::Shot as usize] = u32::MAX;
        assert_eq!(c.underrun_by_shown()[Holder::Shot as usize], BY_SHOWN_MAX);
    }
}
