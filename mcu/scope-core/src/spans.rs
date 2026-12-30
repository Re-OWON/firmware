//! The MCU's trace spans of the display window, streamed: one `push` per window point, without a
//! sample buffer. The compositor shows the spans the MCU writes into its span port.
//!
//! Point n of npts lies in column floor(n * SPAN_COLS / npts); with npts < SPAN_COLS each point has
//! its own column and the rest stays empty. A column's span runs from the lowest to the highest y
//! (`ChanY::y`) of its points and touches or overlaps the drawn column before it (`Style`). Points
//! n < `miss` (a roll has not written them yet) are not drawn: a column that closes with one stays
//! empty, and none joins a span.

use crate::window::{ChanY, Mode};

/// The one extra trace beside CH1. Choosing one switches the previous one off with a note line
/// (`UserSettings::take_lane1`; the FFT view of the Math stream goes with Math). CH2 stays
/// acquired, triggered and measured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaneOwner {
    /// No choice: lane 1 = CH2.
    Ch2,
    /// The FFT view, on lane 1 in place of CH2.
    Fft,
    /// On lane 2; lane 1 = CH2.
    Math,
    /// The first chosen measurement's trend (hold::Hold::draw_trend), on lane 2; lane 1 = CH2.
    Trend,
}

/// Span table entries per channel = the plot columns (window::COLS; the compositor's span port has
/// columns 0..299).
pub const SPAN_COLS: usize = crate::window::COLS as usize;

/// Screen rows: y = -100 (bottom) ..= 99 (top), 0 = the centre.
pub const Y_TOP: i32 = 99;

pub const Y_BOTTOM: i32 = -100;

/// One column's vertical extent (top >= bottom when drawn).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub top: i8,
    pub bottom: i8,
}

/// Undrawn column: the compositor's cleared word 0x807F (top -128, bottom 127; `EMPTY_WORD`).
pub const EMPTY: Span = Span { top: -128, bottom: 127 };

impl Span {
    /// No row is drawn: EMPTY or `hidden`.
    pub fn is_empty(&self) -> bool {
        self.top < self.bottom
    }

    /// This extent kept in its lane while another lane draws the column: its top is below its
    /// bottom, so the compositor finds no row in it. `kept` gives the extent back.
    pub fn hidden(self) -> Span {
        if self.is_empty() { self } else { Span { top: self.bottom - 1, bottom: self.top } }
    }

    /// This drawn extent below the row `cut`, `hidden` when none of it is.
    pub fn below(self, cut: i8) -> Span {
        if self.bottom >= cut { self.hidden() } else { Span { top: self.top.min(cut - 1), ..self } }
    }

    /// The extent of a `hidden` column, any other as it is.
    pub fn kept(self) -> Span {
        if self.is_empty() && self != EMPTY {
            Span { top: self.bottom, bottom: self.top + 1 }
        } else {
            self
        }
    }

    /// The whole extent of a column whose upper rows another lane draws as `tip`: that of a
    /// `hidden` one, or this one with the tip right above it. Any other column as it is.
    pub fn with_tip(self, tip: Span) -> Span {
        let whole = self.kept();
        if !tip.is_empty() && whole.top + 1 == tip.bottom {
            Span { top: tip.top, ..whole }
        } else {
            whole
        }
    }

    /// The span port word (reg 0x69): {top [15:8], bottom [7:0]}, both signed bytes as the
    /// compositor compares them; EMPTY -> EMPTY_WORD.
    pub const fn port_word(self) -> u16 {
        ((self.top as u8 as u16) << 8) | self.bottom as u8 as u16
    }

    /// This extent, reaching to the nearest row of `prev` when rows are free between the two.
    /// Both are drawn extents (`Y_BOTTOM..=Y_TOP`), so the row beside them fits an i8.
    #[inline(always)]
    fn joined(self, prev: Span) -> Span {
        if self.bottom > prev.top + 1 {
            Span { bottom: prev.top, ..self }
        } else if self.top < prev.bottom - 1 {
            Span { top: prev.bottom, ..self }
        } else {
            self
        }
    }
}

/// The span port word of an undrawn column (EMPTY: top -128, bottom 127), also the compositor's
/// power-up content.
pub const EMPTY_WORD: u16 = EMPTY.port_word();

/// Both lanes of one trace frame (lane 0 = CH1, lane 1 = CH2).
pub type Frame = [[Span; SPAN_COLS]; 2];

impl ChanY {
    /// Screen row of sample code `s` (`>>` on i32 = the RTL's arithmetic >>> 10).
    pub fn y(&self, s: i8) -> i8 {
        let v = (((i32::from(s) + i32::from(self.off)) * i32::from(self.scale)) >> 10)
            + i32::from(self.pos);
        v.clamp(Y_BOTTOM, Y_TOP) as i8
    }
}

/// How a column's span reaches beyond its own points to the drawn column before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// The previous point, when it is drawn.
    Vectors,
    /// The nearest row of the previous column's own points, only when rows are free between them:
    /// a column holds a (maximum, minimum) pair, and an edge between two pairs is in neither.
    Zip,
}

impl Style {
    pub fn of(mode: Mode) -> Style {
        match mode {
            Mode::Zip(_) => Style::Zip,
            Mode::Pass | Mode::Interp(_) => Style::Vectors,
        }
    }
}

/// One channel's span builder over one display window, all `SPAN_COLS` columns. `push` every window
/// point in order.
pub struct ColumnSpans<'a> {
    out: &'a mut [Span; SPAN_COLS],
    y: ChanY,
    style: Style,
    npts: u32,
    /// The drawn points: first, and first after them (`set_mask`).
    miss: u32,
    end: u32,
    pos: ColumnPos,
}

/// The binning position of a `ColumnSpans` after the points pushed so far (`pos`; `kept` continues
/// there): a window drawn over several calls (fpgamap spans::display_math_piece, a Math display
/// read in plan steps). 12 B, kept in the take run: 10 B of binning and the 2 B `prev`.
#[derive(Clone, Copy, Debug)]
pub struct ColumnPos {
    acc: u16,
    /// Points pushed.
    n: u16,
    col: u16,
    top: i8,
    bottom: i8,
    y_prev: i8,
    open: bool,
    /// The extent of the last drawn column's own points (`Style::Zip`); before the first one the
    /// whole screen, which leaves no free row to any column.
    prev: Span,
}
const _: () = assert!(size_of::<ColumnPos>() == 12);

impl ColumnPos {
    const START: ColumnPos = ColumnPos {
        acc: 0,
        n: 0,
        col: 0,
        top: 0,
        bottom: 0,
        y_prev: 0,
        open: false,
        prev: Span { top: Y_TOP as i8, bottom: Y_BOTTOM as i8 },
    };
}

impl<'a> ColumnSpans<'a> {
    /// `out` is cleared to EMPTY; `npts` = window points (win_len); `mask` = `set_mask`'s.
    pub fn new(
        out: &'a mut [Span; SPAN_COLS],
        y: ChanY,
        style: Style,
        npts: u16,
        mask: (u32, u32),
    ) -> Self {
        out.fill(EMPTY);
        Self::kept(out, y, style, npts, mask, ColumnPos::START)
    }

    /// The window's later part: `out` as the part before it left it, continued at that part's
    /// `pos`; the other arguments are those of that part.
    pub fn kept(
        out: &'a mut [Span; SPAN_COLS],
        y: ChanY,
        style: Style,
        npts: u16,
        mask: (u32, u32),
        pos: ColumnPos,
    ) -> Self {
        let mut spans = ColumnSpans { out, y, style, npts: u32::from(npts), miss: 0, end: 0, pos };
        spans.set_mask(mask);
        spans
    }

    /// The points that are not drawn (`Window::cut_mask`): `miss` leading ones (a roll has not
    /// written them yet) and `tail` trailing ones (a cut deep record's after its written part). A
    /// column that closes with one stays empty, and no drawn column reaches into them. Called when
    /// the mask is known only after the lane was begun, before the first `push`.
    pub fn set_mask(&mut self, (miss, tail): (u32, u32)) {
        (self.miss, self.end) = (miss, self.npts.saturating_sub(tail));
    }

    /// The position after the points pushed so far.
    pub fn pos(&self) -> ColumnPos {
        self.pos
    }

    fn write(&mut self, col: usize, s: Span) {
        if col < SPAN_COLS {
            self.out[col] = s;
        }
    }

    /// Next window point (sample code as popped). Points beyond `npts` are ignored (the window's
    /// end).
    pub fn push(&mut self, code: i8) {
        self.push_inline(code);
    }

    /// `push` inlined into the caller (fpgamap spans::display_math draws 2-3 lanes per popped
    /// index, so the call frame of `push` would cost a third of the work). Other callers use
    /// `push` (one copy in the flash).
    #[inline(always)]
    pub fn push_inline(&mut self, code: i8) {
        let n = u32::from(self.pos.n);
        if n >= self.npts {
            return;
        }
        let y = self.y.y(code);
        let drawn = n >= self.miss && n < self.end;
        let col = usize::from(self.pos.col);
        let p = &mut self.pos;
        if p.open {
            p.top = p.top.max(y);
            p.bottom = p.bottom.min(y);
        } else {
            (p.top, p.bottom) = (y, y);
            if self.style == Style::Vectors && n > self.miss {
                p.top = y.max(p.y_prev);
                p.bottom = y.min(p.y_prev);
            }
        }
        p.y_prev = y;
        p.n += 1;
        let acc = u32::from(p.acc) + SPAN_COLS as u32;
        if acc >= self.npts {
            p.acc = (acc - self.npts) as u16;
            p.col += 1;
            p.open = false;
            let mut s = Span { top: p.top, bottom: p.bottom };
            // unwritten (roll): the column stays empty
            if drawn {
                if self.style == Style::Zip {
                    s = s.joined(core::mem::replace(&mut p.prev, s));
                }
                self.write(col, s);
            }
        } else {
            p.acc = acc as u16;
            p.open = drawn;
        }
    }
}

/// Host tests: the trace of a ZIP window whose column k holds points of the extent `own[k]`
/// (EMPTY: not drawn), worked out row by row, without `ColumnSpans`.
#[cfg(any(test, feature = "test-support"))]
pub fn zip_joined(own: &[Span; SPAN_COLS]) -> [Span; SPAN_COLS] {
    core::array::from_fn(|k| {
        let s = own[k];
        let Some(p) = k.checked_sub(1).map(|j| own[j]).filter(|p| !p.is_empty() && !s.is_empty())
        else {
            return s;
        };
        let free = |row: i32| {
            let above = |s: Span| row > i32::from(s.top);
            let below = |s: Span| row < i32::from(s.bottom);
            above(p) && below(s) || above(s) && below(p)
        };
        if (Y_BOTTOM..=Y_TOP).any(free) {
            Span { top: s.top.max(p.bottom), bottom: s.bottom.min(p.top) }
        } else {
            s
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic codes spanning the whole i8 range (no rand crate in no_std).
    fn codes(n: usize, seed: u32) -> Vec<i8> {
        let mut x = seed.wrapping_mul(2654435761) | 1;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                (x >> 24) as u8 as i8
            })
            .collect()
    }

    fn run(c: &[i8], y: ChanY, style: Style, (miss, tail): (u32, u32)) -> [Span; SPAN_COLS] {
        let mut out = [Span { top: 1, bottom: 1 }; SPAN_COLS];
        let mut s = ColumnSpans::new(&mut out, y, style, c.len() as u16, (miss, tail));
        for &v in c {
            s.push(v);
        }
        out
    }

    /// Independent reference: column of point n by the closed form, then the style rule as set
    /// algebra.
    fn reference(
        c: &[i8],
        y: ChanY,
        style: Style,
        (miss, tail): (usize, usize),
    ) -> [Span; SPAN_COLS] {
        let (npts, ncol) = (c.len(), SPAN_COLS);
        let end = npts.saturating_sub(tail);
        let col_of = |n: usize| if npts >= ncol { n * ncol / npts } else { n };
        let ys: Vec<i32> = c.iter().map(|&v| i32::from(y.y(v))).collect();
        let mut out = [EMPTY; SPAN_COLS];
        for (k, column) in out.iter_mut().enumerate().take(col_of(npts - 1) + 1) {
            let pts: Vec<usize> = (0..npts).filter(|&n| col_of(n) == k).collect();
            let closing = *pts.last().unwrap();
            if closing < miss || closing >= end {
                continue;
            }
            let mut set: Vec<usize> =
                pts.iter().copied().filter(|&n| n >= miss && n < end).collect();
            let first = set[0];
            if style == Style::Vectors && first > miss {
                set.push(first - 1);
            }
            let top = set.iter().map(|&n| ys[n]).max().unwrap();
            let bottom = set.iter().map(|&n| ys[n]).min().unwrap();
            *column = Span { top: top as i8, bottom: bottom as i8 };
        }
        if style == Style::Zip { zip_joined(&out) } else { out }
    }

    const STYLES: [Style; 2] = [Style::Vectors, Style::Zip];

    #[test]
    fn y_mapping_clamps_and_scales() {
        let one = ChanY::default();
        assert_eq!(
            (one.y(0), one.y(99), one.y(100), one.y(-100), one.y(-101)),
            (0, 99, 99, -100, -100)
        );
        let half = ChanY { off: 4, scale: 0x200, pos: -10 };
        // (-7 + 4) * 512 >> 10 = -1.5 -> -2 (arithmetic shift floors), + pos
        assert_eq!((half.y(-7), half.y(10), half.y(127), half.y(-128)), (-12, -3, 55, -72));
        let big = ChanY { off: 0, scale: 0x400, pos: 90 };
        assert_eq!((big.y(20), big.y(-128)), (99, -38));
    }

    #[test]
    fn spans_match_reference_all_styles() {
        let y = ChanY { off: -3, scale: 0x300, pos: 5 };
        // npts >= ncol (PASS / ZIP, columns of several points) and npts < ncol (INTERP-like, one
        // point per column)
        for npts in [600, 300, 1000, 301, 450, 100, 7] {
            let c = codes(npts, npts as u32);
            for &st in &STYLES {
                assert_eq!(run(&c, y, st, (0, 0)), reference(&c, y, st, (0, 0)), "{npts} {st:?}");
            }
        }
    }

    #[test]
    fn roll_leading_points_draw_nothing() {
        let y = ChanY::default();
        for &(npts, miss) in &[(600, 210), (600, 1), (600, 2), (300, 150), (1000, 999), (100, 40)] {
            let c = codes(npts, miss);
            for &st in &STYLES {
                let got = run(&c, y, st, (miss, 0));
                assert_eq!(
                    got,
                    reference(&c, y, st, (miss as usize, 0)),
                    "{npts} miss {miss} {st:?}"
                );
            }
        }
    }

    /// The trailing points of a cut deep record are not drawn: a column that closes with one stays
    /// empty, and the drawn columns are those of the same window with the tail points absent. With
    /// a miss as well.
    #[test]
    fn tail_points_draw_nothing() {
        let y = ChanY { off: -3, scale: 0x300, pos: 5 };
        let cases: [(usize, u32, u32); 8] = [
            (600, 0, 1),
            (600, 0, 2),
            (600, 0, 211),
            (600, 0, 599),
            (300, 0, 100),
            (1000, 0, 3),
            (600, 100, 100),
            (100, 0, 40),
        ];
        for &(npts, miss, tail) in &cases {
            let c = codes(npts, tail);
            for &st in &STYLES {
                let got = run(&c, y, st, (miss, tail));
                assert_eq!(
                    got,
                    reference(&c, y, st, (miss as usize, tail as usize)),
                    "{npts} miss {miss} tail {tail} {st:?}"
                );
                let whole = run(&c, y, st, (miss, 0));
                assert_ne!(
                    got, whole,
                    "{npts} tail {tail} {st:?}: the tail must change the columns"
                );
                let drawn = got.iter().filter(|s| !s.is_empty()).count();
                assert!(
                    drawn < whole.iter().filter(|s| !s.is_empty()).count(),
                    "{npts} tail {tail}"
                );
            }
        }
    }

    #[test]
    fn columns_without_points_stay_empty() {
        let c = codes(200, 9);
        let got = run(&c, ChanY::default(), Style::Vectors, (0, 0));
        assert!(got[200..].iter().all(Span::is_empty));
        assert!(got[..200].iter().all(|s| !s.is_empty() && s.top >= s.bottom));
        // no points (channel off / empty window): all empty
        assert!(run(&[], ChanY::default(), Style::Vectors, (0, 0)).iter().all(Span::is_empty));
    }

    #[test]
    fn styles_on_a_step() {
        // 2 points per column, a step 0 -> 50 between column 1 and 2 (points 3 -> 4)
        let c: Vec<i8> = (0..600).map(|n| if n < 4 { 0 } else { 50 }).collect();
        let span = |st| run(&c, ChanY::default(), st, (0, 0));
        let s = |top, bottom| Span { top, bottom };
        // vectors: column 2 reaches back to point 3; zip: to the row of column 1
        assert_eq!(span(Style::Vectors)[..4], [s(0, 0), s(0, 0), s(50, 0), s(50, 50)]);
        assert_eq!(span(Style::Zip)[..4], [s(0, 0), s(0, 0), s(50, 0), s(50, 50)]);
    }

    #[test]
    fn extra_points_ignored() {
        let c = codes(300, 4);
        let mut out = [EMPTY; SPAN_COLS];
        let mut s = ColumnSpans::new(&mut out, ChanY::default(), Style::Vectors, 200, (0, 0));
        for &v in &c {
            s.push(v);
        }
        assert_eq!(out, run(&c[..200], ChanY::default(), Style::Vectors, (0, 0)));
    }

    #[test]
    fn style_table() {
        assert_eq!(
            [Mode::Zip(8), Mode::Pass, Mode::Interp(4)].map(Style::of),
            [Style::Zip, Style::Vectors, Style::Vectors]
        );
    }
}
