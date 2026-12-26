//!  (RAM review): the display hold of the span frame, HOR menu page 2 F3 "Hold": Normal / Average /
//! Envelope / Persist; Mask (a pass/fail test of the running frames against a band). Pure (no bus): the
//! take run's finished frame (fpgamap::take_run, before `FrameUpload::finished`) goes through
//! `Hold::apply`, which updates the per-column state from it and writes the held view back into the
//! same frame (edited in place: no frame copy on the stack). Measurements keep reading the raw
//! record; only the displayed column spans are held (lane 1 = CH2, the Math or the FFT trace, as
//! drawn).
//!
//! Storage: ONE buffer of 2 lanes x 300 words (2400 B) whose words are per-mode views of the same bytes:
//!  - Average: {top, bottom} as i16 in 1/64 row (`avg_word`), recursion weight 1/16;
//!  - Envelope / Persist: two `Span` generations {newer, older} (`gens_word`; Envelope uses the newer only = the
//!    union since the last reset);
//!  - Mask: the band per column in the newer `Span` half (`gens_word`, older half EMPTY); taken on entry
//!    from the Envelope union (Envelope fed) or else from the first frame after entry, widened by MASK_COLS columns
//!    and MASK_ROWS rows each way (`widen`). The frame is shown unchanged; every later running frame is tested;
//!  - lane 1 only, while Trend is on: the same 300 words are the raw i32 trend values (`trend_push`),
//!    a ring; the trace is drawn from them with the statistics range (`draw_trend`).
//!
//! A mode change refills the words (`reset`; Envelope -> Mask re-views the union in place, same `Span` half), so a
//! word is only ever read in the view it was written in; switching the lane-1 owner to or from Trend refills lane 1's
//! half in place (`set_trend_owner`: no 1200 B temporary).
//!
//! Reset rules: a mode change, a Setup change (`Hold::adopt`) and the first running record after a RUN/STOP stop
//! (RUN after STOP). Trend leaving lane 1 is no reset: lane 0's state, the Mask band and the counts stay, lane 1
//! starts empty (no band: Mask takes it from the next running frame that feeds lane 1 and tests it
//! from the frame after; a held record shows its own lane 1);
//! another trace on lane 1 (CH2 <-> FFT, an FFT config that draws it another way, or an FFT of
//! another Math choice) restarts lane 1 alone (empty, `own_lane1`) in Average / Envelope /
//! Persist; Mask keeps lane 1's band: a band taken while the FFT view drew lane 1 is replaced
//! the way Trend's is (the first running Ch2 / Math frame gives it, the next is tested), a
//! Ch2 / Math band stays, lane 1 untested while another owner draws it;
//! with Acquisition ETS on, a Trend switch in either direction restarts the bins. Mask: a Setup change leaves Mask (mode Normal, `take_mask_off` = the menu's "Mask off"); a RUN
//! after STOP keeps the band and the counts. Frozen on a held record: a STOP-held record (and a Single record
//! already fed, a stepped segment) only shows the state, it never updates it (Mask: never counted,
//! never asks for a stop).

use crate::measure::Kind;
use crate::setup::Setup;
use crate::spans::LaneOwner;

#[path = "hold_ets.rs"]
mod ets;
use crate::spans::{EMPTY, Frame, SPAN_COLS, Span, Y_BOTTOM, Y_TOP};
pub use ets::{
    ACQ_ETS, ETS_AGE, ETS_HIST, ETS_MIN_RATIO, ETS_MIN_STEP, ETS_WIDE_RATIO, EtsPhase, EtsReport,
    EtsRun, EtsSrc, EtsState,
};

mod cold;
use cold::widen;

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
pub struct Feed<'a> {
    /// the setup of the frame's record
    pub setup: &'a Setup,
    /// record generation (fw acquire::record_gen)
    pub gen: u32,
    /// RUN/STOP stopped (RecordView::stopped)
    pub stopped: bool,
    /// Single sweep: a record generation is fed once (its later runs re-take the same held record)
    pub single: bool,
    /// A held segmented record (`setup::fed_once`'s segment term): every record generation is the stepped
    /// segment k, so a new generation restarts the hold and shows segment k alone, RUN/STOP-held or not.
    pub stepped: bool,
    /// model / main-loop time in ms (Persist generations)
    pub ms: u32,
    /// The owner of span lane 1 as drawn in this frame (Mask tests lane 1 only for Ch2 / Math)
    pub lane1: LaneOwner,
    /// How an FFT trace on lane 1 was drawn (`fft_view::drawn_key`), 0 = lane 1 is no FFT trace
    pub fft: u32,
}

/// What lane 1's 300 words are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lane1Words {
    /// the lane's hold words (Normal, Persist, Envelope, Mask, ETS bins)
    Hold,
    /// the Trend ring (`trend_push`)
    Trend,
}

/// Everything of `Hold` but the words: small, so `Hold::init` writes it as one value.
#[derive(Debug)]
struct Tags {
    /// What lane 1's words are (switching resets the half)
    lane1_words: Lane1Words,
    /// Trend points in the ring (the newest at the last column; fewer than SPAN_COLS = the left columns are empty)
    trend_len: u16,
    /// the ring word of column 0 (< SPAN_COLS): a push writes there and moves it one on
    trend_head: u16,
    /// the measurement type (measure::Kind index) of the ring's points; a push of another type restarts the ring
    trend_kind: u8,
    /// `Stats::resets` as of the last `trend_follow_resets`: another count = the statistics were
    /// reset since
    trend_resets: u8,
    /// the auto-scale range of the trace = the statistics (min, max) of that type; lo > hi (`NO_RANGE`) = nothing to draw; no Option: it would cost 4 B of the Hold size budget
    trend_range: (i32, i32),
    mode: HoldMode,
    /// no frame fed since the last reset: the frame passes unchanged until one is
    fresh: bool,
    /// the last frame was of a RUN/STOP-held record: the next running one is a RUN after STOP (reset)
    stopped_seen: bool,
    /// the last `apply` only showed the state (held record): a lane-1 redraw does not feed either
    frozen: bool,
    /// the setup of the fed frames without its held split (`Hold::adopt`); None = no frame yet
    setup: Option<Setup>,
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
    /// On fail = Stop (the menu's choice, `set_on_fail_stop`)
    stop_on_fail: bool,
    /// The first failing frame under On fail = Stop asked for the RUN/STOP stop; no further frame is
    /// tested until `take_stop` clears it
    stop_wanted: bool,
    /// `Feed::lane1` of the last fed frame (the owner of an Envelope union's lane 1); `Trend` = lane 1 holds nothing
    /// (Trend left it or another trace took it, no frame fed since: a held record shows its own lane 1)
    lane1_fed: LaneOwner,
    /// `Feed::fft` of lane 1's held trace
    fft_fed: u32,
    /// The FFT trace took a spectrum since lane 1 was fed (`Hold::new_spectrum`)
    spectrum_new: bool,
    /// The owner of lane 1 the Mask band was taken from (lane 1 is tested only while it still owns it); `Trend` =
    /// lane 1 has no band (Trend left it since)
    mask_lane1: LaneOwner,
}

impl Tags {
    const fn new() -> Self {
        Tags {
            lane1_words: Lane1Words::Hold,
            trend_len: 0,
            trend_head: 0,
            trend_kind: 0,
            trend_resets: 0,
            trend_range: NO_RANGE,
            mode: HoldMode::Normal,
            fresh: true,
            stopped_seen: false,
            frozen: false,
            setup: None,
            fed_gen: 0,
            gen_start_ms: 0,
            last_ms: 0,
            mask_tested: 0,
            mask_failed: 0,
            mask_off: false,
            stop_on_fail: false,
            stop_wanted: false,
            lane1_fed: LaneOwner::Ch2,
            fft_fed: 0,
            spectrum_new: false,
            mask_lane1: LaneOwner::Ch2,
        }
    }
}

/// The running frames of Hold = Mask.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MaskCounts {
    pub tested: u32,
    /// Of `tested`: outside the band.
    pub failed: u32,
}

/// The hold state (`fpgamap::take_run::TakeRunBufs::hold`): 2400 B of words + the tags below.
pub struct Hold {
    lane0: [u32; SPAN_COLS],
    /// Lane 1's half: hold words, or (`Lane1Words::Trend`) the Trend ring as i32 bit patterns
    lane1: [u32; SPAN_COLS],
    tags: Tags,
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
            tags: Tags::new(),
            ets: ets::Ets::new(),
        }
    }

    /// `Hold::new()` written in place at `p` (fpgamap TakeRunBufs::init): the 2 x 1200 B lanes are
    /// zeroed in place and the other fields written one by one, so no 2.4 KB temporary lands on the
    /// caller's stack (the value write made fw init_bufs a 2400 B frame, stack_frames limit 1024
    /// B).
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
            addr_of_mut!((*p).tags).write(Tags::new());
            addr_of_mut!((*p).ets).write(ets::Ets::new());
        }
    }

    #[expect(
        dead_code,
        reason = "never called: its destructuring fails to compile when a field is added"
    )]
    fn init_fields_exhaustive(h: &Self) {
        let Hold { lane0: _, lane1: _, tags: _, ets: _ } = h;
    }

    pub fn mode(&self) -> HoldMode {
        self.tags.mode
    }

    /// The menu's mode (every take-run start): a change resets the state. entering Mask zeroes the
    /// counts and takes the band from the Envelope union (Envelope fed: in place, the union's setup
    /// key kept), else from the next fed frame (`apply`); while a Setup change's "Mask off" is not
    /// taken, Mask is not entered again.
    pub fn set_mode(&mut self, mode: HoldMode) {
        if mode == self.tags.mode || (mode == HoldMode::Mask && self.tags.mask_off) {
            return;
        }
        let from_envelope = self.tags.mode == HoldMode::Envelope && !self.tags.fresh;
        self.tags.mode = mode;
        if mode == HoldMode::Mask {
            (self.tags.mask_tested, self.tags.mask_failed) = (0, 0);
            self.tags.stop_wanted = false;
            if from_envelope {
                self.tags.frozen = false;
                self.tags.mask_lane1 = self.tags.lane1_fed;
                self.for_hold_lanes(|_, words| widen(words));
                return;
            }
        }
        self.reset();
    }

    /// A Setup change left Mask (the mode is Normal now): true once, then the menu's Hold goes Normal with
    /// the note "Mask off" (fw pass_measure).
    pub fn take_mask_off(&mut self) -> bool {
        core::mem::take(&mut self.tags.mask_off)
    }

    /// On fail = Stop (every take-run start / measure tick from the menu).
    pub fn set_on_fail_stop(&mut self, stop: bool) {
        self.tags.stop_on_fail = stop;
    }

    /// The first failing frame under On fail = Stop asked for the RUN/STOP stop: true once.
    pub fn take_stop(&mut self) -> bool {
        core::mem::take(&mut self.tags.stop_wanted)
    }

    /// The lane whose Mask band is drawn as the REF R4 trace: lane 0 (CH1) when it has a band column, else
    /// lane 1; None = no band yet (not in Mask, or the first frame not fed).
    pub fn mask_ref_lane(&self) -> Option<usize> {
        (0..2).find(|&l| (0..SPAN_COLS).any(|c| self.mask_band(l, c).is_some()))
    }

    /// The counts since Mask was entered (kept after Mask is left).
    pub fn mask_counts(&self) -> MaskCounts {
        MaskCounts { tested: self.tags.mask_tested, failed: self.tags.mask_failed }
    }

    /// The Mask band of lane `lane` at column `col` (None = not in Mask, no band yet, lane 1 owned by Trend,
    /// or an empty band column: any drawn span there fails).
    pub fn mask_band(&self, lane: usize, col: usize) -> Option<Span> {
        if self.tags.mode != HoldMode::Mask || self.tags.fresh {
            return None;
        }
        let w = self.words(lane)?[col];
        Some(gens_word(w).0).filter(|s| !s.is_empty())
    }

    /// Drops the held state: the next fed frame starts it.
    pub fn reset(&mut self) {
        self.tags.fresh = true;
        self.tags.frozen = false;
        let w = empty_word(self.tags.mode);
        self.for_hold_lanes(|_, words| words.fill(w));
        if self.ets_state() != EtsState::Off {
            self.ets_restart();
        }
    }

    /// The hold words of lane `lane` (None = lane 1 while Trend owns it: its words are the Trend ring).
    fn words(&self, lane: usize) -> Option<&[u32; SPAN_COLS]> {
        match lane {
            0 => Some(&self.lane0),
            _ if self.tags.lane1_words == Lane1Words::Hold => Some(&self.lane1),
            _ => None,
        }
    }

    /// `words` for writing.
    fn words_mut(&mut self, lane: usize) -> Option<&mut [u32; SPAN_COLS]> {
        match lane {
            0 => Some(&mut self.lane0),
            _ if self.tags.lane1_words == Lane1Words::Hold => Some(&mut self.lane1),
            _ => None,
        }
    }

    /// `f(lane, words)` on lane 0's hold words, and on lane 1's unless Trend owns it (the one rule: Trend's lane is not
    /// the hold's).
    fn for_hold_lanes(&mut self, mut f: impl FnMut(usize, &mut [u32; SPAN_COLS])) {
        f(0, &mut self.lane0);
        if self.tags.lane1_words == Lane1Words::Hold {
            f(1, &mut self.lane1);
        }
    }

    /// Lane 1's words are the Trend ring (its trace goes to span lane 2, `draw_trend`).
    pub fn trend_owner(&self) -> bool {
        self.tags.lane1_words == Lane1Words::Trend
    }

    /// Trend takes (`on`) or leaves lane 1; a switch resets that half IN PLACE (an empty ring / empty hold
    /// words): the half is one `[u32; 300]` whose words are read in the owner's view, so no 1200 B value is built
    /// (a `Lane1::Trend([0; 300])` assignment can put such a temporary on the stack; fw limit 1024 B per frame).
    pub fn set_trend_owner(&mut self, on: bool) {
        if on == self.trend_owner() {
            return;
        }
        self.tags.lane1_words = if on { Lane1Words::Trend } else { Lane1Words::Hold };
        self.tags.trend_len = 0;
        self.tags.trend_range = NO_RANGE;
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
        self.lane1.fill(empty_word(self.tags.mode));
        (self.tags.lane1_fed, self.tags.mask_lane1) = (LaneOwner::Trend, LaneOwner::Trend);
        if self.ets_state() != EtsState::Off {
            self.ets_restart();
        }
    }

    /// One finished run's value of measurement type `kind` (already clamped to i32) enters the ring
    /// as its newest point (the ring scrolls left). A different type restarts the ring (its old
    /// points are another unit); `restart` (the caller's own restart, e.g. the first point of a
    /// Bode sweep) starts it as well; the statistics' reset is `trend_follow_resets`.
    pub fn trend_push(&mut self, kind: u8, value: i32, restart: bool) {
        if !self.trend_owner() {
            return;
        }
        if restart || kind != self.tags.trend_kind {
            self.tags.trend_kind = kind;
            self.tags.trend_len = 0;
        }
        // column 0's word leaves the ring and is the new last column's
        let head = usize::from(self.tags.trend_head);
        self.lane1[head] = value as u32;
        self.tags.trend_head = ((head + 1) % SPAN_COLS) as u16;
        self.tags.trend_len = (self.tags.trend_len + 1).min(SPAN_COLS as u16);
    }

    /// The trace's auto-scale range = the statistics (min, max) of the trend type (None = no statistics yet).
    pub fn set_trend_range(&mut self, range: Option<(i32, i32)>) {
        self.tags.trend_range = range.unwrap_or(NO_RANGE);
    }

    /// The statistics were reset (`Stats::resets` changed since the last call: Setup / Source
    /// change, Clear all): the points of the old statistics are dropped, whoever owns the lane and
    /// whatever is chosen now.
    pub fn trend_follow_resets(&mut self, resets: u8) {
        if resets != self.tags.trend_resets {
            self.tags.trend_resets = resets;
            self.tags.trend_len = 0;
        }
    }

    /// The ring holds points of measurement type `kind` (they may be drawn with that type's range,
    /// and only with it).
    pub fn trend_has_points_of(&self, kind: u8) -> bool {
        self.tags.trend_len > 0 && self.tags.trend_kind == kind
    }

    /// The ring's points, oldest first (tests / console).
    pub fn trend_points(&self) -> impl Iterator<Item = i32> + '_ {
        (self.trend_first()..SPAN_COLS).map(|col| self.trend_value(col))
    }

    /// The first column that holds a point (SPAN_COLS = none).
    fn trend_first(&self) -> usize {
        SPAN_COLS - usize::from(self.tags.trend_len)
    }

    /// The ring's word of column `col`.
    fn trend_value(&self, col: usize) -> i32 {
        self.lane1[(usize::from(self.tags.trend_head) + col) % SPAN_COLS] as i32
    }

    /// Draws the Trend trace into `lane` (lane 1 of the finished frame), all 300 columns from the raw ring
    /// every time (a range change rescales the whole trace). Column c shows its point as one row; from the second
    /// point on the span also reaches the previous column's row (a step is one tall column, a ramp stays monotone).
    /// Columns without a point stay undrawn. No range = nothing drawn.
    pub fn draw_trend(&self, lane: &mut [Span; SPAN_COLS]) {
        lane.fill(EMPTY);
        let (lo, hi) = self.tags.trend_range;
        if lo > hi {
            return;
        }
        let mut prev: Option<i8> = None;
        let first = self.trend_first();
        for (col, out) in lane.iter_mut().enumerate().skip(first) {
            let row = trend_row(self.trend_value(col), lo, hi);
            let from = prev.unwrap_or(row);
            *out = Span { top: row.max(from), bottom: row.min(from) };
            prev = Some(row);
        }
    }

    /// The held column of lane `lane` (None = not drawn by the hold: Normal, nothing fed, Trend lane, undrawn column).
    pub fn column(&self, lane: usize, col: usize) -> Option<Span> {
        if matches!(self.tags.mode, HoldMode::Normal | HoldMode::Mask) || self.tags.fresh {
            return None;
        }
        let w = self.words(lane)?[col];
        Some(view(self.tags.mode, w)).filter(|s| !s.is_empty())
    }

    /// The hold over a finished frame: reset rules, then (not frozen) the frame updates the state, then the frame
    /// becomes the held view. Normal: the frame is unchanged.
    pub fn apply(&mut self, frame: &mut Frame, feed: Feed) {
        if self.tags.mode == HoldMode::Normal {
            return;
        }
        if self.tags.mode == HoldMode::Mask {
            self.mask_apply(frame, feed);
            return;
        }
        if self.adopt(feed.setup) {
            self.reset();
        }
        if feed.stopped {
            self.tags.stopped_seen = true;
        } else if self.tags.stopped_seen {
            // RUN after STOP: a new acquisition
            self.tags.stopped_seen = false;
            self.reset();
        }
        // A stepped segment (a new generation of a held segmented record) replaces the held picture, so
        // Persist / Envelope show segment k alone, not the picture frozen at the stop or the overlay of the steps.
        if feed.stepped && !self.tags.fresh && feed.gen != self.tags.fed_gen {
            self.reset();
        }
        // A STOP-held record is the last running record (already fed), and a Single record is the
        // same record for all runs of its generation; so neither feeds again. A held segmented
        // record feeds each generation (stepped segment) once, stopped or not.
        // HYPOTHESIS: the STOP-held record is the last fed one; a band that changes at STOP shows
        // it wrong.
        self.tags.frozen = if feed.stepped {
            !self.tags.fresh && feed.gen == self.tags.fed_gen
        } else {
            feed.stopped || (feed.single && !self.tags.fresh && feed.gen == self.tags.fed_gen)
        };
        self.own_lane1(feed.lane1, feed.fft);
        if !self.tags.frozen {
            self.roll(feed.ms);
            let mode = self.tags.mode;
            // A run without a new spectrum shows the last FFT trace again: no Average step.
            // Persist does take it again: it is shown (`roll` ages it out).
            let new = core::mem::take(&mut self.tags.spectrum_new);
            let again = mode == HoldMode::Average
                && !self.tags.fresh
                && !new
                && self.tags.lane1_fed == LaneOwner::Fft;
            self.for_hold_lanes(|lane, words| {
                if lane == 0 || !again {
                    feed_lane(mode, words, &frame[lane]);
                }
            });
            self.tags.fresh = false;
            self.tags.fed_gen = feed.gen;
            self.tags.last_ms = feed.ms;
            self.tags.lane1_fed = feed.lane1;
        }
        if !self.tags.fresh {
            self.show_lane(0, &mut frame[0]);
            self.show_lane(1, &mut frame[1]);
        }
    }

    /// `setup` is the setup of the held state from now on; returns whether it is another one.
    #[cfg_attr(target_os = "none", optimize(size))] // once per finished frame / ETS record
    #[inline(never)] // three callers
    fn adopt(&mut self, setup: &Setup) -> bool {
        let setup = Some(*setup);
        let another = setup != self.tags.setup;
        self.tags.setup = setup;
        another
    }

    /// The signal of the FFT trace changed under the same view (another Math choice): the next FFT
    /// frame is another trace than the held one (`own_lane1`). A lane 1 of CH2 or Trend goes on.
    pub fn new_fft_signal(&mut self) {
        self.tags.fft_fed = 0;
    }

    /// The FFT trace took a finished spectrum: the next feed of lane 1 is an Average step.
    pub fn new_spectrum(&mut self) {
        self.tags.spectrum_new = true;
    }

    /// Lane 1 is drawn as another trace than the held one (another owner, or the FFT trace drawn another way): its
    /// state starts empty, also while frozen (a held record then shows its own lane 1). Lane 0 keeps its state; the Trend
    /// ring is not the hold's.
    fn own_lane1(&mut self, owner: LaneOwner, fft: u32) {
        if !self.trend_owner() && (owner, fft) != (self.tags.lane1_fed, self.tags.fft_fed) {
            self.lane1.fill(empty_word(self.tags.mode));
            (self.tags.lane1_fed, self.tags.fft_fed) = (LaneOwner::Trend, fft);
        }
    }

    /// Lane 1 of the finished frame was redrawn as the FFT trace (deferred FFT publish; `fft` = `Feed::fft`): fed as a new
    /// displayed lane (at the last fed time) unless the state is frozen, then shown.
    pub fn redraw_lane1(&mut self, lane: &mut [Span; SPAN_COLS], fft: u32) {
        if matches!(self.tags.mode, HoldMode::Normal | HoldMode::Mask) || self.tags.fresh {
            return;
        }
        self.own_lane1(LaneOwner::Fft, fft);
        if !self.tags.frozen && !self.trend_owner() {
            feed_lane(self.tags.mode, &mut self.lane1, lane);
            (self.tags.lane1_fed, self.tags.spectrum_new) = (LaneOwner::Fft, false);
        }
        self.show_lane(1, lane);
    }

    /// Mask over a finished frame (shown unchanged). No band yet: the frame becomes the band (not
    /// counted, its setup key adopted). Else a Setup change leaves Mask; a held record (STOP-held,
    /// a Single record already fed, a stepped segment) is shown against the band, never counted and
    /// never asks for a stop; a running frame is tested: lane 0 always, lane 1 while it is owned by
    /// Ch2 or Math and by the owner the band was taken from (not while Trend owns lane 1: its half
    /// is the ring; not while the FFT view draws it: no band is taken from or tested against a
    /// spectrum). Fail = any drawn column span outside its band column (an empty band column =
    /// any drawn span fails); undrawn columns are ignored. A band whose lane 1 came from the FFT
    /// view or from Trend (`mask_lane1` = Fft / Trend: Trend left lane 1, or the band was taken
    /// while the FFT view drew it) is replaced: the next running frame that feeds lane 1 as
    /// Ch2 / Math gives the band (widened like the first frame; lane 0 is tested and counted on
    /// it), lane 1 is tested from the frame after it. A Ch2 or Math band is kept while another
    /// owner draws lane 1 and is tested again when its owner returns; Ch2 <-> Math tests nothing
    /// until the owner of the band is back.
    fn mask_apply(&mut self, frame: &Frame, feed: Feed) {
        if self.tags.fresh {
            self.adopt(feed.setup);
            self.tags.stopped_seen = feed.stopped;
            (self.tags.fresh, self.tags.fed_gen, self.tags.mask_lane1) =
                (false, feed.gen, feed.lane1);
            self.for_hold_lanes(|lane, words| take_band(words, &frame[lane]));
            return;
        }
        if self.adopt(feed.setup) {
            self.tags.mode = HoldMode::Normal;
            self.tags.mask_off = true;
            self.reset();
            return;
        }
        let held = feed.stopped || feed.stepped || (feed.single && feed.gen == self.tags.fed_gen);
        self.tags.stopped_seen = feed.stopped;
        if held {
            return;
        }
        if self.tags.stop_wanted {
            return; // the stop is on its way: the first failing record stays the last tested
        }
        self.tags.fed_gen = feed.gen;
        let lane1_owner = matches!(feed.lane1, LaneOwner::Ch2 | LaneOwner::Math)
            && feed.lane1 == self.tags.mask_lane1;
        let lane1 = !self.trend_owner() && lane1_owner;
        let fail =
            lane_fails(&self.lane0, &frame[0]) || (lane1 && lane_fails(&self.lane1, &frame[1]));
        if matches!(self.tags.mask_lane1, LaneOwner::Trend | LaneOwner::Fft)
            && !self.trend_owner()
            && matches!(feed.lane1, LaneOwner::Ch2 | LaneOwner::Math)
        {
            // Trend or the FFT view left lane 1: this frame gives its band, the next is tested
            take_band(&mut self.lane1, &frame[1]);
            self.tags.mask_lane1 = feed.lane1;
        }
        self.tags.mask_tested = self.tags.mask_tested.wrapping_add(1);
        self.tags.mask_failed = self.tags.mask_failed.wrapping_add(u32::from(fail));
        if fail && self.tags.stop_on_fail {
            self.tags.stop_wanted = true;
        }
    }

    /// Persist: the newer generation becomes the older one every PERSIST_GEN_MS; two generations old = dropped.
    fn roll(&mut self, ms: u32) {
        if self.tags.mode != HoldMode::Persist {
            return;
        }
        if self.tags.fresh {
            self.tags.gen_start_ms = ms;
            return;
        }
        let age = ms.wrapping_sub(self.tags.gen_start_ms);
        if age < PERSIST_GEN_MS {
            return;
        }
        let both = age >= 2 * PERSIST_GEN_MS;
        self.tags.gen_start_ms = self.tags.gen_start_ms.wrapping_add(if both {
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
        if lane == 1 && self.tags.lane1_fed == LaneOwner::Trend {
            return; // lane 1 holds nothing yet (`lane1_fed`): the held record's trace stays as drawn
        }
        for (o, &w) in out.iter_mut().zip(words.iter()) {
            *o = view(self.tags.mode, w);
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

/// The Mask band of one lane: its frame's spans in the newer half, widened (`widen`).
fn take_band(words: &mut [u32; SPAN_COLS], lane: &[Span; SPAN_COLS]) {
    for (w, s) in words.iter_mut().zip(lane.iter()) {
        *w = gens_pack(*s, EMPTY);
    }
    widen(words);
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

#[cfg(test)]
#[path = "hold_tests.rs"]
mod tests;

/// The raw statistics number of measurement type `kind` (measure::raw: uV / ps / mHz / nano-units)
/// as a Trend
/// ring value (i32): levels stay uV, frequencies are Hz and times ns (rounded), so the ring spans
/// +-2147 V, 2.1 GHz and 2.1 s; beyond that it saturates. A level of AxB counts in the milli-codes
/// of `math_unit`, the Math unit while the Source is Math (a change of it restarts the ring).
/// HYPOTHESIS: the Trend trace needs no resolution below 1 Hz / 1 ns; a signal below ~1 Hz drawing
/// as steps of 1 Hz shows it wrong (the labels show the statistics' exact values).
pub fn trend_scaled(kind: Kind, raw: i64, math_unit: Option<crate::chan_math::Unit>) -> i32 {
    use crate::chan_math::Unit;
    use Kind::{Delay, Fall, Freq, NegWidth, Period, PosWidth, Rise};
    let v = match kind {
        _ if kind.is_level() => match math_unit {
            Some(Unit::Product(v)) => raw / crate::measure::product_step(v).max(1),
            _ => raw,
        },
        Freq | Period | Rise | Fall | PosWidth | NegWidth => {
            (raw.saturating_add(500) / 1000).max(0)
        }
        // ps -> ns, signed, rounded half away from zero
        Delay => raw.saturating_add(if raw < 0 { -500 } else { 500 }) / 1000,
        _ => raw,
    };
    crate::num::sat_i32(v)
}
