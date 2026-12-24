//! The Math read: CH1, CH2 and the Math trace drawn from one display read, in pieces over several
//! plan steps.

use super::{
    ColumnPos, ColumnSpans, DisplayRead, Frame, SPAN_COLS, Span, Style, aligned_ratio, lane_phase,
    read_source,
};
use crate::Bus;
use crate::meas_stream::code;
use crate::trig_align::{self, Align};
use crate::window::ChanY;

/// The lanes a Math read draws into.
pub struct MathLanes<'a> {
    /// CH1 and CH2, each with its own display mapping.
    pub channels: &'a mut Frame,
    pub y: [ChanY; 2],
    /// The Math trace (span lane 2): 1 div = the math unit, zero at the screen centre.
    pub math: &'a mut [Span; SPAN_COLS],
}

/// The state of a paired display read drawn over several plan steps (take::DISPLAY_CHUNK_POPS): the
/// column binning of the lanes and the LPF state after the record indices drawn so far, kept by
/// the shadow run between the steps (`display_math`).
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
// hot per-sample path, instantiated in fw (fw crate at "z")
#[cfg_attr(target_os = "none", optimize(speed))]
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
    // Math LPF: the read's `lead` samples first, filtered only (from the first sample of the
    // record on); then the INTERP source window as without it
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
    // Math LPF: the filter runs per source sample, its codes (pos added back) interpolated like a
    // lane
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
// hot per-sample path, instantiated in fw (fw crate at "z")
#[cfg_attr(target_os = "none", optimize(speed))]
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
    // Math LPF (chan_math::display_read): a ZIP window read as a PASS window of its span, `lead`
    // samples filtered but not drawn; `drawn` = the window of the drawn points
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
