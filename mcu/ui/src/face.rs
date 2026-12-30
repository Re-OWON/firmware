//! Proportional bitmap faces of the fresh look (FACE_S cap 8 px, FACE_M cap 10 px, FACE_XL cap 46
//! px; face H1, our own drawing, licence as the project: `ui/faces/README.md`) and their band
//! blitter. `face_tables.rs` is generated from the files of mcu/ui/faces alone. Format: per glyph a
//! record (advance, bitmap offset from the pen at the baseline, size, first byte of its bits; the
//! code point is the index in the face's dense range or the key of an extras entry) and the packed
//! 1 bpp bits (row-major, MSB first). Text width = the sum of the glyph advances (`PFont::width`),
//! never 6 * len. `draw::text` / `draw::slot_text` draw FACE_S. The colours of the Carbon set are
//! ours too (docs/reverse-engineering/PROVENANCE.md, "the default colours and their names").
use crate::frame::nib_set;
use crate::{BAND_ROWS, Code, Frame, WIDTH};

/// One glyph record (the generator's `Glyph { c, adv, dx, dy, w, h, off }` without `c`, compact
/// device types): `dx` / `dy` = the bitmap's top-left from the pen at the baseline (dy < 0 above
/// it). The code point is the record's index in the face's dense range, or the key of its extras
/// entry.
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
    /// Code point of `glyphs[0]`; `glyphs` is the dense range `first..first + glyphs.len()` (a
    /// point of the range the face lacks is a record with `adv == 0`; every real glyph has
    /// `adv != 0`, the lookup relies on it).
    pub first: u8,
    pub glyphs: &'static [Glyph],
    /// Glyphs outside the dense range (or that sit in a sparse range), by code point.
    pub extras: &'static [(u16, Glyph)],
    pub bits: &'static [u8],
}

impl PFont {
    /// The glyph of code point `c` in the dense range (O(1)) or the extras list.
    fn lookup(&self, c: u32) -> Option<&Glyph> {
        if let Some(i) = c.checked_sub(u32::from(self.first)) {
            if let Some(g) = self.glyphs.get(i as usize) {
                return (g.adv != 0).then_some(g);
            }
        }
        self.extras.iter().find(|(e, _)| u32::from(*e) == c).map(|(_, g)| g)
    }

    /// The glyph of `ch`; a character the face lacks draws as its space.
    pub fn glyph(&self, ch: char) -> Option<&Glyph> {
        self.lookup(ch as u32).or_else(|| self.glyph_space())
    }

    fn glyph_space(&self) -> Option<&Glyph> {
        self.lookup(u32::from(b' '))
    }

    /// Pen advance of `s` in pixels (the sum of the glyph advances).
    pub fn width(&self, s: &str) -> i32 {
        s.chars().map(|c| self.glyph(c).map_or(0, |g| i32::from(g.adv))).sum()
    }

    /// Upper bound of `width` for the layout checks of the build: exact for ASCII, a character
    /// outside it counts as an 'm'.
    pub const fn width_bound(&self, s: &str) -> i32 {
        let (mut sum, mut i) = (0, 0);
        while i < s.len() {
            let b = s.as_bytes()[i];
            let c = if b.is_ascii() { b } else { b'm' };
            if b & 0xC0 != 0x80 {
                sum += self.glyphs[(c - self.first) as usize].adv as i32;
            }
            i += 1;
        }
        sum
    }

    /// Every character the face has a glyph record for (host decoders match a dump against these,
    /// `read_bar`).
    #[cfg(any(test, feature = "test-support"))]
    pub fn chars(&self) -> impl Iterator<Item = char> + '_ {
        let dense = self
            .glyphs
            .iter()
            .enumerate()
            .filter(|(_, g)| g.adv != 0)
            .map(|(i, _)| u32::from(self.first) + i as u32);
        dense.chain(self.extras.iter().map(|(c, _)| u32::from(*c))).filter_map(char::from_u32)
    }

    /// Advance and ink of `ch` exactly as `text` draws it: the pen advance, and `ink` called with
    /// (dx, dy) of every set pixel from the pen x and the baseline row. None when the face has no
    /// record of `ch` itself (no space fallback).
    #[cfg(any(test, feature = "test-support"))]
    pub fn glyph_ink(&self, ch: char, mut ink: impl FnMut(i32, i32)) -> Option<i32> {
        let g = self.lookup(ch as u32)?;
        for i in 0..g.w as usize * g.h as usize {
            if self.ink(g, i) {
                ink(
                    i32::from(g.dx) + (i % g.w as usize) as i32,
                    i32::from(g.dy) + (i / g.w as usize) as i32,
                );
            }
        }
        Some(i32::from(g.adv))
    }

    /// Flash bytes of the table: the bits + the dense records + the extras entries.
    #[cfg(test)]
    pub const fn table_bytes(&self) -> usize {
        self.bits.len() + core::mem::size_of_val(self.glyphs) + core::mem::size_of_val(self.extras)
    }

    /// Bit `i` (row-major inside the glyph's w x h box) of glyph `g` set.
    #[inline(always)] // the pixel loop of `text`
    fn ink(&self, g: &Glyph, i: usize) -> bool {
        let byte = self.bits[g.off as usize + i / 8];
        (byte >> (7 - i % 8)) & 1 != 0
    }
}

/// The S face of the fresh look (own drawing H1, `faces/H1_S.txt`).
pub const FACE_S: &PFont = &crate::face_tables::FACE_S;
/// The M face of the fresh look (own drawing H1, `faces/H1_M.txt`).
pub const FACE_M: &PFont = &crate::face_tables::FACE_M;
/// The XL face of the fresh look (own drawing H1, `faces/H1_XL.txt`).
pub const FACE_XL: &PFont = &crate::face_tables::FACE_XL;

/// Text with the pen at (x, baseline `base`); returns the advance. Only the glyph rows inside the
/// band `f` holds are visited (a line that misses the band costs the row test only).
pub fn text(f: &mut Frame, face: &PFont, s: &str, x: i32, base: i32, c: Code) -> i32 {
    let (band0, band1) = (f.y0() as i32, (f.y0() + BAND_ROWS) as i32);
    let mut pen = x;
    for ch in s.chars() {
        let Some(g) = face.glyph(ch) else { continue };
        let (gx, gy, w, h) =
            (pen + i32::from(g.dx), base + i32::from(g.dy), i32::from(g.w), i32::from(g.h));
        // the columns of the glyph on the screen; each glyph row starts at its bit offset
        let (col0, col1) = ((-gx).max(0), w.min(WIDTH as i32 - gx));
        for r in gy.max(band0)..(gy + h).min(band1) {
            let row = f.row_mut(r as usize);
            let row_bit = ((r - gy) * w) as usize;
            for col in col0..col1 {
                if face.ink(g, row_bit + col as usize) {
                    nib_set(row, (gx + col) as usize, c.0);
                }
            }
        }
        pen += i32::from(g.adv);
    }
    pen - x
}

/// Text centred between x0 and x1 (inclusive).
pub fn text_c(f: &mut Frame, face: &PFont, s: &str, x0: i32, x1: i32, base: i32, c: Code) {
    let w = face.width(s);
    text(f, face, s, x0 + (x1 - x0 + 1 - w) / 2, base, c);
}

/// Text ending at `x_end` (the last pen position + 1).
pub fn text_r(f: &mut Frame, face: &PFont, s: &str, x_end: i32, base: i32, c: Code) {
    text(f, face, s, x_end - face.width(s), base, c);
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use crate::face_tables::{FACE_M, FACE_S, FACE_XL};
    use std::vec::Vec;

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
    /// The glyphs of a glyph text file (mcu/ui/faces/*.txt): (code, advance, ink pixels from the
    /// pen at the baseline; the '<' row is y = -1). The generator reads the same files; this reads
    /// them again on its own.
    #[expect(
        clippy::type_complexity,
        reason = "the tuple / closure type is the shape of one table row or callback, read once at this place; an alias used once only adds an indirection"
    )]
    fn txt_glyphs(text: &str) -> Vec<(u32, i32, Vec<(i32, i32)>)> {
        let mut out = Vec::new();
        let flush = |out: &mut Vec<_>, cur: &mut Option<(u32, i32, Vec<&str>)>| {
            if let Some((code, adv, rows)) = cur.take() {
                let base = rows.iter().position(|r| r.ends_with('<')).unwrap() as i32;
                let mut ink = Vec::new();
                for (r, row) in rows.iter().enumerate() {
                    for (x, c) in row.trim_end_matches('<').trim_end().chars().enumerate() {
                        if c == '#' {
                            ink.push((x as i32, r as i32 - base - 1));
                        }
                    }
                }
                out.push((code, adv, ink));
            }
        };
        let mut cur: Option<(u32, i32, Vec<&str>)> = None;
        for line in text.lines() {
            let s = line.trim();
            if s == "#" || (s.starts_with("# ") && s != "# <") || s.starts_with("FACE ") {
                continue;
            }
            if s.is_empty() {
                flush(&mut out, &mut cur);
            } else if let Some(head) = s.strip_prefix("U+") {
                flush(&mut out, &mut cur);
                let w: Vec<&str> = head.split_whitespace().collect();
                cur = Some((
                    u32::from_str_radix(w[0], 16).unwrap(),
                    w[2].parse().unwrap(),
                    Vec::new(),
                ));
            } else if let Some((_, _, rows)) = cur.as_mut() {
                rows.push(s);
            }
        }
        flush(&mut out, &mut cur);
        out
    }

    /// The generated tables are exactly the glyph text files of mcu/ui/faces.
    #[test]
    fn tables_equal_the_glyph_text_files() {
        let faces = [
            (&FACE_S, include_str!("../faces/H1_S.txt"), 100),
            (&FACE_M, include_str!("../faces/H1_M.txt"), 100),
            (&FACE_XL, include_str!("../faces/H1_XL.txt"), 15),
        ];
        for (face, text, n) in faces {
            let bdf = txt_glyphs(text);
            let codes: Vec<char> = face.chars().collect();
            assert_eq!(codes.len(), n);
            for ch in codes {
                let (_, adv, ink) = bdf
                    .iter()
                    .find(|g| g.0 == ch as u32)
                    .unwrap_or_else(|| panic!("{ch:?} not in its glyph text"));
                let mut got = Vec::new();
                assert_eq!(
                    face.glyph_ink(ch, |x, y| got.push((x, y))),
                    Some(*adv),
                    "{ch:?} advance"
                );
                assert_eq!(&got, ink, "{ch:?} ink");
            }
        }
    }
}
