//! Proportional bitmap faces of the fresh look (review 2026-12-17-ui-fresh-fable §4; faces = own drawing H1: S =
//! FACE_S H1_S 8 px cap, M = FACE_M H1_M 10 px cap, XL = FACE_XL H1_XL 46 px cap) and their band
//! blitter. The tables are generated from the files of mcu/ui/faces alone (fontgen.py `--device`: H1_S.txt / H1_M.txt / H1_XL.txt -> BDF -> `face_tables.rs`). Format:
//! per glyph a record (advance, bitmap offset from the pen at the baseline, size, first byte of its bits; the code point
//! is the index in the face's dense range or the key of an extras entry) and the packed 1 bpp bits (row-major, MSB first). Text width = the sum of the glyph advances (`PFont::width`), never
//! 6 * len. `draw::text` / `draw::slot_cell` draw FACE_S in the fresh look and FONT_6X12 in the stock look.

use crate::{Code, Frame, BAND_ROWS};

/// One glyph record (fontgen.py `Glyph { c, adv, dx, dy, w, h, off }` without `c`, compact device types): `dx` / `dy` =
/// the bitmap's top-left from the pen at the baseline (dy < 0 above it). The code point is the record's index in the
/// face's dense range, or the key of its extras entry.
pub struct Glyph {
    pub adv: u8,
    pub dx: i8,
    pub dy: i8,
    pub w: u8,
    pub h: u8,
    pub off: u16,
}

const _: () = assert!(core::mem::size_of::<Glyph>() == 8);

/// A proportional 1 bpp face.
pub struct PFont {
    /// Cap height in rows above the baseline.
    pub cap: u8,
    /// Code point of `glyphs[0]`; `glyphs` is the dense range `first..first + glyphs.len()` (a point of the range the
    /// face lacks is a record with `adv == 0`; every real glyph has `adv != 0`, the lookup relies on it).
    pub first: u8,
    pub glyphs: &'static [Glyph],
    /// Glyphs outside the dense range (or that sit in a sparse range), by code point.
    pub extras: &'static [(u16, Glyph)],
    pub bits: &'static [u8],
}

impl PFont {
    /// The glyph of code point `c` in the dense range (O(1)) or the extras list.
    #[cfg_attr(target_os = "none", optimize(speed))] // FFTRATE-16K: per-band render hot path (every band of every sweep pass), ui crate is at "z"
    fn lookup(&self, c: u32) -> Option<&Glyph> {
        if let Some(i) = c.checked_sub(self.first as u32) {
            if let Some(g) = self.glyphs.get(i as usize) {
                return (g.adv != 0).then_some(g);
            }
        }
        self.extras.iter().find(|(e, _)| *e as u32 == c).map(|(_, g)| g)
    }

    /// The glyph of `ch`; a character the face lacks draws as its space (as the mock canvas does).
    #[cfg_attr(target_os = "none", optimize(speed))] // FFTRATE-16K: per-band render hot path (every band of every sweep pass), ui crate is at "z"
    pub fn glyph(&self, ch: char) -> Option<&Glyph> {
        self.lookup(ch as u32).or_else(|| self.glyph_space())
    }

    fn glyph_space(&self) -> Option<&Glyph> {
        self.lookup(b' ' as u32)
    }

    /// Pen advance of `s` in pixels (the sum of the glyph advances).
    #[cfg_attr(target_os = "none", optimize(speed))] // FFTRATE-16K: per-band render hot path (every band of every sweep pass), ui crate is at "z"
    pub fn width(&self, s: &str) -> i32 {
        s.chars().map(|c| self.glyph(c).map_or(0, |g| g.adv as i32)).sum()
    }

    /// Every character the face has a glyph record for (host decoders match a dump against these, `read_bar`).
    pub fn chars(&self) -> impl Iterator<Item = char> + '_ {
        let dense = self.glyphs.iter().enumerate().filter(|(_, g)| g.adv != 0).map(|(i, _)| self.first as u32 + i as u32);
        dense.chain(self.extras.iter().map(|(c, _)| *c as u32)).filter_map(char::from_u32)
    }

    /// Advance and ink of `ch` exactly as `text` draws it: the pen advance, and `ink` called with (dx, dy) of every set
    /// pixel from the pen x and the baseline row. None when the face has no record of `ch` itself (no space fallback).
    pub fn glyph_ink(&self, ch: char, mut ink: impl FnMut(i32, i32)) -> Option<i32> {
        let g = self.lookup(ch as u32)?;
        for i in 0..g.w as usize * g.h as usize {
            if self.ink(g, i) {
                ink(g.dx as i32 + (i % g.w as usize) as i32, g.dy as i32 + (i / g.w as usize) as i32);
            }
        }
        Some(g.adv as i32)
    }

    /// Flash bytes of the table: the bits + the dense records + the extras entries.
    pub const fn table_bytes(&self) -> usize {
        self.bits.len()
            + self.glyphs.len() * core::mem::size_of::<Glyph>()
            + self.extras.len() * core::mem::size_of::<(u16, Glyph)>()
    }

    /// Bit `i` (row-major inside the glyph's w x h box) of glyph `g` set.
    fn ink(&self, g: &Glyph, i: usize) -> bool {
        let byte = self.bits[g.off as usize + i / 8];
        (byte >> (7 - i % 8)) & 1 != 0
    }
}

/// The three faces of one look.
#[derive(Clone, Copy)]
pub struct Look {
    pub s: &'static PFont,
    pub m: &'static PFont,
    pub xl: &'static PFont,
}

/// The approved look T2 (user's choice; faces = own drawing H1): S = FACE_S H1_S, M = FACE_M H1_M, XL = FACE_XL H1_XL. Not in the stock-look
/// firmware (no face table symbol there); the host `uirender` (feature host-fixture) and the tests have it in both looks.
#[cfg(any(not(feature = "ui-stock"), feature = "host-fixture", test))]
pub const T2: Look = Look { s: &crate::face_tables::FACE_S, m: &crate::face_tables::FACE_M, xl: &crate::face_tables::FACE_XL };

/// Text with the pen at (x, baseline `base`); returns the advance. Only the glyph rows inside the band `f` holds are
/// visited (a line that misses the band costs the row test only).
#[cfg_attr(target_os = "none", optimize(speed))] // FFTRATE-16K: per-band render hot path (every band of every sweep pass), ui crate is at "z"
pub fn text(f: &mut Frame, face: &PFont, s: &str, x: i32, base: i32, c: Code) -> i32 {
    let (band0, band1) = (f.y0() as i32, (f.y0() + BAND_ROWS) as i32);
    let mut pen = x;
    for ch in s.chars() {
        let Some(g) = face.glyph(ch) else { continue };
        let (gx, gy, w, h) = (pen + g.dx as i32, base + g.dy as i32, g.w as i32, g.h as i32);
        for r in gy.max(band0)..(gy + h).min(band1) {
            for col in 0..w {
                if face.ink(g, ((r - gy) * w + col) as usize) && gx + col >= 0 {
                    f.set((gx + col) as usize, r as usize, c);
                }
            }
        }
        pen += g.adv as i32;
    }
    pen - x
}

/// Text centred between x0 and x1 (inclusive), as the mock canvas `text_c`.
#[cfg_attr(target_os = "none", optimize(speed))] // FFTRATE-16K: per-band render hot path (every band of every sweep pass), ui crate is at "z"
pub fn text_c(f: &mut Frame, face: &PFont, s: &str, x0: i32, x1: i32, base: i32, c: Code) {
    let w = face.width(s);
    text(f, face, s, x0 + (x1 - x0 + 1 - w) / 2, base, c);
}

/// Text ending at `x_end` (the last pen position + 1).
#[cfg_attr(target_os = "none", optimize(speed))] // FFTRATE-16K: per-band render hot path (every band of every sweep pass), ui crate is at "z"
pub fn text_r(f: &mut Frame, face: &PFont, s: &str, x_end: i32, base: i32, c: Code) {
    text(f, face, s, x_end - face.width(s), base, c);
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;
    use crate::face_tables::{FACE_M, FACE_S, FACE_XL};

    #[test]
    fn table_bytes_are_records_plus_extras_plus_bits() {
        assert_eq!(FACE_S.table_bytes(), 95 * 8 + 5 * 10 + 427);
        assert_eq!(FACE_M.table_bytes(), 95 * 8 + 5 * 10 + 788);
        assert_eq!(FACE_XL.table_bytes(), 13 * 8 + 3 * 10 + 1892);
    }

    #[test]
    fn dense_range_extras_and_space_fallback() {
        for f in [&FACE_S, &FACE_M] {
            for c in 0x20u8..=0x7E {
                assert!(f.glyph(c as char).is_some_and(|g| g.adv != 0), "{c:#x}");
            }
            for c in ['\u{3a9}', '\u{3bc}', '\u{394}', '\u{b1}', '\u{b0}'] {
                assert!(f.lookup(c as u32).is_some_and(|g| g.adv != 0), "{c:?}");
            }
            // a character the face lacks draws as its space
            assert_eq!(f.glyph('\u{7f}').map(|g| g.adv), f.glyph(' ').map(|g| g.adv));
            assert!(f.lookup(0x7f).is_none() && f.lookup(0x1F).is_none());
        }
        for c in "-.0123456789LO ".chars() {
            assert!(FACE_XL.lookup(c as u32).is_some(), "{c:?}");
        }
        // '/' is the absent marker inside the XL range; '+', ',' and the others lie outside it
        let sp = FACE_XL.glyph(' ').unwrap() as *const Glyph;
        for c in ['+', ',', '/', 'A', '\u{3a9}'] {
            assert!(FACE_XL.lookup(c as u32).is_none(), "{c:?}");
            assert_eq!(FACE_XL.glyph(c).unwrap() as *const Glyph, sp, "{c:?}");
        }
    }
    /// One glyph of a BDF text: (code, advance, ink pixels from the pen at the baseline). The device record's `dx` / `dy` =
    /// BBX xoff / -(yoff + h), so the ink compares without the table's own packing (fontgen.py `--device` reads the same files).
    fn bdf_glyphs(text: &str) -> Vec<(u32, i32, Vec<(i32, i32)>)> {
        let mut out = Vec::new();
        let (mut enc, mut adv, mut bbx, mut rows, mut in_bitmap) = (0u32, 0i32, [0i32; 4], Vec::<&str>::new(), false);
        for line in text.lines() {
            let w: Vec<&str> = line.split_whitespace().collect();
            match w.first().copied() {
                Some("STARTCHAR") => (rows, in_bitmap) = (Vec::new(), false),
                Some("ENCODING") => enc = w[1].parse::<i64>().unwrap().max(0) as u32,
                Some("DWIDTH") => adv = w[1].parse().unwrap(),
                Some("BBX") => bbx = [1, 2, 3, 4].map(|i| w[i].parse().unwrap()),
                Some("BITMAP") => in_bitmap = true,
                Some("ENDCHAR") => {
                    let [bw, bh, xo, yo] = bbx;
                    let mut ink = Vec::new();
                    for (r, row) in rows.iter().enumerate() {
                        let v = u64::from_str_radix(row, 16).unwrap();
                        for x in 0..bw {
                            if (v >> (4 * row.len() as i32 - 1 - x)) & 1 != 0 {
                                ink.push((xo + x, -(yo + bh) + r as i32));
                            }
                        }
                    }
                    out.push((enc, adv, ink));
                    in_bitmap = false;
                }
                Some(row) if in_bitmap => rows.push(row),
                _ => {}
            }
        }
        out
    }

    /// The generated tables are exactly the BDF files of mcu/ui/faces (fontgen.py `--device` is their only source).
    #[test]
    fn tables_equal_the_bdf_sources() {
        let faces = [
            (&FACE_S, include_str!("../faces/H1_S.bdf"), 100),
            (&FACE_M, include_str!("../faces/H1_M.bdf"), 100),
            (&FACE_XL, include_str!("../faces/H1_XL.bdf"), 15),
        ];
        for (face, text, n) in faces {
            let bdf = bdf_glyphs(text);
            let codes: Vec<char> = face.chars().collect();
            assert_eq!(codes.len(), n);
            for ch in codes {
                let (_, adv, ink) = bdf.iter().find(|g| g.0 == ch as u32).unwrap_or_else(|| panic!("{ch:?} not in its BDF"));
                let mut got = Vec::new();
                assert_eq!(face.glyph_ink(ch, |x, y| got.push((x, y))), Some(*adv), "{ch:?} advance");
                assert_eq!(&got, ink, "{ch:?} ink");
            }
        }
    }
}
