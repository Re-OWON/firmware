//! The bus sequences of `scope_core::spans` (the model and the pure parts are there; re-exported here).
pub use scope_core::spans::*;

use crate::meas_stream::code;
use crate::window::ChanY;
use crate::trig_align::{self, Align};
use core::ptr::addr_of_mut;

use crate::{regs, Bus};

/// The trace port writes of `words`, live traces and references alike: span_ptr = {lane [11:9], column 0}, then one
/// span_data word per column; the port wraps column 299 to column 0 of the next lane of the group (0 -> 1 -> 2, 4 -> .. -> 7).
#[inline(always)]
pub(crate) fn push_lanes<B: Bus>(bus: &mut B, lane: usize, words: impl Iterator<Item = u16>) {
    bus.set_ptr(regs::SPAN_PTR, (lane << 9) as u16);
    for w in words {
        bus.push(regs::SPAN_DATA, w);
    }
}

/// The port writes of one frame (no status check): the 300 words of lane 0, of lane 1 and of lane 2 (`push_lanes`),
/// cmd_span_swap. 902 writes; the spans are read in place.
fn push_frame<B: Bus>(bus: &mut B, frame: &Frame, lane2: &[Span; SPAN_COLS]) {
    push_lanes(bus, 0, frame.iter().chain([lane2]).flatten().map(|s| s.port_word()));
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
/// never claimed while a frame it belongs to can still go up (review 2026-12-18-30h-issues R1 (b)):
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

/// One display lane (fw shadow display pops): `count` FIFO pops of `win` from `fifo` into `out`, the window's points
/// from window::window_points (PASS / ZIP as read, INTERP through the 8-tap MCU interpolation; the same emitter as the
/// screen read-out). `part` = the written part of the record (`take::read_part` at the take's READY, `Partial::mask`):
/// a running or held roll record (roll review): the window points before the written part stay empty
/// (Window::roll_miss); a non-roll deep record (`Acq::deep`): the window points before and after the
/// written part of a record cut by a stop request stay empty (Window::cut_mask; a complete record: none).
#[allow(clippy::too_many_arguments)]
#[inline(always)]
pub fn display_lane<B: crate::Bus>(bus: &mut B, fifo: crate::regs::Fifo, out: &mut [Span; SPAN_COLS], y: ChanY, vectors: bool,
                                  win: &crate::window::Window, acq: &crate::acq::Acq, part: crate::take::Partial, count: u16) {
    display_lane_at(bus, fifo, out, y, vectors, win, acq, part, count, &mut Align::default());
}

/// `display_lane` with the sub-sample trigger alignment (trig_align, S7 M4): an INTERP window of ratio >=
/// trig_align::MIN_RATIO is drawn from the interpolated source started `align.skip` outputs late; the trigger lane's read
/// (`align.edge` Some) buffers its source pops, finds the crossing and stores the skip for the other lane. Any other
/// window (or no stored skip) = the nominal start, as `display_lane`.
// The body is display_lane_ets (the fw's one call, shadow::pops, is that one).
#[allow(clippy::too_many_arguments)]
#[inline]
pub fn display_lane_at<B: crate::Bus>(bus: &mut B, fifo: crate::regs::Fifo, out: &mut [Span; SPAN_COLS], y: ChanY, vectors: bool,
                                     win: &crate::window::Window, acq: &crate::acq::Acq, part: crate::take::Partial, count: u16,
                                     align: &mut Align) {
    display_lane_ets(bus, fifo, out, y, vectors, win, acq, part, count, align, None);
}

/// `display_lane_at` with Acquisition ETS (scope_core hold_ets.rs): `ets` = the Hold state, this lane's index and,
/// on the trigger lane's read only, the record's facts. An aligned read pops and aligns as `display_lane_at` (the bus sequence is Sample's), hands its
/// source samples and skip to `Hold::ets_read` (the trigger lane: with the phase quality, `trig_align::phase_of`)
/// and, while ETS is locked, draws the lane from the bin means (`Hold::ets_points`) instead of the interpolation.
// No inline attribute, as display_lane before it: the fw's one call (shadow::pops) inlines it into Shadow::poll (hot).
#[allow(clippy::too_many_arguments)]
#[cfg_attr(target_os = "none", optimize(speed))] // FB2-FW-OPTZ: hot per-sample path, instantiated in fw (fw crate at "z")
pub fn display_lane_ets<B: crate::Bus>(bus: &mut B, fifo: crate::regs::Fifo, out: &mut [Span; SPAN_COLS], y: ChanY, vectors: bool,
                                      win: &crate::window::Window, acq: &crate::acq::Acq, part: crate::take::Partial, count: u16,
                                      align: &mut Align, ets: Option<(&mut crate::hold::Hold, usize, Option<crate::hold::EtsRun>)>) {
    let (miss, tail) = part.mask(acq, win);
    let n = win.win_len;
    let x1 = crate::window::COLS as u16 - 1;
    let mut cs = ColumnSpans::new(out, y, Style::of(vectors, win.mode), 0, x1, n as u32, miss).tail(tail);
    match aligned_ratio(win, count) {
        Some(ratio) => {
            let mut buf = [0i8; trig_align::SRC_MAX];
            let x = &mut buf[..count as usize];
            let phase = lane_skip(bus, fifo, x, win, acq, ratio, vectors, align);
            let skip = phase.skip;
            // the ETS hook (one non-inlined call, `ets_lane`); Sample and ETS share this one read
            let from_bins = match ets {
                Some(ets) if n as u32 == crate::window::COLS => ets_lane(&mut cs, x, phase, align.edge, win, acq, ratio, vectors, ets),
                _ => false,
            };
            if !from_bins {
                let mut sh = crate::interp::Shift::<1>::with_skip(ratio, n, skip);
                for &v in x.iter() {
                    sh.push([v], |[v]| cs.push(v));
                }
            }
        }
        None => crate::window::window_points(bus, fifo, win, count, |v| cs.push(v)),
    }
    cs.finish();
}

/// The Acquisition ETS part of one aligned lane read (`display_lane_ets`, scope_core hold_ets.rs): the trigger lane's
/// read (`run` Some) places the record's crossing (`trig_align::with_place`, the windowed-sinc search: an ETS read only)
/// when the lane has the trigger edge, then `Hold::ets_read` feeds the bins; true = the lane was drawn from the bin
/// means into `cs` (`Hold::ets_points`), false = the caller draws the real-time trace. Not generic over the bus and
/// never inlined: the fw's one display-lane read (`display_lane_ets`, speed) carries only this call, and the ETS code
/// builds once at the crate's size level (F5-ETS review D8 flash growth).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
#[cfg_attr(target_os = "none", optimize(size))] // F5-ETS D8: ETS-only, once per lane read; size over speed
fn ets_lane(cs: &mut ColumnSpans<'_>, x: &[i8], phase: crate::hold::EtsPhase, edge: Option<trig_align::Edge>,
            win: &crate::window::Window, acq: &crate::acq::Acq, ratio: u16, vectors: bool,
            (hold, lane, run): (&mut crate::hold::Hold, usize, Option<crate::hold::EtsRun>)) -> bool {
    let trig = match (run, edge) {
        (Some(run), Some(e)) => Some((run, trig_align::with_place(phase, x, win, acq, ratio, e, vectors))),
        (Some(run), None) => Some((run, phase)),
        (None, _) => None,
    };
    hold.ets_read(lane, x, ratio, trig) && {
        hold.ets_points(lane, |v| cs.push(v));
        true
    }
}

/// The ratio of an INTERP window the display aligns (ratio >= trig_align::MIN_RATIO, `count` source pops fit
/// trig_align::SRC_MAX); None = the nominal read (`window::window_points`).
#[inline(always)]
fn aligned_ratio(win: &crate::window::Window, count: u16) -> Option<u16> {
    match win.interp_source() {
        Some((src, ratio)) if ratio >= trig_align::MIN_RATIO && count == src.win_len && count as usize <= trig_align::SRC_MAX => Some(ratio),
        _ => None,
    }
}

/// The skip of one aligned lane read: `x` = its `count` source pops (popped here when this is the trigger lane, else
/// popped too and the stored skip used), drawn in the trace style `vectors`. The trigger lane stores its skip in `align`.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn lane_skip<B: crate::Bus>(bus: &mut B, fifo: crate::regs::Fifo, x: &mut [i8], win: &crate::window::Window, acq: &crate::acq::Acq,
                            ratio: u16, vectors: bool, align: &mut Align) -> crate::hold::EtsPhase {
    for v in x.iter_mut() {
        *v = code(bus.pop(fifo));
    }
    match align.edge {
        Some(e) => {
            let p = trig_align::phase_of(x, win, acq, ratio, e, vectors);
            align.skip = Some(p.skip);
            p
        }
        None => {
            let skip = align.skip.unwrap_or(trig_align::nominal_skip(win, ratio));
            crate::hold::EtsPhase { skip, place: skip, ok: false }
        }
    }
}

/// Lane 0 (CH1, `y`), lane 1 (CH2) and the Math trace into lane 2 from one paired read of the display window: chunks of
/// <= MATH_CHUNK pops of FIFO A, then the same indices of FIFO B (independent word pointers per channel,
/// docs/35-readout '2. New inside'), combined by chan_math::PairStream. The math lane's mapping: 1 div = the math unit,
/// zero at the screen centre (ChanY identity); ZIP windows = (max, min) pairs (docs/35-readout.md:21) -> interval
/// bounds (chan_math PEAK). INTERP: both lanes interpolated alike (interp::Shift over both lanes), the points combined.
/// Same roll / cut masks for both lanes (same record indices). Pops `count` of each FIFO.
/// `lane2` = (CH2's ChanY, lane 2); CH2 is drawn from the same FIFO B pops.
/// PASS / ZIP windows pop by FIFO bursts (`Burst::read_while`, the fw's DMA) of MATH_CHUNK pops per lane
/// into two chunk slots: while chunk i of A, then of B is transferred, the first, then the second half of chunk i - 1
/// is combined and drawn (the pop order of FIFO A / B and every drawn point stay as before). Err = a burst failed (the
/// lanes are then partly drawn; the caller aborts the run). INTERP windows keep their per-pop read.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
pub fn display_math<B: crate::Bus + crate::Burst>(bus: &mut B, out: &mut [[Span; SPAN_COLS]; 2], lane2: (ChanY, &mut [Span; SPAN_COLS]),
                                   y: ChanY, math: scope_core::chan_math::Math, vectors: bool, win: &crate::window::Window,
                                   acq: &crate::acq::Acq, part: crate::take::Partial, count: u16) -> Result<(), B::Error> {
    display_math_at(bus, out, lane2, y, math, vectors, win, acq, part, count, &mut Align::default())
}

/// `display_math` with the sub-sample trigger alignment (`display_lane_at`): an aligned INTERP window pops the trigger
/// lane's FIFO (`align.lane`) first into a buffer (the FIFOs keep independent pointers), finds the crossing, then
/// pops the other FIFO per point; both lanes and the Math trace start `skip` outputs late.
#[inline]
#[allow(clippy::too_many_arguments)]
pub fn display_math_at<B: crate::Bus + crate::Burst>(bus: &mut B, out: &mut [[Span; SPAN_COLS]; 2], lane2: (ChanY, &mut [Span; SPAN_COLS]),
                                   y: ChanY, math: scope_core::chan_math::Math, vectors: bool, win: &crate::window::Window,
                                   acq: &crate::acq::Acq, part: crate::take::Partial, count: u16, align: &mut Align) -> Result<(), B::Error> {
    display_math_piece(bus, out, lane2, y, math, vectors, win, acq, part, (0, count), None, align)
}

/// The state of a paired display read drawn over several plan steps (take::DISPLAY_CHUNK_POPS, S7-LPFSTEP): the
/// column binning of the lanes and the LPF state after the record indices drawn so far, kept by the shadow run
/// between the steps (`display_math_piece`).
#[derive(Clone, Copy, Debug)]
pub struct MathResume {
    /// CH1, CH2, the Math trace.
    pos: [ColumnPos; 3],
    acc: Option<i32>,
    /// The read's next index (the `first` of the next piece).
    next: u16,
}

impl MathResume {
    /// The read's index the next piece starts at.
    pub fn next(&self) -> u16 {
        self.next
    }
}

/// The INTERP source read of `display_math_piece` (one piece: take::DISPLAY_CHUNK_POPS, an INTERP read is one Pop), in its
/// own frame so its sample buffer and interpolators do not add to the chunked read's stack frame.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
#[cfg_attr(target_os = "none", optimize(speed))] // FB2-FW-OPTZ: hot per-sample path, instantiated in fw (fw crate at "z")
fn display_math_interp<B: crate::Bus + crate::Burst>(bus: &mut B,
                       (ca, cb, cm): (&mut ColumnSpans<'_>, &mut ColumnSpans<'_>, &mut ColumnSpans<'_>),
                       math: scope_core::chan_math::Math, win: &crate::window::Window, acq: &crate::acq::Acq,
                       count: u16, lead: u16, ratio: u16, vectors: bool, align: &mut Align) -> Result<(), B::Error> {
    use scope_core::chan_math::span_code;
    let fifo = crate::regs::FIFO;
    // Math LPF: the read's `lead` samples first, filtered only; then the INTERP source window as without it
    let mut lpf = scope_core::chan_math::Lpf::of(&math);
    for _ in 0..lead {
        let v = [code(bus.pop(fifo[0])), code(bus.pop(fifo[1]))];
        if let Some(f) = lpf.as_mut() {
            f.step(v[0], v[1]);
        }
    }
    let count = count - lead;
    let aligned = aligned_ratio(win, count).filter(|_| align.edge.is_some());
    let tl = (align.lane & 1) as usize;
    let mut buf = [0i8; trig_align::SRC_MAX];
    let skip = match aligned {
        Some(r) => lane_skip(bus, fifo[tl], &mut buf[..count as usize], win, acq, r, vectors, align).skip,
        None => trig_align::nominal_skip(win, ratio),
    };
    let mut sh = crate::interp::Shift::<2>::with_skip(ratio, win.win_len, skip);
    // Math LPF: the filter runs per source sample, its codes (pos added back) interpolated like a lane
    let mut shf = crate::interp::Shift::<1>::with_skip(ratio, win.win_len, skip);
    for i in 0..count as usize {
        let v = if aligned.is_some() {
            let o = code(bus.pop(fifo[tl ^ 1]));
            if tl == 0 { [buf[i], o] } else { [o, buf[i]] }
        } else {
            [code(bus.pop(fifo[0])), code(bus.pop(fifo[1]))]
        };
        let plain = lpf.is_none();
        sh.push(v, |[a, b]| {
            ca.push(a);
            cb.push(b);
            if plain {
                cm.push(span_code(math.code(a, b)));
            }
        });
        if let Some(f) = lpf.as_mut() {
            let pos = f.pos();
            let c = (f.step(v[0], v[1]) + pos).clamp(i8::MIN as i32, i8::MAX as i32) as i8;
            shf.push([c], |[y]| cm.push(span_code((y as i32 - pos) as i16)));
        }
    }
    Ok(())
}

/// `display_math_at` over the pieces of one read (take::DISPLAY_CHUNK_POPS): `piece` = (the read's first index of
/// this piece, its pop count per FIFO); the pieces come in order. `resume` = None at the read's start (the lanes
/// are cleared), the state of the earlier pieces after it; the read's last piece finishes the lanes and leaves None.
/// `resume` None: one call that finishes the lanes after `count` pops (`display_math_at`).
/// A PASS / ZIP window only: an INTERP window's read is one piece (`resume` stays None). The pops, filter and drawn
/// points equal one call over the whole read (test lpf_zip_display_read_through_the_plan).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
#[cfg_attr(target_os = "none", optimize(speed))] // FB2-FW-OPTZ: hot per-sample path, instantiated in fw (fw crate at "z")
pub fn display_math_piece<B: crate::Bus + crate::Burst>(bus: &mut B, out: &mut [[Span; SPAN_COLS]; 2], lane2: (ChanY, &mut [Span; SPAN_COLS]),
                                   y: ChanY, math: scope_core::chan_math::Math, vectors: bool, win: &crate::window::Window,
                                   acq: &crate::acq::Acq, part: crate::take::Partial, piece: (u16, u16),
                                   mut resume: Option<&mut Option<MathResume>>, align: &mut Align) -> Result<(), B::Error> {
    use scope_core::chan_math::{display_read, span_code, PairStream};
    use crate::window::{Mode, Window};
    let fifo = crate::regs::FIFO;
    // Math LPF (chan_math::display_read): a ZIP window read as a PASS window of its span, `lead` samples
    // filtered but not drawn; `drawn` = the window of the drawn points
    let (read, lead) = display_read(&math, win, acq);
    let drawn = match (win.mode, read.mode) {
        (Mode::Zip(_), Mode::Pass) => Window { mode: Mode::Pass, win_start: read.win_start + lead as i32, win_len: read.win_len - lead },
        _ => *win,
    };
    let (miss, tail) = part.mask(acq, &drawn);
    let n = drawn.win_len as u32;
    let x1 = crate::window::COLS as u16 - 1;
    let style = Style::of(vectors, win.mode);
    let [o0, o1] = out;
    let (first, count) = piece;
    // a later piece continues the lanes and the filter of the earlier ones (no state: the read's start, lanes cleared)
    let st = resume.as_mut().and_then(|r| r.take()).filter(|r| first > 0 && r.next == first);
    // the lanes cleared at the read's start, kept and continued at `st` by a later piece
    fn lane(o: &mut [Span; SPAN_COLS], y: ChanY, style: Style, x1: u16, (n, miss, tail): (u32, u32, u32), at: Option<ColumnPos>) -> ColumnSpans<'_> {
        match at {
            Some(p) => ColumnSpans::kept(o, y, style, 0, x1, n, miss).tail(tail).at(p),
            None => ColumnSpans::new(o, y, style, 0, x1, n, miss).tail(tail),
        }
    }
    let w = (n, miss, tail);
    let mut ca = lane(o0, y, style, x1, w, st.map(|r| r.pos[0]));
    let (y2, o2) = lane2;
    let mut cb = lane(o1, y2, style, x1, w, st.map(|r| r.pos[1]));
    let mut cm = lane(o2, ChanY::default(), style, x1, w, st.map(|r| r.pos[2]));
    // one call (`resume` None, display_math_at: `count` may end early) or the read's last piece: the lanes finish
    let last = resume.is_none() || first as u32 + count as u32 >= read.win_len as u32;
    match win.interp_source() {
        None => {
            let peak = matches!(read.mode, Mode::Zip(_));
            let mut ps = PairStream::resume(math, peak, st.and_then(|r| r.acc));
            let mut m = [0i16; MATH_CHUNK];
            // the read's index of the next popped pair (the first `lead` only combined)
            let mut at_pop = first as usize;
            // one piece = pops of the same record indices of A and B: combined (PairStream), then drawn in order (the
            // first `lead` pops only combined); every piece but the window's last starts at an even index (ZIP pairs
            // stay whole)
            let mut draw = |pa: &[u16], pb: &[u16]| {
                let k = pa.len();
                ps.lane_a(pa);
                let got = ps.lane_b(pb, &mut m[..k]);
                let from = (lead as usize).saturating_sub(at_pop).min(k);
                at_pop += k;
                for i in from..k {
                    ca.push_inline(code(pa[i]));
                    cb.push(code(pb[i]));
                    // an odd PEAK tail (ZIP windows pop whole pairs) = the plain code of the pair
                    let c = if i < got { m[i] } else { math.code(code(pa[i]), code(pb[i])) };
                    cm.push(span_code(c));
                }
            };
            // [slot][lane]: the chunk being transferred and the chunk being drawn
            let mut slots = [[[0u16; MATH_CHUNK]; 2]; 2];
            let (mut at, mut prev, mut slot) = (0usize, 0usize, 0usize);
            loop {
                let k = (count as usize - at).min(MATH_CHUNK);
                let [s0, s1] = &mut slots;
                let (cur, old) = if slot == 0 { (s0, &*s1) } else { (s1, &*s0) };
                let [oa, ob] = old;
                if k == 0 {
                    draw(&oa[..prev], &ob[..prev]);
                    break;
                }
                // even split: the second half's PEAK pairs stay whole
                let mid = (prev / 2) & !1;
                // one `read_while` instance for both lanes (flash size): lane A's burst overlaps the first half
                for (l, nl) in cur.iter_mut().enumerate() {
                    let (lo, hi) = if l == 0 { (0, mid) } else { (mid, prev) };
                    bus.read_while(fifo[l], &mut nl[..k], || draw(&oa[lo..hi], &ob[lo..hi]))?;
                }
                (at, prev, slot) = (at + k, k, slot ^ 1);
            }
            if let (false, Some(resume)) = (last, resume) {
                let pos = [ca.pos(), cb.pos(), cm.pos()];
                *resume = Some(MathResume { pos, acc: ps.filter_state(), next: first + count });
                return Ok(());
            }
        }
        Some((_, ratio)) => {
            // own frame (stack_frames <= 1024 B): the INTERP buffers are not live in the chunked PASS/ZIP path
            debug_assert!(first == 0 && last, "INTERP read in pieces {piece:?}");
            display_math_interp(bus, (&mut ca, &mut cb, &mut cm), math, win, acq, count, lead, ratio, vectors, align)?;
        }
    }
    ca.finish();
    cb.finish();
    cm.finish();
    Ok(())
}

/// Pops per lane of one `display_math` burst (two chunk slots of both lanes = 224 B of frame). 28, not 32: the S7-LPFSTEP
/// resume state put display_math_piece's frame at 1052 B > the 1024 B stack_frames limit (FS2/S7 merge 12-20).
const MATH_CHUNK: usize = 28;
const _: () = assert!(MATH_CHUNK <= scope_core::chan_math::STAGE_POPS && MATH_CHUNK % 2 == 0);

/// Uploads one trace frame into the compositor's span port (docs/46 rows 0x68-0x6A): STATUS read once; while a swap
/// is pending (status [6]: the back buffer is the one about to be shown) nothing is written and false is returned
/// (`FrameUpload::pass` retries on its next pass). Else `push_frame`; true. `shown[lane]` false writes the lane
/// EMPTY (XY mode), lane 2 is always EMPTY. 1 read + 902 writes.
/// `mirror` = the last frame written to the span port: the Span of every written word (`s` or EMPTY) is stored; a
/// pending swap (false) leaves it untouched. (`FrameUpload` needs no mirror: its two buffers swap roles.)
#[cfg(test)]
pub fn upload<B: Bus>(bus: &mut B, spans: &Frame, shown: [bool; 2], mirror: &mut Frame) -> bool {
    if swap_pending(bus) {
        return false;
    }
    for ((lane, on), out) in spans.iter().zip(shown).zip(mirror.iter_mut()) {
        for (s, m) in lane.iter().zip(out.iter_mut()) {
            *m = if on { *s } else { EMPTY };
        }
    }
    push_frame(bus, mirror, &[EMPTY; SPAN_COLS]);
    true
}

#[cfg(test)]
#[path = "ets_tests.rs"]
mod ets_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acq::AcqMode;
    use crate::window::Mode;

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
        assert!(a.bufs == b.bufs && a.cur == b.cur && a.claimed == b.claimed && a.shown == b.shown && a.shown_ok == b.shown_ok);
        assert!(a.owed == b.owed && a.owed_draw == b.owed_draw && a.had_setup == b.had_setup && a.clear_owed == b.clear_owed);
        assert_eq!(a.dropped, b.dropped);
        assert!(a.lane2 == b.lane2 && a.lane2_claimed == b.lane2_claimed && a.lane2_shown_ok == b.lane2_shown_ok);
    }

    /// `upload` against the port model (span_port.rs, from compose.py:211-246).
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
                    Span { top: (a.max(b) as i32 - 100) as i8, bottom: (a.min(b) as i32 - 100) as i8 }
                })
            })
        }

        fn words(lane: &[Span; SPAN_COLS]) -> Vec<u16> {
            lane.iter().map(|s| s.port_word()).collect()
        }

        /// The port model behind the recording register file: its log holds every access ('w' | 'r', row, value).
        type Port = RegFile<SpanPort>;

        fn clean(p: &SpanPort) {
            assert_eq!((p.pending_writes, p.overruns), (0, 0), "write while pending / pointer beyond column 299");
        }

        /// A mirror before any upload (= the port's power-up content).
        const NO_FRAME: [[Span; SPAN_COLS]; 2] = [[EMPTY; SPAN_COLS]; 2];

        /// `upload` with a mirror of its own (the tests that judge the port words only).
        fn up<B: Bus>(bus: &mut B, spans: &[[Span; SPAN_COLS]; 2], shown: [bool; 2]) -> bool {
            let mut m = NO_FRAME;
            upload(bus, spans, shown, &mut m)
        }

        #[test]
        fn word_layout() {
            assert_eq!(EMPTY_WORD, 0x807F);
            assert_eq!(Span { top: 0, bottom: -1 }.port_word(), 0x00FF);
            assert_eq!(Span { top: 99, bottom: -100 }.port_word(), 0x639C);
        }

        /// (a) random spans, upload + frame: the shown buffers = both lanes, columns 0..299.
        #[test]
        fn upload_then_frame_shows_both_lanes() {
            for seed in 1..5 {
                let s = random_spans(seed);
                let mut p = SpanPort::bus();
                assert!(up(&mut p, &s, [true, true]));
                assert!(p.pending());
                p.frame();
                assert!(!p.pending());
                assert_eq!(p.front(0), &words(&s[0])[..], "lane 0 seed {seed}");
                assert_eq!(p.front(1), &words(&s[1])[..], "lane 1 seed {seed}");
                clean(&p);
            }
        }

        /// (b) two uploads with a frame between: the second is shown, no column of the first left in front; the back
        /// buffer holds the frame before last (why every upload writes all 300 columns of both lanes).
        #[test]
        fn second_upload_replaces_every_column() {
            let (a, b) = (random_spans(7), random_spans(8));
            let mut p = SpanPort::bus();
            assert!(up(&mut p, &a, [true, true]));
            p.frame();
            assert!(up(&mut p, &b, [true, true]));
            p.frame();
            for lane in 0..2 {
                assert_eq!(p.front(lane), &words(&b[lane])[..], "lane {lane}");
                assert_eq!(p.back(lane), &words(&a[lane])[..], "lane {lane}: back = the frame before last");
            }
            clean(&p);
        }

        /// (c) swap pending: no write, false, the shown frame unchanged (also after the frame takes the first swap).
        #[test]
        fn pending_swap_writes_nothing() {
            let (a, b) = (random_spans(3), random_spans(4));
            let mut p = SpanPort::bus();
            assert!(up(&mut p, &a, [true, true]));
            let n = p.log().len();
            assert!(!up(&mut p, &b, [true, true]), "pending: dropped");
            assert_eq!(&p.log()[n..], &[('r', regs::addr::STATUS, regs::status::SPAN_PENDING)], "1 read, 0 writes");
            p.frame();
            for lane in 0..2 {
                assert_eq!(p.front(lane), &words(&a[lane])[..], "lane {lane}");
            }
            clean(&p);
        }

        /// (d) shown [false, false] (XY): both lanes EMPTY.
        #[test]
        fn hidden_lanes_upload_empty() {
            let mut p = SpanPort::bus();
            assert!(up(&mut p, &random_spans(5), [true, true]));
            p.frame();
            assert!(up(&mut p, &random_spans(6), [false, false]));
            p.frame();
            assert!((0..2).all(|lane| p.front(lane).iter().all(|&w| w == 0x807F)));
            clean(&p);
        }

        /// (e) shown [true, false] with distinct lanes: CH1 data in lane 0, lane 1 EMPTY.
        #[test]
        fn one_lane_shown() {
            let s = random_spans(9);
            assert_ne!(s[0], s[1]);
            let mut p = SpanPort::bus();
            assert!(up(&mut p, &s, [true, false]));
            p.frame();
            assert_eq!(p.front(0), &words(&s[0])[..]);
            assert!(p.front(1).iter().all(|&w| w == EMPTY_WORD));
            clean(&p);
        }

        /// (f) the access list = the sequence: STATUS read, span_ptr 0, the 300 data words of lane 0, of lane 1 and of
        /// lane 2 (EMPTY: no owner), swap; nothing else.
        #[test]
        fn write_sequence() {
            let s = random_spans(11);
            let mut p = SpanPort::bus();
            assert!(up(&mut p, &s, [true, true]));
            let mut want = std::vec![('r', regs::addr::STATUS, 0), ('w', regs::addr::SPAN_PTR, 0)];
            want.extend(s.iter().flat_map(|lane| lane.iter().map(|x| ('w', regs::addr::SPAN_DATA, x.port_word()))));
            want.extend([('w', regs::addr::SPAN_DATA, EMPTY_WORD); SPAN_COLS]);
            want.push(('w', regs::addr::CMD_SPAN_SWAP, 0));
            assert_eq!(want.len(), 1 + 902);
            assert_eq!(p.log(), want);
            assert_eq!(p.log().iter().filter(|a| a.0 == 'r').count(), 1, "exactly one read");
            assert!(p.log().iter().filter(|a| a.1 == regs::addr::SPAN_PTR).all(|a| a.2 & 0x1FF <= 299));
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
            want.extend(b.iter().flat_map(|lane| lane.iter().map(|x| ('w', regs::addr::SPAN_DATA, x.port_word()))));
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
            assert_eq!(f.pass(&mut p, true), PassResult { ran: true, uploaded: true }, "first pass after the clear");
            f.cur_mut()[0][0] = Span { top: 5, bottom: 4 }; // the run's first write: the buffer not owed any more
            assert!(f.shown_valid());
            assert_eq!(f.shown(), &b);
            p.frame();
            for lane in 0..2 {
                assert_eq!(p.front(lane), &words(&b[lane])[..], "lane {lane}: the owed frame, unchanged");
            }
            assert_eq!(f.take_dropped(), 0);
            clean(&p);
        }

        /// Two frames finished within one pending swap: only the newer is uploaded, drop count 1.
        #[test]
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
                    assert_ne!(p.front(lane), &words(&b[lane])[..], "pass {pass} lane {lane}: owed frame shown");
                }
            }
            assert_eq!(f.take_dropped(), 1, "the owed frame is dropped once");
            assert!((0..2).all(|lane| p.front(lane).iter().all(|&w| w == EMPTY_WORD)), "cleared");
            assert_eq!(f.pass(&mut p, false), PassResult { ran: false, uploaded: false }, "one clear");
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

    /// Roll review + deep-depth a roll display lane draws exactly the written part of the record (TAKE_LEN),
    /// right-aligned; no column ever holds a stale point (sentinel code 100 -> y 99; written points = code 0).
    #[test]
    fn roll_lane_draws_the_written_part_only() {
        use crate::acq::{Acq, Depth, ROLL_FROM_TB};
        use crate::window::Window;
        const COLS: usize = crate::window::COLS as usize;
        use fpga_model::{Answers, Lanes, RegFile};
        // TAKE_LEN / TAKE_SHORT (0) and FIFO_A pop k = codes[k]
        let roll_bus = |take_len: u16, take_short: u16, codes: std::vec::Vec<i8>| {
            use crate::regs::addr::{TAKE_LEN, TAKE_SHORT};
            RegFile::with((Answers::new(&[(TAKE_LEN, take_len), (TAKE_SHORT, take_short)]),
                           Lanes::new(move |_, k| codes[k] as u8 as u16)))
        };
        let y = ChanY { off: 0, scale: 1024, pos: 0 };
        // K64 (deep-depth): one channel, packed SINGLE = 2 samples per take_len element
        // PEAK (dom 2, one (min, max) pair per element) at K4 and K32, both channels
        for (depth, ch_on, peak) in [(Depth::K4, [true, true], false), (Depth::K32, [true, true], false),
                                     (Depth::K64, [true, false], false), (Depth::K4, [true, true], true),
                                     (Depth::K32, [true, true], true)] {
            let acq = Acq { tb: ROLL_FROM_TB, depth, ch_on, mode: if peak { AcqMode::Peak } else { AcqMode::Sample }, split: 0, seg_choice: 0, lp: 0 };
            assert_eq!(acq.peak_active(), peak, "{acq:?}");
            let dom = acq.sample_dom();
            assert_eq!(dom == 2, peak || acq.regs().interleave, "{acq:?}");
            let win = Window::roll(&acq);
            let Mode::Zip(z) = win.mode else { panic!("roll window not zip {win:?}") };
            assert_eq!(win.span(), COLS as u32 * z as u32, "{win:?}");
            let d = depth.samples() / dom;
            // take_len (elements) 0 / one column / half / full window / the whole record / 0xFFFF (saturation)
            for (take_len, cols) in [(0u32, 0usize), (z as u32 / dom, 1), (win.span() / 2 / dom, COLS / 2), (win.span() / dom, COLS),
                                     (d, COLS), (0xFFFF, COLS)] {
                let miss = win.roll_miss(&acq, take_len as u16);
                let codes = (0..win.win_len as u32).map(|n| if n < miss { 100 } else { 0 }).collect();
                let mut bus = roll_bus(take_len as u16, 0, codes);
                let mut out = [EMPTY; SPAN_COLS];
                display_lane(&mut bus, crate::regs::FIFO_A, &mut out, y, false, &win, &acq, crate::take::Partial::Roll { take_len: take_len as u16 }, win.win_len);
                let drawn: std::vec::Vec<usize> = (0..SPAN_COLS).filter(|&c| !out[c].is_empty()).collect();
                assert_eq!(drawn.len(), cols, "{depth:?} take_len {take_len}");
                assert!(drawn.iter().all(|&c| c >= COLS - cols && out[c].top < 99), "{depth:?} take_len {take_len} stale column");
                assert_eq!(bus.1.pops, [win.win_len as usize, 0], "every point popped");
            }
            // not roll, a complete record (deep: TAKE_LEN = the whole record, TAKE_SHORT 0): every column drawn
            let mut bus = roll_bus(d.min(0xFFFF) as u16, 0, std::vec![0; win.win_len as usize]);
            let mut out = [EMPTY; SPAN_COLS];
            let part = crate::take::read_part(&mut bus, &acq, false);
            display_lane(&mut bus, crate::regs::FIFO_A, &mut out, y, false, &win, &acq, part, win.win_len);
            assert_eq!(out.iter().filter(|s| !s.is_empty()).count(), COLS);
        }
    }

    /// A held non-roll deep record cut by a stop request (K32 DUAL, K32 PEAK, K64 SINGLE; Join and
    /// Vectors): the display lane reads TAKE_LEN / TAKE_SHORT and draws only the written middle of the window; no column
    /// holds a stale point (stale points = code 100 -> y 99); a complete record (short 0, full length) draws every column.
    #[test]
    fn cut_deep_lane_draws_the_written_part_only() {
        use crate::acq::{Acq, Depth};
        use crate::window::Window;
        const COLS: usize = crate::window::COLS as usize;
        // TAKE_LEN / TAKE_SHORT and FIFO_A pop k = codes[k]
        let cut_bus = |take_len: u16, take_short: u16, codes: std::vec::Vec<i8>| {
            use crate::regs::addr::{TAKE_LEN, TAKE_SHORT};
            fpga_model::RegFile::with((fpga_model::Answers::new(&[(TAKE_LEN, take_len), (TAKE_SHORT, take_short)]),
                                       fpga_model::Lanes::new(move |_, k| codes[k] as u8 as u16)))
        };
        let y = ChanY { off: 0, scale: 1024, pos: 0 };
        for acq in [Acq { tb: 10, depth: Depth::K32, ch_on: [true, true], mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 },
                    Acq { tb: 16, depth: Depth::K32, ch_on: [true, true], mode: AcqMode::Peak, split: 0, seg_choice: 0, lp: 0 },
                    Acq { tb: 10, depth: Depth::K64, ch_on: [true, false], mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 }] {
            let win = Window::of(&acq);
            let dom = acq.sample_dom() as i32;
            let span = win.span() as i32;
            let full = (acq.depth.samples() as i32 / dom) as u16;
            // written part = the middle half of the window, then a complete record
            let short = ((acq.depth.samples() as i32 - win.first() - 3 * span / 4) / dom) as u16;
            for (len, short, all) in [((span / 2 / dom) as u16, short, false), (full, 0, true)] {
                let (head, tail) = win.cut_mask(&acq, len, short);
                let n = win.win_len as u32;
                assert_eq!((head, tail) == (0, 0), all, "{acq:?} {win:?} ({head}, {tail})");
                for vectors in [false, true] {
                    let codes = (0..n).map(|j| if j < head || j >= n - tail { 100 } else { 0 }).collect();
                    let mut bus = cut_bus(len, short, codes);
                    let mut out = [EMPTY; SPAN_COLS];
                    let part = crate::take::read_part(&mut bus, &acq, false);
                    display_lane(&mut bus, crate::regs::FIFO_A, &mut out, y, vectors, &win, &acq, part, win.win_len);
                    let drawn = (0..SPAN_COLS).filter(|&c| !out[c].is_empty()).count();
                    assert!(out.iter().all(|s| s.is_empty() || s.top < 99), "{acq:?} vectors {vectors}: stale column");
                    let want = COLS - ((head + tail) as usize * COLS).div_ceil(n as usize);
                    assert!(drawn + 2 >= want && drawn <= want + 1, "{acq:?} vectors {vectors}: {drawn} columns, ~{want}");
                    assert_eq!(bus.1.pops, [win.win_len as usize, 0], "every point popped");
                }
            }
        }
    }

    /// A cut ZIP record draws no column that holds a point of a bin the record never wrote.
    /// Over `window::zip_cut_cases` (every ZIP timebase of K32 DUAL / PEAK and K64 SINGLE, win_len 600 and others, odd /
    /// half / saturated take_short, Join and Vectors): the stale points are coded from their bin [first + p x zip, first
    /// + (p + 1) x zip) against the written samples (not from `cut_mask`) and no drawn column reaches them.
    #[test]
    fn cut_zip_lane_draws_no_stale_pair() {
        use crate::window::zip_cut_cases;
        // TAKE_LEN / TAKE_SHORT and FIFO_A pop k = codes[k]
        let cut_bus = |take_len: u16, take_short: u16, codes: std::vec::Vec<i8>| {
            use crate::regs::addr::{TAKE_LEN, TAKE_SHORT};
            fpga_model::RegFile::with((fpga_model::Answers::new(&[(TAKE_LEN, take_len), (TAKE_SHORT, take_short)]),
                                       fpga_model::Lanes::new(move |_, k| codes[k] as u8 as u16)))
        };
        let y = ChanY { off: 0, scale: 1024, pos: 0 };
        let (mut cases, mut not_600) = (0, 0);
        for c in zip_cut_cases::all() {
            let n = c.win.win_len as usize;
            let codes: std::vec::Vec<i8> = (0..n).map(|j| if c.point_written(j) { 0 } else { 100 }).collect();
            for vectors in [false, true] {
                let mut bus = cut_bus(c.take_len, c.take_short, codes.clone());
                let mut out = [EMPTY; SPAN_COLS];
                let part = crate::take::read_part(&mut bus, &c.acq, false);
                display_lane(&mut bus, crate::regs::FIFO_A, &mut out, y, vectors, &c.win, &c.acq, part, c.win.win_len);
                let stale = out.iter().position(|s| !s.is_empty() && s.top >= 99);
                assert!(stale.is_none(), "{:?} {:?} len {} short {} vectors {vectors}: column {:?} holds a stale point",
                        c.acq, c.win, c.take_len, c.take_short, stale);
            }
            cases += 1;
            not_600 += (n != 600) as u32;
        }
        assert!(cases > 1000 && not_600 > 0, "{cases} {not_600}");
    }

    /// Unit display_lane through the shared window point emitter (window::window_points) draws the
    /// same spans as before it: one INTERP, one ZIP and one PASS window over a fixed pseudo-random record, hashed (FNV-1a
    /// over every span); the hashes were taken from the pre-change display_lane (inline PASS / ZIP / INTERP loop).
    #[test]
    fn display_lane_unchanged_by_the_shared_emitter() {
        use crate::acq::{Acq, Depth};
        use crate::window::Window;
        // FIFO_A pop k (pops = k + 1); an INTERP source take's first `lead` pops (trig_align::SPARE samples read before
        // the pre-change source) = 0, then the pre-change stream: the nominal skip draws the pre-change trace
        let fifo = |lead: u32| {
            let mut seed = 7u32;
            fpga_model::RegFile::with(fpga_model::Lanes::new(move |_, k| {
                if (k as u32) < lead {
                    return 0;
                }
                let pops = (k as u32 - lead) as i32 + 1;
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                // a slow ramp plus noise: every span style gets tall and flat columns
                (((pops * 7 % 160) - 80 + ((seed >> 16) as i32 % 9)) as i8) as u8 as u16
            }))
        };
        let y = ChanY { off: 0, scale: 1024, pos: 0 };
        let mut hashes = std::vec::Vec::new();
        let of = |tb: u8| Window::of(&Acq { tb, depth: Depth::K4, ch_on: [true, true], mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 });
        let pass_tb = (0..crate::acq::TIMEBASES as u8).find(|&tb| of(tb).mode == Mode::Pass).expect("a PASS timebase");
        for (tb, mode) in [(0u8, "interp"), (15, "zip"), (pass_tb, "pass")] {
            let acq = Acq { tb, depth: Depth::K4, ch_on: [true, true], mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 };
            let win = Window::of(&acq);
            match (mode, win.mode) {
                ("interp", Mode::Interp(_)) | ("zip", Mode::Zip(_)) | ("pass", Mode::Pass) => {}
                _ => panic!("tb {tb}: {win:?} not {mode}"),
            }
            let count = win.interp_source().map_or(win.win_len, |(s, _)| s.win_len);
            let lead = if win.interp_source().is_some() { trig_align::SPARE as u32 } else { 0 };
            for vectors in [true, false] {
                let mut bus = fifo(lead);
                let mut out = [EMPTY; SPAN_COLS];
                let part = crate::take::read_part(&mut bus, &acq, false);
                display_lane(&mut bus, crate::regs::FIFO_A, &mut out, y, vectors, &win, &acq, part, count);
                assert_eq!(bus.pops, [count as usize, 0], "{mode}: every pop read");
                if let Some((_, ratio)) = win.interp_source() {
                    // the INTERP read starts `nominal_skip` outputs in (the SPARE samples + the lead to column 150): the
                    // spans equal the pre-change recipe (Shift into ColumnSpans) of that skip; the pre-change hash is the
                    // recipe of SPARE x ratio outputs (no lead)
                    let recipe = |skip: u16| {
                        let mut bus = fifo(lead);
                        let (mut o, mut sh) = ([EMPTY; SPAN_COLS], crate::interp::Shift::<1>::with_skip(ratio, win.win_len, skip));
                        let mut cs = ColumnSpans::new(&mut o, y, Style::of(vectors, win.mode), 0, SPAN_COLS as u16 - 1, win.win_len as u32, 0);
                        for _ in 0..count {
                            sh.push([code(bus.pop(crate::regs::FIFO_A))], |[v]| cs.push(v));
                        }
                        cs.finish();
                        o
                    };
                    assert_eq!(out[..], recipe(trig_align::nominal_skip(&win, ratio))[..], "interp vectors {vectors}");
                    out = recipe(trig_align::SPARE * ratio);
                }
                let mut h = 0xcbf2_9ce4_8422_2325u64;
                for s in out.iter() {
                    for b in [s.top as u8, s.bottom as u8] {
                        h = (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
                    }
                }
                hashes.push(h);
            }
        }
        // pre-change display_lane (b1ef943e4), per window: vectors, dots (ZIP draws both alike)
        let pre_change = [0x6339_6492_78f0_d0ef, 0x6a09_7dbe_3e32_cf07, 0x9b72_9228_e6ba_1b9a, 0x9b72_9228_e6ba_1b9a,
                          0xbf9a_6bdb_ecbd_747e, 0x0831_d588_84be_31c4];
        assert_eq!(hashes, pre_change);
    }
}

/// Span lane 2 against the port model (span_port.rs, from regmap_v3 row
/// 0x68 / compose.py lane wrap) and the Math read's lane split.
#[cfg(test)]
mod lane2_tests {
    use super::*;
    use crate::acq::AcqMode;
    use crate::span_port::SpanPort;
    use std::vec::Vec;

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
    fn run(f: &mut FrameUpload, p: &mut fpga_model::RegFile<SpanPort>, l: [u32; 3], with_lane2: bool) {
        f.start();
        let (cur, l2) = if with_lane2 { let (c, l2) = f.cur_with_lane2().expect("nothing owed"); (c, Some(l2)) } else { (f.cur_mut(), None) };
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

    /// Sub-sample trigger alignment (trig_align, S7 M4) on the display reads: a 20 MHz edge whose level crossing lies
    /// 0.37 sample before the trigger sample. The trigger lane's read (FIFO A, edge set) stores the skip of its
    /// crossing (nominal - round(0.37 ratio) + 1, vectors); the other lane's read (FIFO B, same signal, no edge) draws with that
    /// skip = the same spans; display_math_at with either lane as trigger lane draws CH1 / CH2 alike and stores the same
    /// skip; no crossing (flat record) = the nominal read (`display_lane`).
    #[test]
    fn aligned_reads_share_the_trigger_lanes_skip() {
        use crate::acq::{Acq, Depth};
        use crate::window::Window;
        use scope_core::chan_math::{Lane, Math, Op};
        let acq = Acq { tb: 0, depth: Depth::K4, ch_on: [true, true], mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 };
        let win = Window::of(&acq);
        let (src, ratio) = win.interp_source().expect("tb 0 is INTERP");
        assert!(ratio >= trig_align::MIN_RATIO, "{win:?}");
        let ti = trig_align::trig_index(&win, &acq) as f64;
        let count = src.win_len;
        // source pop k = record sample src.win_start + k; rising zero crossing at ti - 0.37 (both lanes alike)
        let edge_fifo = |flat: bool| fpga_model::RegFile::with(fpga_model::Lanes::new(move |_, k| {
            let ph = 2.0 * core::f64::consts::PI * (k as f64 - (ti - 0.37)) / 12.5;
            let v = if flat { 20 } else { (60.0 * ph.sin()).round() as i32 };
            (v as i8) as u8 as u16
        }));
        let y = ChanY { off: 0, scale: 1024, pos: 0 };
        let edge = trig_align::Edge { level: 0, falling: false };
        // + 1: drawn with vectors (column o = outputs o - 1 and o), the drawn edge is one column right of the outputs
        let want = trig_align::nominal_skip(&win, ratio) - ((0.37 * ratio as f64).round() as u16) + 1;
        let part = crate::take::Partial::Whole;
        let mut bus = edge_fifo(false);
        let (mut a, mut b) = ([EMPTY; SPAN_COLS], [EMPTY; SPAN_COLS]);
        let mut al = Align { edge: Some(edge), lane: 0, skip: None };
        display_lane_at(&mut bus, crate::regs::FIFO_A, &mut a, y, true, &win, &acq, part, count, &mut al);
        // the skip puts the drawn edge (trig_align::crossing_out: the line fit of the drawn outputs) on column 150; above
        // ratio 16 the drawn staircase lags the samples' crossing by up to one output
        assert!(al.skip.is_some_and(|s| s.abs_diff(want) <= 1), "ratio {ratio}: skip {:?}, want {want} +-1", al.skip);
        let skip0 = al.skip;
        let mut other = Align { edge: None, ..al };
        display_lane_at(&mut bus, crate::regs::FIFO_B, &mut b, y, true, &win, &acq, part, count, &mut other);
        assert_eq!(a, b, "the other lane drawn with the trigger lane's skip");
        assert_eq!(bus.pops, [count as usize; 2]);
        // unaligned: a different trace
        let mut n = [EMPTY; SPAN_COLS];
        display_lane(&mut edge_fifo(false), crate::regs::FIFO_A, &mut n, y, true, &win, &acq, part, count);
        assert_ne!(n, a);
        // the paired (Math) read, trigger lane CH1 or CH2
        let math = Math::new(Op::Add, Lane { pos: 0, vdiv_uv: 1_000_000 }, Lane { pos: 0, vdiv_uv: 1_000_000 });
        for lane in [0u8, 1] {
            let (mut out, mut l2) = ([[EMPTY; SPAN_COLS]; 2], [EMPTY; SPAN_COLS]);
            let mut al = Align { edge: Some(edge), lane, skip: None };
            let mut bus = edge_fifo(false);
            display_math_at(&mut bus, &mut out, (y, &mut l2), y, math, true, &win, &acq, part, count, &mut al).unwrap();
            assert_eq!((al.skip, out[0], out[1]), (skip0, a, a), "trigger lane {lane}");
            assert_eq!(bus.pops, [count as usize; 2]);
        }
        // no crossing near the trigger sample: the nominal read
        let (mut f, mut g) = ([EMPTY; SPAN_COLS], [EMPTY; SPAN_COLS]);
        let mut al = Align { edge: Some(edge), lane: 0, skip: None };
        display_lane_at(&mut edge_fifo(true), crate::regs::FIFO_A, &mut f, y, true, &win, &acq, part, count, &mut al);
        display_lane(&mut edge_fifo(true), crate::regs::FIFO_A, &mut g, y, true, &win, &acq, part, count);
        assert_eq!((al.skip, f), (Some(trig_align::nominal_skip(&win, ratio)), g));
    }


    /// Sub-sample trigger alignment end to end (S7 D1): every INTERP setting of the setting matrix (timebase x depth x
    /// channels) draws a 2.5-sample rising edge (amplitude +-90 codes, level 0) through `display_lane_at` at 24
    /// sub-sample phases of the crossing (the trigger sample = the first sample at or above the level, as the FPGA
    /// fires); the drawn edge (`drawn_edge_column`: the unit check's line fit; the crossing between two drawn columns
    /// measured the staircase step of ratio > 16, not the edge, so this test passed while the unit's edge wandered by
    /// 2.55 columns, V4856) averages within 1.0 column of the trigger column 150 and wanders by at most 1.0 column over
    /// the phases (+0.1 for the band difference, see the bound).
    #[test]
    fn drawn_crossing_sits_at_the_trigger_column_for_every_interp_setting() {
        use crate::acq::{Acq, Depth, TIMEBASES};
        use crate::window::Window;
        const PHASES: usize = 24;
        let y = ChanY { off: 0, scale: 1024, pos: 0 };
        let edge = trig_align::Edge { level: 0, falling: false };
        let part = crate::take::Partial::Whole;
        let (mut settings, mut bad) = (0, std::vec::Vec::new());
        for tb in 0..TIMEBASES as u8 {
            for depth in Depth::ALL {
                for (ch_on, vectors) in [[true, true], [true, false], [false, true]].into_iter().flat_map(|c| [(c, false), (c, true)]) {
                    let acq = Acq { tb, depth, ch_on, mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 };
                    let win = Window::of(&acq);
                    let Some((src, ratio)) = win.interp_source() else { continue };
                    settings += 1;
                    let ti = trig_align::trig_index(&win, &acq) as f64;
                    let mut cols = std::vec::Vec::new();
                    for j in 0..PHASES {
                        let tc = ti - j as f64 / PHASES as f64;
                        let mut bus = fpga_model::RegFile::with(fpga_model::Lanes::new(move |_, k| {
                            let v = (90.0 * (k as f64 - tc) / 1.25).round().clamp(-90.0, 90.0);
                            (v as i8) as u8 as u16
                        }));
                        let mut out = [EMPTY; SPAN_COLS];
                        let mut al = Align { edge: Some(edge), lane: 0, skip: None };
                        display_lane_at(&mut bus, crate::regs::FIFO_A, &mut out, y, vectors, &win, &acq, part, src.win_len, &mut al);
                        cols.push(drawn_edge_column(&out, 0.0).unwrap_or(f64::NAN));
                    }
                    let mean = cols.iter().sum::<f64>() / PHASES as f64;
                    std::eprintln!("STAT vectors {vectors} ratio {ratio} mean {mean:.2} min {:.2} max {:.2}", cols.iter().cloned().fold(f64::MAX, f64::min), cols.iter().cloned().fold(f64::MIN, f64::max));
                    let spread = cols.iter().cloned().fold(f64::MIN, f64::max) - cols.iter().cloned().fold(f64::MAX, f64::min);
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
        assert!(bad.is_empty(), "{} of {settings} INTERP settings off the trigger column:\n{}", bad.len(), bad.join("\n"));
    }

    /// The unit's recorded 5 ns/div edge (record work/mem_dump/s7_unit_d10_1220_145231/s7_m4align_slines.txt, capture 1,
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

    /// The edge position as the unit check (work/main/s7_unit.py `crossing`) and the eye take it: least-squares line
    /// through the column mid points within +-25 % of the drawn extent around `level`, its crossing of `level` (a
    /// staircase of the 16-phase interpolation, ratio > 16, is measured by its middle, not by its steps). None = < 2 points.
    fn drawn_edge_column(out: &[Span; SPAN_COLS], level: f64) -> Option<f64> {
        let cols: std::vec::Vec<(f64, f64)> =
            out.iter().enumerate().filter(|(_, s)| !s.is_empty()).map(|(c, s)| (c as f64, (s.top as f64 + s.bottom as f64) / 2.0)).collect();
        let hi = out.iter().filter(|s| !s.is_empty()).map(|s| s.top.max(s.bottom)).max()? as f64;
        let lo = out.iter().filter(|s| !s.is_empty()).map(|s| s.top.min(s.bottom)).min()? as f64;
        let band = 0.25 * (hi - lo);
        let pts: std::vec::Vec<(f64, f64)> = cols.into_iter().filter(|&(_, y)| (y - level).abs() <= band).collect();
        if pts.len() < 2 {
            return None;
        }
        let n = pts.len() as f64;
        let (mx, my) = (pts.iter().map(|p| p.0).sum::<f64>() / n, pts.iter().map(|p| p.1).sum::<f64>() / n);
        let sxx: f64 = pts.iter().map(|p| (p.0 - mx).powi(2)).sum();
        let slope = pts.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum::<f64>() / sxx;
        Some(mx + (level - my) / slope)
    }

    /// The unit's D11 5 ns/div edge (record work/mem_dump/s7_unit_d11_1220_171029/s7_m4align_slines.txt, capture 1,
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

    /// The recorded edge `edge` (drawn points, 40 columns per sample; its interpolation staircase smoothed to the line
    /// through the steps' centre columns) sampled at 24 sub-sample phases of its level-0 crossing (the trigger sample =
    /// the first sample at or above the level) and drawn through `display_lane_at` in every INTERP setting with the
    /// trace style `vectors`: -> (settings, the settings whose drawn edge (`drawn_edge_column`) is not within 1.0 column
    /// of the trigger column 150 on average or wanders by more than 1.1 column over the phases).
    fn recorded_edge_off_settings(edge: &[i8], vectors: bool) -> (usize, std::vec::Vec<std::string::String>) {
        use crate::acq::{Acq, Depth, TIMEBASES};
        use crate::window::Window;
        const PHASES: usize = 24;
        // (centre column, value) of each run of equal drawn points: the line through them = the edge without the steps
        let mut steps: std::vec::Vec<(f64, f64)> = std::vec::Vec::new();
        let mut a = 0;
        for c in 1..=edge.len() {
            if c == edge.len() || edge[c] != edge[a] {
                steps.push(((a + c - 1) as f64 / 2.0, edge[a] as f64));
                a = c;
            }
        }
        let f = move |col: f64| -> f64 {
            match steps.iter().position(|s| s.0 >= col) {
                Some(0) => steps[0].1,
                None => steps[steps.len() - 1].1,
                Some(i) => { let (p, q) = (steps[i - 1], steps[i]); p.1 + (q.1 - p.1) * (col - p.0) / (q.0 - p.0) }
            }
        };
        let c0 = (1..2400).map(|i| 100.0 + i as f64 / 24.0).find(|&c| f(c) >= 0.0).expect("recorded edge crosses 0");
        let y = ChanY { off: 0, scale: 1024, pos: 0 };
        let edge = trig_align::Edge { level: 0, falling: false };
        let part = crate::take::Partial::Whole;
        let (mut settings, mut bad) = (0, std::vec::Vec::new());
        for tb in 0..TIMEBASES as u8 {
            for depth in Depth::ALL {
                for ch_on in [[true, true], [true, false], [false, true]] {
                    let acq = Acq { tb, depth, ch_on, mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 };
                    let win = Window::of(&acq);
                    let Some((src, ratio)) = win.interp_source() else { continue };
                    settings += 1;
                    let ti = trig_align::trig_index(&win, &acq) as f64;
                    let mut cols = std::vec::Vec::new();
                    for j in 0..PHASES {
                        let tc = ti - j as f64 / PHASES as f64;
                        let f = f.clone();
                        let mut bus = fpga_model::RegFile::with(fpga_model::Lanes::new(move |_, k| {
                            let v = f(c0 + (k as f64 - tc) * 40.0).round();
                            (v as i8) as u8 as u16
                        }));
                        let mut out = [EMPTY; SPAN_COLS];
                        let mut al = Align { edge: Some(edge), lane: 0, skip: None };
                        display_lane_at(&mut bus, crate::regs::FIFO_A, &mut out, y, vectors, &win, &acq, part, src.win_len, &mut al);
                        cols.push(drawn_edge_column(&out, 0.0).unwrap_or(f64::NAN));
                    }
                    let mean = cols.iter().sum::<f64>() / PHASES as f64;
                    let spread = cols.iter().cloned().fold(f64::MIN, f64::max) - cols.iter().cloned().fold(f64::MAX, f64::min);
                    std::eprintln!("UNIT vectors {vectors} ratio {ratio} mean {mean:.2} spread {spread:.2}");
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

    /// S7-ALIGN (unit V4856: spread 2.55 columns at 5 ns/div, ratio 40): the unit's recorded edge (`UNIT_EDGE`) drawn in
    /// both trace styles: the drawn edge averages within 1.0 column of the trigger column 150 and wanders by at most
    /// 1.1 column over the phases (1.0 = the whole-column skip). Before the fix V4858 (first output at or beyond the
    /// level): ratio 40 spread 3.59, 54 of 77 settings off (join).
    #[test]
    fn recorded_unit_edge_sits_at_the_trigger_column_for_every_interp_setting() {
        for vectors in [false, true] {
            let (settings, bad) = recorded_edge_off_settings(&UNIT_EDGE, vectors);
            assert!(settings > 0);
            assert!(bad.is_empty(), "{} of {settings} INTERP settings off the trigger column:\n{}", bad.len(), bad.join("\n"));
        }
    }

    /// S7-ALIGN (unit V4865, D11: m4align crossings 150.31-151.47, mean 150.92 after fix V4858): the fw draws with
    /// vectors (`window::Render` default; column c = points c - 1 and c), crossing_out fitted the join columns (point o
    /// joined to o + 1), so the vectors-drawn edge sat one column right of the trigger column. The D11 recorded edge
    /// with vectors (and join) in every INTERP setting: mean within 1.0 column of 150, spread <= 1.1.
    #[test]
    fn d11_recorded_edge_drawn_with_vectors_sits_at_the_trigger_column() {
        for vectors in [true, false] {
            let (settings, bad) = recorded_edge_off_settings(&D11_EDGE, vectors);
            assert!(settings > 0);
            assert!(bad.is_empty(), "{} of {settings} INTERP settings off the trigger column:\n{}", bad.len(), bad.join("\n"));
        }
    }

    /// S7-ALIGN G3 (measurement, run by hand): the spread of the unit check's crossing over 19 captures of the D11 edge
    /// (tb 0, ratio 40, vectors) at random sub-sample phases with Gaussian sample noise `sigma` codes, 4000 sets:
    /// prints the spread's percentiles and the share of sets within 1.0 / 1.16 / 1.25. Measured (release, 2026-12-20):
    /// sigma 0: median 0.92, p99 1.03, P(<= 1.0) 0.846; 0.5: 0.95, 1.14, 0.748; 1.0: 0.96, 1.19, 0.662 (P(<= 1.25) 0.998);
    /// 1.5: 0.98, 1.29, 0.553. A whole-output skip leaves a residual uniform over 1.0 column, so any per-capture
    /// difference between crossing_out's estimate and the check's fit (bands, sample noise) pushes the spread past 1.0.
    /// `cargo test --release --target x86_64-unknown-linux-gnu -p fpgamap --lib -- --ignored g3_noise --nocapture`
    #[test]
    #[ignore]
    fn g3_noise_spread_of_19_captures() {
        use crate::acq::{Acq, Depth};
        use crate::window::Window;
        let mut steps: std::vec::Vec<(f64, f64)> = std::vec::Vec::new();
        let mut a = 0;
        for c in 1..=D11_EDGE.len() {
            if c == D11_EDGE.len() || D11_EDGE[c] != D11_EDGE[a] {
                steps.push(((a + c - 1) as f64 / 2.0, D11_EDGE[a] as f64));
                a = c;
            }
        }
        let f = move |col: f64| -> f64 {
            match steps.iter().position(|s| s.0 >= col) {
                Some(0) => steps[0].1,
                None => steps[steps.len() - 1].1,
                Some(i) => { let (p, q) = (steps[i - 1], steps[i]); p.1 + (q.1 - p.1) * (col - p.0) / (q.0 - p.0) }
            }
        };
        let c0 = (1..2400).map(|i| 100.0 + i as f64 / 24.0).find(|&c| f(c) >= 0.0).unwrap();
        let acq = Acq { tb: 0, depth: Depth::K4, ch_on: [true, true], mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 };
        let win = Window::of(&acq);
        let (src, _ratio) = win.interp_source().unwrap();
        let ti = trig_align::trig_index(&win, &acq) as f64;
        let y = ChanY { off: 0, scale: 1024, pos: 0 };
        let edge = trig_align::Edge { level: 0, falling: false };
        let mut st = 0x9e3779b97f4a7c15u64;
        let mut uni = move || { st ^= st << 13; st ^= st >> 7; st ^= st << 17; (st >> 11) as f64 / (1u64 << 53) as f64 };
        for sigma in [0.0, 0.3, 0.5, 1.0, 1.5] {
            let mut spreads = std::vec::Vec::new();
            let mut means = std::vec::Vec::new();
            for _ in 0..4000 {
                let mut cols = std::vec::Vec::new();
                for _ in 0..19 {
                    let tc = ti - uni();
                    let noise: std::vec::Vec<f64> = (0..SRC_N).map(|_| sigma * (-2.0 * uni().max(1e-12).ln()).sqrt() * (2.0 * core::f64::consts::PI * uni()).cos()).collect();
                    let f = f.clone();
                    let mut bus = fpga_model::RegFile::with(fpga_model::Lanes::new(move |_, k| {
                        let v = (f(c0 + (k as f64 - tc) * 40.0) + noise[k as usize % SRC_N]).round();
                        (v as i8) as u8 as u16
                    }));
                    let mut out = [EMPTY; SPAN_COLS];
                    let mut al = Align { edge: Some(edge), lane: 0, skip: None };
                    display_lane_at(&mut bus, crate::regs::FIFO_A, &mut out, y, true, &win, &acq, crate::take::Partial::Whole, src.win_len, &mut al);
                    cols.push(drawn_edge_column(&out, 0.0).unwrap());
                }
                let (lo, hi) = cols.iter().fold((f64::MAX, f64::MIN), |(l, h), &c| (l.min(c), h.max(c)));
                spreads.push(hi - lo);
                means.push(cols.iter().sum::<f64>() / 19.0);
            }
            spreads.sort_by(|a, b| a.partial_cmp(b).unwrap());
            means.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let ok = spreads.iter().filter(|&&s| s <= 1.0).count() as f64 / spreads.len() as f64;
            let p = |b: f64| spreads.iter().filter(|&&s| s <= b).count() as f64 / spreads.len() as f64;
            std::println!("G3 sigma {sigma}: spread median {:.2} p90 {:.2} p99 {:.2} max {:.2}; P(spread <= 1.0) {:.3}, <= 1.16 {:.3}, <= 1.25 {:.3}; mean p5 {:.2} p95 {:.2}",
                spreads[2000], spreads[3600], spreads[3960], spreads[3999], ok, p(1.16), p(1.25), means[200], means[3800]);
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
    fn sum_trace(win: &crate::window::Window, vectors: bool, a: impl Fn(i32) -> i32, b: impl Fn(i32) -> i32) -> [Span; SPAN_COLS] {
        use crate::window::Mode;
        use scope_core::interp::{COEF, TAPS};
        let n = win.win_len as i32;
        let point = |i: i32| match win.mode {
            Mode::Pass => a(i) + b(i),
            Mode::Zip(_) => {
                let (j, k) = (i & !1, i | 1);
                if i == j { a(j).min(a(k)) + b(j).min(b(k)) } else { a(j).max(a(k)) + b(j).max(b(k)) }
            }
            Mode::Interp(ratio) => {
                let r = ratio as i32;
                let at = (trig_align::SPARE as i32 + win.half_span() as i32) * r + i - n / 2;
                let (first, taps) = (at / r, &COEF[(16 * (at % r) / r) as usize]);
                let lane = |x: &dyn Fn(i32) -> i32| {
                    let sum: i32 = (0..TAPS).map(|t| taps[t] as i32 * x(first + t as i32)).sum();
                    (sum as f64 / 16384.0 + 0.5).floor().clamp(-128.0, 127.0) as i32
                };
                lane(&a) + lane(&b)
            }
        };
        let row: Vec<i8> = (0..n).map(|i| point(i).clamp(-100, 99) as i8).collect();
        let zip = matches!(win.mode, Mode::Zip(_));
        core::array::from_fn(|col| {
            let mut own = (0..n).filter(|i| i * SPAN_COLS as i32 / n == col as i32);
            let Some(first) = own.next() else { return EMPTY };
            let last = own.last().unwrap_or(first);
            let (lo, hi) = match (zip, vectors) {
                (true, _) => (first, last),
                (false, true) => ((first - 1).max(0), last),
                (false, false) => (first, (last + 1).min(n - 1)),
            };
            let shown = &row[lo as usize..=hi as usize];
            Span { top: *shown.iter().max().unwrap(), bottom: *shown.iter().min().unwrap() }
        })
    }

    /// Math: lane 0 = CH1 and lane 1 = CH2 as their own display_lane reads draw them, lane 2 = the Math trace, every
    /// column as `sum_trace` computes it from the input samples, for PASS, ZIP and INTERP windows.
    #[test]
    fn display_math_lane2_keeps_ch2() {
        use crate::acq::{Acq, Depth};
        use crate::window::{Mode, Window};
        use scope_core::chan_math::{Lane, Math, Op};
        let (a, b) = (|k: i32| k * 7 % 160 - 80, |k: i32| 60 - k * 3 % 120);
        let fifo = || fpga_model::RegFile::with(fpga_model::Lanes::new(move |lane, k| {
            let v = if lane == 0 { a(k as i32) } else { b(k as i32) };
            (v as i8) as u8 as u16
        }));
        let (y1, y2) = (ChanY { off: 0, scale: 1024, pos: 0 }, ChanY { off: 3, scale: 900, pos: -20 });
        let math = Math::new(Op::Add, Lane { pos: 0, vdiv_uv: 1_000_000 }, Lane { pos: 0, vdiv_uv: 1_000_000 });
        let acq_of = |tb: u8| Acq { tb, depth: Depth::K4, ch_on: [true, true], mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 };
        let pass_tb = (0..crate::acq::TIMEBASES as u8).find(|&tb| Window::of(&acq_of(tb)).mode == crate::window::Mode::Pass).unwrap();
        let mut modes = [0; 3];
        for tb in [0u8, 3, 15, pass_tb] {
            let acq = acq_of(tb);
            let win = Window::of(&acq);
            modes[match win.mode { Mode::Pass => 0, Mode::Zip(_) => 1, Mode::Interp(_) => 2 }] += 1;
            let count = win.interp_source().map_or(win.win_len, |(s, _)| s.win_len);
            for vectors in [true, false] {
                let mut ch1 = [EMPTY; SPAN_COLS];
                let mut b1 = fifo();
                let part = crate::take::read_part(&mut b1, &acq, false);
                display_lane(&mut b1, regs::FIFO_A, &mut ch1, y1, vectors, &win, &acq, part, count);
                let (mut three, mut l2) = ([[EMPTY; SPAN_COLS]; 2], [EMPTY; SPAN_COLS]);
                let mut bus = fifo();
                let part = crate::take::read_part(&mut bus, &acq, false);
                display_math(&mut bus, &mut three, (y2, &mut l2), y1, math, vectors, &win, &acq, part, count).unwrap();
                assert_eq!(bus.pops, [count as usize, count as usize], "tb {tb}: one paired read");
                let mut ch2 = [EMPTY; SPAN_COLS];
                // CH2 alone: its pops on FIFO_A of a bus whose lane 0 is CH2's data
                let mut b2 = fpga_model::RegFile::with(fpga_model::Lanes::new(|_, k| ((60 - (k as i32 * 3 % 120)) as i8) as u8 as u16));
                let part = crate::take::read_part(&mut b2, &acq, false);
                display_lane(&mut b2, regs::FIFO_A, &mut ch2, y2, vectors, &win, &acq, part, count);
                assert_eq!(three[0], ch1, "tb {tb}: CH1 lane");
                assert_eq!(l2, sum_trace(&win, vectors, a, b), "tb {tb} vectors {vectors}: Math trace on lane 2");
                assert!(l2.iter().filter(|s| !s.is_empty()).count() >= 280, "tb {tb}: Math trace drawn");
                assert_eq!(three[1], ch2, "tb {tb}: CH2 stays on lane 1");
                assert!(ch2.iter().filter(|s| !s.is_empty()).count() >= 280, "tb {tb}: CH2 drawn");
            }
        }
        assert!(modes.iter().all(|&n| n > 0), "PASS, ZIP and INTERP windows: {modes:?}");
    }

    /// S7-LPFZIP D4 + D7: Math = LPF1 of a sine record (amplitude 60 codes, period 11 samples at Fs/22, 200 at
    /// Fs/399: about twice the cutoff; INTERP 100) in one ZIP, one PASS and one INTERP time base (4K, Sample). Right of column 30
    /// the Math lane's peak-to-peak / CH1's = the single-pole |H| at the sine's frequency within +-10 % (the filter
    /// runs per record sample, so its cutoff is the promised fraction of the sample rate in every window mode). The left
    /// 30 columns are within 2 codes of a reference IIR (f64) run from the record start and drawn the same way (the
    /// display window's samples; ZIP = a PASS window of its span), so the read's lead hides the filter's start.
    #[test]
    fn lpf_math_lane_ripple_is_the_single_pole_gain() {
        use crate::acq::{Acq, Depth, TIMEBASES};
        use crate::window::{take_window, Mode, Window};
        use scope_core::chan_math::{display_read, Lane, Math, Op, CUTOFF_SHIFTS};
        use std::vec::Vec;
        let acq_of = |tb: u8| Acq { tb, depth: Depth::K4, ch_on: [true, true], mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 };
        let mode = |tb: u8| Window::of(&acq_of(tb)).mode;
        let tbs = 0..TIMEBASES as u8;
        let interp_tb = tbs.clone().filter(|&tb| matches!(mode(tb), Mode::Interp(_)))
            .max_by_key(|&tb| Window::of(&acq_of(tb)).span()).unwrap();
        let pass_tb = tbs.clone().find(|&tb| mode(tb) == Mode::Pass).unwrap();
        let zip_tb = tbs.clone().find(|&tb| matches!(mode(tb), Mode::Zip(_))).unwrap();
        // record model: a PASS read pops record samples from its start, a ZIP read (max, min) per zip samples
        let fifo = |rec: Vec<i8>, read: Window| fpga_model::RegFile::with(fpga_model::Lanes::new(move |_, k| {
            let at = |s: i64| rec[s.rem_euclid(rec.len() as i64) as usize];
            let c = match read.mode {
                Mode::Zip(z) => {
                    let s0 = read.win_start as i64 + (k / 2 * z as usize) as i64;
                    let it = (0..z as i64).map(|j| at(s0 + j));
                    if k % 2 == 0 { it.max() } else { it.min() }.unwrap()
                }
                _ => at(read.win_start as i64 + k as i64),
            };
            c as u8 as u16
        }));
        let pp = |l: &[Span; SPAN_COLS]| {
            let d: Vec<&Span> = l[30..].iter().filter(|s| !s.is_empty()).collect();
            assert!(d.len() >= 250, "drawn columns {}", d.len());
            d.iter().map(|s| s.top as i32).max().unwrap() - d.iter().map(|s| s.bottom as i32).min().unwrap()
        };
        for tb in [zip_tb, pass_tb, interp_tb] {
            for cutoff in [0u8, 4] {
                let acq = acq_of(tb);
                let win = Window::of(&acq);
                let k = CUTOFF_SHIFTS[cutoff as usize] as i32;
                // the INTERP screen holds ~150 samples: one period of 100 (|H| 0.24) fits right of column 30
                let period = match (cutoff, win.mode) {
                    (0, _) => 11.0,
                    (_, Mode::Interp(_)) => 100.0,
                    _ => 200.0,
                };
                let w = 2.0 * core::f64::consts::PI / period;
                let x: Vec<i8> = (0..acq.depth.samples()).map(|s| (60.0 * (w * s as f64).sin()).round() as i8).collect();
                let math = Math::new(Op::Lpf1, Lane { pos: 0, vdiv_uv: 1_000_000 }, Lane { pos: 0, vdiv_uv: 1_000_000 })
                    .with_cutoff(cutoff);
                let (read, _) = display_read(&math, &win, &acq);
                let count = read.win_len;
                let mut bus = fifo(x.clone(), read);
                let mut out = [[EMPTY; SPAN_COLS]; 2];
                let y = ChanY::default();
                let mut l2 = [EMPTY; SPAN_COLS];
                display_math(&mut bus, &mut out, (y, &mut l2), y, math, true, &win, &acq, crate::take::Partial::Whole, count).unwrap();
                out[1] = l2; // the Math trace is the lane judged below
                assert_eq!(bus.pops, [count as usize; 2], "tb {tb}");
                let a = 1.0 / (1 << k) as f64;
                let h = a / (1.0 - 2.0 * (1.0 - a) * w.cos() + (1.0 - a) * (1.0 - a)).sqrt();
                let ratio = pp(&out[1]) as f64 / pp(&out[0]) as f64;
                assert!((ratio / h - 1.0).abs() <= 0.10, "tb {tb} {win:?} k {k}: ripple ratio {ratio:.3} vs |H| {h:.3}");
                // D7: the reference IIR from the record start, drawn from the display window's samples
                let mut yr = x[0] as f64;
                let r: Vec<i8> = x.iter().map(|&v| { yr += (v as f64 - yr) * a; yr.round() as i8 }).collect();
                let rw = match win.mode {
                    Mode::Zip(_) => Window { mode: Mode::Pass, win_start: win.win_start, win_len: win.span() as u16 },
                    _ => win,
                };
                let src = take_window(&rw);
                let mut rb = fifo(r, src);
                let mut want = [EMPTY; SPAN_COLS];
                let mut cs = ColumnSpans::new(&mut want, y, Style::of(true, win.mode), 0, 299, rw.win_len as u32, 0);
                crate::window::window_points(&mut rb, regs::FIFO_A, &rw, src.win_len, |c| cs.push(c));
                cs.finish();
                for c in 0..30 {
                    let (g, e) = (out[1][c], want[c]);
                    assert!((g.top as i32 - e.top as i32).abs() <= 2 && (g.bottom as i32 - e.bottom as i32).abs() <= 2,
                            "tb {tb} k {k} column {c}: {g:?} vs reference {e:?}");
                }
            }
        }
    }

    /// The PASS / ZIP lanes of `display_math` before the burst read (per-pop chunks of 64, PairStream),
    /// kept verbatim as the oracle of `display_math_bursts_match_per_pop_read`.
    #[allow(clippy::too_many_arguments)]
    fn display_math_per_pop<B: crate::Bus>(bus: &mut B, out: &mut [[Span; SPAN_COLS]; 2], lane2: (ChanY, &mut [Span; SPAN_COLS]),
                                           y: ChanY, math: scope_core::chan_math::Math, vectors: bool, win: &crate::window::Window,
                                           count: u16) {
        use scope_core::chan_math::{span_code, PairStream, STAGE_POPS};
        let fifo = crate::regs::FIFO;
        let n = win.win_len as u32;
        let x1 = crate::window::COLS as u16 - 1;
        let style = Style::of(vectors, win.mode);
        let [o0, o1] = out;
        let mut ca = ColumnSpans::new(o0, y, style, 0, x1, n, 0).tail(0);
        let (y2, o2) = lane2;
        let mut cb = ColumnSpans::new(o1, y2, style, 0, x1, n, 0).tail(0);
        let mut cm = ColumnSpans::new(o2, ChanY::default(), style, 0, x1, n, 0).tail(0);
        assert!(win.interp_source().is_none());
        let peak = matches!(win.mode, crate::window::Mode::Zip(_));
        let mut ps = PairStream::new(math, peak);
        let (mut pa, mut pb, mut m) = ([0u16; STAGE_POPS], [0u16; STAGE_POPS], [0i16; STAGE_POPS]);
        let mut at = 0u16;
        while at < count {
            let k = ((count - at) as usize).min(STAGE_POPS);
            for p in pa[..k].iter_mut() {
                *p = bus.pop(fifo[0]);
            }
            for p in pb[..k].iter_mut() {
                *p = bus.pop(fifo[1]);
            }
            ps.lane_a(&pa[..k]);
            let got = ps.lane_b(&pb[..k], &mut m[..k]);
            for i in 0..k {
                ca.push(pa[i] as u8 as i8);
                cb.push(pb[i] as u8 as i8);
                let c = if i < got { m[i] } else { math.code(pa[i] as u8 as i8, pb[i] as u8 as i8) };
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
        use crate::acq::{Acq, Depth};
        use crate::window::Window;
        use scope_core::chan_math::{Lane, Math, Op};
        let fifo = || fpga_model::RegFile::with(fpga_model::Lanes::new(|lane, k| {
            let v = if lane == 0 { (k as i32 * 37 % 256) - 128 } else { ((k * k) as i32 * 11 % 251) - 125 };
            (v as i8) as u8 as u16 | 0x3C00
        }));
        let (y1, y2) = (ChanY { off: 0, scale: 1024, pos: 0 }, ChanY { off: 3, scale: 900, pos: -20 });
        let maths = [
            Math::new(Op::Add, Lane { pos: 0, vdiv_uv: 1_000_000 }, Lane { pos: 0, vdiv_uv: 1_000_000 }),
            Math::new(Op::Sub, Lane { pos: 30, vdiv_uv: 20_000 }, Lane { pos: -40, vdiv_uv: 500_000 }),
            Math::new(Op::Mul, Lane { pos: -10, vdiv_uv: 2_000 }, Lane { pos: 25, vdiv_uv: 5_000_000 }),
        ];
        let (mut zip, mut pass) = (0, 0);
        for tb in 0..crate::acq::TIMEBASES as u8 {
            let acq = Acq { tb, depth: Depth::K4, ch_on: [true, true], mode: if tb % 3 == 0 { AcqMode::Peak } else { AcqMode::Sample }, split: 0, seg_choice: 0, lp: 0 };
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
            for count in [full, full - 1, 1, 2, 33, 34, 62, 64, 66, 96, 97].into_iter().filter(|c| odd_ok || c % 2 == 0) {
                for math in maths {
                    for vectors in [true, false] {
                        {
                            let (mut a, mut a2, mut b, mut b2) = ([[EMPTY; SPAN_COLS]; 2], [EMPTY; SPAN_COLS], [[EMPTY; SPAN_COLS]; 2], [EMPTY; SPAN_COLS]);
                            let mut bus = fifo();
                            let part = crate::take::read_part(&mut bus, &acq, false);
                            display_math(&mut bus, &mut a, (y2, &mut a2), y1, math, vectors, &win, &acq, part, count).unwrap();
                            let mut ref_bus = fifo();
                            display_math_per_pop(&mut ref_bus, &mut b, (y2, &mut b2), y1, math, vectors, &win, count);
                            let at = (tb, count, math.op(), vectors);
                            assert_eq!(bus.pops, [count as usize; 2], "{at:?}: pops");
                            assert!(a == b && a2 == b2, "{at:?}: lanes differ");
                        }
                    }
                }
            }
        }
        assert!(zip > 0 && pass > 0, "zip {zip} pass {pass}");
    }
}
