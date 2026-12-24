//! The bus sequences of `scope_core::spans` (the model and the pure parts are there; re-exported here).
pub use scope_core::spans::*;

use crate::meas_stream::code;
use crate::trig_align::{self, Align};
use crate::window::ChanY;
use core::ptr::addr_of_mut;

use crate::{Bus, regs};

/// The trace port writes of `words`, live traces and references alike: span_ptr = {lane [11:9], column 0}, then one
/// span_data word per column; the port wraps column 299 to column 0 of the next lane of the group (0 -> 1 -> 2, 3 -> .. -> 6).
#[inline(always)]
pub(crate) fn push_lanes<B: Bus>(bus: &mut B, lane: usize, words: impl Iterator<Item = u16>) {
    bus.set_ptr(regs::SPAN_PTR, (lane << 9) as u16);
    bus.push_all(regs::SPAN_DATA, words);
}

/// The port writes of one frame (no status check): the 300 words of lane 0, of lane 1 and of lane 2 (as `push_lanes`),
/// cmd_span_swap. 902 writes; the spans are read in place.
fn push_frame<B: Bus>(bus: &mut B, frame: &Frame, lane2: &[Span; SPAN_COLS]) {
    bus.set_ptr(regs::SPAN_PTR, 0);
    for lane in [&frame[0], &frame[1], lane2] {
        bus.push_all(regs::SPAN_DATA, lane.iter().map(|s| s.port_word()));
    }
    bus.strobe(regs::CMD_SPAN_SWAP);
}

/// STATUS [6] SPAN_PENDING: a swap of the span port's buffers is pending (the back buffer is the one about to be shown);
/// nothing may be written until it is done.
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

/// The two span frames and the way of a finished frame to the span port between runs, one per firmware, main loop only. The buffers are a ping-pong pair (no copy, no third frame):
///  - `cur` = the buffer the run fills and `Shadow::spans` reads (the finished frame until the next `start`);
///  - `shown` = the buffer last written to the span port (FRAME? S lines, `shown_valid`); `owed` = the buffer of a
///    finished frame not uploaded yet. A finished frame stays owed and unchanged while the next run fills the other
///    buffer (`start`: cur = the buffer not owed, else the one not shown); only a newer finished frame drops it.
///
/// Operations:
///  - `finished(draw)`: the frame in `cur` is final (a run ended with spans, or `redraw` changed lane 1); `draw` false
///    = XY, the frame goes up as all lanes EMPTY;
///  - `pass`, once per main-loop pass: the owed frame is uploaded; while a swap is pending it stays owed and is
///    retried on every later pass (no wait), so the last frame reaches the screen also when no run follows;
///  - without an acquisition setup an owed frame is dropped (counted), and after a setup existed one clear upload
///    (both lanes EMPTY) is owed until it succeeds: the clear is the last upload.
///
/// Every finished frame ends as exactly one of: uploaded (`PassResult::uploaded`), dropped (`take_dropped`) or still
/// owed (`owed`); a failed attempt is not counted. Only a run whose first write comes while a frame is still owed
/// fills the shown buffer: `shown_valid` is false until the next upload (the S lines are then partial).
///
/// Span lane 2: ONE more lane buffer `lane2` (600 B; a ping-pong pair would
/// cost 1200 B, over the stack-margin gate), owned by Math or Trend, EMPTY else; every upload then writes 902 words.
/// A run claims it at its first lane-2 write (`lane2_mut` / `cur_with_lane2`) or at `finished`: cleared to EMPTY. It is
/// never claimed while a frame it belongs to can still go up:
///  - mid-run (the Math read, `cur_with_lane2`): refused (None) while a frame is owed; the read waits for the upload
///    (`pass` retries every main-loop pass, the swap clears within one LCD frame), so Math on drops no more frames
///    than Math off;
///  - at the run's end (Trend's `lane2_mut` right before `finished`, or `finished` itself): an owed frame is then
///    superseded by this run's frame anyway (dropped and counted by `finished`) and no upload
///    comes between the claim and `finished`.
///
/// FRAME? S 3 lines (`shown_lane2`) are valid from the next upload on (`shown_lane2_valid`).
pub struct FrameUpload {
    bufs: [Frame; 2],
    cur: u8,
    claimed: bool,
    shown: u8,
    shown_ok: bool,
    owed: Option<u8>,
    owed_draw: bool,
    had_setup: bool,
    clear_owed: bool,
    dropped: u32,
    /// Span lane 2 (one buffer, see the type doc).
    lane2: [Span; SPAN_COLS],
    /// The running run has claimed (cleared) lane 2.
    lane2_claimed: bool,
    /// `lane2` = the lane 2 last written to the span port.
    lane2_shown_ok: bool,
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
            owed_draw: true,
            had_setup: false,
            clear_owed: false,
            dropped: 0,
            lane2: [EMPTY; SPAN_COLS],
            lane2_claimed: true,
            lane2_shown_ok: true,
        }
    }

    /// `new()` written field by field into `p` (the fw's .bss static: no 2.4 KB temp on the boot stack); the same values.
    ///
    /// # Safety
    /// `p` is valid for writes of a `FrameUpload` and aligned; it is fully initialized afterwards.
    pub unsafe fn init(p: *mut Self) {
        // SAFETY: the caller's `p`; every field is written exactly once (the `init_matches_new` test compares them).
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
            addr_of_mut!((*p).owed_draw).write(true);
            addr_of_mut!((*p).had_setup).write(false);
            addr_of_mut!((*p).clear_owed).write(false);
            addr_of_mut!((*p).dropped).write(0);
            let lane2: *mut Span = addr_of_mut!((*p).lane2).cast();
            for i in 0..SPAN_COLS {
                lane2.add(i).write(EMPTY);
            }
            addr_of_mut!((*p).lane2_claimed).write(true);
            addr_of_mut!((*p).lane2_shown_ok).write(true);
        }
    }

    /// The own spans of the last / running run (what `Shadow::spans` returns).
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

    /// A run starts. Nothing owed: `cur` = the buffer not shown, cleared now. A frame owed: it stays untouched and
    /// the run takes the other buffer (the shown one) only at its first write (`claim`), by when the owed frame has
    /// normally gone up (the swap clears within one LCD frame) and `shown` stays valid.
    #[inline(never)]
    pub fn start(&mut self) {
        self.claimed = false;
        self.lane2_claimed = false;
        if self.owed.is_none() {
            self.claim();
        }
    }

    /// The run's first write: `cur` = the buffer not owed (else the one not shown), cleared to EMPTY.
    fn claim(&mut self) {
        if !self.claimed {
            self.claimed = true;
            self.cur = 1 - self.owed.unwrap_or(self.shown);
            self.shown_ok &= self.cur != self.shown;
            self.bufs[self.cur as usize] = [[EMPTY; SPAN_COLS]; 2];
        }
    }

    /// The run's first lane-2 write: cleared to EMPTY. Callers: `cur_with_lane2` (nothing owed) and the end of the run
    /// (`lane2_mut` before `finished`, `finished`), where an owed frame is superseded by `finished` (see the type doc).
    fn claim_lane2(&mut self) {
        if !self.lane2_claimed {
            self.lane2_claimed = true;
            self.lane2_shown_ok = false;
            self.lane2 = [EMPTY; SPAN_COLS];
        }
    }

    /// Span lane 2 of the running run (Trend). Only right before `finished`
    /// (Trend draws at the run's end): a frame still owed goes at that `finished` (see the type doc).
    pub fn lane2_mut(&mut self) -> &mut [Span; SPAN_COLS] {
        self.claim_lane2();
        &mut self.lane2
    }

    /// `cur_mut` and lane 2 at once (the Math read writes CH1, CH2 and Math in one pass). None while a
    /// frame is owed (its lane 2 is this one buffer): the caller waits (see the type doc).
    pub fn cur_with_lane2(&mut self) -> Option<(&mut Frame, &mut [Span; SPAN_COLS])> {
        if self.owed.is_some() {
            return None;
        }
        self.claim();
        self.claim_lane2();
        Some((&mut self.bufs[self.cur as usize], &mut self.lane2))
    }

    /// The lane 2 last written to the span port (FRAME? S 3 lines).
    pub fn shown_lane2(&self) -> &[Span; SPAN_COLS] {
        &self.lane2
    }

    /// `shown_lane2` holds the whole last uploaded lane 2 (false from a run's lane-2 claim to the next upload).
    pub fn shown_lane2_valid(&self) -> bool {
        self.shown_ok && self.lane2_shown_ok
    }

    /// The finished frame is changed again (deferred FFT publish: lane 1): if `cur` is the shown buffer it moves to
    /// the other one (copy), so the S lines keep the uploaded frame. Returns the buffer to change; `finished` follows.
    pub fn redraw(&mut self) -> &mut Frame {
        self.claim();
        if self.cur == self.shown {
            let other = 1 - self.cur as usize;
            self.bufs[other] = self.bufs[self.cur as usize];
            self.cur = other as u8;
        }
        self.cur_mut()
    }

    /// The frame in `cur` is final (uploaded by the next `pass`); a frame owed in the other buffer is dropped (counted).
    pub fn finished(&mut self, draw: bool) {
        self.claim(); // a run without a write finishes the cleared frame
        self.claim_lane2(); // a run without a lane-2 owner finishes lane 2 EMPTY
        if self.owed.is_some_and(|o| o != self.cur) {
            self.dropped += 1;
        }
        (self.owed, self.owed_draw) = (Some(self.cur), draw);
    }

    /// A finished frame not uploaded yet (SHADOW LOOP? 'owed').
    pub fn owed(&self) -> bool {
        self.owed.is_some()
    }

    /// Frames dropped since the last call (replaced by a newer finished frame, or no acquisition setup).
    pub fn take_dropped(&mut self) -> u32 {
        core::mem::take(&mut self.dropped)
    }

    /// An all-EMPTY frame to the port: written into the buffer not `cur` (the own spans stay readable).
    fn upload_clear<B: Bus>(&mut self, bus: &mut B) -> bool {
        if swap_pending(bus) {
            return false;
        }
        let dst = 1 - self.cur;
        // filled in place: an array literal here is a 1200 B stack temporary (stack_frames limit 1024 B per frame)
        self.bufs[dst as usize].iter_mut().for_each(|lane| lane.fill(EMPTY));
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
        if let Some(o) = self.owed {
            r.ran = true;
            r.uploaded = if self.owed_draw {
                let pending = swap_pending(bus);
                if !pending {
                    push_frame(bus, &self.bufs[o as usize], &self.lane2);
                    (self.shown, self.shown_ok) = (o, true);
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

/// What a display read of the record memory draws: the window, the record it is taken from and the
/// trace style.
#[derive(Clone, Copy)]
pub struct DisplayRead<'a> {
    pub win: &'a crate::window::Window,
    pub acq: &'a crate::acq::Acq,
    /// The written part of the record.
    pub part: crate::take::Partial,
    /// Trace style Vectors, else Join (`Style::of`).
    pub vectors: bool,
}

/// The channel lanes a display read draws into.
pub struct ChannelLanes<'a> {
    /// The channels that are shown; the other lane is left as it is.
    pub on: [bool; 2],
    pub out: &'a mut Frame,
    pub y: [ChanY; 2],
}

/// The shown lanes of one display read (fw shadow display pops) into `lanes`, from one pass over
/// `count` points per lane of `win` (`single` = the record format, window::Place; the points as
/// window::window_points gives them: PASS / ZIP as read, INTERP through the 8-tap MCU
/// interpolation, as the screen read-out). `part` = the written part of the record
/// (`Partial::mask`): the window points before the written part of a roll record, and before and
/// after the written part of a deep record cut by a stop request, stay empty. Sub-sample trigger
/// alignment (trig_align): an INTERP window of ratio >= trig_align::MIN_RATIO is read into a buffer
/// for both lanes first; the trigger lane (`align.lane`, its edge = `align.edge`) finds the
/// crossing and is drawn `align.skip` outputs late, the other lane with the same skip. Any other
/// window starts at the nominal place. Acquisition ETS (scope_core hold_ets.rs): `ets` = the Hold
/// state and the record's facts. An aligned read hands its source samples and skip to
/// `Hold::ets_read` and, while ETS is locked, draws the lane from the bin means
/// (`Hold::ets_points`) instead of the interpolation.
#[cfg_attr(target_os = "none", optimize(speed))] // hot per-sample path, instantiated in fw (fw crate at "z")
pub fn display_lanes<B: crate::Bus>(
    bus: &mut B,
    read: &DisplayRead,
    single: bool,
    count: u16,
    lanes: ChannelLanes,
    align: &mut Align,
    mut ets: Option<(&mut crate::hold::Hold, crate::hold::EtsRun)>,
) {
    let DisplayRead { win, acq, part, vectors } = *read;
    let ChannelLanes { on, out, y } = lanes;
    let n = win.win_len;
    let x1 = crate::window::COLS as u16 - 1;
    let style = Style::of(vectors, win.mode);
    let Some(ratio) = aligned_ratio(win, count) else {
        let (miss, tail) = part.mask(acq, win);
        let [o0, o1] = out;
        let mut ca =
            on[0].then(|| ColumnSpans::new(o0, y[0], style, 0, x1, u32::from(n), miss).tail(tail));
        let mut cb =
            on[1].then(|| ColumnSpans::new(o1, y[1], style, 0, x1, u32::from(n), miss).tail(tail));
        crate::window::window_points(bus, single, win, part.samples(acq), count, |[a, b]| {
            if let Some(c) = ca.as_mut() {
                c.push(a);
            }
            if let Some(c) = cb.as_mut() {
                c.push(b);
            }
        });
        for c in [ca, cb].into_iter().flatten() {
            c.finish();
        }
        return;
    };
    let mut buf = [[0i8; trig_align::SRC_MAX]; 2];
    let record = part.samples(acq);
    read_source(bus, single, win, record, count, &mut buf);
    // the pops before the first and after the last sample of the record are held copies: no ETS bin takes them
    let (from, to) = crate::window::record_pops(win, record, count);
    let fed = (from as usize, to as usize);
    let src = align.lane & 1;
    // the trigger lane first: the other lane takes its skip
    for l in [src, src ^ 1] {
        let lane = l as usize;
        if !on[lane] {
            continue;
        }
        let edge = align.edge.filter(|_| l == src);
        let x = &buf[lane][..count as usize];
        let phase = lane_phase(x, read, ratio, edge, &mut align.skip);
        // the columns outside the record move with the trace
        let (miss, tail) = part.mask_at(acq, win, phase.skip);
        let mut cs =
            ColumnSpans::new(&mut out[lane], y[lane], style, 0, x1, u32::from(n), miss).tail(tail);
        // the ETS hook (one non-inlined call, `ets_lane`); Sample and ETS share this one read
        let from_bins = match ets.as_mut() {
            Some((hold, run)) if u32::from(n) == crate::window::COLS => {
                let aligned = AlignedLane { lane, trigger: l == src, edge, x, fed, ratio, phase };
                ets_lane(&mut cs, read, &aligned, hold, run)
            }
            _ => false,
        };
        if !from_bins {
            let mut sh = crate::interp::Shift::<1>::with_skip(ratio, n, phase.skip);
            for &v in x {
                sh.push([v], |[v]| cs.push(v));
            }
        }
        cs.finish();
    }
}

/// The `count` source points per lane of an aligned read (<= trig_align::SRC_MAX) of `win` into `buf`, with the samples `record`
/// of the record only (`window::pop_source`).
#[inline(always)]
fn read_source<B: crate::Bus>(
    bus: &mut B,
    single: bool,
    win: &crate::window::Window,
    record: (u32, u32),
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
    phase: crate::hold::EtsPhase,
}

/// The Acquisition ETS part of one aligned lane read (`display_lanes`, scope_core hold_ets.rs): the
/// trigger lane's read places the record's crossing (`trig_align::with_place`, the windowed-sinc
/// search: an ETS read only) when the lane has the trigger edge, then `Hold::ets_read` feeds the
/// bins; true = the lane was drawn from the bin means into `cs` (`Hold::ets_points`), false = the
/// caller draws the real-time trace. Not generic over the bus and never inlined: the fw's one
/// display read (`display_lanes`, speed) carries only this call, and the ETS code builds once at
/// the crate's size level (flash growth).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // ETS-only, once per lane read; size over speed
fn ets_lane(
    cs: &mut ColumnSpans<'_>,
    read: &DisplayRead,
    aligned: &AlignedLane,
    hold: &mut crate::hold::Hold,
    run: &crate::hold::EtsRun,
) -> bool {
    let DisplayRead { win, acq, vectors, .. } = *read;
    let AlignedLane { lane, trigger, edge, x, fed: (from, to), ratio, phase } = *aligned;
    let gain = run.gain[lane];
    let trig = trigger.then(|| {
        let placed = match edge {
            Some(e) => trig_align::with_place(phase, x, win, acq, ratio, e, vectors, gain),
            None => phase,
        };
        (*run, placed)
    });
    hold.ets_read(lane, (&x[..to], from), ratio, gain, trig) && {
        hold.ets_points(lane, |v| cs.push(v));
        true
    }
}

/// The ratio of an INTERP window the display aligns (ratio >= trig_align::MIN_RATIO, `count` source pops fit
/// trig_align::SRC_MAX); None = the nominal read (`window::window_points`).
#[inline(always)]
fn aligned_ratio(win: &crate::window::Window, count: u16) -> Option<u16> {
    match win.interp_source() {
        Some((src, ratio))
            if ratio >= trig_align::MIN_RATIO
                && count == src.win_len
                && count as usize <= trig_align::SRC_MAX =>
        {
            Some(ratio)
        }
        _ => None,
    }
}

/// The phase of one lane of the aligned `read` from its source points `x`. The trigger
/// lane (`edge` Some) finds the crossing and stores its skip; the other lane takes the stored one.
#[inline(always)]
fn lane_phase(
    x: &[i8],
    read: &DisplayRead,
    ratio: u16,
    edge: Option<trig_align::Edge>,
    skip: &mut Option<u16>,
) -> crate::hold::EtsPhase {
    match edge {
        Some(e) => {
            let p = trig_align::phase_of(x, read.win, read.acq, ratio, e, read.vectors);
            *skip = Some(p.skip);
            p
        }
        None => {
            let skip = skip.unwrap_or_else(|| trig_align::nominal_skip(read.win, ratio));
            crate::hold::EtsPhase { skip, place: skip, ok: false }
        }
    }
}

/// The lanes a Math read draws into.
pub struct MathLanes<'a> {
    /// CH1 and CH2, each with its own display mapping.
    pub channels: &'a mut Frame,
    pub y: [ChanY; 2],
    /// The Math trace (span lane 2): 1 div = the math unit, zero at the screen centre.
    pub math: &'a mut [Span; SPAN_COLS],
}

/// The state of a paired display read drawn over several plan steps (take::DISPLAY_CHUNK_POPS): the
/// column binning of the lanes and the LPF state after the record indices drawn so far, kept by the shadow run
/// between the steps (`display_math`).
#[derive(Clone, Copy, Debug)]
pub struct MathResume {
    /// CH1, CH2, the Math trace.
    pos: [ColumnPos; 3],
    acc: scope_core::chan_math::LpfState,
    /// The read's next index (the `first` of the next piece).
    next: u16,
}

impl MathResume {
    /// The read's index the next piece starts at.
    pub fn next(&self) -> u16 {
        self.next
    }
}

/// The three traces of a Math read while they are drawn.
struct MathTraces<'a> {
    ch1: ColumnSpans<'a>,
    ch2: ColumnSpans<'a>,
    math: ColumnSpans<'a>,
}

impl<'a> MathTraces<'a> {
    /// The traces of `read` over the drawn points `drawn`: `kept` None = the read's start, the
    /// lanes are cleared; Some = the lanes as the earlier pieces left them, continued there.
    #[inline(always)]
    fn new(
        lanes: MathLanes<'a>,
        read: &DisplayRead,
        drawn: &crate::window::Window,
        kept: Option<[ColumnPos; 3]>,
    ) -> Self {
        let style = Style::of(read.vectors, read.win.mode);
        // one mask for all: the same record indices
        let mask = read.part.mask(read.acq, drawn);
        let points = u32::from(drawn.win_len);
        let pos = |i: usize| kept.map(|p| p[i]);
        let [ch1, ch2] = lanes.channels;
        MathTraces {
            ch1: math_trace(ch1, lanes.y[0], style, points, mask, pos(0)),
            ch2: math_trace(ch2, lanes.y[1], style, points, mask, pos(1)),
            math: math_trace(lanes.math, ChanY::default(), style, points, mask, pos(2)),
        }
    }

    #[inline(always)]
    fn set_mask(&mut self, mask: (u32, u32)) {
        self.ch1.set_mask(mask);
        self.ch2.set_mask(mask);
        self.math.set_mask(mask);
    }

    #[inline(always)]
    fn pos(&self) -> [ColumnPos; 3] {
        [self.ch1.pos(), self.ch2.pos(), self.math.pos()]
    }

    #[inline(always)]
    fn finish(self) {
        self.ch1.finish();
        self.ch2.finish();
        self.math.finish();
    }
}

/// One trace of `MathTraces::new`: cleared, or as the earlier pieces left it and continued at
/// `kept`. One body for the three traces (fast flash), called once per piece.
#[inline(never)]
fn math_trace(
    out: &mut [Span; SPAN_COLS],
    y: ChanY,
    style: Style,
    points: u32,
    (miss, tail): (u32, u32),
    kept: Option<ColumnPos>,
) -> ColumnSpans<'_> {
    let x1 = crate::window::COLS as u16 - 1;
    match kept {
        Some(pos) => ColumnSpans::kept(out, y, style, 0, x1, points, miss).tail(tail).at(pos),
        None => ColumnSpans::new(out, y, style, 0, x1, points, miss).tail(tail),
    }
}

/// The source samples of an INTERP Math read.
struct InterpSource {
    /// The FIFO words of the whole read (an INTERP read is never cut in pieces): `lead`, then the
    /// window's source points.
    count: u16,
    /// The words before the window, filtered and not drawn (chan_math::display_read).
    lead: u16,
    /// Drawn points per source point.
    ratio: u16,
}

/// The INTERP source read of `display_math`, in its own frame so its sample buffer and
/// interpolators do not add to the chunked read's stack frame.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(speed))] // hot per-sample path, instantiated in fw (fw crate at "z")
fn display_math_interp<B: Bus>(
    bus: &mut B,
    read: &DisplayRead,
    source: InterpSource,
    math: scope_core::chan_math::Math,
    traces: &mut MathTraces,
    align: &mut Align,
) {
    use scope_core::chan_math::span_code;
    let DisplayRead { win, acq, part, .. } = *read;
    let InterpSource { count, lead, ratio } = source;
    // Math LPF: the read's `lead` samples first, filtered only (from the first sample of the record on); then the INTERP
    // source window as without it
    let mut lpf = scope_core::chan_math::Lpf::of(&math);
    let start = crate::window::take_window(win).win_start - i32::from(lead);
    let unwritten = (part.samples(acq).0 as i32 - start).clamp(0, i32::from(lead)) as u16;
    crate::window::pop_points(bus, false, unwritten, |_| {});
    crate::window::pop_points(bus, false, lead - unwritten, |[a, b]| {
        if let Some(f) = lpf.as_mut() {
            f.step(a, b);
        }
    });
    let count = count - lead;
    let mut buf = [[0i8; trig_align::SRC_MAX]; 2];
    read_source(bus, false, win, part.samples(acq), count, &mut buf);
    let skip = match aligned_ratio(win, count).filter(|_| align.edge.is_some()) {
        Some(r) => {
            let x = &buf[(align.lane & 1) as usize][..count as usize];
            lane_phase(x, read, r, align.edge, &mut align.skip).skip
        }
        None => trig_align::nominal_skip(win, ratio),
    };
    // the columns outside the record move with the trace
    traces.set_mask(part.mask_at(acq, win, skip));
    let mut sh = crate::interp::Shift::<2>::with_skip(ratio, win.win_len, skip);
    // Math LPF: the filter runs per source sample, its codes (pos added back) interpolated like a lane
    let mut shf = crate::interp::Shift::<1>::with_skip(ratio, win.win_len, skip);
    let mut draw = |v: [i8; 2]| {
        let plain = lpf.is_none();
        sh.push(v, |[a, b]| {
            traces.ch1.push(a);
            traces.ch2.push(b);
            if plain {
                traces.math.push(span_code(math.code(a, b)));
            }
        });
        if let Some(f) = lpf.as_mut() {
            let pos = f.pos();
            let c = (f.step(v[0], v[1]) + pos).clamp(i32::from(i8::MIN), i32::from(i8::MAX)) as i8;
            shf.push([c], |[y]| traces.math.push(span_code((i32::from(y) - pos) as i16)));
        }
    };
    for i in 0..count as usize {
        draw([buf[0][i], buf[1][i]]);
    }
}

/// The pairs of a PASS / ZIP Math read on their way to the traces.
struct PairDraw {
    stream: scope_core::chan_math::PairStream,
    /// The read's index of the next popped pair.
    at_pop: usize,
    /// The read's points before the first sample of the record (whole pairs in ZIP): the filter
    /// starts after them.
    unwritten: usize,
    /// The read's points before the drawn window, only combined.
    lead: usize,
}

impl PairDraw {
    /// The next `words` ({CH2, CH1}, at most MATH_CHUNK) of the read: combined (PairStream), then
    /// drawn in order.
    #[cfg_attr(target_os = "none", optimize(speed))] // hot per-sample path
    fn draw(&mut self, words: &[u16], traces: &mut MathTraces) {
        let k = words.len();
        let (mut pa, mut pb) = ([0u16; MATH_CHUNK], [0u16; MATH_CHUNK]);
        let mut m = [0i16; MATH_CHUNK];
        for ((a, b), w) in pa.iter_mut().zip(pb.iter_mut()).zip(words) {
            let [lo, hi] = w.to_le_bytes();
            (*a, *b) = (u16::from(lo), u16::from(hi));
        }
        let skip = self.unwritten.saturating_sub(self.at_pop).min(k);
        self.stream.lane_a(&pa[skip..k]);
        let got = skip + self.stream.lane_b(&pb[skip..k], &mut m[skip..k]);
        let from = self.lead.saturating_sub(self.at_pop).min(k);
        self.at_pop += k;
        for i in from..k {
            let (a, b) = (code(pa[i]), code(pb[i]));
            traces.ch1.push_inline(a);
            traces.ch2.push(b);
            // an odd PEAK tail (ZIP windows pop whole pairs) = the plain code of the pair
            let c = if i < got { m[i] } else { self.stream.math().code(a, b) };
            traces.math.push(scope_core::chan_math::span_code(c));
        }
    }
}

/// Pops `count` words of the record FIFO by bursts into two chunk slots: while chunk i is
/// transferred, `draw` takes chunk i - 1.
#[inline(always)]
fn read_chunks<B: crate::Burst>(
    bus: &mut B,
    count: usize,
    mut draw: impl FnMut(&[u16]),
) -> Result<(), B::Error> {
    // the chunk being transferred and the chunk being drawn
    let mut slots = [[0u16; MATH_CHUNK]; 2];
    let (mut at, mut prev, mut slot) = (0usize, 0usize, 0usize);
    loop {
        let k = (count - at).min(MATH_CHUNK);
        let [s0, s1] = &mut slots;
        let (cur, old) = if slot == 0 { (s0, &*s1) } else { (s1, &*s0) };
        if k == 0 {
            draw(&old[..prev]);
            return Ok(());
        }
        bus.read_while(regs::RECORD_FIFO, &mut cur[..k], || draw(&old[..prev]))?;
        (at, prev, slot) = (at + k, k, slot ^ 1);
    }
}

/// CH1, CH2 and the Math trace from one paired read of the display window, combined by
/// chan_math::PairStream. Math needs both channels, so the record is never SINGLE and a FIFO word
/// is {CH2, CH1}. ZIP windows = (max, min) pairs -> interval bounds (chan_math PEAK). PASS / ZIP
/// windows pop by FIFO bursts (`read_chunks`, the fw's DMA). INTERP windows are popped word by
/// word, both lanes interpolated alike and the points combined; `align` as in `display_lanes`: both
/// lanes and the Math trace start `skip` outputs late.
///
/// `piece` = (the read's first index of this piece, its count of FIFO words): a PASS / ZIP read may
/// come in pieces (take::DISPLAY_CHUNK_POPS), in order; an INTERP read is one piece. `resume` =
/// None at the read's start (the lanes are cleared), the state of the earlier pieces after it; the
/// read's last piece finishes the lanes and leaves None. Without `resume` this one call finishes
/// the lanes after its count. The pops, filter and drawn points of the pieces equal one call over
/// the whole read (test lpf_zip_display_read_through_the_plan).
///
/// Err = a burst failed (the lanes are then partly drawn; the caller aborts the run).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(speed))] // hot per-sample path, instantiated in fw (fw crate at "z")
pub fn display_math<B: Bus + crate::Burst>(
    bus: &mut B,
    read: &DisplayRead,
    piece: (u16, u16),
    math: scope_core::chan_math::Math,
    lanes: MathLanes,
    mut resume: Option<&mut Option<MathResume>>,
    align: &mut Align,
) -> Result<(), B::Error> {
    use crate::window::{Mode, Window};
    let DisplayRead { win, acq, part, .. } = *read;
    // Math LPF (chan_math::display_read): a ZIP window read as a PASS window of its span, `lead` samples
    // filtered but not drawn; `drawn` = the window of the drawn points
    let (source, lead) = scope_core::chan_math::display_read(&math, win, acq);
    let drawn = match (win.mode, source.mode) {
        (Mode::Zip(_), Mode::Pass) => Window {
            mode: Mode::Pass,
            win_start: source.win_start + i32::from(lead),
            win_len: source.win_len - lead,
        },
        _ => *win,
    };
    let (first, count) = piece;
    // a later piece continues the lanes and the filter of the earlier ones
    let kept = resume.as_mut().and_then(|r| r.take()).filter(|r| first > 0 && r.next == first);
    let mut traces = MathTraces::new(lanes, read, &drawn, kept.map(|r| r.pos));
    let last = resume.is_none() || u32::from(first) + u32::from(count) >= u32::from(source.win_len);
    if let Some((_, ratio)) = win.interp_source() {
        // own frame (stack_frames <= 1024 B): the INTERP buffers are not live in the chunked
        // PASS/ZIP path
        debug_assert!(first == 0 && last, "INTERP read in pieces {piece:?}");
        let source = InterpSource { count, lead, ratio };
        display_math_interp(bus, read, source, math, &mut traces, align);
    } else {
        let peak = matches!(source.mode, Mode::Zip(_));
        let acc = kept.map_or([None; 2], |r| r.acc);
        let mut pairs = PairDraw {
            stream: scope_core::chan_math::PairStream::resume(math, peak, acc),
            at_pop: first as usize,
            unwritten: part.mask(acq, &source).0 as usize,
            lead: lead as usize,
        };
        read_chunks(bus, count as usize, |words| pairs.draw(words, &mut traces))?;
        if let (false, Some(resume)) = (last, resume) {
            let acc = pairs.stream.filter_state();
            *resume = Some(MathResume { pos: traces.pos(), acc, next: first + count });
            return Ok(());
        }
    }
    traces.finish();
    Ok(())
}

/// Words of one `display_math` burst (two chunk slots and the unpacked lanes = 224 B of stack):
/// even, a ZIP pair stays whole; more words bring the frame of `display_math` near the 1024 B limit
/// of a stack frame.
const MATH_CHUNK: usize = 28;
const _: () = assert!(MATH_CHUNK <= scope_core::chan_math::STAGE_POPS && MATH_CHUNK % 2 == 0);

#[cfg(test)]
#[path = "ets_tests.rs"]
mod ets_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// `FrameUpload::init` (the fw's in-place boot write) gives the values of `new()`.
    #[test]
    fn init_matches_new() {
        let mut slot = core::mem::MaybeUninit::<FrameUpload>::uninit();
        let b = FrameUpload::new();
        // SAFETY: the slot is valid and aligned; `init` writes every field, so `assume_init_ref` is sound.
        let a = unsafe {
            FrameUpload::init(slot.as_mut_ptr());
            slot.assume_init_ref()
        };
        assert!(
            a.bufs == b.bufs
                && a.cur == b.cur
                && a.claimed == b.claimed
                && a.shown == b.shown
                && a.shown_ok == b.shown_ok
        );
        assert!(
            a.owed == b.owed
                && a.owed_draw == b.owed_draw
                && a.had_setup == b.had_setup
                && a.clear_owed == b.clear_owed
        );
        assert_eq!(a.dropped, b.dropped);
        assert!(
            a.lane2 == b.lane2
                && a.lane2_claimed == b.lane2_claimed
                && a.lane2_shown_ok == b.lane2_shown_ok
        );
    }

    /// `FrameUpload::pass` against the port model (span_port.rs, from compose).
    mod port {
        use super::super::*;
        use crate::span_port::SpanPort;
        use fpga_model::RegFile;
        use std::vec::Vec;

        /// Deterministic spans of both lanes: drawn columns (bottom <= top in the plot rows) and some EMPTY ones.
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

        /// The port model behind the recording register file: its log holds every access ('w' | 'r', row, value).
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

        /// Two uploads with a frame between: the second is shown, no column of the first left in front; the back
        /// buffer holds the frame before last (why every upload writes all 300 columns of both lanes).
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

        /// The access list of one pass = the sequence: STATUS read, span_ptr 0, the 300 data words of lane 0, of lane 1
        /// and of lane 2 (EMPTY: no owner), swap; nothing else.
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

        /// FrameUpload on a port with a swap pending: frame `a` uploaded, its swap not taken yet; `shown` holds `a`.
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

        /// Retry rule (a): pending at the first attempt, then `frame()`, then the next pass uploads the frame; the
        /// frame costs exactly 1 + 903 bus accesses (the refused try's STATUS read; STATUS, 902 writes), the writes in
        /// address order with lane 2 EMPTY; nothing is dropped.
        #[test]
        #[expect(
            clippy::needless_range_loop,
            reason = "the index is also a value here (sample number, address, step), so an iterator over the slice would hide the pairing the loop states"
        )]
        fn pending_frame_is_retried_next_pass() {
            let (a, b) = (random_spans(21), random_spans(22));
            let (mut p, mut f) = pending_port(&a);
            run(&mut f, &b, true);
            assert_eq!(f.pass(&mut p, true), PassResult { ran: true, uploaded: false });
            assert!(f.owed(), "still owed after the failed attempt");
            assert_eq!((p.log().len(), span_writes(&p)), (1, 0), "pending: 1 read, 0 writes");
            p.frame();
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
            p.frame();
            for lane in 0..2 {
                assert_eq!(p.front(lane), &words(&b[lane])[..], "lane {lane}");
            }
            assert_eq!(f.pass(&mut p, true), PassResult { ran: false, uploaded: false }, "once");
            assert_eq!(f.take_dropped(), 0);
            clean(&p);
        }

        /// A frame finished during a pending swap stays owed and unchanged while the next run
        /// starts and fills the other buffer; it is uploaded on the first pass after the swap clears.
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
            f.cur_mut()[0][0] = Span { top: 5, bottom: 4 }; // the run's first write: the buffer not owed any more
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

        /// A run that starts while a frame is owed fills the shown buffer: `shown_valid` is false until the next
        /// upload, which makes the finished frame the S lines again.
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

        /// Retry rule (c): pending, then the acquisition setup is gone: the owed frame is dropped (+1) and never
        /// shown; the clear upload (retried while pending) is the last upload: front all EMPTY.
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
            assert_eq!(
                f.pass(&mut p, false),
                PassResult { ran: false, uploaded: false },
                "one clear"
            );
            clean(&p);
        }

        /// Retry rule (d): the deferred FFT publish (fw shadow.rs: a finished frame's lane 1 redrawn) while the
        /// frame's swap is still pending: the redrawn lane 1 reaches the front after `frame()` and the next pass; the
        /// S lines keep the uploaded frame until then.
        #[test]
        fn redrawn_lane_1_reaches_front_under_pending() {
            let mut s = random_spans(27);
            let first = s;
            let (mut p, mut f) = pending_port(&s);
            s[1] = random_spans(28)[1];
            f.redraw()[1] = s[1];
            f.finished(true);
            assert!(!f.pass(&mut p, true).uploaded);
            assert_eq!(f.shown(), &first, "pending: S lines = the uploaded frame");
            assert_eq!(f.cur(), &s, "own spans = the redrawn frame");
            p.frame();
            mirror_shown(f.shown(), &p, "before the retry");
            assert!(f.pass(&mut p, true).uploaded);
            p.frame();
            assert_eq!(p.front(0), &words(&s[0])[..]);
            assert_eq!(p.front(1), &words(&s[1])[..], "redrawn lane 1 shown");
            assert_eq!(f.shown(), &s);
            mirror_shown(f.shown(), &p, "after the retry");
            assert_eq!(f.take_dropped(), 0);
            clean(&p);
        }

        ///(a) a frame upload: shown = the frame = the shown spans.
        #[test]
        fn mirror_frame_upload() {
            let s = random_spans(31);
            let (mut p, mut f) = (SpanPort::bus(), FrameUpload::new());
            run(&mut f, &s, true);
            assert!(f.pass(&mut p, true).uploaded);
            p.frame();
            assert_eq!(f.shown(), &s);
            assert_eq!(f.cur(), &s, "the own spans stay readable");
            mirror_shown(f.shown(), &p, "frame");
            clean(&p);
        }

        ///(b) XY (draw false): the shown frame is EMPTY, the own spans keep the frame.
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

        ///(c) swap pending: shown and the port unchanged, the frame still owed.
        #[test]
        fn mirror_pending_unchanged() {
            let (a, b) = (random_spans(33), random_spans(34));
            let (mut p, mut f) = pending_port(&a);
            run(&mut f, &b, true);
            assert!(!f.pass(&mut p, true).uploaded);
            assert!(f.owed(), "still owed");
            assert_eq!(span_writes(&p), 0, "port unchanged");
            assert_eq!(f.shown(), &a, "shown unchanged");
            p.frame();
            mirror_shown(f.shown(), &p, "pending");
            clean(&p);
        }

        ///(d) the 15:41 failure (FRAME? S lines empty): frame A uploaded, run 2 starts (own spans cleared) and
        /// finishes under a pending swap: the S lines are A, not the cleared own spans, until B is uploaded.
        #[test]
        fn shown_keeps_first_frame_while_second_run_fills() {
            let (a, b) = (random_spans(35), random_spans(36));
            let (mut p, mut f) = pending_port(&a);
            f.start();
            assert_eq!(f.cur(), &NO_FRAME, "start cleared the own spans");
            assert_eq!(f.shown(), &a);
            *f.cur_mut() = b;
            f.finished(true);
            assert!(!f.pass(&mut p, true).uploaded);
            p.frame();
            assert_eq!(f.shown(), &a, "the first frame, not the cleared spans");
            mirror_shown(f.shown(), &p, "second run pending");
            assert!(f.pass(&mut p, true).uploaded);
            assert_eq!(f.shown(), &b);
            clean(&p);
        }

        ///(e) has_setup true -> false: the clear upload makes `shown` EMPTY.
        #[test]
        fn mirror_setup_gone_is_empty() {
            let s = random_spans(37);
            let (mut p, mut f) = (SpanPort::bus(), FrameUpload::new());
            run(&mut f, &s, true);
            assert!(f.pass(&mut p, true).uploaded);
            p.frame();
            assert!(f.pass(&mut p, false).ran);
            p.frame();
            assert_eq!(f.shown(), &NO_FRAME, "cleared");
            mirror_shown(f.shown(), &p, "setup gone");
            clean(&p);
        }

        ///(g) before any upload `shown` is EMPTY (= the port's power-up content).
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

/// Span lane 2 against the port model (span_port.rs, from regmap_v3 row
/// 0x68 / compose lane wrap) and the Math read's lane split.
#[cfg(test)]
mod lane2_tests {
    use super::*;
    use crate::acq::{Acq, AcqMode, Depth};
    use crate::span_port::SpanPort;
    use crate::take::Partial;
    use crate::window::Window;
    use fpga_model::{RegFile, Words};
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

    /// The lanes that are on, of a whole record, from one read of `win`; a lane that is off stays EMPTY.
    fn lanes<B: Bus>(
        bus: &mut B,
        acq: &Acq,
        win: &Window,
        y: [ChanY; 2],
        vectors: bool,
        align: &mut Align,
    ) -> [[Span; SPAN_COLS]; 2] {
        let mut out = [[EMPTY; SPAN_COLS]; 2];
        let count = crate::window::take_pops(win);
        display_lanes(
            bus,
            &DisplayRead { win, acq, part: Partial::Whole, vectors },
            acq.regs().single(),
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

    /// A run without a lane-2 owner (Math and Trend off) uploads lane 2 EMPTY (the trace of the run before goes).
    #[test]
    fn run_without_owner_clears_lane2() {
        let (mut p, mut f) = (SpanPort::bus(), FrameUpload::new());
        run(&mut f, &mut p, [6, 7, 8], true);
        run(&mut f, &mut p, [9, 10, 0], false);
        assert!(p.front(2).iter().all(|&w| w == EMPTY_WORD));
        assert_eq!(p.front(1), &words(&lane(10))[..]);
        clean(&p);
    }

    /// One lane-2 buffer: a run's lane-2 read is refused while a frame is still owed (swap pending);
    /// once that frame is up the read goes ahead: nothing dropped, S 3 lines invalid until the next upload, which is whole.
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
        // run C: its lane-2 read waits while B is owed (B untouched), then goes ahead after B's upload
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

    /// Sub-sample trigger alignment (trig_align) on the display reads: a 20 MHz edge whose level
    /// crossing lies 0.37 sample before the trigger sample, the same on both channels. The trigger
    /// lane stores the skip of its crossing (nominal - round(0.37 ratio) + 1, vectors) and the
    /// other lane takes it: both draw the same spans, whichever of them is the trigger lane.
    /// display_math draws CH1 / CH2 alike and stores the same skip; no crossing (flat record) = the
    /// nominal read (no edge).
    #[test]
    fn aligned_reads_share_the_trigger_lanes_skip() {
        use scope_core::chan_math::{Lane, Math, Op};
        let acq = Acq {
            tb: 0,
            depth: Depth::K4,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        let win = Window::of(&acq);
        let (src, ratio) = win.interp_source().expect("tb 0 is INTERP");
        assert!(ratio >= trig_align::MIN_RATIO, "{win:?}");
        let ti = f64::from(trig_align::trig_index(&win, &acq));
        let count = src.win_len;
        // source point k = record sample src.win_start + k; rising zero crossing at ti - 0.37
        let edge_fifo = |flat: bool| {
            fifo(false, move |_, k| {
                let ph = 2.0 * core::f64::consts::PI * (k as f64 - (ti - 0.37)) / 12.5;
                if flat { 20 } else { (60.0 * ph.sin()).round() as i32 }
            })
        };
        let y = ChanY::default();
        let edge = trig_align::Edge { level: 0, falling: false };
        // + 1: drawn with vectors (column o = outputs o - 1 and o), the drawn edge is one column right of the outputs
        let want =
            trig_align::nominal_skip(&win, ratio) - ((0.37 * f64::from(ratio)).round() as u16) + 1;
        let nominal = lanes(&mut edge_fifo(false), &acq, &win, [y; 2], true, &mut Align::default());
        let math = Math::new(
            Op::Add,
            Lane { pos: 0, vdiv_uv: 1_000_000 },
            Lane { pos: 0, vdiv_uv: 1_000_000 },
        );
        for lane in [0u8, 1] {
            let mut al = Align { edge: Some(edge), lane, skip: None };
            let mut bus = edge_fifo(false);
            let [a, b] = lanes(&mut bus, &acq, &win, [y; 2], true, &mut al);
            // the skip puts the drawn edge (trig_align::crossing_out: the line fit of the drawn outputs) on column 150;
            // above ratio 16 the drawn staircase lags the samples' crossing by up to one output
            assert!(
                al.skip.is_some_and(|s| s.abs_diff(want) <= 1),
                "ratio {ratio}: skip {:?}, want {want} +-1",
                al.skip
            );
            assert_eq!(a, b, "the other lane drawn with the trigger lane's skip");
            assert_eq!(bus.pops, count as usize);
            assert_ne!(nominal[0], a);
            // the Math read of the same window
            let (mut out, mut l2) = ([[EMPTY; SPAN_COLS]; 2], [EMPTY; SPAN_COLS]);
            let mut am = Align { edge: Some(edge), lane, skip: None };
            let mut bus = edge_fifo(false);
            display_math(
                &mut bus,
                &DisplayRead { win: &win, acq: &acq, part: Partial::Whole, vectors: true },
                (0, count),
                math,
                MathLanes { channels: &mut out, y: [y, y], math: &mut l2 },
                None,
                &mut am,
            )
            .unwrap();
            assert_eq!((am.skip, out[0], out[1]), (al.skip, a, a), "trigger lane {lane}");
            assert_eq!(bus.pops, count as usize);
        }
        // no crossing near the trigger sample: the nominal read
        let mut al = Align { edge: Some(edge), lane: 0, skip: None };
        let f = lanes(&mut edge_fifo(true), &acq, &win, [y; 2], true, &mut al);
        let g = lanes(&mut edge_fifo(true), &acq, &win, [y; 2], true, &mut Align::default());
        assert_eq!((al.skip, f), (Some(trig_align::nominal_skip(&win, ratio)), g));
    }

    /// An INTERP window of `acq` with the Math op `op` on a lane at position `pos`: the window, the Math, the pops of
    /// its read (the lead included) and the lead.
    fn interp_math(
        op: scope_core::chan_math::Op,
        pos: i32,
    ) -> (Acq, Window, scope_core::chan_math::Math, u16, u16) {
        use scope_core::chan_math::{Lane, Math, display_read};
        let acq = Acq {
            tb: 0,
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

    /// Math on an INTERP window aligns on the trigger lane: with two sines of different phase and
    /// the trigger on CH1, then on CH2, the CH1 and CH2 lanes of `display_math` equal those of
    /// `display_lanes` with the same alignment (a Math read that took the wrong lane draws a trace
    /// that jitters with the trigger channel).
    #[test]
    fn math_interp_lanes_align_on_the_trigger_lane() {
        use scope_core::chan_math::Op;
        let (acq, win, math, count, lead) = interp_math(Op::Add, 0);
        assert_eq!(lead, 0, "Add has no filter lead");
        let ti = f64::from(trig_align::trig_index(&win, &acq));
        // CH1 crosses zero 0.37 sample before the trigger sample, CH2 0.81 sample before it
        let fifo2 = || {
            fifo(false, move |ch, k| {
                let early = if ch == 0 { 0.37 } else { 0.81 };
                (60.0 * (2.0 * core::f64::consts::PI * (k as f64 - (ti - early)) / 12.5).sin())
                    .round() as i32
            })
        };
        let y = ChanY::default();
        let edge = trig_align::Edge { level: 0, falling: false };
        let mut skips = [None; 2];
        for lane in [0u8, 1] {
            let mut al = Align { edge: Some(edge), lane, skip: None };
            let want = lanes(&mut fifo2(), &acq, &win, [y; 2], true, &mut al);
            skips[lane as usize] = al.skip;
            let (mut out, mut l2) = ([[EMPTY; SPAN_COLS]; 2], [EMPTY; SPAN_COLS]);
            let mut am = Align { edge: Some(edge), lane, skip: None };
            display_math(
                &mut fifo2(),
                &DisplayRead { win: &win, acq: &acq, part: Partial::Whole, vectors: true },
                (0, count),
                math,
                MathLanes { channels: &mut out, y: [y, y], math: &mut l2 },
                None,
                &mut am,
            )
            .unwrap();
            assert_eq!(am.skip, al.skip, "trigger lane {lane}: the same skip");
            assert_eq!(
                out, want,
                "trigger lane {lane}: lanes of the Math read = the lanes of the plain read"
            );
        }
        assert!(
            skips[0].is_some() && skips[1].is_some() && skips[0] != skips[1],
            "the lanes' skips differ: {skips:?}"
        );
    }

    /// The low-pass Math trace of a constant source code 40 at position 20 is the ground-referenced 40 - 20 = 20 in
    /// every drawn column (the filter runs on codes above the position and the drawn code is taken back to it).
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
                &DisplayRead { win: &win, acq: &acq, part: Partial::Whole, vectors: false },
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

    /// A cut record whose first written sample lies inside the filter's lead: the lead's unwritten samples are popped
    /// and not filtered, the read pops exactly `count` words, and the constant trace is as without the cut.
    #[test]
    fn lpf_interp_cut_record_inside_the_lead_pops_the_count() {
        use scope_core::chan_math::Op;
        let (acq, win, math, count, lead) = interp_math(Op::Lpf1, 20);
        assert!(lead >= 8, "lead {lead}");
        let start = crate::window::take_window(&win).win_start - i32::from(lead);
        let part = Partial::Cut {
            lo: start + i32::from(lead) / 2,
            hi: acq.depth.samples() as i32,
            triggered: true,
        };
        let mut bus = fifo(false, |_, _| 40);
        let y = ChanY::default();
        let (mut out, mut l2) = ([[EMPTY; SPAN_COLS]; 2], [EMPTY; SPAN_COLS]);
        display_math(
            &mut bus,
            &DisplayRead { win: &win, acq: &acq, part, vectors: false },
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

    /// Sub-sample trigger alignment end to end: every INTERP setting of the setting matrix (timebase x depth x
    /// channels) draws a 2.5-sample rising edge (amplitude +-90 codes, level 0) through `display_lanes` at 24
    /// sub-sample phases of the crossing (the trigger sample = the first sample at or above the level, as the FPGA
    /// fires); the drawn edge (`drawn_edge_column`: the unit check's line fit; the crossing between two drawn columns
    /// measured the staircase step of ratio > 16, not the edge, so this test passed while the unit's edge wandered by
    /// 2.55 columns) averages within 1.0 column of the trigger column 150 and wanders by at most 1.0 column over
    /// the phases (+0.1 for the band difference, see the bound).
    #[test]
    fn drawn_crossing_sits_at_the_trigger_column_for_every_interp_setting() {
        use crate::acq::TIMEBASES;
        const PHASES: usize = 24;
        let edge = trig_align::Edge { level: 0, falling: false };
        let (mut settings, mut bad) = (0, std::vec::Vec::new());
        for tb in 0..TIMEBASES as u8 {
            for depth in Depth::ALL {
                for (ch_on, vectors) in [[true, true], [true, false], [false, true]]
                    .into_iter()
                    .flat_map(|c| [(c, false), (c, true)])
                {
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
                    let mut cols = std::vec::Vec::new();
                    for j in 0..PHASES {
                        let tc = ti - j as f64 / PHASES as f64;
                        let mut bus = fifo(acq.regs().single(), move |_, k| {
                            (90.0 * (k as f64 - tc) / 1.25).round().clamp(-90.0, 90.0) as i32
                        });
                        let mut al = Align { edge: Some(edge), lane: lane as u8, skip: None };
                        let out =
                            lanes(&mut bus, &acq, &win, [ChanY::default(); 2], vectors, &mut al);
                        cols.push(drawn_edge_column(&out[lane], 0.0).unwrap_or(f64::NAN));
                    }
                    let mean = cols.iter().sum::<f64>() / PHASES as f64;
                    std::eprintln!(
                        "STAT vectors {vectors} ratio {ratio} mean {mean:.2} min {:.2} max {:.2}",
                        cols.iter().cloned().fold(f64::MAX, f64::min),
                        cols.iter().cloned().fold(f64::MIN, f64::max)
                    );
                    let spread = cols.iter().cloned().fold(f64::MIN, f64::max)
                        - cols.iter().cloned().fold(f64::MAX, f64::min);
                    // the skip is whole outputs (columns): the drawn edge sits within +-0.5 column of the fit's crossing,
                    // spread <= 1.0; + 0.1: this ramp's sharp corners ring (Lanczos), so the drawn extent (this measure's
                    // band) exceeds the samples' extent (crossing_out's band) and the two bands cut the ratio-40
                    // staircase at different steps (measured 1.08 at ratio 40; the recorded unit edge, little ringing: <= 0.97)
                    if !((mean - 150.0).abs() <= 1.0 && spread <= 1.1) {
                        bad.push(std::format!("vectors {vectors} tb {tb} {depth:?} {ch_on:?} ratio {ratio} win_len {}: mean {mean:.2} spread {spread:.2}", win.win_len));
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

    /// The unit's recorded 5 ns/div edge (a unit record, capture 1,
    /// CH1 = S 1, GEN PULS 100 kHz RISE=20, INTERP ratio 40): the drawn point (span bottom) of columns 0..300, codes.
    #[rustfmt::skip]
    const UNIT_EDGE: [i8; 300] = [
        -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -49, -49, -49, -49, -49, -49, -49, -49, -49, -49,
        -49, -49, -49, -49, -49, -49, -49, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50, -50,
        -50, -51, -51, -51, -51, -51, -51, -51, -51, -51, -51, -51, -51, -51, -51, -51, -51, -51, -51, -51, -51, -51, -51, -51, -51, -50, -50, -50,
        -50, -50, -49, -49, -48, -48, -48, -47, -47, -46, -46, -46, -45, -45, -43, -43, -43, -42, -42, -40, -40, -40, -39, -39, -37, -37, -37, -35,
        -35, -33, -33, -33, -31, -31, -29, -29, -29, -27, -27, -25, -25, -25, -22, -22, -20, -20, -20, -18, -18, -15, -15, -15, -13, -13, -11, -11,
        -11, -9, -9, -6, -6, -6, -4, -4, -2, -2, -2, 0, 0, 2, 2, 2, 4, 4, 6, 6, 6, 8, 8, 10, 10, 10, 12, 12, 14, 14, 14, 16, 16, 18, 18, 18, 20, 20,
        21, 21, 21, 23, 23, 24, 24, 24, 26, 26, 27, 27, 27, 29, 29, 30, 30, 30, 31, 31, 32, 32, 32, 33, 33, 34, 34, 34, 35, 35, 36, 36, 36, 37, 37,
        37, 37, 37, 38, 38, 38, 38, 38, 39, 39, 39, 39, 39, 39, 39, 39, 39, 39, 39, 39, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40,
        40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 40, 41, 41, 41, 41, 41, 41, 41, 41, 41, 41,
        41, 41, 41, 42, 42, 42, 42, 42, 42, 42, 43, 43, 43, 43, 43, 43, 43
    ];

    /// The edge position as the unit check (the unit script's `crossing`) and the eye take it: least-squares line
    /// through the column mid points within +-25 % of the drawn extent around `level`, its crossing of `level` (a
    /// staircase of the 16-phase interpolation, ratio > 16, is measured by its middle, not by its steps). None = < 2 points.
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

    /// The unit's second 5 ns/div edge (a unit record, capture 1,
    /// CH1 = S 1, GEN PULS 100 kHz RISE=20, INTERP ratio 40, drawn with vectors: column c = points c - 1 and c): the drawn
    /// point of columns 0..300 (the code shared by the spans of columns c and c + 1), codes.
    #[rustfmt::skip]
    const D11_EDGE: [i8; 300] = [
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

    /// The recorded edge without the steps of its interpolation: the line through the (centre column, value) of each run of
    /// equal drawn points, and the column where it crosses 0.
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

    /// The recorded edge `edge` (drawn points, 40 columns per sample; its interpolation staircase smoothed to the line
    /// through the steps' centre columns) sampled at 24 sub-sample phases of its level-0 crossing (the trigger sample =
    /// the first sample at or above the level) and drawn through `display_lanes` in every INTERP setting with the
    /// trace style `vectors`: -> (settings, the settings whose drawn edge (`drawn_edge_column`) is not within 1.0 column
    /// of the trigger column 150 on average or wanders by more than 1.1 column over the phases).
    fn recorded_edge_off_settings(
        edge: &[i8],
        vectors: bool,
    ) -> (usize, std::vec::Vec<std::string::String>) {
        use crate::acq::TIMEBASES;
        const PHASES: usize = 24;
        let (f, c0) = edge_line(edge);
        let edge = trig_align::Edge { level: 0, falling: false };
        let (mut settings, mut bad) = (0, std::vec::Vec::new());
        for tb in 0..TIMEBASES as u8 {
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
                    let mut cols = std::vec::Vec::new();
                    for j in 0..PHASES {
                        let tc = ti - j as f64 / PHASES as f64;
                        let mut bus = fifo(acq.regs().single(), |_, k| {
                            f(c0 + (k as f64 - tc) * 40.0).round() as i32
                        });
                        let mut al = Align { edge: Some(edge), lane: lane as u8, skip: None };
                        let out =
                            lanes(&mut bus, &acq, &win, [ChanY::default(); 2], vectors, &mut al);
                        cols.push(drawn_edge_column(&out[lane], 0.0).unwrap_or(f64::NAN));
                    }
                    let mean = cols.iter().sum::<f64>() / PHASES as f64;
                    let spread = cols.iter().cloned().fold(f64::MIN, f64::max)
                        - cols.iter().cloned().fold(f64::MAX, f64::min);
                    std::eprintln!(
                        "UNIT vectors {vectors} ratio {ratio} mean {mean:.2} spread {spread:.2}"
                    );
                    // whole-output skip: the drawn edge within +-0.5 column of crossing_out's fit = spread <= 1.0 over the
                    // phases; + 0.1: crossing_out's band (the samples' extent, narrowed near an extreme) is not this
                    // measure's (the drawn extent), so the two fits take slightly different columns (measured <= 1.01)
                    if !((mean - 150.0).abs() <= 1.0 && spread <= 1.1) {
                        bad.push(std::format!("vectors {vectors} tb {tb} {depth:?} {ch_on:?} ratio {ratio} win_len {}: mean {mean:.2} spread {spread:.2}", win.win_len));
                    }
                }
            }
        }
        (settings, bad)
    }

    /// (Unit: spread 2.55 columns at 5 ns/div, ratio 40.) The unit's recorded edge (`UNIT_EDGE`) drawn in
    /// both trace styles: the drawn edge averages within 1.0 column of the trigger column 150 and wanders by at most
    /// 1.1 column over the phases (1.0 = the whole-column skip). Before the fix (first output at or beyond the
    /// level): ratio 40 spread 3.59, 54 of 77 settings off (join).
    #[test]
    fn recorded_unit_edge_sits_at_the_trigger_column_for_every_interp_setting() {
        for vectors in [false, true] {
            let (settings, bad) = recorded_edge_off_settings(&UNIT_EDGE, vectors);
            assert!(settings > 0);
            assert!(
                bad.is_empty(),
                "{} of {settings} INTERP settings off the trigger column:\n{}",
                bad.len(),
                bad.join("\n")
            );
        }
    }

    /// (Unit: m4align crossings 150.31-151.47, mean 150.92 after the fix.) The fw draws with
    /// vectors (`window::Render` default; column c = points c - 1 and c), crossing_out fitted the join columns (point o
    /// joined to o + 1), so the vectors-drawn edge sat one column right of the trigger column. The recorded edge
    /// with vectors (and join) in every INTERP setting: mean within 1.0 column of 150, spread <= 1.1.
    #[test]
    fn d11_recorded_edge_drawn_with_vectors_sits_at_the_trigger_column() {
        for vectors in [true, false] {
            let (settings, bad) = recorded_edge_off_settings(&D11_EDGE, vectors);
            assert!(settings > 0);
            assert!(
                bad.is_empty(),
                "{} of {settings} INTERP settings off the trigger column:\n{}",
                bad.len(),
                bad.join("\n")
            );
        }
    }

    /// Measurement, run by hand: the spread of the unit check's crossing over 19 captures of the edge
    /// (tb 0, ratio 40, vectors) at random sub-sample phases with Gaussian sample noise `sigma` codes, 4000 sets:
    /// prints the spread's percentiles and the share of sets within 1.0 / 1.16 / 1.25. Measured (release build):
    /// sigma 0: median 0.92, p99 1.03, P(<= 1.0) 0.846; 0.5: 0.95, 1.14, 0.748; 1.0: 0.96, 1.19, 0.662 (P(<= 1.25) 0.998);
    /// 1.5: 0.98, 1.29, 0.553. A whole-output skip leaves a residual uniform over 1.0 column, so any per-capture
    /// difference between crossing_out's estimate and the check's fit (bands, sample noise) pushes the spread past 1.0.
    /// `cargo test --release --target x86_64-unknown-linux-gnu -p fpgamap --lib -- --ignored g3_noise --nocapture`
    #[test]
    #[ignore]
    fn g3_noise_spread_of_19_captures() {
        let (f, c0) = edge_line(&D11_EDGE);
        let acq = Acq {
            tb: 0,
            depth: Depth::K4,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        let win = Window::of(&acq);
        let ti = f64::from(trig_align::trig_index(&win, &acq));
        let edge = trig_align::Edge { level: 0, falling: false };
        let mut st = 0x9e3779b97f4a7c15u64;
        let mut uni = move || {
            st ^= st << 13;
            st ^= st >> 7;
            st ^= st << 17;
            (st >> 11) as f64 / (1u64 << 53) as f64
        };
        for sigma in [0.0, 0.3, 0.5, 1.0, 1.5] {
            let mut spreads = std::vec::Vec::new();
            let mut means = std::vec::Vec::new();
            for _ in 0..4000 {
                let mut cols = std::vec::Vec::new();
                for _ in 0..19 {
                    let tc = ti - uni();
                    let noise: std::vec::Vec<f64> = (0..SRC_N)
                        .map(|_| {
                            sigma
                                * (-2.0 * uni().max(1e-12).ln()).sqrt()
                                * (2.0 * core::f64::consts::PI * uni()).cos()
                        })
                        .collect();
                    let mut bus = fifo(false, |_, k| {
                        (f(c0 + (k as f64 - tc) * 40.0) + noise[k % SRC_N]).round() as i32
                    });
                    let mut al = Align { edge: Some(edge), lane: 0, skip: None };
                    let out = lanes(&mut bus, &acq, &win, [ChanY::default(); 2], true, &mut al);
                    cols.push(drawn_edge_column(&out[0], 0.0).unwrap());
                }
                let (lo, hi) =
                    cols.iter().fold((f64::MAX, f64::MIN), |(l, h), &c| (l.min(c), h.max(c)));
                spreads.push(hi - lo);
                means.push(cols.iter().sum::<f64>() / 19.0);
            }
            spreads.sort_by(|a, b| a.partial_cmp(b).unwrap());
            means.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let ok = spreads.iter().filter(|&&s| s <= 1.0).count() as f64 / spreads.len() as f64;
            let p =
                |b: f64| spreads.iter().filter(|&&s| s <= b).count() as f64 / spreads.len() as f64;
            std::println!(
                "G3 sigma {sigma}: spread median {:.2} p90 {:.2} p99 {:.2} max {:.2}; P(spread <= 1.0) {:.3}, <= 1.16 {:.3}, <= 1.25 {:.3}; mean p5 {:.2} p95 {:.2}",
                spreads[2000],
                spreads[3600],
                spreads[3960],
                spreads[3999],
                ok,
                p(1.16),
                p(1.25),
                means[200],
                means[3800]
            );
        }
    }
    const SRC_N: usize = 256;

    /// The CH1 + CH2 trace of the window `win` (equal V/div, zero at the centre: 1 code = 1 px), computed from the
    /// source samples `a(k)` / `b(k)` (k = the read's pop index), without the readers, the pair stream and ColumnSpans:
    ///  - PASS: point n = a(n) + b(n); ZIP: the points 2i, 2i + 1 = the sums of the lower and of the upper extremes;
    ///  - INTERP by r: point n lies (n - win_len / 2) / r samples after the trigger sample, source index
    ///    3 + SPARE + half_span; both lanes convolved with the 8 taps of phase floor(16 k / r), rounded half up, added;
    ///  - point n belongs to column floor(300 n / win_len); a column spans its points, with vectors also the point
    ///    before them, with dots also the point after them (ZIP: only its own points).
    fn sum_trace(
        win: &crate::window::Window,
        vectors: bool,
        a: impl Fn(i32) -> i32,
        b: impl Fn(i32) -> i32,
    ) -> [Span; SPAN_COLS] {
        use crate::window::Mode;
        use scope_core::interp::{COEF, TAPS};
        let n = i32::from(win.win_len);
        let point = |i: i32| match win.mode {
            Mode::Pass => a(i) + b(i),
            Mode::Zip(_) => {
                let (j, k) = (i & !1, i | 1);
                if i == j {
                    a(j).min(a(k)) + b(j).min(b(k))
                } else {
                    a(j).max(a(k)) + b(j).max(b(k))
                }
            }
            Mode::Interp(ratio) => {
                let r = i32::from(ratio);
                let at = (i32::from(trig_align::SPARE) + win.half_span() as i32) * r + i - n / 2;
                let (first, taps) = (at / r, &COEF[(16 * (at % r) / r) as usize]);
                let lane = |x: &dyn Fn(i32) -> i32| {
                    let sum: i32 =
                        (0..TAPS).map(|t| i32::from(taps[t]) * x(first + t as i32)).sum();
                    (f64::from(sum) / 16384.0 + 0.5).floor().clamp(-128.0, 127.0) as i32
                };
                lane(&a) + lane(&b)
            }
        };
        let row: Vec<i8> = (0..n).map(|i| point(i).clamp(-100, 99) as i8).collect();
        let zip = matches!(win.mode, Mode::Zip(_));
        core::array::from_fn(|col| {
            let mut own = (0..n).filter(|i| i * SPAN_COLS as i32 / n == col as i32);
            let Some(first) = own.next() else { return EMPTY };
            let last = own.next_back().unwrap_or(first);
            let (lo, hi) = match (zip, vectors) {
                (true, _) => (first, last),
                (false, true) => ((first - 1).max(0), last),
                (false, false) => (first, (last + 1).min(n - 1)),
            };
            let shown = &row[lo as usize..=hi as usize];
            Span { top: *shown.iter().max().unwrap(), bottom: *shown.iter().min().unwrap() }
        })
    }

    /// CH1, CH2 and their sum for PASS, ZIP and INTERP windows in both styles, every column as `sum_trace` computes it from
    /// the input samples (a lane alone = its sum with 0). The Math read draws the lanes as the read without Math does,
    /// also with a position and a scale on CH2, whose trace is the one of its own ChanY.
    #[test]
    fn display_math_draws_both_lanes_and_their_sum() {
        use crate::window::Mode;
        use scope_core::chan_math::{Lane, Math, Op};
        let (a, b) = (|k: i32| k * 7 % 160 - 80, |k: i32| 60 - k * 3 % 120);
        let read = || fifo(false, move |ch, k| if ch == 0 { a(k as i32) } else { b(k as i32) });
        let (y1, y2) = (ChanY::default(), ChanY { off: 3, scale: 900, pos: -20 });
        let math = Math::new(
            Op::Add,
            Lane { pos: 0, vdiv_uv: 1_000_000 },
            Lane { pos: 0, vdiv_uv: 1_000_000 },
        );
        let acq_of = |tb: u8| Acq {
            tb,
            depth: Depth::K4,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        let pass_tb = (0..crate::acq::TIMEBASES as u8)
            .find(|&tb| Window::of(&acq_of(tb)).mode == Mode::Pass)
            .unwrap();
        let mut modes = [0; 3];
        for tb in [0u8, 3, 15, pass_tb] {
            let acq = acq_of(tb);
            let win = Window::of(&acq);
            modes[match win.mode {
                Mode::Pass => 0,
                Mode::Zip(_) => 1,
                Mode::Interp(_) => 2,
            }] += 1;
            let count = crate::window::take_pops(&win);
            for vectors in [true, false] {
                let what = std::format!("tb {tb} vectors {vectors}");
                let plain = lanes(&mut read(), &acq, &win, [y1; 2], vectors, &mut Align::default());
                assert_eq!(plain[0], sum_trace(&win, vectors, a, |_| 0), "{what}: CH1");
                assert_eq!(plain[1], sum_trace(&win, vectors, |_| 0, b), "{what}: CH2");
                for y in [y1, y2] {
                    let own =
                        lanes(&mut read(), &acq, &win, [y1, y], vectors, &mut Align::default());
                    let (mut out, mut sum) = ([[EMPTY; SPAN_COLS]; 2], [EMPTY; SPAN_COLS]);
                    let mut bus = read();
                    display_math(
                        &mut bus,
                        &DisplayRead { win: &win, acq: &acq, part: Partial::Whole, vectors },
                        (0, count),
                        math,
                        MathLanes { channels: &mut out, y: [y1, y], math: &mut sum },
                        None,
                        &mut Align::default(),
                    )
                    .unwrap();
                    assert_eq!(bus.pops, count as usize, "{what}: one read");
                    assert_eq!(out, own, "{what}: the lanes beside Math");
                    assert_eq!(sum, sum_trace(&win, vectors, a, b), "{what}: Math trace on lane 2");
                }
            }
        }
        assert!(modes.iter().all(|&n| n > 0), "PASS, ZIP and INTERP windows: {modes:?}");
    }

    /// Math = LPF1 of a sine record (amplitude 60 codes, period 11 samples at Fs/22, 200 at
    /// Fs/399: about twice the cutoff; INTERP 100) in one ZIP, one PASS and one INTERP time base (4K, Sample). Right of column 30
    /// the Math lane's peak-to-peak / CH1's = the single-pole |H| at the sine's frequency within +-10 % (the filter
    /// runs per record sample, so its cutoff is the promised fraction of the sample rate in every window mode). The left
    /// 30 columns are within 2 codes of a reference IIR (f64) run from the record start and drawn the same way (the
    /// display window's samples; ZIP = a PASS window of its span), so the read's lead hides the filter's start.
    #[test]
    fn lpf_math_lane_ripple_is_the_single_pole_gain() {
        use crate::acq::TIMEBASES;
        use crate::window::{self, Mode, Place, take_window};
        use fpga_model::{Fmt, Record, Take};
        use scope_core::chan_math::{CUTOFF_SHIFTS, Lane, Math, Op, display_read};
        let acq_of = |tb: u8| Acq {
            tb,
            depth: Depth::K4,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        let mode = |tb: u8| Window::of(&acq_of(tb)).mode;
        let tbs = 0..TIMEBASES as u8;
        let interp_tb = tbs
            .clone()
            .filter(|&tb| matches!(mode(tb), Mode::Interp(_)))
            .max_by_key(|&tb| Window::of(&acq_of(tb)).span())
            .unwrap();
        let pass_tb = tbs.clone().find(|&tb| mode(tb) == Mode::Pass).unwrap();
        let zip_tb = tbs.clone().find(|&tb| matches!(mode(tb), Mode::Zip(_))).unwrap();
        // the read `read` of a record with CH1 = `x` and its trigger in the middle
        let taken = |acq: &Acq, x: &[i8], read: &Window| {
            let quiet = std::vec![0; x.len()];
            let record = Record::new(
                Fmt::Dual,
                acq.regs().ring_log2(),
                0,
                [x, &quiet],
                Some((x.len() / 2, 0)),
            );
            let mut b = RegFile::with(Take::held(
                std::vec![record],
                regs::status::STOPPED | regs::status::DONE_ANY,
            ));
            window::write(&mut b, read, Place::of(acq, false));
            window::take(&mut b, &mut crate::readout::test_claim(crate::readout::Holder::Shadow));
            assert!(window::ready(&mut b));
            b
        };
        let pp = |l: &[Span; SPAN_COLS]| {
            let d: Vec<&Span> = l[30..].iter().filter(|s| !s.is_empty()).collect();
            assert!(d.len() >= 250, "drawn columns {}", d.len());
            d.iter().map(|s| i32::from(s.top)).max().unwrap()
                - d.iter().map(|s| i32::from(s.bottom)).min().unwrap()
        };
        for tb in [zip_tb, pass_tb, interp_tb] {
            for cutoff in [0u8, 4] {
                let acq = acq_of(tb);
                let win = Window::of(&acq);
                let k = i32::from(CUTOFF_SHIFTS[cutoff as usize]);
                // the INTERP screen holds ~150 samples: one period of 100 (|H| 0.24) fits right of column 30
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
                let mut bus = taken(&acq, &x, &read);
                let mut out = [[EMPTY; SPAN_COLS]; 2];
                let y = ChanY::default();
                let mut l2 = [EMPTY; SPAN_COLS];
                display_math(
                    &mut bus,
                    &DisplayRead { win: &win, acq: &acq, part: Partial::Whole, vectors: true },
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
                    "tb {tb}: the read = its window"
                );
                let a = 1.0 / f64::from(1 << k);
                let h = a / (1.0 - 2.0 * (1.0 - a) * w.cos() + (1.0 - a) * (1.0 - a)).sqrt();
                let ratio = f64::from(pp(&out[1])) / f64::from(pp(&out[0]));
                assert!(
                    (ratio / h - 1.0).abs() <= 0.10,
                    "tb {tb} {win:?} k {k}: ripple ratio {ratio:.3} vs |H| {h:.3}"
                );
                // The reference IIR from the record start, drawn from the display window's samples
                let mut yr = f64::from(x[0]);
                let r: Vec<i8> = x
                    .iter()
                    .map(|&v| {
                        yr += (f64::from(v) - yr) * a;
                        yr.round() as i8
                    })
                    .collect();
                let rw = match win.mode {
                    Mode::Zip(_) => Window {
                        mode: Mode::Pass,
                        win_start: win.win_start,
                        win_len: win.span() as u16,
                    },
                    _ => win,
                };
                let src = take_window(&rw);
                let mut rb = taken(&acq, &r, &src);
                let mut want = [EMPTY; SPAN_COLS];
                let mut cs = ColumnSpans::new(
                    &mut want,
                    y,
                    Style::of(true, win.mode),
                    0,
                    299,
                    u32::from(rw.win_len),
                    0,
                );
                window::window_points(
                    &mut rb,
                    false,
                    &rw,
                    (0, acq.depth.samples()),
                    src.win_len,
                    |[c, _]| cs.push(c),
                );
                cs.finish();
                for c in 0..30 {
                    let (g, e) = (out[1][c], want[c]);
                    assert!(
                        (i32::from(g.top) - i32::from(e.top)).abs() <= 2
                            && (i32::from(g.bottom) - i32::from(e.bottom)).abs() <= 2,
                        "tb {tb} k {k} column {c}: {g:?} vs reference {e:?}"
                    );
                }
            }
        }
    }

    /// The PASS / ZIP lanes of `display_math` before the burst read (per-pop chunks of 64, PairStream),
    /// kept as the oracle of `display_math_bursts_match_per_pop_read`.
    fn display_math_per_pop<B: crate::Bus>(
        bus: &mut B,
        win: &crate::window::Window,
        count: u16,
        math: scope_core::chan_math::Math,
        vectors: bool,
        lanes: MathLanes,
    ) {
        use scope_core::chan_math::{PairStream, STAGE_POPS, span_code};
        let n = u32::from(win.win_len);
        let x1 = crate::window::COLS as u16 - 1;
        let style = Style::of(vectors, win.mode);
        let MathLanes { channels: [o0, o1], y: [y, y2], math: o2 } = lanes;
        let mut ca = ColumnSpans::new(o0, y, style, 0, x1, n, 0).tail(0);
        let mut cb = ColumnSpans::new(o1, y2, style, 0, x1, n, 0).tail(0);
        let mut cm = ColumnSpans::new(o2, ChanY::default(), style, 0, x1, n, 0).tail(0);
        assert!(win.interp_source().is_none());
        let peak = matches!(win.mode, crate::window::Mode::Zip(_));
        let mut ps = PairStream::new(math, peak);
        let (mut pa, mut pb, mut m) = ([0u16; STAGE_POPS], [0u16; STAGE_POPS], [0i16; STAGE_POPS]);
        let mut at = 0u16;
        while at < count {
            let k = ((count - at) as usize).min(STAGE_POPS);
            for (a, b) in pa[..k].iter_mut().zip(&mut pb[..k]) {
                let w = bus.pop(regs::RECORD_FIFO);
                (*a, *b) = (w & 0xFF, w >> 8);
            }
            ps.lane_a(&pa[..k]);
            let got = ps.lane_b(&pb[..k], &mut m[..k]);
            for i in 0..k {
                ca.push(pa[i] as u8 as i8);
                cb.push(pb[i] as u8 as i8);
                let c =
                    if i < got { m[i] } else { math.code(pa[i] as u8 as i8, pb[i] as u8 as i8) };
                cm.push(span_code(c));
            }
            at += k as u16;
        }
        ca.finish();
        cb.finish();
        cm.finish();
    }

    /// The burst read of `display_math` (two chunk slots, halves drawn during the bursts) draws every lane
    /// exactly as the per-pop read did and pops the same counts: PASS and ZIP windows of every timebase, the three
    /// ops at equal and unequal V/div, vectors / dots, full and odd / short pop counts.
    #[test]
    fn display_math_bursts_match_per_pop_read() {
        use scope_core::chan_math::{Lane, Math, Op};
        let read = || {
            fifo(false, |ch, k| {
                if ch == 0 {
                    (k as i32 * 37 % 256) - 128
                } else {
                    ((k * k) as i32 * 11 % 251) - 125
                }
            })
        };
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
        for tb in 0..crate::acq::TIMEBASES as u8 {
            let acq = Acq {
                tb,
                depth: Depth::K4,
                ch_on: [true, true],
                mode: if tb % 3 == 0 { AcqMode::Peak } else { AcqMode::Sample },
                split: 0,
                seg_choice: 0,
                lp: 0,
            };
            let win = Window::of(&acq);
            if win.interp_source().is_some() {
                continue;
            }
            match win.mode {
                crate::window::Mode::Zip(_) => zip += 1,
                _ => pass += 1,
            }
            let full = win.win_len;
            // ZIP windows pop whole (max, min) pairs: even counts only (PairStream::lane_a's PEAK chunk rule)
            let odd_ok = !matches!(win.mode, crate::window::Mode::Zip(_));
            for count in [full, full - 1, 1, 2, 33, 34, 62, 64, 66, 96, 97]
                .into_iter()
                .filter(|c| odd_ok || c % 2 == 0)
            {
                for math in maths {
                    for vectors in [true, false] {
                        let (mut a, mut a2, mut b, mut b2) = (
                            [[EMPTY; SPAN_COLS]; 2],
                            [EMPTY; SPAN_COLS],
                            [[EMPTY; SPAN_COLS]; 2],
                            [EMPTY; SPAN_COLS],
                        );
                        let mut bus = read();
                        display_math(
                            &mut bus,
                            &DisplayRead { win: &win, acq: &acq, part: Partial::Whole, vectors },
                            (0, count),
                            math,
                            MathLanes { channels: &mut a, y: [y1, y2], math: &mut a2 },
                            None,
                            &mut Align::default(),
                        )
                        .unwrap();
                        let mut ref_bus = read();
                        display_math_per_pop(
                            &mut ref_bus,
                            &win,
                            count,
                            math,
                            vectors,
                            MathLanes { channels: &mut b, y: [y1, y2], math: &mut b2 },
                        );
                        let at = (tb, count, math.op(), vectors);
                        assert_eq!(bus.pops, count as usize, "{at:?}: pops");
                        assert!(a == b && a2 == b2, "{at:?}: lanes differ");
                    }
                }
            }
        }
        assert!(zip > 0 && pass > 0, "zip {zip} pass {pass}");
    }
}
