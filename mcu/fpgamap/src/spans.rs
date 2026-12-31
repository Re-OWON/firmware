//! The bus sequences of `scope_core::spans`; the model and the pure parts are in that module.
use scope_core::channel::ChannelId;
use scope_core::spans::*;

mod math;
pub use math::{MathLanes, MathResume, display_math};

use core::ptr::addr_of_mut;
use scope_core::trig_align::{self, Align};
use scope_core::window::ChanY;

use crate::{Bus, regs};

/// The rows of a marked spike in the colour of lane 2: its tip, enough to be seen at the size of
/// the screen; more hides the colour of the channel on a low spike.
const TIP_ROWS: i8 = 8;
/// Most columns to each side of its highest one the tip of a spike has.
const TIP_REACH: usize = 4;

/// The trace port writes of `words`, live traces and references alike: span_ptr = {lane [11:9],
/// column 0}, then one span_data word per column; the port wraps column 299 to column 0 of the next
/// lane of the group (0 -> 1 -> 2, 3 -> .. -> 6).
#[inline(always)]
pub(crate) fn push_lanes<B: Bus>(bus: &mut B, lane: usize, words: impl Iterator<Item = u16>) {
    bus.set_ptr(regs::SPAN_PTR, (lane << 9) as u16);
    bus.push_all(regs::SPAN_DATA, words);
}

/// The port writes of one frame (no status check): the 300 words of lane 0, of lane 1 and of lane 2
/// in one `push_lanes` chain (the port wraps lane 0 -> 1 -> 2), cmd_span_swap. 902 writes; the
/// spans are read in place.
fn push_frame<B: Bus>(bus: &mut B, frame: &Frame, lane2: &[Span; SPAN_COLS]) {
    let chain = frame[0].iter().chain(&frame[1]).chain(lane2).map(|s| s.port_word());
    push_lanes(bus, 0, chain);
    bus.strobe(regs::CMD_SPAN_SWAP);
}

/// Every span of `frame` EMPTY. Filled in place: an array literal is a 1200 B stack temporary
/// (stack_frames limit 1024 B per frame).
fn clear_frame(frame: &mut Frame) {
    frame.iter_mut().for_each(|lane| lane.fill(EMPTY));
}

/// STATUS [6] SPAN_PENDING: a swap of the span port's buffers is pending (the back buffer is the
/// one about to be shown); nothing may be written until it is done.
pub fn swap_pending<B: Bus>(bus: &mut B) -> bool {
    bus.read_row(regs::STATUS) & regs::status::SPAN_PENDING != 0
}

/// What one `FrameUpload::pass` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PassResult {
    /// An upload was tried (frame or clear; the caller times the call).
    pub ran: bool,
    /// The owed frame was written and its swap requested.
    pub uploaded: bool,
}

/// A finished frame on its way to the span port.
#[derive(Clone, Copy)]
struct Owed {
    buf: u8,
    /// False = it goes up as all lanes EMPTY.
    draw: bool,
}

/// The two span frames and the way of a finished frame to the span port between runs, one per
/// firmware, main loop only. The buffers are a ping-pong pair (no copy, no third frame):
/// - `cur` = the buffer the run fills and `TakeRunner::spans` reads (the finished frame until the
///   next `start`);
/// - `shown` = the buffer last written to the span port (FRAME? S lines, `shown_valid`); `owed` =
///   the buffer of a finished frame not uploaded yet. A finished frame stays owed and unchanged
///   while the next run fills the other buffer (`start`: cur = the buffer not owed, else the one
///   not shown); only a newer finished frame drops it. So the last finished frame is always whole
///   in one buffer that no run writes (`last`).
///
/// Operations:
/// - `finished(draw)`: the frame in `cur` is final (a run ended with spans); `draw` false = XY, the
///   frame goes up as all lanes EMPTY;
/// - `redraw(draw)`: the last finished frame is changed and goes up again, also while a run is
///   active;
/// - `pass`, once per main-loop pass: the owed frame is uploaded; while a swap is pending it stays
///   owed and is retried on every later pass (no wait), so the last frame reaches the screen also
///   when no run follows;
/// - without an acquisition setup an owed frame is dropped (counted), and after a setup existed
///   one clear upload (both lanes EMPTY) is owed until it succeeds: the clear is the last upload.
///
/// Every finished frame ends as exactly one of: uploaded (`PassResult::uploaded`), dropped
/// (`take_dropped`) or still owed (`owed`); a failed attempt is not counted. A run whose first
/// write comes while a frame is still owed fills the shown buffer, and `redraw` changes it:
/// `shown_valid` is false until the next upload (the S lines are then not those of the port).
///
/// Span lane 2: ONE more lane buffer `lane2` (600 B; a ping-pong pair would cost 1200 B, over the
/// stack-margin gate), owned by Math, Trend or the peaks of the FFT view (`mark`), EMPTY else;
/// every upload then writes 902 words. A run claims it at its first lane-2 write (`lane2_mut` /
/// `cur_with_lane2`) or at `finished`: cleared to EMPTY. It is never claimed while a frame it
/// belongs to can still go up:
/// - mid-run (the Math read, `cur_with_lane2`): refused (None) while a frame is owed; the read
///   waits for the upload (`pass` retries every main-loop pass, the swap clears within one LCD
///   frame), so Math on drops no more frames than Math off. Before that it waits for a pending FFT
///   of the run before, which is drawn into the last finished frame (`redraw`);
/// - at the run's end (Trend's `lane2_mut` right before `finished`, or `finished` itself): an owed
///   frame is then superseded by this run's frame anyway (dropped and counted by `finished`) and
///   no upload comes between the claim and `finished`.
///
/// So it is the last finished frame's while that one is owed, and after its upload until the next
/// claim (`lane2_shown_ok`).
///
/// FRAME? S 3 lines (`shown_lane2`) are valid from the next upload on (`shown_lane2_valid`).
pub struct FrameUpload {
    bufs: [Frame; 2],
    cur: u8,
    claimed: bool,
    shown: u8,
    shown_ok: bool,
    owed: Option<Owed>,
    had_setup: bool,
    clear_owed: bool,
    dropped: u32,
    /// Span lane 2 (one buffer, see the type doc).
    lane2: [Span; SPAN_COLS],
    /// The running run has claimed (cleared) lane 2.
    lane2_claimed: bool,
    /// `lane2` = the lane 2 last written to the span port.
    lane2_shown_ok: bool,
    /// `lane2` holds the tips of marked spikes (`mark`), else a trace of its own.
    lane2_tips: bool,
}

impl Default for FrameUpload {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameUpload {
    /// Power-up: both buffers EMPTY (= the port's power-up content), cur = shown = buffer 0.
    pub const fn new() -> Self {
        FrameUpload {
            bufs: [[[EMPTY; SPAN_COLS]; 2]; 2],
            cur: 0,
            claimed: true,
            shown: 0,
            shown_ok: true,
            owed: None,
            had_setup: false,
            clear_owed: false,
            dropped: 0,
            lane2: [EMPTY; SPAN_COLS],
            lane2_claimed: true,
            lane2_shown_ok: true,
            lane2_tips: false,
        }
    }

    /// `new()` written field by field into `p` (the fw's .bss static: no whole-struct temp on the
    /// boot stack); the same values.
    ///
    /// # Safety
    /// `p` is valid for writes of a `FrameUpload` and aligned; it is fully initialized afterwards.
    pub unsafe fn init(p: *mut Self) {
        // SAFETY: the caller's `p`; every field is written exactly once (the `init_matches_new`
        // test compares them).
        unsafe {
            let spans: *mut Span = addr_of_mut!((*p).bufs).cast();
            for i in 0..2 * 2 * SPAN_COLS {
                spans.add(i).write(EMPTY);
            }
            addr_of_mut!((*p).cur).write(0);
            addr_of_mut!((*p).claimed).write(true);
            addr_of_mut!((*p).shown).write(0);
            addr_of_mut!((*p).shown_ok).write(true);
            addr_of_mut!((*p).owed).write(None);
            addr_of_mut!((*p).had_setup).write(false);
            addr_of_mut!((*p).clear_owed).write(false);
            addr_of_mut!((*p).dropped).write(0);
            let lane2: *mut Span = addr_of_mut!((*p).lane2).cast();
            for i in 0..SPAN_COLS {
                lane2.add(i).write(EMPTY);
            }
            addr_of_mut!((*p).lane2_claimed).write(true);
            addr_of_mut!((*p).lane2_shown_ok).write(true);
            addr_of_mut!((*p).lane2_tips).write(false);
        }
    }

    /// The own spans of the last / running run (what `TakeRunner::spans` returns).
    pub fn cur(&self) -> &Frame {
        &self.bufs[self.cur as usize]
    }

    /// The buffer the run writes (the lanes of its display pops, the FFT view's lane 1).
    pub fn cur_mut(&mut self) -> &mut Frame {
        self.claim();
        &mut self.bufs[self.cur as usize]
    }

    /// The last frame written to the span port (FRAME? S lines).
    pub fn shown(&self) -> &Frame {
        &self.bufs[self.shown as usize]
    }

    /// `shown` holds the whole last uploaded frame (false while a run fills it, see the type doc).
    pub fn shown_valid(&self) -> bool {
        self.shown_ok
    }

    /// A run starts. Nothing owed: `cur` = the buffer not shown, cleared now. A frame owed: it
    /// stays untouched and the run takes the other buffer (the shown one) only at its first write
    /// (`claim`), by when the owed frame has normally gone up (the swap clears within one LCD
    /// frame) and `shown` stays valid.
    #[inline(never)]
    pub fn start(&mut self) {
        self.claimed = false;
        self.lane2_claimed = false;
        if self.owed.is_none() {
            self.claim();
        }
    }

    /// The run's first write: `cur` = the buffer not owed (else the one not shown), cleared to
    /// EMPTY.
    fn claim(&mut self) {
        if !self.claimed {
            self.claimed = true;
            self.cur = 1 - self.owed.map_or(self.shown, |o| o.buf);
            self.shown_ok &= self.cur != self.shown;
            clear_frame(&mut self.bufs[self.cur as usize]);
        }
    }

    /// The run's first lane-2 write: cleared to EMPTY. Callers: `cur_with_lane2` (nothing owed) and
    /// the end of the run (`lane2_mut` before `finished`, `finished`), where an owed frame is
    /// superseded by `finished` (see the type doc).
    fn claim_lane2(&mut self) {
        if !self.lane2_claimed {
            self.lane2_claimed = true;
            self.lane2_shown_ok = false;
            self.lane2_tips = false;
            self.lane2 = [EMPTY; SPAN_COLS];
        }
    }

    /// Span lane 2 of the running run (Trend). Only right before `finished` (Trend draws at the
    /// run's end): a frame still owed goes at that `finished` (see the type doc).
    pub fn lane2_mut(&mut self) -> &mut [Span; SPAN_COLS] {
        self.claim_lane2();
        &mut self.lane2
    }

    /// `cur_mut` and lane 2 at once (the Math read writes CH1, CH2 and Math in one pass). None
    /// while a frame is owed (its lane 2 is this one buffer): the caller waits (see the type doc).
    pub fn cur_with_lane2(&mut self) -> Option<(&mut Frame, &mut [Span; SPAN_COLS])> {
        if self.owed.is_some() {
            return None;
        }
        self.claim();
        self.claim_lane2();
        Some((&mut self.bufs[self.cur as usize], &mut self.lane2))
    }

    /// The last finished frame has lane 2 without a column, for `mark`: what its run had in it
    /// goes. Only right after `finished` or `redraw`.
    pub fn unmark(&mut self) {
        self.lane2_shown_ok = false;
        self.lane2 = [EMPTY; SPAN_COLS];
        self.lane2_tips = true;
    }

    /// The tip of the spike in lane `of` whose highest column is `col` in the colour of lane 2: its
    /// upper `TIP_ROWS` rows go there and out of `of` (lane 2 is drawn under both channels;
    /// `Span::with_tip` joins the two). After `unmark`. A column of lane 2 holds one span: two tips
    /// that touch share it (`with_tip` then gives both the higher end). Of two apart the higher one
    /// has it where its spike covers the lower one, else they take turns, column by column.
    #[inline(never)] // once per finished run and spike
    #[cfg_attr(target_os = "none", optimize(size))]
    pub fn mark(&mut self, of: ChannelId, col: usize) {
        let [ch1, ch2] = &mut self.bufs[self.last() as usize];
        let (own, other) = if of == ChannelId::Ch1 { (ch1, ch2) } else { (ch2, ch1) };
        let top = own[col].top;
        let low = top.saturating_sub(TIP_ROWS - 1);
        // The tip ends where the trace leaves its rows: a column holds the line from the one before
        // it, so its lower end is the lower one of the two.
        let (mut first, mut last) = (col, (col + 1).min(SPAN_COLS - 1));
        while first > (col + 1).saturating_sub(TIP_REACH) && own[first].bottom >= low {
            first -= 1;
        }
        while last < (col + TIP_REACH).min(SPAN_COLS - 1) && own[last].bottom >= low {
            last += 1;
        }
        for c in first..=last {
            let a = &mut own[c];
            if a.is_empty() || !(low..=top).contains(&a.top) {
                continue;
            }
            let (mut tip, there) = (Span { bottom: a.bottom.max(low), ..*a }, self.lane2[c]);
            if !there.is_empty() {
                let whole = other[c].with_tip(there);
                if tip.bottom <= there.top + 1 && there.bottom <= tip.top + 1 {
                    tip.top = tip.top.max(there.top);
                    tip.bottom = tip.bottom.min(there.bottom);
                    other[c] = whole.below(tip.bottom);
                } else {
                    let higher = tip.top > there.top;
                    let covered =
                        if higher { a.bottom <= there.top } else { whole.bottom <= tip.top };
                    if !(if covered { higher } else { c % 2 == of as usize }) {
                        continue;
                    }
                    other[c] = whole;
                }
            }
            self.lane2[c] = tip;
            *a = a.below(tip.bottom);
        }
    }

    /// The trace last shown in lane `of`, without its `tips`.
    pub fn shown_trace(&self, of: ChannelId) -> &[Span] {
        &self.shown()[of as usize]
    }

    /// The tips of the marked spikes, for `Span::with_tip`; empty = lane 2 holds another trace.
    pub fn tips(&self) -> &[Span] {
        if self.lane2_tips { &self.lane2 } else { &[] }
    }

    /// The lane 2 last written to the span port (FRAME? S 3 lines).
    pub fn shown_lane2(&self) -> &[Span; SPAN_COLS] {
        &self.lane2
    }

    /// `shown_lane2` holds the whole last uploaded lane 2 (false from a run's lane-2 claim to the
    /// next upload).
    pub fn shown_lane2_valid(&self) -> bool {
        self.shown_ok && self.lane2_shown_ok
    }

    /// The buffer of the last finished frame: a run writes the other one (`claim`).
    fn last(&self) -> u8 {
        self.owed.map_or(self.shown, |o| o.buf)
    }

    /// The last finished frame, to be changed now (its spectrum drawn again); the next
    /// `pass` uploads it. The active run is not touched. None while lane 2 is that run's (the Math
    /// read, see the type doc): its record is there, so its own frame follows.
    pub fn redraw(&mut self, draw: bool) -> Option<&mut Frame> {
        if self.owed.is_none() && !self.lane2_shown_ok {
            return None;
        }
        let buf = self.last();
        self.shown_ok &= buf != self.shown;
        self.owed = Some(Owed { buf, draw });
        Some(&mut self.bufs[buf as usize])
    }

    /// The frame in `cur` is final (uploaded by the next `pass`); a frame owed in the other buffer
    /// is dropped (counted).
    pub fn finished(&mut self, draw: bool) {
        self.claim(); // a run without a write finishes the cleared frame
        self.claim_lane2(); // a run without a lane-2 owner finishes lane 2 EMPTY
        if self.owed.is_some_and(|o| o.buf != self.cur) {
            self.dropped += 1;
        }
        self.owed = Some(Owed { buf: self.cur, draw });
    }

    /// A finished frame not uploaded yet (SHADOW LOOP? 'owed').
    pub fn owed(&self) -> bool {
        self.owed.is_some()
    }

    /// Frames dropped since the last call (replaced by a newer finished frame, or no acquisition
    /// setup).
    pub fn take_dropped(&mut self) -> u32 {
        core::mem::take(&mut self.dropped)
    }

    /// An all-EMPTY frame to the port: written into the buffer not `cur` (the own spans stay
    /// readable).
    fn upload_clear<B: Bus>(&mut self, bus: &mut B) -> bool {
        if swap_pending(bus) {
            return false;
        }
        let dst = 1 - self.cur;
        clear_frame(&mut self.bufs[dst as usize]);
        self.lane2.fill(EMPTY);
        self.lane2_shown_ok = true;
        push_frame(bus, &self.bufs[dst as usize], &self.lane2);
        (self.shown, self.shown_ok) = (dst, true);
        true
    }

    /// Once per main-loop pass, `has_setup` = an acquisition setup exists.
    pub fn pass<B: Bus>(&mut self, bus: &mut B, has_setup: bool) -> PassResult {
        let mut r = PassResult { ran: false, uploaded: false };
        if !has_setup && self.owed.take().is_some() {
            self.dropped += 1; // no frame goes up after the clear below
        }
        if let Some(Owed { buf, draw }) = self.owed {
            r.ran = true;
            r.uploaded = if draw {
                let pending = swap_pending(bus);
                if !pending {
                    push_frame(bus, &self.bufs[buf as usize], &self.lane2);
                    (self.shown, self.shown_ok) = (buf, true);
                    self.lane2_shown_ok = true;
                }
                !pending
            } else {
                self.upload_clear(bus)
            };
            if r.uploaded {
                self.owed = None;
            }
        }
        self.clear_owed = (self.clear_owed || self.had_setup) && !has_setup;
        self.had_setup = has_setup;
        if self.clear_owed {
            self.clear_owed = !self.upload_clear(bus);
            r.ran = true;
        }
        r
    }
}

/// What a display read of the record memory draws: the window and the record it is taken from.
#[derive(Clone, Copy)]
pub struct DisplayRead<'a> {
    pub win: &'a scope_core::window::Window,
    pub acq: &'a scope_core::acq::Acq,
    /// The written part of the record.
    pub part: scope_core::setup::Partial,
}

/// The channel lanes a display read draws into.
pub struct ChannelLanes<'a> {
    /// The channels that are shown; the other lane is left as it is.
    pub on: [bool; 2],
    pub out: &'a mut Frame,
    pub y: [ChanY; 2],
}

/// The shown lanes of one display read (fw take-run display pops) into `lanes`, from one pass over
/// `count` points per lane of `win` (`single` = the record format, scope_core::window::Place; the
/// points as window::window_points gives them: PASS / ZIP as read, INTERP through the 8-tap MCU
/// interpolation, as the screen read-out). `part` = the written part of the record
/// (`Partial::mask`): the window points before the written part of a roll record, and before and
/// after the written part of a deep record cut by a stop request, stay empty. Sub-sample trigger
/// alignment (trig_align): an INTERP window (its ratio is 2 or more) is read into a buffer for both
/// lanes first; the trigger lane (`align.lane`, its edge = `align.edge`) finds the crossing and is
/// drawn `align.skip` outputs late, the other lane with the same skip. Any other window starts at
/// the nominal place. Acquisition ETS (scope_core hold_ets.rs): `ets` = the Hold state and the
/// record's facts. An aligned read hands its source samples and skip to `Hold::ets_read` and, while
/// ETS is locked, draws the lane from the bin means (`Hold::ets_points`) instead of the
/// interpolation.
// own frame: its buffers and those of `TakeRunner::poll` are above 1 KB together
#[inline(never)]
// hot per-sample path, instantiated in fw (fw crate at "z")
#[cfg_attr(target_os = "none", optimize(speed))]
pub fn display_lanes<B: crate::Bus>(
    bus: &mut B,
    read: &DisplayRead,
    single: bool,
    count: u16,
    lanes: ChannelLanes,
    align: &mut Align,
    mut ets: Option<(&mut scope_core::hold::Hold, scope_core::hold::EtsRun)>,
) {
    let DisplayRead { win, acq, part } = *read;
    let ChannelLanes { on, out, y } = lanes;
    let n = win.win_len;
    let style = Style::of(win.mode);
    let record = part.samples(acq);
    let Some(ratio) = aligned_ratio(win, count) else {
        let skip = held_skip(read, record, align.held);
        let mask = skip.map_or_else(|| part.mask(acq, win), |skip| part.mask_at(acq, win, skip));
        let [o0, o1] = out;
        let mut ca = on[0].then(|| ColumnSpans::new(o0, y[0], style, n, mask));
        let mut cb = on[1].then(|| ColumnSpans::new(o1, y[1], style, n, mask));
        crate::window::window_points(bus, single, win, record, count, skip, |[a, b]| {
            if let Some(c) = ca.as_mut() {
                c.push(a);
            }
            if let Some(c) = cb.as_mut() {
                c.push(b);
            }
        });
        return;
    };
    let mut buf = [[0i8; trig_align::SRC_MAX]; 2];
    read_source(bus, single, win, record, count, &mut buf);
    // the pops before the first and after the last sample of the record are held copies: no ETS bin
    // takes them
    let (from, to) = crate::window::record_pops(win, record, count);
    let fed = (from as usize, to as usize);
    let src = align.lane & 1;
    // the trigger lane first: the other lane takes its skip
    for l in [src, src ^ 1] {
        let lane = l as usize;
        if !on[lane] {
            continue;
        }
        let x = &buf[lane][..count as usize];
        let edge = align
            .edge
            .filter(|_| l == src)
            .map(|e| e.nearest(align.other, x, trig_align::trig_index(win, acq)));
        let phase = lane_phase(x, read, record, ratio, edge, align);
        // the columns outside the record move with the trace
        let mask = part.mask_at(acq, win, phase.skip);
        let mut cs = ColumnSpans::new(&mut out[lane], y[lane], style, n, mask);
        // the ETS hook (one non-inlined call, `ets_lane`); Sample and ETS share this one read
        let from_bins = match ets.as_mut() {
            Some((hold, run)) if u32::from(n) == scope_core::window::COLS => {
                let aligned = AlignedLane { lane, trigger: l == src, edge, x, fed, ratio, phase };
                ets_lane(&mut cs, read, &aligned, hold, run)
            }
            _ => false,
        };
        if !from_bins {
            let mut sh = scope_core::interp::Shift::<1>::with_skip(ratio, n, phase.skip);
            for &v in x {
                sh.push([v], |[v]| cs.push(v));
            }
        }
    }
}

/// The `count` source points per lane of an aligned read (<= trig_align::SRC_MAX) of `win` into
/// `buf`, with the samples `record` of the record only (`window::pop_source`).
// one copy for the channels' and the Math read and the screen read-out
#[inline(never)]
// hot per-sample path, instantiated in fw (fw crate at "z")
#[cfg_attr(target_os = "none", optimize(speed))]
pub(crate) fn read_source<B: crate::Bus>(
    bus: &mut B,
    single: bool,
    win: &scope_core::window::Window,
    record: scope_core::window::Samples,
    count: u16,
    buf: &mut [[i8; trig_align::SRC_MAX]; 2],
) {
    let mut k = 0;
    crate::window::pop_source(bus, single, win, record, count, |[a, b]| {
        (buf[0][k], buf[1][k]) = (a, b);
        k += 1;
    });
}

/// One lane of an aligned display read, as the ETS bins take it.
struct AlignedLane<'a> {
    lane: usize,
    /// The trigger lane: its read decides about the feed of the record.
    trigger: bool,
    /// The trigger edge; None on the other lane.
    edge: Option<trig_align::Edge>,
    /// The source points as read.
    x: &'a [i8],
    /// First and end index in `x` of the samples of the record.
    fed: (usize, usize),
    /// Drawn points per source point.
    ratio: u16,
    phase: scope_core::hold::EtsPhase,
}

/// The Acquisition ETS part of one aligned lane read (`display_lanes`, scope_core hold_ets.rs): the
/// trigger lane's read places the record's crossing (`trig_align::with_place`, the windowed-sinc
/// search: an ETS read only) when the lane has the trigger edge, then `Hold::ets_read` (the other
/// lane: `ets_read_other`) feeds the bins; true = the lane was drawn from the bin means into `cs`
/// (`Hold::ets_points`), false = the caller draws the real-time trace. Not generic over the bus and
/// never inlined: the fw's one display read (`display_lanes`, speed) carries only this call, and
/// the ETS code builds once at the crate's size level (flash growth).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // ETS-only, once per lane read; size over speed
fn ets_lane(
    cs: &mut ColumnSpans<'_>,
    read: &DisplayRead,
    aligned: &AlignedLane,
    hold: &mut scope_core::hold::Hold,
    run: &scope_core::hold::EtsRun,
) -> bool {
    let DisplayRead { win, acq, .. } = *read;
    let AlignedLane { lane, trigger, edge, x, fed: (from, to), ratio, phase } = *aligned;
    let gain = run.gain[lane];
    let src = scope_core::hold::EtsSrc { x: &x[..to], from };
    let drawn = if trigger {
        let placed = match edge {
            Some(edge) => {
                let take = trig_align::Take { x, win, acq, ratio, edge };
                trig_align::with_place(phase, &take, gain)
            }
            None => phase,
        };
        hold.ets_read(lane, src, ratio, gain, (*run, placed))
    } else {
        hold.ets_read_other(lane, src, ratio, gain)
    };
    drawn && {
        hold.ets_points(lane, |v| cs.push(v));
        true
    }
}

/// The ratio of an INTERP window the display aligns (`count` = its source pops, which fit
/// trig_align::SRC_MAX); None = the nominal read (`window::window_points`). The ratio is 2 or more:
/// `Window::of` interpolates only where the screen holds fewer samples than columns.
#[inline(always)]
pub(crate) fn aligned_ratio(win: &scope_core::window::Window, count: u16) -> Option<u16> {
    match win.interp_source() {
        Some((src, ratio)) if count == src.win_len && count as usize <= trig_align::SRC_MAX => {
            Some(ratio)
        }
        _ => None,
    }
}

/// The skip of a held record in an INTERP window of more samples than `aligned_ratio` takes: no
/// crossing is looked for, that of the record holds if it is known. None = the nominal start.
/// `record` = the written samples of the read's record (`Partial::samples`).
#[inline(always)]
fn held_skip(
    read: &DisplayRead,
    record: scope_core::window::Samples,
    held: Option<trig_align::HeldTrace>,
) -> Option<u16> {
    held?.known_skip(read.win, read.acq, record)
}

/// The phase of one lane of the aligned `read` (written samples `record`) from its source points
/// `x`. The trigger lane (`edge` Some) finds the crossing and stores its skip; the other lane takes
/// the stored one. A held record keeps the place of its trace (`trig_align::HeldTrace`).
#[inline(never)] // one copy for its callers, once per lane and read
fn lane_phase(
    x: &[i8],
    read: &DisplayRead,
    record: scope_core::window::Samples,
    ratio: u16,
    edge: Option<trig_align::Edge>,
    align: &mut Align,
) -> scope_core::hold::EtsPhase {
    let DisplayRead { win, acq, .. } = *read;
    let Align { skip, held, .. } = align;
    let mut placed = |found: u16| match held {
        Some(trace) => trace.skip(found, win, acq, record, ratio),
        None => found,
    };
    match edge {
        Some(e) => {
            let mut p = trig_align::phase_of(&trig_align::Take { x, win, acq, ratio, edge: e });
            p.skip = placed(p.skip);
            *skip = Some(p.skip);
            p
        }
        None => {
            let skip = skip.unwrap_or_else(|| placed(trig_align::nominal_skip(win, ratio)));
            scope_core::hold::EtsPhase { skip, place: skip, ok: false }
        }
    }
}

#[cfg(test)]
#[path = "ets_tests.rs"]
mod ets_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// `FrameUpload::init` (the fw's in-place boot write) gives the values of `new()`, from a
    /// 0xAA-filled slot (stale .bss). The exhaustive destructuring stops compiling when a field is
    /// added.
    #[test]
    fn init_matches_new() {
        let mut slot = core::mem::MaybeUninit::<FrameUpload>::uninit();
        // SAFETY: a byte fill of the slot's own memory; `init` then writes every field.
        unsafe { core::ptr::write_bytes(slot.as_mut_ptr().cast::<u8>(), 0xAA, size_of_val(&slot)) };
        let b = FrameUpload::new();
        // SAFETY: the slot is valid and aligned; `init` writes every field, so `assume_init_ref` is
        // sound.
        let a = unsafe {
            FrameUpload::init(slot.as_mut_ptr());
            slot.assume_init_ref()
        };
        let FrameUpload {
            bufs,
            cur,
            claimed,
            shown,
            shown_ok,
            owed,
            had_setup,
            clear_owed,
            dropped,
            lane2,
            lane2_claimed,
            lane2_shown_ok,
            lane2_tips,
        } = a;
        assert!(*bufs == b.bufs && *lane2 == b.lane2, "the span buffers");
        assert_eq!((*cur, *claimed, *shown, *shown_ok), (b.cur, b.claimed, b.shown, b.shown_ok));
        assert_eq!(
            (owed.map(|o| (o.buf, o.draw)), *had_setup, *clear_owed),
            (b.owed.map(|o| (o.buf, o.draw)), b.had_setup, b.clear_owed)
        );
        assert_eq!(
            (*dropped, *lane2_claimed, *lane2_shown_ok, *lane2_tips),
            (b.dropped, b.lane2_claimed, b.lane2_shown_ok, b.lane2_tips)
        );
    }

    /// `FrameUpload::pass` against the port model (span_port.rs, from compose).
    mod port {
        use super::super::*;
        use crate::span_port::SpanPort;
        use fpga_model::RegFile;
        use std::vec::Vec;

        /// Deterministic spans of both lanes: drawn columns (bottom <= top in the plot rows) and
        /// some EMPTY ones.
        fn random_spans(seed: u32) -> [[Span; SPAN_COLS]; 2] {
            let mut x = seed.wrapping_mul(2654435761) | 1;
            let mut next = || {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x
            };
            core::array::from_fn(|_| {
                core::array::from_fn(|_| {
                    let r = next();
                    if r % 11 == 0 {
                        return EMPTY;
                    }
                    let (a, b) = ((r >> 8) % 200, (r >> 16) % 200);
                    Span {
                        top: (a.max(b) as i32 - 100) as i8,
                        bottom: (a.min(b) as i32 - 100) as i8,
                    }
                })
            })
        }

        fn words(lane: &[Span; SPAN_COLS]) -> Vec<u16> {
            lane.iter().map(|s| s.port_word()).collect()
        }

        /// The port model behind the recording register file: its log holds every access ('w' |
        /// 'r', row, value).
        type Port = RegFile<SpanPort>;

        fn clean(p: &SpanPort) {
            assert_eq!(
                (p.pending_writes, p.overruns),
                (0, 0),
                "write while pending / pointer beyond column 299"
            );
        }

        /// A mirror before any upload (= the port's power-up content).
        const NO_FRAME: [[Span; SPAN_COLS]; 2] = [[EMPTY; SPAN_COLS]; 2];

        #[test]
        fn word_layout() {
            assert_eq!(EMPTY_WORD, 0x807F);
            assert_eq!(Span { top: 0, bottom: -1 }.port_word(), 0x00FF);
            assert_eq!(Span { top: 99, bottom: -100 }.port_word(), 0x639C);
        }

        /// Two uploads with a frame between: the second is shown, no column of the first left in
        /// front; the back buffer holds the frame before last (why every upload writes all 300
        /// columns of both lanes).
        #[test]
        fn second_upload_replaces_every_column() {
            let (a, b) = (random_spans(7), random_spans(8));
            let (mut p, mut f) = (SpanPort::bus(), FrameUpload::new());
            run(&mut f, &a, true);
            assert!(f.pass(&mut p, true).uploaded);
            p.frame();
            run(&mut f, &b, true);
            assert!(f.pass(&mut p, true).uploaded);
            p.frame();
            for lane in 0..2 {
                assert_eq!(p.front(lane), &words(&b[lane])[..], "lane {lane}");
                assert_eq!(
                    p.back(lane),
                    &words(&a[lane])[..],
                    "lane {lane}: back = the frame before last"
                );
            }
            clean(&p);
        }

        /// The access list of one pass = the sequence: STATUS read, span_ptr 0, the 300 data words
        /// of lane 0, of lane 1 and of lane 2 (EMPTY: no owner), swap; nothing else.
        #[test]
        fn write_sequence() {
            let s = random_spans(11);
            let (mut p, mut f) = (SpanPort::bus(), FrameUpload::new());
            run(&mut f, &s, true);
            assert!(f.pass(&mut p, true).uploaded);
            let mut want = std::vec![('r', regs::addr::STATUS, 0), ('w', regs::addr::SPAN_PTR, 0)];
            want.extend(
                s.iter().flat_map(|lane| {
                    lane.iter().map(|x| ('w', regs::addr::SPAN_DATA, x.port_word()))
                }),
            );
            want.extend([('w', regs::addr::SPAN_DATA, EMPTY_WORD); SPAN_COLS]);
            want.push(('w', regs::addr::CMD_SPAN_SWAP, 0));
            assert_eq!(want.len(), 1 + 902);
            assert_eq!(p.log(), want);
            assert_eq!(p.log().iter().filter(|a| a.0 == 'r').count(), 1, "exactly one read");
            assert!(
                p.log().iter().filter(|a| a.1 == regs::addr::SPAN_PTR).all(|a| a.2 & 0x1FF <= 299)
            );
            clean(&p);
        }

        /// A run: start (the ping-pong picks and clears `cur`), the frame in `cur`, finished.
        fn run(f: &mut FrameUpload, frame: &Frame, draw: bool) {
            f.start();
            *f.cur_mut() = *frame;
            f.finished(draw);
        }

        /// FrameUpload on a port with a swap pending: frame `a` uploaded, its swap not taken yet;
        /// `shown` holds `a`.
        fn pending_port(a: &Frame) -> (Port, FrameUpload) {
            let mut p = SpanPort::bus();
            let mut f = FrameUpload::new();
            run(&mut f, a, true);
            assert!(f.pass(&mut p, true).uploaded);
            assert!(p.pending());
            assert_eq!(f.shown(), a);
            p.clear_log();
            (p, f)
        }

        fn span_writes(p: &Port) -> usize {
            p.log().iter().filter(|a| a.0 == 'w').count()
        }

        /// FRAME? S lines (`shown`) == the port's shown spans after an LCD frame start.
        fn mirror_shown(m: &Frame, p: &SpanPort, what: &str) {
            assert_eq!(*m, p.front_spans(), "{what}: shown != the port's shown spans");
        }

        /// Retry rule (a): pending at the first attempt, then `frame()`, then the next pass uploads
        /// the frame; the frame costs exactly 1 + 903 bus accesses (the refused try's STATUS read;
        /// STATUS, 902 writes), the writes in address order with lane 2 EMPTY; nothing is dropped.
        #[test]
        #[expect(
            clippy::needless_range_loop,
            reason = "the index is also a value here (sample number, address, step), so an iterator over the slice would hide the pairing the loop states"
        )]
        fn pending_frame_is_retried_next_pass() {
            let (a, b) = (random_spans(21), random_spans(22));
            let (mut p, mut f) = pending_port(&a);
            assert_eq!(f.cur(), &a, "the own spans stay readable after the upload");
            f.start();
            assert_eq!(f.cur(), &NO_FRAME, "start cleared the own spans");
            assert_eq!(f.shown(), &a, "the first frame, not the cleared spans");
            *f.cur_mut() = b;
            f.finished(true);
            assert_eq!(f.pass(&mut p, true), PassResult { ran: true, uploaded: false });
            assert!(f.owed(), "still owed after the failed attempt");
            assert_eq!((p.log().len(), span_writes(&p)), (1, 0), "pending: 1 read, 0 writes");
            assert_eq!(f.shown(), &a, "shown unchanged by the failed attempt");
            p.frame();
            mirror_shown(f.shown(), &p, "swap taken, second frame owed");
            assert_eq!(f.pass(&mut p, true), PassResult { ran: true, uploaded: true });
            assert!(!f.owed());
            let mut want = std::vec![('r', regs::addr::STATUS, 0); 2];
            want[0].2 = p.log()[0].2; // the first read's value holds the pending bit
            assert_ne!(want[0].2 & regs::status::SPAN_PENDING, 0);
            want.push(('w', regs::addr::SPAN_PTR, 0));
            want.extend(
                b.iter().flat_map(|lane| {
                    lane.iter().map(|x| ('w', regs::addr::SPAN_DATA, x.port_word()))
                }),
            );
            want.extend([('w', regs::addr::SPAN_DATA, EMPTY_WORD); SPAN_COLS]);
            want.push(('w', regs::addr::CMD_SPAN_SWAP, 0));
            assert_eq!(want.len(), 1 + 903);
            assert_eq!(p.log(), want);
            assert_eq!(f.shown(), &b, "uploaded: the S lines are the second frame");
            p.frame();
            mirror_shown(f.shown(), &p, "second frame");
            for lane in 0..2 {
                assert_eq!(p.front(lane), &words(&b[lane])[..], "lane {lane}");
            }
            assert_eq!(f.pass(&mut p, true), PassResult { ran: false, uploaded: false }, "once");
            assert_eq!(f.take_dropped(), 0);
            clean(&p);
        }

        /// A frame finished during a pending swap stays owed and unchanged while the next run
        /// starts and fills the other buffer; it is uploaded on the first pass after the swap
        /// clears.
        #[test]
        #[expect(
            clippy::needless_range_loop,
            reason = "the index is also a value here (sample number, address, step), so an iterator over the slice would hide the pairing the loop states"
        )]
        fn frame_finished_during_pending_swap_uploads_after_it_clears() {
            let (a, b) = (random_spans(41), random_spans(42));
            let (mut p, mut f) = pending_port(&a);
            run(&mut f, &b, true);
            assert!(!f.pass(&mut p, true).uploaded);
            // the next run starts before the swap clears: start does not drop the owed frame
            f.start();
            assert!(f.owed() && f.shown_valid());
            assert_eq!(f.take_dropped(), 0);
            assert!(!f.pass(&mut p, true).uploaded, "swap still pending");
            assert_eq!(f.shown(), &a, "the last uploaded frame is untouched");
            p.frame(); // the swap is taken
            assert_eq!(
                f.pass(&mut p, true),
                PassResult { ran: true, uploaded: true },
                "first pass after the clear"
            );
            // the run's first write: the buffer not owed any more
            f.cur_mut()[0][0] = Span { top: 5, bottom: 4 };
            assert!(f.shown_valid());
            assert_eq!(f.shown(), &b);
            p.frame();
            for lane in 0..2 {
                assert_eq!(
                    p.front(lane),
                    &words(&b[lane])[..],
                    "lane {lane}: the owed frame, unchanged"
                );
            }
            assert_eq!(f.take_dropped(), 0);
            clean(&p);
        }

        /// Two frames finished within one pending swap: only the newer is uploaded, drop count 1.
        #[test]
        #[expect(
            clippy::needless_range_loop,
            reason = "the index is also a value here (sample number, address, step), so an iterator over the slice would hide the pairing the loop states"
        )]
        fn two_frames_in_one_pending_swap_upload_only_the_newer() {
            let (a, b, c) = (random_spans(43), random_spans(44), random_spans(45));
            let (mut p, mut f) = pending_port(&a);
            run(&mut f, &b, true);
            assert!(!f.pass(&mut p, true).uploaded);
            run(&mut f, &c, true); // run 2 started with b owed, fills the shown buffer, finishes
            assert_eq!(f.take_dropped(), 1, "b dropped by the newer finished frame");
            assert!(!f.pass(&mut p, true).uploaded);
            p.frame();
            assert!(f.pass(&mut p, true).uploaded);
            p.frame();
            for lane in 0..2 {
                assert_eq!(p.front(lane), &words(&c[lane])[..], "lane {lane}: the newer frame");
            }
            assert_eq!(span_writes(&p), 902, "one frame written (c), none for b");
            assert_eq!((f.take_dropped(), f.owed()), (0, false));
            // the next run alternates back to the other buffer
            f.start();
            assert_eq!(f.shown(), &c);
            clean(&p);
        }

        /// `shown` (FRAME? S lines) == the last uploaded frame == the port's shown spans at every
        /// step of: upload, run fills + finishes under a pending swap, retry, run in flight.
        #[test]
        fn shown_lines_equal_the_last_uploaded_frame() {
            let (a, b) = (random_spans(46), random_spans(47));
            let (mut p, mut f) = pending_port(&a);
            p.frame();
            mirror_shown(f.shown(), &p, "A shown");
            f.start(); // run 2 in flight, nothing owed
            f.cur_mut()[1][3] = Span { top: 9, bottom: 1 };
            assert_eq!(f.shown(), &a);
            *f.cur_mut() = b;
            f.finished(true);
            assert!(f.pass(&mut p, true).uploaded);
            assert_eq!(f.shown(), &b, "uploaded: the frame is the S lines");
            f.start(); // run 3 starts with the swap of b still pending
            f.cur_mut()[0][7] = Span { top: 3, bottom: 2 };
            assert_eq!(f.shown(), &b, "pending and filling: S lines = last uploaded");
            assert!(f.shown_valid());
            p.frame();
            mirror_shown(f.shown(), &p, "B shown");
            clean(&p);
        }

        /// A run that starts while a frame is owed fills the shown buffer: `shown_valid` is false
        /// until the next upload, which makes the finished frame the S lines again.
        #[test]
        fn run_started_with_an_owed_frame_invalidates_shown_until_upload() {
            let (a, b, c) = (random_spans(48), random_spans(49), random_spans(50));
            let (mut p, mut f) = pending_port(&a);
            run(&mut f, &b, true);
            f.start();
            assert!(f.shown_valid(), "claimed at the first write only");
            *f.cur_mut() = c;
            assert!(!f.shown_valid(), "the first write filled the shown buffer");
            f.finished(true);
            p.frame();
            assert!(f.pass(&mut p, true).uploaded);
            assert!(f.shown_valid());
            assert_eq!(f.shown(), &c);
            p.frame();
            mirror_shown(f.shown(), &p, "after");
            clean(&p);
        }

        /// Retry rule (c): pending, then the acquisition setup is gone: the owed frame is dropped
        /// (+1) and never shown; the clear upload (retried while pending) is the last upload: front
        /// all EMPTY.
        #[test]
        #[expect(
            clippy::needless_range_loop,
            reason = "the index is also a value here (sample number, address, step), so an iterator over the slice would hide the pairing the loop states"
        )]
        fn setup_gone_clears_after_pending() {
            let (a, b) = (random_spans(25), random_spans(26));
            let (mut p, mut f) = pending_port(&a);
            run(&mut f, &b, true);
            assert!(!f.pass(&mut p, true).uploaded);
            // pass 0: the clear finds the swap pending; pass 1: the clear goes up
            for pass in 0..2 {
                let r = f.pass(&mut p, false);
                assert!(r.ran && !r.uploaded, "pass {pass}");
                p.frame();
                for lane in 0..2 {
                    assert_ne!(
                        p.front(lane),
                        &words(&b[lane])[..],
                        "pass {pass} lane {lane}: owed frame shown"
                    );
                }
            }
            assert_eq!(f.take_dropped(), 1, "the owed frame is dropped once");
            assert!((0..2).all(|lane| p.front(lane).iter().all(|&w| w == EMPTY_WORD)), "cleared");
            assert_eq!(f.shown(), &NO_FRAME, "the S lines are cleared too");
            mirror_shown(f.shown(), &p, "setup gone");
            assert_eq!(
                f.pass(&mut p, false),
                PassResult { ran: false, uploaded: false },
                "one clear"
            );
            clean(&p);
        }

        /// Both lanes of the front buffer are cleared (EMPTY_WORD), once the swap is taken.
        fn front_is_clear(p: &mut Port) -> bool {
            p.frame();
            (0..2).all(|lane| p.front(lane).iter().all(|&w| w == EMPTY_WORD))
        }

        /// The clear of a setup that is gone (`clear_owed`, `pass`): the bus refuses it twice (swap
        /// pending), and it goes up at the first pass after the swap is taken, not twice.
        #[test]
        fn clear_owed_is_retried_until_the_bus_takes_it() {
            let (mut p, mut f) = pending_port(&random_spans(31));
            assert_eq!(
                f.pass(&mut p, false),
                PassResult { ran: true, uploaded: false },
                "refused once"
            );
            assert_eq!(
                f.pass(&mut p, false),
                PassResult { ran: true, uploaded: false },
                "refused twice"
            );
            assert!(
                p.pending(),
                "the swap of the shown frame is still pending: nothing was written"
            );
            p.frame(); // the swap is taken: the shown frame is on the front
            assert!(
                p.front(0).iter().any(|&w| w != EMPTY_WORD),
                "the old frame is shown until the clear goes up"
            );
            assert_eq!(
                f.pass(&mut p, false),
                PassResult { ran: true, uploaded: false },
                "the clear goes up"
            );
            assert!(front_is_clear(&mut p), "cleared");
            assert_eq!(
                f.pass(&mut p, false),
                PassResult { ran: false, uploaded: false },
                "sent once"
            );
            clean(&p);
        }

        /// A clear still owed is cancelled by a new setup (`pass`, `clear_owed && !has_setup`): the
        /// shown frame stays on the front and no clear is sent, however many passes follow.
        #[test]
        fn a_new_setup_cancels_the_clear_owed() {
            let a = random_spans(32);
            let (mut p, mut f) = pending_port(&a);
            assert!(f.pass(&mut p, false).ran, "the clear is owed and refused");
            assert_eq!(
                f.pass(&mut p, true),
                PassResult { ran: false, uploaded: false },
                "a new setup"
            );
            p.frame();
            for pass in 0..3 {
                assert_eq!(
                    f.pass(&mut p, true),
                    PassResult { ran: false, uploaded: false },
                    "pass {pass}"
                );
            }
            assert_eq!(f.shown(), &a, "the shown frame is untouched");
            assert!(!front_is_clear(&mut p), "no clear reached the front");
            // the setup goes again: the clear is owed again and goes up
            assert!(f.pass(&mut p, false).ran);
            assert!(front_is_clear(&mut p));
            clean(&p);
        }

        /// `FrameUpload::pass` with no frame owed, by the three states (clear_owed, had_setup) the
        /// code reaches (clear_owed implies not had_setup) against has_setup and the bus: `ran` and
        /// whether a clear reached the front.
        #[test]
        fn clear_owed_table() {
            // (state, has_setup, ran, front cleared after the swap is taken) fresh: nothing was
            // ever up; had_setup false, clear_owed false
            let mut p = SpanPort::bus();
            let mut f = FrameUpload::new();
            let r = f.pass(&mut p, false);
            assert_eq!((r.ran, p.log().len()), (false, 0), "fresh, no setup: no clear");
            let r = f.pass(&mut p, true);
            assert_eq!((r.ran, p.log().len()), (false, 0), "fresh, setup: no upload");
            // had_setup, bus free (swap taken)
            let (mut p, mut f) = pending_port(&random_spans(33));
            p.frame();
            let r = f.pass(&mut p, true);
            assert_eq!((r.ran, p.pending()), (false, false), "setup stays: nothing to do");
            let r = f.pass(&mut p, false);
            assert!(
                r.ran && !r.uploaded && front_is_clear(&mut p),
                "setup gone, bus free: the clear goes up"
            );
            // had_setup, bus refuses
            let (mut p, mut f) = pending_port(&random_spans(34));
            let r = f.pass(&mut p, false);
            assert!(r.ran && p.pending(), "setup gone, bus pending: refused, kept owed");
            // clear_owed (bus pending still), by has_setup
            let r = f.pass(&mut p, false);
            assert!(r.ran && p.pending(), "owed, no setup, pending: refused again");
            let r = f.pass(&mut p, true);
            assert!(!r.ran, "owed, setup back: cancelled");
            p.frame();
            assert_eq!(
                f.pass(&mut p, true),
                PassResult { ran: false, uploaded: false },
                "cancelled for good"
            );
            // clear_owed, bus free
            let (mut p, mut f) = pending_port(&random_spans(35));
            assert!(f.pass(&mut p, false).ran);
            p.frame();
            let r = f.pass(&mut p, false);
            assert!(r.ran && front_is_clear(&mut p), "owed, no setup, bus free: sent");
            assert!(!f.pass(&mut p, false).ran, "and not again");
            clean(&p);
        }

        /// Retry rule (d): the deferred FFT publish (fw take_run.rs: a finished frame's lane 1
        /// redrawn) while the frame's swap is still pending: the redrawn lane 1 reaches the front
        /// after `frame()` and the next pass; the S lines are not valid until then.
        #[test]
        fn redrawn_lane_1_reaches_front_under_pending() {
            let mut s = random_spans(27);
            let (mut p, mut f) = pending_port(&s);
            s[1] = random_spans(28)[1];
            f.redraw(true).unwrap()[1] = s[1];
            assert!(!f.pass(&mut p, true).uploaded);
            assert!(!f.shown_valid(), "pending: S lines = not the uploaded frame");
            assert_eq!(f.cur(), &s, "own spans = the redrawn frame");
            p.frame();
            assert!(f.pass(&mut p, true).uploaded);
            assert!(f.shown_valid());
            p.frame();
            assert_eq!(p.front(0), &words(&s[0])[..]);
            assert_eq!(p.front(1), &words(&s[1])[..], "redrawn lane 1 shown");
            assert_eq!(f.shown(), &s);
            mirror_shown(f.shown(), &p, "after the retry");
            assert_eq!(f.take_dropped(), 0);
            clean(&p);
        }

        /// XY (draw false): the shown frame is EMPTY, the own spans keep the frame.
        #[test]
        fn mirror_xy_is_empty() {
            let s = random_spans(32);
            let (mut p, mut f) = (SpanPort::bus(), FrameUpload::new());
            run(&mut f, &s, true);
            assert!(f.pass(&mut p, true).uploaded);
            p.frame();
            run(&mut f, &s, false);
            assert!(f.pass(&mut p, true).uploaded);
            p.frame();
            assert_eq!(f.shown(), &NO_FRAME, "XY: both lanes EMPTY");
            assert_eq!(f.cur(), &s, "the own spans stay readable");
            mirror_shown(f.shown(), &p, "xy");
            clean(&p);
        }

        /// Before any upload `shown` is EMPTY (= the port's power-up content).
        #[test]
        fn mirror_empty_before_any_upload() {
            let (mut p, mut f) = (SpanPort::bus(), FrameUpload::new());
            assert_eq!(f.pass(&mut p, true), PassResult { ran: false, uploaded: false });
            p.frame();
            assert_eq!(f.shown(), &NO_FRAME);
            mirror_shown(f.shown(), &p, "no upload");
            clean(&p);
        }
    }
}

/// Span lane 2 against the port model (span_port.rs, from regmap_v3 row 0x68 / compose lane wrap)
/// and the Math read's lane split.
#[cfg(test)]
mod lane2_tests {
    use super::*;
    use crate::span_port::SpanPort;
    use fpga_model::{RegFile, Words};
    use scope_core::acq::{Acq, AcqMode, Depth};
    use scope_core::setup::Partial;
    use scope_core::timebase::Tb;
    use scope_core::window::Window;
    use std::vec::Vec;

    /// The record FIFO of a window whose point k is `point(channel, k)`, no record behind it. The
    /// Record contract: a word holds one point of CH1 (low byte) and of CH2, in SINGLE two points
    /// of the one channel.
    pub(super) fn fifo(
        single: bool,
        point: impl Fn(usize, usize) -> i32,
    ) -> RegFile<Words<impl FnMut(usize) -> u16>> {
        RegFile::with(Words::new(move |k| {
            let [lo, hi] = if single {
                [point(0, 2 * k), point(0, 2 * k + 1)]
            } else {
                [point(0, k), point(1, k)]
            };
            u16::from_le_bytes([lo as i8 as u8, hi as i8 as u8])
        }))
    }

    /// The lanes that are on, of a whole record, from one read of `win`; a lane that is off stays
    /// EMPTY.
    fn lanes<B: Bus>(
        bus: &mut B,
        acq: &Acq,
        win: &Window,
        y: [ChanY; 2],
        align: &mut Align,
    ) -> [[Span; SPAN_COLS]; 2] {
        let mut out = [[EMPTY; SPAN_COLS]; 2];
        let count = scope_core::window::take_pops(win);
        display_lanes(
            bus,
            &DisplayRead { win, acq, part: Partial::Whole },
            acq.derive().regs.single(),
            count,
            ChannelLanes { on: acq.ch_on, out: &mut out, y },
            align,
            None,
        );
        out
    }

    fn lane(seed: u32) -> [Span; SPAN_COLS] {
        core::array::from_fn(|c| {
            let r = (c as u32 + 1).wrapping_mul(seed.wrapping_mul(2654435761) | 1) >> 7;
            if r % 13 == 0 {
                return EMPTY;
            }
            let (a, b) = ((r % 200) as i32, ((r >> 9) % 200) as i32);
            Span { top: (a.max(b) - 100) as i8, bottom: (a.min(b) - 100) as i8 }
        })
    }

    fn words(l: &[Span; SPAN_COLS]) -> Vec<u16> {
        l.iter().map(|s| s.port_word()).collect()
    }

    fn data_writes(p: &fpga_model::RegFile<SpanPort>) -> usize {
        p.log().iter().filter(|a| a.0 == 'w' && a.1 == regs::addr::SPAN_DATA).count()
    }

    fn clean(p: &SpanPort) {
        assert_eq!((p.pending_writes, p.overruns), (0, 0), "write while pending / overrun");
    }

    /// One run: lanes 0 / 1 and (Some) lane 2 written, finished, uploaded, the swap taken.
    fn run(
        f: &mut FrameUpload,
        p: &mut fpga_model::RegFile<SpanPort>,
        l: [u32; 3],
        with_lane2: bool,
    ) {
        f.start();
        let (cur, l2) = if with_lane2 {
            let (c, l2) = f.cur_with_lane2().expect("nothing owed");
            (c, Some(l2))
        } else {
            (f.cur_mut(), None)
        };
        *cur = [lane(l[0]), lane(l[1])];
        if let Some(l2) = l2 {
            *l2 = lane(l[2]);
        }
        f.finished(true);
        assert!(f.pass(p, true).uploaded);
        p.frame();
    }

    /// Of a marked spike only the tip has the colour of lane 2, the rest that of its channel, for
    /// tips of both spectra in one column too; a REF saved from either has its spikes whole. A hole
    /// beside a Math trace stays a hole.
    #[test]
    fn a_marked_spike_is_orange_at_its_tip_and_saved_whole() {
        use scope_core::refwave::{CLUSTER, Info, encode, word, words};
        let saved = |f: &FrameUpload, ch| {
            let info = Info { source: 0, range: 5, tb: scope_core::timebase::Tb::Us500, probe: 0 };
            let mut b = [0; CLUSTER];
            assert!(encode(&info, f.shown_trace(ch), f.tips(), &mut b));
            words(&b).collect::<Vec<u16>>()
        };
        let refwave_words = |l: &[Span]| l.iter().map(|&s| word(s)).collect::<Vec<u16>>();
        let floor = Span { top: -80, bottom: -80 };
        let spectrum = |peaks: [(usize, i8); 5]| {
            let mut lane = [floor; SPAN_COLS];
            for (c, top) in peaks {
                lane[c..(c + 2).min(SPAN_COLS)].fill(Span { top, bottom: -80 });
            }
            lane
        };
        // apart, touching from either side, equal, and one of each alone
        let peaks = [
            [(50, 60), (100, 20), (150, 40), (200, 30), (299, 10)],
            [(50, 20), (100, 23), (150, 40), (250, 30), (20, -78)],
        ];
        let whole = peaks.map(spectrum);
        let (mut p, mut f) = (SpanPort::bus(), FrameUpload::new());
        f.start();
        *f.cur_mut() = whole;
        f.finished(true);
        f.unmark();
        for (of, peaks) in ChannelId::BOTH.into_iter().zip(peaks) {
            peaks.iter().for_each(|&(c, _)| f.mark(of, c));
        }
        assert!(f.pass(&mut p, true).uploaded);
        p.frame();
        let lane2 = |c: usize| f.shown_lane2()[c];
        let tip = |top: i8| Span { top, bottom: (top - (TIP_ROWS - 1)).max(-80) };
        let below = |top: i8| Span { top: top - TIP_ROWS, bottom: -80 };
        assert_eq!((lane2(200), f.shown()[0][200], f.shown()[1][200]), (tip(30), below(30), floor));
        assert_eq!((lane2(250), f.shown()[1][250], f.shown()[0][250]), (tip(30), below(30), floor));
        assert_eq!((lane2(299), lane2(150)), (tip(10), tip(40)));
        assert_eq!([50, 51].map(lane2), [tip(60); 2], "the higher spike covers the lower tip");
        assert_eq!([50, 51].map(|c| f.shown()[1][c]), [whole[1][50]; 2], "which stays whole");
        assert_eq!(lane2(100), Span { top: 23, ..tip(20) }, "two that touch share it");
        assert_eq!(lane2(20), Span { top: -78, bottom: -80 }, "a spike lower than a tip");
        assert_eq!([15, 26, 202].map(lane2), [EMPTY; 3], "the floor beside a spike");
        // two tips that touch are both saved up to the higher one
        let mut ch1 = refwave_words(&whole[0]);
        ch1[100..102].fill(word(Span { top: 23, bottom: -80 }));
        assert_eq!(saved(&f, ChannelId::Ch1), ch1);
        assert_eq!(saved(&f, ChannelId::Ch2), refwave_words(&whole[1]));

        let mut holed = lane(1);
        holed[100] = EMPTY;
        f.start();
        let (cur, math) = f.cur_with_lane2().unwrap();
        (*cur, *math) = ([lane(1), holed], lane(3));
        f.finished(true);
        assert!(f.pass(&mut p, true).uploaded);
        p.frame();
        assert_eq!(saved(&f, ChannelId::Ch2), refwave_words(&holed));
    }

    /// Tips two columns apart each have their own rows, and a spike without a row in the table that
    /// stands three columns from a listed one is not marked as a peak.
    #[test]
    fn a_tip_ends_where_the_trace_leaves_its_rows() {
        let mut lane = [Span { top: -80, bottom: -80 }; SPAN_COLS];
        for (c, top) in [(100, 60), (102, 20), (200, 40), (203, 38)] {
            lane[c..c + 2].fill(Span { top, bottom: -80 });
        }
        let mut f = FrameUpload::new();
        f.start();
        *f.cur_mut() = [lane; 2];
        f.finished(true);
        f.unmark();
        [102, 200, 100].iter().for_each(|&c| f.mark(ChannelId::Ch2, c));
        let tip = |top: i8| Span { top, bottom: top - (TIP_ROWS - 1) };
        assert_eq!(f.tips()[99..105], [EMPTY, tip(60), tip(60), tip(20), tip(20), EMPTY]);
        assert_eq!(f.tips()[199..206], [EMPTY, tip(40), tip(40), EMPTY, EMPTY, EMPTY, EMPTY]);
    }

    /// Tips of the two spectra in one column whose traces do not cover each other take turns: both
    /// are seen.
    #[test]
    fn tips_apart_on_flat_traces_take_turns() {
        let flat = |top: i8| [Span { top, bottom: top - 1 }; SPAN_COLS];
        let mut f = FrameUpload::new();
        f.start();
        *f.cur_mut() = [flat(60), flat(20)];
        f.finished(true);
        f.unmark();
        [ChannelId::Ch2, ChannelId::Ch1].iter().for_each(|&of| f.mark(of, 100));
        assert_eq!(f.tips()[100..102], [flat(60)[0], flat(20)[0]]);
    }

    /// An upload writes 902 port words: lanes 0, 1, 2 reach the front, no overrun; S 3 = lane 2.
    #[test]
    fn uploads_three_lanes() {
        let (mut p, mut f) = (SpanPort::bus(), FrameUpload::new());
        run(&mut f, &mut p, [1, 2, 3], true);
        assert_eq!(data_writes(&p), 900);
        assert_eq!(p.log().iter().filter(|a| a.0 == 'w').count(), 902);
        for (k, s) in [1u32, 2, 3].iter().enumerate() {
            assert_eq!(p.front(k), &words(&lane(*s))[..], "lane {k}");
        }
        assert_eq!(f.shown_lane2(), &lane(3));
        assert!(f.shown_lane2_valid());
        clean(&p);
    }

    /// A run without a lane-2 owner (Math and Trend off) uploads lane 2 EMPTY (the trace of the run
    /// before goes).
    #[test]
    fn run_without_owner_clears_lane2() {
        let (mut p, mut f) = (SpanPort::bus(), FrameUpload::new());
        run(&mut f, &mut p, [6, 7, 8], true);
        run(&mut f, &mut p, [9, 10, 0], false);
        assert!(p.front(2).iter().all(|&w| w == EMPTY_WORD));
        assert_eq!(p.front(1), &words(&lane(10))[..]);
        clean(&p);
    }

    /// One lane-2 buffer: a run's lane-2 read is refused while a frame is still owed (swap
    /// pending); once that frame is up the read goes ahead: nothing dropped, S 3 lines invalid
    /// until the next upload, which is whole.
    #[test]
    fn lane2_claim_waits_for_the_owed_frame() {
        let (mut p, mut f) = (SpanPort::bus(), FrameUpload::new());
        // frame A up, its swap pending
        f.start();
        *f.cur_with_lane2().unwrap().1 = lane(11);
        f.finished(true);
        assert!(f.pass(&mut p, true).uploaded && p.pending());
        // frame B finished while pending: owed
        f.start();
        *f.cur_with_lane2().unwrap().1 = lane(12);
        f.finished(true);
        assert!(!f.pass(&mut p, true).uploaded && f.owed());
        // run C: its lane-2 read waits while B is owed (B untouched), then goes ahead after B's
        // upload
        f.start();
        assert!(f.cur_with_lane2().is_none() && f.owed());
        assert!(!f.pass(&mut p, true).uploaded);
        p.frame();
        assert!(f.pass(&mut p, true).uploaded && !f.owed());
        p.frame();
        assert_eq!(p.front(2), &words(&lane(12))[..], "B went up with its own lane 2");
        let (cur, l2) = f.cur_with_lane2().expect("B is up");
        (*cur, *l2) = ([lane(13), lane(14)], lane(15));
        assert!(!f.shown_lane2_valid());
        assert_eq!(f.take_dropped(), 0);
        f.finished(true);
        assert!(f.pass(&mut p, true).uploaded);
        p.frame();
        assert!(f.shown_lane2_valid());
        assert_eq!(p.front(0), &words(&lane(13))[..]);
        assert_eq!(p.front(2), &words(&lane(15))[..]);
        assert_eq!(f.take_dropped(), 0);
        clean(&p);
    }

    /// Sub-sample trigger alignment (trig_align) on the display reads: a 20 MHz sine on each
    /// channel, whose level crossing lies `early` samples before the trigger sample. The trigger
    /// lane stores the skip of its own crossing (nominal - round(early * ratio) + 1) and the other
    /// lane takes it. With both channels in phase both lanes draw the same spans; with two phases
    /// the skip follows the trigger lane (a read that took the other lane draws a trace that
    /// jitters with the trigger channel). display_math draws CH1 / CH2 as the plain read does and
    /// stores the same skip; no crossing (flat record) = the nominal read (no edge).
    #[test]
    fn aligned_reads_follow_the_trigger_lanes_skip() {
        use scope_core::chan_math::Op;
        let (acq, win, math, count, lead) = interp_math(Op::Add, 0);
        assert_eq!(lead, 0, "Add has no filter lead");
        let (src, ratio) = win.interp_source().expect("tb 0 is INTERP");
        assert!(ratio >= trig_align::MIN_RATIO, "{win:?}");
        assert_eq!(count, src.win_len);
        let ti = f64::from(trig_align::trig_index(&win, &acq));
        // source point k = record sample src.win_start + k; rising zero crossing at ti - early
        let sine = |early: [f64; 2]| {
            fifo(false, move |ch, k| {
                let ph = 2.0 * core::f64::consts::PI * (k as f64 - (ti - early[ch])) / 12.5;
                (60.0 * ph.sin()).round() as i32
            })
        };
        let y = ChanY::default();
        let edge = trig_align::Edge { level: 0, falling: false };
        // + 1: column o draws the outputs o - 1 and o, the drawn edge is one column
        //   right of the outputs
        let want = |early: f64| {
            trig_align::nominal_skip(&win, ratio) - ((early * f64::from(ratio)).round() as u16) + 1
        };
        for early in [[0.37, 0.37], [0.37, 0.81]] {
            let nominal = lanes(&mut sine(early), &acq, &win, [y; 2], &mut Align::default());
            let mut skips = [0; 2];
            for lane in [0u8, 1] {
                let own = lane as usize;
                let mut al = Align { edge: Some(edge), lane, skip: None, held: None, other: None };
                let mut bus = sine(early);
                let plain = lanes(&mut bus, &acq, &win, [y; 2], &mut al);
                assert_eq!(bus.pops, count as usize);
                skips[own] = al.skip.expect("the crossing is found");
                // the skip puts the drawn edge (trig_align::crossing_out: the line fit of the drawn
                // outputs) on column 150; above ratio 16 the drawn staircase lags the samples'
                // crossing by up to one output
                assert!(
                    skips[own].abs_diff(want(early[own])) <= 1,
                    "{early:?} lane {lane} ratio {ratio}: skip {}, want {} +-1",
                    skips[own],
                    want(early[own])
                );
                assert_ne!(nominal[own], plain[own]);
                // the channels exchanged and the trigger with them: the same traces, exchanged
                let mut swapped =
                    Align { edge: Some(edge), lane: 1 - lane, skip: None, held: None, other: None };
                let mut bus = sine([early[1], early[0]]);
                let [b, a] = lanes(&mut bus, &acq, &win, [y; 2], &mut swapped);
                assert_eq!((swapped.skip, [a, b]), (al.skip, plain), "{early:?} lane {lane}");
                // the Math read of the same window
                let (mut out, mut l2) = ([[EMPTY; SPAN_COLS]; 2], [EMPTY; SPAN_COLS]);
                let mut am = Align { edge: Some(edge), lane, skip: None, held: None, other: None };
                let mut bus = sine(early);
                display_math(
                    &mut bus,
                    &DisplayRead { win: &win, acq: &acq, part: Partial::Whole },
                    (0, count),
                    math,
                    MathLanes { channels: &mut out, y: [y, y], math: &mut l2 },
                    None,
                    &mut am,
                )
                .unwrap();
                assert_eq!((am.skip, out), (al.skip, plain), "{early:?} trigger lane {lane}");
                assert_eq!(bus.pops, count as usize);
                if early[0] == early[1] {
                    assert_eq!(plain[0], plain[1], "the other lane takes the trigger lane's skip");
                }
            }
            assert_eq!(skips[0] == skips[1], early[0] == early[1], "{early:?}: skips {skips:?}");
        }
        // no crossing near the trigger sample: the nominal read
        let flat = || fifo(false, |_, _| 20);
        let mut al = Align { edge: Some(edge), lane: 0, skip: None, held: None, other: None };
        let f = lanes(&mut flat(), &acq, &win, [y; 2], &mut al);
        let g = lanes(&mut flat(), &acq, &win, [y; 2], &mut Align::default());
        assert_eq!((al.skip, f), (Some(trig_align::nominal_skip(&win, ratio)), g));
    }

    /// An INTERP window of `acq` with the Math op `op` on a lane at position `pos`: the window, the
    /// Math, the pops of its read (the lead included) and the lead.
    fn interp_math(
        op: scope_core::chan_math::Op,
        pos: i32,
    ) -> (Acq, Window, scope_core::chan_math::Math, u16, u16) {
        use scope_core::chan_math::{Lane, Math, display_read};
        let acq = Acq {
            tb: Tb::Ns5,
            depth: Depth::K4,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        let win = Window::of(&acq);
        assert!(win.interp_source().is_some(), "tb 0 is INTERP");
        let lane = Lane { pos, vdiv_uv: 1_000_000 };
        let math = Math::new(op, lane, lane);
        let (read, lead) = display_read(&math, &win, &acq);
        (acq, win, math, read.win_len, lead)
    }

    /// The low-pass Math trace of a constant source code 40 at position 20 is the ground-referenced
    /// 40 - 20 = 20 in every drawn column (the filter runs on codes above the position and the
    /// drawn code is taken back to it).
    #[test]
    fn lpf_interp_trace_is_referenced_to_the_source_position() {
        use scope_core::chan_math::Op;
        for op in [Op::Lpf1, Op::Lpf2] {
            let (acq, win, math, count, _) = interp_math(op, 20);
            let mut bus = fifo(false, |_, _| 40);
            let y = ChanY::default();
            let (mut out, mut l2) = ([[EMPTY; SPAN_COLS]; 2], [EMPTY; SPAN_COLS]);
            display_math(
                &mut bus,
                &DisplayRead { win: &win, acq: &acq, part: Partial::Whole },
                (0, count),
                math,
                MathLanes { channels: &mut out, y: [y, y], math: &mut l2 },
                None,
                &mut Align::default(),
            )
            .unwrap();
            let drawn = l2.iter().filter(|s| !s.is_empty()).count();
            assert!(drawn >= SPAN_COLS - 2, "{op:?}: {drawn} columns drawn");
            assert!(
                l2.iter().filter(|s| !s.is_empty()).all(|s| (s.top, s.bottom) == (20, 20)),
                "{op:?}: {l2:?}"
            );
        }
    }

    /// A cut record whose first written sample lies inside the filter's lead: the lead's unwritten
    /// samples are popped and not filtered, the read pops exactly `count` words, and the constant
    /// trace is as without the cut.
    #[test]
    fn lpf_interp_cut_record_inside_the_lead_pops_the_count() {
        use scope_core::chan_math::Op;
        let (acq, win, math, count, lead) = interp_math(Op::Lpf1, 20);
        assert!(lead >= 8, "lead {lead}");
        let start = scope_core::window::take_window(&win).first() - i32::from(lead);
        let depth = acq.depth.samples();
        let samples =
            scope_core::window::Samples::within(start + i32::from(lead) / 2, depth as i32, depth);
        let part = Partial::Cut { samples, triggered: true };
        // the unwritten lead holds another code: filtered, it would start the trace off 20
        let stale = usize::from(lead) / 2;
        let mut bus = fifo(false, move |_, k| if k < stale { -90 } else { 40 });
        let y = ChanY::default();
        let (mut out, mut l2) = ([[EMPTY; SPAN_COLS]; 2], [EMPTY; SPAN_COLS]);
        display_math(
            &mut bus,
            &DisplayRead { win: &win, acq: &acq, part },
            (0, count),
            math,
            MathLanes { channels: &mut out, y: [y, y], math: &mut l2 },
            None,
            &mut Align::default(),
        )
        .unwrap();
        assert_eq!(bus.pops, count as usize);
        assert!(l2.iter().filter(|s| !s.is_empty()).count() >= SPAN_COLS - 2);
        assert!(
            l2.iter().filter(|s| !s.is_empty()).all(|s| (s.top, s.bottom) == (20, 20)),
            "{l2:?}"
        );
    }

    /// The drawn edge of `edge(c)` (the code at `c` samples after its level-0 crossing) in every
    /// INTERP setting of the setting matrix (timebase x depth x channels), at 24 sub-sample phases
    /// of the crossing (the trigger sample = the first sample at or above the level, as the FPGA
    /// fires): it averages within 1.0 column of the trigger column 150 and wanders by at most 1.1
    /// column. The skip is whole outputs (columns), so even without noise the drawn edge wanders by
    /// up to 1.0 column; the last 0.1: crossing_out's band (the samples' extent) and this measure's
    /// (the drawn extent) cut the staircase of ratio > 16 at different steps.
    fn edge_sits_at_the_trigger_column(edge: impl Fn(f64) -> i32) {
        const PHASES: usize = 24;
        let level = trig_align::Edge { level: 0, falling: false };
        let (mut settings, mut bad) = (0, Vec::new());
        for tb in Tb::ALL {
            for depth in Depth::ALL {
                for ch_on in [[true, true], [true, false], [false, true]] {
                    let acq = Acq {
                        tb,
                        depth,
                        ch_on,
                        mode: AcqMode::Sample,
                        split: 0,
                        seg_choice: 0,
                        lp: 0,
                    };
                    let win = Window::of(&acq);
                    let Some((_, ratio)) = win.interp_source() else { continue };
                    // the trigger lane = the first shown one
                    let lane = usize::from(!ch_on[0]);
                    settings += 1;
                    let ti = f64::from(trig_align::trig_index(&win, &acq));
                    let cols: Vec<f64> = (0..PHASES)
                        .map(|j| {
                            let tc = ti - j as f64 / PHASES as f64;
                            let mut bus =
                                fifo(acq.derive().regs.single(), |_, k| edge(k as f64 - tc));
                            let mut al = Align {
                                edge: Some(level),
                                lane: lane as u8,
                                skip: None,
                                held: None,
                                other: None,
                            };
                            let y = [ChanY::default(); 2];
                            let out = lanes(&mut bus, &acq, &win, y, &mut al);
                            drawn_edge_column(&out[lane], 0.0).unwrap_or(f64::NAN)
                        })
                        .collect();
                    let mean = cols.iter().sum::<f64>() / PHASES as f64;
                    let spread = cols.iter().cloned().fold(f64::MIN, f64::max)
                        - cols.iter().cloned().fold(f64::MAX, f64::min);
                    if !((mean - 150.0).abs() <= 1.0 && spread <= 1.1) {
                        bad.push(std::format!(
                            "tb {tb:?} {depth:?} {ch_on:?} ratio {ratio} win_len {}: mean {mean:.2} spread {spread:.2}",
                            win.win_len
                        ));
                    }
                }
            }
        }
        assert!(settings > 0);
        assert!(
            bad.is_empty(),
            "{} of {settings} INTERP settings off the trigger column:\n{}",
            bad.len(),
            bad.join("\n")
        );
    }

    /// A 2.5-sample rising edge of +-90 codes.
    #[test]
    fn drawn_ramp_sits_at_the_trigger_column_for_every_interp_setting() {
        edge_sits_at_the_trigger_column(|c| (90.0 * c / 1.25).round().clamp(-90.0, 90.0) as i32);
    }

    /// The recorded edge (`UNIT_EDGE`, 40 columns per sample), its interpolation staircase smoothed
    /// to the line through the steps' centre columns.
    #[test]
    fn recorded_edge_sits_at_the_trigger_column_for_every_interp_setting() {
        let (f, c0) = edge_line(&UNIT_EDGE);
        edge_sits_at_the_trigger_column(|c| f(c0 + c * 40.0).round() as i32);
    }

    /// Every trigger kind that fires on a crossing is drawn with that crossing at the trigger
    /// column, wherever it lies between two samples: without it the picture jumps sideways by up to
    /// a sample from record to record. (kind, slope, threshold crossed, falling); level 10, band 25
    /// codes (-2 ..= 23), hysteresis 12.
    #[test]
    fn the_crossing_of_every_kind_sits_at_the_trigger_column() {
        use Slope::{Falling, Rising};
        use TrigKind::{Edge, Pulse, Runt, Slope as Transition, Window as Band};
        use scope_core::acq::{Hyst, Slope, Trig, TrigKind, TrigQual};
        let kinds = [
            (Edge, Rising, 10, false),
            (Pulse, Rising, -2, true),
            (Pulse, Falling, 22, false),
            (Runt, Rising, -2, true),
            (Runt, Falling, 23, false),
            (Transition, Rising, 23, false),
            (Transition, Falling, -2, true),
            (Band, Rising, 23, false),
            (Band, Rising, -2, true),
            (Band, Falling, 2, false),
            (Band, Falling, 19, true),
        ];
        let acq = Acq {
            tb: Tb::Ns5,
            depth: Depth::K4,
            ch_on: [true, false],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        let win = Window::of(&acq);
        let ti = f64::from(trig_align::trig_index(&win, &acq));
        for (kind, slope, threshold, falling) in kinds {
            let trig = Trig {
                slope,
                level: 10,
                hyst: [Hyst { codes: 12, past: 0 }; 2],
                qual: TrigQual { kind, band: 1, ..TrigQual::EDGE },
                ..scope_core::setup::Setup::default().trig()
            };
            let [edge, other] = trig_align::Edge::of(&trig, 115, None);
            // 20 columns per sample, 40 on the HDS2202: there a step of the 16-phase interpolation
            // is 2.5 columns wide, so the drawn edge is up to a column off
            for quarter in 0..4 {
                let at = ti - f64::from(quarter) / 4.0;
                let step = if falling { -8.0 } else { 8.0 };
                let code = |_, k| {
                    (f64::from(threshold) + step * (k as f64 - at)).round().clamp(-100.0, 100.0)
                        as i32
                };
                let mut bus = fifo(acq.derive().regs.single(), code);
                let mut al = Align { edge, other, lane: 0, skip: None, held: None };
                let out = lanes(&mut bus, &acq, &win, [ChanY::default(); 2], &mut al);
                let column = drawn_edge_column(&out[0], f64::from(threshold)).unwrap_or(f64::NAN);
                assert!(
                    (column - 150.0).abs() <= 1.0,
                    "{kind:?} {slope:?} at {threshold}, {quarter}/4 sample: column {column:.2}"
                );
            }
        }
    }

    /// The edge position as the unit check (the unit script's `crossing`) and the eye take it:
    /// least-squares line through the column mid points within +-25 % of the drawn extent around
    /// `level`, its crossing of `level` (a staircase of the 16-phase interpolation, ratio > 16, is
    /// measured by its middle, not by its steps). None = < 2 points.
    fn drawn_edge_column(out: &[Span; SPAN_COLS], level: f64) -> Option<f64> {
        let cols: std::vec::Vec<(f64, f64)> = out
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.is_empty())
            .map(|(c, s)| (c as f64, (f64::from(s.top) + f64::from(s.bottom)) / 2.0))
            .collect();
        let hi =
            f64::from(out.iter().filter(|s| !s.is_empty()).map(|s| s.top.max(s.bottom)).max()?);
        let lo =
            f64::from(out.iter().filter(|s| !s.is_empty()).map(|s| s.top.min(s.bottom)).min()?);
        let band = 0.25 * (hi - lo);
        let pts: std::vec::Vec<(f64, f64)> =
            cols.into_iter().filter(|&(_, y)| (y - level).abs() <= band).collect();
        if pts.len() < 2 {
            return None;
        }
        let n = pts.len() as f64;
        let (mx, my) =
            (pts.iter().map(|p| p.0).sum::<f64>() / n, pts.iter().map(|p| p.1).sum::<f64>() / n);
        let sxx: f64 = pts.iter().map(|p| (p.0 - mx).powi(2)).sum();
        let slope = pts.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum::<f64>() / sxx;
        Some(mx + (level - my) / slope)
    }

    /// A 5 ns/div edge recorded on a unit (CH1 = S 1, GEN PULS 100 kHz RISE=20, INTERP ratio 40,
    /// column c = points c - 1 and c): the drawn point of columns 0..300 (the code shared by the
    /// spans of columns c and c + 1), codes.
    #[rustfmt::skip]
    const UNIT_EDGE: [i8; 300] = [
        -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -49, -49, -49, -49, -49, -49, -49, -49, -49, -49, -49, -49,
        -49, -49, -49, -49, -49, -49, -49, -49, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50,
        -51, -51, -51, -51, -51, -51, -51, -51, -51, -51, -51, -51, -51, -51, -51, -51, -51, -51, -51, -51, -51, -51, -51, -50, -50, -50, -50, -50,
        -49, -49, -48, -48, -48, -47, -47, -46, -46, -46, -44, -44, -43, -43, -43, -41, -41, -40, -40, -40, -38, -38, -36, -36, -36, -34, -34, -32,
        -32, -32, -30, -30, -28, -28, -28, -26, -26, -24, -24, -24, -21, -21, -19, -19, -19, -17, -17, -14, -14, -14, -12, -12, -10, -10, -10, -8,
        -8, -6, -6, -6, -4, -4, -2, -2, -2, 0, 0, 2, 2, 2, 4, 4, 6, 6, 6, 8, 8, 10, 10, 10, 12, 12, 14, 14, 14, 16, 16, 18, 18, 18, 19, 19, 21, 21,
        21, 23, 23, 24, 24, 24, 26, 26, 27, 27, 27, 28, 28, 30, 30, 30, 31, 31, 32, 32, 32, 33, 33, 34, 34, 34, 35, 35, 36, 36, 36, 37, 37, 37, 37,
        37, 38, 38, 38, 38, 38, 39, 39, 39, 39, 39, 39, 39, 39, 39, 39, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40,
        40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 41, 41, 41, 41, 41, 41, 41, 41, 41, 41, 41, 41,
        41, 42, 42, 42, 42, 42, 42, 42, 43, 43, 43, 43, 43, 43, 43, 43, 43
    ];

    /// The recorded edge without the steps of its interpolation: the line through the (centre
    /// column, value) of each run of equal drawn points, and the column where it crosses 0.
    fn edge_line(edge: &[i8]) -> (impl Fn(f64) -> f64, f64) {
        let mut steps: Vec<(f64, f64)> = Vec::new();
        let mut a = 0;
        for c in 1..=edge.len() {
            if c == edge.len() || edge[c] != edge[a] {
                steps.push(((a + c - 1) as f64 / 2.0, f64::from(edge[a])));
                a = c;
            }
        }
        let f = move |col: f64| -> f64 {
            match steps.iter().position(|s| s.0 >= col) {
                Some(0) => steps[0].1,
                None => steps[steps.len() - 1].1,
                Some(i) => {
                    let (p, q) = (steps[i - 1], steps[i]);
                    p.1 + (q.1 - p.1) * (col - p.0) / (q.0 - p.0)
                }
            }
        };
        let c0 = (1..2400)
            .map(|i| 100.0 + f64::from(i) / 24.0)
            .find(|&c| f(c) >= 0.0)
            .expect("recorded edge crosses 0");
        (f, c0)
    }

    /// Drawn point `i` of an INTERP window read from the source samples `x(k)` (k = the read's pop
    /// index): point n lies (n - win_len / 2) / r samples after the trigger sample, source index 3
    /// + SPARE + half_span; the 8 taps of phase floor(16 k / r), rounded half up.
    fn interp_point(win: &Window, ratio: u16, i: i32, x: &dyn Fn(i32) -> i32) -> i32 {
        use scope_core::interp::{COEF, TAPS};
        let r = i32::from(ratio);
        let at = (i32::from(trig_align::SPARE) + win.half_span() as i32) * r + i
            - i32::from(win.win_len) / 2;
        let (first, taps) = (at / r, &COEF[(16 * (at % r) / r) as usize]);
        let sum: i32 = (0..TAPS).map(|t| i32::from(taps[t]) * x(first + t as i32)).sum();
        (f64::from(sum) / 16384.0 + 0.5).floor().clamp(-128.0, 127.0) as i32
    }

    /// The spans of a window whose first `points` points are read, point n at row `point(n)`
    /// (clamped to the screen): point n belongs to column floor(300 n / win_len); a column spans
    /// its points and the point before them (ZIP: its own points, then `zip_joined`). A column is
    /// drawn when its last point is read.
    fn point_spans(win: &Window, points: i32, point: impl Fn(i32) -> i32) -> [Span; SPAN_COLS] {
        let n = i32::from(win.win_len);
        let row: Vec<i8> = (0..points).map(|i| point(i).clamp(-100, 99) as i8).collect();
        let zip = matches!(win.mode, scope_core::window::Mode::Zip(_));
        let spans = core::array::from_fn(|col| {
            let mut own = (0..n).filter(|i| i * SPAN_COLS as i32 / n == col as i32);
            let Some(first) = own.next() else { return EMPTY };
            let last = own.next_back().unwrap_or(first);
            if last >= points {
                return EMPTY;
            }
            let lo = if zip { first } else { (first - 1).max(0) };
            let shown = &row[lo as usize..=last as usize];
            Span { top: *shown.iter().max().unwrap(), bottom: *shown.iter().min().unwrap() }
        });
        if zip { scope_core::spans::zip_joined(&spans) } else { spans }
    }

    /// The trace of one channel for a read of `count` words with the samples `x(k)`, computed
    /// without the readers and ColumnSpans: PASS and ZIP points as read, INTERP points by
    /// `interp_point`, each at row `row(code)`.
    fn expected_lane(
        win: &Window,
        count: u16,
        x: &dyn Fn(i32) -> i32,
        row: &dyn Fn(i32) -> i32,
    ) -> [Span; SPAN_COLS] {
        match win.interp_source() {
            Some((_, r)) => {
                point_spans(win, i32::from(win.win_len), |i| row(interp_point(win, r, i, x)))
            }
            None => point_spans(win, i32::from(count), |i| row(x(i))),
        }
    }

    /// The Math trace for a read of `count` words with the samples `a(k)`, `b(k)`, computed without
    /// the pair stream: PASS and INTERP combine the two channels' points with `code`; the ZIP
    /// points 2i, 2i + 1 = the lowest and the highest code of any pair out of the two extremes of
    /// each channel.
    fn expected_math(
        win: &Window,
        count: u16,
        [a, b]: [&dyn Fn(i32) -> i32; 2],
        code: &dyn Fn(i32, i32) -> i32,
    ) -> [Span; SPAN_COLS] {
        use scope_core::window::Mode;
        let points = i32::from(count);
        match win.mode {
            Mode::Interp(r) => point_spans(win, i32::from(win.win_len), |i| {
                code(interp_point(win, r, i, a), interp_point(win, r, i, b))
            }),
            Mode::Pass => point_spans(win, points, |i| code(a(i), b(i))),
            Mode::Zip(_) => point_spans(win, points, |i| {
                let (j, k) = (i & !1, i | 1);
                let corners = [(j, j), (j, k), (k, j), (k, k)].map(|(p, q)| code(a(p), b(q)));
                if i == j { *corners.iter().min().unwrap() } else { *corners.iter().max().unwrap() }
            }),
        }
    }

    /// CH1, CH2 and their sum for PASS, ZIP and INTERP windows, every column as `expected_lane` /
    /// `expected_math` computes it from the input samples. The Math read draws the lanes as the
    /// read without Math does, also with a position and a scale on CH2, whose trace is the one of
    /// its own ChanY.
    #[test]
    fn display_math_draws_both_lanes_and_their_sum() {
        use scope_core::chan_math::{Lane, Math, Op};
        use scope_core::window::Mode;
        let (a, b) = (|k: i32| k * 7 % 160 - 80, |k: i32| 60 - k * 3 % 120);
        let read = || fifo(false, move |ch, k| if ch == 0 { a(k as i32) } else { b(k as i32) });
        let (y1, y2) = (ChanY::default(), ChanY { off: 3, scale: 900, pos: -20 });
        let math = Math::new(
            Op::Add,
            Lane { pos: 0, vdiv_uv: 1_000_000 },
            Lane { pos: 0, vdiv_uv: 1_000_000 },
        );
        let acq_of = |tb: Tb| Acq {
            tb,
            depth: Depth::K4,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        let pass_tb =
            Tb::ALL.into_iter().find(|&tb| Window::of(&acq_of(tb)).mode == Mode::Pass).unwrap();
        let mut modes = [0; 3];
        for tb in [Tb::Ns5, Tb::Ns50, Tb::Us500, pass_tb] {
            let acq = acq_of(tb);
            let win = Window::of(&acq);
            modes[match win.mode {
                Mode::Pass => 0,
                Mode::Zip(_) => 1,
                Mode::Interp(_) => 2,
            }] += 1;
            let count = scope_core::window::take_pops(&win);
            let what = std::format!("tb {tb:?}");
            let plain = lanes(&mut read(), &acq, &win, [y1; 2], &mut Align::default());
            assert_eq!(plain[0], expected_lane(&win, count, &a, &|c| c), "{what}: CH1");
            assert_eq!(plain[1], expected_lane(&win, count, &b, &|c| c), "{what}: CH2");
            for y in [y1, y2] {
                let own = lanes(&mut read(), &acq, &win, [y1, y], &mut Align::default());
                let (mut out, mut sum) = ([[EMPTY; SPAN_COLS]; 2], [EMPTY; SPAN_COLS]);
                let mut bus = read();
                display_math(
                    &mut bus,
                    &DisplayRead { win: &win, acq: &acq, part: Partial::Whole },
                    (0, count),
                    math,
                    MathLanes { channels: &mut out, y: [y1, y], math: &mut sum },
                    None,
                    &mut Align::default(),
                )
                .unwrap();
                assert_eq!(bus.pops, count as usize, "{what}: one read");
                assert_eq!(out, own, "{what}: the lanes beside Math");
                let want = expected_math(&win, count, [&a, &b], &|a, b| a + b);
                assert_eq!(sum, want, "{what}: Math trace on lane 2");
            }
        }
        assert!(modes.iter().all(|&n| n > 0), "PASS, ZIP and INTERP windows: {modes:?}");
    }

    /// The 4K Sample-mode acquisition of timebase `tb`, both channels on, of
    /// `lpf_math_lane_ripple_is_the_single_pole_gain`.
    fn lpf_acq_of(tb: Tb) -> Acq {
        Acq {
            tb,
            depth: Depth::K4,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        }
    }

    /// The bus after the read `read` of a record with CH1 = `x` and its trigger in the middle.
    fn lpf_taken(acq: &Acq, x: &[i8], read: &Window) -> RegFile<fpga_model::Take> {
        use crate::window;
        use fpga_model::{Fmt, Record, Take};
        use scope_core::window::Place;
        let quiet = std::vec![0; x.len()];
        let record = Record::new(
            Fmt::Dual,
            acq.derive().regs.ring_log2(),
            0,
            [x, &quiet],
            Some((x.len() / 2, 0)),
        );
        let mut b = RegFile::with(Take::held(
            std::vec![record],
            regs::status::STOPPED | regs::status::DONE_ANY,
        ));
        window::write(&mut b, read, Place::of(acq, false));
        let mut claim = scope_core::readout::test_claim(scope_core::readout::Holder::TakeRun);
        window::take(&mut b, &mut claim);
        assert!(window::ready(&mut b, &claim));
        b
    }

    /// The reference single-pole IIR (f64, gain `a` per sample) run over `x` from the record start,
    /// rounded to codes.
    fn lpf_reference(x: &[i8], a: f64) -> Vec<i8> {
        let mut yr = f64::from(x[0]);
        x.iter()
            .map(|&v| {
                yr += (f64::from(v) - yr) * a;
                yr.round() as i8
            })
            .collect()
    }

    /// Peak-to-peak of the drawn columns right of column 30 of a lane.
    fn lpf_pp(l: &[Span; SPAN_COLS]) -> i32 {
        let d: Vec<&Span> = l[30..].iter().filter(|s| !s.is_empty()).collect();
        assert!(d.len() >= 250, "drawn columns {}", d.len());
        d.iter().map(|s| i32::from(s.top)).max().unwrap()
            - d.iter().map(|s| i32::from(s.bottom)).min().unwrap()
    }

    /// Math = LPF1 of a sine record (amplitude 60 codes, period 11 samples at Fs/22, 200 at Fs/399:
    /// about twice the cutoff; INTERP 100) in one ZIP, one PASS and one INTERP time base (4K,
    /// Sample). Right of column 30 the Math lane's peak-to-peak / CH1's = the single-pole |H| at
    /// the sine's frequency within +-10 % (the filter runs per record sample, so its cutoff is the
    /// promised fraction of the sample rate in every window mode). The left 30 columns are within 2
    /// codes of a reference IIR (f64) run from the record start and drawn the same way (the display
    /// window's samples; ZIP = a PASS window of its span), so the read's lead hides the filter's
    /// start.
    #[test]
    fn lpf_math_lane_ripple_is_the_single_pole_gain() {
        use crate::window;
        use scope_core::chan_math::{CUTOFF_SHIFTS, Lane, Math, Op, display_read};
        use scope_core::window::{Mode, take_window};
        let mode = |tb: Tb| Window::of(&lpf_acq_of(tb)).mode;
        let tbs = Tb::ALL.into_iter();
        let interp_tb = tbs
            .clone()
            .filter(|&tb| matches!(mode(tb), Mode::Interp(_)))
            .max_by_key(|&tb| Window::of(&lpf_acq_of(tb)).span())
            .unwrap();
        let pass_tb = tbs.clone().find(|&tb| mode(tb) == Mode::Pass).unwrap();
        let zip_tb = tbs.clone().find(|&tb| matches!(mode(tb), Mode::Zip(_))).unwrap();
        for tb in [zip_tb, pass_tb, interp_tb] {
            for cutoff in [0u8, 4] {
                let acq = lpf_acq_of(tb);
                let win = Window::of(&acq);
                let k = i32::from(CUTOFF_SHIFTS[cutoff as usize]);
                // the INTERP screen holds ~150 samples: one period of 100 (|H| 0.24) fits right of
                // column 30
                let period = match (cutoff, win.mode) {
                    (0, _) => 11.0,
                    (_, Mode::Interp(_)) => 100.0,
                    _ => 200.0,
                };
                let w = 2.0 * core::f64::consts::PI / period;
                let x: Vec<i8> = (0..acq.depth.samples())
                    .map(|s| (60.0 * (w * f64::from(s)).sin()).round() as i8)
                    .collect();
                let math = Math::new(
                    Op::Lpf1,
                    Lane { pos: 0, vdiv_uv: 1_000_000 },
                    Lane { pos: 0, vdiv_uv: 1_000_000 },
                )
                .with_cutoff(cutoff);
                let (read, _) = display_read(&math, &win, &acq);
                let count = read.win_len;
                let mut bus = lpf_taken(&acq, &x, &read);
                let mut out = [[EMPTY; SPAN_COLS]; 2];
                let y = ChanY::default();
                let mut l2 = [EMPTY; SPAN_COLS];
                display_math(
                    &mut bus,
                    &DisplayRead { win: &win, acq: &acq, part: Partial::Whole },
                    (0, count),
                    math,
                    MathLanes { channels: &mut out, y: [y, y], math: &mut l2 },
                    None,
                    &mut Align::default(),
                )
                .unwrap();
                out[1] = l2; // the Math trace is the lane judged below
                assert_eq!(
                    (bus.window.words, bus.pops),
                    (count, u32::from(count)),
                    "tb {tb:?}: the read = its window"
                );
                let a = 1.0 / f64::from(1 << k);
                let h = a / (1.0 - 2.0 * (1.0 - a) * w.cos() + (1.0 - a) * (1.0 - a)).sqrt();
                let ratio = f64::from(lpf_pp(&out[1])) / f64::from(lpf_pp(&out[0]));
                assert!(
                    (ratio / h - 1.0).abs() <= 0.10,
                    "tb {tb:?} {win:?} k {k}: ripple ratio {ratio:.3} vs |H| {h:.3}"
                );
                // The reference IIR from the record start, drawn from the display window's samples
                let r = lpf_reference(&x, a);
                let rw = match win.mode {
                    Mode::Zip(_) => Window::new(Mode::Pass, win.first(), win.span() as u16),
                    _ => win,
                };
                let src = take_window(&rw);
                let mut rb = lpf_taken(&acq, &r, &src);
                let mut want = [EMPTY; SPAN_COLS];
                let mut cs =
                    ColumnSpans::new(&mut want, y, Style::of(win.mode), rw.win_len, (0, 0));
                window::window_points(
                    &mut rb,
                    false,
                    &rw,
                    scope_core::window::Samples::whole(acq.depth.samples()),
                    src.win_len,
                    None,
                    |[c, _]| cs.push(c),
                );
                for c in 0..30 {
                    let (g, e) = (out[1][c], want[c]);
                    assert!(
                        (i32::from(g.top) - i32::from(e.top)).abs() <= 2
                            && (i32::from(g.bottom) - i32::from(e.bottom)).abs() <= 2,
                        "tb {tb:?} k {k} column {c}: {g:?} vs reference {e:?}"
                    );
                }
            }
        }
    }

    /// The burst read of `display_math` (two chunk slots, halves drawn during the bursts) draws
    /// every lane as `expected_lane` / `expected_math` computes it from the samples and pops
    /// `count` words: PASS and ZIP windows of every timebase, the three ops at equal and unequal
    /// V/div (one point's code: `Math::code`, proven over every code pair in chan_math), full and
    /// odd / short pop counts.
    #[test]
    fn display_math_bursts_draw_every_lane_from_the_samples() {
        use scope_core::chan_math::{Lane, Math, Op};
        let (a, b) = (|k: i32| k * 37 % 256 - 128, |k: i32| k * k * 11 % 251 - 125);
        let read = || fifo(false, move |ch, k| if ch == 0 { a(k as i32) } else { b(k as i32) });
        let (y1, y2) = (ChanY::default(), ChanY { off: 3, scale: 900, pos: -20 });
        let maths = [
            Math::new(
                Op::Add,
                Lane { pos: 0, vdiv_uv: 1_000_000 },
                Lane { pos: 0, vdiv_uv: 1_000_000 },
            ),
            Math::new(
                Op::Sub,
                Lane { pos: 30, vdiv_uv: 20_000 },
                Lane { pos: -40, vdiv_uv: 500_000 },
            ),
            Math::new(
                Op::Mul,
                Lane { pos: -10, vdiv_uv: 2_000 },
                Lane { pos: 25, vdiv_uv: 5_000_000 },
            ),
        ];
        let (mut zip, mut pass) = (0, 0);
        for tb in Tb::ALL {
            let acq = Acq {
                tb,
                depth: Depth::K4,
                ch_on: [true, true],
                mode: if tb.index() % 3 == 0 { AcqMode::Peak } else { AcqMode::Sample },
                split: 0,
                seg_choice: 0,
                lp: 0,
            };
            let win = Window::of(&acq);
            if win.interp_source().is_some() {
                continue;
            }
            match win.mode {
                scope_core::window::Mode::Zip(_) => zip += 1,
                _ => pass += 1,
            }
            let full = win.win_len;
            // ZIP windows pop whole (max, min) pairs: even counts only (PairStream::lane_a's PEAK
            // chunk rule)
            let odd_ok = !matches!(win.mode, scope_core::window::Mode::Zip(_));
            for count in [full, full - 1, 1, 2, 33, 34, 62, 64, 66, 96, 97]
                .into_iter()
                .filter(|c| odd_ok || c % 2 == 0)
            {
                for math in maths {
                    let (mut out, mut trace) = ([[EMPTY; SPAN_COLS]; 2], [EMPTY; SPAN_COLS]);
                    let mut bus = read();
                    display_math(
                        &mut bus,
                        &DisplayRead { win: &win, acq: &acq, part: Partial::Whole },
                        (0, count),
                        math,
                        MathLanes { channels: &mut out, y: [y1, y2], math: &mut trace },
                        None,
                        &mut Align::default(),
                    )
                    .unwrap();
                    let at = (tb, count, math.op());
                    assert_eq!(bus.pops, count as usize, "{at:?}: pops");
                    let ch1 = expected_lane(&win, count, &a, &|c| c);
                    assert_eq!(out[0], ch1, "{at:?}: CH1");
                    let row2 = |c: i32| (((c + 3) * 900) >> 10) - 20; // y2
                    let ch2 = expected_lane(&win, count, &b, &row2);
                    assert_eq!(out[1], ch2, "{at:?}: CH2");
                    let code = |a: i32, b: i32| i32::from(math.code(a as i8, b as i8));
                    let want = expected_math(&win, count, [&a, &b], &code);
                    assert_eq!(trace, want, "{at:?}: Math trace");
                }
            }
        }
        assert!(zip > 0 && pass > 0, "zip {zip} pass {pass}");
    }
}
