//! Decode job (every protocol; one path for RUN and hold): the
//! decoder fed from the shadow runs' decode reads (take::Purpose::Decode, fpgamap::shadow `DecodeSink`). Pure state
//! (host-tested below). Design text ../docs/30-take-plan 2b (the read, the pacing, the RUN limits).
//!
//! `want` gives the job key while the decode is on (RUN too: a `live` key); the fw passes `run_take`'s read to the
//! loop's next shadow run (fpgamap Shadow::start_decoding). A key change (other record generation, decode setting except
//! Format, shown window, sample rate, RUN / held) restarts the job.
//!
//! A run read is the shown window's samples (`Window::first` .. + `Window::span`, at the record's sample rate; live:
//! at most take::LIVE_DECODE_MAX with the pre-roll) popped in take::TIMING_CHUNK_POPS steps, after a pre-roll
//! (`Key::preroll`, the samples before the window): a frame stream cut by the window's first
//! sample (back-to-back UART frames) keeps the framing the record's decode (the event list) has, where a decode
//! starting at the window's first sample read up to 3 mis-framed bytes (decode_uart test
//! `window_start_in_burst_misframes`); the pre-roll's entries are dropped (decode_list `EntryList::set_floor`). Held,
//! the read starts at the record's first sample. Live, the pre-roll is at most `LIVE_PREROLL`
//! samples, inside the LIVE_DECODE_MAX read (the worst read time stays); a live read that then starts inside the
//! record gives no UART byte before the line was idle for a frame (decode_uart `ByteSampler::wait_idle`: leading rows
//! dropped, never a mis-framed byte). ONE pass per read: it decodes with the
//! thresholds of the previous read's Range (same key; live: same key-without-gen) and collects this record's Range in the
//! same feed; the first read after a key change collects the Range only. Held: run 1 Range, run 2 decode, then no read
//! until the key changes (= the two-phase decode of the record). Live: at most one read start per LIVE_PERIOD_MS, none
//! on a run carrying the FFT take. Entry sample indices count from the window's first sample, so the bus row's span is
//! first = 0, `per_px_q8` = window samples per plot column x 256.
//!
//! Lanes: UART, CAN (CAN_H) and LIN read the `Input` channel only (`Lanes::One`). I2C and SPI read both channels as
//! pairs (`Lanes::Both`, take::DECODE_PAIRS: fpgamap shadow `pop_pairs`); lane A = CH1, lane B = CH2, and `want` asks
//! both channels on.
//!
//! RAM (the 992 B static budget): the job owns ONE `EntryList` (64 x 12 B entries, 772 B; live: two halves of
//! 32, decode_list) whichever protocol runs and ONE `Decoder` (an enum over the protocols' states); `size_of::<DecodeJob>() <= 900` (const assert). The
//! decoder enum's bound `DECODER_MAX` leaves the rest of the 900 B to the other fields (test `ram_size`).
//!
//! Decoder API (what a protocol decoder implements):
//! - one lane (UART, CAN, LIN): `new(o: DecodeOptions, sample_rate: u32, th: Threshold) -> Result<Self, CfgError>`,
//!   `feed_pops(&mut self, list: &mut EntryList, pops: &[u16])`;
//! - two lanes (I2C, SPI): `new(o, sample_rate, th: [Threshold; 2])` (th[0] = lane A = CH1), `feed_pairs(&mut self,
//!   list: &mut EntryList, pairs: &[[u16; 2]])` with pair k = (lane A sample k, lane B sample k) of the window.
//!
//! Samples arrive in window order, any number per call (the result must not depend on the cut); the decoder keeps its
//! own sample index (from 0 = the window's first sample) and pushes `decode_list::Entry`s into `list` (`push` false =
//! full: stop listing). `new` runs once per decode read, with the previous read's thresholds (of the whole window). The state
//! must fit `DECODER_MAX` and be `no_std`, no heap; no `core::fmt` (per-pass path, hot flash).
//!
//! Event list: a held key made `Key::listing` reads the WHOLE record (samples 0 .. depth, not the window;
//! the window is left out of the key, so a jump to a frame does not restart the job) and lists one page of
//! decode_list::MAX_ENTRIES entries (`set_page`, decode_list `clear_paged`) while counting all of them; a page change
//! re-decodes with the kept thresholds (one read, no Range read). `page()` is the table's input; the bus row shows
//! nothing while the list is on (its indices are record samples, not window samples). 0 B RAM: the page and the
//! counter sit in the job's padding (896 B before and after, test `ram_size`).
use crate::decode_menu::{self, DecodeItem, DecodeOptions, Protocol};
use crate::acquire::RecordView;
use crate::acq::Depth;
use crate::decode_can::Can;
use crate::decode_dmx::Dmx;
use crate::decode_modbus::Modbus;
use crate::decode_nec::Nec;
use crate::decode_onewire::OneWire;
use crate::decode_i2c::I2c;
use crate::decode_lin::Lin;
use crate::decode_list::{Entry, EntryList, MAX_ENTRIES};
use crate::decode_spi::Spi;
use crate::decode_uart::{CfgError, Range, Threshold, Uart};
use crate::start::{self, Setup};
use crate::take::DecodeTake;
use crate::window::{Mode, Window, COLS};

/// What a decode result belongs to; a different key restarts the job.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    /// Record generation (acquire::RecordView::gen).
    pub gen: u32,
    /// Decode options without the Format field (Format changes only the text drawn).
    pub options: DecodeOptions,
    /// The display window of the held record (start::display_window).
    pub win: Window,
    /// Record sample rate, samples/s.
    pub sample_rate: u32,
    /// The record runs (RUN): each decode read is a run's, at most take::LIVE_DECODE_MAX samples, and
    /// the thresholds carry over to the next record of the same key-without-gen (`same_but_gen`).
    pub live: bool,
    /// The event list's whole-record decode of a record this deep (`listing`); None = the window's decode (bus row).
    pub list: Option<Depth>,
}

impl Key {
    pub fn new(gen: u32, options: DecodeOptions, win: Window, sample_rate: u32) -> Key {
        Key { gen, options: DecodeItem::Format.put(options, 0), win, sample_rate, live: false, list: None }
    }

    /// The event list's key of this held key: the whole record of `depth` samples, the window left out (a
    /// window move keeps the key). A live key stays as it is (the list is for a stopped record).
    #[inline(never)]
    pub fn listing(self, depth: Depth) -> Key {
        self.listing_part(depth, (0, depth.samples()))
    }

    /// The event list's key of the written samples `written` = [lo, hi) of a record of `depth` samples
    /// (start::Partial::samples: a cut deep record or a roll record holds stale data outside it, which would decode to
    /// garbage). The part rides in the unused window: `win_start` = lo, `win_len` = the unwritten samples after hi
    /// (saturating; a 64K record with nothing written lists nothing anyway).
    #[inline(never)]
    pub fn listing_part(self, depth: Depth, written: (u32, u32)) -> Key {
        if self.live {
            return self;
        }
        let n = depth.samples();
        let hi = written.1.min(n);
        let lo = written.0.min(hi);
        let tail = (n - hi).min(u16::MAX as u32) as u16;
        Key { win: Window { mode: Mode::Pass, win_start: lo as i32, win_len: tail }, list: Some(depth), ..self }
    }

    /// The key of a running record (`live`).
    pub fn with_live(self, live: bool) -> Key {
        Key { live, ..self }
    }

    /// The same key but for the record generation (a live decode's thresholds carry over).
    pub fn same_but_gen(&self, other: &Key) -> bool {
        Key { gen: 0, ..*self } == Key { gen: 0, ..*other }
    }

    /// The run's decode read of this key (take::Config::decode): the window's samples of its lane(s).
    pub fn take(&self) -> DecodeTake {
        let lane = match self.lanes() {
            Lanes::One(l) => l,
            Lanes::Both => crate::take::DECODE_PAIRS,
        };
        DecodeTake { first: self.first(), len: self.len(), lane, live: self.live }
    }

    /// The lanes read: both for I2C / SPI, else the decode input (0 = CH1 = FIFO_A, 1 = CH2 = FIFO_B).
    pub fn lanes(&self) -> Lanes {
        if decode_menu::protocol(self.options).two_lanes() {
            Lanes::Both
        } else {
            Lanes::One(decode_menu::input_ch2(self.options) as u8)
        }
    }

    /// Record sample of entry sample 0 (the window's first; >= 0 for every window, window tests; the event list: the
    /// written part's first).
    fn origin(&self) -> u32 {
        if self.list.is_some() {
            return self.win.win_start.max(0) as u32;
        }
        self.win.first().max(0) as u32
    }

    /// Samples read before the window: held, the record's samples before it (the read starts at record sample 0,
    /// take clips it to the valid part; at most 65535 = decode_list `EntryList::set_floor`'s bound, a 64K record's
    /// last sample); live, at most `LIVE_PREROLL` of them (counted in the LIVE_DECODE_MAX read); the event list: none.
    fn preroll(&self) -> u32 {
        if self.list.is_some() {
            0
        } else if self.live {
            self.origin().min(LIVE_PREROLL)
        } else {
            self.origin().min(u16::MAX as u32)
        }
    }

    /// The read starts inside the record (a live pre-roll cut by `LIVE_PREROLL`; `skip` = the take's clip to the
    /// valid part, whose first sample is the record's start): the decoder waits for an idle line (`Decoder::wait_idle`).
    fn starts_inside(&self, skip: u32) -> bool {
        self.list.is_none() && skip == 0 && self.first() > 0
    }

    /// First record sample read.
    fn first(&self) -> u32 {
        self.origin() - self.preroll()
    }

    /// Samples read per phase: the pre-roll and the window's span (an empty window reads nothing; the event list: the
    /// record's depth).
    fn len(&self) -> u32 {
        match self.list {
            Some(d) => d.samples().saturating_sub(self.first() + self.win.win_len as u32),
            None => match self.win.span() {
                0 => 0,
                n => self.preroll() + n,
            },
        }
    }
}

/// Window samples per plot column x 256 (the plot spans COLS columns of the window).
pub fn per_px_q8(win: &Window) -> u32 {
    let n = win.win_len as u64;
    // span in samples = num / den (exact: INTERP spans are fractional)
    let (num, den) = match win.mode {
        Mode::Pass => (n, 1),
        Mode::Zip(z) => (n / 2 * z as u64, 1),
        Mode::Interp(i) => (n, i.max(1) as u64),
    };
    ((num << 8) / (den * COLS as u64)).clamp(1, u32::MAX as u64) as u32
}

/// Why the decode job has no key now: the first failing condition of `want`, in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Idle {
    /// Decode menu Off.
    Off,
    /// The shadow loop is held (app::loophold: DMM or GEN screen shown, `LoopHold::held` true): no scope screen, no decode.
    LoopHold,
    /// No acquisition setup yet.
    NoSetup,
    /// Acquisition PEAK in effect: the record holds (min, max) pairs, not samples.
    Peak,
    /// The decode input channel is off (not recorded); for I2C / SPI: either channel is off.
    InputOff,
    /// The job has a key but its decoder refused the config: the record has fewer than `MIN_SAMPLES_PER_BIT` samples per
    /// bit (`CfgError::TooFewSamplesPerBit`: the timebase is too slow for the bus rate). Not `want`'s: `DecodeJob::idle`.
    Rate,
}

impl Idle {
    /// The `why` word of `DECODE?` (`-` = no reason: the job has a key).
    pub fn tag(w: Result<Key, Idle>) -> &'static str {
        Self::word(w.err())
    }

    /// The word of a reason (None = `-`).
    pub fn word(w: Option<Idle>) -> &'static str {
        match w {
            None => "-",
            Some(Idle::Off) => "off",
            Some(Idle::LoopHold) => "hold",
            Some(Idle::NoSetup) => "nosetup",
            Some(Idle::Peak) => "peak",
            Some(Idle::InputOff) => "inputoff",
            Some(Idle::Rate) => "rate",
        }
    }
}

/// The decode job's key now (the one copy of the conditions, fw `decode_want` and `DECODE?`): Ok while the shown record
/// is held (STOP / a finished Single) on the scope screen and the decode is on with its input channel recorded as samples
/// (not PEAK: min / max pairs); Err = no work and the first reason (RUN, decode Off, ...). `loop_held` = the shadow
/// loop holds the record (app::loophold); `held` = the FPGA's record-held check of the shown setup, called last (it reads
/// the bus: no bus access past an earlier reason).
pub fn want(options: DecodeOptions, loop_held: bool, setup: Option<&Setup>, rec: &RecordView, held: impl FnOnce(&Setup) -> bool)
    -> Result<Key, Idle> {
    if !decode_menu::is_on(options) {
        return Err(Idle::Off);
    }
    if loop_held {
        return Err(Idle::LoopHold);
    }
    let setup = setup.ok_or(Idle::NoSetup)?;
    let a = setup.acq();
    if a.peak_active() {
        return Err(Idle::Peak);
    }
    let input_on = if decode_menu::protocol(options).two_lanes() {
        a.ch_on[0] && a.ch_on[1]
    } else {
        a.ch_on[decode_menu::input_ch2(options) as usize]
    };
    if !input_on {
        return Err(Idle::InputOff);
    }
    // RUN has a key too (live: the shadow runs' paced decode reads, no take of its own)
    let live = !held(setup);
    let rate = (a.rate_milli_sps() / 1000).min(u32::MAX as u64) as u32;
    Ok(Key::new(rec.gen, options, start::display_window(setup, rec), rate).with_live(live))
}

/// The lanes a take pops.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lanes {
    /// One lane: 0 = FIFO_A (CH1), 1 = FIFO_B (CH2); `DecodeJob::feed`.
    One(u8),
    /// Both: per sample the FIFO_A pop, then the FIFO_B pop; `DecodeJob::feed_pairs`.
    Both,
}

/// The decoder state of one decode, by protocol (one at a time; the list is the job's).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decoder {
    Uart(Uart),
    I2c(I2c),
    Spi(Spi),
    Can(Can),
    Lin(Lin),
    Dmx(Dmx),
    OneWire(OneWire),
    Nec(Nec),
    Modbus(Modbus),
}

/// Live pre-roll bound, samples before the window read in RUN: 2 TIMING_CHUNK_POPS steps,
/// counted in the LIVE_DECODE_MAX read (worst read time unchanged: a window over 7168 samples decodes 1024 fewer of
/// them; a shorter one reads up to 1024 more, ~1.2-2.6 ms per live read at 1.14-2.54 us per sample, <= 10 reads/s).
/// It reaches 34 frames before the window at 3 samples per bit (the decodable minimum), 1 frame at 9600 Bd and 1 MS/s;
/// a pre-roll that does not reach an idle gap drops the leading rows (`Key::starts_inside`).
pub const LIVE_PREROLL: u32 = 1024;

/// Least time between the starts of two live decode reads (<= 10 decodes/s in RUN: a decode costs like
/// Timing per sample, 8192 samples x 1-2.4 us; ../docs/30-take-plan).
pub const LIVE_PERIOD_MS: u32 = 100;

/// RAM bound of `Decoder` (now 32 B: the UART's state, the tag in a niche): a decoder state may take up to
/// 64 B (8-aligned); the job is 864 B with 32 B, 896 B with 64 B, <= 900 (test `ram_size`).
pub const DECODER_MAX: usize = 64;
const _: () = assert!(core::mem::size_of::<Decoder>() <= DECODER_MAX);

impl Decoder {
    /// The decoder of options `o` (its protocol) at `sample_rate`, thresholds `th` = [lane A or the input lane, lane B].
    fn new(o: DecodeOptions, sample_rate: u32, th: [Threshold; 2]) -> Result<Decoder, CfgError> {
        Ok(match decode_menu::protocol(o) {
            Protocol::Uart => Decoder::Uart(Uart::new(decode_menu::config(o, sample_rate), th[0])?),
            Protocol::I2c => Decoder::I2c(I2c::new(o, sample_rate, th)?),
            Protocol::Spi => Decoder::Spi(Spi::new(o, sample_rate, th)?),
            Protocol::Can => Decoder::Can(Can::new(o, sample_rate, th[0])?),
            Protocol::Lin => Decoder::Lin(Lin::new(o, sample_rate, th[0])?),
            Protocol::Dmx | Protocol::OneWire | Protocol::Nec | Protocol::Modbus => Decoder::new_s7(o, sample_rate, th[0])?,
        })
    }

    /// The decoder of the four protocols (DMX512, 1-Wire, NEC, Modbus): cold (memory.x), called from
    /// `new` only while one of them is selected; `th` = the input lane's threshold.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn new_s7(o: DecodeOptions, sample_rate: u32, th: Threshold) -> Result<Decoder, CfgError> {
        Ok(match decode_menu::protocol(o) {
            Protocol::OneWire => Decoder::OneWire(OneWire::new(sample_rate, th)?),
            Protocol::Nec => Decoder::Nec(Nec::new(sample_rate, th)?),
            Protocol::Modbus => {
                let c = decode_menu::config(o, sample_rate);
                Decoder::Modbus(Modbus::new(c.baud, c.parity, sample_rate, th)?)
            }
            _ => Decoder::Dmx(Dmx::new(sample_rate, th)?),
        })
    }

    /// One-lane samples (a two-lane decoder ignores them: the job never mixes, `Key::lanes`).
    fn feed(&mut self, list: &mut EntryList, pops: &[u16]) {
        match self {
            Decoder::Uart(d) => d.feed_pops(list, pops),
            Decoder::Can(d) => d.feed_pops(list, pops),
            Decoder::Lin(d) => d.feed_pops(list, pops),
            Decoder::Dmx(d) => d.feed_pops(list, pops),
            Decoder::OneWire(d) => d.feed_pops(list, pops),
            Decoder::Nec(d) => d.feed_pops(list, pops),
            Decoder::Modbus(d) => d.feed_pops(list, pops),
            Decoder::I2c(_) | Decoder::Spi(_) => {}
        }
    }

    /// The read starts inside the record: a UART lists no byte before the line was idle for a frame
    /// (decode_uart `ByteSampler::wait_idle`); the other protocols keep their own frame start rules (Modbus: a
    /// silence first).
    fn wait_idle(&mut self) {
        if let Decoder::Uart(d) = self {
            d.wait_idle();
        }
    }

    /// Two-lane sample pairs (a one-lane decoder ignores them).
    fn feed_pairs(&mut self, list: &mut EntryList, pairs: &[[u16; 2]]) {
        match self {
            Decoder::I2c(d) => d.feed_pairs(list, pairs),
            Decoder::Spi(d) => d.feed_pairs(list, pairs),
            Decoder::Uart(_) | Decoder::Can(_) | Decoder::Lin(_) | Decoder::Dmx(_) | Decoder::OneWire(_) | Decoder::Nec(_) | Decoder::Modbus(_) => {}
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// No key (RUN / decode Off): no work.
    Idle,
    /// Reading the window into the Range (threshold).
    Range,
    /// Reading the window into the decoder.
    Decode,
    /// Finished: `entries` is the list (empty for a flat line or a sample rate too low for the baud).
    Done,
}

impl Phase {
    /// The `state` word of `DECODE?`.
    pub fn tag(self) -> &'static str {
        match self {
            Phase::Idle => "idle",
            Phase::Range => "range",
            Phase::Decode => "decode",
            Phase::Done => "done",
        }
    }
}

/// Progress and fault counters of the job (`DECODE?`); the counters run from power-up (wrapping).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Stats {
    /// Samples of the window fed in the current phase.
    pub fed: u32,
    /// Samples of the window (0 = no key).
    pub span: u32,
    /// Decode reads fed whole (run reads).
    pub takes: u32,
}

/// One event list page of a done whole-record decode (`DecodeJob::page`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Page<'a> {
    /// Entry number of `entries[0]` (page x MAX_ENTRIES).
    pub first: u16,
    /// The page's entries (record sample indices; empty past the last page).
    pub entries: &'a [Entry],
    /// Entries of the whole record (saturating at 65535).
    pub total: u16,
    /// Record sample rate, samples/s (the time column).
    pub sample_rate: u32,
    /// Record sample of entry sample 0 (the first written sample of a cut / roll record, else 0): an entry's record
    /// sample = `offset + start`.
    pub offset: u32,
}

impl Page<'_> {
    /// Pages of the whole record (at least 1).
    #[inline(never)]
    pub fn pages(&self) -> u16 {
        self.total.div_ceil(crate::decode_list::MAX_ENTRIES as u16).max(1)
    }
}

pub struct DecodeJob {
    key: Option<Key>,
    phase: Phase,
    /// Samples of the window fed in this phase.
    at: u32,
    /// Range of the input lane ([0]), or of lane A, lane B (two lanes). between two run reads it holds
    /// the last read's Range, whose thresholds the next run read of the same key (live: key-without-gen) decodes with
    /// (no own threshold field: the 900 B bound).
    range: [Range; 2],
    dec: Decoder,
    /// The one result list, filled by `dec`.
    list: EntryList,
    /// The list is the decoder's (else no entries: no swing / config refused).
    valid: bool,
    /// Bumped whenever what `entries` returns may change (the screen's redraw tracking).
    stamp: u32,
    takes: u32,
    /// The last pass's reason there was no key (`want`'s Err; None = a key, or no pass yet): the bus row's idle text.
    idle: Option<Idle>,
    /// A run's decode read is being fed (`run_begin`.. `run_end`): the Range is collected in every phase.
    run_read: bool,
    /// The run read's decoder config was refused (CfgError): its end finishes with no list.
    refused: Option<CfgError>,
    /// The run read in progress is not the key's (a run started before a key change: RUN -> STOP, a
    /// window change): its samples are dropped until its end.
    foreign: bool,
    /// A live run read began at `begun_ms` (the live pacing: LIVE_PERIOD_MS between two read starts).
    /// The pacing state lives in this static, not in a main-held struct.
    paced: bool,
    begun_ms: u32,
    ///  (`DECODE?` live / age): live decodes finished with a list (wrapping), the time of the last one.
    live_done: u32,
    /// Meaningful once `live_done` != 0 (a plain u32, not an Option: the 4 B paid for the event list page;
    /// `live_done` wraps to 0 only after 2^32 live decodes = 13 years at 10 per second).
    live_done_ms: u32,
}

// RAM bound (fw static): the decoder + a few words.
const _: () = assert!(core::mem::size_of::<DecodeJob>() <= 900);

impl Default for DecodeJob {
    fn default() -> Self {
        Self::new()
    }
}

impl DecodeJob {
    pub const fn new() -> Self {
        DecodeJob {
            key: None,
            phase: Phase::Idle,
            at: 0,
            range: [Range::new(); 2],
            dec: Decoder::Uart(Uart::empty()),
            list: EntryList::new(),
            valid: false,
            stamp: 0,
            takes: 0,
            idle: None,
            run_read: false,
            refused: None,
            foreign: false,
            paced: false,
            begun_ms: 0,
            live_done: 0,
            live_done_ms: 0,
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn stats(&self) -> Stats {
        Stats { fed: self.at, span: self.key.map_or(0, |k| k.len()), takes: self.takes }
    }

    pub fn stamp(&self) -> u32 {
        self.stamp
    }

    /// Record `want`'s verdict of this pass (the fw loop pass calls it each pass; the screen reads it
    /// with `idle`, so it adds no bus read).
    pub fn note_idle(&mut self, why: Option<Idle>) {
        self.idle = why;
    }

    /// Live decodes finished with a list since power-up (wrapping) and ms since the last one at `ms`
    /// (None = none yet).
    pub fn live_stats(&self, ms: u32) -> (u32, Option<u32>) {
        (self.live_done, (self.live_done != 0).then(|| ms.wrapping_sub(self.live_done_ms)))
    }

    /// The reason there is no list now: the last pass's reason for having no key, or `Idle::Rate` while the key's
    /// finished read was refused for too few samples per bit (None = a key and a list, or a flat record).
    #[inline(never)]
    pub fn idle(&self) -> Option<Idle> {
        self.idle.or_else(|| (self.refused == Some(CfgError::TooFewSamplesPerBit)).then_some(Idle::Rate))
    }

    /// `DECODE?`'s `why` word: `want`'s reason, else `Idle::Rate`'s while the job's read is refused for the rate.
    pub fn why(&self, want: Option<Idle>) -> &'static str {
        Idle::word(want.or_else(|| self.idle()))
    }

    /// One-lane samples of the run read, in order (any number of calls per read).
    #[inline(never)] // this crate's code for the per-sample loops, not the size-first caller's (fpgamap shadow `poll`, in fw)
    pub fn feed(&mut self, pops: &[u16]) {
        if self.foreign || matches!(self.phase, Phase::Idle | Phase::Done) {
            return;
        }
        // A run read collects this record's Range while it decodes with the last one's
        self.range[0].add_pops(pops);
        if self.phase == Phase::Decode {
            self.dec.feed(&mut self.list, pops);
        }
        self.at += pops.len() as u32;
    }

    /// Sample pairs [lane A, lane B] of a two-lane run read, in order (any number of calls per read).
    #[inline(never)] // as `feed`
    pub fn feed_pairs(&mut self, pairs: &[[u16; 2]]) {
        if self.foreign || matches!(self.phase, Phase::Idle | Phase::Done) {
            return;
        }
        for &[a, b] in pairs {
            self.range[0].add_pop(a);
            self.range[1].add_pop(b);
        }
        if self.phase == Phase::Decode {
            self.dec.feed_pairs(&mut self.list, pairs);
        }
        self.at += pairs.len() as u32;
    }

    /// The thresholds of the Range phase: [input lane / lane A, lane B]; None = a flat lane (nothing to decode).
    fn thresholds(&self, two: bool) -> Option<[Threshold; 2]> {
        let a = self.range[0].threshold()?;
        Some([a, if two { self.range[1].threshold()? } else { a }])
    }

    /// The run's decode read for the key now (`want`; None = no key) at `ms`: None = this run reads
    /// nothing (no key, an empty window, a held key already Done, or live within LIVE_PERIOD_MS of the last live read's
    /// start). A key change restarts the job (its first read = Range only); a live key whose only change is the
    /// record generation keeps the last run read's thresholds. The fw drops the read from a run carrying the FFT take
    /// (fpgamap Shadow::start_decoding).
    pub fn run_take(&mut self, want: Option<Key>, ms: u32) -> Option<DecodeTake> {
        if want != self.key {
            let carry = matches!((want, self.key), (Some(w), Some(k)) if w.live && w.same_but_gen(&k));
            if !carry {
                self.range = [Range::new(); 2];
                // The shown live half belongs to the old key; an event list key keeps the page asked (`set_page`)
                let page = want.and_then(|w| w.list).map(|_| self.list.page().unwrap_or(0));
                self.list.clear_paged(page);
                // p99: the redraw stamp moves only when `entries()` may change; a carried live key (only the
                // record generation changed: every RUN run start) shows the same half over the same window, and a
                // stamp per run start redrew the bus row's 3 bands (~2.3 ms each, LOOP? "bands 3") on every run
                self.stamp = self.stamp.wrapping_add(1);
            }
            self.key = want;
            // The next record at the same rate is refused as well: the reason stays until `run_begin` judges it anew
            self.refused = self.refused.filter(|_| carry);
            (self.phase, self.at, self.valid, self.run_read) =
                (if want.is_some() { Phase::Range } else { Phase::Idle }, 0, false, false);
        }
        let k = self.key?;
        if k.len() == 0 {
            if self.phase != Phase::Done {
                self.finish(false);
            }
            return None;
        }
        if !k.live && self.phase == Phase::Done {
            return None;
        }
        if k.live && self.paced && ms.wrapping_sub(self.begun_ms) < LIVE_PERIOD_MS {
            return None;
        }
        Some(k.take())
    }

    /// A run's decode read of the key begins (its first Pop step): with the last run read's thresholds
    /// it decodes (Phase::Decode) and collects this record's Range in the same feed, else it collects the Range only
    /// (Phase::Range: the first read after a key change, or a flat last record).
    /// `take` = the read's take::Config::decode: a read that is not the key's (`Key::take`) is dropped; `skip` = the
    /// read's samples skipped at its start (take::Plan::decode_skip: the valid part starts later), as `run_end`'s.
    pub fn run_begin(&mut self, ms: u32, take: DecodeTake, skip: u32) {
        let Some(k) = self.key else { return };
        self.foreign = k.take() != take;
        if self.foreign {
            return;
        }
        (self.paced, self.begun_ms) = (k.live, ms);
        let th = if self.run_read { None } else { self.thresholds(k.lanes() == Lanes::Both) };
        (self.range, self.at, self.run_read, self.refused) = ([Range::new(); 2], 0, true, None);
        match th.map(|th| Decoder::new(k.options, k.sample_rate, th)) {
            Some(Ok(d)) => {
                (self.dec, self.phase) = (d, Phase::Decode);
                if k.starts_inside(skip) {
                    self.dec.wait_idle();
                }
                // Live fills the half not shown (LIVE_ENTRIES), held the whole list
                if k.live {
                    self.list.begin_half();
                } else {
                    let page = self.list.page();
                    self.list.clear_paged(page);
                }
                // the decoder's samples before the window (the pre-roll the take did not skip) list nothing
                self.list.set_floor(k.preroll().saturating_sub(skip));
            }
            Some(Err(e)) => (self.phase, self.refused) = (Phase::Range, Some(e)),
            None => self.phase = Phase::Range,
        }
    }

    /// The run's decode read ended (all its samples fed): its Range stays for the next read's
    /// thresholds; a decoding read finishes the list (entry indices shifted by `skip`, take::Plan::decode_skip, to
    /// window samples), a refused config or a flat record finishes with no list, a Range-only read leaves the job in
    /// Phase::Range for the next run read.
    /// `ms` = the pass's time (the live finish time).
    pub fn run_end(&mut self, ms: u32, skip: u32) {
        self.foreign = false;
        let Some(k) = self.key else { return };
        if !self.run_read {
            return;
        }
        self.run_read = false;
        self.takes = self.takes.wrapping_add(1);
        let th = self.thresholds(k.lanes() == Lanes::Both);
        if self.phase == Phase::Decode {
            // a skip past the pre-roll (the valid part starts inside the window) = window samples before the read
            self.list.shift(skip.saturating_sub(k.preroll()));
            self.finish(true);
            if k.live {
                (self.live_done, self.live_done_ms) = (self.live_done.wrapping_add(1), ms);
            }
        } else if self.refused.is_some() || th.is_none() {
            self.finish(false);
        }
    }

    fn finish(&mut self, valid: bool) {
        // A finished live decode shows its half (a flat / refused live record shows an empty one);
        // p99: live moves the redraw stamp only when the shown half's entries changed, held at every finish
        let changed = if self.key.is_some_and(|k| k.live) {
            if !valid {
                self.list.begin_half();
            }
            self.list.publish_half()
        } else {
            true
        };
        (self.phase, self.valid) = (Phase::Done, valid);
        if changed {
            self.stamp = self.stamp.wrapping_add(1);
        }
    }

    /// Event list: show page `page` (entries page x MAX_ENTRIES ..). A different page of a done list key re-decodes
    /// the record with the kept thresholds (the next run read); false = not now (no list key, or a read in progress:
    /// ask again next pass). The fw asks each pass with the table's page.
    #[inline(never)]
    pub fn set_page(&mut self, page: u8) -> bool {
        if !self.key.is_some_and(|k| k.list.is_some()) || self.run_read {
            return false;
        }
        if self.list.page() != Some(page) {
            self.list.clear_paged(Some(page));
            if self.phase == Phase::Done && self.valid {
                // the Range of the last read stays: the next read decodes at once
                (self.phase, self.at, self.valid) = (Phase::Range, 0, false);
                self.stamp = self.stamp.wrapping_add(1);
            }
        }
        true
    }

    /// The event list's page when its decode is done: None while decoding, without a list key, or with no list (a flat
    /// record or a refused config).
    #[inline(never)]
    pub fn page(&self) -> Option<Page<'_>> {
        let k = self.key.filter(|k| k.list.is_some())?;
        if self.phase != Phase::Done || !self.valid {
            return None;
        }
        Some(Page { first: self.list.first_number(), entries: self.list.entries(), total: self.list.seen(), sample_rate: k.sample_rate,
                   offset: k.origin() })
    }

    /// The held list for a remote reader (`:DECode:DATA?` / `:DECode:COUNt?`): `page` = the page asked (None = any, for
    /// the count). An event list key gives the job's done page when it is that page; a window key (the bus row's
    /// decode, <= MAX_ENTRIES entries) gives them as page 0 and no entries as any later page. None = not done, a live
    /// (RUN) key, no key, or another list page (the fw then moves the table's page: `set_page` follows the next pass).
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // cold: one SCPI query, never per pass
    pub fn remote_page(&self, page: Option<u8>) -> Option<Page<'_>> {
        let k = self.key.filter(|k| !k.live)?;
        let first = page.unwrap_or(0) as u16 * MAX_ENTRIES as u16;
        if k.list.is_some() {
            return self.page().filter(|p| page.is_none() || p.first == first);
        }
        if self.phase != Phase::Done || !self.valid {
            return None;
        }
        let entries = if first == 0 { self.list.entries() } else { &[] };
        Some(Page { first, entries, total: self.list.entries().len() as u16, sample_rate: k.sample_rate, offset: k.origin() })
    }

    /// The decoded list of the shown window (empty until done) and its span's samples per column x 256.
    /// Live (RUN), the last finished live decode's half in every phase (empty until the first). Empty for an event
    /// list key (record sample indices: `page`).
    pub fn entries(&self) -> (&[Entry], u32) {
        match self.key {
            Some(k) if k.list.is_some() => (&[], 256),
            Some(k) if k.live => (self.list.shown(), per_px_q8(&k.win)),
            Some(k) if self.phase == Phase::Done && self.valid => (self.list.entries(), per_px_q8(&k.win)),
            _ => (&[], 256),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acq::Depth;
    use crate::decode_menu::DEFAULT;

    const RATE: u32 = 1_000_000;

    /// UART 'A' 'B' at 9600 8N1 (DEFAULT options: CH1, 9600, 8N1), pops of codes +-50, idle high, `n` samples.
    fn line(n: usize) -> Vec<u16> {
        let mut bits = vec![true; 20];
        for b in [b'A', b'B'] {
            bits.push(false);
            bits.extend((0..8).map(|i| b >> i & 1 == 1));
            bits.push(true);
            bits.extend([true; 5]);
        }
        (0..n)
            .map(|i| {
                let k = i * 9600 / RATE as usize;
                (if *bits.get(k).unwrap_or(&true) { 50i8 } else { -50 }) as i16 as u16
            })
            .collect()
    }

    fn on() -> DecodeOptions {
        DecodeItem::OnOff.put(DEFAULT, 1)
    }

    fn key(gen: u32, o: DecodeOptions) -> Key {
        Key::new(gen, o, Window { mode: Mode::Pass, win_start: 100, win_len: 6000 }, RATE)
    }

    /// Held runs until no read is asked: each run's read fed in 64-sample pieces; the runs taken.
    fn run(j: &mut DecodeJob, want: Option<Key>, rec: &[u16]) -> usize {
        let mut runs = 0;
        while let Some(t) = j.run_take(want, 0) {
            assert!(t.len > 0 && !t.live);
            j.run_begin(0, t, 0);
            for p in rec[t.first as usize..(t.first + t.len) as usize].chunks(64) {
                j.feed(p);
            }
            j.run_end(0, 0);
            runs += 1;
            assert!(runs < 100);
        }
        runs
    }

    #[test]
    fn held_decodes_to_completion_across_passes() {
        let rec = line(8000);
        let mut j = DecodeJob::new();
        let k = key(1, on());
        let runs = run(&mut j, Some(k), &rec);
        // run 1 = Range, run 2 = decode (one read per run, the whole window)
        assert_eq!(runs, 2);
        assert_eq!(j.phase(), Phase::Done);
        let (e, per) = j.entries();
        assert_eq!(e.iter().map(|e| e.byte()).collect::<Vec<_>>(), [b'A', b'B']);
        // window-relative indices: the A start bit at 20 bits ~ sample 2083, minus win_start 100
        assert!((1_950..2_010).contains(&e[0].start), "{:?}", e[0]);
        assert_eq!(per, 6000 * 256 / 300);
        // done: no more reads for the same key
        assert_eq!(j.run_take(Some(k), 0), None);
    }

    #[test]
    fn run_is_idle() {
        let mut j = DecodeJob::new();
        assert_eq!(j.run_take(None, 0), None);
        assert_eq!(j.phase(), Phase::Idle);
        assert!(j.entries().0.is_empty());
        // a held decode, then decode Off: nothing asked, the list gone
        run(&mut j, Some(key(1, on())), &line(8000));
        assert_eq!(j.entries().0.len(), 2);
        assert_eq!(j.run_take(None, 0), None);
        assert_eq!(j.phase(), Phase::Idle);
        assert!(j.entries().0.is_empty());
    }

    /// The generator's UART stimulus (decode_patterns PATTERNS[0], GEN BITS0: 16 idle bits, 55 A7 3C E1 back to back,
    /// idle to 96 bits, at 9600 baud) as pops of codes +-50 at `rate`, `n` samples; and its frames (the first low
    /// sample of each start bit, the byte).
    fn gen_bits0(rate: u32, n: usize) -> (Vec<u16>, Vec<(u32, u8)>) {
        let p = &crate::decode_patterns::PATTERNS[0];
        let rec = (0..n)
            .map(|i| (if p.level(i * 9600 / rate as usize % p.nbits as usize) { 50i8 } else { -50 }) as i16 as u16)
            .collect();
        let mut frames = Vec::new();
        for m in 0usize.. {
            for (k, &b) in p.data.iter().enumerate() {
                let bit = m * p.nbits as usize + p.start_bit as usize + 10 * k;
                let s = (bit * rate as usize).div_ceil(9600);
                if s >= n {
                    return (rec, frames);
                }
                frames.push((s as u32, b));
            }
        }
        unreachable!()
    }

    /// Held runs of `want` whose reads skip their first `skip` samples (take::Plan::decode_skip: the valid part
    /// starts later), each fed in 64-sample pieces; the runs taken.
    fn run_skip(j: &mut DecodeJob, want: Key, rec: &[u16], skip: u32) -> usize {
        let mut runs = 0;
        while let Some(t) = j.run_take(Some(want), 0) {
            j.run_begin(0, t, skip);
            for p in rec[(t.first + skip) as usize..(t.first + t.len) as usize].chunks(64) {
                j.feed(p);
            }
            j.run_end(0, skip);
            runs += 1;
            assert!(runs < 100);
        }
        runs
    }

    /// (Unit run: the window listed 55 1A 0A 55 A7 .. where the record has 55 A7 3C E1 ..): a held
    /// window whose first sample cuts GEN BITS0's back-to-back frames at any bit (0..9, two sample phases) of any of
    /// its 4 frames lists exactly the frames starting in the window, at their window samples: the read's pre-roll
    /// keeps the record's framing (decoding from the window's first sample mis-frames up to 3 bytes, decode_uart
    /// `window_start_in_burst_misframes`). A valid part starting before the window (skip <= pre-roll) lists the same;
    /// one starting inside it (skip past the pre-roll, on idle line) lists the frames from there.
    #[test]
    fn held_window_cut_inside_a_frame_keeps_the_record_framing() {
        const R: u32 = 50_000; // 50 ms/div 32K: 5.2 samples per bit
        let (rec, frames) = gen_bits0(R, 32_768);
        let at = |bit: usize| (bit * R as usize / 9600) as u32;
        let we = at(96 * 8 + 70); // the window ends on idle line
        let mut cases = 0;
        for k in 0..4 {
            for b in 0..10 {
                for phase in [1, 4] {
                    let ws = at(96 * 3 + 16 + 10 * k + b) + phase;
                    let win = Window { mode: Mode::Pass, win_start: ws as i32, win_len: (we - ws) as u16 };
                    let lo_in = at(96 * 5 + 70); // inside the window, idle line
                    for skip in [0, ws / 2, lo_in] {
                        let from = ws.max(skip);
                        let want: Vec<(u32, u8)> =
                            frames.iter().filter(|f| (from..we).contains(&f.0)).map(|&(s, b)| (s - ws, b)).collect();
                        let mut j = DecodeJob::new();
                        assert_eq!(run_skip(&mut j, Key::new(1, on(), win, R), &rec, skip), 2);
                        let got = j.entries().0;
                        let tag = format!("frame {k} bit {b} +{phase} skip {skip}");
                        assert_eq!(got.iter().map(|e| e.byte()).collect::<Vec<_>>(), want.iter().map(|f| f.1).collect::<Vec<_>>(), "{tag}");
                        for (e, f) in got.iter().zip(&want) {
                            assert!(e.fault == crate::decode_list::Fault::None && e.start.abs_diff(f.0) <= 1, "{tag}: {e:?} vs {f:?}");
                        }
                        cases += 1;
                    }
                }
            }
        }
        assert_eq!(cases, 240);
    }

    /// A live (RUN) window whose first sample cuts GEN BITS0's back-to-back frames at any bit
    /// (0..9, two sample phases) of any of its 4 frames lists no mis-framed byte. 50 kS/s: the LIVE_PREROLL read
    /// (197 bits) reaches the idle before the burst, every frame starting in the read window is listed (the live half's
    /// first LIVE_ENTRIES). 1 MS/s: the pre-roll (9.8 bits) reaches no idle frame; the entries are true frames only
    /// (the leading rows are dropped until an idle frame: `Key::starts_inside`); a cut at frame 0 bit 0 has 9.8 idle
    /// bits in its pre-roll and lists the burst's frames from the window's first sample.
    #[test]
    fn live_window_cut_inside_a_frame_lists_no_misframed_byte() {
        use crate::decode_list::LIVE_ENTRIES;
        use crate::take::LIVE_DECODE_MAX;
        let (mut cases, mut dropped) = (0, 0);
        for r in [50_000u32, 1_000_000] {
            let (rec, frames) = gen_bits0(r, 65_536);
            let at = |bit: usize| (bit * r as usize / 9600) as u32;
            for k in 0..4 {
                for b in 0..10 {
                    for phase in [1, 4] {
                        let ws = at(96 * 3 + 16 + 10 * k + b) + phase;
                        let win = Window { mode: Mode::Pass, win_start: ws as i32, win_len: 6000 };
                        let key = Key::new(1, on(), win, r).with_live(true);
                        let mut j = DecodeJob::new();
                        for ms in [0, LIVE_PERIOD_MS] {
                            let t = j.run_take(Some(key), ms).expect("live read");
                            assert_eq!((t.first, t.len), (ws - LIVE_PREROLL, LIVE_PREROLL + 6000));
                            j.run_begin(ms, t, 0);
                            // take::Plan::decode_part's live cap
                            for p in rec[t.first as usize..(t.first + t.len.min(LIVE_DECODE_MAX)) as usize].chunks(512) {
                                j.feed(p);
                            }
                            j.run_end(ms, 0);
                        }
                        let we = ws + 6000;
                        let truth: Vec<(u32, u8)> =
                            frames.iter().filter(|f| (ws..we).contains(&f.0)).map(|&(s, b)| (s - ws, b)).collect();
                        let got = j.entries().0;
                        let tag = format!("rate {r} frame {k} bit {b} +{phase}");
                        for e in got {
                            assert!(e.fault == crate::decode_list::Fault::None && truth.iter().any(|f| f.1 == e.byte() && e.start.abs_diff(f.0) <= 1),
                                    "{tag}: mis-framed {e:?}");
                        }
                        if r == 50_000 {
                            assert_eq!(got.len(), truth.len().min(LIVE_ENTRIES), "{tag}");
                        } else if k == 0 && b == 0 {
                            assert_eq!(got.iter().map(|e| e.byte()).collect::<Vec<_>>(), truth.iter().map(|f| f.1).collect::<Vec<_>>(), "{tag}");
                        }
                        dropped += truth.len().min(LIVE_ENTRIES) - got.len();
                        cases += 1;
                    }
                }
            }
        }
        println!("live cuts: {cases}, true frames dropped (no idle in the pre-roll): {dropped}");
        assert_eq!(cases, 160);
    }

    #[test]
    fn setting_change_restarts() {
        let rec = line(8000);
        let mut j = DecodeJob::new();
        run(&mut j, Some(key(1, on())), &rec);
        let s0 = j.stamp();
        // Format only: same key, no work
        let fmt = DecodeItem::Format.put(on(), 1);
        assert_eq!(j.run_take(Some(key(1, fmt)), 0), None);
        assert_eq!(j.stamp(), s0);
        // baud 19200: restart from the record's first sample (the held pre-roll: window 100.. 6100), wrong baud -> other bytes
        let fast = DecodeItem::Baud.put(on(), 4);
        let t = j.run_take(Some(key(1, fast)), 0).unwrap();
        assert_eq!((t.first, t.len, j.phase()), (0, 6100, Phase::Range));
        assert!(j.entries().0.is_empty() && j.stamp() != s0);
        run(&mut j, Some(key(1, fast)), &rec);
        assert_eq!(j.phase(), Phase::Done);
        assert_ne!(j.entries().0.iter().map(|e| e.byte()).collect::<Vec<_>>(), [b'A', b'B']);
        // a new record generation restarts too
        assert!(j.run_take(Some(key(2, fast)), 0).is_some());
    }

    #[test]
    fn flat_line_and_aborted_read() {
        let mut j = DecodeJob::new();
        let flat = vec![10u16; 8000];
        run(&mut j, Some(key(1, on())), &flat);
        assert_eq!(j.phase(), Phase::Done);
        assert!(j.entries().0.is_empty());
        // a read cut short (the run aborted: begin, no end) is read again by the next run, from its start
        let (mut j, rec) = (DecodeJob::new(), line(8000));
        let k = key(1, on());
        let t = j.run_take(Some(k), 0).unwrap();
        j.run_begin(0, t, 0);
        j.feed(&rec[100..600]);
        assert_eq!(j.run_take(Some(k), 0), Some(t));
        assert_eq!(j.stats().takes, 0);
        assert_eq!(run(&mut j, Some(k), &rec), 2);
        assert_eq!((j.stats().takes, j.entries().0.len()), (2, 2));
    }

    /// The unit state of decode on, CH1 + CH2 on, 8K, 1 ms/div, held; `peak` = the acquisition mode.
    fn stalled_setup(peak: bool) -> Setup {
        let mut s = Setup { tb: 16, depth: Depth::K8, mode: if peak { crate::start::AcqMode::Peak } else { crate::start::AcqMode::Sample }, ..Setup::default() };
        s.ch[0].on = true;
        s.ch[1].on = true;
        s
    }

    #[test]
    fn peak_mode_never_decodes_sample_mode_does() {
        let (stopped, on) = (RecordView::STOPPED, on());
        let held = |_: &Setup| true;
        let pk = stalled_setup(true);
        assert!(pk.acq().peak_active(), "the unit state is PEAK in effect");
        assert_eq!(want(on, false, Some(&pk), &stopped, held), Err(Idle::Peak));
        let mut j = DecodeJob::new();
        for _ in 0..1000 {
            assert_eq!(j.run_take(want(on, false, Some(&pk), &stopped, held).ok(), 0), None);
        }
        assert_eq!((j.phase(), j.stats().takes), (Phase::Idle, 0));
        // the same setup in Sample: a key, decoded to the end
        let sm = stalled_setup(false);
        let k = want(on, false, Some(&sm), &stopped, held).expect("Sample: a key");
        let mut j = DecodeJob::new();
        run(&mut j, Some(k), &line(40_000));
        assert_eq!(j.phase(), Phase::Done);
        assert_eq!(j.stats().takes, 2);
    }

    #[test]
    fn want_reasons_in_order_and_held_read_last() {
        let (stopped, sm) = (RecordView::STOPPED, stalled_setup(false));
        let mut bus = 0;
        let mut held = |h: bool| { bus += 1; h };
        assert_eq!(want(DEFAULT, false, Some(&sm), &stopped, |_| held(true)), Err(Idle::Off));
        assert_eq!(want(on(), true, Some(&sm), &stopped, |_| held(true)), Err(Idle::LoopHold));
        assert_eq!(want(on(), false, None, &stopped, |_| held(true)), Err(Idle::NoSetup));
        let mut one = sm;
        one.ch[0].on = false;
        assert_eq!(want(on(), false, Some(&one), &stopped, |_| held(true)), Err(Idle::InputOff));
        // RUN (not held) has a live key
        assert_eq!(want(on(), false, Some(&sm), &stopped, |_| held(false)).map(|k| k.live), Ok(true));
        assert_eq!(bus, 1, "the held check runs only when every earlier condition holds");
        assert_eq!(["-", "-", "off", "hold", "nosetup", "peak", "inputoff"],
                   [Idle::tag(want(on(), false, Some(&sm), &stopped, |_| true)), Idle::tag(want(on(), false, Some(&sm), &stopped, |_| false)),
                    Idle::tag(Err(Idle::Off)), Idle::tag(Err(Idle::LoopHold)),
                    Idle::tag(Err(Idle::NoSetup)), Idle::tag(Err(Idle::Peak)), Idle::tag(Err(Idle::InputOff))]);
    }

    /// RAM: one list + one decoder enum; the sizes (host = target layout: no pointers).
    #[test]
    fn ram_size() {
        let (job, dec, list) = (core::mem::size_of::<DecodeJob>(), core::mem::size_of::<Decoder>(), core::mem::size_of::<EntryList>());
        println!("DecodeJob {job} B, Decoder {dec} B, EntryList {list} B, Uart {} B", core::mem::size_of::<Uart>());
        // the event list's page + counter went into the padding: 896 B before and after
        assert!(job == 896 && dec <= DECODER_MAX && list == 776);
    }

    #[test]
    fn span_per_column() {
        let w = |mode, win_len| Window { mode, win_start: 0, win_len };
        assert_eq!(per_px_q8(&w(Mode::Pass, 300)), 256);
        assert_eq!(per_px_q8(&w(Mode::Zip(4), 600)), 4 * 256);
        assert_eq!(per_px_q8(&w(Mode::Interp(4), 1200)), 256);
    }

    /// Record pairs [lane A, lane B] at code +-50 from line levels.
    fn lvl(b: bool) -> u16 {
        (if b { 50i8 } else { -50 }) as i16 as u16
    }

    /// The five decode cases: each decode_patterns pattern (one lane on CH1, 16 samples per bit, twice)
    /// plus an I2C and an SPI record (two lanes), with their options and sample rate.
    fn cases() -> Vec<(&'static str, DecodeOptions, u32, Vec<[u16; 2]>)> {
        use crate::decode_patterns::{self as pat, PATTERNS};
        let mut v = Vec::new();
        for p in &PATTERNS {
            let (proto, baud) = match p.protocol {
                pat::Protocol::Uart => (Protocol::Uart, 3),
                pat::Protocol::Lin => (Protocol::Lin, 3),
                pat::Protocol::Can => (Protocol::Can, 4),
            };
            let o = decode_menu::with_protocol(DecodeItem::Baud.put(on(), baud), proto);
            let n = p.nbits as usize * 16;
            let rec = (0..2 * n).map(|i| [lvl(p.level(i % n / 16)), lvl(true)]).collect();
            v.push((p.name, o, p.bit_rate * 16, rec));
        }
        // I2C: SCL (lane A), SDA (lane B); START, address 0xA0 + ACK, data 0x5A + ACK, STOP; 10 samples per half bit
        let mut i2c: Vec<[bool; 2]> = Vec::new();
        for _ in 0..2 {
            i2c.extend([[true, true]; 40]);
            i2c.extend([[true, false]; 10]);
            for byte in [0xA0u8, 0x5A] {
                for bit in (0..8).map(|i| byte >> (7 - i) & 1 == 1).chain([false]) {
                    i2c.extend([[false, bit]; 10]);
                    i2c.extend([[true, bit]; 10]);
                }
            }
            i2c.extend([[false, false]; 10]);
            i2c.extend([[true, false]; 10]);
            i2c.extend([[true, true]; 40]);
        }
        let o = decode_menu::with_protocol(on(), Protocol::I2c);
        v.push(("i2c", o, RATE, i2c.iter().map(|&[a, b]| [lvl(a), lvl(b)]).collect()));
        // SPI: CLK (lane A), DATA (lane B); 0xA5, 0x3C back to back (data set while CLK low), a 200-sample pause, twice
        let mut spi: Vec<[bool; 2]> = Vec::new();
        for _ in 0..2 {
            spi.extend([[false, false]; 200]);
            for byte in [0xA5u8, 0x3C] {
                for bit in (0..8).map(|i| byte >> (7 - i) & 1 == 1) {
                    spi.extend([[false, bit]; 10]);
                    spi.extend([[true, bit]; 10]);
                }
            }
        }
        spi.extend([[false, false]; 200]);
        let o = decode_menu::with_protocol(on(), Protocol::Spi);
        v.push(("spi", o, RATE, spi.iter().map(|&[a, b]| [lvl(a), lvl(b)]).collect()));
        v
    }

    fn case_key(gen: u32, o: DecodeOptions, rate: u32, n: usize, live: bool) -> Key {
        Key::new(gen, o, Window { mode: Mode::Pass, win_start: 0, win_len: n as u16 }, rate).with_live(live)
    }

    /// The tag's two-phase decode of `rec` (done-rlb1-204474c9 `next` / `chunk_done`: Range over the
    /// window, thresholds, `Decoder::new`, then the decoder over the window; no list for a flat lane or a refused config),
    /// written out directly deleted that path.
    fn two_phase(k: Key, rec: &[[u16; 2]]) -> Vec<Entry> {
        let part = &rec[k.first() as usize..(k.first() + k.len()) as usize];
        let mut r = [Range::new(); 2];
        let one = match k.lanes() {
            Lanes::One(l) => Some(part.iter().map(|p| p[l as usize]).collect::<Vec<_>>()),
            Lanes::Both => None,
        };
        match &one {
            Some(pops) => r[0].add_pops(pops),
            None => part.iter().for_each(|&[a, b]| {
                r[0].add_pop(a);
                r[1].add_pop(b);
            }),
        }
        let Some(a) = r[0].threshold() else { return Vec::new() };
        let th = [a, if one.is_none() { match r[1].threshold() { Some(b) => b, None => return Vec::new() } } else { a }];
        let Ok(mut d) = Decoder::new(k.options, k.sample_rate, th) else { return Vec::new() };
        let mut list = EntryList::new();
        list.set_floor(k.preroll());
        match &one {
            Some(pops) => pops.chunks(1024).for_each(|c| d.feed(&mut list, c)),
            None => part.chunks(512).for_each(|c| d.feed_pairs(&mut list, c)),
        }
        list.entries().to_vec()
    }

    /// One run's decode read of `rec` (take::TIMING_CHUNK_POPS pieces); false = the run read nothing.
    fn run_read(j: &mut DecodeJob, k: Key, rec: &[[u16; 2]]) -> bool {
        // live runs LIVE_PERIOD_MS apart (gen = run number)
        let ms = k.gen.wrapping_mul(LIVE_PERIOD_MS);
        let Some(t) = j.run_take(Some(k), ms) else { return false };
        assert_eq!((t.first, t.len, t.live), (k.first(), k.len(), k.live));
        j.run_begin(ms, t, 0);
        for part in rec[t.first as usize..(t.first + t.len) as usize].chunks(crate::take::TIMING_CHUNK_POPS as usize) {
            if t.lane == crate::take::DECODE_PAIRS {
                j.feed_pairs(part);
            } else {
                j.feed(&part.iter().map(|p| p[t.lane as usize]).collect::<Vec<_>>());
            }
        }
        j.run_end(0, 0);
        true
    }

    /// One pass per run read with the previous run's thresholds: for the five decode cases the list of
    /// run 2 of the same record equals the tag's two-phase list, held (gen kept; run 1 = Range only, run 3 reads nothing)
    /// and live (gen per run; every run after the first decodes, the thresholds carry over).
    #[test]
    fn run_two_equals_two_phase() {
        for (name, o, rate, rec) in cases() {
            let want = two_phase(case_key(1, o, rate, rec.len(), false), &rec);
            assert!(!want.is_empty(), "{name}: the case decodes");
            // held
            let k = case_key(1, o, rate, rec.len(), false);
            let mut j = DecodeJob::new();
            assert!(run_read(&mut j, k, &rec));
            assert_eq!((j.phase(), j.entries().0.len()), (Phase::Range, 0), "{name}: run 1 = Range only");
            assert!(run_read(&mut j, k, &rec));
            assert_eq!(j.phase(), Phase::Done, "{name}");
            assert_eq!(j.entries().0, &want[..], "{name}: held run 2");
            assert!(!run_read(&mut j, k, &rec), "{name}: held Done reads nothing");
            // live: a new gen per run
            let mut j = DecodeJob::new();
            assert!(run_read(&mut j, case_key(1, o, rate, rec.len(), true), &rec));
            assert_eq!(j.phase(), Phase::Range, "{name}");
            for gen in 2..5 {
                assert!(run_read(&mut j, case_key(gen, o, rate, rec.len(), true), &rec));
                assert_eq!(j.entries().0, &want[..], "{name}: live run {gen}");
            }
            // a live key change other than gen: Range only again
            let other = case_key(9, o, rate, rec.len() - 1, true);
            assert!(run_read(&mut j, other, &rec));
            assert_eq!(j.phase(), Phase::Range, "{name}: window change");
        }
    }

    /// A read starting `skip` samples into the window lists window sample indices.
    #[test]
    fn run_read_skip_shifts_entries() {
        let (_, o, rate, rec) = cases().remove(0);
        let k = case_key(1, o, rate, rec.len(), false);
        let want = two_phase(k, &rec);
        let mut j = DecodeJob::new();
        for _ in 0..2 {
            let t = j.run_take(Some(k), 0).unwrap();
            j.run_begin(0, t, 0);
            j.feed(&rec.iter().map(|p| p[0]).collect::<Vec<_>>());
            j.run_end(0, 7);
        }
        let got: Vec<u32> = j.entries().0.iter().map(|e| e.start).collect();
        assert_eq!(got, want.iter().map(|e| e.start + 7).collect::<Vec<_>>());
    }

    /// UART 'U' bytes back to back (9600 8N1 at 1 MS/s): `n` bytes after 200 idle samples.
    fn many_bytes(n: usize) -> Vec<[u16; 2]> {
        let mut bits = vec![true; 2];
        for _ in 0..n {
            bits.push(false);
            bits.extend((0..8).map(|i| 0x55u8 >> i & 1 == 1));
            bits.extend([true; 2]);
        }
        bits.extend([true; 4]);
        let per = RATE as usize / 9600;
        (0..bits.len() * per).map(|i| [lvl(bits[i / per]), lvl(true)]).collect()
    }

    /// Live, `entries()` is the last finished half (<= LIVE_ENTRIES) and is never empty between two
    /// finished live decodes (also mid-read, on the gen change, after a Range-only read); held keeps MAX_ENTRIES.
    #[test]
    fn live_list_never_blank_between_decodes() {
        use crate::decode_list::{LIVE_ENTRIES, MAX_ENTRIES};
        let rec = many_bytes(50);
        let (o, n) = (on(), rec.len());
        // held: the whole list (more than a half)
        let k = case_key(1, o, RATE, n, false);
        let want = two_phase(k, &rec);
        assert_eq!(want.len(), 50.min(MAX_ENTRIES), "held lists > LIVE_ENTRIES");
        let mut j = DecodeJob::new();
        while run_read(&mut j, k, &rec) {}
        assert_eq!(j.entries().0, &want[..]);
        // live
        let mut j = DecodeJob::new();
        let mut shown: Option<Vec<Entry>> = None;
        for gen in 1..12u32 {
            let k = case_key(gen, o, RATE, n, true);
            let ms = gen * LIVE_PERIOD_MS;
            let t = j.run_take(Some(k), ms).expect("live reads every run");
            let check = |j: &DecodeJob, shown: &Option<Vec<Entry>>| {
                if let Some(s) = shown {
                    assert_eq!(j.entries().0, &s[..], "gen {gen}: the last finished list stays");
                }
            };
            check(&j, &shown);
            j.run_begin(ms, t, 0);
            for part in rec[t.first as usize..(t.first + t.len) as usize].chunks(512) {
                j.feed(&part.iter().map(|p| p[0]).collect::<Vec<_>>());
                check(&j, &shown);
            }
            j.run_end(0, 0);
            if gen > 1 {
                let e = j.entries().0.to_vec();
                assert_eq!(e[..], want[..LIVE_ENTRIES], "gen {gen}: one half");
                shown = Some(e);
            } else {
                assert!(j.entries().0.is_empty(), "first read = Range only");
            }
        }
        // a key change (other options) drops the shown half
        let k = case_key(20, DecodeItem::Parity.put(o, 1), RATE, n, true);
        j.run_take(Some(k), 0);
        assert!(j.entries().0.is_empty());
    }

    /// p99: the redraw stamp (the bus row's 3 bands, ui::screen::Drawn) moves whenever `entries()` changes; on
    /// live runs a run start (new record generation, paced or read) and a live decode of the same entries keep it;
    /// another record's entries, a flat record and a key change move it.
    #[test]
    fn live_stamp_follows_the_shown_entries() {
        let same = many_bytes(50);
        let n = same.len();
        // another record of the same length: 7 bytes, then the idle line
        let mut other = many_bytes(7);
        other.resize(n, [lvl(true); 2]);
        let flat = vec![[lvl(true); 2]; n];
        let mut j = DecodeJob::new();
        let mut last = (j.entries().0.to_vec(), j.stamp());
        let mut moves = Vec::new();
        // 16 ms runs (paced: 1 read in 6-7), the record changes at run 60 and goes flat at run 90
        for r in 1..120u32 {
            let rec = if r < 60 { &same } else if r < 90 { &other } else { &flat };
            let k = case_key(r, on(), RATE, n, true);
            let ms = 1000 + r * 16;
            if let Some(t) = j.run_take(Some(k), ms) {
                j.run_begin(ms, t, 0);
                for part in rec[t.first as usize..(t.first + t.len) as usize].chunks(512) {
                    j.feed(&part.iter().map(|p| p[0]).collect::<Vec<_>>());
                }
                j.run_end(ms, 0);
            }
            let now = (j.entries().0.to_vec(), j.stamp());
            assert!(now.0 == last.0 || now.1 != last.1, "run {r}: the entries changed, the stamp did not");
            if now.1 != last.1 {
                moves.push(r);
            }
            last = now;
        }
        // the key's first run (None -> key), the first list, the other record's first list, the flat record's empty list
        assert_eq!(moves.len(), 4, "{moves:?}");
        assert!(moves[0] == 1 && moves[1] < 15 && (60..70).contains(&moves[2]) && (90..100).contains(&moves[3]), "{moves:?}");
        // a key change (other options) drops the shown half and moves the stamp
        let s = j.stamp();
        j.run_take(Some(case_key(200, DecodeItem::Parity.put(on(), 1), RATE, n, true)), 0);
        assert_ne!(j.stamp(), s);
    }

    /// Live reads start >= LIVE_PERIOD_MS apart: 16 ms runs read on 1 run of 6-7, 200 ms runs on every
    /// run (the read starting a few ms into the run); held reads every run until Done.
    #[test]
    fn live_reads_paced_100_ms() {
        let rec = line(6100);
        for (period, runs, lo, hi) in [(16u32, 70u32, 9usize, 11usize), (200, 20, 20, 20)] {
            let mut j = DecodeJob::new();
            let mut read = Vec::new();
            for r in 0..runs {
                let t0 = 1000 + r * period;
                let k = key(r + 1, on()).with_live(true);
                if let Some(t) = j.run_take(Some(k), t0) {
                    j.run_begin(t0 + 3, t, 0);
                    j.feed(&rec[t.first as usize..(t.first + t.len) as usize]);
                    j.run_end(0, 0);
                    read.push(r);
                }
            }
            assert!((lo..=hi).contains(&read.len()), "{period} ms runs: {read:?}");
            for w in read.windows(2) {
                let gap = w[1] - w[0];
                if period == 16 {
                    assert!((6..=7).contains(&gap), "{period} ms runs: {read:?}");
                } else {
                    assert_eq!(gap, 1);
                }
            }
        }
        // held: every run until Done, whatever the time
        let mut j = DecodeJob::new();
        let k = key(1, on());
        let mut n = 0;
        while let Some(t) = j.run_take(Some(k), 5) {
            j.run_begin(5, t, 0);
            j.feed(&rec[t.first as usize..(t.first + t.len) as usize]);
            j.run_end(0, 0);
            n += 1;
            assert!(n < 5);
        }
        assert_eq!((n, j.phase()), (2, Phase::Done));
    }

    /// In RUN `want` has a live key (`DECODE?` why "-"); the paced run reads decode over 100 passes
    /// (no own take path is left, so no Holder::Decode claim exists); a run read of another key (RUN -> STOP with a
    /// run in flight) is dropped.
    #[test]
    fn run_asks_no_held_take() {
        let (rec, sm) = (line(6100), stalled_setup(false));
        let w = want(on(), false, Some(&sm), &RecordView::STOPPED, |_| false);
        assert_eq!(Idle::tag(w), "-");
        assert!(w.unwrap().live);
        let mut j = DecodeJob::new();
        let mut reads = 0;
        for pass in 0..100u32 {
            let k = key(pass / 4 + 1, on()).with_live(true);
            j.note_idle(None);
            assert_eq!(j.idle(), None);
            if pass % 4 == 0 {
                if let Some(t) = j.run_take(Some(k), pass * 16) {
                    j.run_begin(pass * 16, t, 0);
                    j.feed(&rec[t.first as usize..(t.first + t.len) as usize]);
                    j.run_end(0, 0);
                    reads += 1;
                }
            }
        }
        assert!(reads >= 10 && !j.entries().0.is_empty(), "reads {reads}");
        // RUN -> STOP with a live read in flight: the held key drops it (no Range from a clipped live read)
        let live = key(50, on()).with_live(true);
        let t = j.run_take(Some(live), 10_000).unwrap();
        let held = key(50, on());
        assert!(j.run_take(Some(held), 10_000).is_some());
        j.run_begin(10_000, t, 0);
        j.feed(&rec[100..6100]);
        j.run_end(0, 0);
        assert_eq!((j.phase(), j.stats().fed), (Phase::Range, 0), "the live read fed nothing into the held key");
    }

    /// (Moved from fpgamap decode_take, deleted.) Two lanes need both channels on; UART only
    /// its input.
    #[test]
    fn two_lanes_want_both_channels() {
        let i2c = decode_menu::with_protocol(on(), Protocol::I2c);
        let mut s = Setup { tb: 16, ..Setup::default() };
        (s.ch[0].on, s.ch[1].on) = (true, false);
        let held = |_: &Setup| true;
        let rec = RecordView::STOPPED;
        assert_eq!(want(i2c, false, Some(&s), &rec, held), Err(Idle::InputOff));
        assert!(want(on(), false, Some(&s), &rec, held).is_ok());
        let spi = decode_menu::with_protocol(on(), Protocol::Spi);
        s.ch[1].on = true;
        s.ch[0].on = false;
        assert_eq!(want(spi, false, Some(&s), &rec, held), Err(Idle::InputOff));
        s.ch[0].on = true;
        let k = want(spi, false, Some(&s), &rec, held).expect("both on");
        assert_eq!((k.lanes(), k.take().lane), (Lanes::Both, crate::take::DECODE_PAIRS));
    }

    /// A held 64K window (Zip 32 x 4096 columns = 65536 samples) decodes whole in two runs (no live
    /// clip, more entries than a live half: the 64-entry list) and equals the tag's two-phase list.
    #[test]
    fn held_64k_window_equals_two_phase() {
        let mut rec = many_bytes(70);
        rec.resize(65536, [lvl(true), lvl(true)]);
        let k = Key::new(3, on(), Window { mode: Mode::Zip(32), win_start: 0, win_len: 4096 }, RATE);
        assert_eq!((k.first(), k.len()), (0, 65536));
        let want = two_phase(k, &rec);
        assert!(want.len() > crate::decode_list::LIVE_ENTRIES, "{} entries: more than a live half", want.len());
        let mut j = DecodeJob::new();
        let one: Vec<u16> = rec.iter().map(|p| p[0]).collect();
        assert_eq!(run(&mut j, Some(k), &one), 2);
        assert_eq!(j.entries().0, &want[..]);
    }

    /// A 64K UART record (115200 8N1 at 1 MS/s, 8.68 samples per bit, byte k = k as u8 back to back with one idle bit):
    /// the frames the generator wrote, as (start sample, byte), only frames whose stop bit lies in the record.
    fn uart_64k() -> (Vec<u16>, Vec<(u32, u8)>) {
        const BAUD: u64 = 115_200;
        let (rate, n) = (RATE as u64, 65_536u64);
        let mut bits = vec![true; 20];
        let mut frames = Vec::new();
        for k in 0usize.. {
            let start_bit = bits.len() as u64;
            // the frame's stop bit and two idle bits end inside the record
            if (start_bit + 12) * rate / BAUD >= n {
                break;
            }
            frames.push(((start_bit * rate).div_ceil(BAUD) as u32, k as u8));
            bits.push(false);
            bits.extend((0..8).map(|i| (k as u8) >> i & 1 == 1));
            bits.extend([true, true]);
        }
        let rec = (0..n).map(|i| lvl(*bits.get((i * BAUD / rate) as usize).unwrap_or(&true))).collect();
        (rec, frames)
    }

    /// A record under 3 samples per bit (UART 115200 at 300 kS/s = 2.6) is refused by the decoder
    /// (`CfgError::TooFewSamplesPerBit`): the finished job has no entries and no page, its reason is `Idle::Rate`
    /// (`DECODE?` why `rate`, the bus row's and the event list's text); a fast enough rate (1 MS/s = 8.7) decodes bytes,
    /// and a key change drops the reason.
    #[test]
    fn too_few_samples_per_bit_gives_the_rate_reason() {
        let (rec, frames) = uart_64k();
        let o = DecodeItem::Baud.put(on(), 7);
        let win = Window { mode: Mode::Pass, win_start: 1000, win_len: 300 };
        for list in [false, true] {
            let mk = |rate| {
                let k = Key::new(5, o, win, rate);
                if list { k.listing(Depth::K64) } else { k }
            };
            let mut j = DecodeJob::new();
            assert_eq!(j.idle(), None);
            assert_eq!(run(&mut j, Some(mk(300_000)), &rec), 2, "list {list}: Range, then the refused decode");
            assert_eq!(j.phase(), Phase::Done);
            assert_eq!((j.entries().0.len(), j.page().is_none()), (0, true), "list {list}: no entries, no page");
            assert_eq!(j.idle(), Some(Idle::Rate), "list {list}");
            assert_eq!((j.why(None), j.why(Some(Idle::Peak))), ("rate", "peak"), "list {list}: want's reason first");
            // the same rate at 1 MS/s: bytes, no reason
            assert_eq!(run(&mut j, Some(mk(RATE)), &rec), 2, "list {list}");
            assert_eq!(j.idle(), None, "list {list}: key change drops the reason");
            assert_eq!(j.why(None), "-");
            assert_eq!(j.phase(), Phase::Done);
            if list {
                assert_eq!(j.page().expect("page").total as usize, frames.len());
            } else {
                assert!(!j.entries().0.is_empty(), "bytes");
            }
        }
        // a flat record is not the rate's fault
        let mut j = DecodeJob::new();
        run(&mut j, Some(Key::new(5, o, Window { mode: Mode::Pass, win_start: 0, win_len: 300 }, RATE)), &vec![lvl(true); 400]);
        assert_eq!((j.phase(), j.idle()), (Phase::Done, None));
    }

    /// RUN: the rate reason stays while record after record of the same view is refused, through every step of a
    /// record's read (the bus row would blink and redraw otherwise); a rate that decodes ends it.
    #[test]
    fn live_rate_reason_stays_over_the_records() {
        let (rec, _) = uart_64k();
        let o = DecodeItem::Baud.put(on(), 7);
        let win = Window { mode: Mode::Pass, win_start: 1000, win_len: 300 };
        let mk = |gen, rate| Key::new(gen, o, win, rate).with_live(true);
        let read = |j: &mut DecodeJob, key: Key, ms: u32| {
            let t = j.run_take(Some(key), ms).expect("a read");
            j.run_begin(ms, t, 0);
            j.feed(&rec[t.first as usize..(t.first + t.len) as usize]);
            j.run_end(ms, 0);
        };
        let mut j = DecodeJob::new();
        let mut ms = 0;
        for gen in 1..=2 {
            read(&mut j, mk(gen, 300_000), ms);
            ms += LIVE_PERIOD_MS;
        }
        assert_eq!(j.idle(), Some(Idle::Rate), "the second record is refused");
        let stamp = j.stamp();
        for gen in 3..=4 {
            let key = mk(gen, 300_000);
            assert_eq!(j.run_take(Some(key), ms - LIVE_PERIOD_MS + 1), None, "record {gen}: paced");
            assert_eq!(j.idle(), Some(Idle::Rate), "record {gen}: started, not read yet");
            read(&mut j, key, ms);
            assert_eq!(j.idle(), Some(Idle::Rate), "record {gen}: read");
            ms += LIVE_PERIOD_MS;
        }
        assert_eq!(j.stamp(), stamp, "no redraw");
        read(&mut j, mk(5, RATE), ms);
        assert_eq!(j.idle(), None);
    }

    /// Event list: the whole-record key of a held 64K UART record; page by page (one re-decode read per page,
    /// no Range read) the listed frames concatenate to the host decode of the record (count, bytes, start samples
    /// within one sample), `total` = the frame count, a window move keeps the key, the bus row shows nothing.
    #[test]
    fn event_list_pages_a_64k_uart_record() {
        let (rec, frames) = uart_64k();
        assert!(frames.len() > 10 * crate::decode_list::MAX_ENTRIES, "{} frames: many pages", frames.len());
        let o = DecodeItem::Baud.put(on(), 7);
        let win = Window { mode: Mode::Pass, win_start: 1000, win_len: 300 };
        let k = Key::new(5, o, win, RATE).listing(Depth::K64);
        assert_eq!((k.first(), k.len()), (0, 65_536));
        assert_eq!(Key::new(5, o, Window { win_start: 4000, ..win }, RATE).listing(Depth::K64), k, "a window move keeps the key");
        assert_eq!(Key::new(5, o, win, RATE).with_live(true).listing(Depth::K64).list, None, "RUN: no list");
        let mut j = DecodeJob::new();
        assert_eq!(run(&mut j, Some(k), &rec), 2, "Range + decode");
        let p = j.page().expect("page 0 done");
        assert_eq!((p.first, p.total as usize, p.sample_rate), (0, frames.len(), RATE));
        assert_eq!(j.entries().0.len(), 0, "no bus row entries for the list key");
        let mut got: Vec<Entry> = p.entries.to_vec();
        for page in 1..p.pages() as u8 {
            assert!(j.set_page(page));
            assert_eq!(j.page(), None, "re-decoding");
            assert_eq!(run(&mut j, Some(k), &rec), 1, "page {page}: one read, thresholds kept");
            let p = j.page().expect("page done");
            assert_eq!((p.first, p.total as usize), (page as u16 * 64, frames.len()));
            got.extend_from_slice(p.entries);
        }
        assert_eq!(got.len(), frames.len());
        for (i, (e, &(start, byte))) in got.iter().zip(&frames).enumerate() {
            assert_eq!((e.byte(), e.fault), (byte, crate::decode_list::Fault::None), "frame {i}");
            assert!(e.start.abs_diff(start) <= 1, "frame {i}: start {} vs {start}", e.start);
        }
        // past the last page: an empty page with the total; the same page asked again reads nothing
        assert!(j.set_page(200));
        assert_eq!(run(&mut j, Some(k), &rec), 1);
        let p = j.page().unwrap();
        assert_eq!((p.entries.len(), p.total as usize), (0, frames.len()));
        assert!(j.set_page(200));
        assert_eq!(run(&mut j, Some(k), &rec), 0);
        // list off again: the window key decodes the window (Range + decode), page() is None
        let w = Key::new(5, o, win, RATE);
        assert_eq!(run(&mut j, Some(w), &rec), 2);
        assert!(j.page().is_none() && !j.set_page(1));
        assert_eq!(j.entries().0, &two_phase(w, &rec.iter().map(|&v| [v, v]).collect::<Vec<_>>())[..]);
    }

    /// A cut / roll record (start::Partial::samples): the list decodes the written part only, the page's `offset`
    /// maps its entries back to record samples; the frames outside the part are not listed.
    #[test]
    fn event_list_of_a_cut_record_lists_the_written_part() {
        let (rec, frames) = uart_64k();
        let o = DecodeItem::Baud.put(on(), 7);
        let win = Window { mode: Mode::Pass, win_start: 1000, win_len: 300 };
        let (lo, hi) = (20_000u32, 50_000u32);
        let k = Key::new(5, o, win, RATE).listing_part(Depth::K64, (lo, hi));
        assert_eq!((k.first(), k.len()), (lo, hi - lo));
        assert_eq!(Key::new(5, o, win, RATE).listing_part(Depth::K64, (0, 65_536)), Key::new(5, o, win, RATE).listing(Depth::K64));
        let mut j = DecodeJob::new();
        assert_eq!(run(&mut j, Some(k), &rec), 2, "Range + decode");
        let p = j.page().expect("page 0 done");
        assert_eq!(p.offset, lo);
        // whole frames inside the part (a UART frame at 115200 Bd / 1 MS/s spans ~87 samples)
        let inside: Vec<_> = frames.iter().filter(|&&(s, _)| s > lo + 2 && s + 90 < hi).collect();
        assert!((p.total as usize).abs_diff(inside.len()) <= 1, "{} listed vs {} inside", p.total, inside.len());
        let e = p.entries.iter().find(|e| e.fault == crate::decode_list::Fault::None).expect("a clean frame");
        assert!(frames.iter().any(|&(s, b)| (p.offset + e.start).abs_diff(s) <= 1 && b == e.byte()), "record sample = offset + start");
    }

    /// `live` counts the live decodes that finished with a list, `age` the ms since the last; held
    /// decodes and Range-only reads do not count.
    #[test]
    fn live_count_and_age() {
        let rec = line(6100);
        let mut j = DecodeJob::new();
        assert_eq!(j.live_stats(5), (0, None));
        let feed = |j: &mut DecodeJob, k: Key, ms: u32| {
            let t = j.run_take(Some(k), ms).expect("a read");
            j.run_begin(ms, t, 0);
            j.feed(&rec[t.first as usize..(t.first + t.len) as usize]);
            j.run_end(ms + 7, 0);
        };
        for (n, gen) in (1..5u32).enumerate() {
            feed(&mut j, key(gen, on()).with_live(true), gen * LIVE_PERIOD_MS);
            assert_eq!(j.live_stats(gen * LIVE_PERIOD_MS + 50), (n as u32, (n > 0).then_some(43)), "gen {gen}");
        }
        let held = key(9, on());
        feed(&mut j, held, 1000);
        feed(&mut j, held, 1100);
        assert_eq!(j.phase(), Phase::Done);
        assert_eq!(j.live_stats(1200).0, 3, "held decodes do not count");
    }

    /// Host bench (run by hand: `cargo test --release --target x86_64-unknown-linux-gnu -p scope-core
    /// bench_decode_vs_timing -- --ignored --nocapture`): per protocol the decode run's feed of an 8192-sample record
    /// through `DecodeJob::feed` / `feed_pairs` (the fw path: Range add + decoder, 512-pop pieces, the Range run and
    /// `run_end` outside the timing) against `Timing::add` of the same pops (lane A for the two-lane I2C), best of
    /// many repeats, >= 50 ms of timed work per side.
    #[test]
    #[ignore]
    fn bench_decode_vs_timing() {
        use crate::decode_patterns::{self as pat, PATTERNS};
        use crate::meas_stream::{Levels2, Timing};
        use std::hint::black_box;
        use std::time::{Duration, Instant};
        const N: usize = 8192;
        let one = |lv: &[bool]| -> Vec<[u16; 2]> { lv.iter().map(|&b| [lvl(b), lvl(true)]).collect() };
        // UART 115200 8N1 at 1 MS/s (8.68 samples per bit): the 4 UART_BYTES back to back as frames of 10 bits + 12 idle bits
        let uart_bits: Vec<bool> = {
            let mut v = vec![true; 20];
            let mut k = 0;
            while v.len() * 868 / 100 < N {
                v.push(false);
                v.extend((0..8).map(|i| pat::UART_BYTES[k % 4] >> i & 1 == 1));
                v.push(true);
                v.extend([true; 12]);
                k += 1;
            }
            v
        };
        let uart: Vec<bool> = (0..N).map(|i| uart_bits[i * 115_200 / 1_000_000]).collect();
        // CAN: the decode_patterns frames can_good, can_bad_crc, can_good, can_bad_crc (125 bits, 16 samples per bit; the
        // recorded rate = bit rate x 16, as in `cases`), idle high up to 8192 samples
        let can_p: Vec<&pat::Pattern> =
            ["can_good", "can_bad_crc", "can_good", "can_bad_crc"].iter().map(|n| PATTERNS.iter().find(|p| p.name == *n).unwrap()).collect();
        let mut can: Vec<bool> = can_p.iter().flat_map(|p| (0..p.nbits as usize * 16).map(|i| p.level(i / 16))).collect();
        can.resize(N, true);
        // I2C at 1 MS/s, 10 samples per half bit: write transfers START, 0xA0 + ACK, two data bytes + ACK, STOP, as `cases`
        let mut i2c: Vec<[u16; 2]> = Vec::new();
        let mut d = 0u8;
        while i2c.len() < N - 600 {
            let mut t: Vec<[bool; 2]> = vec![[true, true]; 40];
            t.extend([[true, false]; 10]);
            for byte in [0xA0u8, d, !d] {
                for bit in (0..8).map(|i| byte >> (7 - i) & 1 == 1).chain([false]) {
                    t.extend([[false, bit]; 10]);
                    t.extend([[true, bit]; 10]);
                }
            }
            t.extend([[false, false]; 10]);
            t.extend([[true, false]; 10]);
            t.extend([[true, true]; 40]);
            i2c.extend(t.iter().map(|&[a, b]| [lvl(a), lvl(b)]));
            d = d.wrapping_add(0x35);
        }
        i2c.resize(N, [lvl(true), lvl(true)]);
        let lv = Levels2 { lo10: -80, mid: 0, hi90: 80, hyst: 10, fit: 12 };
        let chunk = crate::take::TIMING_CHUNK_POPS as usize;
        let best = |f: &mut dyn FnMut() -> Duration| -> Duration {
            let (mut tot, mut min) = (Duration::ZERO, Duration::MAX);
            while tot < Duration::from_millis(60) {
                let t = f();
                tot += t;
                min = min.min(t);
            }
            min
        };
        let cases: [(&str, DecodeOptions, u32, Vec<[u16; 2]>); 3] = [
            ("UART", decode_menu::with_protocol(DecodeItem::Baud.put(on(), 7), Protocol::Uart), 1_000_000, one(&uart)),
            ("CAN", decode_menu::with_protocol(DecodeItem::Baud.put(on(), 4), Protocol::Can), can_p[0].bit_rate * 16, one(&can)),
            ("I2C", decode_menu::with_protocol(on(), Protocol::I2c), 1_000_000, i2c),
        ];
        for (name, o, rate, rec) in cases {
            assert_eq!(rec.len(), N);
            let k = Key::new(1, o, Window { mode: Mode::Pass, win_start: 0, win_len: N as u16 }, rate);
            let mut entries = 0;
            let dec = best(&mut || {
                let mut j = DecodeJob::new();
                // run 1 = Range (the thresholds), outside the timing
                let t = j.run_take(Some(k), 0).unwrap();
                j.run_begin(0, t, 0);
                for part in rec.chunks(chunk) {
                    if t.lane == crate::take::DECODE_PAIRS {
                        j.feed_pairs(part);
                    } else {
                        j.feed(&part.iter().map(|p| p[t.lane as usize]).collect::<Vec<_>>());
                    }
                }
                j.run_end(0, 0);
                // run 2 = the decode read: the pops are made before the clock starts
                let t = j.run_take(Some(k), 0).unwrap();
                assert_eq!((t.first, t.len), (0, N as u32));
                j.run_begin(0, t, 0);
                let pops: Vec<u16> = rec.iter().map(|p| p[(t.lane as usize).min(1)]).collect();
                let t0 = Instant::now();
                for (i, part) in rec.chunks(chunk).enumerate() {
                    if t.lane == crate::take::DECODE_PAIRS {
                        j.feed_pairs(black_box(part));
                    } else {
                        j.feed(black_box(&pops[i * chunk..i * chunk + part.len()]));
                    }
                }
                let dt = t0.elapsed();
                j.run_end(0, 0);
                assert_eq!(j.phase(), Phase::Done);
                entries = j.entries().0.len();
                dt
            });
            let dec_ns = dec.as_nanos() as f64 / N as f64;
            let pops: Vec<u16> = rec.iter().map(|p| p[0]).collect();
            let tim = best(&mut || {
                let mut tm = Timing::new(lv);
                let t0 = Instant::now();
                for part in pops.chunks(chunk) {
                    tm.add(black_box(part));
                }
                let dt = t0.elapsed();
                black_box(&tm);
                dt
            });
            let tim_ns = tim.as_nanos() as f64 / N as f64;
            println!("BENCH {name} decode/Timing per sample = {:.2} ({dec_ns:.1} ns/{tim_ns:.1} ns), {entries} entries", dec_ns / tim_ns);
            assert!(entries > 0, "{name}: the decoder made no entry");
        }
    }
}
