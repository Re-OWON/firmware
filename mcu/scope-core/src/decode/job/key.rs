//! The key of the decode job: which samples a decode reads, with which options, and which lanes.
//! Pure values; the tests are in key_tests.rs.

use crate::acq::Depth;
use crate::decode::{
    self,
    menu::{DecodeItem, DecodeOptions, PackedOptions},
};
use crate::take::{DecodeTake, Lane};
use crate::window::Window;

/// Live pre-roll bound, samples before the window read in RUN: 2 TIMING_CHUNK_POPS steps, counted
/// in the LIVE_DECODE_MAX read (worst read time unchanged: a window over 7168 samples decodes 1024
/// fewer of them; a shorter one reads up to 1024 more, ~1.2-2.6 ms per live read at 1.14-2.54 us
/// per sample, <= 10 reads/s). It reaches 34 frames before the window at 3 samples per bit (the
/// decodable minimum), 1 frame at 9600 Bd and 1 MS/s; a pre-roll that does not reach an idle gap
/// drops the leading rows (`Key::starts_inside`).
pub(super) const LIVE_PREROLL: u32 = 1024;

/// The lanes a take pops.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lanes {
    /// One lane: 0 = FIFO_A (CH1), 1 = FIFO_B (CH2); `DecodeJob::feed`.
    One(u8),
    /// Both: per sample the FIFO_A pop, then the FIFO_B pop; `DecodeJob::feed_pairs`.
    Both,
}

/// The samples a decode reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reads {
    /// The display window of the held record (start::display_window) and its pre-roll: the bus row.
    Window(Window),
    /// The event list: a record of `depth` samples from `first` on, less the last `unwritten`.
    Record { depth: Depth, first: u16, unwritten: u16 },
}

/// What a decode result belongs to; a different key restarts the job.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    /// Record generation (acquire::RecordView::gen).
    pub gen: u32,
    /// Decode options without the Format field (Format changes only the text drawn).
    pub options: PackedOptions,
    pub reads: Reads,
    /// Record sample rate, samples/s.
    pub sample_rate: u32,
    /// The record runs (RUN): each decode read is a run's, at most take::LIVE_DECODE_MAX samples,
    /// and the thresholds carry over to the next record of the same key-without-gen
    /// (`same_but_gen`).
    pub live: bool,
}

impl Key {
    pub fn new(gen: u32, options: DecodeOptions, win: Window, sample_rate: u32) -> Key {
        Key {
            gen,
            options: PackedOptions::new(DecodeItem::Format.put(options, 0)),
            reads: Reads::Window(win),
            sample_rate,
            live: false,
        }
    }

    /// The event list's key of this held key: the whole record of `depth` samples, the window left
    /// out (a window move keeps the key). A live key stays as it is (the list is for a stopped
    /// record).
    #[inline(never)]
    pub fn listing(self, depth: Depth) -> Key {
        self.listing_part(depth, (0, depth.samples()))
    }

    /// The event list's key of the written samples `written` = [lo, hi) of a record of `depth`
    /// samples (start::Partial::samples: a cut deep record or a roll record holds stale data
    /// outside it, which would decode to garbage). `unwritten` saturates: a 64K record with nothing
    /// written reads one sample, which lists nothing.
    #[inline(never)]
    pub fn listing_part(self, depth: Depth, written: (u32, u32)) -> Key {
        if self.live {
            return self;
        }
        let n = depth.samples();
        let hi = written.1.min(n);
        let lo = written.0.min(hi);
        // lo = 65536 (the end of a 64K record: nothing to read) is held as 65535 with 1 unwritten
        let first = lo.min(u32::from(u16::MAX));
        let unwritten = (n - hi).max(lo - first).min(u32::from(u16::MAX)) as u16;
        Key { reads: Reads::Record { depth, first: first as u16, unwritten }, ..self }
    }

    /// The depth of the record an event list key reads; None = a window's key.
    pub fn list(&self) -> Option<Depth> {
        if let Reads::Record { depth, .. } = self.reads { Some(depth) } else { None }
    }

    /// The key of a running record (`live`).
    pub fn with_live(self, live: bool) -> Key {
        Key { live, ..self }
    }

    /// The same key but for the record generation (a live decode's thresholds carry over).
    pub fn same_but_gen(&self, other: &Key) -> bool {
        Key { gen: other.gen, ..*self } == *other
    }

    /// The run's decode read of this key (take::Config::decode): the window's samples of its
    /// lane(s).
    pub fn take(&self) -> DecodeTake {
        let lane = match self.lanes() {
            Lanes::One(l) => Lane::channel(l == 1),
            Lanes::Both => Lane::DecodePairs,
        };
        DecodeTake { first: self.first(), len: self.len(), lane, live: self.live }
    }

    /// The lanes read: both for I2C / SPI, else the decode input (0 = CH1 = FIFO_A, 1 = CH2 =
    /// FIFO_B).
    pub fn lanes(&self) -> Lanes {
        if decode::menu::protocol(self.options.get()).two_lanes() {
            Lanes::Both
        } else {
            Lanes::One(u8::from(decode::menu::input_ch2(self.options.get())))
        }
    }

    /// Record sample of entry sample 0 (the window's first; >= 0 for every window, window tests;
    /// the event list: the written part's first).
    pub(super) fn origin(&self) -> u32 {
        match self.reads {
            Reads::Window(win) => win.first().max(0) as u32,
            Reads::Record { first, .. } => u32::from(first),
        }
    }

    /// Samples read before the window: held, the record's samples before it (the read starts at
    /// record sample 0, take clips it to the valid part; at most 65535 = decode::list
    /// `EntryList::set_floor`'s bound, a 64K record's last sample); live, at most `LIVE_PREROLL` of
    /// them (counted in the LIVE_DECODE_MAX read); the event list: none.
    pub(super) fn preroll(&self) -> u32 {
        if self.list().is_some() {
            0
        } else if self.live {
            self.origin().min(LIVE_PREROLL)
        } else {
            self.origin().min(u32::from(u16::MAX))
        }
    }

    /// The read starts inside the record (a live pre-roll cut by `LIVE_PREROLL`; `skip` = the
    /// take's clip to the valid part, whose first sample is the record's start): the decoder waits
    /// for an idle line (`Decoder::wait_idle`).
    pub(super) fn starts_inside(&self, skip: u32) -> bool {
        self.list().is_none() && skip == 0 && self.first() > 0
    }

    /// First record sample read.
    pub(super) fn first(&self) -> u32 {
        self.origin() - self.preroll()
    }

    /// Samples read per phase: the pre-roll and the window's span (an empty window reads nothing;
    /// the event list: the record's depth).
    pub(super) fn len(&self) -> u32 {
        match self.reads {
            Reads::Record { depth, first, unwritten } => {
                depth.samples().saturating_sub(u32::from(first) + u32::from(unwritten))
            }
            Reads::Window(win) => match win.span() {
                0 => 0,
                n => self.preroll() + n,
            },
        }
    }
}
