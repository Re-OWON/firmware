//! Decode job, one path for RUN and hold: feeds the decoder from the take runs' decode reads
//! (`take::Purpose::Decode`, `fpgamap::take_run` `DecodeSink`). Pure state, host-tested below.
//! `want` gives the key while the decode is on; a key change restarts the job. A read is the shown
//! window (live, of a long one the part at the trigger: `Key::around`) plus a pre-roll, popped in
//! `take::TIMING_CHUNK_POPS` steps; a pass decodes with the previous read's `Range` thresholds and
//! collects this read's. Held: Range read, decode read, then idle; live: one read per
//! `LIVE_PERIOD_MS` at most. One-lane protocols use `feed`, I2C and SPI `feed_pairs`.
//! RAM: one `EntryList` and one `Decoder` within the 928 B bound (test `ram_size`).
mod key;
mod live;
mod state;

pub use self::key::{Key, Lanes, Reads};
pub use self::live::LiveList;
use self::state::{NoList, Outcome, State};
use crate::acq::TrigKind;
use crate::decode::baud_find::{BaudFind, NotFound};
use crate::decode::can::Can;
use crate::decode::dali::Dali;
use crate::decode::dmx::Dmx;
use crate::decode::i2c::I2c;
use crate::decode::level::{CfgError, Range, Threshold};
use crate::decode::lin::Lin;
use crate::decode::list::{Entry, EntryList, MAX_ENTRIES};
use crate::decode::modbus::Modbus;
use crate::decode::nec::Nec;
use crate::decode::onewire::OneWire;
use crate::decode::spi::Spi;
use crate::decode::uart::Uart;
use crate::decode::ws2812::Ws2812;
use crate::decode::{
    self,
    menu::{DecodeOptions, PackedOptions, Protocol, TriggerProtocol},
};
use crate::record_view::RecordView;
use crate::setup::{self, Setup};
use crate::take::DecodeTake;
use crate::window::{COLS, Mode, Window};

mod cold;

/// Window samples per plot column x 256 (the plot spans COLS columns of the window).
pub fn per_px_q8(win: &Window) -> u32 {
    let n = u64::from(win.win_len);
    // span in samples = num / den (exact: INTERP spans are fractional)
    let (num, den) = match win.mode {
        Mode::Pass => (n, 1),
        Mode::Zip(z) => (n / 2 * u64::from(z), 1),
        Mode::Interp(i) => (n, u64::from(i.max(1))),
    };
    ((num << 8) / (den * u64::from(COLS))).clamp(1, u64::from(u32::MAX)) as u32
}

/// Why the decode lists nothing now: the first failing condition of `want`, in this order, then
/// what the job's last read gave (`DecodeJob::idle`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Idle {
    /// Decode menu Off.
    Off,
    /// The take loop is held (app::loophold: DMM or GEN screen shown, `LoopHold::held` true): no
    /// scope screen, no decode.
    LoopHold,
    /// No acquisition setup yet.
    NoSetup,
    /// Acquisition PEAK in effect: the record holds (min, max) pairs, not samples.
    Peak,
    /// The decode input channel is off (not recorded); for I2C / SPI: either channel is off.
    InputOff,
    /// The job has a key but its decoder refused the config or the record: the timebase is too slow
    /// for the bus
    /// (`CfgError::TooFewSamplesPerBit`). Not `want`'s: `DecodeJob::idle`.
    Rate,
    /// The read was of a flat line. Not `want`'s, as `Rate`.
    Flat,
    /// The finished read of a held record gave no entry. Not `want`'s, as `Rate`.
    NoFrames,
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
            Some(Idle::Flat) => "flat",
            Some(Idle::NoFrames) => "noframes",
        }
    }
}

/// The display window and the exact rate (milli-samples/s) a window key of `setup` at `rec` holds
/// (`want`).
pub fn window_part_of(setup: &Setup, rec: &RecordView) -> (Reads, u64) {
    (Reads::Window(setup::display_window(setup, rec)), setup.acq().derive().rate_milli_sps())
}

/// The decode job's key now (the one copy of the conditions, fw `decode_want` and `DECODE?`): Ok
/// while the decode is on with its input channel recorded as samples (not PEAK: min / max pairs),
/// on a held record or live (RUN: `Key::live`); Err = no work and the first reason (decode Off, the
/// loop holds, ...). `loop_held` = the take loop holds the record (app::loophold); `held` = the
/// FPGA's record-held check of the shown setup, called last (it reads the bus: no bus access past
/// an earlier reason).
pub fn want(
    options: DecodeOptions,
    loop_held: bool,
    setup: Option<&Setup>,
    rec: &RecordView,
    held: impl FnOnce(&Setup) -> bool,
) -> Result<Key, Idle> {
    if !options.on {
        return Err(Idle::Off);
    }
    if loop_held {
        return Err(Idle::LoopHold);
    }
    let setup = setup.ok_or(Idle::NoSetup)?;
    let a = setup.acq();
    if a.derive().peak_active() {
        return Err(Idle::Peak);
    }
    let input_on = if options.protocol.two_lanes() {
        a.ch_on[0] && a.ch_on[1]
    } else {
        a.ch_on[usize::from(options.input_ch2)]
    };
    if !input_on {
        return Err(Idle::InputOff);
    }
    // RUN has a key too (live: the take runs' paced decode reads, no take of its own)
    let live = !held(setup);
    let key = Key::new(rec.gen, options, setup::display_window(setup, rec), 0);
    let key = key.with_rate_milli_sps(a.derive().rate_milli_sps()).with_live(live);
    // a roll has no trigger
    if !live || setup.roll() {
        return Ok(key);
    }
    let trigger = setup.record_acq(rec.split).derive().trig_sample;
    // the other buses trigger near the start of their frame
    let at_byte_end = setup.trig_qual.kind == TrigKind::Serial
        && matches!(options.protocol.trigger(), TriggerProtocol::Uart | TriggerProtocol::Dmx);
    Ok(if at_byte_end { key.around_byte_end(trigger) } else { key.around(trigger) })
}

/// The decoder state of one decode, by protocol (one at a time; the list is the job's). Every
/// decoder has the same calls: `new` once the thresholds are known, `feed_pops` (one lane) or
/// `feed_pairs` (two lanes) with the samples of the window in order, in parts of any length, and
/// `finish` at the end of the read where it holds an entry back.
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
    Ws2812(Ws2812),
    Dali(Dali),
    /// Lists nothing: the job's search for the UART rate (`DecodeJob::find_baud`).
    BaudFind(BaudFind),
}

/// Least time between the starts of two live runs granted a decode read (<= 10 decodes/s in RUN: a
/// decode costs like Timing per sample, 8192 samples x 1-2.4 us).
pub const LIVE_PERIOD_MS: u32 = 100;

/// A search for the UART rate that has not read its two records this long after the key press ends
/// (5 s, in steps of `find_clock`): a rate set later would surprise the user.
const FIND_STEPS: u8 = 20;

/// The time in steps of 256 ms, one byte (`DecodeJob` is at its size budget). It wraps after 65 s,
/// a search is asked in every pass.
fn find_clock(ms: u32) -> u8 {
    (ms >> 8) as u8
}

/// RAM bound of `Decoder`: a decoder state may take up to 64 B (8-aligned); the job is 928 B with
/// it (test `ram_size`).
pub const DECODER_MAX: usize = 64;
const _: () = assert!(core::mem::size_of::<Decoder>() <= DECODER_MAX);

impl Decoder {
    /// The samples of a read: a one-lane decoder takes `Pops`, a two-lane decoder `Pairs`; the
    /// other form is ignored (the job never mixes, `Key::lanes`).
    fn feed(&mut self, list: &mut EntryList, samples: Samples) {
        match (self, samples) {
            (Decoder::Uart(d), Samples::Pops(p)) => d.feed_pops(list, p),
            (Decoder::Can(d), Samples::Pops(p)) => d.feed_pops(list, p),
            (Decoder::Lin(d), Samples::Pops(p)) => d.feed_pops(list, p),
            (Decoder::I2c(d), Samples::Pairs(p)) => d.feed_pairs(list, p),
            (Decoder::Spi(d), Samples::Pairs(p)) => d.feed_pairs(list, p),
            (d, Samples::Pops(p)) => d.feed_cold(list, p),
            _ => {}
        }
    }

    /// The read is over: a decoder that holds bytes back lists them. Err = the samples show that
    /// the list is not to be trusted (I2C and SPI, `ClockRuns::check`).
    fn finish(&mut self, list: &mut EntryList) -> Result<(), CfgError> {
        match self {
            Decoder::Lin(d) => d.finish(list),
            Decoder::Modbus(d) => d.finish(list),
            Decoder::I2c(d) => {
                d.finish(list);
                return d.check_rate();
            }
            Decoder::Spi(d) => return d.check_rate(),
            Decoder::Ws2812(d) => d.finish(list),
            Decoder::Dali(d) => d.finish(list),
            _ => {}
        }
        Ok(())
    }

    /// The read starts inside the record, maybe inside a transfer: nothing is listed before the
    /// first sample that shows where a byte starts. UART: the line idle for a frame, 1-Wire: a
    /// reset, SPI: a pause of the clock (also one the read starts in). The other protocols wait for
    /// the start of a frame in every read, by their own rules (I2C: a START, Modbus: a silence).
    fn wait_frame_start(&mut self) {
        match self {
            Decoder::Uart(d) => d.wait_idle(),
            Decoder::OneWire(d) => d.wait_reset(),
            Decoder::Spi(d) => d.wait_pause(),
            _ => {}
        }
    }
}

/// One feed of a run read: one-lane pops or two-lane pairs (pair k = lane A sample k, lane B sample
/// k).
#[derive(Clone, Copy)]
enum Samples<'a> {
    Pops(&'a [u16]),
    Pairs(&'a [[u16; 2]]),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// No key (decode Off, PEAK, an input channel off, ...): no work.
    Idle,
    /// Reading the window into the Range (threshold).
    Range,
    /// Reading the window into the decoder.
    Decode,
    /// Finished: `entries` is the list (empty for a flat line or a sample rate too low for the
    /// baud).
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
    /// Entries with a fault, counted as `total` is.
    pub faults: u16,
    /// The first entry with a fault after this page, else the first of the record.
    pub next_fault: Option<u16>,
    /// Record sample rate, milli-samples/s (the time column; `AcqDerived::rate_milli_sps`).
    pub rate_milli_sps: u64,
    /// Record sample of entry sample 0: in the event list the first written sample of a cut / roll
    /// record, else 0; in the page of a window the window's first sample. An entry's record sample
    /// = `offset + start`.
    pub offset: u32,
}

/// The search for the UART rate (`DecodeJob::find_baud`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Find {
    Off,
    /// The next reads of the key are searched, not decoded; `find_clock` of the key press.
    Asked(u8),
    Ended(Result<u8, NotFound>),
}

pub struct DecodeJob {
    key: Option<Key>,
    state: State,
    /// Samples of the window fed by the current read.
    at: u32,
    /// The current read's levels: of the input lane ([0]), or of lane A, lane B (two lanes).
    range: [Range; 2],
    /// The thresholds of the last whole read that was not flat, for the next one of the same key
    /// (live: of the key without its record generation). None = no such read.
    thresholds: Option<[Threshold; 2]>,
    dec: Decoder,
    /// The one result list, filled by `dec`.
    list: EntryList,
    /// Bumped whenever what `entries` returns may change (the screen's redraw tracking).
    stamp: u32,
    takes: u32,
    /// The last pass's reason there was no key (`want`'s Err; None = a key, or no pass yet): the
    /// bus row's idle text.
    idle: Option<Idle>,
    /// The start of the last run that was granted the read, when it was a live one
    /// (`LIVE_PERIOD_MS` paces the next). Not the start of the read: a run waits for its record
    /// first, a whole trigger period at slow triggers.
    live_granted_ms: Option<u32>,
    /// Live decodes finished with a list (wrapping).
    live_done: u32,
    /// The time the record of the last one was found finished (no meaning before the first one).
    live_ready_ms: u32,
    /// The time the record of the granted run was found finished, once `record_dated`: the date of
    /// what its read decodes.
    record_ready_ms: u32,
    record_dated: bool,
    find: Find,
}

// RAM of one static, nearly all of it the list and the decoder (`DECODER_MAX`). A budget, no
// hardware limit: what it takes, the stack loses.
const _: () = assert!(core::mem::size_of::<DecodeJob>() <= 928);

impl Default for DecodeJob {
    fn default() -> Self {
        Self::new()
    }
}

impl DecodeJob {
    pub const fn new() -> Self {
        DecodeJob {
            key: None,
            state: State::Idle,
            at: 0,
            range: [Range::new(); 2],
            thresholds: None,
            dec: Decoder::Uart(Uart::empty()),
            list: EntryList::new(),
            stamp: 0,
            takes: 0,
            idle: None,
            live_granted_ms: None,
            live_done: 0,
            live_ready_ms: 0,
            record_ready_ms: 0,
            record_dated: false,
            find: Find::Off,
        }
    }

    pub fn phase(&self) -> Phase {
        match self.state {
            State::Idle => Phase::Idle,
            State::Waiting { .. } | State::Ranging { .. } => Phase::Range,
            State::Decoding { .. } => Phase::Decode,
            State::Done(_) => Phase::Done,
        }
    }

    pub fn stats(&self) -> Stats {
        Stats { fed: self.at, span: self.key.map_or(0, |k| k.len()), takes: self.takes }
    }

    pub fn stamp(&self) -> u32 {
        self.stamp
    }

    /// Record `want`'s verdict of this pass (the fw loop pass calls it each pass; the screen reads
    /// it with `idle`, so it adds no bus read). A search ends here when its input goes off or its
    /// records do not come (`FIND_STEPS`). `ms` = the pass's time.
    pub fn note_idle(&mut self, why: Option<Idle>, ms: u32) {
        self.idle = why;
        let Find::Asked(since) = self.find else { return };
        if why.is_some() {
            self.stop_find(Err(NotFound::NoInput));
        } else if find_clock(ms).wrapping_sub(since) >= FIND_STEPS {
            self.stop_find(Err(NotFound::NoRecords));
        }
    }

    /// Live decodes finished with a list since power-up (wrapping) and the age at `ms` of
    /// the last one's record (None = none yet).
    pub fn live_stats(&self, ms: u32) -> (u32, Option<u32>) {
        (self.live_done, (self.live_done != 0).then(|| ms.wrapping_sub(self.live_ready_ms)))
    }

    /// The one reason the bus row and the event list show for having no entries: the last pass's
    /// reason for having no key, else what the key's last read gave. None = entries, a held read
    /// awaited or under way, or live a record with no frame in it (a pause between two bursts).
    /// Live, `Rate` and `Flat` stay over the next records until one is judged otherwise; `Flat`
    /// comes only before the key's first record with a swing, as that one's thresholds stay, and
    /// never of a part of the window (`Key::part`): the rest can have a signal.
    #[inline(never)]
    pub fn idle(&self) -> Option<Idle> {
        if self.idle.is_some() {
            return self.idle;
        }
        match self.state.no_list() {
            Some(NoList::Flat) => self.key.is_none_or(|k| k.part().is_none()).then_some(Idle::Flat),
            Some(NoList::Refused(CfgError::TooFewSamplesPerBit)) => Some(Idle::Rate),
            Some(NoList::NoSamples | NoList::Refused(CfgError::Zero)) | None => {
                let held = self.key.is_some_and(|k| !k.live());
                let done = matches!(self.state, State::Done(_));
                // `seen` counts the pages of an event list, a window's entries are all in `entries`
                let none = self.list.seen() == 0 && self.list.entries().is_empty();
                (held && done && none).then_some(Idle::NoFrames)
            }
        }
    }

    /// `DECODE?`'s `why` word: `want`'s reason, else `idle`'s.
    pub fn why(&self, want: Option<Idle>) -> &'static str {
        Idle::word(want.or_else(|| self.idle()))
    }

    /// One-lane samples of the run read, in order (any number of calls per read).
    // this crate's code for the per-sample loops, not the size-first caller's (fpgamap take-run
    // `poll`, in fw)
    #[inline(never)]
    pub fn feed(&mut self, pops: &[u16]) {
        self.feed_samples(Samples::Pops(pops));
    }

    /// Sample pairs [lane A, lane B] of a two-lane run read, in order (any number of calls per
    /// read).
    #[inline(never)] // as `feed`
    pub fn feed_pairs(&mut self, pairs: &[[u16; 2]]) {
        self.feed_samples(Samples::Pairs(pairs));
    }

    #[inline(always)] // the two entry points above are the per-sample loops; no extra call
    fn feed_samples(&mut self, samples: Samples) {
        if !self.state.reading() {
            return;
        }
        // A run read collects this record's Range while it decodes with the last one's
        let n = match samples {
            Samples::Pops(pops) => {
                self.range[0].add_pops(pops);
                pops.len()
            }
            Samples::Pairs(pairs) => {
                for &[a, b] in pairs {
                    self.range[0].add_pop(a);
                    self.range[1].add_pop(b);
                }
                pairs.len()
            }
        };
        if matches!(self.state, State::Decoding { .. }) {
            self.dec.feed(&mut self.list, samples);
        }
        self.at += n as u32;
    }

    /// The thresholds of the collected `range`: [input lane / lane A, lane B]; None = a flat lane
    /// (nothing to decode).
    fn range_thresholds(&self, two: bool) -> Option<[Threshold; 2]> {
        let a = self.range[0].threshold()?;
        Some([a, if two { self.range[1].threshold()? } else { a }])
    }

    /// The next read collects its Range first. The thresholds are ADC codes: the take loop drops
    /// them when V/div, the position or another setting of a channel changed. Not a part of the
    /// `Key`: a new key blanks the running list, and the channels do not fit into the job's RAM
    /// bound.
    pub fn drop_thresholds(&mut self) {
        self.thresholds = None;
    }

    /// The run's decode read for the key now (`want`; None = no key) at `ms`: None = this run reads
    /// nothing (no key, an empty window, a held key already Done, or live within LIVE_PERIOD_MS of
    /// the start of the run that was granted the last live read, or live and the run `yields`: the
    /// take loop leaves it to the FFT take, or a screenshot holds the record). A key change
    /// restarts the job (its first read = Range only); a live key whose only change is the record
    /// generation keeps the thresholds. The fw drops the read from a run carrying the FFT take
    /// (fpgamap TakeRunner::start_decoding).
    pub fn run_take(&mut self, want: Option<Key>, ms: u32, yields: bool) -> Option<DecodeTake> {
        if want != self.key {
            let carry =
                matches!((want, self.key), (Some(w), Some(k)) if w.live() && w.same_but_gen(&k));
            if !carry {
                self.drop_find(want);
                self.thresholds = None;
                // The shown live half belongs to the old key; an event list key keeps the page
                // asked (`set_page`)
                let page = want.and_then(|w| w.list()).map(|_| self.list.page().unwrap_or(0));
                self.list.clear_paged(page);
                // The redraw stamp moves only when `entries()` may change; a carried live key (only
                // the record generation changed: every RUN run start) shows the same half over the
                // same window, so it keeps the stamp and the bus row's bands stay.
                self.stamp = self.stamp.wrapping_add(1);
            }
            self.key = want;
            // the next record is mostly refused or flat as well: the reason stays until
            // `run_begin` or `run_end` judges it anew
            let last = self.state.no_list().filter(|_| carry);
            self.state = if want.is_some() { State::Waiting { last } } else { State::Idle };
            self.at = 0;
        }
        let k = self.key?;
        if k.len() == 0 {
            if !matches!(self.state, State::Done(_)) {
                self.finish(Outcome::NoList(self.state.no_list().unwrap_or(NoList::NoSamples)));
            }
            return None;
        }
        if !k.live() && matches!(self.state, State::Done(_)) {
            return None;
        }
        let since_ms = self.live_granted_ms.map(|granted| ms.wrapping_sub(granted));
        if k.live() && (yields || since_ms.is_some_and(|since| since < LIVE_PERIOD_MS)) {
            return None;
        }
        self.live_granted_ms = k.live().then_some(ms);
        self.record_dated = false;
        Some(k.take())
    }

    /// The run got a READY at `ms`. Its first one dates the record: the later ones are of further
    /// reads of it.
    #[inline(never)] // once per READY: not a part of the hot take loop
    pub fn record_ready(&mut self, ms: u32) {
        if !self.record_dated {
            (self.record_ready_ms, self.record_dated) = (ms, true);
        }
    }

    pub fn record_ready_ms(&self) -> u32 {
        self.record_ready_ms
    }

    /// A run's decode read of the key begins (its first Pop step): with the thresholds of a read
    /// before it decodes (Phase::Decode) and collects this record's Range in the same feed, else it
    /// collects the Range only (Phase::Range: no read since the key change had a swing). `take` =
    /// the read's take::Config::decode: a read that is not the key's (`Key::take`) is dropped;
    /// `skip` = the read's samples skipped at its start (take::Plan::decode_skip: the valid part
    /// starts later), as `run_end`'s.
    pub fn run_begin(&mut self, take: DecodeTake, skip: u32) {
        let Some(k) = self.key else { return };
        // a read that is not the key's (started before a key change) feeds nothing
        if k.take() != take {
            return;
        }
        (self.range, self.at) = ([Range::new(); 2], 0);
        match self.thresholds.map(|th| self.decoder(&k, th)) {
            Some(Ok(d)) => {
                (self.dec, self.state) = (d, State::Decoding { last: self.state.no_list() });
                if k.starts_inside(skip) {
                    self.dec.wait_frame_start();
                }
                // Live fills the half not shown (LIVE_ENTRIES), held the whole list
                if k.live() {
                    self.list.begin_half();
                } else {
                    let page = self.list.page();
                    self.list.clear_paged(page);
                }
                // the pre-roll the take did not skip lists nothing
                self.list.set_floor(k.preroll().saturating_sub(skip));
            }
            Some(Err(e)) => self.state = State::Ranging { last: Some(NoList::Refused(e)) },
            None => {
                let last = self.state.no_list().filter(|why| *why == NoList::Flat);
                self.state = State::Ranging { last };
            }
        }
    }

    /// The run's decode read ended (all its samples fed): its Range gives the next read's
    /// thresholds, a flat one leaves them (a quiet bus between two bursts). A decoding read
    /// finishes the list (entry indices shifted by `skip`, take::Plan::decode_skip, to window
    /// samples), of a flat record an empty one; a refused config or record, or a flat Range-only
    /// read, finishes with no list; any other Range-only read leaves the job in Phase::Range for
    /// the next run read. `ready_ms` = the time the record was found finished.
    pub fn run_end(&mut self, ready_ms: u32, skip: u32) {
        let Some(k) = self.key else { return };
        if !self.state.reading() {
            return;
        }
        self.takes = self.takes.wrapping_add(1);
        self.thresholds = self.range_thresholds(k.lanes() == Lanes::Both).or(self.thresholds);
        match self.state {
            State::Decoding { .. } => {
                let judged = self.dec.finish(&mut self.list);
                // a skip past the pre-roll (the valid part starts inside the window) = window
                // samples before the read
                self.list.shift(k.left_out() + skip.saturating_sub(k.preroll()));
                self.finish(
                    judged.map_or_else(|e| Outcome::NoList(NoList::Refused(e)), |()| Outcome::List),
                );
                if k.live() && self.has_list() {
                    self.live_done = self.live_done.wrapping_add(1);
                    self.live_ready_ms = ready_ms;
                }
            }
            State::Ranging { last: Some(why @ NoList::Refused(_)) } => {
                self.finish(Outcome::NoList(why));
            }
            _ if self.thresholds.is_none() => self.finish(Outcome::NoList(NoList::Flat)),
            _ => self.state = State::Waiting { last: None },
        }
    }

    fn finish(&mut self, outcome: Outcome) {
        if self.finds_baud() {
            self.end_find(outcome);
            return;
        }
        // A finished live decode shows its half (a flat / refused live record shows an empty one);
        // Live moves the redraw stamp only when the shown half's entries changed, held at every
        // finish
        let changed = if self.key.is_some_and(|k| k.live()) {
            if outcome != Outcome::List {
                self.list.begin_half();
            }
            self.list.publish_half()
        } else {
            true
        };
        self.state = State::Done(outcome);
        if changed {
            self.stamp = self.stamp.wrapping_add(1);
        }
    }

    /// The end of the search, once: the index in `BAUDS`, or why no rate is named.
    /// The fw asks in every pass.
    #[inline]
    pub fn baud_found(&mut self) -> Option<Result<u8, NotFound>> {
        let Find::Ended(end) = self.find else { return None };
        self.find = Find::Off;
        Some(end)
    }

    /// `list` is the decoded list of the key.
    fn has_list(&self) -> bool {
        self.state == State::Done(Outcome::List)
    }

    /// The job's key lists a held record (`page` and `set_page` serve it).
    pub fn lists(&self) -> bool {
        self.key.is_some_and(|k| k.list().is_some())
    }

    /// What the entries of `page` come from: the record's generation and the decode options.
    pub fn list_id(&self) -> Option<(u32, PackedOptions)> {
        self.key.map(|k| (k.gen, k.options))
    }

    /// The list is of record generation `gen` decoded under `options` and of the kind `list` (the
    /// event list on or off) in force now: the job takes new options and a changed Decode List key
    /// only at its next take run, so until then its list is of the options and kind before. With
    /// `now` (the shown setup and record) a window key (event list off) is also of the display
    /// window and rate of `now`: the job takes a changed window at its next take run too.
    #[cfg_attr(target_os = "none", optimize(size))] // off the hot path: size
    pub fn lists_of(
        &self,
        gen: u32,
        options: DecodeOptions,
        list: bool,
        now: Option<(&Setup, &RecordView)>,
    ) -> bool {
        self.list_id() == Some((gen, Key::pack_options(options)))
            && self.key.is_some_and(|k| {
                k.list().is_some() == list
                    && (list || now.is_none_or(|(s, r)| k.window_part() == window_part_of(s, r)))
            })
    }

    /// The held list for a remote reader (`:DECode:DATA?` / `:DECode:COUNt?`): `page` = the page
    /// asked (None = any, for the count). An event list key gives the job's done page when it is
    /// that page; a window key (the bus row's decode, <= MAX_ENTRIES entries) gives them as page 0
    /// and no entries as any later page. A job finished without a list (flat record, refused
    /// config) gives an empty page with total 0 for either key. None = not done, a live (RUN) key,
    /// no key, or another list page (the fw then moves the table's page: `set_page` follows the
    /// next pass).
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // cold: one SCPI query, never per pass
    pub fn remote_page(&self, page: Option<u8>) -> Option<Page<'_>> {
        let k = self.key.filter(|k| !k.live())?;
        let first = u16::from(page.unwrap_or(0)) * MAX_ENTRIES as u16;
        if matches!(self.state, State::Done(Outcome::NoList(_))) {
            // finished for good without a list (a flat record, a refused config): nothing to read
            return Some(Page {
                first,
                entries: &[],
                total: 0,
                faults: 0,
                next_fault: None,
                rate_milli_sps: k.rate_milli_sps(),
                offset: k.origin(),
            });
        }
        if k.list().is_some() {
            return self.page().filter(|p| page.is_none() || p.first == first);
        }
        if !self.has_list() {
            return None;
        }
        let entries = if first == 0 { self.list.entries() } else { &[] };
        Some(Page {
            first,
            entries,
            total: self.list.entries().len() as u16,
            faults: 0,
            next_fault: None,
            rate_milli_sps: k.rate_milli_sps(),
            offset: k.origin(),
        })
    }

    /// The decoded list of the shown window (empty until done) and its span's samples per column x
    /// 256. Live (RUN), the last finished live decode's half in every phase (empty until the
    /// first), and the part of the window it is of (`Key::part`; the key it was decoded under
    /// differs at most in the record). A list that left entries out (`EntryList::is_cut`) ends the
    /// part after its last entry, also of a held record. Empty for an event list key (record sample
    /// indices: `page`).
    pub fn entries(&self) -> (&[Entry], u32, Option<(u32, u32)>) {
        match self.key.map(|k| (k.reads, k)) {
            Some((Reads::Window(win), k)) if k.live() => {
                let shown = self.list.shown();
                (shown, per_px_q8(&win), listed_part(shown, self.list.shown_cut(), k.part()))
            }
            Some((Reads::Window(win), _)) if self.has_list() => {
                let entries = self.list.entries();
                (entries, per_px_q8(&win), listed_part(entries, self.list.is_cut(), None))
            }
            _ => (&[], 256, None),
        }
    }
}

/// The part of the window that `entries` are of, first sample and end: `read` (None = all), up to
/// the last entry if the list was `cut`.
fn listed_part(entries: &[Entry], cut: bool, read: Option<(u32, u32)>) -> Option<(u32, u32)> {
    match entries.last() {
        Some(last) if cut => Some((read.map_or(0, |(first, _)| first), last.end() + 1)),
        _ => read,
    }
}

#[cfg(test)]
mod key_tests;

#[cfg(test)]
mod tests {
    use super::key::LIVE_PREROLL;
    use super::*;
    use crate::acq::Depth;
    use crate::decode::menu::{DEFAULT, DecodeItem};
    use crate::decode::table::Cursor;
    use crate::take::Lane;
    use crate::timebase::Tb;

    const RATE: u32 = 1_000_000;

    /// UART 'A' 'B' at 9600 8N1 (DEFAULT options: CH1, 9600, 8N1), pops of codes +-50, idle high,
    /// `n` samples.
    fn line(n: usize) -> Vec<u16> {
        let mut bits = vec![true; 20];
        for b in *b"AB" {
            bits.push(false);
            bits.extend((0..8).map(|i| b >> i & 1 == 1));
            bits.push(true);
            bits.extend([true; 5]);
        }
        (0..n)
            .map(|i| {
                let k = i * 9600 / RATE as usize;
                i16::from(if *bits.get(k).unwrap_or(&true) { 50i8 } else { -50 }) as u16
            })
            .collect()
    }

    fn on() -> DecodeOptions {
        DecodeItem::Decode.put(DEFAULT, 1)
    }

    fn key(gen: u32, o: DecodeOptions) -> Key {
        Key::new(gen, o, Window::new(Mode::Pass, 100, 6000), RATE)
    }

    /// Held runs until no read is asked: each run's read fed in 64-sample pieces; the runs taken.
    fn run(j: &mut DecodeJob, want: Option<Key>, rec: &[u16]) -> usize {
        let mut runs = 0;
        while let Some(t) = j.run_take(want, 0, false) {
            assert!(t.len > 0 && !t.live);
            j.run_begin(t, 0);
            for p in rec[t.first as usize..(t.first + t.len) as usize].chunks(64) {
                j.feed(p);
            }
            j.run_end(0, 0);
            runs += 1;
            assert!(runs < 100);
        }
        runs
    }

    /// Find after the wrong rate: the rate of the held record, or of the next one in RUN, and the
    /// frames decode with it at once.
    #[test]
    fn find_names_the_rate_and_the_row_decodes_again() {
        let mut rec = line(8000);
        // 12 more frames: the record of `line` alone has too few pulses
        for (i, p) in rec.iter_mut().enumerate().skip(4500) {
            let bit = (i - 4500) * 9600 / RATE as usize;
            *p = i16::from(if bit % 2 == 0 { -50i8 } else { 50 }) as u16;
        }
        let wrong = DecodeItem::Baud.put(on(), 7);
        for live in [false, true] {
            let mut j = DecodeJob::new();
            let mut ms = 0;
            let mut read = |j: &mut DecodeJob, gen, o| {
                ms += LIVE_PERIOD_MS;
                let win = Window::new(Mode::Pass, 100, 7900);
                let t = j
                    .run_take(Some(Key::new(gen, o, win, RATE).with_live(live)), ms, false)
                    .unwrap();
                j.run_begin(t, 0);
                j.feed(&rec[t.first as usize..(t.first + t.len) as usize]);
                j.run_end(ms, 0);
            };
            let gen = |n: u32| if live { n } else { 1 };
            read(&mut j, 1, wrong);
            j.find_baud(0);
            read(&mut j, gen(2), wrong);
            assert_eq!(j.baud_found(), None);
            read(&mut j, gen(3), wrong);
            assert_eq!(j.baud_found(), Some(Ok(3)), "live {live}");
            assert_eq!(j.baud_found(), None, "told once");
            read(&mut j, gen(4), DecodeItem::Baud.put(wrong, 3));
            read(&mut j, gen(5), DecodeItem::Baud.put(wrong, 3));
            assert_eq!(j.entries().0[0].value, b'A'.into(), "live {live}");
        }
    }

    /// Another protocol chosen while Find waits: its rate list is not the UART's, so nothing is
    /// set. An input that is switched off and a decode log that starts end Find with a reason.
    #[test]
    fn find_ends_with_its_protocol_its_input_and_a_decode_log() {
        let mut j = DecodeJob::new();
        j.find_baud(0);
        assert!(j.run_take(Some(key(1, on())), 0, false).is_some() && j.finds_baud());
        let can = crate::decode::menu::with_protocol(on(), Protocol::Can);
        assert!(j.run_take(Some(key(1, can)), 0, false).is_some() && !j.finds_baud());
        assert_eq!(j.baud_found(), None);
        j.find_baud(0);
        j.note_idle(Some(Idle::InputOff), 0);
        assert_eq!(j.baud_found(), Some(Err(NotFound::NoInput)));
        // a decode log started meanwhile keeps its records and its rate
        j.find_baud(0);
        j.log_starts();
        assert_eq!(j.baud_found(), Some(Err(NotFound::DecodeLog)));
    }

    /// A Modbus record that ends inside a frame shows every byte up to its end, none as a CRC
    /// (Modbus = its place in `Protocol::ALL`).
    #[test]
    fn a_modbus_frame_cut_by_the_record_end_lists_all_its_bytes() {
        use crate::decode::list::Kind;
        let mut bits = vec![true; 50];
        for b in [1u8, 3, 0x12, 0x34, 5] {
            bits.push(false);
            bits.extend((0..8).map(|i| b >> i & 1 == 1));
            bits.push(true);
        }
        let rec: Vec<u16> = (0..bits.len() * RATE as usize / 9600)
            .map(|i| i16::from(if bits[i * 9600 / RATE as usize] { 50i8 } else { -50 }) as u16)
            .collect();
        let modbus = Protocol::ALL.iter().position(|&p| p == Protocol::Modbus).unwrap();
        let o = DecodeItem::Decode.put(DEFAULT, modbus as u8 + 1);
        let win = Window::new(Mode::Pass, 0, rec.len() as u16);
        let mut j = DecodeJob::new();
        run(&mut j, Some(Key::new(1, o, win, RATE)), &rec);
        let got: Vec<_> = j.entries().0.iter().map(|e| (e.kind, e.value)).collect();
        assert_eq!(
            got,
            [
                (Kind::Device, 1),
                (Kind::Command, 3),
                (Kind::Data, 0x12),
                (Kind::Data, 0x34),
                (Kind::Data, 5)
            ]
        );
    }

    /// Two RGBW LEDs of an SK6812 strip (a 1 = 0.6 / 0.6 us, a 0 = 0.3 / 0.9 us) at 12.5 MS/s = 15
    /// samples per bit, after 60 us of reset low: the menu's LED type reaches the decoder.
    #[test]
    fn two_rgbw_leds_list_their_colours() {
        use crate::decode::list::{Fault, Kind};
        const SAMPLE_NS: u32 = 80;
        let mut runs = vec![(false, 60_000)];
        // on the wire G, R, B, W: 0x12345678 and 0xFF800AC3 as RRGGBBWW
        for wire in [0x3412_5678u32, 0x80FF_0AC3] {
            for k in (0..32).rev() {
                let (high, low) = if wire >> k & 1 == 1 { (600, 600) } else { (300, 900) };
                runs.extend([(true, high), (false, low)]);
            }
        }
        runs.push((false, 60_000));
        let rec = decode::test_support::pops(&runs, SAMPLE_NS);
        let ws2812 = Protocol::ALL.iter().position(|&p| p == Protocol::Ws2812).unwrap();
        let o = DecodeItem::Led.put(DecodeItem::Decode.put(DEFAULT, ws2812 as u8 + 1), 1);
        let win = Window::new(Mode::Pass, 0, rec.len() as u16);
        let mut j = DecodeJob::new();
        run(&mut j, Some(Key::new(1, o, win, 1_000_000_000 / SAMPLE_NS)), &rec);
        // from the first sample of the first pulse to the last one of the last pulse
        assert_eq!(
            j.entries().0,
            [
                Entry::new(Kind::LedRgbw, 750, 1218, 0x1234_5678, Fault::None),
                Entry::new(Kind::LedRgbw, 1230, 1702, 0xFF80_0AC3, Fault::None)
            ]
        );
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
        let (e, per, _) = j.entries();
        assert_eq!(e.iter().map(|e| e.byte()).collect::<Vec<_>>(), [b'A', b'B']);
        // window-relative indices: the A start bit at 20 bits ~ sample 2083, minus win_start 100
        assert!((1_950..2_010).contains(&e[0].start), "{:?}", e[0]);
        assert_eq!(per, 6000 * 256 / 300);
        // done: no more reads for the same key
        assert_eq!(j.run_take(Some(k), 0, false), None);
    }

    #[test]
    fn run_is_idle() {
        let mut j = DecodeJob::new();
        assert_eq!(j.run_take(None, 0, false), None);
        assert_eq!(j.phase(), Phase::Idle);
        assert!(j.entries().0.is_empty());
        // a held decode, then decode Off: nothing asked, the list gone
        run(&mut j, Some(key(1, on())), &line(8000));
        assert_eq!(j.entries().0.len(), 2);
        assert_eq!(j.run_take(None, 0, false), None);
        assert_eq!(j.phase(), Phase::Idle);
        assert!(j.entries().0.is_empty());
    }

    /// The generator's UART stimulus (decode::patterns PATTERNS[0]: 16 idle bits, 55 A7
    /// 3C E1 back to back, idle to 96 bits, at 9600 baud) as pops of codes +-50 at `rate`, `n`
    /// samples; and its frames (the first low sample of each start bit, the byte).
    fn gen_bits0(rate: u32, n: usize) -> (Vec<u16>, Vec<(u32, u8)>) {
        let (p, pm) =
            (&crate::decode::patterns::PATTERNS[0], &crate::decode::patterns::MEANINGS[0]);
        let rec = (0..n)
            .map(|i| {
                i16::from(if p.level(i * 9600 / rate as usize % p.nbits as usize) {
                    50i8
                } else {
                    -50
                }) as u16
            })
            .collect();
        let mut frames = Vec::new();
        for m in 0usize.. {
            for (k, &b) in pm.data.iter().enumerate() {
                let bit = m * p.nbits as usize + pm.start_bit as usize + 10 * k;
                let s = (bit * rate as usize).div_ceil(9600);
                if s >= n {
                    return (rec, frames);
                }
                frames.push((s as u32, b));
            }
        }
        unreachable!()
    }

    /// Held runs of `want` whose reads skip their first `skip` samples (take::Plan::decode_skip:
    /// the valid part starts later), each fed in 64-sample pieces; the runs taken.
    fn run_skip(j: &mut DecodeJob, want: Key, rec: &[u16], skip: u32) -> usize {
        let mut runs = 0;
        while let Some(t) = j.run_take(Some(want), 0, false) {
            j.run_begin(t, skip);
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
    /// window whose first sample cuts PATTERNS[0]'s back-to-back frames at any bit (0..9, two
    /// sample phases) of any of its 4 frames lists exactly the frames starting in the window, at
    /// their window samples: the read's pre-roll keeps the record's framing (decoding from the
    /// window's first sample mis-frames up to 3 bytes, decode::uart
    /// `window_start_in_burst_misframes`). A valid part starting before the window (skip <=
    /// pre-roll) lists the same; one starting inside it (skip past the pre-roll, on idle line)
    /// lists the frames from there.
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
                    let win = Window::new(Mode::Pass, ws as i32, (we - ws) as u16);
                    let lo_in = at(96 * 5 + 70); // inside the window, idle line
                    for skip in [0, ws / 2, lo_in] {
                        let from = ws.max(skip);
                        let want: Vec<(u32, u8)> = frames
                            .iter()
                            .filter(|f| (from..we).contains(&f.0))
                            .map(|&(s, b)| (s - ws, b))
                            .collect();
                        let mut j = DecodeJob::new();
                        assert_eq!(run_skip(&mut j, Key::new(1, on(), win, R), &rec, skip), 2);
                        let got = j.entries().0;
                        let tag = format!("frame {k} bit {b} +{phase} skip {skip}");
                        assert_eq!(
                            got.iter().map(|e| e.byte()).collect::<Vec<_>>(),
                            want.iter().map(|f| f.1).collect::<Vec<_>>(),
                            "{tag}"
                        );
                        for (e, f) in got.iter().zip(&want) {
                            assert!(
                                e.fault == crate::decode::list::Fault::None
                                    && e.start.abs_diff(f.0) <= 1,
                                "{tag}: {e:?} vs {f:?}"
                            );
                        }
                        cases += 1;
                    }
                }
            }
        }
        assert_eq!(cases, 240);
    }

    /// A live (RUN) window whose first sample cuts PATTERNS[0]'s back-to-back frames at any bit
    /// (0..9, two sample phases) of any of its 4 frames lists no mis-framed byte. 50 kS/s: the
    /// LIVE_PREROLL read (197 bits) reaches the idle before the burst, every frame starting in the
    /// read window is listed (the live half's first LIVE_ENTRIES). 1 MS/s: the pre-roll (9.8 bits)
    /// reaches no idle frame; the entries are true frames only (the leading rows are dropped until
    /// an idle frame: `Key::starts_inside`); a cut at frame 0 bit 0 has 9.8 idle bits in its
    /// pre-roll and lists the burst's frames from the window's first sample.
    #[test]
    fn live_window_cut_inside_a_frame_lists_no_misframed_byte() {
        use crate::decode::list::LIVE_ENTRIES;
        use crate::take::LIVE_DECODE_MAX;
        let (mut cases, mut dropped, mut listed) = (0, 0, 0);
        for r in [50_000u32, 1_000_000] {
            let (rec, frames) = gen_bits0(r, 65_536);
            let at = |bit: usize| (bit * r as usize / 9600) as u32;
            for k in 0..4 {
                for b in 0..10 {
                    for phase in [1, 4] {
                        let ws = at(96 * 3 + 16 + 10 * k + b) + phase;
                        let win = Window::new(Mode::Pass, ws as i32, 6000);
                        let key = Key::new(1, on(), win, r).with_live(true);
                        let mut j = DecodeJob::new();
                        for ms in [0, LIVE_PERIOD_MS] {
                            let t = j.run_take(Some(key), ms, false).expect("live read");
                            assert_eq!((t.first, t.len), (ws - LIVE_PREROLL, LIVE_PREROLL + 6000));
                            j.run_begin(t, 0);
                            // take::Plan::decode_part's live cap
                            for p in rec
                                [t.first as usize..(t.first + t.len.min(LIVE_DECODE_MAX)) as usize]
                                .chunks(512)
                            {
                                j.feed(p);
                            }
                            j.run_end(ms, 0);
                        }
                        let we = ws + 6000;
                        let truth: Vec<(u32, u8)> = frames
                            .iter()
                            .filter(|f| (ws..we).contains(&f.0))
                            .map(|&(s, b)| (s - ws, b))
                            .collect();
                        let got = j.entries().0;
                        let tag = format!("rate {r} frame {k} bit {b} +{phase}");
                        for e in got {
                            assert!(
                                e.fault == crate::decode::list::Fault::None
                                    && truth
                                        .iter()
                                        .any(|f| f.1 == e.byte() && e.start.abs_diff(f.0) <= 1),
                                "{tag}: mis-framed {e:?}"
                            );
                        }
                        if r == 50_000 {
                            assert_eq!(got.len(), truth.len().min(LIVE_ENTRIES), "{tag}");
                        } else if k == 0 && b == 0 {
                            assert_eq!(
                                got.iter().map(|e| e.byte()).collect::<Vec<_>>(),
                                truth.iter().map(|f| f.1).collect::<Vec<_>>(),
                                "{tag}"
                            );
                        }
                        dropped += truth.len().min(LIVE_ENTRIES) - got.len();
                        listed += got.len();
                        cases += 1;
                    }
                }
            }
        }
        assert_eq!(cases, 160);
        // Bound of this fixed case set: 118 true frames are dropped (no idle in the 1 MS/s
        // pre-roll) and 2567 are listed; a decoder that lists less or drops more is a regression.
        assert!(dropped <= 118 && listed >= 2567, "listed {listed}, dropped {dropped}");
    }

    #[test]
    fn setting_change_restarts() {
        let rec = line(8000);
        let mut j = DecodeJob::new();
        run(&mut j, Some(key(1, on())), &rec);
        let s0 = j.stamp();
        // Format only: same key, no work
        let fmt = DecodeItem::Format.put(on(), 1);
        assert_eq!(j.run_take(Some(key(1, fmt)), 0, false), None);
        assert_eq!(j.stamp(), s0);
        // baud 19200: restart from the record's first sample (the held pre-roll: window 100..
        // 6100), wrong baud -> other bytes
        let fast = DecodeItem::Baud.put(on(), 4);
        let t = j.run_take(Some(key(1, fast)), 0, false).unwrap();
        assert_eq!((t.first, t.len, j.phase()), (0, 6100, Phase::Range));
        assert!(j.entries().0.is_empty() && j.stamp() != s0);
        run(&mut j, Some(key(1, fast)), &rec);
        assert_eq!(j.phase(), Phase::Done);
        assert_ne!(j.entries().0.iter().map(|e| e.byte()).collect::<Vec<_>>(), [b'A', b'B']);
        // a new record generation restarts too
        assert!(j.run_take(Some(key(2, fast)), 0, false).is_some());
    }

    #[test]
    fn flat_line_and_aborted_read() {
        let mut j = DecodeJob::new();
        let flat = vec![10u16; 8000];
        run(&mut j, Some(key(1, on())), &flat);
        assert_eq!(j.phase(), Phase::Done);
        assert!(j.entries().0.is_empty());
        // a read cut short (the run aborted: begin, no end) is read again by the next run, from its
        // start
        let (mut j, rec) = (DecodeJob::new(), line(8000));
        let k = key(1, on());
        let t = j.run_take(Some(k), 0, false).unwrap();
        j.run_begin(t, 0);
        j.feed(&rec[100..600]);
        assert_eq!(j.run_take(Some(k), 0, false), Some(t));
        assert_eq!(j.stats().takes, 0);
        assert_eq!(run(&mut j, Some(k), &rec), 2);
        assert_eq!((j.stats().takes, j.entries().0.len()), (2, 2));
    }

    /// The unit state of decode on, CH1 + CH2 on, 8K, 1 ms/div, held; `peak` = the acquisition
    /// mode.
    fn stalled_setup(peak: bool) -> Setup {
        let mut s = Setup {
            tb: Tb::Ms1,
            depth: Depth::K8,
            mode: if peak { crate::setup::AcqMode::Peak } else { crate::setup::AcqMode::Sample },
            ..Setup::default()
        };
        s.ch[0].on = true;
        s.ch[1].on = true;
        s
    }

    #[test]
    fn peak_mode_never_decodes_sample_mode_does() {
        let (stopped, on) = (RecordView::STOPPED, on());
        let held = |_: &Setup| true;
        let pk = stalled_setup(true);
        assert!(pk.acq().derive().peak_active(), "the unit state is PEAK in effect");
        assert_eq!(want(on, false, Some(&pk), &stopped, held), Err(Idle::Peak));
        let mut j = DecodeJob::new();
        for _ in 0..1000 {
            assert_eq!(j.run_take(want(on, false, Some(&pk), &stopped, held).ok(), 0, false), None);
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
        let mut held = |h: bool| {
            bus += 1;
            h
        };
        assert_eq!(want(DEFAULT, false, Some(&sm), &stopped, |_| held(true)), Err(Idle::Off));
        assert_eq!(want(on(), true, Some(&sm), &stopped, |_| held(true)), Err(Idle::LoopHold));
        assert_eq!(want(on(), false, None, &stopped, |_| held(true)), Err(Idle::NoSetup));
        let mut one = sm;
        one.ch[0].on = false;
        assert_eq!(want(on(), false, Some(&one), &stopped, |_| held(true)), Err(Idle::InputOff));
        // RUN (not held) has a live key
        assert_eq!(
            want(on(), false, Some(&sm), &stopped, |_| held(false)).map(|k| k.live()),
            Ok(true)
        );
        assert_eq!(bus, 1, "the held check runs only when every earlier condition holds");
        assert_eq!(
            ["-", "-", "off", "hold", "nosetup", "peak", "inputoff"],
            [
                Idle::tag(want(on(), false, Some(&sm), &stopped, |_| true)),
                Idle::tag(want(on(), false, Some(&sm), &stopped, |_| false)),
                Idle::tag(Err(Idle::Off)),
                Idle::tag(Err(Idle::LoopHold)),
                Idle::tag(Err(Idle::NoSetup)),
                Idle::tag(Err(Idle::Peak)),
                Idle::tag(Err(Idle::InputOff))
            ]
        );
    }

    /// the held key's rate is the acquisition's exact rate for every time base and depth (2.5 and
    /// 12.5 S/s are not whole times 1000 / 1000, 0.5 S/s is not 0).
    #[test]
    fn held_key_rate_is_the_exact_acquisition_rate() {
        let rec = RecordView::STOPPED;
        for tb in Tb::ALL {
            for depth in Depth::ALL {
                let mut sm = stalled_setup(false);
                (sm.tb, sm.depth) = (tb, depth);
                let k = want(on(), false, Some(&sm), &rec, |_| true).expect("held key");
                let exact = sm.acq().derive().rate_milli_sps();
                assert_eq!(k.rate_milli_sps(), exact, "tb {tb:?} {depth:?}");
            }
        }
    }

    /// A held decode of `rec` pairs under `k`: the runs taken.
    fn run_pairs(j: &mut DecodeJob, k: Key, rec: &[[u16; 2]]) -> usize {
        let mut runs = 0;
        while let Some(t) = j.run_take(Some(k), 0, false) {
            j.run_begin(t, 0);
            for p in rec[t.first as usize..(t.first + t.len) as usize].chunks(64) {
                j.feed_pairs(p);
            }
            j.run_end(0, 0);
            runs += 1;
            assert!(runs < 100);
        }
        runs
    }

    /// Too few samples per clock lose clock pulses, and the user would read shifted bytes: at 2.5
    /// samples per clock period an I2C and an SPI record end refused with an empty list, held and
    /// live, and the reason stays while the next live record is read.
    #[test]
    fn two_and_a_half_samples_per_clock_are_refused() {
        let lvl = |b: bool| u16::from(if b { 50i8 } else { -50 } as u8);
        // the lines at 4 steps per clock period, [clock, data]
        let mut i2c = vec![[true, true]; 40];
        i2c.extend([[true, false]; 4]);
        let mut spi = vec![[false, false]; 40];
        for byte in [0xA0u8, 0x5A, 0x3C] {
            let bits: Vec<bool> = (0..8).map(|i| byte >> (7 - i) & 1 == 1).collect();
            for &bit in bits.iter().chain(&[false]) {
                i2c.extend([[false, bit], [false, bit], [true, bit], [true, bit]]);
            }
            for &bit in &bits {
                spi.extend([[false, bit], [false, bit], [true, bit], [true, bit]]);
            }
        }
        i2c.extend([[false, false], [false, false], [true, false], [true, false]]);
        i2c.extend([[true, true]; 40]);
        spi.extend([[false, false]; 40]);
        for (protocol, line) in [(Protocol::I2c, i2c), (Protocol::Spi, spi)] {
            let rec: Vec<[u16; 2]> =
                (0..line.len() * 5 / 8).map(|i| line[i * 8 / 5].map(lvl)).collect();
            let o = decode::menu::with_protocol(on(), protocol);
            let refused =
                State::Done(Outcome::NoList(NoList::Refused(CfgError::TooFewSamplesPerBit)));
            let mut j = DecodeJob::new();
            run_pairs(&mut j, case_key(1, o, 250_000, rec.len(), false), &rec);
            assert_eq!((j.state, j.entries().0.len()), (refused, 0), "{protocol:?} held");
            let mut j = DecodeJob::new();
            for gen in 1..=3 {
                let k = case_key(gen, o, 250_000, rec.len(), true);
                let t = j.run_take(Some(k), gen * LIVE_PERIOD_MS, false).expect("a read");
                j.run_begin(t, 0);
                j.feed_pairs(&rec);
                let shown = (gen == 3).then_some(Idle::Rate);
                assert_eq!(j.idle(), shown, "{protocol:?} live record {gen}, not ended");
                j.run_end(0, 0);
            }
            assert_eq!((j.state, j.entries().0.len()), (refused, 0), "{protocol:?} live");
        }
    }

    /// I2C needs no rate: at 0.5 S/s (rate 0 in whole S/s) it decodes.
    #[test]
    fn i2c_decodes_below_one_sample_per_second() {
        let lvl = |b: bool| u16::from(if b { 50i8 } else { -50 } as u8);
        let mut bus: Vec<[bool; 2]> = vec![[true, true]; 20];
        // START, then the address byte 0xA0 + ACK, STOP
        bus.extend([[true, false]; 10]);
        bus.extend([[false, false]; 10]);
        for bit in (0..8).map(|i| 0xA0u8 >> (7 - i) & 1 == 1).chain([false]) {
            bus.extend([[false, bit]; 10]);
            bus.extend([[true, bit]; 10]);
        }
        bus.extend([[false, false]; 10]);
        bus.extend([[true, false]; 10]);
        bus.extend([[true, true]; 40]);
        let rec: Vec<[u16; 2]> = bus.iter().map(|&[a, b]| [lvl(a), lvl(b)]).collect();
        let o = decode::menu::with_protocol(on(), Protocol::I2c);
        let win = Window::new(Mode::Pass, 0, rec.len() as u16);
        let k = Key::new(1, o, win, 0);
        let mut j = DecodeJob::new();
        run_pairs(&mut j, k, &rec);
        assert_eq!(j.phase(), Phase::Done);
        assert!(j.entries().0.iter().any(|e| e.kind == crate::decode::list::Kind::Address));
    }

    /// a job finished for good without a list answers the remote reader with an empty page of total
    /// 0, the table on (event list key) and off (window key).
    #[test]
    fn remote_page_of_a_finished_job_without_a_list_is_empty() {
        let flat = vec![50i8 as u16; 65_536];
        let two_levels: Vec<u16> =
            (0..65_536).map(|i| i16::from(if i % 40 < 20 { 50i8 } else { -50 }) as u16).collect();
        let uart = DecodeItem::Decode.put(DEFAULT, 1);
        let win = Window::new(Mode::Pass, 0, 200);
        for table in [false, true] {
            // a flat record ends after its Range read; a record of two levels at 300 kS/s (2.6
            // samples per bit at 115200 Bd) gets its thresholds and ends with the decoder's refusal
            let fast = DecodeItem::Baud.put(on(), 7);
            for (name, o, rate, rec) in
                [("flat", uart, RATE, &flat), ("refused", fast, 300_000, &two_levels)]
            {
                let mut k = Key::new(1, o, win, rate);
                if table {
                    k = k.listing(Depth::K32);
                }
                let mut j = DecodeJob::new();
                assert!(j.remote_page(None).is_none(), "no key");
                run(&mut j, Some(k), rec);
                assert_eq!(j.phase(), Phase::Done, "{name} table {table}");
                let (outcome, reason) = match name {
                    "flat" => (Outcome::NoList(NoList::Flat), Some(Idle::Flat)),
                    _ => {
                        let why = NoList::Refused(CfgError::TooFewSamplesPerBit);
                        (Outcome::NoList(why), Some(Idle::Rate))
                    }
                };
                assert_eq!((j.state, j.idle()), (State::Done(outcome), reason), "{name} {table}");
                for page in [None, Some(0)] {
                    let p =
                        j.remote_page(page).unwrap_or_else(|| panic!("{name} {table} {page:?}"));
                    assert_eq!((p.total, p.entries.len(), p.first), (0, 0, 0), "{name} {table}");
                }
            }
        }
        // not done / live: still None
        let mut j = DecodeJob::new();
        let k = Key::new(1, uart, win, RATE);
        assert!(j.run_take(Some(k), 0, false).is_some());
        assert!(j.remote_page(None).is_none(), "reading");
        let mut j = DecodeJob::new();
        let live = k.with_live(true);
        if let Some(t) = j.run_take(Some(live), 0, false) {
            j.run_begin(t, 0);
            j.feed(&flat[..t.len as usize]);
            j.run_end(0, 0);
        }
        assert!(j.remote_page(None).is_none(), "live key");
    }

    /// RAM: one list + one decoder enum; the sizes (host = target layout: no pointers).
    #[test]
    fn ram_size() {
        let (job, dec, list) = (
            core::mem::size_of::<DecodeJob>(),
            core::mem::size_of::<Decoder>(),
            core::mem::size_of::<EntryList>(),
        );
        println!(
            "DecodeJob {job} B, Decoder {dec} B, EntryList {list} B, Uart {} B",
            core::mem::size_of::<Uart>()
        );
        assert!(job == 928 && dec <= DECODER_MAX && list == 784);
        assert_eq!(core::mem::size_of::<Key>(), 24);
    }

    #[test]
    fn span_per_column() {
        let w = |mode, win_len| Window::new(mode, 0, win_len);
        assert_eq!(per_px_q8(&w(Mode::Pass, 300)), 256);
        assert_eq!(per_px_q8(&w(Mode::Zip(4), 600)), 4 * 256);
        assert_eq!(per_px_q8(&w(Mode::Interp(4), 1200)), 256);
    }

    /// Record pairs [lane A, lane B] at code +-50 from line levels.
    fn lvl(b: bool) -> u16 {
        i16::from(if b { 50i8 } else { -50 }) as u16
    }

    /// The five decode cases: each decode::patterns pattern (one lane on CH1, 16 samples per bit,
    /// twice) plus an I2C and an SPI record (two lanes), with their options and sample rate.
    fn cases() -> Vec<(&'static str, DecodeOptions, u32, Vec<[u16; 2]>)> {
        use crate::decode::patterns::{self as pat, PATTERNS};
        let mut v = Vec::new();
        for (p, pm) in PATTERNS.iter().zip(&pat::MEANINGS) {
            let (proto, baud) = match p.protocol {
                pat::Protocol::Uart => (Protocol::Uart, 3),
                pat::Protocol::Lin => (Protocol::Lin, 3),
                pat::Protocol::Can => (Protocol::Can, 4),
            };
            let o = decode::menu::with_protocol(DecodeItem::Baud.put(on(), baud), proto);
            let n = p.nbits as usize * 16;
            let rec = (0..2 * n).map(|i| [lvl(p.level(i % n / 16)), lvl(true)]).collect();
            v.push((pm.name, o, p.bit_rate * 16, rec));
        }
        // I2C: SCL (lane A), SDA (lane B); START, address 0xA0 + ACK, data 0x5A + ACK, STOP; 10
        // samples per half bit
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
        let o = decode::menu::with_protocol(on(), Protocol::I2c);
        v.push(("i2c", o, RATE, i2c.iter().map(|&[a, b]| [lvl(a), lvl(b)]).collect()));
        // SPI: CLK (lane A), DATA (lane B); 0xA5, 0x3C back to back (data set while CLK low), a
        // 200-sample pause, twice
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
        let o = decode::menu::with_protocol(on(), Protocol::Spi);
        v.push(("spi", o, RATE, spi.iter().map(|&[a, b]| [lvl(a), lvl(b)]).collect()));
        v
    }

    fn case_key(gen: u32, o: DecodeOptions, rate: u32, n: usize, live: bool) -> Key {
        Key::new(gen, o, Window::new(Mode::Pass, 0, n as u16), rate).with_live(live)
    }

    /// The reference for the job: the decode of `rec` in two passes, written out directly (Range
    /// over the window, thresholds, `Decoder::new`, then the decoder over the window and its
    /// `finish`; no list for a flat lane, a refused config or a refused record).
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
        let th = [
            a,
            if one.is_none() {
                match r[1].threshold() {
                    Some(b) => b,
                    None => return Vec::new(),
                }
            } else {
                a
            },
        ];
        let Ok(mut d) = Decoder::new(k.options.get(), k.sample_rate(), th) else {
            return Vec::new();
        };
        let mut list = EntryList::new();
        list.set_floor(k.preroll());
        match &one {
            Some(pops) => pops.chunks(1024).for_each(|c| d.feed(&mut list, Samples::Pops(c))),
            None => part.chunks(512).for_each(|c| d.feed(&mut list, Samples::Pairs(c))),
        }
        match d.finish(&mut list) {
            Ok(()) => list.entries().to_vec(),
            Err(_) => Vec::new(),
        }
    }

    /// One run's decode read of `rec` (take::TIMING_CHUNK_POPS pieces); false = the run read
    /// nothing.
    fn run_read(j: &mut DecodeJob, k: Key, rec: &[[u16; 2]]) -> bool {
        // live runs LIVE_PERIOD_MS apart (gen = run number)
        let ms = k.gen.wrapping_mul(LIVE_PERIOD_MS);
        let Some(t) = j.run_take(Some(k), ms, false) else { return false };
        assert_eq!((t.first, t.len, t.live), (k.first(), k.len(), k.live()));
        j.run_begin(t, 0);
        for part in rec[t.first as usize..(t.first + t.len) as usize]
            .chunks(crate::take::TIMING_CHUNK_POPS as usize)
        {
            if t.lane == Lane::DecodePairs {
                j.feed_pairs(part);
            } else {
                j.feed(&part.iter().map(|p| p[t.lane.slot()]).collect::<Vec<_>>());
            }
        }
        j.run_end(0, 0);
        true
    }

    /// One pass per run read with the previous run's thresholds: for the five decode cases the list
    /// of run 2 of the same record equals the tag's two-phase list, held (gen kept; run 1 = Range
    /// only, run 3 reads nothing) and live (gen per run; every run after the first decodes, the
    /// thresholds carry over).
    #[test]
    fn run_two_equals_two_phase() {
        for (name, o, rate, rec) in cases() {
            let want = two_phase(case_key(1, o, rate, rec.len(), false), &rec);
            assert!(!want.is_empty(), "{name}: the case decodes");
            // held
            let k = case_key(1, o, rate, rec.len(), false);
            let mut j = DecodeJob::new();
            assert!(run_read(&mut j, k, &rec));
            assert_eq!(
                (j.phase(), j.entries().0.len()),
                (Phase::Range, 0),
                "{name}: run 1 = Range only"
            );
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
            let t = j.run_take(Some(k), 0, false).unwrap();
            j.run_begin(t, 0);
            j.feed(&rec.iter().map(|p| p[0]).collect::<Vec<_>>());
            j.run_end(0, 7);
        }
        let got: Vec<u32> = j.entries().0.iter().map(|e| e.start).collect();
        assert_eq!(got, want.iter().map(|e| e.start + 7).collect::<Vec<_>>());
    }

    /// The pair the take runner gives (`pops.rs` passes one skip to both calls): both start and end
    /// see skip 7 and the read holds the samples from the 7th; the entries are those of the read
    /// alone, shifted to window sample indices.
    #[test]
    fn run_read_skip_in_both_calls_shifts_entries() {
        let (_, o, rate, rec) = cases().remove(0);
        let k = case_key(1, o, rate, rec.len(), false);
        let tail = &rec[7..];
        let want = two_phase(case_key(1, o, rate, tail.len(), false), tail);
        let mut j = DecodeJob::new();
        for _ in 0..2 {
            let t = j.run_take(Some(k), 0, false).unwrap();
            j.run_begin(t, 7);
            j.feed(&tail.iter().map(|p| p[0]).collect::<Vec<_>>());
            j.run_end(0, 7);
        }
        let got: Vec<u32> = j.entries().0.iter().map(|e| e.start).collect();
        assert!(!got.is_empty());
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
    /// finished live decodes (also mid-read, on the gen change, after a Range-only read); held
    /// keeps MAX_ENTRIES.
    #[test]
    fn live_list_never_blank_between_decodes() {
        use crate::decode::list::{LIVE_ENTRIES, MAX_ENTRIES};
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
            let t = j.run_take(Some(k), ms, false).expect("live reads every run");
            let check = |j: &DecodeJob, shown: &Option<Vec<Entry>>| {
                if let Some(s) = shown {
                    assert_eq!(j.entries().0, &s[..], "gen {gen}: the last finished list stays");
                }
            };
            check(&j, &shown);
            j.run_begin(t, 0);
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
        j.run_take(Some(k), 0, false);
        assert!(j.entries().0.is_empty());
        // records without a frame between the bursts (Auto sweep, a quiet bus): every burst after
        // the first lists its frames, a flat record nothing
        let flat = vec![[lvl(true); 2]; n];
        let mut j = DecodeJob::new();
        for gen in 1..9u32 {
            let burst = gen % 2 == 1;
            let k = case_key(gen, o, RATE, n, true);
            assert!(run_read(&mut j, k, if burst { &rec } else { &flat }));
            let listed = if burst && gen > 1 { &want[..LIVE_ENTRIES] } else { &[] };
            assert_eq!(j.entries().0, listed, "record {gen}");
        }
        // other options start without the thresholds of the old ones: a Range-only read again
        assert!(run_read(&mut j, case_key(9, DecodeItem::Parity.put(o, 1), RATE, n, true), &rec));
        assert_eq!((j.phase(), j.entries().0.len()), (Phase::Range, 0));
    }

    /// The row of a busy line ends at its last entry, not at a bus that looks silent: the part of a
    /// list that left entries out ends there, a list that is just full is of the whole window.
    #[test]
    fn a_list_that_left_entries_out_ends_the_part_at_its_last_entry() {
        use crate::decode::list::{LIVE_ENTRIES, MAX_ENTRIES};
        // 13 samples per bit
        let line = |n| many_bytes(n).into_iter().step_by(8).collect::<Vec<_>>();
        let shown = |j: &mut DecodeJob, gen: u32, n: usize, live: bool| {
            let rec = line(n);
            let k = case_key(gen, on(), RATE / 8, rec.len(), live);
            assert!(
                run_read(j, k, &rec) && run_read(j, Key { gen: gen + u32::from(live), ..k }, &rec)
            );
            let (entries, _, part) = j.entries();
            (entries.len(), part, entries.last().unwrap().end() + 1)
        };
        for (live, most) in [(false, MAX_ENTRIES), (true, LIVE_ENTRIES)] {
            let (len, part, _) = shown(&mut DecodeJob::new(), 1, most, live);
            assert_eq!((len, part), (most, None), "live {live}: all listed");
            let (len, part, end) = shown(&mut DecodeJob::new(), 1, most + 1, live);
            assert_eq!((len, part), (most, Some((0, end))), "live {live}: one left out");
        }
        // a window longer than a live read: the end of the list, not of the read
        let (len, part, end) = shown(&mut DecodeJob::new(), 1, MAX_ENTRIES + 1, true);
        assert_eq!((len, part), (LIVE_ENTRIES, Some((0, end))));
        // the same entries, but now all of them: the row is drawn again
        let (mut j, all, more) = (DecodeJob::new(), line(LIVE_ENTRIES), line(LIVE_ENTRIES + 1));
        let mut all_padded = all.clone();
        all_padded.resize(more.len(), [lvl(true); 2]);
        let k = case_key(1, on(), RATE / 8, more.len(), true);
        for gen in 1..3 {
            run_read(&mut j, Key { gen, ..k }, &more);
        }
        let (stamp, before) = (j.stamp(), j.entries().0.to_vec());
        run_read(&mut j, Key { gen: 3, ..k }, &all_padded);
        assert_eq!((j.entries().0, j.entries().2), (&before[..], None));
        assert_ne!(j.stamp(), stamp);
    }

    /// The redraw stamp (the bus row's 3 bands, ui::screen::Drawn) moves whenever `entries()`
    /// changes; on live runs a run start (new record generation, paced or read) and a live decode
    /// of the same entries keep it; another record's entries, a flat record and a key change move
    /// it.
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
            let rec = if r < 60 {
                &same
            } else if r < 90 {
                &other
            } else {
                &flat
            };
            let k = case_key(r, on(), RATE, n, true);
            let ms = 1000 + r * 16;
            if let Some(t) = j.run_take(Some(k), ms, false) {
                j.run_begin(t, 0);
                for part in rec[t.first as usize..(t.first + t.len) as usize].chunks(512) {
                    j.feed(&part.iter().map(|p| p[0]).collect::<Vec<_>>());
                }
                j.run_end(ms, 0);
            }
            let now = (j.entries().0.to_vec(), j.stamp());
            assert!(
                now.0 == last.0 || now.1 != last.1,
                "run {r}: the entries changed, the stamp did not"
            );
            if now.1 != last.1 {
                moves.push(r);
            }
            last = now;
        }
        // the key's first run (None -> key), the first list, the other record's first list, the
        // flat record's empty list
        assert_eq!(moves.len(), 4, "{moves:?}");
        assert!(
            moves[0] == 1
                && moves[1] < 15
                && (60..70).contains(&moves[2])
                && (90..100).contains(&moves[3]),
            "{moves:?}"
        );
        // a key change (other options) drops the shown half and moves the stamp
        let s = j.stamp();
        j.run_take(Some(case_key(200, DecodeItem::Parity.put(on(), 1), RATE, n, true)), 0, false);
        assert_ne!(j.stamp(), s);
    }

    /// The starts of live runs with a read are >= LIVE_PERIOD_MS apart, however long a run waits
    /// for its record before the read begins: 16 ms runs read on 1 run of 6-7, 60 ms runs on every
    /// second, 200 ms and 1 s runs on every run; held reads every run until Done.
    #[test]
    fn live_reads_paced_100_ms() {
        let rec = line(6100);
        for (period, gaps) in [(16, 6..=7), (60, 2..=2), (200, 1..=1), (1000, 1..=1)] {
            let mut j = DecodeJob::new();
            let mut read = Vec::new();
            for r in 0..70usize {
                let t0 = 1000 + r as u32 * period;
                let k = key(r as u32 + 1, on()).with_live(true);
                if let Some(t) = j.run_take(Some(k), t0, false) {
                    j.run_begin(t, 0);
                    j.feed(&rec[t.first as usize..(t.first + t.len) as usize]);
                    j.run_end(0, 0);
                    read.push(r);
                }
            }
            assert!(read.len() >= 70 / gaps.end(), "{period} ms runs: {read:?}");
            let paced = read.windows(2).all(|w| gaps.contains(&(w[1] - w[0])));
            assert!(paced, "{period} ms runs: {read:?}");
        }
        // held: every run until Done, whatever the time
        let mut j = DecodeJob::new();
        let k = key(1, on());
        let mut n = 0;
        while let Some(t) = j.run_take(Some(k), 5, false) {
            j.run_begin(t, 0);
            j.feed(&rec[t.first as usize..(t.first + t.len) as usize]);
            j.run_end(0, 0);
            n += 1;
            assert!(n < 5);
        }
        assert_eq!((n, j.phase()), (2, Phase::Done));
    }

    /// In RUN `want` has a live key (`DECODE?` why "-"); the paced run reads decode over 100 passes
    /// (no own take path is left, so no Holder::Decode claim exists); a run read of another key
    /// (RUN -> STOP with a run in flight) is dropped.
    #[test]
    fn run_asks_no_held_take() {
        let (rec, sm) = (line(6100), stalled_setup(false));
        let w = want(on(), false, Some(&sm), &RecordView::STOPPED, |_| false);
        assert_eq!(Idle::tag(w), "-");
        assert!(w.unwrap().live());
        let mut j = DecodeJob::new();
        let mut reads = 0;
        for pass in 0..100u32 {
            let k = key(pass / 4 + 1, on()).with_live(true);
            j.note_idle(None, 0);
            assert_eq!(j.idle(), None);
            if pass % 4 == 0 {
                if let Some(t) = j.run_take(Some(k), pass * 16, false) {
                    j.run_begin(t, 0);
                    j.feed(&rec[t.first as usize..(t.first + t.len) as usize]);
                    j.run_end(0, 0);
                    reads += 1;
                }
            }
        }
        assert!(reads >= 10 && !j.entries().0.is_empty(), "reads {reads}");
        // RUN -> STOP with a live read in flight: the held key drops it (no Range from a clipped
        // live read)
        let live = key(50, on()).with_live(true);
        let t = j.run_take(Some(live), 10_000, false).unwrap();
        let held = key(50, on());
        assert!(j.run_take(Some(held), 10_000, false).is_some());
        j.run_begin(t, 0);
        j.feed(&rec[100..6100]);
        j.run_end(0, 0);
        assert_eq!(
            (j.phase(), j.stats().fed),
            (Phase::Range, 0),
            "the live read fed nothing into the held key"
        );
    }

    /// (Moved from fpgamap decode_take, deleted.) Two lanes need both channels on; UART only its
    /// input.
    #[test]
    fn two_lanes_want_both_channels() {
        let i2c = decode::menu::with_protocol(on(), Protocol::I2c);
        let mut s = Setup { tb: Tb::Ms1, ..Setup::default() };
        (s.ch[0].on, s.ch[1].on) = (true, false);
        let held = |_: &Setup| true;
        let rec = RecordView::STOPPED;
        assert_eq!(want(i2c, false, Some(&s), &rec, held), Err(Idle::InputOff));
        assert!(want(on(), false, Some(&s), &rec, held).is_ok());
        let spi = decode::menu::with_protocol(on(), Protocol::Spi);
        s.ch[1].on = true;
        s.ch[0].on = false;
        assert_eq!(want(spi, false, Some(&s), &rec, held), Err(Idle::InputOff));
        s.ch[0].on = true;
        let k = want(spi, false, Some(&s), &rec, held).expect("both on");
        assert_eq!((k.lanes(), k.take().lane), (Lanes::Both, Lane::DecodePairs));
    }

    /// A held 64K window (Zip 32 x 4096 columns = 65536 samples) decodes whole in two runs (no live
    /// clip, more entries than a live half: the 64-entry list) and equals the tag's two-phase list.
    #[test]
    fn held_64k_window_equals_two_phase() {
        let mut rec = many_bytes(70);
        rec.resize(65536, [lvl(true), lvl(true)]);
        let k = Key::new(3, on(), Window::new(Mode::Zip(32), 0, 4096), RATE);
        assert_eq!((k.first(), k.len()), (0, 65536));
        let want = two_phase(k, &rec);
        assert!(
            want.len() > crate::decode::list::LIVE_ENTRIES,
            "{} entries: more than a live half",
            want.len()
        );
        let mut j = DecodeJob::new();
        let one: Vec<u16> = rec.iter().map(|p| p[0]).collect();
        assert_eq!(run(&mut j, Some(k), &one), 2);
        assert_eq!(j.entries().0, &want[..]);
    }

    /// A 64K UART record (115200 8N1 at 1 MS/s, 8.68 samples per bit, byte k = k as u8 back to back
    /// with one idle bit): the frames the generator wrote, as (start sample, byte), only frames
    /// whose stop bit lies in the record.
    fn uart_64k() -> (Vec<u16>, Vec<(u32, u8)>) {
        uart_64k_with(&[])
    }

    /// `uart_64k` with a low stop bit (a framing error) in the frames numbered in `bad`.
    fn uart_64k_with(bad: &[usize]) -> (Vec<u16>, Vec<(u32, u8)>) {
        const BAUD: u64 = 115_200;
        let (rate, n) = (u64::from(RATE), 65_536u64);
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
            bits.extend([!bad.contains(&k), true]);
        }
        let rec =
            (0..n).map(|i| lvl(*bits.get((i * BAUD / rate) as usize).unwrap_or(&true))).collect();
        (rec, frames)
    }

    /// A record under 3 samples per bit (UART 115200 at 300 kS/s = 2.6) is refused by the decoder
    /// (`CfgError::TooFewSamplesPerBit`): the finished job has no entries and no page, its reason
    /// is `Idle::Rate` (`DECODE?` why `rate`, the bus row's and the event list's text); a fast
    /// enough rate (1 MS/s = 8.7) decodes bytes, and a key change drops the reason.
    #[test]
    fn too_few_samples_per_bit_gives_the_rate_reason() {
        let (rec, frames) = uart_64k();
        let o = DecodeItem::Baud.put(on(), 7);
        let win = Window::new(Mode::Pass, 1000, 300);
        for list in [false, true] {
            let mk = |rate| {
                let k = Key::new(5, o, win, rate);
                if list { k.listing(Depth::K64) } else { k }
            };
            let mut j = DecodeJob::new();
            assert_eq!(j.idle(), None);
            assert_eq!(
                run(&mut j, Some(mk(300_000)), &rec),
                2,
                "list {list}: Range, then the refused decode"
            );
            assert_eq!(j.phase(), Phase::Done);
            assert_eq!(
                (j.entries().0.len(), j.page().is_none()),
                (0, true),
                "list {list}: no entries, no page"
            );
            assert_eq!(j.idle(), Some(Idle::Rate), "list {list}");
            assert_eq!(
                (j.why(None), j.why(Some(Idle::Peak))),
                ("rate", "peak"),
                "list {list}: want's reason first"
            );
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
        run(
            &mut j,
            Some(Key::new(5, o, Window::new(Mode::Pass, 0, 300), RATE)),
            &vec![lvl(true); 400],
        );
        assert_eq!((j.phase(), j.idle()), (Phase::Done, Some(Idle::Flat)));
    }

    /// RUN: the rate reason stays while record after record of the same view is refused, through
    /// every step of a record's read (the bus row would blink and redraw otherwise); a rate that
    /// decodes ends it.
    #[test]
    fn live_rate_reason_stays_over_the_records() {
        let (rec, _) = uart_64k();
        let o = DecodeItem::Baud.put(on(), 7);
        let win = Window::new(Mode::Pass, 1000, 300);
        let mk = |gen, rate| Key::new(gen, o, win, rate).with_live(true);
        let read = |j: &mut DecodeJob, key: Key, ms: u32| {
            let t = j.run_take(Some(key), ms, false).expect("a read");
            j.run_begin(t, 0);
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
            assert_eq!(
                j.run_take(Some(key), ms - LIVE_PERIOD_MS + 1, false),
                None,
                "record {gen}: paced"
            );
            assert_eq!(j.idle(), Some(Idle::Rate), "record {gen}: started, not read yet");
            read(&mut j, key, ms);
            assert_eq!(j.idle(), Some(Idle::Rate), "record {gen}: read");
            ms += LIVE_PERIOD_MS;
        }
        assert_eq!(j.stamp(), stamp, "no redraw");
        read(&mut j, mk(5, RATE), ms);
        assert_eq!(j.idle(), None);
    }

    /// Event list: the whole-record key of a held 64K UART record; page by page (one re-decode read
    /// per page, no Range read) the listed frames concatenate to the host decode of the record
    /// (count, bytes, start samples within one sample), `total` = the frame count, a window move
    /// keeps the key, the bus row shows nothing.
    #[test]
    fn event_list_pages_a_64k_uart_record() {
        let (rec, frames) = uart_64k();
        assert!(
            frames.len() > 10 * crate::decode::list::MAX_ENTRIES,
            "{} frames: many pages",
            frames.len()
        );
        let o = DecodeItem::Baud.put(on(), 7);
        let win = Window::new(Mode::Pass, 1000, 300);
        let k = Key::new(5, o, win, RATE).listing(Depth::K64);
        assert_eq!((k.first(), k.len()), (0, 65_536));
        assert_eq!(
            Key::new(5, o, Window::new(win.mode, 4000, win.win_len), RATE).listing(Depth::K64),
            k,
            "a window move keeps the key"
        );
        assert_eq!(
            Key::new(5, o, win, RATE).with_live(true).listing(Depth::K64).list(),
            None,
            "RUN: no list"
        );
        let mut j = DecodeJob::new();
        assert_eq!(run(&mut j, Some(k), &rec), 2, "Range + decode");
        let p = j.page().expect("page 0 done");
        let want = (0, frames.len(), u64::from(RATE) * 1000);
        assert_eq!((p.first, p.total as usize, p.rate_milli_sps), want);
        assert_eq!(j.entries().0.len(), 0, "no bus row entries for the list key");
        let mut got: Vec<Entry> = p.entries.to_vec();
        for page in 1..p.total.div_ceil(crate::decode::list::MAX_ENTRIES as u16) as u8 {
            assert!(j.set_page(page));
            assert_eq!(j.page(), None, "re-decoding");
            assert_eq!(run(&mut j, Some(k), &rec), 1, "page {page}: one read, thresholds kept");
            let p = j.page().expect("page done");
            assert_eq!((p.first, p.total as usize), (u16::from(page) * 64, frames.len()));
            got.extend_from_slice(p.entries);
        }
        assert_eq!(got.len(), frames.len());
        for (i, (e, &(start, byte))) in got.iter().zip(&frames).enumerate() {
            assert_eq!((e.byte(), e.fault), (byte, crate::decode::list::Fault::None), "frame {i}");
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
        assert_eq!(
            j.entries().0,
            &two_phase(w, &rec.iter().map(|&v| [v, v]).collect::<Vec<_>>())[..]
        );
    }

    /// A held event list of `uart_64k_with(bad)` on its page 0, decoded; its key and record.
    fn listed(bad: &[usize]) -> (DecodeJob, Key, Vec<u16>) {
        let (rec, _) = uart_64k_with(bad);
        let o = DecodeItem::Baud.put(on(), 7);
        let k = Key::new(5, o, Window::new(Mode::Pass, 1000, 300), RATE).listing(Depth::K64);
        let mut j = DecodeJob::new();
        run(&mut j, Some(k), &rec);
        (j, k, rec)
    }

    /// `n` times the next error from entry `sel`, each page decoded as the pass does; the entries
    /// selected.
    fn next_errors((j, k, rec): &mut (DecodeJob, Key, Vec<u16>), sel: u16, n: usize) -> Vec<u16> {
        let mut show = |c: Cursor| {
            j.set_page(c.page());
            run(j, Some(*k), rec);
            c.next_fault(&j.page().expect("a done page"))
        };
        let mut next = show(Cursor { sel });
        let mut at = Vec::new();
        for _ in 0..n {
            at.push(next.sel);
            next = show(next);
        }
        at
    }

    /// One framing error in the record, on page 1: page 0 already counts it and the next error
    /// selects its entry, which carries the fault; from there it stays (the first one again).
    #[test]
    fn one_framing_error_is_counted_and_selected() {
        let mut list = listed(&[100]);
        assert_eq!(list.0.page().expect("page 0").faults, 1);
        assert_eq!(next_errors(&mut list, 0, 3), [100, 100, 100]);
        let p = list.0.page().expect("page 1");
        let e = Cursor { sel: 100 }.entry(p.first, p.entries).expect("the entry on its page");
        assert_eq!((e.byte(), e.fault), (100, crate::decode::list::Fault::Framing));
    }

    /// Errors on several pages (two on one page, neighbours, the first and the last entry of a
    /// page) come in the record's order from any entry; after the last one the first.
    #[test]
    fn next_error_goes_through_the_pages_in_order_and_round() {
        let bad = [5, 9, 127, 128, 500];
        let mut list = listed(&bad);
        assert_eq!(next_errors(&mut list, 0, 7), [5, 9, 127, 128, 500, 5, 9]);
        assert_eq!(next_errors(&mut list, 300, 2), [500, 5]);
        assert_eq!(next_errors(&mut list, 501, 2), [5, 9]);
    }

    /// A record without an error: count 0 and the selection stays, on the first and a later page.
    #[test]
    fn without_an_error_the_selection_stays() {
        let mut list = listed(&[]);
        for sel in [0, 7, 300] {
            assert_eq!(next_errors(&mut list, sel, 1), [sel]);
            assert_eq!(list.0.page().expect("a done page").faults, 0);
        }
    }

    /// Every page gives the error count of the whole record, also a page without an error and the
    /// empty one past the end.
    #[test]
    fn every_page_counts_the_errors_of_the_whole_record() {
        let (mut j, k, rec) = listed(&[5, 9, 127, 128, 500]);
        let pages = j.page().expect("page 0").total.div_ceil(MAX_ENTRIES as u16) as u8;
        for page in 0..=pages {
            j.set_page(page);
            run(&mut j, Some(k), &rec);
            let p = j.page().expect("a done page");
            assert_eq!((p.first, p.faults), (u16::from(page) * 64, 5), "page {page}");
        }
    }

    /// A cut / roll record (setup::Partial::samples): the list decodes the written part only, the
    /// page's `offset` maps its entries back to record samples; the frames outside the part are not
    /// listed.
    #[test]
    fn event_list_of_a_cut_record_lists_the_written_part() {
        let (rec, frames) = uart_64k();
        let o = DecodeItem::Baud.put(on(), 7);
        let win = Window::new(Mode::Pass, 1000, 300);
        let (lo, hi) = (20_000u32, 50_000u32);
        let k = Key::new(5, o, win, RATE).listing_part(Depth::K64, (lo, hi));
        assert_eq!((k.first(), k.len()), (lo, hi - lo));
        assert_eq!(
            Key::new(5, o, win, RATE).listing_part(Depth::K64, (0, 65_536)),
            Key::new(5, o, win, RATE).listing(Depth::K64)
        );
        let mut j = DecodeJob::new();
        assert_eq!(run(&mut j, Some(k), &rec), 2, "Range + decode");
        let p = j.page().expect("page 0 done");
        assert_eq!(p.offset, lo);
        // whole frames inside the part (a UART frame at 115200 Bd / 1 MS/s spans ~87 samples)
        let inside: Vec<_> = frames.iter().filter(|&&(s, _)| s > lo + 2 && s + 90 < hi).collect();
        assert!(
            (p.total as usize).abs_diff(inside.len()) <= 1,
            "{} listed vs {} inside",
            p.total,
            inside.len()
        );
        let e = p
            .entries
            .iter()
            .find(|e| e.fault == crate::decode::list::Fault::None)
            .expect("a clean frame");
        assert!(
            frames.iter().any(|&(s, b)| (p.offset + e.start).abs_diff(s) <= 1 && b == e.byte()),
            "record sample = offset + start"
        );
    }

    /// An event list key whose read skips its first `skip` samples (take::Plan::decode_skip: the
    /// valid part starts later, on an idle line): the page's `offset + start` of each entry is the
    /// record sample of its frame, the frames before the skip are not listed, the others all are.
    #[test]
    fn event_list_read_with_a_skip_maps_entries_to_record_samples() {
        let (rec, frames) = uart_64k();
        let o = DecodeItem::Baud.put(on(), 7);
        let win = Window::new(Mode::Pass, 1000, 300);
        let k = Key::new(5, o, win, RATE).listing(Depth::K64);
        // skips on the idle bit before a frame (a read that starts inside a frame mis-frames: the
        // decoder has no idle line to wait for, as for a window key)
        for skip in [frames[30].0 - 4, frames[250].0 - 4, frames[500].0 - 4] {
            let mut j = DecodeJob::new();
            assert_eq!(run_skip(&mut j, k, &rec, skip), 2, "skip {skip}: Range + decode");
            let p = j.page().expect("page 0 done");
            // whole frames after the skip (a frame at 115200 Bd / 1 MS/s spans ~87 samples)
            let after: Vec<_> = frames.iter().filter(|&&(s, _)| s > skip + 2).collect();
            assert!(
                (p.total as usize).abs_diff(after.len()) <= 1 && p.total > 20,
                "skip {skip}: {} listed vs {} after",
                p.total,
                after.len()
            );
            let listed = p.entries.iter().filter(|e| e.fault == crate::decode::list::Fault::None);
            for e in listed {
                let at = p.offset + e.start;
                assert!(
                    at > skip && frames.iter().any(|&(s, b)| at.abs_diff(s) <= 1 && b == e.byte()),
                    "skip {skip}: entry at record sample {at} is no frame"
                );
            }
        }
    }

    /// A live record whose read was aborted part way: what the read collected is no record, so the
    /// next record's read takes no thresholds from it but those of the last whole record.
    #[test]
    fn an_aborted_live_read_gives_no_thresholds() {
        let rec = line(6100);
        let live = |gen| key(gen, on()).with_live(true);
        // the part read before the abort: the idle line with ringing, above the record's middle
        let part: Vec<u16> =
            (0..640).map(|i| i16::from(if i % 40 < 20 { 50i8 } else { 20 }) as u16).collect();
        let begin = |j: &mut DecodeJob, gen: u32| {
            let t = j.run_take(Some(live(gen)), gen * LIVE_PERIOD_MS, false).expect("a read");
            j.run_begin(t, 0);
            t
        };
        let read = |j: &mut DecodeJob, gen: u32| {
            let t = begin(j, gen);
            // the line falls to 20 inside its high bits: above the record's middle too
            let noisy: Vec<u16> = rec[t.first as usize..(t.first + t.len) as usize]
                .iter()
                .enumerate()
                .map(|(i, &p)| if p == 50 { part[i % 640] } else { p })
                .collect();
            j.feed(&noisy);
            j.run_end(gen * LIVE_PERIOD_MS, 0);
        };
        let mut j = DecodeJob::new();
        read(&mut j, 1);
        read(&mut j, 2);
        let good = j.entries().0.to_vec();
        assert!(
            !good.is_empty() && good.iter().all(|e| e.fault == crate::decode::list::Fault::None)
        );
        begin(&mut j, 3);
        j.feed(&part);
        for gen in 4..=6 {
            read(&mut j, gen);
            assert_eq!(j.entries().0, good, "record {gen}");
        }
        assert_eq!(j.live_stats(0).0, 4, "records 2, 4, 5 and 6 are decoded");
    }

    /// Samples of a read that come after its key changed (another record, or no key) go nowhere:
    /// the next read decodes with the last complete record's thresholds.
    #[test]
    fn samples_after_a_key_change_are_dropped() {
        let rec = line(6100);
        let live = |gen| key(gen, on()).with_live(true);
        let mut j = DecodeJob::new();
        let t = j.run_take(Some(live(1)), 0, false).expect("a read");
        j.run_begin(t, 0);
        j.feed(&rec[t.first as usize..(t.first + t.len) as usize]);
        j.run_end(0, 0);
        let range = j.range;
        let t = j.run_take(Some(live(2)), LIVE_PERIOD_MS, false).expect("a read");
        j.feed(&[127; 64]);
        assert_eq!((j.range, j.stats().fed), (range, 0));
        j.run_begin(t, 0);
        assert_eq!(j.phase(), Phase::Decode);
        assert_eq!(j.run_take(None, 0, false), None);
        j.feed(&[127; 64]);
        assert_eq!((j.range, j.stats().fed), ([Range::new(); 2], 0));
    }

    /// `live` counts the live decodes that finished with a list, `age` the ms since the last; held
    /// decodes and Range-only reads do not count.
    #[test]
    fn live_count_and_age() {
        let rec = line(6100);
        let mut j = DecodeJob::new();
        assert_eq!(j.live_stats(5), (0, None));
        let feed = |j: &mut DecodeJob, k: Key, ms: u32| {
            let t = j.run_take(Some(k), ms, false).expect("a read");
            j.run_begin(t, 0);
            j.feed(&rec[t.first as usize..(t.first + t.len) as usize]);
            j.run_end(ms + 7, 0);
        };
        for (n, gen) in (1..5u32).enumerate() {
            feed(&mut j, key(gen, on()).with_live(true), gen * LIVE_PERIOD_MS);
            assert_eq!(
                j.live_stats(gen * LIVE_PERIOD_MS + 50),
                (n as u32, (n > 0).then_some(43)),
                "gen {gen}"
            );
        }
        let held = key(9, on());
        feed(&mut j, held, 1000);
        feed(&mut j, held, 1100);
        assert_eq!(j.phase(), Phase::Done);
        assert_eq!(j.live_stats(1200).0, 3, "held decodes do not count");
    }

    /// Samples of one bench record.
    const BENCH_N: usize = 8192;

    /// The bench record of a one-lane protocol: lane A the levels, lane B high.
    fn bench_one_lane(lv: &[bool]) -> Vec<[u16; 2]> {
        lv.iter().map(|&b| [lvl(b), lvl(true)]).collect()
    }

    /// UART 115200 8N1 at 1 MS/s (8.68 samples per bit): the 4 UART_BYTES back to back as frames of
    /// 10 bits + 12 idle bits.
    fn bench_uart() -> Vec<[u16; 2]> {
        use crate::decode::patterns as pat;
        let mut bits = vec![true; 20];
        let mut k = 0;
        while bits.len() * 868 / 100 < BENCH_N {
            bits.push(false);
            bits.extend((0..8).map(|i| pat::UART_BYTES[k % 4] >> i & 1 == 1));
            bits.push(true);
            bits.extend([true; 12]);
            k += 1;
        }
        let uart: Vec<bool> = (0..BENCH_N).map(|i| bits[i * 115_200 / 1_000_000]).collect();
        bench_one_lane(&uart)
    }

    /// CAN: the decode::patterns frames can_good, can_bad_crc, can_good, can_bad_crc (125 bits, 16
    /// samples per bit; the recorded rate = bit rate x 16, as in `cases`), idle high up to 8192
    /// samples. Returns the record and its sample rate.
    fn bench_can() -> (Vec<[u16; 2]>, u32) {
        use crate::decode::patterns::{self as pat, PATTERNS};
        let frames: Vec<&pat::Pattern> = ["can_good", "can_bad_crc", "can_good", "can_bad_crc"]
            .iter()
            .map(|n| &PATTERNS[pat::MEANINGS.iter().position(|m| m.name == *n).unwrap()])
            .collect();
        let mut can: Vec<bool> = frames
            .iter()
            .flat_map(|p| (0..p.nbits as usize * 16).map(|i| p.level(i / 16)))
            .collect();
        can.resize(BENCH_N, true);
        (bench_one_lane(&can), frames[0].bit_rate * 16)
    }

    /// I2C at 1 MS/s, 10 samples per half bit: write transfers START, 0xA0 + ACK, two data bytes +
    /// ACK, STOP, as `cases`.
    fn bench_i2c() -> Vec<[u16; 2]> {
        let mut i2c: Vec<[u16; 2]> = Vec::new();
        let mut d = 0u8;
        while i2c.len() < BENCH_N - 600 {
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
        i2c.resize(BENCH_N, [lvl(true), lvl(true)]);
        i2c
    }

    /// The best (smallest) time of many runs of `f`, until >= 60 ms of timed work.
    fn bench_best(f: &mut dyn FnMut() -> std::time::Duration) -> std::time::Duration {
        let (mut tot, mut min) = (std::time::Duration::ZERO, std::time::Duration::MAX);
        while tot < std::time::Duration::from_millis(60) {
            let t = f();
            tot += t;
            min = min.min(t);
        }
        min
    }

    /// Best time of the decode run's feed of `rec` (as `DecodeJob::feed` / `feed_pairs` get it in
    /// the fw), and the number of entries the decode made.
    fn bench_decode(k: Key, rec: &[[u16; 2]]) -> (std::time::Duration, usize) {
        use std::hint::black_box;
        use std::time::Instant;
        let chunk = crate::take::TIMING_CHUNK_POPS as usize;
        let mut entries = 0;
        let dec = bench_best(&mut || {
            let mut j = DecodeJob::new();
            // run 1 = Range (the thresholds), outside the timing
            let t = j.run_take(Some(k), 0, false).unwrap();
            j.run_begin(t, 0);
            for part in rec.chunks(chunk) {
                if t.lane == Lane::DecodePairs {
                    j.feed_pairs(part);
                } else {
                    j.feed(&part.iter().map(|p| p[t.lane.slot()]).collect::<Vec<_>>());
                }
            }
            j.run_end(0, 0);
            // run 2 = the decode read: the pops are made before the clock starts
            let t = j.run_take(Some(k), 0, false).unwrap();
            assert_eq!((t.first, t.len), (0, BENCH_N as u32));
            j.run_begin(t, 0);
            let pops: Vec<u16> = rec.iter().map(|p| p[usize::from(t.lane != Lane::Ch1)]).collect();
            let t0 = Instant::now();
            for (i, part) in rec.chunks(chunk).enumerate() {
                if t.lane == Lane::DecodePairs {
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
        (dec, entries)
    }

    /// Best time of `Timing::add` over lane A of `rec`.
    fn bench_timing(rec: &[[u16; 2]]) -> std::time::Duration {
        use crate::meas_stream::{Thresholds, Timing};
        use std::hint::black_box;
        use std::time::Instant;
        let lv = Thresholds { lo10: -80, mid: 0, hi90: 80, amp: 200, hyst: 10, fit: 12 };
        let chunk = crate::take::TIMING_CHUNK_POPS as usize;
        let pops: Vec<u16> = rec.iter().map(|p| p[0]).collect();
        bench_best(&mut || {
            let mut tm = Timing::new(lv);
            let t0 = Instant::now();
            for part in pops.chunks(chunk) {
                tm.add(&crate::meas_stream::kept_codes(black_box(part)));
            }
            let dt = t0.elapsed();
            black_box(&tm);
            dt
        })
    }

    /// Host bench (run by hand:
    /// `cargo test --release --target x86_64-unknown-linux-gnu -p scope-core bench_decode_vs_timing
    /// -- --ignored
    /// --nocapture`): per protocol the decode run's feed of an 8192-sample record through
    /// `DecodeJob::feed` / `feed_pairs` (the fw path: Range add + decoder, 512-pop pieces, the
    /// Range run and `run_end` outside the timing) against `Timing::add` of the same pops (lane A
    /// for the two-lane I2C), best of many repeats, >= 50 ms of timed work per side.
    #[test]
    #[ignore]
    fn bench_decode_vs_timing() {
        let (can, can_rate) = bench_can();
        let cases: [(&str, DecodeOptions, u32, Vec<[u16; 2]>); 3] = [
            (
                "UART",
                decode::menu::with_protocol(DecodeItem::Baud.put(on(), 7), Protocol::Uart),
                1_000_000,
                bench_uart(),
            ),
            (
                "CAN",
                decode::menu::with_protocol(DecodeItem::Baud.put(on(), 4), Protocol::Can),
                can_rate,
                can,
            ),
            ("I2C", decode::menu::with_protocol(on(), Protocol::I2c), 1_000_000, bench_i2c()),
        ];
        for (name, o, rate, rec) in cases {
            assert_eq!(rec.len(), BENCH_N);
            let k = Key::new(1, o, Window::new(Mode::Pass, 0, BENCH_N as u16), rate);
            let (dec, entries) = bench_decode(k, &rec);
            let dec_ns = dec.as_nanos() as f64 / BENCH_N as f64;
            let tim_ns = bench_timing(&rec).as_nanos() as f64 / BENCH_N as f64;
            println!(
                "BENCH {name} decode/Timing per sample = {:.2} ({dec_ns:.1} ns/{tim_ns:.1} ns), {entries} entries",
                dec_ns / tim_ns
            );
            assert!(entries > 0, "{name}: the decoder made no entry");
        }
    }
}
