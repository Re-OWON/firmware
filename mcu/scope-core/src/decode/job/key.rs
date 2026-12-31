//! The key of the decode job: which samples a decode reads, with which options, and which lanes.
//! Pure values; the tests are in key_tests.rs.

use core::num::NonZeroU16;

use crate::acq::Depth;
use crate::decode::menu::{DecodeItem, DecodeOptions, PackedOptions};
use crate::take::{DecodeTake, LIVE_DECODE_MAX, Lane};
use crate::window::Window;

mod cold;

/// Live pre-roll bound, samples before the window read in RUN: 2 TIMING_CHUNK_POPS steps, counted
/// in the LIVE_DECODE_MAX read (the read time stays bounded). It reaches 34 frames before the
/// window at 3 samples per bit (the decodable minimum), 1 frame at 9600 Bd and 1 MS/s; a pre-roll
/// that does not reach an idle gap drops the leading rows (`Key::starts_inside`).
pub(super) const LIVE_PREROLL: u32 = 1024;

/// Samples listed before the trigger sample by a live read shorter than its window (`Key::around`).
const TRIGGER_LEAD: u32 = 2048;

/// `TRIGGER_LEAD` of a serial trigger that lies in the stop bit of its byte (UART, Modbus, DMX512:
/// `Key::around_byte_end`). With the pre-roll it holds the 9 idle bits and the 9.5 bits up to the
/// stop bit's centre that a UART byte needs (`Key::starts_inside`) at 276 samples per bit: 9600 Bd
/// at 2.5 MS/s has 260. The other samples are for the rest of a frame that goes on.
const BYTE_LEAD: u32 = 4096;
const _: () = assert!(BYTE_LEAD > (LIVE_DECODE_MAX - LIVE_PREROLL) / 2, "most lie before");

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
    /// The display window of the held record (setup::display_window) and its pre-roll: the bus row.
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
    /// Record sample rate in quarter samples/s, exact: every acquisition rate is a multiple of 0.25
    /// S/s (`AcqDerived::rate_milli_sps`, 0.25 S/s up to 250 MS/s = 1e9 quarters; test
    /// `held_key_rate_is_the_exact_acquisition_rate`); a u64 in milli-S/s would grow the job.
    pub rate_quarter_sps: u32,
    /// The record runs (RUN): each decode read is a run's, at most take::LIVE_DECODE_MAX samples,
    /// and the thresholds carry over to the next record of the same key-without-gen
    /// (`same_but_gen`). The value is the window sample, counted from 1, that the read lists from
    /// (`around`). None = a held record.
    pub live: Option<NonZeroU16>,
}

impl Key {
    /// The options as a key holds them: the Format item only shows the entries, it decodes none of
    /// them.
    pub fn pack_options(options: DecodeOptions) -> PackedOptions {
        PackedOptions::new(DecodeItem::Format.put(options, 0))
    }

    /// A key at `sample_rate` samples/s (whole; `with_rate_milli_sps` for the exact rate).
    pub fn new(gen: u32, options: DecodeOptions, win: Window, sample_rate: u32) -> Key {
        Key {
            gen,
            options: Key::pack_options(options),
            reads: Reads::Window(win),
            rate_quarter_sps: sample_rate.saturating_mul(4),
            live: None,
        }
    }

    /// The key at the exact record rate, milli-samples/s.
    pub fn with_rate_milli_sps(self, rate_milli_sps: u64) -> Key {
        debug_assert!(rate_milli_sps % 250 == 0, "a multiple of 0.25 S/s");
        Key { rate_quarter_sps: (rate_milli_sps / 250).min(u64::from(u32::MAX)) as u32, ..self }
    }

    /// The record rate, milli-samples/s, exact.
    pub fn rate_milli_sps(&self) -> u64 {
        u64::from(self.rate_quarter_sps) * 250
    }

    /// The rate in whole samples/s, as the decoders take it (a rate under 1 S/s gives 0).
    pub fn sample_rate(&self) -> u32 {
        self.rate_quarter_sps / 4
    }

    /// The window and the exact rate of the key (`job::window_part_of`): the part of a window key
    /// that a time base, position or depth set changes.
    pub fn window_part(&self) -> (Reads, u64) {
        (self.reads, self.rate_milli_sps())
    }

    /// The event list's key of this held key: the whole record of `depth` samples, the window left
    /// out (a window move keeps the key). A live key stays as it is (the list is for a stopped
    /// record).
    #[inline(never)]
    pub fn listing(self, depth: Depth) -> Key {
        self.listing_part(depth, (0, depth.samples()))
    }

    /// The depth of the record an event list key reads; None = a window's key.
    pub fn list(&self) -> Option<Depth> {
        if let Reads::Record { depth, .. } = self.reads { Some(depth) } else { None }
    }

    /// The key of a running record (`live`).
    pub fn with_live(self, live: bool) -> Key {
        Key { live: live.then_some(NonZeroU16::MIN), ..self }
    }

    pub fn live(&self) -> bool {
        self.live.is_some()
    }

    /// The key of a running record whose trigger sample is `trigger`: if the window is longer than
    /// a read, the read lies around the trigger, `TRIGGER_LEAD` samples of it before and the rest
    /// after, inside the window. A trigger outside the window leaves the read at the window's
    /// start.
    pub fn around(self, trigger: i32) -> Key {
        self.listed_before(trigger, TRIGGER_LEAD)
    }

    /// `around` for a trigger at the end of a byte: `BYTE_LEAD` samples before it.
    pub fn around_byte_end(self, trigger: i32) -> Key {
        self.listed_before(trigger, BYTE_LEAD)
    }

    fn listed_before(self, trigger: i32, lead: u32) -> Key {
        let Reads::Window(win) = self.reads else { return self };
        let (at, span) = (i64::from(trigger) - i64::from(self.origin()), win.span());
        if !self.live() || self.len() <= LIVE_DECODE_MAX || !(0..i64::from(span)).contains(&at) {
            return self;
        }
        let last = span - (LIVE_DECODE_MAX - LIVE_PREROLL);
        // at most a 64K record less a read
        let left_out = (at as u32).saturating_sub(lead).min(last) as u16;
        Key { live: Some(NonZeroU16::MIN.saturating_add(left_out)), ..self }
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
        DecodeTake { first: self.first(), len: self.len(), lane, live: self.live() }
    }

    /// The lanes read: both for I2C / SPI, else the decode input (0 = CH1 = FIFO_A, 1 = CH2 =
    /// FIFO_B).
    pub fn lanes(&self) -> Lanes {
        if self.options.get().protocol.two_lanes() {
            Lanes::Both
        } else {
            Lanes::One(u8::from(self.options.get().input_ch2))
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

    /// Record sample of the first sample whose entries are listed.
    fn listed_from(&self) -> u32 {
        self.origin() + self.left_out()
    }

    /// Samples from the window's first to the first one whose entries are listed.
    pub(super) fn left_out(&self) -> u32 {
        self.live.map_or(0, |from| u32::from(from.get() - 1))
    }

    /// The listed part of a window that a live read does not hold whole, in window samples: its
    /// first and the end of the read. None = the whole window is listed.
    pub(super) fn part(&self) -> Option<(u32, u32)> {
        let (from, len) = (self.left_out(), self.len());
        (self.live() && (from > 0 || len > LIVE_DECODE_MAX))
            .then(|| (from, from + len.min(LIVE_DECODE_MAX) - self.preroll()))
    }

    /// Samples read before the first listed one: held, the record's samples before it (the read
    /// starts at record sample 0, take clips it to the valid part; at most 65535 = decode::list
    /// `EntryList::set_floor`'s bound, a 64K record's last sample); live, at most `LIVE_PREROLL` of
    /// them (counted in the LIVE_DECODE_MAX read); the event list: none.
    #[inline(never)] // one copy
    pub(super) fn preroll(&self) -> u32 {
        if self.list().is_some() {
            0
        } else if self.live() {
            self.listed_from().min(LIVE_PREROLL)
        } else {
            self.origin().min(u32::from(u16::MAX))
        }
    }

    /// The read starts inside the record (a live pre-roll cut by `LIVE_PREROLL`; `skip` = the
    /// take's clip to the valid part, whose first sample is the record's start): the decoder waits
    /// for the start of a frame (`Decoder::wait_frame_start`). A held record (list or window) does
    /// not wait: a byte stream without a pause would then list nothing. The price: a record that
    /// starts inside a UART frame can list wrong bytes without a fault in its first frames, until
    /// the decoder is in step (measured on random bytes without a pause: up to 11 frames).
    pub(super) fn starts_inside(&self, skip: u32) -> bool {
        self.list().is_none() && skip == 0 && self.first() > 0
    }

    /// First record sample read.
    pub(super) fn first(&self) -> u32 {
        self.listed_from() - self.preroll()
    }

    /// Samples read per phase: the pre-roll and the window from `listed_from` on (an empty window
    /// reads nothing; the event list: the record's depth).
    pub(super) fn len(&self) -> u32 {
        match self.reads {
            Reads::Record { depth, first, unwritten } => {
                depth.samples().saturating_sub(u32::from(first) + u32::from(unwritten))
            }
            Reads::Window(win) => match win.span() {
                0 => 0,
                n => self.preroll() + n - self.left_out(),
            },
        }
    }
}
