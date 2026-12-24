//! The host take of the record read-out by docs/47 sections 5 to 7 (contract, not the driver): request, grant, window
//! placement, the FIFO of window words, release, re-window. Rows: docs/46 0x50-0x5E (win_offset, zip_m1, win_words,
//! cmd_take, cmd_release, take_len, cmd_rewindow, take_start, take_ref, record_fifo), event bit 1 record_ready.
use crate::{Behaviour, Written};
use regs::addr;
use std::vec::Vec;

/// Record format (`iface.FMT_*`): DUAL one sample of each channel per element, SINGLE two consecutive samples of one
/// channel, PEAK minimum and maximum of each channel (docs/47 section 2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fmt {
    Dual,
    Single,
    Peak,
}

impl Fmt {
    /// Bytes of one element.
    pub fn elem_bytes(self) -> usize {
        if self == Fmt::Peak { 4 } else { 2 }
    }
    /// Samples per channel of one element (PEAK: minimum and maximum count as two samples, minimum first).
    pub fn per_elem(self) -> usize {
        if self == Fmt::Dual { 1 } else { 2 }
    }
}

/// One record in its ring (docs/47 section 3): the ring's bytes and the four values the MCU reads of it (`start`,
/// `length`, `ref`, `triggered`) plus the trigger `lane`. Ring `2^-n` of the 64 KiB store: `65536 >> n` bytes.
#[derive(Clone, Debug)]
pub struct Record {
    pub fmt: Fmt,
    pub n: u8,
    /// Ring position (in elements) of the oldest element.
    pub start: u16,
    /// Elements written, 1 to 32768.
    pub length: u16,
    /// `triggered`: position of the trigger element; else the position after the newest element.
    pub ref_pos: u16,
    pub triggered: bool,
    /// SINGLE: which of the two samples crossed the level; 0 without a trigger.
    pub lane: u8,
    /// The ring's bytes, an element at `idx mod capacity` (section 2). Bytes no element wrote hold `Record::FILL`.
    pub bytes: Vec<u8>,
}

impl Record {
    /// What a ring byte holds that no element of the record wrote.
    pub const FILL: i8 = 0x55;

    /// Elements in one ring of layout `n`.
    pub fn capacity(fmt: Fmt, n: u8) -> usize {
        (65536usize >> n) / fmt.elem_bytes()
    }
    /// Samples per channel in one ring of layout `n` (section 2).
    pub fn ring_samples(fmt: Fmt, n: u8) -> usize {
        Self::capacity(fmt, n) * fmt.per_elem()
    }
    /// Byte of sample `s` (per channel, from ring position 0, taken modulo the ring) of channel `ch` (section 2.1:
    /// DUAL `2 s + ch`; SINGLE `s`; PEAK `4 (s >> 1) + 2 ch + (s & 1)`).
    fn byte_of(fmt: Fmt, n: u8, s: usize, ch: usize) -> usize {
        let s = s % Self::ring_samples(fmt, n);
        match fmt {
            Fmt::Dual => 2 * s + ch,
            Fmt::Single => s,
            Fmt::Peak => 4 * (s >> 1) + 2 * ch + (s & 1),
        }
    }

    /// A record of the samples `ch` per channel in time order (SINGLE: `ch[0]` only; PEAK: minimum, maximum, minimum,
    /// ...), written from ring element `start` on. `trigger` = (element number in the record, lane) when the trigger
    /// element was written. `ref` is then `start + element`; else the position after the newest element
    /// (docs/47 section 3, table of cases). The elements fit the ring.
    pub fn new(fmt: Fmt, n: u8, start: usize, ch: [&[i8]; 2], trigger: Option<(usize, u8)>) -> Record {
        let per = fmt.per_elem();
        assert!(ch[0].len() % per == 0 && ch[0].len() > 0, "samples of a record: whole elements");
        if fmt != Fmt::Single {
            assert_eq!(ch[0].len(), ch[1].len(), "both channels carry the same number of samples");
        }
        let length = ch[0].len() / per;
        let cap = Self::capacity(fmt, n);
        assert!(length <= cap && start < cap, "the record fits its ring");
        let mut bytes = vec![Self::FILL as u8; 65536usize >> n];
        for c in 0..(if fmt == Fmt::Single { 1 } else { 2 }) {
            for (j, &v) in ch[c].iter().enumerate() {
                bytes[Self::byte_of(fmt, n, start * per + j, c)] = v as u8;
            }
        }
        let (triggered, lane, at) = match trigger {
            Some((e, lane)) => {
                assert!(e < length && (lane == 0 || fmt == Fmt::Single));
                (true, lane, e)
            }
            None => (false, 0, length),
        };
        Record { fmt, n, start: start as u16, length: length as u16, ref_pos: ((start + at) % cap) as u16, triggered, lane, bytes }
    }

    /// Sample `s` of channel `ch` (ring position, per channel, modulo the ring).
    fn sample(&self, s: usize, ch: usize) -> i8 {
        self.bytes[Self::byte_of(self.fmt, self.n, s, if self.fmt == Fmt::Single { 0 } else { ch })] as i8
    }
}

/// Which request the take made (docs/47 section 7.1: LIVE with the `roll` setting at the take, else NEXT).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Next,
    Live,
}

/// The window rows as a take or re-window copied them (section 7.2): win_offset (two's complement), win_words, zip_m1.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Window {
    pub offset: i16,
    pub words: u16,
    pub zip_m1: u16,
}

/// The host read-out and slot manager behind the take rows.
///
/// - CMD_TAKE (any state): window rows copied, ready 0, FIFO empty, the ring given back, a new request of kind LIVE
///   (ROLL row written 1) or NEXT. NEXT is granted with the newest record when one finished since the last grant
///   (`fresh`), with the next `finish` otherwise; while `held` at once with the newest (in a sequence, `SEQUENCE` row 1:
///   ring `SEG_SEL` if it is below the number of records, else it waits). LIVE is granted with `live` if it is Some.
///   A grant is seen at the next bus read (the FPGA needs clocks; two bus writes are far apart): STATUS shows
///   TAKE_READY and EVENTS bit 1 (record_ready) is set then, so an events clear before the take is not lost.
/// - CMD_REWINDOW: only while owned: window rows copied again, ready 0, FIFO empty, the window placed on the same
///   record, ready 1 and event bit 1 again at the next read. While idle or waiting: nothing.
/// - CMD_RELEASE, CMD_ARM, CMD_RUN_HOLD: end (idle, ready 0). The rows 0x5A, 0x5C, 0x5D keep the granted record.
/// - RECORD_FIFO: one word per pop, `Window` placed words round the ring without end (the fetch does not stop at the
///   window's end); a pop while not ready fails the test.
pub struct Take {
    /// The finished records, oldest first (a sequence: ring `k` = `records[k]`).
    pub records: Vec<Record>,
    /// The record in flight for a LIVE take (None: no element yet or ended: a LIVE take waits). A grant takes a
    /// snapshot; the model does not let the ring keep filling.
    pub live: Option<Record>,
    /// The recorder is held (stop, hold): NEXT takes the newest record at once.
    pub held: bool,
    /// STATUS bits besides TAKE_READY (e.g. STOPPED | DONE_ANY).
    pub status: u16,
    /// docs/47 section 7.3 switch `short_full_window`, default on. Off: a SINGLE window as long as the ring places the
    /// trigger on sample 1 whatever `lane` is (the model of the full-length window, python record_model.HostReader).
    pub short_full_window: bool,
    /// EVENTS pending bits (a write of 1 clears): bit 1 record_ready is set by the take model itself, others by the test.
    pub events: u16,
    /// Records granted to the host so far (`records.len() > read_upto` is `fresh`).
    pub read_upto: usize,
    /// A take waits for its grant (state WAIT).
    pub pending: bool,
    /// The host owns a ring (state OWNED).
    pub claimed: bool,
    /// TAKE_READY: the FIFO holds its words.
    pub ready: bool,
    /// The granted record, kept after a release (rows 0x5A, 0x5C, 0x5D).
    pub granted: Option<Record>,
    /// The window rows of the last take / re-window.
    pub window: Window,
    /// Kind of the take in flight.
    pub kind: Request,
    /// A re-window waits for its ready.
    rewindow: bool,
    /// First window sample (ring position per channel) and the next word to pop.
    first: usize,
    cursor: usize,
    pub pops: u32,
    /// Bursts after this many fail at their start (None = never).
    pub fail_after: Option<usize>,
    pub bursts: usize,
    pub burst_pops: usize,
}

impl Default for Take {
    fn default() -> Self {
        Take {
            records: Vec::new(),
            live: None,
            held: false,
            status: 0,
            short_full_window: true,
            events: 0,
            read_upto: 0,
            pending: false,
            claimed: false,
            ready: false,
            granted: None,
            window: Window::default(),
            kind: Request::Next,
            rewindow: false,
            first: 0,
            cursor: 0,
            pops: 0,
            fail_after: None,
            bursts: 0,
            burst_pops: 0,
        }
    }
}

impl Take {
    /// Run mode without records: a NEXT take waits for `finish`.
    pub fn running() -> Self {
        Take::default()
    }
    /// Finished records held (a stopped scope): NEXT takes the newest at once (a sequence: ring SEG_SEL); STATUS shows
    /// `status` besides TAKE_READY.
    pub fn held(records: Vec<Record>, status: u16) -> Self {
        Take { records, held: true, status, ..Take::default() }
    }
    /// A record finishes (the writer's FINISH, the newest from now on).
    pub fn finish(&mut self, record: Record) {
        self.records.push(record);
    }

    fn end(&mut self) {
        (self.pending, self.claimed, self.ready, self.rewindow) = (false, false, false, false);
    }

    /// Copy the window rows (sections 7.1, 7.2); win_words 0 is not allowed (7.3).
    fn copy_rows(&mut self, written: &Written) {
        let w = Window {
            offset: written.or(addr::WIN_OFFSET, 0) as i16,
            words: written.or(addr::WIN_WORDS, 1),
            zip_m1: written.or(addr::ZIP_M1, 0),
        };
        assert!((1..=32768).contains(&w.words), "win_words {} outside 1..=32768 (docs/47 7.3)", w.words);
        self.window = w;
        self.cursor = 0;
    }

    /// The record a waiting NEXT / LIVE request is answered with now, if any (section 5, table of kinds).
    fn choose(&self, written: &Written) -> Option<Record> {
        match self.kind {
            Request::Live => self.live.clone(),
            Request::Next if self.held => {
                if written.or(addr::SEQUENCE, 0) & 1 == 1 {
                    self.records.get(written.or(addr::SEG_SEL, 0) as usize)
                } else {
                    self.records.last()
                }
                .cloned()
            }
            Request::Next => (self.records.len() > self.read_upto).then(|| self.records.last().cloned()).flatten(),
        }
    }

    /// Place the window on the granted record (section 7.3): first sample = trigger sample + win_offset, modulo the ring.
    fn place(&mut self) {
        let r = self.granted.as_ref().expect("a granted record");
        let ring = Record::ring_samples(r.fmt, r.n);
        let trigger = match r.fmt {
            Fmt::Dual => r.ref_pos as usize,
            Fmt::Peak => 2 * r.ref_pos as usize,
            Fmt::Single => {
                let full = 2 * self.window.words as usize >= ring;
                2 * r.ref_pos as usize + if full && !self.short_full_window { 1 } else { r.lane as usize }
            }
        };
        self.first = (trigger as i64 + self.window.offset as i64).rem_euclid(ring as i64) as usize;
        self.cursor = 0;
    }

    /// A pending grant or re-window completes (the FPGA's clocks pass between two bus accesses).
    fn settle(&mut self, written: &Written) {
        if self.pending {
            if let Some(r) = self.choose(written) {
                if self.kind == Request::Next {
                    self.read_upto = self.records.len();
                }
                (self.pending, self.claimed, self.ready, self.granted) = (false, true, true, Some(r));
                self.place();
                self.events |= regs::events::RECORD_READY;
            }
        } else if self.rewindow {
            (self.rewindow, self.ready) = (false, true);
            self.place();
            self.events |= regs::events::RECORD_READY;
        }
    }

    /// Word `k` of the window stream (section 7.3, table FIFO): low byte first item.
    fn word(&self, k: usize) -> u16 {
        let r = self.granted.as_ref().expect("a granted record");
        let ring = Record::ring_samples(r.fmt, r.n);
        let at = |s: usize, ch: usize| r.sample((self.first + s) % ring, ch) as u8 as u16;
        let single = r.fmt == Fmt::Single;
        if self.window.zip_m1 == 0 {
            return if single { at(2 * k, 0) | at(2 * k + 1, 0) << 8 } else { at(k, 0) | at(k, 1) << 8 };
        }
        // each group of zip_m1 + 1 samples from the first window sample: maximum, then minimum (signed)
        let ratio = self.window.zip_m1 as usize + 1;
        let (group, minimum) = if single { (k, false) } else { (k / 2, k % 2 == 1) };
        let extreme = |ch: usize, min: bool| {
            let v = (group * ratio..(group + 1) * ratio).map(|s| at(s, ch) as u8 as i8);
            (if min { v.min() } else { v.max() }).expect("a group") as u8 as u16
        };
        if single { extreme(0, false) | extreme(0, true) << 8 } else { extreme(0, minimum) | extreme(1, minimum) << 8 }
    }
}

impl Behaviour for Take {
    fn write(&mut self, reg: u8, value: u16, written: &Written) {
        match reg {
            addr::CMD_TAKE => {
                self.end();
                self.copy_rows(written);
                self.kind = if written.or(addr::ROLL, 0) & 1 == 1 { Request::Live } else { Request::Next };
                self.pending = true;
            }
            addr::CMD_REWINDOW if self.claimed => {
                self.ready = false;
                self.copy_rows(written);
                self.rewindow = true;
            }
            addr::CMD_RELEASE | addr::CMD_ARM | addr::CMD_RUN_HOLD => self.end(),
            addr::EVENTS => self.events &= !value,
            _ => {}
        }
    }
    fn read(&mut self, reg: u8, written: &Written) -> Option<u16> {
        // a pop is no wait: it sees the FIFO as the last status read left it
        if reg != addr::RECORD_FIFO {
            self.settle(written);
        }
        let granted = self.granted.as_ref();
        Some(match reg {
            addr::STATUS => self.status | if self.ready { regs::status::TAKE_READY } else { 0 },
            addr::EVENTS => self.events,
            addr::TAKE_LEN => granted.map_or(0, |r| r.length),
            addr::TAKE_START => granted.map_or(0, |r| r.start),
            addr::TAKE_REF => granted.map_or(0, |r| r.ref_pos | (r.triggered as u16) << 15),
            addr::RECORD_FIFO => {
                assert!(self.ready && self.claimed, "pop before take_ready on a taken record (docs/47 7.3)");
                let v = self.word(self.cursor);
                self.cursor += 1;
                self.pops += 1;
                v
            }
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RegFile;
    use regs::{status, Bus};

    /// DUAL record of 10 elements, CH1 = -5..4, CH2 = 10 * CH1, trigger element 5, in ring 0 of n = 1 from element 0.
    fn dual10() -> Record {
        let a: Vec<i8> = (-5..5).collect();
        let b: Vec<i8> = a.iter().map(|v| v * 10).collect();
        Record::new(Fmt::Dual, 1, 0, [&a, &b], Some((5, 0)))
    }

    /// A held DUAL record: take at once, window at trigger - 2 (offset -2), words (CH1, CH2) low byte first.
    #[test]
    fn held_take_places_the_window_from_the_trigger() {
        let mut b = RegFile::with(Take::held(vec![dual10()], status::STOPPED));
        b.set(regs::WIN_OFFSET, -2i16 as u16);
        b.set(regs::WIN_WORDS, 4);
        b.strobe(regs::CMD_TAKE);
        assert_eq!(b.read_row(regs::STATUS), status::STOPPED | status::TAKE_READY);
        let w: Vec<u16> = (0..4).map(|_| b.pop(regs::RECORD_FIFO)).collect();
        // trigger sample 5 -> first sample 3: CH1 -2, -1, 0, 1; CH2 -20, -10, 0, 10
        let expect = [(-2i8, -20i8), (-1, -10), (0, 0), (1, 10)].map(|(x, y)| x as u8 as u16 | (y as u8 as u16) << 8);
        assert_eq!(w, expect);
        assert_eq!((b.read_row(regs::TAKE_LEN), b.read_row(regs::TAKE_START), b.read_raw(regs::addr::TAKE_REF)), (10, 0, 5 | 1 << 15));
        b.strobe(regs::CMD_RELEASE);
        assert_eq!(b.read_row(regs::STATUS), status::STOPPED);
        assert_eq!(b.read_row(regs::TAKE_LEN), 10, "keeps its value after the release");
    }

    /// Run mode: a take waits for a record finished after it; the record_ready event comes with TAKE_READY.
    #[test]
    fn running_take_waits_for_the_next_finish() {
        let mut t = Take::running();
        t.finish(dual10());
        t.read_upto = 1; // read earlier
        let mut b = RegFile::with(t);
        b.strobe(regs::CMD_TAKE);
        assert_eq!((b.read_row(regs::STATUS), b.read_events(regs::EVENTS)), (0, 0));
        b.finish(dual10());
        assert_eq!(b.read_row(regs::STATUS), status::TAKE_READY);
        assert_eq!(b.read_events(regs::EVENTS), regs::events::RECORD_READY);
    }

    #[test]
    #[should_panic(expected = "pop before take_ready")]
    fn pop_before_ready_fails() {
        RegFile::with(Take::running()).pop(regs::RECORD_FIFO);
    }
}

/// Tests with values worked out by hand from docs/47 (section numbers in each doc line).
#[cfg(test)]
mod contract {
    use super::*;
    use crate::RegFile;
    use regs::{events, status, Bus};

    /// FIFO word of two bytes, first item low.
    fn w(low: i8, high: i8) -> u16 {
        low as u8 as u16 | (high as u8 as u16) << 8
    }
    const FILL: i8 = Record::FILL;
    /// A held file with `records`, window rows set, the take given and status read.
    fn taken(records: Vec<Record>, offset: i16, words: u16, zip_m1: u16) -> RegFile<Take> {
        let mut b = RegFile::with(Take::held(records, 0));
        (b.set(regs::WIN_OFFSET, offset as u16), b.set(regs::WIN_WORDS, words), b.set(regs::ZIP_M1, zip_m1));
        b.strobe(regs::CMD_TAKE);
        assert_eq!(b.read_row(regs::STATUS), status::TAKE_READY);
        b
    }
    fn pops(b: &mut RegFile<Take>, n: usize) -> Vec<u16> {
        (0..n).map(|_| b.pop(regs::RECORD_FIFO)).collect()
    }

    /// 7.3: DUAL, trigger element 1 of a 4-element record from ring position 0, win_offset -3: the first window sample is
    /// 1 - 3 = -2 = 16382 of the 16384-sample ring (n = 1), two samples before the record start: ring bytes no element
    /// wrote (FILL). The fetch does not stop at win_words (2): words 3 and 4 go on round the ring (here the record's
    /// samples 2, 3: the window is 4 long in effect).
    #[test]
    fn window_begins_before_the_record() {
        let r = Record::new(Fmt::Dual, 1, 0, [&[1, 2, 3, 4], &[-1, -2, -3, -4]], Some((1, 0)));
        let mut b = taken(vec![r], -3, 2, 0);
        assert_eq!(pops(&mut b, 4), [w(FILL, FILL), w(FILL, FILL), w(1, -1), w(2, -2)]);
        assert_eq!(pops(&mut b, 2), [w(3, -3), w(4, -4)], "the fetch goes on after the window");
    }

    /// 7.3 zip: zip_m1 = 2 is groups of 3 from the first window sample, DUAL words (max CH1, max CH2) then
    /// (min CH1, min CH2). Groups (3,-1,4) / (0,2,-2): max (4, 2), min (-1, -2); (1,-5,9) / (7,7,-7): max (9, 7), min (-5, -7).
    #[test]
    fn zip_groups_give_maximum_then_minimum() {
        let r = Record::new(Fmt::Dual, 1, 0, [&[3, -1, 4, 1, -5, 9], &[0, 2, -2, 7, 7, -7]], Some((0, 0)));
        let mut b = taken(vec![r], 0, 4, 2);
        assert_eq!(pops(&mut b, 4), [w(4, 2), w(-1, -2), w(9, 7), w(-5, -7)]);
    }

    /// 6 (table of cases) and 7.3: no trigger: take_triggered 0 and take_ref the position after the newest element
    /// (start 10 + 3 elements = 13); the same formula counts from there: win_offset = -3 shows the newest 3 samples.
    #[test]
    fn no_trigger_counts_from_the_position_after_the_last_element() {
        let r = Record::new(Fmt::Dual, 1, 10, [&[7, 8, 9], &[17, 18, 19]], None);
        let mut b = taken(vec![r], -3, 3, 0);
        assert_eq!((b.read_raw(regs::addr::TAKE_REF), b.read_row(regs::TAKE_START), b.read_row(regs::TAKE_LEN)), (13, 10, 3));
        assert_eq!(pops(&mut b, 3), [w(7, 17), w(8, 18), w(9, 19)]);
    }

    /// 7.3 SINGLE: trigger sample = 2 * ref + lane = 3 (trigger element 1, lane 1); win_offset -3 starts at sample 0
    /// and win_offset -2 at sample 1, an odd start in the middle of an element; words (sample n, sample n + 1).
    /// With w = 5 samples (odd) the high byte of the last word (sample 5 = 15) is outside the window.
    #[test]
    fn single_with_an_odd_point_count_and_an_odd_start() {
        let mk = || Record::new(Fmt::Single, 1, 0, [&[10, 11, 12, 13, 14, 15], &[]], Some((1, 1)));
        let mut b = taken(vec![mk()], -3, 3, 0);
        assert_eq!(pops(&mut b, 3), [w(10, 11), w(12, 13), w(14, 15)], "w = 5 would drop the 15 of the last word");
        let mut b = taken(vec![mk()], -2, 3, 0);
        assert_eq!(pops(&mut b, 3), [w(11, 12), w(13, 14), w(15, FILL)]);
    }

    /// 7.3 zip, SINGLE, odd group: zip_m1 = 2 gives groups of 3 samples from sample 0, word (max, min), a group
    /// across two elements: (-3, 5, -8) -> (5, -8); (2, 7, -1) -> (7, -1).
    #[test]
    fn single_zip_with_an_odd_group() {
        let r = Record::new(Fmt::Single, 1, 0, [&[-3, 5, -8, 2, 7, -1], &[]], Some((0, 0)));
        let mut b = taken(vec![r], 0, 2, 2);
        assert_eq!(pops(&mut b, 2), [w(5, -8), w(7, -1)]);
    }

    /// 7.3 full ring in SINGLE (n = 4: 4096 samples, 2048 elements), post = 10: trigger element 2037, last element 2047.
    /// Short window: win_offset = 2 * post + 2 - 4096 = -4074, w = 4095: the first sample is 2 * 2037 + lane - 4074 = lane
    /// (record sample `lane`), so the trigger is sample 4074 of the window for both lanes. Switch off: the lane is
    /// ignored, w = 4096, win_offset = 2 * 10 + 1 - 4096 = -4075: first sample 4075 - 4075 = 0 for both lanes.
    #[test]
    fn full_ring_single_window_is_one_sample_short() {
        let data: Vec<i8> = (0..4096).map(|j| (j % 100) as i8).collect();
        let rec = |lane| Record::new(Fmt::Single, 4, 0, [&data, &[]], Some((2037, lane)));
        for lane in [0u8, 1] {
            let mut b = taken(vec![rec(lane)], -4074, 2048, 0);
            let first = pops(&mut b, 1)[0];
            assert_eq!(first, w(lane as i8, lane as i8 + 1), "lane {lane}: window sample 0 is record sample {lane}");
        }
        for lane in [0u8, 1] {
            let mut t = Take::held(vec![rec(lane)], 0);
            t.short_full_window = false;
            let mut b = RegFile::with(t);
            (b.set(regs::WIN_OFFSET, -4075i16 as u16), b.set(regs::WIN_WORDS, 2048));
            b.strobe(regs::CMD_TAKE);
            b.read_row(regs::STATUS);
            assert_eq!(pops(&mut b, 1)[0], w(0, 1), "lane {lane}: switch off, first sample 0 whatever the lane");
        }
    }

    /// 5 (NEXT in a held sequence) and 6: ring seg_sel is granted when seg_sel < count, else the take waits and the
    /// grant comes when a valid value is written; a seg_sel written after the grant does not touch the granted record
    /// (7.2). Ring k holds CH1 = 10 k + 1, CH2 = -(10 k + 1) at the trigger sample.
    #[test]
    fn sequence_record_follows_seg_sel() {
        let ring = |k: i8| Record::new(Fmt::Dual, 2, 0, [&[10 * k + 1, 5], &[-10 * k - 1, 5]], Some((0, 0)));
        let mut b = RegFile::with(Take::held((0..3).map(ring).collect(), status::STOPPED));
        (b.set(regs::SEQUENCE, 1), b.set(regs::WIN_WORDS, 1), b.set(regs::SEG_SEL, 3));
        b.strobe(regs::CMD_TAKE);
        assert_eq!(b.read_row(regs::STATUS), status::STOPPED, "seg_sel 3 >= count 3: waits");
        b.set(regs::SEG_SEL, 2);
        assert_eq!(b.read_row(regs::STATUS), status::STOPPED | status::TAKE_READY);
        b.set(regs::SEG_SEL, 0);
        assert_eq!((b.pop(regs::RECORD_FIFO), b.read_row(regs::TAKE_LEN)), (w(21, -21), 2));
        b.strobe(regs::CMD_TAKE);
        assert_eq!(b.read_row(regs::STATUS) & status::TAKE_READY, status::TAKE_READY);
        assert_eq!(b.pop(regs::RECORD_FIFO), w(1, -1), "the new take reads ring 0");
    }

    /// 7.2: rows written after the take, before the grant, change nothing; 7.1: a re-window while OWNED copies the rows
    /// again, ready falls and rises again with event bit 1; an event cleared before the take is set again by the grant;
    /// a re-window in WAIT does nothing (the rows of the waiting take stay).
    #[test]
    fn rows_are_copied_at_take_and_rewindow() {
        let r = Record::new(Fmt::Dual, 1, 0, [&[1, 2, 3, 4], &[11, 12, 13, 14]], Some((0, 0)));
        let mut t = Take::running();
        t.finish(r);
        let mut b = RegFile::with(t);
        (b.set(regs::WIN_OFFSET, 1), b.set(regs::WIN_WORDS, 2));
        b.clear_events(regs::EVENTS, 0xFFFF);
        b.strobe(regs::CMD_TAKE);
                // the grant is only seen at a read: the take is still in WAIT, so this re-window does nothing
        (b.set(regs::WIN_OFFSET, 2), b.strobe(regs::CMD_REWINDOW));
        assert_eq!(b.read_row(regs::STATUS), status::TAKE_READY);
        assert_eq!(b.read_events(regs::EVENTS), events::RECORD_READY, "set after the clear");
        assert_eq!(pops(&mut b, 2), [w(2, 12), w(3, 13)], "rows of the take: offset 1");
        b.set(regs::WIN_OFFSET, 3);
        b.strobe(regs::CMD_REWINDOW);
        b.clear_events(regs::EVENTS, events::RECORD_READY);
        assert_eq!(b.read_events(regs::EVENTS), events::RECORD_READY, "the re-window's ready sets bit 1 again");
        assert_eq!(pops(&mut b, 1), [w(4, 14)], "rows of the re-window: offset 3, from the start of the window again");
    }

    /// 7.1: release, arm and run/hold end the take: ready 0, a pop fails; a take then waits for the next record.
    #[test]
    fn commands_end_the_take() {
        for end in [regs::CMD_RELEASE, regs::CMD_ARM, regs::CMD_RUN_HOLD] {
            let r = Record::new(Fmt::Dual, 1, 0, [&[1], &[2]], Some((0, 0)));
            let mut b = taken(vec![r], 0, 1, 0);
            b.strobe(end);
            assert_eq!(b.read_row(regs::STATUS), 0);
            assert_eq!(b.read_row(regs::TAKE_LEN), 1, "the record's values stay after the end");
        }
    }

    /// The `roll` row takes effect at the next record start: a take before it is a NEXT and gets nothing of the record
    /// in flight.
    #[test]
    fn roll_written_without_an_arm_takes_nothing() {
        let mut t = Take::running();
        t.live = Some(Record::new(Fmt::Dual, 1, 0, [&[1, 2, 3], &[4, 5, 6]], None));
        let mut b = RegFile::with(t);
        (b.set(regs::ROLL, 1), b.strobe(regs::CMD_TAKE));
        assert_eq!(b.read_row(regs::STATUS), 0, "ROLL written without an arm takes nothing");
    }

    /// 5: a LIVE take (roll) is answered with the record in flight, a snapshot: triggered 0, ref = the next position.
    #[test]
    fn roll_take_waits_for_the_live_record() {
        let mut b = RegFile::with(Take::running());
        (b.set(regs::ROLL, 1), b.set(regs::WIN_OFFSET, -2i16 as u16), b.set(regs::WIN_WORDS, 2));
        b.strobe(regs::CMD_TAKE);
        assert_eq!(b.read_row(regs::STATUS), 0);
        b.live = Some(Record::new(Fmt::Dual, 1, 0, [&[1, 2, 3], &[4, 5, 6]], None));
        assert_eq!(b.read_row(regs::STATUS), status::TAKE_READY);
        assert_eq!((b.read_raw(regs::addr::TAKE_REF), pops(&mut b, 2)), (3, vec![w(2, 5), w(3, 6)]));
    }

    #[test]
    #[should_panic(expected = "pop before take_ready")]
    fn pop_after_a_rewindow_before_ready_fails() {
        let r = Record::new(Fmt::Dual, 1, 0, [&[1], &[2]], Some((0, 0)));
        let mut b = taken(vec![r], 0, 1, 0);
        b.strobe(regs::CMD_REWINDOW);
        b.pop(regs::RECORD_FIFO);
    }

    #[test]
    #[should_panic(expected = "win_words 0 outside")]
    fn zero_win_words_fails() {
        let mut b = RegFile::with(Take::running());
        (b.set(regs::WIN_WORDS, 0), b.strobe(regs::CMD_TAKE));
    }
}
