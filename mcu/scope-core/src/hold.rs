//!  (RAM review): the display hold of the span frame, HOR menu page 2 F3 "Hold": Normal / Average /
//! Envelope / Persist; Mask (a pass/fail test of the running frames against a band). Pure (no bus): the
//! shadow run's finished frame (fpgamap::shadow, before `FrameUpload::finished`) goes through `Hold::apply`, which
//! updates the per-column state from it and writes the held view back into the same frame (edited in place: no frame
//! copy on the stack). Measurements keep reading the raw record; only the displayed column spans are held (lane 1 =
//! CH2, the Math or the FFT trace, as drawn).
//!
//! Storage: ONE buffer of 2 lanes x 300 words (2400 B) whose words are per-mode views of the same bytes:
//!  - Average: {top, bottom} as i16 in 1/64 row (`avg_word`), recursion weight 1/16;
//!  - Envelope / Persist: two `Span` generations {newer, older} (`gens_word`; Envelope uses the newer only = the
//!    union since the last reset);
//!  - Mask: the band per column in the newer `Span` half (`gens_word`, older half EMPTY); taken on entry
//!    from the Envelope union (Envelope fed) or else from the first frame after entry, widened by MASK_COLS columns
//!    and MASK_ROWS rows each way (`widen`). The frame is shown unchanged; every later running frame is tested;
//!  - lane 1 only, while Trend owns lane 1: the same 300 words are the raw i32 trend values (`trend_push`),
//!    oldest first; the trace is drawn from them with the statistics range (`draw_trend`).
//!
//! A mode change refills the words (`reset`; Envelope -> Mask re-views the union in place, same `Span` half), so a
//! word is only ever read in the view it was written in; switching the lane-1 owner to or from Trend refills lane 1's
//! half in place (`set_trend_owner`: no 1200 B temporary).
//!
//! Reset rules: a mode change, a Setup change (`setup_key`) and the first running record after a RUN/STOP stop
//! (RUN after STOP). Trend leaving lane 1 is no reset: lane 0's state, the Mask band and the counts stay, lane 1
//! starts empty (no band: Mask does not test it until the band is taken again; a held record shows its own lane 1);
//! another trace on lane 1 (CH2 <-> FFT, or an FFT config that draws it another way) restarts lane 1 alone the same way;
//! with Acquisition ETS on, a Trend switch in either direction restarts the bins. Mask: a Setup change leaves Mask (mode Normal, `take_mask_off` = the menu's "Mask off"); a RUN
//! after STOP keeps the band and the counts. Frozen on a held record: a STOP-held record (and a Single record
//! already fed) only shows the state, it never updates it (Mask: never counted).

use crate::chan_math::LaneOwner;

#[path = "hold_ets.rs"]
mod ets;
use crate::spans::{EMPTY, Frame, SPAN_COLS, Span, Y_BOTTOM, Y_TOP};
pub use ets::{
    ACQ_ETS, ETS_AGE, ETS_HIST, ETS_MIN_RATIO, ETS_MIN_STEP, ETS_WIDE_RATIO, EtsPhase, EtsReport,
    EtsRun, EtsState,
};

/// The HOR page 2 F3 options, index = `HoldMode as u8`.
pub const HOLD_OPTIONS: [&str; 5] = ["Normal", "Average", "Envelope", "Persist", "Mask"];

/// The Mask band's widening, columns each way (left and right).
pub const MASK_COLS: usize = 2;

/// The Mask band's widening, rows each way (up and down; clamped to Y_BOTTOM..=Y_TOP).
pub const MASK_ROWS: i32 = 5;

/// Average fixed point: 1/64 row per unit.
pub const AVG_UNIT_SHIFT: u32 = 6;

/// Average recursion weight 1/16: avg += (new - avg) / 16.
pub const AVG_WEIGHT_SHIFT: u32 = 4;

/// Persist generation length: a span younger than this is always shown, one older than twice this never.
pub const PERSIST_GEN_MS: u32 = 2000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum HoldMode {
    Normal = 0,
    Average = 1,
    Envelope = 2,
    Persist = 3,
    Mask = 4,
}

impl HoldMode {
    /// The mode of a `HOLD_OPTIONS` index (out of range = Normal).
    pub fn of(v: u8) -> HoldMode {
        match v {
            1 => HoldMode::Average,
            2 => HoldMode::Envelope,
            3 => HoldMode::Persist,
            4 => HoldMode::Mask,
            _ => HoldMode::Normal,
        }
    }
}

/// An undrawn Average column: top < bottom (as `EMPTY`).
const AVG_EMPTY: (i16, i16) = (i16::MIN, i16::MAX);

/// Average view of a word: high half = top, low half = bottom (i16, 1/64 row).
fn avg_word(w: u32) -> (i16, i16) {
    ((w >> 16) as u16 as i16, w as u16 as i16)
}

fn avg_pack(top: i16, bottom: i16) -> u32 {
    (u32::from(top as u16) << 16) | u32::from(bottom as u16)
}

/// Generations view of a word: high half = the newer generation's span, low half = the older one's.
fn gens_word(w: u32) -> (Span, Span) {
    let span = |h: u32| Span { top: (h >> 8) as u8 as i8, bottom: h as u8 as i8 };
    (span(w >> 16), span(w & 0xFFFF))
}

fn gens_pack(newer: Span, older: Span) -> u32 {
    (u32::from(newer.port_word()) << 16) | u32::from(older.port_word())
}

/// The word every column starts with after a reset (in the view of `mode`).
fn empty_word(mode: HoldMode) -> u32 {
    match mode {
        HoldMode::Average => avg_pack(AVG_EMPTY.0, AVG_EMPTY.1),
        _ => gens_pack(EMPTY, EMPTY),
    }
}

/// The smallest span covering `a` and `b` (an undrawn one adds nothing).
pub fn union(a: Span, b: Span) -> Span {
    match (a.is_empty(), b.is_empty()) {
        (true, _) => b,
        (_, true) => a,
        _ => Span { top: a.top.max(b.top), bottom: a.bottom.min(b.bottom) },
    }
}

/// One Average step in 1/64 row: avg + round((new - avg) / 16) (round half up; monotone in both, so a column's top
/// average never falls below its bottom average).
fn avg_step(avg: i16, new_row: i8) -> i16 {
    let d = (i32::from(new_row) << AVG_UNIT_SHIFT) - i32::from(avg);
    (i32::from(avg) + ((d + (1 << (AVG_WEIGHT_SHIFT - 1))) >> AVG_WEIGHT_SHIFT)) as i16
}

/// The displayed row of an Average value (round half up).
fn avg_row(avg: i16) -> i8 {
    ((i32::from(avg) + (1 << (AVG_UNIT_SHIFT - 1))) >> AVG_UNIT_SHIFT) as i8
}

/// The Trend range of "no statistics yet" (lo > hi).
const NO_RANGE: (i32, i32) = (1, 0);

/// One finished frame's record facts for `Hold::apply`.
#[derive(Clone, Copy, Debug)]
pub struct Feed {
    /// `setup_key` of the frame's setup
    pub key: u32,
    /// record generation (fw acquire::record_gen)
    pub gen: u32,
    /// RUN/STOP stopped (RecordView::stopped)
    pub stopped: bool,
    /// Single sweep: a record generation is fed once (its later runs re-take the same held record)
    pub single: bool,
    /// A held segmented record (`start::fed_once`'s segment term): every record generation is the stepped
    /// segment k, so a new generation restarts the hold and shows segment k alone, RUN/STOP-held or not.
    pub stepped: bool,
    /// model / main-loop time in ms (Persist generations)
    pub ms: u32,
    /// The owner of span lane 1 as drawn in this frame (Mask tests lane 1 only for Ch2 / Math)
    pub lane1: LaneOwner,
    /// How an FFT trace on lane 1 was drawn (`fft_view::drawn_key`), 0 = lane 1 is no FFT trace
    pub fft: u32,
}

const STOP_ON_FAIL: u8 = 1;
const STOP_WANTED: u8 = 2;

/// The hold state (`fpgamap::shadow::ShadowBufs::hold`): 2400 B of words + the tags below.
pub struct Hold {
    lane0: [u32; SPAN_COLS],
    /// Lane 1's half: hold words, or (`trend_owner`) the Trend ring as i32 bit patterns
    lane1: [u32; SPAN_COLS],
    /// Trend owns lane 1 (switching resets the half)
    trend_owner: bool,
    /// Trend points in the ring (the newest at the last column; fewer than SPAN_COLS = the left columns are empty)
    trend_len: u16,
    /// the measurement type (measure::Kind index) of the ring's points; a push of another type restarts the ring
    trend_kind: u8,
    /// the auto-scale range of the trace = the statistics (min, max) of that type; lo > hi (`NO_RANGE`) = nothing to draw; no Option: it would cost 4 B of the Hold size budget
    trend_range: (i32, i32),
    mode: HoldMode,
    /// no frame fed since the last reset: the frame passes unchanged until one is
    fresh: bool,
    /// the last frame was of a RUN/STOP-held record: the next running one is a RUN after STOP (reset)
    stopped_seen: bool,
    /// the last `apply` only showed the state (held record): a lane-1 redraw does not feed either
    frozen: bool,
    /// `setup_key` of the fed frames
    key: u32,
    /// record generation of the last fed frame (Single: fed once)
    fed_gen: u32,
    /// Persist: start of the newer generation (a multiple of PERSIST_GEN_MS after the first fed frame)
    gen_start_ms: u32,
    /// `Feed::ms` of the last fed frame (a lane-1 redraw feeds at this time)
    last_ms: u32,
    /// Mask: running frames tested / failed since Mask was entered
    mask_tested: u32,
    mask_failed: u32,
    /// A Setup change left Mask; set until `take_mask_off` (the menu's Hold still says Mask until then)
    mask_off: bool,
    /// On fail = Stop (the menu's choice, `set_on_fail_stop`) and the first failing frame asked for the stop
    /// (`take_stop` clears it; no further frame is tested meanwhile)
    /// (one byte: the Hold size budget) bit 0 = On fail Stop, bit 1 = the stop is wanted
    stop: u8,
    /// `Feed::lane1` of the last fed frame (the owner of an Envelope union's lane 1); `Trend` = lane 1 holds nothing
    /// (Trend left it or another trace took it, no frame fed since: a held record shows its own lane 1)
    lane1_fed: LaneOwner,
    /// `Feed::fft` of lane 1's held trace
    fft_fed: u32,
    /// The owner of lane 1 the Mask band was taken from (lane 1 is tested only while it still owns it); `Trend` =
    /// lane 1 has no band (Trend left it since)
    mask_lane1: LaneOwner,
    /// Acquisition ETS (hold_ets.rs): its bins are this buffer's words while the Hold mode is Normal
    ets: ets::Ets,
}

impl Default for Hold {
    fn default() -> Self {
        Self::new()
    }
}

impl Hold {
    pub const fn new() -> Self {
        Hold {
            lane0: [0; SPAN_COLS],
            lane1: [0; SPAN_COLS],
            trend_owner: false,
            trend_len: 0,
            trend_kind: 0,
            trend_range: NO_RANGE,
            mode: HoldMode::Normal,
            fresh: true,
            stopped_seen: false,
            frozen: false,
            key: 0,
            fed_gen: 0,
            gen_start_ms: 0,
            last_ms: 0,
            mask_tested: 0,
            mask_failed: 0,
            mask_off: false,
            stop: 0,
            lane1_fed: LaneOwner::Ch2,
            fft_fed: 0,
            mask_lane1: LaneOwner::Ch2,
            ets: ets::Ets::new(),
        }
    }

    /// `Hold::new()` written in place at `p` (fpgamap ShadowBufs::init): the 2 x 1200 B lanes are zeroed in place and
    /// the other fields written one by one, so no 2.4 KB temporary lands on the caller's stack (the
    /// value write made fw init_bufs a 2400 B frame, stack_frames limit 1024 B).
    ///
    /// # Safety
    /// `p` is valid for writes and aligned for `Hold`; afterwards it holds a `Hold` equal to `Hold::new()`.
    pub unsafe fn init(p: *mut Self) {
        use core::ptr::addr_of_mut;
        // Values written as literals, not read from `const { Hold::new() }`: that const put a 2.4 KB mostly-zero
        // image of Hold in flash (gate: +3 KB in .text_fmt_slow). `init_fields_exhaustive` below fails to
        // build when a field is added; `init_matches_new` checks the values against `new()`.
        // SAFETY: the caller's `p`; each field place is written once.
        unsafe {
            addr_of_mut!((*p).lane0).write_bytes(0, 1);
            addr_of_mut!((*p).lane1).write_bytes(0, 1);
            addr_of_mut!((*p).trend_owner).write(false);
            addr_of_mut!((*p).trend_len).write(0);
            addr_of_mut!((*p).trend_kind).write(0);
            addr_of_mut!((*p).trend_range).write(NO_RANGE);
            addr_of_mut!((*p).mode).write(HoldMode::Normal);
            addr_of_mut!((*p).fresh).write(true);
            addr_of_mut!((*p).stopped_seen).write(false);
            addr_of_mut!((*p).frozen).write(false);
            addr_of_mut!((*p).key).write(0);
            addr_of_mut!((*p).fed_gen).write(0);
            addr_of_mut!((*p).gen_start_ms).write(0);
            addr_of_mut!((*p).last_ms).write(0);
            addr_of_mut!((*p).mask_tested).write(0);
            addr_of_mut!((*p).mask_failed).write(0);
            addr_of_mut!((*p).mask_off).write(false);
            addr_of_mut!((*p).stop).write(0);
            addr_of_mut!((*p).lane1_fed).write(LaneOwner::Ch2);
            addr_of_mut!((*p).fft_fed).write(0);
            addr_of_mut!((*p).mask_lane1).write(LaneOwner::Ch2);
            addr_of_mut!((*p).ets).write(ets::Ets::new());
        }
    }

    /// Build-time guard of `init` (never called): an added `Hold` field fails this exhaustive pattern until `init` writes it.
    #[allow(dead_code)]
    fn init_fields_exhaustive(h: &Self) {
        let Hold {
            lane0: _,
            lane1: _,
            trend_owner: _,
            trend_len: _,
            trend_kind: _,
            trend_range: _,
            mode: _,
            fresh: _,
            stopped_seen: _,
            frozen: _,
            key: _,
            fed_gen: _,
            gen_start_ms: _,
            last_ms: _,
            mask_tested: _,
            mask_failed: _,
            mask_off: _,
            stop: _,
            lane1_fed: _,
            fft_fed: _,
            mask_lane1: _,
            ets: _,
        } = h;
    }

    pub fn mode(&self) -> HoldMode {
        self.mode
    }

    /// The menu's mode (every shadow start): a change resets the state. entering Mask zeroes the counts and
    /// takes the band from the Envelope union (Envelope fed: in place, the union's setup key kept), else from the
    /// next fed frame (`apply`); while a Setup change's "Mask off" is not taken, Mask is not entered again.
    pub fn set_mode(&mut self, mode: HoldMode) {
        if mode == self.mode || (mode == HoldMode::Mask && self.mask_off) {
            return;
        }
        let from_envelope = self.mode == HoldMode::Envelope && !self.fresh;
        self.mode = mode;
        if mode == HoldMode::Mask {
            (self.mask_tested, self.mask_failed) = (0, 0);
            self.stop &= !STOP_WANTED;
            if from_envelope {
                self.frozen = false;
                self.mask_lane1 = self.lane1_fed;
                self.for_hold_lanes(|_, words| widen(words));
                return;
            }
        }
        self.reset();
    }

    /// A Setup change left Mask (the mode is Normal now): true once, then the menu's Hold goes Normal with
    /// the note "Mask off" (fw pass_measure).
    pub fn take_mask_off(&mut self) -> bool {
        core::mem::take(&mut self.mask_off)
    }

    /// On fail = Stop (every shadow start / measure tick from the menu).
    pub fn set_on_fail_stop(&mut self, stop: bool) {
        self.stop = (self.stop & !STOP_ON_FAIL) | if stop { STOP_ON_FAIL } else { 0 };
    }

    /// The first failing frame under On fail = Stop asked for the RUN/STOP stop: true once.
    pub fn take_stop(&mut self) -> bool {
        let wanted = self.stop & STOP_WANTED != 0;
        self.stop &= !STOP_WANTED;
        wanted
    }

    /// The lane whose Mask band is drawn as the REF R4 trace: lane 0 (CH1) when it has a band column, else
    /// lane 1; None = no band yet (not in Mask, or the first frame not fed).
    pub fn mask_ref_lane(&self) -> Option<usize> {
        (0..2).find(|&l| (0..SPAN_COLS).any(|c| self.mask_band(l, c).is_some()))
    }

    /// Running frames (tested, failed) since Mask was entered (kept after Mask is left).
    pub fn mask_counts(&self) -> (u32, u32) {
        (self.mask_tested, self.mask_failed)
    }

    /// The Mask band of lane `lane` at column `col` (None = not in Mask, no band yet, lane 1 owned by Trend,
    /// or an empty band column: any drawn span there fails).
    pub fn mask_band(&self, lane: usize, col: usize) -> Option<Span> {
        if self.mode != HoldMode::Mask || self.fresh {
            return None;
        }
        let w = self.words(lane)?[col];
        Some(gens_word(w).0).filter(|s| !s.is_empty())
    }

    /// Drops the held state: the next fed frame starts it.
    pub fn reset(&mut self) {
        self.fresh = true;
        self.frozen = false;
        let w = empty_word(self.mode);
        self.for_hold_lanes(|_, words| words.fill(w));
        if self.ets_state() != EtsState::Off {
            self.ets_restart();
        }
    }

    /// The hold words of lane `lane` (None = lane 1 while Trend owns it: its words are the Trend ring).
    fn words(&self, lane: usize) -> Option<&[u32; SPAN_COLS]> {
        match lane {
            0 => Some(&self.lane0),
            _ if !self.trend_owner => Some(&self.lane1),
            _ => None,
        }
    }

    /// `f(lane, words)` on lane 0's hold words, and on lane 1's unless Trend owns it (the one rule: Trend's lane is not
    /// the hold's).
    fn for_hold_lanes(&mut self, mut f: impl FnMut(usize, &mut [u32; SPAN_COLS])) {
        f(0, &mut self.lane0);
        if !self.trend_owner {
            f(1, &mut self.lane1);
        }
    }

    /// Trend owns lane 1.
    pub fn trend_owner(&self) -> bool {
        self.trend_owner
    }

    /// Trend takes (`on`) or leaves lane 1; a switch resets that half IN PLACE (an empty ring / empty hold
    /// words): the half is one `[u32; 300]` whose words are read in the owner's view, so no 1200 B value is built
    /// (a `Lane1::Trend([0; 300])` assignment can put such a temporary on the stack; fw limit 1024 B per frame).
    pub fn set_trend_owner(&mut self, on: bool) {
        if on == self.trend_owner {
            return;
        }
        self.trend_owner = on;
        self.trend_len = 0;
        self.trend_range = NO_RANGE;
        if on {
            self.lane1.fill(0);
            if self.ets_state() != EtsState::Off {
                self.reset();
            }
            return;
        }
        // Leaving: lane 0's held state, the Mask band and the counts stay; lane 1 starts empty in
        // the mode's own empty word, and holds no band or fed owner (`Trend` = nothing fed: Mask
        // does not test it (`mask_lane1`), a held record shows lane 1 as drawn (`lane1_fed`)) until
        // a band / frame is taken.
        self.lane1.fill(empty_word(self.mode));
        (self.lane1_fed, self.mask_lane1) = (LaneOwner::Trend, LaneOwner::Trend);
        if self.ets_state() != EtsState::Off {
            self.ets_restart();
        }
    }

    /// One finished run's value of measurement type `kind` (already clamped to i32) enters the ring as its
    /// newest point (the ring scrolls left). A different type restarts the ring (its old points are another unit);
    /// `restart` (the statistics were reset: Setup / Source change, Clear all) starts it as well.
    pub fn trend_push(&mut self, kind: u8, value: i32, restart: bool) {
        if !self.trend_owner {
            return;
        }
        if restart || kind != self.trend_kind {
            self.trend_kind = kind;
            self.trend_len = 0;
        }
        self.lane1.copy_within(1.., 0);
        self.lane1[SPAN_COLS - 1] = value as u32;
        self.trend_len = (self.trend_len + 1).min(SPAN_COLS as u16);
    }

    /// The trace's auto-scale range = the statistics (min, max) of the trend type (None = no statistics yet).
    pub fn set_trend_range(&mut self, range: Option<(i32, i32)>) {
        self.trend_range = range.unwrap_or(NO_RANGE);
    }

    /// The ring's points, oldest first (tests / console).
    pub fn trend_points(&self) -> impl Iterator<Item = i32> + '_ {
        self.lane1[SPAN_COLS - self.trend_len as usize..].iter().map(|&w| w as i32)
    }

    /// Draws the Trend trace into `lane` (lane 1 of the finished frame), all 300 columns from the raw ring
    /// every time (a range change rescales the whole trace). Column c shows its point as one row; from the second
    /// point on the span also reaches the previous column's row (a step is one tall column, a ramp stays monotone).
    /// Columns without a point stay undrawn. No range = nothing drawn.
    pub fn draw_trend(&self, lane: &mut [Span; SPAN_COLS]) {
        lane.fill(EMPTY);
        let (lo, hi) = self.trend_range;
        if lo > hi {
            return;
        }
        let first = SPAN_COLS - self.trend_len as usize;
        let mut prev: Option<i8> = None;
        for (col, out) in lane.iter_mut().enumerate().skip(first) {
            let row = trend_row(self.lane1[col] as i32, lo, hi);
            let from = prev.unwrap_or(row);
            *out = Span { top: row.max(from), bottom: row.min(from) };
            prev = Some(row);
        }
    }

    /// The held column of lane `lane` (None = not drawn by the hold: Normal, nothing fed, Trend lane, undrawn column).
    pub fn column(&self, lane: usize, col: usize) -> Option<Span> {
        if matches!(self.mode, HoldMode::Normal | HoldMode::Mask) || self.fresh {
            return None;
        }
        let w = self.words(lane)?[col];
        Some(view(self.mode, w)).filter(|s| !s.is_empty())
    }

    /// The hold over a finished frame: reset rules, then (not frozen) the frame updates the state, then the frame
    /// becomes the held view. Normal: the frame is unchanged.
    pub fn apply(&mut self, frame: &mut Frame, feed: Feed) {
        if self.mode == HoldMode::Normal {
            return;
        }
        if self.mode == HoldMode::Mask {
            self.mask_apply(frame, feed);
            return;
        }
        if feed.key != self.key {
            self.key = feed.key;
            self.reset();
        }
        if feed.stopped {
            self.stopped_seen = true;
        } else if self.stopped_seen {
            // RUN after STOP: a new acquisition
            self.stopped_seen = false;
            self.reset();
        }
        // A stepped segment (a new generation of a held segmented record) replaces the held picture, so
        // Persist / Envelope show segment k alone, not the picture frozen at the stop or the overlay of the steps.
        if feed.stepped && !self.fresh && feed.gen != self.fed_gen {
            self.reset();
        }
        // A STOP-held record is the last running record (already fed), and a Single record is the
        // same record for all runs of its generation; so neither feeds again. A held segmented
        // record feeds each generation (stepped segment) once, stopped or not.
        // HYPOTHESIS: the STOP-held record is the last fed one; a band that changes at STOP shows
        // it wrong.
        self.frozen = if feed.stepped {
            !self.fresh && feed.gen == self.fed_gen
        } else {
            feed.stopped || (feed.single && !self.fresh && feed.gen == self.fed_gen)
        };
        self.own_lane1(feed.lane1, feed.fft);
        if !self.frozen {
            self.roll(feed.ms);
            let mode = self.mode;
            self.for_hold_lanes(|lane, words| feed_lane(mode, words, &frame[lane]));
            self.fresh = false;
            self.fed_gen = feed.gen;
            self.last_ms = feed.ms;
            self.lane1_fed = feed.lane1;
        }
        if !self.fresh {
            self.show_lane(0, &mut frame[0]);
            self.show_lane(1, &mut frame[1]);
        }
    }

    /// Lane 1 is drawn as another trace than the held one (another owner, or the FFT trace drawn another way): its
    /// state starts empty, also while frozen (a held record then shows its own lane 1). Lane 0 keeps its state; the Trend
    /// ring is not the hold's.
    fn own_lane1(&mut self, owner: LaneOwner, fft: u32) {
        if !self.trend_owner && (owner, fft) != (self.lane1_fed, self.fft_fed) {
            self.lane1.fill(empty_word(self.mode));
            (self.lane1_fed, self.fft_fed) = (LaneOwner::Trend, fft);
        }
    }

    /// Lane 1 of the finished frame was redrawn as the FFT trace (deferred FFT publish; `fft` = `Feed::fft`): fed as a new
    /// displayed lane (at the last fed time) unless the state is frozen, then shown.
    pub fn redraw_lane1(&mut self, lane: &mut [Span; SPAN_COLS], fft: u32) {
        if matches!(self.mode, HoldMode::Normal | HoldMode::Mask) || self.fresh {
            return;
        }
        self.own_lane1(LaneOwner::Fft, fft);
        if !self.frozen && !self.trend_owner {
            feed_lane(self.mode, &mut self.lane1, lane);
            self.lane1_fed = LaneOwner::Fft;
        }
        self.show_lane(1, lane);
    }

    /// Mask over a finished frame (shown unchanged). No band yet: the frame becomes the band (not counted, its
    /// setup key adopted). Else a Setup change leaves Mask; a held record (STOP-held, a Single record already fed)
    /// is not counted; a running frame is tested: lane 0 always, lane 1 while it is owned by Ch2 or Math and by the
    /// owner the band was taken from (not while Trend owns lane 1: its half is the ring). Fail = any drawn column span
    /// outside its band column (an empty band column = any drawn span fails); undrawn columns are ignored.
    fn mask_apply(&mut self, frame: &Frame, feed: Feed) {
        if self.fresh {
            self.key = feed.key;
            self.stopped_seen = feed.stopped;
            (self.fresh, self.fed_gen, self.mask_lane1) = (false, feed.gen, feed.lane1);
            let span_word = |s: &Span| gens_pack(*s, EMPTY);
            self.for_hold_lanes(|lane, words| {
                for (w, s) in words.iter_mut().zip(frame[lane].iter()) {
                    *w = span_word(s);
                }
                widen(words);
            });
            return;
        }
        if feed.key != self.key {
            self.mode = HoldMode::Normal;
            self.mask_off = true;
            self.reset();
            return;
        }
        let held = feed.stopped || (feed.single && feed.gen == self.fed_gen);
        self.stopped_seen = feed.stopped;
        if held {
            return;
        }
        if self.stop & STOP_WANTED != 0 {
            return; // the stop is on its way: the first failing record stays the last tested
        }
        self.fed_gen = feed.gen;
        let lane1_owner =
            matches!(feed.lane1, LaneOwner::Ch2 | LaneOwner::Math) && feed.lane1 == self.mask_lane1;
        let lane1 = !self.trend_owner && lane1_owner;
        let fail =
            lane_fails(&self.lane0, &frame[0]) || (lane1 && lane_fails(&self.lane1, &frame[1]));
        self.mask_tested = self.mask_tested.wrapping_add(1);
        self.mask_failed = self.mask_failed.wrapping_add(u32::from(fail));
        if fail && self.stop & STOP_ON_FAIL != 0 {
            self.stop |= STOP_WANTED;
        }
    }

    /// Persist: the newer generation becomes the older one every PERSIST_GEN_MS; two generations old = dropped.
    fn roll(&mut self, ms: u32) {
        if self.mode != HoldMode::Persist {
            return;
        }
        if self.fresh {
            self.gen_start_ms = ms;
            return;
        }
        let age = ms.wrapping_sub(self.gen_start_ms);
        if age < PERSIST_GEN_MS {
            return;
        }
        let both = age >= 2 * PERSIST_GEN_MS;
        self.gen_start_ms = self.gen_start_ms.wrapping_add(if both {
            age - age % PERSIST_GEN_MS
        } else {
            PERSIST_GEN_MS
        });
        let age_words = |words: &mut [u32; SPAN_COLS]| {
            for w in words.iter_mut() {
                *w = if both { gens_pack(EMPTY, EMPTY) } else { gens_pack(EMPTY, gens_word(*w).0) };
            }
        };
        self.for_hold_lanes(|_, words| age_words(words));
    }

    /// The held view into `out` (lane `lane`); a Trend lane is left as drawn.
    fn show_lane(&self, lane: usize, out: &mut [Span; SPAN_COLS]) {
        let Some(words) = self.words(lane) else { return };
        if lane == 1 && self.lane1_fed == LaneOwner::Trend {
            return; // lane 1 holds nothing yet (`lane1_fed`): the held record's trace stays as drawn
        }
        for (o, &w) in out.iter_mut().zip(words.iter()) {
            *o = view(self.mode, w);
        }
    }
}

/// The trace rows of the Trend lane (inside the frame's Y_BOTTOM..=Y_TOP, leaving the label rows' margin).
pub const TREND_ROW_LOW: i32 = -90;
pub const TREND_ROW_HIGH: i32 = 90;

/// The row of `v` on the scale lo..=hi (a value outside is clamped; lo == hi = the middle row 0).
pub fn trend_row(v: i32, lo: i32, hi: i32) -> i8 {
    if hi <= lo {
        return 0;
    }
    let (v, span) = (i64::from(v.clamp(lo, hi)) - i64::from(lo), i64::from(hi) - i64::from(lo));
    let rows = i64::from(TREND_ROW_HIGH - TREND_ROW_LOW);
    (i64::from(TREND_ROW_LOW) + (v * rows + span / 2) / span) as i8
}

/// The displayed span of a word in the view of `mode` (not Normal).
fn view(mode: HoldMode, w: u32) -> Span {
    match mode {
        HoldMode::Average => {
            let (top, bottom) = avg_word(w);
            if top < bottom {
                return EMPTY;
            }
            Span { top: avg_row(top), bottom: avg_row(bottom) }
        }
        HoldMode::Persist => {
            let (newer, older) = gens_word(w);
            union(newer, older)
        }
        _ => gens_word(w).0,
    }
}

/// The band words from the source spans in their newer halves, in place: column c = the union of the source
/// columns c-MASK_COLS..=c+MASK_COLS (inside the screen), grown by MASK_ROWS rows each way inside Y_BOTTOM..=Y_TOP; no
/// drawn source column in reach = an empty band column. The source columns already overwritten are kept in `behind`
/// (no 1200 B copy).
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
fn widen(words: &mut [u32; SPAN_COLS]) {
    let src = |w: u32| gens_word(w).0;
    let mut behind = [EMPTY; MASK_COLS]; // source columns c-MASK_COLS..c, oldest first
    for c in 0..SPAN_COLS {
        let cur = src(words[c]);
        let mut u = behind.iter().fold(cur, |u, s| union(u, *s));
        for w in &words[c + 1..(c + 1 + MASK_COLS).min(SPAN_COLS)] {
            u = union(u, src(*w));
        }
        let band = if u.is_empty() {
            EMPTY
        } else {
            let grow = |row: i8, by: i32| (i32::from(row) + by).clamp(Y_BOTTOM, Y_TOP) as i8;
            Span { top: grow(u.top, MASK_ROWS), bottom: grow(u.bottom, -MASK_ROWS) }
        };
        words[c] = gens_pack(band, EMPTY);
        behind.copy_within(1.., 0);
        behind[MASK_COLS - 1] = cur;
    }
}

/// A drawn span of `lane` outside its band column (`widen` words).
fn lane_fails(band: &[u32; SPAN_COLS], lane: &[Span; SPAN_COLS]) -> bool {
    band.iter().zip(lane.iter()).any(|(&w, s)| {
        let b = gens_word(w).0;
        !s.is_empty() && (b.is_empty() || s.top > b.top || s.bottom < b.bottom)
    })
}

/// One drawn lane into its words. Average: an undrawn input column clears the column, an undrawn average starts
/// from the input; Envelope / Persist: the input joins the newer generation.
fn feed_lane(mode: HoldMode, words: &mut [u32; SPAN_COLS], lane: &[Span; SPAN_COLS]) {
    for (w, s) in words.iter_mut().zip(lane.iter()) {
        *w = match mode {
            HoldMode::Average => {
                let (top, bottom) = avg_word(*w);
                if s.is_empty() {
                    avg_pack(AVG_EMPTY.0, AVG_EMPTY.1)
                } else if top < bottom {
                    avg_pack(
                        i16::from(s.top) << AVG_UNIT_SHIFT,
                        i16::from(s.bottom) << AVG_UNIT_SHIFT,
                    )
                } else {
                    avg_pack(avg_step(top, s.top), avg_step(bottom, s.bottom))
                }
            }
            _ => {
                let (newer, older) = gens_word(*w);
                gens_pack(union(newer, *s), older)
            }
        };
    }
}

/// A fingerprint of `s` for the Setup-change reset: FNV-1a over its derived `Hash` with `rec_split`
/// cleared (STOP sets the held split, which is not a user change); an integer (a field, an enum
/// discriminant, a length) is one FNV step of its value as a word (u64: two), not one per byte (a
/// step per byte of each discriminant's 4 bytes grows the code). Each step is a bijection of the
/// state, so a change of one field always changes the key. No formatting code (the memory.x cold
/// list keeps core::fmt out of fast flash).
/// HYPOTHESIS: no 32-bit collision between two successive setups; a Setup change that misses its
/// reset shows it wrong.
#[cfg_attr(target_os = "none", optimize(size))] // once per finished frame / ETS record; size over speed
pub fn setup_key(s: &crate::start::Setup) -> u32 {
    use core::hash::{Hash, Hasher};
    struct Fnv(u32);
    impl Fnv {
        fn word(&mut self, v: u32) {
            self.0 = (self.0 ^ v).wrapping_mul(0x0100_0193);
        }
    }
    impl Hasher for Fnv {
        fn write(&mut self, bytes: &[u8]) {
            for &b in bytes {
                self.word(u32::from(b));
            }
        }
        fn write_u8(&mut self, i: u8) {
            self.word(u32::from(i));
        }
        fn write_u16(&mut self, i: u16) {
            self.word(u32::from(i));
        }
        fn write_u32(&mut self, i: u32) {
            self.word(i);
        }
        fn write_u64(&mut self, i: u64) {
            self.word(i as u32);
            self.word((i >> 32) as u32);
        }
        // discriminants (isize) and lengths: < 2^32 (the host's upper half is not hashed)
        fn write_usize(&mut self, i: usize) {
            self.word(i as u32);
        }
        fn finish(&self) -> u64 {
            u64::from(self.0)
        }
    }
    let mut h = Fnv(0x811C_9DC5);
    crate::start::Setup { rec_split: crate::start::RecSplit::NONE, ..*s }.hash(&mut h);
    h.0
}

#[cfg(test)]
#[path = "hold_tests.rs"]
mod tests;

/// The raw statistics number of measurement type `kind` (measure::raw: uV / ps / mHz) as a Trend
/// ring value (i32): levels stay uV, frequencies are Hz and times ns (rounded), so the ring spans
/// +-2147 V, 2.1 GHz and 2.1 s; beyond that it saturates.
/// HYPOTHESIS: the Trend trace needs no resolution below 1 Hz / 1 ns; a signal below ~1 Hz drawing
/// as steps of 1 Hz shows it wrong (the labels show the statistics' exact values).
pub fn trend_scaled(kind: usize, raw: i64) -> i32 {
    let v = match kind {
        0 | 1 | 8..=11 => (raw.saturating_add(500) / 1000).max(0),
        // Delay: ps -> ns, signed
        14 => raw / 1000,
        _ => raw,
    };
    v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}
