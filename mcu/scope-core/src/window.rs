//! Display window: an acquisition setting gives the read-out window of its record (`Window`) and
//! the mapping of the samples to the screen (`Render`). Pure arithmetic.
//!
//! The window spans the 12 divisions of the screen within one point: the samples per group or the
//! points per sample are integers (`Mode`), the window length makes up the rest.
//! The trigger sample is the first sample of column 150. The horizontal position moves the window
//! inside the record first, then the trigger inside the record (`Window::split_for`).

use crate::acq::{Acq, AcqDerived};
use crate::num::div_round_u;
use crate::timebase::Tb;

/// Trace columns on screen.
pub const COLS: u32 = 300;

/// Horizontal divisions on screen.
pub const DIVS: u32 = 12;

/// Most points of a display window (`Window::of`) and of its take (`take_window`): the size of a
/// code buffer. The read-out FIFO is `ready` at this many words or at the window's end; a longer
/// window streams on.
pub const WIN_MAX: u16 = 1000;

/// Q10 display gain 1.0.
pub const Y_SCALE_ONE: u16 = 0x400;

/// Read-out mode of a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Every sample one point (1 <= samples per column < 2).
    Pass,
    /// (max, min) per `zip` samples (samples per column >= 2).
    Zip(u16),
    /// `interp` points per sample (samples per column < 1).
    Interp(u16),
}

/// Record format of a take (fpga iface FMT_*): SINGLE = one channel interleaved (2 samples per
/// element, the window counts samples); PEAK = one (min, max) pair per channel and element (sample
/// domain as SINGLE: the window counts samples, a pair = 2 of them; ZIP windows only,
/// AcqDerived::peak_active).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fmt {
    Dual,
    Single,
    Peak,
}

impl Fmt {
    /// Format of the records `acq` produces (PEAK where AcqDerived::peak_active).
    pub fn of(acq: &Acq) -> Fmt {
        let r = acq.derive().regs;
        if r.mode.is_peak() {
            Fmt::Peak
        } else if r.interleave {
            Fmt::Single
        } else {
            Fmt::Dual
        }
    }
}

/// An end of the record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordEnd {
    First,
    Last,
}

/// Clean read-out window registers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    pub mode: Mode,
    /// First sample of the window, counted in the record (0 .. `Depth::samples`);
    /// `regs::WIN_OFFSET` = `offset`.
    win_start: i32,
    /// Points in the window (spread over COLS columns).
    pub win_len: u16,
}

/// The centred record of `acq`, derived once (`Acq::derive`: its rate, its sample domain), its
/// window's shift range and its split bounds (`Window::split_for`, `h_range_ps`).
struct Centred {
    acq: Acq,
    derived: AcqDerived,
    /// (lo, hi) of `Window::shift_range`
    shift: (i32, i32),
    /// (min, max) of `AcqDerived::split_bounds`
    split: (i32, i32),
}

impl Centred {
    fn of(acq: &Acq) -> Centred {
        let c = acq.centred();
        let d = c.derive();
        let shift = Window::of_derived(c.tb, &d).shift_range(&c);
        Centred { acq: c, derived: d, shift, split: d.split_bounds }
    }
}

/// Most points per sample of an INTERP window: 5 ns/div at 250 MSa/s.
pub const INTERP_MAX: u16 = 20;

/// Time across the screen (`DIVS` divisions) in ps.
fn screen_ps(tb: Tb) -> u64 {
    u64::from(DIVS) * 1_000 * tb.ns()
}

/// The screen holds at least 2 samples per column when they are `sample_ps` apart
/// (`AcqDerived::sample_ps`): the window is ZIP (`Window::of`), the PEAK record needs no ring wrap
/// (`AcqDerived::peak_active`).
pub(crate) fn zip_fits(acq: &Acq, sample_ps: u64) -> bool {
    screen_ps(acq.tb) >= 2 * u64::from(COLS) * sample_ps
}

/// rate_milli_sps x ps / FS = samples.
pub const FS: i128 = 1_000_000_000_000_000;

impl Window {
    /// Window for an acquisition setting: the screen spans exactly DIVS divisions, the trigger at
    /// the centre column.
    pub fn of(acq: &Acq) -> Window {
        Window::of_derived(acq.tb, &acq.derive())
    }

    /// The window that shows the record of `d` (`Acq::derive`) at `tb`, the trigger at the centre.
    fn of_derived(tb: Tb, d: &AcqDerived) -> Window {
        let (screen, sample) = (screen_ps(tb), d.sample_ps());
        let cols = u64::from(COLS) * sample; // the time of one sample per column
        let round = |num: u64, den: u64| div_round_u(num, den) as u16;
        let (mode, win_len) = if screen >= 2 * cols {
            let zip = screen / cols;
            (Mode::Zip(zip as u16), 2 * round(screen, zip * sample))
        } else if screen >= cols {
            (Mode::Pass, round(screen, sample))
        } else {
            let interp = cols.div_ceil(screen);
            (Mode::Interp(interp as u16), round(screen * interp, sample))
        };
        let mut w = Window::new(mode, 0, win_len);
        // trigger sample = the first sample of column 150: half the window's own span (S within one
        // point) before it
        w.win_start = d.trig_sample - w.half_span() as i32;
        w
    }

    /// Samples of the window's first half, rounded up: ceil(span_samples / 2) (exact rational,
    /// INTERP spans may be fractional). Sample win_start + half_span is the first one at or right
    /// of column 150.
    pub fn half_span(&self) -> u32 {
        let n = u32::from(self.win_len);
        match self.mode {
            Mode::Pass => n.div_ceil(2),
            Mode::Zip(z) => (n / 2 * u32::from(z)).div_ceil(2),
            Mode::Interp(i) => n.div_ceil(2 * u32::from(i)),
        }
    }

    /// The record sample in the screen centre (column 150, `half_span`).
    pub fn centre(&self) -> i32 {
        self.win_start + self.half_span() as i32
    }

    /// The window `mode` over `len` points whose first sample is `first` in the record.
    pub const fn new(mode: Mode, first: i32, len: u16) -> Window {
        Window { mode, win_start: first, win_len: len }
    }

    /// First sample of the window in the record.
    pub fn first(&self) -> i32 {
        self.win_start
    }

    /// `regs::WIN_OFFSET`: first sample of the window minus the sample at which the FPGA counts 0
    /// (`zero`: `Acq::zero`, `TakenRecord::zero`), in two's complement. The FPGA adds modulo the
    /// ring, at most 65536 samples.
    pub fn offset(&self, zero: i32) -> u16 {
        (self.first() - zero) as u16
    }

    /// `regs::WIN_WORDS`: FIFO words of the window. In DUAL and PEAK a word holds one point of each
    /// channel, in SINGLE two points of the one channel.
    pub fn words(&self, fmt: Fmt) -> u16 {
        if fmt == Fmt::Single { self.win_len.div_ceil(2) } else { self.win_len }
    }

    /// Window with the trigger `h_pos_ps` right of the screen centre (negative = left), clamped to
    /// `h_range_ps`.
    pub fn at(acq: &Acq, h_pos_ps: i64) -> Window {
        Window::viewed(acq, acq.tb, h_pos_ps)
    }

    /// `at` of the record of `acq` looked at with the time base `tb` (`view_fits`): the screen time
    /// is that of `tb`; the rate, the trigger sample and the depth are the record's.
    pub fn viewed(acq: &Acq, tb: Tb, h_pos_ps: i64) -> Window {
        let d = acq.derive();
        Window::of_derived(tb, &d).panned_at(acq, &d, h_pos_ps)
    }

    /// The record of `acq` can be looked at with `tb`: no slower than its own time base (a longer
    /// window repeats samples), at most `INTERP_MAX` points per sample, a PEAK record only in a ZIP
    /// window (`Fmt::Peak`).
    pub fn view_fits(acq: &Acq, tb: Tb) -> bool {
        let d = acq.derive();
        let mode = Window::of_derived(tb, &d).mode;
        let shows = match mode {
            Mode::Zip(_) => true,
            Mode::Pass => !d.peak_active(),
            Mode::Interp(ratio) => !d.peak_active() && ratio <= INTERP_MAX,
        };
        tb == acq.tb || (tb < acq.tb && shows)
    }

    /// This window moved by `h_pos_ps` (positive = older samples come into view), clamped so the
    /// read-out window stays inside the record.
    pub fn panned(self, acq: &Acq, h_pos_ps: i64) -> Window {
        self.panned_at(acq, &acq.derive(), h_pos_ps)
    }

    /// `panned` with the values of `acq` derived once (`d` = `acq.derive()`).
    fn panned_at(self, acq: &Acq, d: &AcqDerived, h_pos_ps: i64) -> Window {
        let mut w = self;
        let (lo, hi) = w.shift_range(acq);
        w.win_start -= shift_samples(d, h_pos_ps).clamp(i64::from(lo), i64::from(hi)) as i32;
        if d.peak_active() {
            w.win_start &= !1;
        }
        w
    }

    /// `Acq::split` for the horizontal position `h_pos_ps` (pan first, split the rest): 0 while the
    /// centred record's window pans to it (`shift_range` of `Acq::centred`: every `regs::PRE`,
    /// `regs::POST` and `regs::WIN_OFFSET` word stays the centred one); beyond it the excess
    /// samples, rounded away from 0 to even in SINGLE / PEAK (the window then pans one sample less,
    /// it stays inside the record), within `AcqDerived::split_bounds`. `Window::at` of the split
    /// setting puts the trigger h_pos right of the centre: the window rests at the record start
    /// (right) / end (left).
    pub fn split_for(acq: &Acq, h_pos_ps: i64) -> i32 {
        let Centred { derived: cd, shift: (lo, hi), split: (min, max), .. } = Centred::of(acq);
        let d = shift_samples(&cd, h_pos_ps);
        let e = if d > i64::from(hi) {
            d - i64::from(hi)
        } else if d < i64::from(lo) {
            d - i64::from(lo)
        } else {
            return 0;
        };
        let e = e.clamp(i64::from(min), i64::from(max)) as i32;
        // dom 2: away from 0 to even (the bounds are even)
        if cd.sample_dom() == 2 && e & 1 != 0 { e + e.signum() } else { e }
    }

    /// Roll (scan, `Acq::roll`) window while running: the read-out window ends at the record end,
    /// so the last point is the newest element and the trace grows from the right edge; h_pos is
    /// ignored while rolling (a held roll record pans this window by h_pos: `panned`, inside
    /// `roll_range_ps`).
    pub fn roll(acq: &Acq) -> Window {
        let mut w = Window::of(acq);
        w.win_start = acq.depth.samples() as i32 - w.span() as i32;
        if acq.derive().peak_active() {
            // PEAK: a (min, max) pair boundary (bit 0 cleared, one sample earlier at most: the
            // window stays inside)
            w.win_start &= !1;
        }
        w
    }

    /// Roll render: window points before the first written element of a FILLING roll (or held roll)
    /// record, i.e. its columns stay empty (spans::ColumnSpans `miss`). The written part = the last
    /// `filled` samples of the record, filled = min(domain x take_len, depth) in u32 (domain =
    /// AcqDerived::sample_dom: 2 samples per element for SINGLE and PEAK, else 1; `regs::TAKE_LEN`
    /// saturates at 0xFFFF). Rounded up: a point that reaches into the stale part is never drawn,
    /// and in a ZIP window neither is the other point of its pair (`points_of`).
    pub fn roll_miss(&self, acq: &Acq, take_len: u16) -> u32 {
        let depth = acq.depth.samples();
        let filled = acq.roll_filled(take_len);
        self.points_of(i64::from(depth - filled) - i64::from(self.first()))
    }

    /// Window points that cover `samples` of the window's span (clamped to 0..=span), rounded up: a
    /// point that reaches into the part is counted (`roll_miss`, `cut_mask`). In a ZIP window the
    /// points 2k and 2k + 1 are the max and min of one group of samples: whole pairs.
    fn points_of(&self, samples: i64) -> u32 {
        let span = i64::from(self.span().max(1));
        let samples = samples.clamp(0, span) as u64;
        match self.mode {
            Mode::Zip(z) => 2 * samples.div_ceil(u64::from(z)) as u32,
            _ => (samples * u64::from(self.win_len)).div_ceil(span as u64) as u32,
        }
    }

    /// Screen points of a `points`-point read-out that cover `window_points` window points, rounded
    /// up (`screen_skip`, `screen_cut`). ZIP: whole pairs, `points` is even there.
    #[expect(
        clippy::wrong_self_convention,
        reason = "to_screen is the window to screen mapping of this geometry (a name from the display layer), not a conversion of self into another type"
    )]
    fn to_screen(&self, window_points: u32, points: usize) -> usize {
        let count = (window_points as usize * points).div_ceil(self.win_len.max(1) as usize);
        if matches!(self.mode, Mode::Zip(_)) { count.next_multiple_of(2) } else { count }
    }

    /// Window points without a written sample, as (head, tail), of a record written in the samples
    /// [lo, hi) (`Samples`): a deep record that a stop request cut, or a full SINGLE ring. Rounded
    /// up like `roll_miss`: a point that reaches into the part without samples is never drawn;
    /// head + tail <= win_len. In a ZIP window one missing sample of a group makes both points of
    /// the pair useless: head and tail count whole pairs. An INTERP window = `interp_mask` without
    /// a trigger alignment.
    pub fn cut_mask(&self, written: Samples) -> (u32, u32) {
        if let Mode::Interp(ratio) = self.mode {
            return self.interp_mask(written, crate::trig_align::nominal_skip(self, ratio));
        }
        let (lo, hi) = (i64::from(written.lo), i64::from(written.hi));
        let (f, span) = (i64::from(self.first()), i64::from(self.span().max(1)));
        let n = u32::from(self.win_len);
        let head = self.points_of(lo - f).min(n);
        (head, self.points_of(f + span - hi).min(n - head))
    }

    /// The points of an INTERP window that do not lie between two samples of its record [lo, hi) or
    /// on one, as (head, tail), when the trace starts after `skip` outputs
    /// (`trig_align::nominal_skip`, or the skip of the trigger alignment): point j lies (j + skip)
    /// / ratio samples after the first sample of the window less `trig_align::SPARE`. head + tail
    /// <= win_len; (0, 0) in any other window.
    #[inline(never)]
    pub fn interp_mask(&self, written: Samples, skip: u16) -> (u32, u32) {
        let Mode::Interp(ratio) = self.mode else { return (0, 0) };
        let n = i32::from(self.win_len);
        let point_at = |sample: i32| {
            (sample - self.first() + i32::from(crate::trig_align::SPARE)) * i32::from(ratio)
                - i32::from(skip)
        };
        let head = point_at(written.lo as i32).clamp(0, n);
        (head as u32, (n - 1 - point_at(written.hi as i32 - 1)).clamp(0, n - head) as u32)
    }

    /// `cut_mask` on a `points`-point read-out (`screen_points`): window point j covers the screen
    /// points k with k * win_len / points == j, so (head, tail) window points = the first
    /// ceil(head * points / win_len) and the last ceil(tail * points / win_len) screen points
    /// (rounded up: no screen point of a stale window point is emitted). ZIP: whole pairs; both
    /// counts are rounded up to even (the SCPI block of a cut ZIP record has an even length, no
    /// lone max of a bin whose min was never written), `points` is even there.
    pub fn screen_cut(&self, written: Samples, points: usize) -> (usize, usize) {
        self.to_screen_cut(self.cut_mask(written), points)
    }

    /// The window points (head, tail) as screen points of a `points`-point read-out
    /// (`screen_cut`).
    #[expect(clippy::wrong_self_convention, reason = "as `to_screen`")]
    pub(crate) fn to_screen_cut(&self, (head, tail): (u32, u32), points: usize) -> (usize, usize) {
        let h = self.to_screen(head, points).min(points);
        (h, self.to_screen(tail, points).min(points - h))
    }

    /// Leading screen points of a `points`-point read-out (`screen_points`) that map to the roll's
    /// stale window points (`roll_miss`): point k maps to window point k * win_len / points, so the
    /// points k < miss * points / win_len (rounded up; ZIP: to whole pairs, as `screen_cut`) are
    /// not data of this record: the read-out leaves them out.
    pub fn screen_skip(&self, acq: &Acq, take_len: u16, points: usize) -> usize {
        self.to_screen(self.roll_miss(acq, take_len), points).min(points)
    }

    /// Allowed trigger shift in samples: the read-out window (from `first`) stays inside the
    /// record; lo <= 0 <= hi for the centred record (a window that does not fit centred = (0, 0)).
    /// A split record (`Acq::split`) centres its window on a trigger sample off the record centre,
    /// so its range may lie on one side of 0 (the window does not fit centred on that trigger, it
    /// fits shifted).
    fn shift_range(&self, acq: &Acq) -> (i32, i32) {
        let span = self.span() as i32;
        let depth = acq.depth.samples() as i32;
        let f = self.first();
        let (lo, hi) = (f + span - depth, f);
        if lo > hi || (acq.split == 0 && (lo > 0 || hi < 0)) { (0, 0) } else { (lo, hi) }
    }

    /// Allowed horizontal position in ps (lo <= 0 <= hi) for the setting `acq`:
    /// every position whose trigger sample lies in [0, depth - dom x (`regs::TRIG_LATENCY` + 1)]
    /// (`AcqDerived::split_bounds`) with the read-out window inside the record = the pan range of
    /// the centred record widened by the split bounds. The record's own `split` does not enter
    /// (`pan_range_ps` is that record's range).
    pub fn h_range_ps(acq: &Acq) -> (i64, i64) {
        let Centred { acq: c, shift: (lo, hi), split: (min, max), .. } = Centred::of(acq);
        samples_ps(&c, lo + min, hi + max)
    }

    /// Horizontal positions in ps the record of `acq` (its own `split`) shows by panning its window
    /// alone at the time base `tb`: a held record keeps its split, so h_pos clamps to this. lo <= 0
    /// <= hi only for the centred record; a split record's range may lie on one side of 0
    /// (`shift_range`). An INTERP window ends finer than a sample: its first point on the first
    /// sample, its last point on the last one (`trig_align::HeldTrace`).
    #[cfg_attr(target_os = "none", optimize(size))] // on a pan
    pub fn pan_range_ps(acq: &Acq, tb: Tb) -> (i64, i64) {
        // Window::of centres the window on this record's trigger sample: a shift d = the trigger d
        // right of the centre
        let d = acq.derive();
        let w = Window::of_derived(tb, &d);
        let Mode::Interp(ratio) = w.mode else {
            let (lo, hi) = w.shift_range(acq);
            return samples_ps(acq, lo, hi);
        };
        let (sample, trig) = (d.sample_ps() as i64, i64::from(d.trig_sample));
        // a SINGLE record as large as its ring: the last sample is not certain
        // (`TakenRecord::samples`)
        let full_ring = d.regs.single() && 2 * d.regs.ring_elems() == acq.depth.samples();
        let last = i64::from(acq.depth.samples()) - 1 - i64::from(full_ring);
        // the trigger sample is point win_len / 2
        let (before, points) = (i64::from(w.win_len / 2), i64::from(w.win_len));
        let time = |points: i64| points * sample / i64::from(ratio);
        ((trig - last) * sample + time(points - 1 - before), trig * sample - time(before))
    }

    /// Horizontal positions in ps that move the picture of a held roll record: its window (`roll`)
    /// `panned` from the newest samples (0) to the oldest ones.
    #[cfg_attr(target_os = "none", optimize(size))] // on a pan
    pub fn roll_range_ps(acq: &Acq) -> (i64, i64) {
        let (lo, hi) = Window::roll(acq).shift_range(acq);
        samples_ps(acq, lo, hi)
    }

    /// The end of `pan_range_ps` at which `h_pos_ps` stands (or beyond it).
    pub fn pan_end(acq: &Acq, tb: Tb, h_pos_ps: i64) -> Option<RecordEnd> {
        let (lo, hi) = Window::pan_range_ps(acq, tb);
        if h_pos_ps >= hi {
            Some(RecordEnd::First)
        } else {
            (h_pos_ps <= lo).then_some(RecordEnd::Last)
        }
    }

    /// Register values: (zip, interp); the unused one = 1.
    pub fn ratios(&self) -> (u16, u16) {
        match self.mode {
            Mode::Pass => (1, 1),
            Mode::Zip(z) => (z, 1),
            Mode::Interp(i) => (1, i),
        }
    }

    /// MCU interpolation: the PASS take holding the samples an INTERP window interpolates, and the
    /// ratio. The readout reads INTERP 3 samples earlier than PASS (the readout starts 3 + 1
    /// samples back vs 1, both formats count samples), so the source = start - 3 and
    /// 7 + ceil(win_len / i) samples, with trig_align::SPARE more on each side (the sub-sample
    /// trigger alignment's shift range); `interp::Shift` over it gives >= win_len + 2 SPARE i
    /// outputs; after the nominal skip (`trig_align::nominal_skip`: SPARE i + the lead to column
    /// 150) the next win_len = the FPGA's INTERP window. None for PASS / ZIP.
    pub fn interp_source(&self) -> Option<(Window, u16)> {
        use crate::trig_align::SPARE;
        match self.mode {
            Mode::Interp(i) => {
                let (start, len) = (
                    self.win_start - 3 - i32::from(SPARE),
                    self.win_len.div_ceil(i) + 7 + 2 * SPARE,
                );
                Some((Window::new(Mode::Pass, start, len), i))
            }
            _ => None,
        }
    }

    /// Record samples the window reads (rounded up). A ZIP window holds whole (max, min) pairs: its
    /// win_len is even, so this and `half_span` round alike.
    pub fn span(&self) -> u32 {
        let n = u32::from(self.win_len);
        match self.mode {
            Mode::Pass => n,
            Mode::Zip(z) => n.div_ceil(2) * u32::from(z),
            Mode::Interp(i) => n.div_ceil(u32::from(i)),
        }
    }

    /// Samples the window spans (rounded): the length check against S (host tests only).
    #[cfg(any(test, feature = "test-support"))]
    pub fn span_samples(&self) -> f64 {
        match self.mode {
            Mode::Pass => f64::from(self.win_len),
            Mode::Zip(z) => f64::from(self.win_len) / 2.0 * f64::from(z),
            Mode::Interp(i) => f64::from(self.win_len) / f64::from(i),
        }
    }
}

/// Vertical mapping of one channel: y = clamp(((s + off) x scale >> 10) + pos), +y up from the
/// centre.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChanY {
    /// ADC zero offset (calibration; 0 until set).
    pub off: i16,
    /// Q10 gain (`Y_SCALE_ONE` = 1.0).
    pub scale: u16,
    /// Position in pixels (25 per division).
    pub pos: i16,
}

impl Default for ChanY {
    fn default() -> Self {
        ChanY { off: 0, scale: Y_SCALE_ONE, pos: 0 }
    }
}

/// XY block rows (interface v3 has no FPGA trace render; the MCU draws the traces).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Render {
    pub y: [ChanY; 2],
    pub xy: bool,
}

/// `h_pos_ps` in samples of the setting `d`, rounded half away from zero. Any i64: no sum here
/// wraps.
pub fn shift_samples(d: &AcqDerived, h_pos_ps: i64) -> i64 {
    let sample = d.sample_ps() as i64;
    let (whole, rest) = (h_pos_ps / sample, h_pos_ps % sample);
    if 2 * rest.abs() >= sample { whole + h_pos_ps.signum() } else { whole }
}

/// Sample shifts (lo, hi) of `acq` in ps, exact.
fn samples_ps(acq: &Acq, lo: i32, hi: i32) -> (i64, i64) {
    let sample = acq.derive().sample_ps() as i64;
    (i64::from(lo) * sample, i64::from(hi) * sample)
}

/// Points of one screen record of the SCPI query `:DATa:WAVe:SCReen:CHn?`, the count the original
/// firmware sends.
pub const SCREEN_POINTS: usize = 600;

/// The written samples [lo, hi) of a record, counted from its first one: lo <= hi <= the depth. The
/// raw range of a taken record (`TakenRecord::samples`) can reach past both ends of the record;
/// `within`, called once where the record is read (`setup::Partial::of`), cuts it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Samples {
    pub lo: u32,
    pub hi: u32,
}

impl Samples {
    /// Every sample of a record of `depth` samples.
    pub const fn whole(depth: u32) -> Samples {
        Samples { lo: 0, hi: depth }
    }

    /// The part of the samples [lo, hi) that lies in a record of `depth` samples.
    pub fn within(lo: i32, hi: i32, depth: u32) -> Samples {
        let hi = hi.clamp(0, depth as i32);
        Samples { lo: lo.clamp(0, hi) as u32, hi: hi as u32 }
    }
}

/// What the FPGA tells of a taken record (`regs::TAKE_LEN`, `regs::TAKE_START`, `regs::TAKE_REF`;
/// valid from take ready): positions in elements of the ring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TakenRecord {
    /// Elements of the record, 1 .. 32768.
    pub len: u16,
    /// Position of the oldest element.
    pub start: u16,
    /// Position of the trigger element; without a trigger the position after the newest element.
    pub reference: u16,
    /// The record holds its trigger element. False only for a roll and for a deep record stopped
    /// before its trigger.
    pub triggered: bool,
}

impl TakenRecord {
    /// The sample of the record at which `regs::WIN_OFFSET` counts 0: the trigger sample, without a
    /// trigger the end of the record.
    pub fn zero(&self, acq: &Acq) -> i32 {
        acq.zero(!self.triggered)
    }

    /// The samples [lo, hi) that the record holds for certain, counted like `Window::win_start`; lo
    /// < 0 or hi > `Depth::samples` = more than asked for. A SINGLE trigger is one of the two
    /// samples of its element and the FPGA does not tell which one, so the last sample of the
    /// record does not count.
    pub fn samples(&self, acq: &Acq) -> (i32, i32) {
        let regs = acq.derive().regs;
        let (dom, len) = (regs.sample_dom() as i32, i32::from(self.len));
        let before = if self.triggered {
            (i32::from(self.reference) - i32::from(self.start)) & (regs.ring_elems() as i32 - 1)
        } else {
            len
        };
        let unknown = i32::from(self.triggered && regs.single());
        let lo = self.zero(acq) - dom * before;
        (lo, lo + dom * len - unknown)
    }
}

/// Where the FPGA is to place a window: the sample of the record at which `regs::WIN_OFFSET` counts
/// 0, and the record format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    /// The trigger sample; the end of the record for a roll and for a record without a trigger
    /// (`Acq::zero`).
    pub zero: i32,
    /// SINGLE: a FIFO word holds two points of the one channel, else one point of each channel.
    pub fmt: Fmt,
}

impl Place {
    /// `from_end`: a roll record, or a record without a trigger.
    pub fn of(acq: &Acq, from_end: bool) -> Place {
        Place { zero: acq.zero(from_end), fmt: Fmt::of(acq) }
    }

    /// The record is SINGLE: one channel, two samples per FIFO word.
    pub fn single(&self) -> bool {
        self.fmt == Fmt::Single
    }

    /// `regs::ZIP_M1` (ratio - 1), `regs::WIN_OFFSET` (first sample) and `regs::WIN_WORDS` (FIFO
    /// words) of the window `win`.
    pub fn rows(&self, win: &Window) -> [u16; 3] {
        [win.ratios().0 - 1, win.offset(self.zero), win.words(self.fmt)]
    }
}

/// Host tests: the samples [lo, hi) of a cut record that holds `take_len` elements and ends `after`
/// elements before the end of the record (the ranges that a stop at any place leaves).
#[cfg(any(test, feature = "test-support"))]
pub fn written_until(acq: &Acq, take_len: u16, after: u16) -> (i32, i32) {
    let dom = acq.derive().sample_dom() as i32;
    let hi = acq.depth.samples() as i32 - dom * i32::from(after);
    (hi - dom * i32::from(take_len), hi)
}

/// The window a read-out takes for the display window `display`: INTERP = its PASS source
/// (`interp_source`: the v3 FPGA has no INTERP read-out, the MCU interpolates), else the window
/// itself.
#[inline(never)]
pub fn take_window(display: &Window) -> Window {
    display.interp_source().map_or(*display, |(source, _)| source)
}

/// FIFO pops per lane of a take of `take_window(win)`: a take gives the `win_len` points of the
/// window it writes, here at most `WIN_MAX`.
pub fn take_pops(win: &Window) -> u16 {
    take_window(win).win_len
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acq::AcqMode;

    use crate::acq::Depth;

    /// `written_until`, cut to the record.
    fn samples_until(acq: &Acq, take_len: u16, after: u16) -> Samples {
        let (lo, hi) = written_until(acq, take_len, after);
        Samples::within(lo, hi, acq.depth.samples())
    }

    fn all_acq() -> impl Iterator<Item = Acq> {
        Tb::ALL.into_iter().flat_map(|tb| {
            Depth::ALL.into_iter().flat_map(move |depth| {
                [[true, true], [true, false], [false, true]].into_iter().map(move |ch_on| Acq {
                    tb,
                    depth,
                    ch_on,
                    mode: AcqMode::Sample,
                    split: 0,
                    seg_choice: 0,
                    lp: 0,
                })
            })
        })
    }

    fn screen_samples(a: &Acq) -> f64 {
        f64::from(DIVS) * a.derive().rate_milli_sps() as f64 * a.tb.ns() as f64 / 1e12
    }

    /// A `Place` holds `Fmt::of`, and only SINGLE halves the FIFO words.
    #[test]
    fn place_holds_the_record_format_and_words_follow_it() {
        let win = Window::new(Mode::Pass, 0, 301);
        assert_eq!(
            (win.words(Fmt::Dual), win.words(Fmt::Single), win.words(Fmt::Peak)),
            (301, 151, 301)
        );
        let mut seen = [false; 3];
        for a in all_acq().chain(all_acq().map(|a| Acq { mode: AcqMode::Peak, ..a })) {
            let at = Place::of(&a, false);
            assert_eq!(at.fmt, Fmt::of(&a));
            assert_eq!(at.single(), a.derive().regs.single());
            seen[at.fmt as usize] = true;
        }
        assert_eq!(seen, [true; 3], "every record format is covered");
    }

    /// The window spans the samples of the screen within one point (ZIP: within one group of
    /// samples), fits the record, and its mode follows the samples per column.
    #[test]
    fn window_spans_the_screen() {
        for a in all_acq() {
            let w = Window::of(&a);
            let s = screen_samples(&a);
            let f = s / f64::from(COLS);
            let (zip, interp) = w.ratios();
            match w.mode {
                Mode::Zip(z) => {
                    assert!(z >= 2 && f64::from(z) <= f && f < f64::from(z) + 1.0, "{a:?} {w:?}");
                }
                Mode::Pass => assert!((1.0..2.0).contains(&f), "{a:?} {w:?}"),
                // max 40 = two channels at 5 ns/div: 7.5 samples on 300 columns
                Mode::Interp(i) => {
                    assert!((2..=40).contains(&i) && 1.0 / f <= f64::from(i), "{a:?} {w:?}");
                }
            }
            assert!(zip == 1 || interp == 1);
            assert!(w.win_len >= COLS as u16 && w.win_len <= WIN_MAX, "{a:?} {w:?}");
            assert!((1..=WIN_MAX).contains(&take_pops(&w)), "{a:?} {w:?}");
            let per_point =
                s / f64::from(w.win_len) * if let Mode::Zip(_) = w.mode { 2.0 } else { 1.0 };
            assert!(
                (w.span_samples() - s).abs() <= per_point.max(f64::from(zip)),
                "{a:?} {w:?} S={s}"
            );
            // read-out window inside the record: first >= record start, first + span <= record end
            assert!(
                w.first() >= 0 && w.first() + w.span() as i32 <= a.depth.samples() as i32,
                "{a:?} {w:?}"
            );
        }
    }

    /// The trigger sits in the middle of the record, and `pre` / `post` give a record that holds
    /// every sample of it. The record is built here from the contract: elements trigger - pre ..
    /// trigger + post, at most a ring; the trigger at either sample of a SINGLE element.
    #[test]
    fn pre_and_post_hold_every_sample_of_the_record() {
        let mut one_short = 0;
        for base in all_acq() {
            for seg_choice in 0..=4 {
                let a = Acq { seg_choice, ..base };
                let (n, bounds) = (a.depth.samples() as i32, a.derive().split_bounds);
                assert_eq!(a.derive().trig_sample, n / 2, "{a:?}");
                for split in [bounds.0, 0, bounds.1] {
                    let a = Acq { split, ..a };
                    let (r, trig) = (a.derive().regs, n / 2 + split);
                    let (dom, ring) = (r.sample_dom() as i32, r.ring_elems() as i32);
                    assert_eq!(a.derive().trig_sample, trig);
                    assert!(
                        u32::from(r.post) >= regs::TRIG_LATENCY && i32::from(r.post) < ring,
                        "{a:?}"
                    );
                    let len = (i32::from(r.pre) + i32::from(r.post) + 1).min(ring);
                    // the ring turned so that the trigger element is at each side of the wrap
                    for reference in [0, 5, ring - 1] {
                        let start = (reference + i32::from(r.post) + 1 - len) & (ring - 1);
                        let t = TakenRecord {
                            len: len as u16,
                            start: start as u16,
                            reference: reference as u16,
                            triggered: true,
                        };
                        let (lo, hi) = t.samples(&a);
                        assert!(lo <= 0, "{a:?} {t:?}");
                        let short = r.single() && ring * dom == n;
                        assert_eq!(hi.min(n), n - i32::from(short), "{a:?} {t:?}");
                        assert!(!short || a.may_be_cut());
                        one_short += u32::from(short);
                        for lane in 0..i32::from(r.single()) + 1 {
                            // the samples the record really has, from the trigger sample 2 *
                            // reference + lane
                            let first = trig - dom * (reference - start).rem_euclid(ring) - lane;
                            assert!(
                                first <= lo && hi <= first + dom * len,
                                "{a:?} {t:?} lane {lane}"
                            );
                        }
                    }
                }
            }
        }
        assert!(one_short > 0);
    }

    /// Without a trigger the position after the newest element is the end of the record.
    #[test]
    fn a_record_without_a_trigger_ends_at_the_end_of_the_record() {
        let a = Acq {
            tb: Tb::Ms20,
            depth: Depth::K32,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        let stopped =
            |len, start, reference| TakenRecord { len, start, reference, triggered: false };
        assert_eq!(stopped(1000, 0, 1000).samples(&a), (31768, 32768));
        assert_eq!(
            stopped(32768, 77, 77).samples(&a),
            (0, 32768),
            "a full ring: start = the next position"
        );
        let w = Window::roll(&a);
        assert_eq!(w.offset(a.zero(true)), (w.span() as u16).wrapping_neg(), "the newest samples");
        assert_eq!(
            Window::of(&a).offset(a.zero(false)),
            (Window::of(&a).half_span() as u16).wrapping_neg()
        );
    }

    /// The trigger sample is the first sample of column 150 (column c(x) = (x - first) x 300 /
    /// span_samples: c(trig) >= 150 > c(trig - 1); where a sample is <= 1 column wide that is
    /// c(trig) in [150, 151)); h_pos over h_range_ps (pan, then the recorder split) moves it by h x
    /// rate (below).
    #[test]
    fn the_trigger_sample_is_the_first_of_column_150() {
        let col =
            |w: &Window, x: i32| f64::from(x - w.first()) * f64::from(COLS) / w.span_samples();
        let mut narrow = 0;
        for a in all_acq() {
            let w = Window::of(&a);
            let t = a.derive().trig_sample;
            let (c, c_prev) = (col(&w, t), col(&w, t - 1));
            assert!(
                c >= 150.0 && c_prev < 150.0,
                "{a:?} {w:?} column {c} (sample before {c_prev})"
            );
            if c - c_prev <= 1.0 {
                narrow += 1;
                assert!(c < 151.0, "{a:?} {w:?} column {c}");
            }
        }
        assert!(narrow > 0);
        // Over the whole `h_range_ps` (both ends, the pan range ends, points between) of every
        // setting (Sample and Peak chosen), the split of `split_for` set in the setting: the
        // trigger column moved = h x rate within 1 sample (2 in SINGLE / PEAK, one element = 2
        // samples); the read-out window inside [0, depth]; pre_len + post_len = depth - 1 or depth
        // (elements); post_len inside the recorder field (DUAL < 65536, SINGLE / PEAK < 131072);
        // the trigger sample >= 0, computed here in i64 (a u32 term underflows once post_len >
        // depth), = `trig_sample` less the lane term.
        let (mut split_cases, mut total) = (0, 0);
        for a0 in all_acq()
            .flat_map(|a| [Acq { mode: AcqMode::Sample, ..a }, Acq { mode: AcqMode::Peak, ..a }])
        {
            let w = Window::of(&a0);
            let c = col(&w, a0.derive().trig_sample);
            let n = i64::from(a0.depth.samples());
            let rate = a0.derive().rate_milli_sps() as f64;
            let (lo, hi) = Window::h_range_ps(&a0);
            let (plo, phi) = Window::pan_range_ps(&a0, a0.tb);
            assert!(
                lo <= plo && plo <= 0 && 0 <= phi && phi <= hi,
                "{a0:?} h {lo}..{hi} pan {plo}..{phi}"
            );
            for h in [lo, lo / 2, lo / 7, plo, plo / 2, 0, phi / 2, phi, hi / 7, hi / 2, hi] {
                let a = Acq { split: Window::split_for(&a0, h), ..a0 };
                let (r, p) = (a.derive().regs, Window::at(&a, h));
                let dom = i64::from(a.derive().sample_dom());
                total += 1;
                split_cases += u32::from(a.split != 0);
                let moved =
                    (col(&p, a.derive().trig_sample) - c) * w.span_samples() / f64::from(COLS);
                let want = h as f64 * rate / 1e15;
                assert!(
                    (moved - want).abs() <= dom as f64,
                    "{a:?} h={h}: moved {moved} want {want}"
                );
                assert!(
                    p.first() >= 0 && i64::from(p.first()) + i64::from(p.span()) <= n,
                    "{a:?} h={h} {p:?}"
                );
                assert!(
                    a.derive().trig_sample >= 0
                        && i64::from(r.pre) * dom == i64::from(a.derive().trig_sample),
                    "{a:?} h={h} {r:?}"
                );
                let (pre, post) = (i64::from(r.pre), i64::from(r.post));
                // the recorder fields hold depth - 1 (DUAL) up to depth (SINGLE)
                assert!(
                    (n / dom - 1..=n / dom).contains(&(pre + post)),
                    "{a:?} h={h}: pre_len + post_len {r:?}"
                );
                assert!(
                    post < if dom == 1 { 65_536 } else { 131_072 },
                    "{a:?} h={h}: post_len {post}"
                );
            }
        }
        assert!(
            split_cases > 0 && total > split_cases,
            "{split_cases} of {total} cases beyond the pan range"
        );
    }

    /// Every setting of `all_acq()` (Sample and Peak chosen) at every h inside `pan_range_ps` of
    /// the centred record keeps the record centred: `split_for` = 0, `AcqRegs` = pre_len N/2 + 15,
    /// post_len N/2 + 17 (the rest as the centred record), the trigger sample is N - dom x
    /// (post_len / dom + POST_ADD + 1), and `Window::at` pans: the window of the centred record
    /// shifted by the rounded sample offset, clamped to [first + span - N, first], (0, 0) where the
    /// centred window does not fit, PEAK on a pair boundary.
    #[test]
    fn a_position_inside_the_pan_range_keeps_the_record_centred() {
        let mut cases = 0;
        for a0 in all_acq()
            .flat_map(|a| [Acq { mode: AcqMode::Sample, ..a }, Acq { mode: AcqMode::Peak, ..a }])
        {
            let n = a0.depth.samples();
            let r0 = a0.derive().regs;
            let dom = r0.sample_dom();
            assert_eq!(u32::from(r0.pre) * dom, n / 2, "{a0:?}");
            assert_eq!(a0.derive().trig_sample, (n / 2) as i32, "{a0:?}");
            let (plo, phi) = Window::pan_range_ps(&a0, a0.tb);
            let base = Window::of(&a0);
            let (f, span) = (base.first(), base.span() as i32);
            let (lo, hi) =
                if f + span - n as i32 > 0 || f < 0 { (0, 0) } else { (f + span - n as i32, f) };
            // the same shifts in ps, truncated toward 0
            let ps = |k: i32| {
                (i128::from(k) * FS / i128::from(a0.derive().rate_milli_sps().max(1))) as i64
            };
            let (plo, phi) = if let Mode::Interp(ratio) = base.mode {
                // the point `k` lies on this sample (ps after the first one) at the position `h`
                let sample = a0.derive().sample_ps() as i64;
                let at = |k: u16, h: i64| {
                    i64::from(a0.derive().trig_sample) * sample - h
                        + (i64::from(k) - i64::from(base.win_len / 2)) * sample / i64::from(ratio)
                };
                let last = {
                    let ring = 2 * a0.derive().regs.ring_elems();
                    let short = a0.derive().regs.single() && ring == a0.depth.samples();
                    i64::from(a0.depth.samples()) - 1 - i64::from(short)
                };
                assert!(at(0, phi).abs() <= 1, "{a0:?}");
                assert!((at(base.win_len - 1, plo) - last * sample).abs() <= 1, "{a0:?}");
                (ps(lo), ps(hi))
            } else {
                assert_eq!((plo, phi), (ps(lo), ps(hi)), "{a0:?}");
                (plo, phi)
            };
            for h in [plo, plo / 2, plo / 7, 0, phi / 7, phi / 2, phi] {
                let a = Acq { split: Window::split_for(&a0, h), ..a0 };
                assert_eq!(a.split, 0, "{a0:?} h={h}");
                assert_eq!(a.derive().regs, r0, "{a0:?} h={h}");
                let d = i128::from(h) * i128::from(a0.derive().rate_milli_sps());
                let d = (if d >= 0 { (d + FS / 2) / FS } else { -((-d + FS / 2) / FS) })
                    .clamp(i128::from(lo), i128::from(hi));
                let mut old = base;
                old.win_start -= d as i32;
                if a0.derive().peak_active() {
                    old.win_start &= !1;
                }
                assert_eq!(Window::at(&a, h), old, "{a0:?} h={h}");
                assert_eq!(Window::at(&a0, h), old, "{a0:?} h={h}");
                cases += 1;
            }
        }
        assert!(cases > 1000, "{cases}");
        // frozen: 200 us/div, K4, both channels = 250 samples/div (1.25 MSa/s), zip 10, trigger
        // sample 2000: -2.00 / +2.00 div (window start 1000 / 0)
        let k4 = Acq {
            tb: Tb::Us200,
            depth: Depth::K4,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        assert_eq!(Window::pan_range_ps(&k4, k4.tb), (-400_000_000, 400_000_000));
        assert_eq!(Window::at(&k4, -400_000_000).first(), 1000);
        assert_eq!(Window::at(&k4, 400_000_000).first(), 0);
        assert_eq!((k4.derive().regs.pre, k4.derive().regs.post), (2000, 1999));
    }

    /// Whole ratios: K4 at 20 ms/div has 250 samples per division -> zip 10, 600 points; 5 ns/div
    /// at 250 MSa/s has 15 samples on the screen -> interp 20, on the HDS2202 at 125 MSa/s 7.5
    /// samples -> interp 40. The window starts half its span before the trigger sample.
    #[test]
    fn whole_ratio_windows_start_half_a_span_before_the_trigger() {
        let a = Acq {
            tb: Tb::Ms20,
            depth: Depth::K4,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        assert_eq!(Window::of(&a), Window::new(Mode::Zip(10), a.derive().trig_sample - 1500, 600));
        let a = Acq {
            tb: Tb::Ns5,
            depth: Depth::K4,
            ch_on: [true, false],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        let w = Window::of(&a);
        let (rate, ratio, before) =
            if crate::is_hds2202() { (125_000_000_000, 40, 4) } else { (250_000_000_000, 20, 8) };
        assert_eq!(a.derive().rate_milli_sps(), rate);
        assert_eq!(w, Window::new(Mode::Interp(ratio), a.derive().trig_sample - before, 300));
    }

    /// A ratio that is no integer keeps the time scale: 12.5 samples per column -> zip 12, 313
    /// pairs (626 points).
    #[test]
    fn a_ratio_that_is_no_integer_keeps_the_time_scale() {
        let mut hits = 0;
        for a in all_acq() {
            let s = screen_samples(&a);
            let f = s / f64::from(COLS);
            if (f - 12.5).abs() < 1e-9 {
                hits += 1;
                assert_eq!(Window::of(&a).mode, Mode::Zip(12));
                assert_eq!(Window::of(&a).win_len, 626);
            }
        }
        assert!(hits > 0, "no F = 12.5 setting");
    }

    /// The windows of / at / panned / roll, h_pos at both h_range_ps ends, stay inside the record
    /// on first(), for every all_acq() entry.
    #[test]
    fn windows_stay_inside_the_record_at_every_position() {
        for a in all_acq() {
            let depth = a.depth.samples() as i32;
            let (lo, hi) = Window::h_range_ps(&a);
            let inside = |w: Window| {
                assert!(w.first() >= 0 && w.first() + w.span() as i32 <= depth, "{a:?} {w:?}");
            };
            inside(Window::of(&a));
            inside(Window::roll(&a));
            for h in [lo, 0, hi] {
                inside(Window::at(&a, h));
                inside(Window::of(&a).panned(&a, h));
                // a split window places the range's ends too (the setting carries the split)
                let split = Acq { split: Window::split_for(&a, h), ..a };
                inside(Window::at(&split, h));
            }
        }
    }

    #[test]
    fn roll_window_ends_at_the_newest_element() {
        let (mut zip, mut pass) = (0, 0);
        for a in all_acq() {
            let w = Window::roll(&a);
            assert_eq!(w.first() + w.span() as i32, a.depth.samples() as i32, "{a:?} {w:?}");
            assert_eq!((w.mode, w.win_len), {
                let c = Window::of(&a);
                (c.mode, c.win_len)
            });
            match w.mode {
                Mode::Zip(_) => zip += 1,
                Mode::Pass => pass += 1,
                _ => {}
            }
        }
        assert!(zip > 0 && pass > 0, "zip {zip} pass {pass}");
    }

    #[test]
    fn h_position_moves_the_window_inside_the_record() {
        for a in all_acq() {
            let c = Window::of(&a);
            assert_eq!(Window::at(&a, 0), c);
            let (lo, hi) = Window::pan_range_ps(&a, a.tb);
            assert!(lo <= 0 && hi >= 0);
            let depth = a.depth.samples() as i32;
            for h in [lo, hi, i64::MIN / 4, i64::MAX / 4] {
                let w = Window::at(&a, h);
                assert_eq!((w.mode, w.win_len), (c.mode, c.win_len), "shift keeps the scale");
                if lo < hi {
                    let first = w.first();
                    assert!(
                        first >= 0 && f64::from(first) + w.span_samples() <= f64::from(depth) + 1.0,
                        "{a:?} h={h} first={first}"
                    );
                }
            }
            // Trigger right = window starts earlier, by the offset in samples.
            if hi > 0 {
                let w = Window::at(&a, hi);
                assert!(w.win_start < c.win_start);
                let d = f64::from(c.win_start - w.win_start);
                let want = hi as f64 * a.derive().rate_milli_sps() as f64 / 1e15;
                assert!((d - want).abs() <= 1.0, "{a:?} d={d} want={want}");
            }
        }
        // 500 us/div 4K: 500 kSa/s (S = 3000, centred start 499): 40 us = 20 samples.
        let a = Acq {
            tb: Tb::Us500,
            depth: Depth::K4,
            ch_on: [true; 2],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        assert_eq!(Window::at(&a, 40_000_000).win_start, Window::of(&a).win_start - 20);
    }

    /// The same for a PEAK record of a split setting: h over the whole `h_range_ps`, `split_for`
    /// set.
    #[test]
    fn peak_windows_of_a_split_record_start_on_a_pair() {
        let mut split_seen = 0;
        for depth in [Depth::K4, Depth::K8, Depth::K32] {
            for tb in [Tb::Us50, Tb::Us500, Tb::Ms100] {
                let a0 = Acq {
                    tb,
                    depth,
                    ch_on: [true, true],
                    mode: AcqMode::Peak,
                    split: 0,
                    seg_choice: 0,
                    lp: 0,
                };
                assert!(a0.derive().peak_active(), "{a0:?}");
                let (lo, hi) = Window::h_range_ps(&a0);
                for k in -10..=10i64 {
                    let h = if k < 0 { lo / 10 * -k } else { hi / 10 * k };
                    let a = Acq { split: Window::split_for(&a0, h), ..a0 };
                    split_seen += u32::from(a.split != 0);
                    let w = Window::at(&a, h);
                    assert_eq!(w.win_start & 1, 0, "{a:?} h={h} {w:?}");
                    assert!(
                        w.first() >= 0
                            && i64::from(w.first()) + i64::from(w.span())
                                <= i64::from(depth.samples()),
                        "{a:?} h={h} {w:?}"
                    );
                }
            }
        }
        assert!(split_seen > 0, "some of the h reach beyond the pan range");
    }

    /// An active PEAK window (Fmt::Peak) starts on a (min, max) pair: win_start even for h_pos
    /// sweeps over h_range_ps (and beyond) at three timebases and the PEAK depths, panned / roll
    /// too; every window stays inside the record and moves with h_pos within one pair.
    #[test]
    fn peak_windows_start_on_a_pair() {
        let mut seen_odd = 0;
        for depth in [Depth::K4, Depth::K8, Depth::K32] {
            for tb in [Tb::Us50, Tb::Us500, Tb::Ms100] {
                let a = Acq {
                    tb,
                    depth,
                    ch_on: [true, true],
                    mode: AcqMode::Peak,
                    split: 0,
                    seg_choice: 0,
                    lp: 0,
                };
                assert!(a.derive().peak_active() && Fmt::of(&a) == Fmt::Peak, "{a:?}");
                let sample = Acq { mode: AcqMode::Sample, ..a };
                let n = depth.samples() as i32;
                let (lo, hi) = Window::pan_range_ps(&a, a.tb);
                assert!(lo < 0 && hi > 0, "{a:?}");
                let rate = a.derive().rate_milli_sps() as f64;
                let c = Window::of(&a);
                for k in -24..=24i64 {
                    let h = if k < 0 { lo / 20 * -k } else { hi / 20 * k };
                    for w in [
                        Window::at(&a, h),
                        Window::roll(&a).panned(&a, h),
                        Window::of(&a).panned(&a, h),
                    ] {
                        assert_eq!(w.win_start & 1, 0, "{a:?} h={h} {w:?}");
                        assert!(
                            w.first() >= 0 && w.first() + w.span() as i32 <= n,
                            "{a:?} h={h} {w:?}"
                        );
                    }
                    let w = Window::at(&a, h);
                    if (lo..=hi).contains(&h) {
                        let moved = f64::from(c.win_start - w.win_start);
                        assert!(
                            (moved - h as f64 * rate / 1e15).abs() <= 2.0,
                            "{a:?} h={h}: moved {moved}"
                        );
                    }
                    // the Sample window of the same setting may start odd: the clear is what makes
                    // it even
                    seen_odd += (Window::at(&sample, h).win_start & 1) as u32;
                }
                let r = Window::roll(&a);
                assert_eq!(r.win_start & 1, 0, "{r:?}");
                assert!(
                    r.first() + r.span() as i32 <= n && r.first() + r.span() as i32 >= n - 1,
                    "{a:?} {r:?}"
                );
            }
        }
        assert!(seen_odd > 0, "no odd Sample start: the sweep tests nothing");
    }

    /// The roll window is never INTERP (the CSV and the read-out keep raw samples), at every depth
    /// / channel set.
    #[test]
    fn roll_window_is_never_interp() {
        for tb in Tb::ALL.into_iter().skip(crate::acq::ROLL_FROM_TB.index()) {
            for depth in Depth::ALL {
                for ch_on in [[true, false], [false, true], [true, true]] {
                    let a = Acq {
                        tb,
                        depth,
                        ch_on,
                        mode: AcqMode::Sample,
                        split: 0,
                        seg_choice: 0,
                        lp: 0,
                    };
                    if depth == Depth::K64 && ch_on == [true, true] {
                        continue;
                    }
                    assert!(!matches!(Window::roll(&a).mode, Mode::Interp(_)), "{a:?}");
                }
            }
        }
    }

    /// `cut_mask` table over K32 DUAL, K32 PEAK and K64 SINGLE, take_short 0 / half the post part /
    /// saturated, take_len full / partial / 0, windows centred and at both h_pos ends: every window
    /// point it keeps lies inside the written samples (no stale point reaches an output), at most
    /// one written point is masked at each edge, a complete record masks nothing, a saturated short
    /// masks the whole window. Non-deep records: `cut_mask_of_records_that_fit_one_slot`.
    #[test]
    fn cut_mask_keeps_only_written_points() {
        let k32 = Acq {
            tb: Tb::Us10,
            depth: Depth::K32,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        let k32p = Acq {
            tb: Tb::Ms1,
            depth: Depth::K32,
            ch_on: [true, true],
            mode: AcqMode::Peak,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        let k64 = Acq {
            tb: Tb::Us10,
            depth: Depth::K64,
            ch_on: [true, false],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        assert!(k32p.derive().peak_active() && Fmt::of(&k32p) == Fmt::Peak, "{k32p:?}");
        assert_eq!((Fmt::of(&k32), Fmt::of(&k64)), (Fmt::Dual, Fmt::Single));
        let mut cases = 0;
        for a in [k32, k32p, k64] {
            assert!(a.derive().deep(), "{a:?}");
            let depth = i64::from(a.depth.samples());
            let dom = i64::from(a.derive().sample_dom());
            let cap = (depth / dom) as u16; // elements of a full deep record
            // elements from the trigger to the nominal end
            let post = (depth - i64::from(a.derive().trig_sample)) / dom;
            let (lo_ps, hi_ps) = Window::h_range_ps(&a);
            for w in [Window::of(&a), Window::at(&a, lo_ps), Window::at(&a, hi_ps)] {
                assert_eq!(
                    w.cut_mask(samples_until(&a, cap, 0)),
                    (0, 0),
                    "complete record {a:?} {w:?}"
                );
                let n = u32::from(w.win_len);
                let span = i64::from(w.span());
                // window point j covers the samples [s0(j), s1(j))
                let s0 = |j: u32| i64::from(w.first()) + (i64::from(j) * span) / i64::from(n);
                let s1 = |j: u32| {
                    i64::from(w.first())
                        + ((i64::from(j) + 1) * span + i64::from(n) - 1) / i64::from(n)
                };
                for short in [0u16, (post / 2) as u16, 0xFFFF] {
                    for len in [cap, cap / 2, 1000, 1, 0] {
                        let (head, tail) = w.cut_mask(samples_until(&a, len, short));
                        let ctx =
                            std::format!("{a:?} {w:?} len {len} short {short} -> ({head}, {tail})");
                        assert!(head + tail <= n, "{ctx}");
                        let hi = depth - dom * i64::from(short);
                        let lo = hi - dom * i64::from(len);
                        for j in head..n - tail {
                            assert!(s0(j) >= lo && s1(j) <= hi, "{ctx}: point {j} stale");
                        }
                        if head > 1 {
                            assert!(s0(head - 2) < lo, "{ctx}: head too wide");
                        }
                        if tail > 1 {
                            assert!(s1(n - tail + 1) > hi, "{ctx}: tail too wide");
                        }
                        if short == 0xFFFF || len == 0 {
                            assert_eq!(head + tail, n, "{ctx}: nothing written in the window");
                        }
                        cases += 1;
                    }
                }
            }
        }
        assert_eq!(cases, 3 * 3 * 3 * 5);
    }

    /// The records that fit one slot, never deep: S16K DUAL, S16K PEAK, S16K SINGLE, K32 SINGLE;
    /// the HDS2202 has no SINGLE record.
    fn slot_fit_acqs() -> Vec<Acq> {
        let single = |depth| {
            Tb::ALL
                .into_iter()
                .map(|tb| Acq {
                    tb,
                    depth,
                    ch_on: [true, false],
                    mode: AcqMode::Sample,
                    split: 0,
                    seg_choice: 0,
                    lp: 0,
                })
                .find(|a| a.derive().regs.interleave)
        };
        let s16p = Acq {
            tb: Tb::Ms1,
            depth: Depth::S16K,
            ch_on: [true, true],
            mode: AcqMode::Peak,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        assert!(s16p.derive().peak_active(), "{s16p:?}");
        let s16d = Acq { tb: Tb::Us10, mode: AcqMode::Sample, ..s16p };
        let singles = [single(Depth::S16K), single(Depth::K32)];
        assert!(singles.iter().all(|s| s.is_some() != crate::is_hds2202()), "{singles:?}");
        [s16d, s16p].into_iter().chain(singles.into_iter().flatten()).collect()
    }

    /// `Partial::mask` of a K4 slot record reads no row and masks nothing.
    #[test]
    fn cut_mask_of_a_slot_record_is_empty() {
        let k4 = Acq {
            tb: Tb::Us10,
            depth: Depth::K4,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        let part =
            crate::setup::Partial::of(&k4, false, || unreachable!("a slot record reads no row"));
        assert_eq!(part.mask(&k4, &Window::of(&k4)), (0, 0), "slot record: no cut");
    }

    /// `Partial::mask` of the records that fit one slot (`slot_fit_acqs`): nothing masked but the
    /// points of an INTERP window outside the written samples. K32 SINGLE can be cut: its INTERP
    /// windows are checked against the points before the first and after the last written sample of
    /// triggered and untriggered records, with a head and a tail seen.
    #[test]
    fn cut_mask_of_records_that_fit_one_slot() {
        let (mut head_seen, mut tail_seen) = (0, 0);
        for a in slot_fit_acqs() {
            assert!(!a.derive().deep(), "{a:?}");
            let cap = (a.depth.samples() / a.derive().sample_dom()) as u16;
            let (lo_ps, hi_ps) = Window::h_range_ps(&a);
            for w in [Window::of(&a), Window::at(&a, lo_ps), Window::at(&a, hi_ps)] {
                // an INTERP window: the points before the sample `lo` or after the sample `hi - 1`,
                // with the trigger sample (win_start + half_span) at point win_len / 2
                let outside = |lo: i64, hi: i64| match w.mode {
                    Mode::Interp(r) => {
                        let r = i64::from(r);
                        let pos = |j: u32| {
                            i64::from(w.win_start) * r + i64::from(w.half_span()) * r + i64::from(j)
                                - i64::from(w.win_len) / 2
                        };
                        let n = u32::from(w.win_len);
                        let head = (0..n).filter(|&j| pos(j) < lo * r).count() as u32;
                        (head, (0..n).filter(|&j| pos(j) > (hi - 1) * r).count() as u32)
                    }
                    _ => (0, 0),
                };
                let whole = outside(0, i64::from(a.depth.samples()));
                if !a.may_be_cut() {
                    // `Partial::of` reads no row of a record that is always whole
                    let part = crate::setup::Partial::of(&a, false, || unreachable!("no read"));
                    assert_eq!(part.mask(&a, &w), whole, "{a:?} {w:?}: a record without a cut");
                    continue;
                }
                // the one record that fits its ring and can be cut (K32 SINGLE): the points outside
                // its written samples [lo, hi) are `outside`
                assert!(matches!(w.mode, Mode::Interp(_)), "{a:?} {w:?}");
                // records that start 3 samples inside the window, so that its head counts: a
                // triggered one around the trigger sample (centre window), an untriggered one that
                // ends at the record end (window at the end)
                let dom = i64::from(a.derive().sample_dom());
                let inside = i64::from(w.first()) + 3;
                let mut recs = vec![(cap, 0, cap / 2, true), (cap, cap / 4, cap / 2, true)];
                recs.extend([
                    (cap / 2, 0, cap / 2, true),
                    (1000, 100, cap / 2, true),
                    (1, 0, cap / 2, true),
                ]);
                let before = (i64::from(a.zero(false)) - inside) / dom;
                if (1..i64::from(cap)).contains(&before) {
                    recs.push((cap / 2, 0, before as u16, true));
                }
                let len = (i64::from(a.zero(true)) - inside) / dom;
                if (1..i64::from(cap)).contains(&len) {
                    recs.push((len as u16, 0, 0, false));
                }
                for (len, start, reference, triggered) in recs {
                    let rec = TakenRecord { len, start, reference, triggered };
                    let part = crate::setup::Partial::of(&a, false, || rec);
                    let (lo, hi) = rec.samples(&a);
                    let (lo, hi) =
                        (i64::from(lo.max(0)), i64::from(hi.min(a.depth.samples() as i32)));
                    let m = part.mask(&a, &w);
                    (head_seen, tail_seen) =
                        (head_seen + usize::from(m.0 > 0), tail_seen + usize::from(m.1 > 0));
                    assert_eq!(
                        m,
                        outside(lo, hi),
                        "{a:?} {w:?} len {len} start {start} ref {reference} {triggered}: [{lo},{hi})"
                    );
                }
            }
        }
        // the HDS2202 has no K32 SINGLE: every record here is whole
        assert!(
            crate::is_hds2202() || head_seen >= 3 && tail_seen >= 8,
            "cut records seen: head {head_seen}, tail {tail_seen}"
        );
    }

    /// Screen read-out mapping of `screen_cut`: every screen point of a masked window point is left
    /// out; all masked = all points.
    #[test]
    fn screen_cut_leaves_out_every_masked_point() {
        let k32 = Acq {
            tb: Tb::Us10,
            depth: Depth::K32,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        let w = Window::of(&k32);
        // written part = the middle half of the window
        let span = w.span() as i32;
        let short = ((k32.depth.samples() as i32 - w.first() - 3 * span / 4)
            / k32.derive().sample_dom() as i32) as u16;
        let len = ((span / 2) / k32.derive().sample_dom() as i32) as u16;
        let (h, t) = w.cut_mask(samples_until(&k32, len, short));
        let (sh, st) = w.screen_cut(samples_until(&k32, len, short), SCREEN_POINTS);
        let n = w.win_len as usize;
        assert!(h > 0 && t > 0 && sh + st <= SCREEN_POINTS, "{h} {t} {sh} {st}");
        for k in 0..SCREEN_POINTS {
            let j = k * n / SCREEN_POINTS;
            if j < h as usize || j >= n - t as usize {
                assert!(
                    k < sh || k >= SCREEN_POINTS - st,
                    "screen point {k} of masked window point {j} emitted"
                );
            }
        }
        let (fh, ft) = w.screen_cut(samples_until(&k32, 0, 0xFFFF), SCREEN_POINTS);
        assert_eq!(fh + ft, SCREEN_POINTS);
    }

    /// The points of a PASS or ZIP window that read a sample before `written_from`, counted point
    /// by point: both points of a ZIP pair read the whole group of the pair.
    fn points_reading_before(w: &Window, written_from: i64) -> u32 {
        let (group, points) = match w.mode {
            Mode::Pass => (1, 1),
            Mode::Zip(z) => (i64::from(z), 2),
            Mode::Interp(_) => panic!("{w:?}"),
        };
        let first_read = |j: i64| i64::from(w.first()) + j / points * group;
        (0..i64::from(w.win_len)).filter(|&j| first_read(j) < written_from).count() as u32
    }

    /// A roll record that is not full, in every ZIP window (running, and held at the centre and
    /// both ends of the pan range): a (max, min) pair counts as missing with one stale sample in
    /// its group, and the screen read-out leaves out whole pairs, no more than those that map to a
    /// missing point.
    #[test]
    fn roll_miss_zip_leaves_out_whole_pairs() {
        let (mut seen, mut one_half_stale) = (0, 0);
        for tb in Tb::ALL.into_iter().skip(crate::acq::ROLL_FROM_TB.index()) {
            for (depth, ch_on, mode) in Depth::ALL.into_iter().flat_map(|d| {
                [
                    (d, [true, true], AcqMode::Sample),
                    (d, [true, false], AcqMode::Sample),
                    (d, [true, true], AcqMode::Peak),
                ]
            }) {
                let a = Acq { tb, depth, ch_on, mode, split: 0, seg_choice: 0, lp: 0 };
                let Mode::Zip(z) = Window::of(&a).mode else { continue };
                if !a.roll(crate::acq::Sweep::Auto, false) {
                    continue;
                }
                let (lo_ps, hi_ps) = Window::h_range_ps(&a);
                let held = [0, lo_ps, hi_ps].map(|h| Window::at(&a, h));
                let samples = depth.samples();
                let cap = samples / a.derive().sample_dom();
                for w in [Window::roll(&a)].into_iter().chain(held) {
                    for take_len in (0..=cap).step_by((cap / 61) as usize | 1).chain([cap]) {
                        let take_len = take_len as u16;
                        let written_from = i64::from(samples - a.roll_filled(take_len));
                        let ctx = std::format!("{a:?} {w:?} take_len {take_len}");
                        let miss = w.roll_miss(&a, take_len);
                        assert_eq!(miss, points_reading_before(&w, written_from), "{ctx}");
                        let stale = written_from - i64::from(w.first());
                        if stale > 0 && stale < i64::from(w.span()) {
                            let rest = stale % i64::from(z);
                            one_half_stale += u32::from(rest > 0 && 2 * rest <= i64::from(z));
                        }
                        let skip = w.screen_skip(&a, take_len, SCREEN_POINTS);
                        assert_eq!(skip % 2, 0, "{ctx}: screen skip {skip}");
                        let missing =
                            |k: usize| k * w.win_len as usize / SCREEN_POINTS < miss as usize;
                        for k in (0..SCREEN_POINTS).step_by(2) {
                            assert_eq!(k < skip, missing(k) || missing(k + 1), "{ctx}: point {k}");
                        }
                        seen += 1;
                    }
                }
            }
        }
        assert!(seen > 1000 && one_half_stale > 100, "{seen} {one_half_stale}");
    }

    /// Deep-depth roll at K32, `roll_miss` in u32 for take_len 0, 100, 32768 and 0xFFFF (saturated,
    /// above the depth).
    #[test]
    fn roll_miss_of_a_32k_record_saturates_at_the_depth() {
        let a = Acq {
            tb: crate::acq::ROLL_FROM_TB,
            depth: Depth::K32,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        assert!(a.roll(crate::acq::Sweep::Auto, false));
        let w = Window::roll(&a);
        assert_eq!(w.first() as u32 + w.span(), 32768, "{w:?}");
        assert_eq!(w.roll_miss(&a, 0), u32::from(w.win_len));
        assert_eq!(w.roll_miss(&a, 100), points_reading_before(&w, 32768 - 100));
        assert_eq!(w.roll_miss(&a, 32768u32 as u16), 0); // 0x8000 = the whole K32 record written
        assert_eq!(w.roll_miss(&a, 0xFFFF), 0);
    }

    /// Deep-depth roll at K64 (packed SINGLE, interleave 1 at every timebase): domain 2, filled =
    /// min(2 x take_len, 65536); the whole record (take_len 32768 elements) leaves nothing missing.
    #[test]
    fn roll_miss_of_a_whole_64k_record_is_nothing() {
        let a = Acq {
            tb: crate::acq::ROLL_FROM_TB,
            depth: Depth::K64,
            ch_on: [false, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        assert!(
            a.roll(crate::acq::Sweep::Auto, false)
                && a.derive().regs.interleave
                && a.derive().regs.sample_div > 1
        );
        let w = Window::roll(&a);
        assert_eq!(w.first() as u32 + w.span(), 65536, "{w:?}");
        assert_eq!(w.roll_miss(&a, 0), u32::from(w.win_len));
        // 100 elements = 200 samples
        assert_eq!(w.roll_miss(&a, 100), points_reading_before(&w, 65536 - 200));
        assert_eq!(w.roll_miss(&a, 32768u32 as u16), 0);
        assert_eq!(w.roll_miss(&a, 0xFFFF), 0);
    }

    /// A cut ZIP record's window points are masked in whole (max, min) pairs.
    /// Over `zip_cut_cases` (K32 DUAL / PEAK, K64 SINGLE, every ZIP timebase, windows centred and
    /// at both h_pos ends, odd / half / saturated take_short): every window point `cut_mask` keeps
    /// reads a bin [first + p x zip, first + (p + 1) x zip) inside the written samples (tested
    /// against the bin, not against `cut_mask`), head and tail are even, and so are the screen
    /// counts of `screen_cut` for the 600 screen points, whose kept points read written bins too. A
    /// lone max whose min half was never written fails here.
    #[test]
    fn cut_mask_zip_masks_whole_pairs() {
        let (mut cases, mut cut_win_not_600, mut odd_short) = (0, 0, 0);
        for c in zip_cut_cases::all() {
            let n = c.win.win_len as usize;
            let (head, tail) = c.win.cut_mask(samples_until(&c.acq, c.take_len, c.take_short));
            let ctx = std::format!(
                "{:?} {:?} len {} short {} -> ({head}, {tail})",
                c.acq,
                c.win,
                c.take_len,
                c.take_short
            );
            assert!(head as usize + tail as usize <= n, "{ctx}");
            assert!(head % 2 == 0 && tail % 2 == 0, "{ctx}: odd count (whole pairs only)");
            for j in head as usize..n - tail as usize {
                assert!(
                    c.point_written(j),
                    "{ctx}: point {j} reads bin {:?} outside {:?}",
                    c.pair_bin(j),
                    c.written
                );
            }
            // nothing more than the stale pairs is masked: the pair just inside each edge reads a
            // written bin
            if head >= 2 {
                assert!(!c.point_written(head as usize - 2), "{ctx}: head too wide");
            }
            if tail >= 2 {
                assert!(!c.point_written(n - tail as usize + 1), "{ctx}: tail too wide");
            }
            let (sh, st) =
                c.win.screen_cut(samples_until(&c.acq, c.take_len, c.take_short), SCREEN_POINTS);
            assert!(
                sh % 2 == 0 && st % 2 == 0 && sh + st <= SCREEN_POINTS,
                "{ctx}: screen ({sh}, {st}) odd"
            );
            for k in sh..SCREEN_POINTS - st {
                assert!(
                    c.point_written(k * n / SCREEN_POINTS),
                    "{ctx}: screen point {k} reads a stale bin"
                );
            }
            cases += 1;
            cut_win_not_600 += u32::from(n != 600 && (head, tail) != (0, 0));
            odd_short += u32::from(c.take_short % 2 == 1 && c.take_short != 0xFFFF);
        }
        assert!(
            cases > 1000 && cut_win_not_600 > 0 && odd_short > 0,
            "{cases} {cut_win_not_600} {odd_short}"
        );
    }

    /// A stopped record looked at closer: every allowed time base shows 12 of its divisions, stays
    /// inside the record at both ends of the pan range and keeps the trigger at the centre. Else
    /// the picture has a wrong period or shows samples of another part of the ring.
    #[test]
    fn a_closer_view_spans_its_own_time_inside_the_record() {
        let mut views = 0;
        for tb in Tb::ALL.into_iter().filter(|tb| *tb < crate::acq::ROLL_FROM_TB) {
            for (depth, ch_on, mode) in [
                (Depth::K32, [true, true], AcqMode::Sample),
                (Depth::K32, [true, true], AcqMode::Peak),
                (Depth::K64, [true, false], AcqMode::Sample),
                (Depth::K8, [true, true], AcqMode::Sample),
            ] {
                let acq = Acq { tb, depth, ch_on, mode, split: 0, seg_choice: 0, lp: 0 };
                let d = acq.derive();
                assert!(Window::view_fits(&acq, tb) && !Window::view_fits(&acq, tb.slower(1)));
                assert_eq!(Window::viewed(&acq, tb, 0), Window::of(&acq));
                for view in Tb::ALL.into_iter().filter(|v| *v < tb && Window::view_fits(&acq, *v)) {
                    let (lo, hi) = Window::pan_range_ps(&acq, view);
                    for h in [lo, 0, hi] {
                        let w = Window::viewed(&acq, view, h);
                        let end = w.first() + w.span() as i32;
                        assert!(w.first() >= 0 && end <= depth.samples() as i32, "{acq:?} {w:?}");
                        assert!(w.win_len <= WIN_MAX, "{acq:?} {view:?} {w:?}");
                    }
                    let w = Window::viewed(&acq, view, 0);
                    let (zip, interp) = w.ratios();
                    let points = u64::from(w.win_len) / if zip > 1 { 2 } else { 1 };
                    let point_ps = d.sample_ps() * u64::from(zip) / u64::from(interp);
                    assert!(
                        (points * point_ps).abs_diff(screen_ps(view)) <= point_ps,
                        "{acq:?} {view:?} {w:?}"
                    );
                    assert!((w.first() + w.half_span() as i32 - d.trig_sample).abs() <= 1);
                    assert!(interp <= INTERP_MAX && (!d.peak_active() || zip > 1));
                    views += 1;
                }
            }
        }
        assert!(views > 500, "{views}");
        // 32K at 2 ms/div: 1.25 MSa/s, so 10 us/div is 12.5 samples per division
        let deep = Acq {
            tb: Tb::Ms2,
            depth: Depth::K32,
            ch_on: [true; 2],
            ..crate::setup::Setup::default().acq()
        };
        assert_eq!(Window::viewed(&deep, Tb::Us10, 0).mode, Mode::Interp(2));
        assert!(Window::view_fits(&deep, Tb::Us1) && !Window::view_fits(&deep, Tb::Ns500));
    }
}

#[cfg(any(test, feature = "test-support"))]
pub mod zip_cut_cases;
