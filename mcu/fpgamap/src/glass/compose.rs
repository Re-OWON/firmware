//! The MCU's own model of the FPGA composite picture (no progress bar), used by FRAME? and the SHOT? compare;
//! the screenshot BMP itself comes from the FPGA read-back through 0x60-0x65 (5aa773521). Rules = fpga/hds307s/compose.py (graticule stage 0, layers stage 4 `picture`) and
//! docs/39-compose rows 'layers under the key', 'graticule', 'live spans':
//!
//! overlay code != key -> its palette colour; key -> XY dot > CH1 span (palette 2, 0xC2) > CH2 span (palette 3, 0xC3;
//! the FFT view is drawn in CH2) > REF > graticule > black.
//!
//! Graticule: frame cols 10/311 x rows 19..220 and rows 19/220 x cols 10..311 (0x4A69), 2-pixel frame ticks inside
//! at 5-pixel pitch (cols 15..305, rows 24..214); grid lines every 25 (cols 35..285, rows 44..194); dots mode (grid_solid
//! = 0) = palette 13 (0xCD) where a grid line meets a tick; solid mode = 0x2124 lines; centre axes 3 px wide
//! (cols 159..161 / rows 118..120) with tick dots in palette 13. Priority: frame (+ frame ticks) > axis tick / dot >
//! solid line.
//!
//! REF (8.x-REF): slot words as uploaded (crate::refwave), one colour for all slots (palette 12 = 0xB9F7, compose.py
//! REF_COLOUR), every column 0..299 (the fw uploads ref_first_n = 0, ref_last_n = 299), hit rule refwave::word_hit.
//! Not drawn here: the XY plane (fw sets XY_ON, crate::window::Render::write); the FPGA composes it under the overlay and its
//! screenshot read-back captures it (fpga/hds307s/compose.py:3-4,447), so a host re-render lacks it (TODO_later).

use crate::refwave::{self, SLOTS};
use crate::spans::{Span, SPAN_COLS};

use crate::glass::{code_rgb565, STOCK_PALETTE, WIDTH};

pub const FRAME_COLOUR: u16 = 0x4A69;
pub const GRID_COLOUR: u16 = 0x2124;
pub const BLACK: u16 = 0x0000;

const GRID_COL0: usize = 10; // grid / tick phase origin = the frame's top-left corner
const GRID_ROW0: usize = 19;
const FRAME_COLS: (usize, usize) = (10, 311);
const FRAME_ROWS: (usize, usize) = (19, 220);
const TICK_COLS: (usize, usize) = (15, 305);
const TICK_ROWS: (usize, usize) = (24, 214);
const LINE_COLS: (usize, usize) = (35, 285);
const LINE_ROWS: (usize, usize) = (44, 194);
const CENTRE_COL: usize = 160;
pub(crate) const CENTRE_ROW: usize = 119; // row 119 = trace y 0, +y up
pub(crate) const PLOT_COL0: usize = 11;
pub(crate) const PLOT_COLS: usize = 300;
pub(crate) const PLOT_ROWS: (usize, usize) = (19, 219);

fn within(v: usize, b: (usize, usize)) -> bool {
    b.0 <= v && v <= b.1
}

/// The graticule colour at screen pixel (x, y), None = no graticule there. `solid` = grid_solid (row 0x7C).
pub fn graticule(x: usize, y: usize, solid: bool) -> Option<u16> {
    let on_x5 = x >= GRID_COL0 && (x - GRID_COL0) % 5 == 0;
    let on_y5 = y >= GRID_ROW0 && (y - GRID_ROW0) % 5 == 0;
    let on_x25 = x >= GRID_COL0 && (x - GRID_COL0) % 25 == 0;
    let on_y25 = y >= GRID_ROW0 && (y - GRID_ROW0) % 25 == 0;
    let x_tick = within(x, TICK_COLS) && on_x5;
    let y_tick = within(y, TICK_ROWS) && on_y5;
    let on_frame = (x == FRAME_COLS.0 || x == FRAME_COLS.1) && within(y, FRAME_ROWS)
        || (y == FRAME_ROWS.0 || y == FRAME_ROWS.1) && within(x, FRAME_COLS);
    let frame_tick = x_tick
        && (within(y, (FRAME_ROWS.0 + 1, FRAME_ROWS.0 + 2)) || within(y, (FRAME_ROWS.1 - 2, FRAME_ROWS.1 - 1)))
        || y_tick && (within(x, (FRAME_COLS.0 + 1, FRAME_COLS.0 + 2)) || within(x, (FRAME_COLS.1 - 2, FRAME_COLS.1 - 1)));
    let v_line = within(x, LINE_COLS) && on_x25 && within(y, (FRAME_ROWS.0 + 1, FRAME_ROWS.1 - 1));
    let h_line = within(y, LINE_ROWS) && on_y25 && within(x, (FRAME_COLS.0 + 1, FRAME_COLS.1 - 1));
    let axis_tick = x_tick && within(y, (CENTRE_ROW - 1, CENTRE_ROW + 1))
        || y_tick && within(x, (CENTRE_COL - 1, CENTRE_COL + 1));
    let grid_dot = v_line && y_tick || h_line && x_tick;
    if on_frame || frame_tick {
        Some(FRAME_COLOUR)
    } else if axis_tick || !solid && grid_dot {
        Some(STOCK_PALETTE[13])
    } else if solid && (v_line || h_line) {
        Some(GRID_COLOUR)
    } else {
        None
    }
}

/// The REF layer colour (compose.py REF_COLOUR = palette 12).
pub const REF_COLOUR: u16 = STOCK_PALETTE[12];

/// The FPGA layers under the overlay key, as the fw set them.
pub struct Layers<'a> {
    /// The live spans per channel and plot column (fw/shadow Shadow::spans(); EMPTY = not drawn).
    pub spans: &'a [[Span; SPAN_COLS]; 2],
    /// The REF words per slot and plot column as uploaded (None = slot not shown; fw ref_io::ref_words_into_arena).
    pub refs: [Option<&'a [u16; refwave::COLS]>; SLOTS],
    /// Span lane 2 (caps span3; the FRAME? `S 3` lines): drawn under CH2, over REF, in palette register 10 (compose.py
    /// stage 4: hit3[2]); None = the image has no third lane (nothing drawn).
    pub lane2: Option<&'a [Span; SPAN_COLS]>,
    /// grid_solid, row 0x7C (solid grid lines); the fw never sets it (dots).
    pub grid_solid: bool,
}

/// No REF slot shown.
pub const NO_REFS: [Option<&'static [u16; refwave::COLS]>; SLOTS] = [None; SLOTS];

pub(crate) fn span_hit(s: &Span, trace_y: i32) -> bool {
    s.bottom as i32 <= trace_y && trace_y <= s.top as i32
}

impl Layers<'_> {
    /// The colour under the key at screen pixel (x, y).
    pub fn under(&self, x: usize, y: usize) -> u16 {
        if within(x, (PLOT_COL0, PLOT_COL0 + PLOT_COLS - 1)) && within(y, PLOT_ROWS) {
            let (c, trace_y) = (x - PLOT_COL0, CENTRE_ROW as i32 - y as i32);
            if span_hit(&self.spans[0][c], trace_y) {
                return STOCK_PALETTE[2];
            }
            if span_hit(&self.spans[1][c], trace_y) {
                return STOCK_PALETTE[3];
            }
            if self.lane2.is_some_and(|l| span_hit(&l[c], trace_y)) {
                return STOCK_PALETTE[10];
            }
            if self.refs.iter().flatten().any(|w| refwave::word_hit(w[c], trace_y)) {
                return REF_COLOUR;
            }
        }
        graticule(x, y, self.grid_solid).unwrap_or(BLACK)
    }

    /// The screenshot colour of pixel (x, y) with overlay code `code`.
    pub fn pixel(&self, code: u8, x: usize, y: usize) -> u16 {
        code_rgb565(code).unwrap_or_else(|| self.under(x, y))
    }

    /// One screen row: `code(x)` = the overlay code of (x, y).
    pub fn row(&self, y: usize, code: impl Fn(usize) -> u8, out: &mut [u16; WIDTH]) {
        for (x, o) in out.iter_mut().enumerate() {
            *o = self.pixel(code(x), x, y);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spans::EMPTY;

    fn none() -> [[Span; SPAN_COLS]; 2] {
        [[EMPTY; SPAN_COLS]; 2]
    }

    #[test]
    fn frame_ticks_dots_axes() {
        let g = |x, y| graticule(x, y, false);
        assert_eq!(g(10, 19), Some(FRAME_COLOUR)); // corner
        assert_eq!(g(311, 220), Some(FRAME_COLOUR));
        assert_eq!(g(9, 100), None); // outside
        assert_eq!(g(15, 20), Some(FRAME_COLOUR)); // top frame tick, 2 px
        assert_eq!(g(15, 21), Some(FRAME_COLOUR));
        assert_eq!(g(15, 22), None);
        assert_eq!(g(15, 218), Some(FRAME_COLOUR)); // bottom frame tick
        assert_eq!(g(11, 24), Some(FRAME_COLOUR)); // left frame tick
        assert_eq!(g(309, 24), Some(FRAME_COLOUR)); // right frame tick
        assert_eq!(g(35, 44), Some(STOCK_PALETTE[13])); // grid crossing = dot
        assert_eq!(g(35, 49), Some(STOCK_PALETTE[13])); // v line x y tick
        assert_eq!(g(35, 46), None); // dots mode: no line between ticks
        assert_eq!(g(40, 119), Some(STOCK_PALETTE[13])); // centre axis tick
        assert_eq!(g(40, 118), Some(STOCK_PALETTE[13]));
        assert_eq!(g(40, 121), None);
        assert_eq!(g(159, 24), Some(STOCK_PALETTE[13]));
        assert_eq!(g(160, 26), None);
    }

    #[test]
    fn solid_lines() {
        assert_eq!(graticule(35, 46, true), Some(GRID_COLOUR));
        assert_eq!(graticule(36, 44, true), Some(GRID_COLOUR));
        assert_eq!(graticule(35, 44, true), Some(GRID_COLOUR)); // crossing: no dot in solid mode
        assert_eq!(graticule(40, 119, true), Some(STOCK_PALETTE[13])); // axis ticks stay dots
        assert_eq!(graticule(308, 44, true), Some(GRID_COLOUR)); // h line up to the frame tick
        assert_eq!(graticule(310, 44, true), Some(FRAME_COLOUR)); // frame tick over the line
        assert_eq!(graticule(35, 220, true), Some(FRAME_COLOUR));
    }

    #[test]
    fn layer_order() {
        let mut s = none();
        s[0][24] = Span { top: 0, bottom: 0 }; // x 35, y 119
        s[1][24] = Span { top: 5, bottom: -5 };
        let l = Layers { spans: &s, refs: NO_REFS, grid_solid: false, lane2: None };
        assert_eq!(l.under(35, 119), STOCK_PALETTE[2]); // CH1 over CH2 + axis tick
        assert_eq!(l.under(35, 114), STOCK_PALETTE[3]); // CH2 over the grid dot
        assert_eq!(l.under(35, 115), STOCK_PALETTE[3]);
        assert_eq!(l.under(35, 125), BLACK);
        assert_eq!(l.pixel(0, 35, 119), STOCK_PALETTE[2]);
        assert_eq!(l.pixel(1, 35, 119), 0xFFFF); // overlay over everything
        assert_eq!(l.pixel(2, 35, 119), 0x0000);
    }

    #[test]
    fn plot_bounds() {
        let mut s = none();
        s[0] = [Span { top: 127, bottom: -128 }; SPAN_COLS];
        let l = Layers { spans: &s, refs: NO_REFS, grid_solid: false, lane2: None };
        assert_eq!(l.under(11, 19), STOCK_PALETTE[2]); // plot rows 19..219 (row 19 = y 100)
        assert_eq!(l.under(310, 219), STOCK_PALETTE[2]);
        assert_eq!(l.under(10, 100), FRAME_COLOUR); // col 10 = frame, not plot
        assert_eq!(l.under(311, 100), FRAME_COLOUR);
        assert_eq!(l.under(100, 220), FRAME_COLOUR);
        assert_eq!(l.under(100, 18), BLACK);
    }

    /// The FPGA REF hit of a span's word (compose.py, refwave::word_hit) == the CH span hit of that span, for
    /// every span (all top / bottom pairs, EMPTY included) and every plot row.
    #[test]
    fn ref_word_hit_equals_span_hit() {
        for top in i8::MIN..=i8::MAX {
            for bottom in i8::MIN..=i8::MAX {
                let s = Span { top, bottom };
                let w = refwave::word(s);
                for y in -100..=99 {
                    assert_eq!(refwave::word_hit(w, y), span_hit(&s, y), "top {top} bottom {bottom} y {y}");
                }
            }
        }
    }

    /// REF under the CH spans, over the graticule; EMPTY and word 0 draw nothing in rows -100..99 (columns 0 and
    /// 299 included); a hidden slot (None) draws nothing.
    #[test]
    fn ref_layer() {
        let mut s = none();
        s[0][24] = Span { top: 0, bottom: 0 }; // x 35, y 119
        let mut r = [refwave::EMPTY_WORD; refwave::COLS];
        r[24] = refwave::word(Span { top: 2, bottom: -2 }); // under CH1 at y 0, over the axis tick rows
        r[0] = refwave::word(Span { top: 99, bottom: -100 });
        r[299] = refwave::word(Span { top: 99, bottom: -100 });
        let l = Layers { spans: &s, refs: [None, Some(&r), None, None], grid_solid: false, lane2: None };
        assert_eq!(l.under(35, 119), STOCK_PALETTE[2], "CH1 over REF");
        assert_eq!(l.under(35, 118), REF_COLOUR, "REF over the axis tick");
        assert_eq!(graticule(35, 118, false), Some(STOCK_PALETTE[13]));
        assert_eq!(l.under(35, 121), REF_COLOUR);
        assert_eq!(l.under(35, 122), BLACK);
        let mut s2 = none();
        s2[1][24] = Span { top: 1, bottom: 1 };
        let l2 = Layers { spans: &s2, refs: [None, Some(&r), None, None], grid_solid: false, lane2: None };
        assert_eq!(l2.under(35, 118), STOCK_PALETTE[3], "CH2 over REF");
        assert_eq!(l.under(11, 20), REF_COLOUR, "column 0, y 99");
        assert_eq!(l.under(310, 219), REF_COLOUR, "column 299, y -100");
        assert_eq!(l.under(11, 19), FRAME_COLOUR, "row 19 = y 100: not in the word");
        let hidden = Layers { spans: &s, refs: NO_REFS, grid_solid: false, lane2: None };
        assert_eq!(hidden.under(35, 118), STOCK_PALETTE[13]);
        let empty = [refwave::EMPTY_WORD; refwave::COLS];
        let zero = [0u16; refwave::COLS];
        let n = none();
        let blank = Layers { spans: &n, refs: [Some(&empty), Some(&zero), None, None], grid_solid: false, lane2: None };
        let plain = Layers { spans: &n, refs: NO_REFS, grid_solid: false, lane2: None };
        for x in [11, 12, 160, 309, 310] {
            for y in 20..=219 {
                assert_eq!(blank.under(x, y), plain.under(x, y), "x {x} y {y}");
            }
        }
    }

    /// The picture of the uploaded trace (the span port model's shown buffers after
    /// spans::upload + a frame, crate::span_port) == the picture of the own spans, two lanes, every screen pixel;
    /// plot columns 0, 150 and 299 drawn in both lanes.
    #[test]
    fn uploaded_trace_composes_as_the_own_spans() {
        use crate::span_port::SpanPort;
        let mut own = none();
        for c in 0..SPAN_COLS {
            own[0][c] = Span { top: (c % 90) as i8 - 20, bottom: (c % 90) as i8 - 30 };
            own[1][c] = Span { top: (40 - (c % 140) as i32) as i8, bottom: (30 - (c % 140) as i32) as i8 };
        }
        own[1][77] = EMPTY;
        let mut port = SpanPort::bus();
        let mut mirror = [[EMPTY; SPAN_COLS]; 2];
        assert!(crate::spans::upload(&mut port, &own, [true, true], &mut mirror));
        port.frame();
        let shown = port.front_spans();
        assert_eq!(shown, mirror, "the upload mirror = the shown spans");
        let uploaded = Layers { spans: &shown, refs: NO_REFS, grid_solid: false, lane2: None };
        let direct = Layers { spans: &own, refs: NO_REFS, grid_solid: false, lane2: None };
        for y in 0..240 {
            for x in 0..WIDTH {
                assert_eq!(uploaded.under(x, y), direct.under(x, y), "x {x} y {y}");
            }
        }
        // the columns at both ends and the centre carry both trace colours (the compare above is not all-black)
        let row = |y: i8| (CENTRE_ROW as i32 - y as i32) as usize;
        for c in [0, 150, 299] {
            let x = PLOT_COL0 + c;
            assert_eq!(uploaded.under(x, row(own[0][c].top)), STOCK_PALETTE[2], "CH1 at column {c}");
            assert_eq!(uploaded.under(x, row(own[1][c].bottom)), STOCK_PALETTE[3], "CH2 at column {c}");
        }
    }
}
