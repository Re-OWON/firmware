//! The MCU's own trace spans of the display window, compared with the composite read-back of the FPGA (the "spans"
//! shadow check). Model = the FPGA render (docs/38-render, task model
//! of the render testbench), streamed: one `push` per FIFO pop, no sample buffer (RAM: only the spans
//! themselves, 2 x 300 x 2 bytes).
//!
//! Per point n of the window (n = 0 .. npts-1): y = clamp(((s + off) * scale >>> 10) + pos, -100 .. 99) (ChanY::y).
//! Columns x0 ..= x1, Bresenham: acc += ncol per point, the point closes its column when acc + ncol >= npts
//! (npts >= ncol: point n lies in column x0 + floor(n * ncol / npts); npts < ncol: one column per point, the rest
//! empty). A column's span = min .. max of its points, plus by style:
//!  - Vectors (vectors, not ZIP): the previous point, when it is drawn (n > miss);
//!  - Join (dots, not ZIP): a closed column waits for the first point of the next column and includes it; the last
//!    column is written alone (the RTL's flush clock);
//!  - Zip: min .. max only (as the stock simulation shows).
//! Roll (`miss` > 0): window points n < miss are not written yet: a column closed by such a point stays empty, and
//! they never join a span.
//! Upload (`upload`): interface v3 has no FPGA render; the compositor shows the spans the MCU writes
//! into its span port (docs/46 rows 0x68-0x6A, fpga/hds307s/compose.py 'live spans').

use crate::window::{ChanY, Mode};

/// The one owner of span lane 1 (the compositor's second live lane). Choosing one
/// switches the previous one off with a note line (ui::menu `Act::Lane1` note); CH2 stays acquired, triggered and
/// measured while another owner shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaneOwner {
    Ch2,
    Fft,
    Math,
    /// The first chosen measurement's trend (hold::Hold::draw_trend).
    Trend,
}

impl LaneOwner {
    /// The owner of lane 1 from the two switches the menu keeps exclusive (FFT view on, Math op index != 0); both on
    /// (a console FFT command while Math is on) = the FFT view, which replaces lane 1 last (fpgamap::shadow `finished`).
    pub const fn of(fft_on: bool, math: u8) -> LaneOwner {
        if fft_on {
            LaneOwner::Fft
        } else if math != 0 {
            LaneOwner::Math
        } else {
            LaneOwner::Ch2
        }
    }
}

/// Span table entries per channel = the plot columns (window::COLS; the compositor's span port has columns 0..299).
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

/// Undrawn column: the RTL's clear word 0x807F (top -128, bottom 127).
pub const EMPTY: Span = Span { top: -128, bottom: 127 };

impl Span {
    pub fn is_empty(&self) -> bool {
        *self == EMPTY
    }

    /// The span port word (docs/46 0x69): {top [15:8], bottom [7:0]}, both signed bytes as the compositor compares
    /// them (compose.py stage 3); EMPTY -> EMPTY_WORD.
    pub const fn port_word(self) -> u16 {
        ((self.top as u8 as u16) << 8) | self.bottom as u8 as u16
    }
}

/// The span port word of an undrawn column (EMPTY: top -128, bottom 127), also the compositor's power-up content.
pub const EMPTY_WORD: u16 = EMPTY.port_word();

/// Both lanes of one trace frame (lane 0 = CH1, lane 1 = CH2).
pub type Frame = [[Span; SPAN_COLS]; 2];

impl ChanY {
    /// Screen row of sample code `s` (docs/38-render y pipeline; `>>` on i32 = the RTL's arithmetic >>> 10).
    pub fn y(&self, s: i8) -> i8 {
        let v = (((s as i32 + self.off as i32) * self.scale as i32) >> 10) + self.pos as i32;
        v.clamp(Y_BOTTOM, Y_TOP) as i8
    }
}

/// How a column's span reaches beyond its own points (as the FPGA render).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Vectors,
    Join,
    Zip,
}

impl Style {
    /// Trace style register (TRACE_STYLE 1 = vectors) and the window mode (ZIP overrides both).
    pub fn of(vectors: bool, mode: Mode) -> Style {
        match (mode, vectors) {
            (Mode::Zip(_), _) => Style::Zip,
            (_, true) => Style::Vectors,
            (_, false) => Style::Join,
        }
    }
}

/// One channel's span builder over one display window. `push` every window point in order, then `finish`.
pub struct ColumnSpans<'a> {
    out: &'a mut [Span; SPAN_COLS],
    y: ChanY,
    style: Style,
    ncol: u32,
    npts: u32,
    miss: u32,
    /// first point after the drawn part (npts - tail, `tail`: a cut deep record's unwritten points)
    end: u32,
    acc: u32,
    col: usize,
    n: u32,
    top: i8,
    bottom: i8,
    open: bool,
    y_prev: i8,
    pend: Option<(usize, Span)>,
}

/// The binning position of a `ColumnSpans` after the points pushed so far (`pos`; `kept` + `at` continue there): a
/// window drawn over several calls (fpgamap spans::display_math_piece, a Math display read in plan steps).
/// 14 B (kept in the shadow run, fw AcqState): the window's fixed parts are the caller's (the same `kept` arguments),
/// `npts` <= u16::MAX, a pending (Join) column is the one before `col`.
#[derive(Clone, Copy, Debug)]
pub struct ColumnPos {
    acc: u16,
    n: u16,
    col: u16,
    top: i8,
    bottom: i8,
    y_prev: i8,
    open: bool,
    pend: Option<Span>,
}

impl<'a> ColumnSpans<'a> {
    /// `out` is cleared to EMPTY; columns x0 ..= x1 (x1 < SPAN_COLS); `npts` = window points (win_len);
    /// `miss` = leading points not written yet (roll), 0 otherwise.
    pub fn new(out: &'a mut [Span; SPAN_COLS], y: ChanY, style: Style, x0: u16, x1: u16, npts: u32, miss: u32) -> Self {
        out.fill(EMPTY);
        Self::kept(out, y, style, x0, x1, npts, miss)
    }

    /// `new` with `out` kept as it is: the window's later part (`at` the `pos` of its earlier part).
    pub fn kept(out: &'a mut [Span; SPAN_COLS], y: ChanY, style: Style, x0: u16, x1: u16, npts: u32, miss: u32) -> Self {
        let x1 = (x1 as usize).min(SPAN_COLS - 1);
        let x0 = (x0 as usize).min(x1);
        ColumnSpans {
            out,
            y,
            style,
            ncol: (x1 - x0 + 1) as u32,
            npts,
            miss,
            end: npts,
            acc: 0,
            col: x0,
            n: 0,
            top: 0,
            bottom: 0,
            open: false,
            y_prev: 0,
            pend: None,
        }
    }

    /// The last `tail` points are not drawn either (a cut deep record's points after its written part,
    /// `Window::cut_mask`); a column that holds one of them stays empty, and no drawn column reaches into them.
    pub fn tail(mut self, tail: u32) -> Self {
        self.end = self.npts.saturating_sub(tail);
        self
    }

    /// The leading and trailing points not drawn (`new` `miss`, `tail`), known only after the lane was begun; before the
    /// first `push`.
    pub fn set_mask(&mut self, (miss, tail): (u32, u32)) {
        debug_assert!(self.n == 0);
        (self.miss, self.end) = (miss, self.npts.saturating_sub(tail));
    }

    /// The position after the points pushed so far (a window of <= u16::MAX points).
    pub fn pos(&self) -> ColumnPos {
        debug_assert!(self.npts <= u16::MAX as u32 && self.pend.is_none_or(|(c, _)| c + 1 == self.col), "{} {:?}", self.npts, self.pend);
        ColumnPos {
            acc: self.acc as u16,
            n: self.n as u16,
            col: self.col as u16,
            top: self.top,
            bottom: self.bottom,
            y_prev: self.y_prev,
            open: self.open,
            pend: self.pend.map(|(_, s)| s),
        }
    }

    /// Continues at `pos` (`pos` of the same window's earlier part; after `kept` + `tail` with its arguments).
    pub fn at(mut self, pos: ColumnPos) -> Self {
        (self.acc, self.n, self.col) = (pos.acc as u32, pos.n as u32, pos.col as usize);
        (self.top, self.bottom, self.y_prev, self.open) = (pos.top, pos.bottom, pos.y_prev, pos.open);
        self.pend = pos.pend.map(|s| (self.col.wrapping_sub(1), s));
        self
    }

    fn write(&mut self, col: usize, s: Span) {
        if col < SPAN_COLS {
            self.out[col] = s;
        }
    }

    /// Next window point (sample code as popped). Points beyond `npts` are ignored (the RTL's points_left).
    pub fn push(&mut self, code: i8) {
        self.push_inline(code)
    }

    /// `push` inlined into the caller (fpgamap spans::display_math draws 2-3 lanes per popped index;
    /// the call frame of `push` was ~20 of its ~65 cycles). Other callers use `push` (one copy in the flash).
    #[inline(always)]
    pub fn push_inline(&mut self, code: i8) {
        if self.n >= self.npts {
            return;
        }
        let y = self.y.y(code);
        let drawn = self.n >= self.miss && self.n < self.end;
        // Join: the pending column takes this point (the first of the next column; not an undrawn tail point) and is
        // written.
        if let Some((col, mut s)) = self.pend.take() {
            if drawn {
                s.top = s.top.max(y);
                s.bottom = s.bottom.min(y);
            }
            self.write(col, s);
        }
        if self.open {
            self.top = self.top.max(y);
            self.bottom = self.bottom.min(y);
        } else {
            self.top = y;
            self.bottom = y;
            if self.style == Style::Vectors && self.n > self.miss {
                self.top = self.top.max(self.y_prev);
                self.bottom = self.bottom.min(self.y_prev);
            }
        }
        self.y_prev = y;
        if self.acc + self.ncol >= self.npts {
            let s = Span { top: self.top, bottom: self.bottom };
            if !drawn {
                // unwritten (roll): the column stays empty
            } else if self.style == Style::Join {
                self.pend = Some((self.col, s));
            } else {
                self.write(self.col, s);
            }
            self.acc = self.acc + self.ncol - self.npts;
            self.col += 1;
            self.open = false;
        } else {
            self.acc += self.ncol;
            self.open = drawn;
        }
        self.n += 1;
    }

    /// End of the window: a pending (Join) last column is written alone.
    pub fn finish(mut self) {
        if let Some((col, s)) = self.pend.take() {
            self.write(col, s);
        }
    }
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

    fn run(c: &[i8], y: ChanY, style: Style, x0: u16, x1: u16, miss: u32) -> [Span; SPAN_COLS] {
        let mut out = [Span { top: 1, bottom: 1 }; SPAN_COLS];
        let mut s = ColumnSpans::new(&mut out, y, style, x0, x1, c.len() as u32, miss);
        for &v in c {
            s.push(v);
        }
        s.finish();
        out
    }

    /// Independent reference: column of point n by the closed form, then the style rule as set algebra.
    fn reference(c: &[i8], y: ChanY, style: Style, x0: usize, x1: usize, miss: usize) -> [Span; SPAN_COLS] {
        let (npts, ncol) = (c.len(), x1 - x0 + 1);
        let col_of = |n: usize| if npts >= ncol { n * ncol / npts } else { n };
        let ys: Vec<i32> = c.iter().map(|&v| y.y(v) as i32).collect();
        let mut out = [EMPTY; SPAN_COLS];
        let last_col = col_of(npts - 1);
        for k in 0..=last_col {
            let pts: Vec<usize> = (0..npts).filter(|&n| col_of(n) == k).collect();
            let closing = *pts.last().unwrap();
            if closing < miss {
                continue;
            }
            let mut set: Vec<usize> = pts.iter().copied().filter(|&n| n >= miss).collect();
            let first = set[0];
            match style {
                Style::Vectors if first > miss => set.push(first - 1),
                Style::Join if k < last_col => set.push(closing + 1),
                _ => {}
            }
            let top = set.iter().map(|&n| ys[n]).max().unwrap();
            let bottom = set.iter().map(|&n| ys[n]).min().unwrap();
            out[x0 + k] = Span { top: top as i8, bottom: bottom as i8 };
        }
        out
    }

    const STYLES: [Style; 3] = [Style::Vectors, Style::Join, Style::Zip];

    #[test]
    fn y_mapping_clamps_and_scales() {
        let one = ChanY::default();
        assert_eq!((one.y(0), one.y(99), one.y(100), one.y(-100), one.y(-101)), (0, 99, 99, -100, -100));
        let half = ChanY { off: 4, scale: 0x200, pos: -10 };
        // (-7 + 4) * 512 >> 10 = -1.5 -> -2 (arithmetic shift floors), + pos
        assert_eq!((half.y(-7), half.y(10), half.y(127), half.y(-128)), (-12, -3, 55, -72));
        let big = ChanY { off: 0, scale: 0x400, pos: 90 };
        assert_eq!((big.y(20), big.y(-128)), (99, -38));
    }

    #[test]
    fn spans_match_reference_all_styles() {
        let y = ChanY { off: -3, scale: 0x300, pos: 5 };
        // npts >= ncol (PASS / ZIP, columns of several points) and npts < ncol (INTERP-like, one point per column)
        for &(npts, x0, x1) in &[(600, 0, 299), (300, 0, 299), (1000, 10, 109), (301, 0, 299), (450, 5, 299), (100, 0, 299), (7, 3, 9)] {
            let c = codes(npts, npts as u32 + x0 as u32);
            for &st in &STYLES {
                assert_eq!(run(&c, y, st, x0, x1, 0), reference(&c, y, st, x0 as usize, x1 as usize, 0), "{npts} {x0} {x1} {st:?}");
            }
        }
    }

    #[test]
    fn roll_leading_points_draw_nothing() {
        let y = ChanY::default();
        for &(npts, miss) in &[(600, 210), (600, 1), (600, 2), (300, 150), (1000, 999), (100, 40)] {
            let c = codes(npts, miss);
            for &st in &STYLES {
                let got = run(&c, y, st, 0, 299, miss);
                assert_eq!(got, reference(&c, y, st, 0, 299, miss as usize), "{npts} miss {miss} {st:?}");
            }
        }
    }

    #[test]
    fn columns_outside_window_stay_empty() {
        let c = codes(500, 9);
        let got = run(&c, ChanY::default(), Style::Vectors, 40, 239, 0);
        assert!(got[..40].iter().chain(got[240..].iter()).all(Span::is_empty));
        assert!(got[40..240].iter().all(|s| !s.is_empty() && s.top >= s.bottom));
        // no points (channel off / empty window): all empty
        assert!(run(&[], ChanY::default(), Style::Join, 0, 299, 0).iter().all(Span::is_empty));
    }

    #[test]
    fn styles_on_a_step() {
        // 2 points per column, a step 0 -> 50 between column 1 and 2 (points 3 -> 4)
        let c: Vec<i8> = (0..8).map(|n| if n < 4 { 0 } else { 50 }).collect();
        let span = |st| run(&c, ChanY::default(), st, 0, 3, 0);
        let s = |top, bottom| Span { top, bottom };
        // vectors: column 2 reaches back to point 3; join: column 1 reaches forward to point 4; zip: neither
        assert_eq!(span(Style::Vectors)[..4], [s(0, 0), s(0, 0), s(50, 0), s(50, 50)]);
        assert_eq!(span(Style::Join)[..4], [s(0, 0), s(50, 0), s(50, 50), s(50, 50)]);
        assert_eq!(span(Style::Zip)[..4], [s(0, 0), s(0, 0), s(50, 50), s(50, 50)]);
    }

    #[test]
    fn extra_points_ignored() {
        let c = codes(300, 4);
        let mut out = [EMPTY; SPAN_COLS];
        let mut s = ColumnSpans::new(&mut out, ChanY::default(), Style::Join, 0, 299, 200, 0);
        for &v in &c {
            s.push(v);
        }
        s.finish();
        assert_eq!(out, run(&c[..200], ChanY::default(), Style::Join, 0, 299, 0));
    }

    #[test]
    fn style_table() {
        assert_eq!(Style::of(true, Mode::Zip(8)), Style::Zip);
        assert_eq!(Style::of(false, Mode::Zip(8)), Style::Zip);
        assert_eq!((Style::of(true, Mode::Pass), Style::of(false, Mode::Interp(4))), (Style::Vectors, Style::Join));
    }
}
