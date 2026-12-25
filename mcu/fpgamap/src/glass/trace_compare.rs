//! Span shadow check, compare half: the fw compares its own (ymin, ymax) per column with the
//! composite read-back (SHOT?-style counts ...), equal at pass/zip, <= 1 row interpolated. The own
//! spans come from crate::spans (the MCU's model of the render); the composite is the 0x63
//! read-back that `capture_compare` walks.
//!
//! Geometry (the compose notes + layers): plot column c = screen column 11 + c (c < 300), a span
//! row y = screen row 119 - y (y = -100 ..= 100 -> rows 19 ..= 219, compose's PLOT_ROWS), the span
//! covers bottom ..= top; layers: overlay (non-key) > CH1 span (palette 2) > CH2 span (palette 3) >
//! REF > graticule > black. Only pixels where the overlay is key are judged (the caller feeds
//! exactly those).
//!
//! Per judged pixel: expected = CH1 colour inside the CH1 span, else CH2 colour inside the CH2
//! span, else "no trace colour". A mismatch is `near` when its row is within 1 of an edge (top /
//! bottom) of a drawn span of either channel in that column (the interpolated tolerance), else
//! `far`.
//!
//! Optional `seen` (with_seen): the observed extent per plot column and trace colour (top =
//! highest, bottom = lowest row shown in that colour; EMPTY = none), the per-column view of the
//! counts (SHADOWC?, diagnosis). A CH2 row under the CH1 span shows CH1 there (layer order), so the
//! CH2 extent is the visible part only.

use crate::spans::{SPAN_COLS, Span};

use crate::glass::{CODE_CH1, CODE_CH2, Mismatch, code_rgb565};

// One plot geometry, compose's (the drawn rows are the judged rows)
use crate::glass::compose::span_hit as inside;
pub const PLOT_COL0: usize = crate::glass::compose::PLOT_COL0;
pub const PLOT_COLS: usize = crate::glass::compose::PLOT_COLS;
pub const CENTRE_ROW: i32 = crate::glass::compose::CENTRE_ROW as i32;
pub const FIRST_ROW: usize = crate::glass::compose::PLOT_ROWS.0;
pub const LAST_ROW: usize = crate::glass::compose::PLOT_ROWS.1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TraceResult {
    pub matched: u32,
    /// Own span pixel shown in another colour, per channel.
    pub missing: [u32; 2],
    /// Trace colour where the own spans have none (or the other channel's), per colour seen.
    pub extra: [u32; 2],
    /// Mismatches within 1 row of a span edge / farther.
    pub near: u32,
    pub far: u32,
    /// x, y, read colour, expected colour (0 = no trace colour) of the first mismatch.
    pub first: Option<Mismatch>,
    /// Every key pixel (whole screen) vs crate::glass::compose (the MCU's own picture): match / mismatch.
    pub composed: [u32; 2],
    /// x, y, read colour, composed colour of the first composed mismatch.
    pub composed_first: Option<Mismatch>,
}

impl TraceResult {
    pub fn mismatched(&self) -> u32 {
        self.near + self.far
    }
}

pub struct TraceCompare<'a> {
    spans: &'a [[Span; SPAN_COLS]; 2],
    /// The shown REF slots' words for the composed count (crate::glass::compose::Layers::refs; REF pixels are no trace colour
    /// for the span counts).
    refs: [Option<&'a [u16; crate::refwave::COLS]>; crate::refwave::SLOTS],
    /// The shown span lane 2 (None = the image has none, or it is not held whole): palette 10 in the composed count.
    lane2: Option<&'a [Span; SPAN_COLS]>,
    colour: [u16; 2],
    seen: Option<&'a mut [[Span; SPAN_COLS]; 2]>,
    pub r: TraceResult,
}

fn near_edge(s: &Span, y: i32) -> bool {
    !s.is_empty() && ((y - i32::from(s.top)).abs() <= 1 || (y - i32::from(s.bottom)).abs() <= 1)
}

impl<'a> TraceCompare<'a> {
    pub fn new(spans: &'a [[Span; SPAN_COLS]; 2]) -> Self {
        let colour = [code_rgb565(CODE_CH1).unwrap_or(0), code_rgb565(CODE_CH2).unwrap_or(0)];
        TraceCompare {
            spans,
            refs: crate::glass::compose::NO_REFS,
            lane2: None,
            colour,
            seen: None,
            r: TraceResult::default(),
        }
    }

    /// The composed count with these REF slots shown (default none).
    pub fn with_refs(
        self,
        refs: [Option<&'a [u16; crate::refwave::COLS]>; crate::refwave::SLOTS],
    ) -> Self {
        TraceCompare { refs, ..self }
    }

    /// The composed count with span lane 2 shown (Math / Trend on; default none).
    pub fn with_lane2(self, lane2: Option<&'a [Span; SPAN_COLS]>) -> Self {
        TraceCompare { lane2, ..self }
    }

    /// As `new`, and records the observed extents into `seen` (cleared to EMPTY here).
    pub fn with_seen(
        spans: &'a [[Span; SPAN_COLS]; 2],
        seen: &'a mut [[Span; SPAN_COLS]; 2],
    ) -> Self {
        // in place (no 1200 B array temporary in the caller's frame: fw main-loop frame guard)
        for lane in seen.iter_mut() {
            lane.fill(crate::spans::EMPTY);
        }
        TraceCompare { seen: Some(seen), ..Self::new(spans) }
    }

    /// One read-back pixel at screen (x, y) where the overlay is key; the span counts ignore pixels outside the plot
    /// area, the composed counts take every pixel.
    pub fn pixel(&mut self, x: usize, y: usize, got: u16) {
        let want =
            crate::glass::compose::Layers { spans: self.spans, refs: self.refs, lane2: self.lane2 }
                .under(x, y);
        if got == want {
            self.r.composed[0] += 1;
        } else {
            self.r.composed[1] += 1;
            if self.r.composed_first.is_none() {
                self.r.composed_first =
                    Some(Mismatch { x: x as u16, y: y as u16, got, expected: want });
            }
        }
        if !(PLOT_COL0..PLOT_COL0 + PLOT_COLS).contains(&x) || !(FIRST_ROW..=LAST_ROW).contains(&y)
        {
            return;
        }
        let c = x - PLOT_COL0;
        let row_y = CENTRE_ROW - y as i32;
        let [s1, s2] = [&self.spans[0][c], &self.spans[1][c]];
        let expected = if inside(s1, row_y) {
            Some(0)
        } else if inside(s2, row_y) {
            Some(1)
        } else {
            None
        };
        let seen = self.colour.iter().position(|&k| k == got);
        if let (Some(ch), Some(obs)) = (seen, self.seen.as_deref_mut()) {
            let o = &mut obs[ch][c];
            // row_y is -100 ..= 100 (FIRST_ROW ..= LAST_ROW), fits i8; EMPTY top -128 / bottom 127 = first pixel sets both
            o.top = o.top.max(row_y as i8);
            o.bottom = o.bottom.min(row_y as i8);
        }
        if expected == seen {
            self.r.matched += 1;
            return;
        }
        if let Some(ch) = expected {
            self.r.missing[ch] += 1;
        }
        if let Some(ch) = seen {
            self.r.extra[ch] += 1;
        }
        if near_edge(s1, row_y) || near_edge(s2, row_y) {
            self.r.near += 1;
        } else {
            self.r.far += 1;
        }
        let exp = expected.map_or(0, |ch| self.colour[ch]);
        self.r.first.get_or_insert(Mismatch { x: x as u16, y: y as u16, got, expected: exp });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spans::EMPTY;

    const C1: u16 = 0xFF20;
    const C2: u16 = 0x6E3E;
    const GRID: u16 = 0x4A69;

    fn spans() -> [[Span; SPAN_COLS]; 2] {
        let mut s = [[EMPTY; SPAN_COLS]; 2];
        for c in 0..PLOT_COLS {
            s[0][c] = Span { top: 10, bottom: 5 };
            s[1][c] = Span { top: 7, bottom: -20 };
        }
        s[1][299] = EMPTY;
        s
    }

    /// Composite as the compose layers would draw `s` (CH1 over CH2, else grid/black).
    fn composite(s: &[[Span; SPAN_COLS]; 2], x: usize, y: usize) -> u16 {
        let c = x.wrapping_sub(PLOT_COL0);
        let ry = CENTRE_ROW - y as i32;
        if c < PLOT_COLS && inside(&s[0][c], ry) {
            C1
        } else if c < PLOT_COLS && inside(&s[1][c], ry) {
            C2
        } else if x % 25 == 0 {
            GRID
        } else {
            0
        }
    }

    fn judge(own: &[[Span; SPAN_COLS]; 2], shown: &[[Span; SPAN_COLS]; 2]) -> TraceResult {
        let mut t = TraceCompare::new(own);
        for y in 0..crate::glass::HEIGHT {
            for x in 0..crate::glass::WIDTH {
                t.pixel(x, y, composite(shown, x, y));
            }
        }
        t.r
    }

    #[test]
    fn colours_are_palette_2_3() {
        assert_eq!((code_rgb565(CODE_CH1), code_rgb565(CODE_CH2)), (Some(C1), Some(C2)));
    }

    #[test]
    fn equal_spans_all_match() {
        let s = spans();
        let r = judge(&s, &s);
        assert_eq!((r.matched, r.mismatched(), r.first), (300 * 201, 0, None)); // rows 19 ..= 219
    }

    #[test]
    fn one_row_off_is_near_far_is_far() {
        let own = spans();
        let mut shown = own;
        shown[0][40].top = 11; // one row higher: CH1 pixel above own top
        let r = judge(&own, &shown);
        assert_eq!((r.extra, r.missing, r.near, r.far), ([1, 0], [0, 0], 1, 0));
        assert_eq!(
            r.first,
            Some(Mismatch {
                x: (PLOT_COL0 + 40) as u16,
                y: (CENTRE_ROW - 11) as u16,
                got: C1,
                expected: 0
            })
        );
        let mut shown = own;
        shown[1][100] = Span { top: 7, bottom: -10 }; // CH2 10 rows short at the bottom
        let r = judge(&own, &shown);
        // rows -11 ..= -20 missing; -19 / -20 lie within 1 of the own bottom edge -20
        assert_eq!((r.missing, r.extra, r.near, r.far), ([0, 10], [0, 0], 2, 8));
        let mut shown = own;
        shown[1][299] = Span { top: 50, bottom: 50 }; // a trace where the own column is empty
        let r = judge(&own, &shown);
        assert_eq!((r.extra, r.far), ([0, 1], 1));
    }

    #[test]
    fn seen_is_the_visible_extent() {
        let own = spans();
        let mut shown = own;
        shown[1][100] = Span { top: 7, bottom: -10 };
        shown[0][200] = EMPTY;
        let mut seen = [[Span { top: 1, bottom: 1 }; SPAN_COLS]; 2];
        let mut t = TraceCompare::with_seen(&own, &mut seen);
        for y in 0..crate::glass::HEIGHT {
            for x in 0..crate::glass::WIDTH {
                t.pixel(x, y, composite(&shown, x, y));
            }
        }
        // CH1 5..=10 drawn over CH2 -20..=7: CH2 visible = -20..=4
        assert_eq!(
            (seen[0][0], seen[1][0]),
            (Span { top: 10, bottom: 5 }, Span { top: 4, bottom: -20 })
        );
        assert_eq!(seen[1][100], Span { top: 4, bottom: -10 });
        assert_eq!((seen[0][200], seen[1][200]), (EMPTY, Span { top: 7, bottom: -20 }));
        assert_eq!(seen[1][299], EMPTY); // undrawn column (SPAN_COLS = the 300 plot columns: none past the plot)
    }

    #[test]
    fn outside_plot_ignored() {
        let s = spans();
        let mut t = TraceCompare::new(&s);
        for &(x, y) in &[(10, 100), (311, 100), (100, 18), (100, 220)] {
            t.pixel(x, y, C1);
        }
        assert_eq!(t.r.composed, [0, 4]); // frame pixels, read as CH1
        assert_eq!(
            TraceResult { composed: [0, 0], composed_first: None, ..t.r },
            TraceResult::default()
        );
    }

    #[test]
    fn row_19_judged() {
        // Compose draws a span on row 19 (y 100); the check judges it
        let mut s = spans();
        s[0][0] = Span { top: 100, bottom: 5 };
        let mut t = TraceCompare::new(&s);
        t.pixel(PLOT_COL0, 19, C1);
        assert_eq!((t.r.matched, t.r.mismatched()), (1, 0));
    }

    #[test]
    fn composed_whole_screen() {
        let s = spans();
        let l = crate::glass::compose::Layers {
            spans: &s,
            refs: crate::glass::compose::NO_REFS,
            lane2: None,
        };
        let mut t = TraceCompare::new(&s);
        for y in 0..crate::glass::HEIGHT {
            for x in 0..crate::glass::WIDTH {
                let got = if (x, y) == (35, 44) { 0x1234 } else { l.under(x, y) };
                t.pixel(x, y, got);
            }
        }
        let n = (crate::glass::WIDTH * crate::glass::HEIGHT) as u32;
        assert_eq!(t.r.composed, [n - 1, 1]);
        assert_eq!(
            t.r.composed_first,
            Some(Mismatch {
                x: 35,
                y: 44,
                got: 0x1234,
                expected: crate::glass::DEFAULT_PALETTE[13]
            })
        );
        assert_eq!(t.r.mismatched(), 0); // the grid dot is not a trace pixel
    }

    /// With a REF slot shown the composed count expects its pixels (REF colour); without, they
    /// mismatch; the span counts ignore them either way.
    #[test]
    fn composed_with_ref() {
        use crate::refwave;
        let s = spans();
        let mut r = [refwave::EMPTY_RECORD_WORD; refwave::COLS];
        for (c, w) in r.iter_mut().enumerate() {
            *w = refwave::word(Span { top: (c % 60) as i8 - 30, bottom: (c % 60) as i8 - 40 });
        }
        let refs = [None, None, Some(&r), None];
        let l = crate::glass::compose::Layers { spans: &s, refs, lane2: None };
        let mut with = TraceCompare::new(&s).with_refs(refs);
        let mut without = TraceCompare::new(&s);
        let mut ref_px = 0;
        for y in 0..crate::glass::HEIGHT {
            for x in 0..crate::glass::WIDTH {
                let got = l.under(x, y);
                ref_px += u32::from(got == crate::glass::compose::REF_COLOUR);
                with.pixel(x, y, got);
                without.pixel(x, y, got);
            }
        }
        assert!(ref_px > 1000);
        assert_eq!(with.r.composed[1], 0);
        assert_eq!(without.r.composed[1], ref_px);
        assert_eq!((with.r.mismatched(), without.r.mismatched()), (0, 0));
    }

    /// Span lane 2 (palette 10): a lane-2 pixel is a composed match only with the lane given; the span
    /// counts (CH1 / CH2) ignore it.
    #[test]
    fn composed_with_lane2() {
        let s = spans();
        let mut l2 = [EMPTY; SPAN_COLS];
        for l in l2.iter_mut().take(50) {
            *l = Span { top: -40, bottom: -50 };
        }
        let (x, y) = (PLOT_COL0 + 10, (CENTRE_ROW + 45) as usize); // below both CH spans' bottoms (-20)
        let p10 = crate::glass::DEFAULT_PALETTE[10];
        let mut with = TraceCompare::new(&s).with_lane2(Some(&l2));
        let mut without = TraceCompare::new(&s);
        with.pixel(x, y, p10);
        without.pixel(x, y, p10);
        assert_eq!(with.r.composed, [1, 0]);
        assert_eq!(without.r.composed, [0, 1]);
        assert_eq!(
            without.r.composed_first,
            Some(Mismatch { x: x as u16, y: y as u16, got: p10, expected: 0 })
        );
        assert_eq!((with.r.mismatched(), without.r.mismatched()), (0, 0)); // palette 10 is no span-count colour
    }
}
