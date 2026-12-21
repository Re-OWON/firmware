//! `uirender --read-bar <dump.txt>`: the four bar slots of a FRAME? dump, read by glyph matching with the
//! product's own faces at the product's own cell geometry; one JSON line
//! `{"look":"fresh"|"stock"|"none","slots":[{"titles":[..],"values":[..],"unexplained":n}x4],"page":"p/n"|null}`.
//!
//! No guessed OCR: a run of ink that no glyph string explains rejects its line (the line is left out and its pixels count
//! in `unexplained`), a cell whose string is not ambiguity-free (two different strings draw the same pixels at the centred
//! pen) is rejected too (one exception: strings that differ only by `I` / `l` at index 0 read as the one with the capital `I`,
//! the face draws both alike and the product's menu strings start with `I`).
//! What it reads from the product (nothing is copied):
//!   fresh: `ui::tray` (TOP, TITLE_BASE, VALUE_BASE, TITLE_ONLY_BASE, `chevron_pixels`), `ui::softkeys::box_cols` (cell k = box k),
//!          `ui::face::T2.s` through `PFont::chars` / `glyph_ink` (the table is never read directly), colours `ui::carbon`.
//!   stock: `ui::softkeys` (MENU_Y0, BOX_TOP, BOX_BOTTOM, TITLE_BASELINE, VALUE_BASELINE, BOX_CHARS, box_cols) and the
//!          6 x 12 font `ui::draw::FONT` (embedded-graphics FONT_6X12), colours `ui::stock` (BACKGROUND, LIGHT_GREY).
//! The look is read from the dump itself (the gaps between the boxes: fresh = GROUND, stock = BLACK), so one binary reads
//! recorded stock dumps and fresh ones.

use std::collections::{HashMap, HashSet};
use std::{fs, path::Path};
use ui::face::{PFont, T2};
use ui::softkeys::{self, box_cols};
use ui::{carbon, stock, tray, Code};

const W: usize = 320;
const H: usize = 240;
/// Rows the reader needs (the stock bar top is the highest of both looks' bar rows).
const FIRST_ROW: usize = softkeys::MENU_Y0 as usize;
/// Search effort cap of one line explanation (nodes); beyond it the line is rejected, never guessed.
const NODE_CAP: usize = 400_000;

pub type Rows = Vec<[u8; W]>;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Look {
    Fresh,
    Stock,
    None,
}

#[derive(Default, Debug, PartialEq)]
pub struct Slot {
    pub titles: Vec<String>,
    pub values: Vec<String>,
    /// Ink pixels of the slot that no accepted line explains (0 = everything read).
    pub unexplained: usize,
}

#[derive(Debug)]
pub struct Bar {
    pub look: Look,
    pub slots: Vec<Slot>,
}

impl Bar {
    /// The page marker "p/n": the Page cell's value (fresh) or the page box text (stock) of slot 3.
    pub fn page(&self) -> Option<String> {
        let s = self.slots.get(3)?;
        s.titles.iter().chain(s.values.iter()).find(|t| is_page(t)).cloned()
    }

    pub fn json(&self) -> String {
        let list = |v: &[String]| format!("[{}]", v.iter().map(|t| quote(t)).collect::<Vec<_>>().join(","));
        let slots: Vec<String> = self
            .slots
            .iter()
            .map(|s| format!("{{\"titles\":{},\"values\":{},\"unexplained\":{}}}", list(&s.titles), list(&s.values), s.unexplained))
            .collect();
        let look = match self.look {
            Look::Fresh => "fresh",
            Look::Stock => "stock",
            Look::None => "none",
        };
        format!("{{\"look\":\"{look}\",\"slots\":[{}],\"page\":{}}}", slots.join(","), self.page().map_or("null".to_string(), |p| quote(&p)))
    }
}

fn is_page(t: &str) -> bool {
    let b = t.as_bytes();
    b.len() == 3 && b[0].is_ascii_digit() && b[1] == b'/' && b[2].is_ascii_digit()
}

fn quote(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// The F rows of a FRAME? dump (`F <y:3> <320 hex>`); rows the dump lacks stay 0. Err when a bar row is missing.
pub fn parse(text: &str) -> Result<Rows, String> {
    let mut rows: Rows = vec![[0; W]; H];
    let mut seen = vec![false; H];
    for line in text.lines() {
        let mut w = line.split_whitespace();
        if w.next() != Some("F") {
            continue;
        }
        let (Some(y), Some(hex)) = (w.next().and_then(|y| y.parse::<usize>().ok()), w.next()) else { continue };
        if y >= H || hex.len() != W {
            return Err(format!("F row {y}: {} hex digits, want {W}", hex.len()));
        }
        for (x, c) in hex.chars().enumerate() {
            rows[y][x] = c.to_digit(16).ok_or_else(|| format!("F row {y}: bad hex digit {c:?}"))? as u8;
        }
        seen[y] = true;
    }
    match (FIRST_ROW..H).find(|&y| !seen[y]) {
        Some(y) => Err(format!("bar row {y} missing in the dump")),
        None => Ok(rows),
    }
}

fn at(r: &Rows, x: i32, y: i32) -> Option<u8> {
    (x >= 0 && y >= 0 && (x as usize) < W && (y as usize) < H).then(|| r[y as usize][x as usize])
}

/// The look of the bar the dump shows: the gap columns between and around the boxes carry the look's bar ground (fresh:
/// GROUND over the tray rows, stock: BLACK over the bar rows) and some box is filled as the look fills its boxes.
pub fn detect(r: &Rows) -> Look {
    let gaps = (0..4).flat_map(|k| [box_cols(k).0 - 1, box_cols(k).1 + 1]);
    let all = |y: i32, c: Code| gaps.clone().all(|x| at(r, x, y) == Some(c.value()));
    let any_box = |y: i32, fills: &[Code]| (0..4).any(|k| at(r, box_cols(k).0, y).is_some_and(|v| fills.iter().any(|c| c.value() == v)));
    let ty = tray::TOP + 12;
    if all(ty, carbon::GROUND) && any_box(ty, &[carbon::SURFACE, Code::WHITE]) {
        return Look::Fresh;
    }
    let sy = softkeys::BOX_TOP + 5;
    if all(sy, Code::BLACK) && any_box(sy, &[stock::BACKGROUND]) {
        return Look::Stock;
    }
    Look::None
}

pub fn read(r: &Rows) -> Bar {
    let look = detect(r);
    let slots = (0..4)
        .map(|k| match look {
            Look::Fresh => fresh_slot(r, k),
            Look::Stock => stock_slot(r, k),
            Look::None => Slot::default(),
        })
        .collect();
    Bar { look, slots }
}

// ------------------------------------------------------------------------------------------------------ fresh: face text
type Px = (i32, i32);

/// One face's glyphs as the pen sees them: (char, advance, ink offsets from pen x / baseline).
struct FaceGlyphs {
    glyphs: Vec<(char, i32, Vec<Px>)>,
    dx_min: i32,
}

impl FaceGlyphs {
    fn of(face: &PFont) -> FaceGlyphs {
        let glyphs: Vec<(char, i32, Vec<Px>)> = face
            .chars()
            .filter_map(|c| {
                let mut ink = Vec::new();
                let adv = face.glyph_ink(c, |dx, dy| ink.push((dx, dy)))?;
                Some((c, adv, ink))
            })
            .collect();
        let dx_min = glyphs.iter().flat_map(|g| g.2.iter().map(|p| p.0)).min().unwrap_or(0);
        FaceGlyphs { glyphs, dx_min }
    }
}

struct Search<'a> {
    fg: &'a FaceGlyphs,
    ink: &'a HashSet<Px>,
    /// Pixels of the other text colour of the cell: drawn after this line, so a glyph pixel of this line may sit under them.
    hidden: &'a HashSet<Px>,
    base: i32,
    x0: i32,
    x1: i32,
    start: i32,
    covered: HashMap<Px, u32>,
    uncovered: usize,
    text: String,
    found: HashSet<String>,
    nodes: usize,
}

impl Search<'_> {
    fn step(&mut self, pen: i32) {
        self.nodes += 1;
        if self.nodes > NODE_CAP {
            return;
        }
        if self.uncovered == 0 {
            // the string is complete: the pen start must be the product's centring of its width (face::text_c)
            let w = pen - self.start;
            if !self.text.is_empty() && self.start == self.x0 + (self.x1 - self.x0 + 1 - w) / 2 {
                self.found.insert(self.text.clone());
            }
            return;
        }
        if self.text.len() > 24 {
            return;
        }
        let left = self.ink.iter().filter(|p| self.covered.get(*p).copied().unwrap_or(0) == 0).map(|p| p.0).min().unwrap();
        if left < pen + self.fg.dx_min {
            return; // no later glyph reaches back to it
        }
        let fg = self.fg;
        for (c, adv, px) in &fg.glyphs {
            if px.is_empty() {
                if *c == ' ' && !self.text.is_empty() {
                    self.text.push(' ');
                    self.step(pen + adv);
                    self.text.pop();
                }
                continue;
            }
            if !px.iter().all(|&(dx, dy)| self.ink.contains(&(pen + dx, self.base + dy)) || self.hidden.contains(&(pen + dx, self.base + dy))) {
                continue;
            }
            let fresh = px.iter().filter(|&&(dx, dy)| self.ink.contains(&(pen + dx, self.base + dy)) && self.covered.get(&(pen + dx, self.base + dy)).copied().unwrap_or(0) == 0).count();
            if fresh == 0 {
                continue;
            }
            for &(dx, dy) in px {
                if self.ink.contains(&(pen + dx, self.base + dy)) {
                    *self.covered.entry((pen + dx, self.base + dy)).or_insert(0) += 1;
                }
            }
            self.uncovered -= fresh;
            self.text.push(*c);
            self.step(pen + adv);
            self.text.pop();
            self.uncovered += fresh;
            for &(dx, dy) in px {
                if let Some(n) = self.covered.get_mut(&(pen + dx, self.base + dy)) {
                    *n -= 1;
                }
            }
        }
    }
}

/// The one string whose glyphs, centred in x0..=x1 on `base`, draw exactly `ink`; None = no string, several strings, or too
/// much search (the line is rejected). Empty ink = Some("").
fn explain(fg: &FaceGlyphs, ink: &HashSet<Px>, hidden: &HashSet<Px>, base: i32, x0: i32, x1: i32) -> Option<String> {
    if ink.is_empty() {
        return Some(String::new());
    }
    let xmin = ink.iter().map(|p| p.0).min().unwrap();
    let mut found = HashSet::new();
    for start in xmin - 16..=xmin + 1 {
        let mut s = Search {
            fg,
            ink,
            hidden,
            base,
            x0,
            x1,
            start,
            covered: HashMap::new(),
            uncovered: ink.len(),
            text: String::new(),
            found: HashSet::new(),
            nodes: 0,
        };
        s.step(start);
        if s.nodes > NODE_CAP {
            return None;
        }
        found.extend(s.found);
    }
    // The S face draws `I` and `l` with the same pixels, so a string that starts with either reads twice; the product's
    // menu strings (Invert, Input, Interval, Image bmp, IMAGE3) start with the capital, so that reading is the answer.
    if found.len() == 2 {
        let mut two: Vec<String> = found.iter().cloned().collect();
        two.sort(); // 'I' sorts before 'l'
        if two[0].starts_with('I') && two[1].starts_with('l') && two[0][1..] == two[1][1..] {
            return Some(two.swap_remove(0));
        }
    }
    (found.len() == 1).then(|| found.into_iter().next().unwrap())
}

fn fresh_slot(r: &Rows, k: i32) -> Slot {
    let fg = FaceGlyphs::of(T2.s);
    let (x0, x1) = box_cols(k);
    let (y0, y1) = (tray::TOP + 1, tray::TOP + 23);
    let fill = at(r, x0, y0).unwrap_or(0);
    let selected = fill == Code::WHITE.value();
    let mut slot = Slot::default();
    if !selected && fill != carbon::SURFACE.value() {
        // not a tray cell: whatever is there is not read
        slot.unexplained = (y0..=y1).flat_map(|y| (x0..=x1).map(move |x| (x, y))).filter(|&(x, y)| at(r, x, y) != Some(fill)).count();
        return slot;
    }
    // ink classes of the cell: unselected GREY2 = title, WHITE = value; selected BLACK = title and / or value
    let (title_ink, value_ink) = if selected { (Code::BLACK, Code::BLACK) } else { (carbon::GREY2, Code::WHITE) };
    let mut class: HashMap<u8, HashSet<Px>> = HashMap::new();
    for y in y0..=y1 {
        for x in x0..=x1 {
            let v = at(r, x, y).unwrap();
            if v != fill {
                class.entry(v).or_default().insert((x, y));
            }
        }
    }
    for (v, px) in &class {
        if *v != title_ink.value() && *v != value_ink.value() {
            slot.unexplained += px.len(); // a colour the tray cell does not draw text in
        }
    }
    let chevron = tray::chevron_pixels(x1);
    let mut chevron_seen = false;
    let (tb, vb) = (tray::TITLE_BASE, tray::VALUE_BASE);
    let none = HashSet::new();
    let read_line = |ink: &HashSet<Px>, hidden: &HashSet<Px>, base: i32, into_title: bool, slot: &mut Slot| -> bool {
        match explain(&fg, ink, hidden, base, x0, x1) {
            Some(t) => {
                if !t.is_empty() {
                    if into_title { slot.titles.push(t) } else { slot.values.push(t) }
                }
                true
            }
            None => {
                slot.unexplained += ink.len();
                false
            }
        }
    };
    if selected {
        let ink = class.remove(&title_ink.value()).unwrap_or_default();
        // one line at the title baseline, one at the value baseline, else the two lines split at the row between them
        if let Some(t) = explain(&fg, &ink, &none, tb, x0, x1) {
            if !t.is_empty() {
                slot.titles.push(t);
            }
        } else if let Some(t) = explain(&fg, &ink, &none, tray::TITLE_ONLY_BASE, x0, x1) {
            // a title-only cell: its one line, vertically centred
            if !t.is_empty() {
                slot.titles.push(t);
            }
        } else if let Some(t) = explain(&fg, &ink, &none, vb, x0, x1) {
            slot.values.push(t);
        } else {
            // the empty row between the two lines (tray.rs: title descenders end at TOP+11, value caps start at TOP+13); the mean of the two baselines (TOP+15) cut the value's cap rows
            let mid = tray::TOP + 12;
            let (up, down): (HashSet<Px>, HashSet<Px>) = ink.iter().partition(|p| p.1 <= mid);
            read_line(&up, &none, tb, true, &mut slot);
            read_line(&down, &none, vb, false, &mut slot);
        }
    } else {
        // the value is drawn after the title: its ink may hide a title pixel (a descender under the value's top row)
        let value_px = class.remove(&Code::WHITE.value()).unwrap_or_default();
        let mut title = class.remove(&carbon::GREY2.value()).unwrap_or_default();
        if chevron.iter().all(|p| title.contains(p)) {
            let mut rest = title.clone();
            for p in &chevron {
                rest.remove(p);
            }
            if explain(&fg, &rest, &value_px, tb, x0, x1).is_some() {
                title = rest;
                chevron_seen = true;
            }
        }
        if title.is_empty() && !value_px.is_empty() && explain(&fg, &value_px, &none, tray::TITLE_ONLY_BASE, x0, x1).is_some() {
            // a title-only cell: WHITE ink alone at the centred baseline (the GREY2 / TITLE_BASE path above stays for the
            // recorded dumps and the two-line cells)
            read_line(&value_px, &none, tray::TITLE_ONLY_BASE, true, &mut slot);
        } else {
            read_line(&title, &value_px, tb, true, &mut slot);
            read_line(&value_px, &none, vb, false, &mut slot);
        }
    }
    if chevron_seen {
        slot.values.push(">".to_string()); // the stock Sub box shows ">" on its value line: same slot shape
    }
    slot
}

// ------------------------------------------------------------------------------------------------------ stock: FONT_6X12
const CELL_W: i32 = 6;
const CELL_H: i32 = 12;
/// FONT_6X12: glyph top = baseline - BASE_ROW (ui::draw::FONT drawn with `Text::new` at the baseline).
const BASE_ROW: i32 = 9;

struct Cell([u8; CELL_H as usize]);

impl embedded_graphics::geometry::OriginDimensions for Cell {
    fn size(&self) -> embedded_graphics::geometry::Size {
        embedded_graphics::geometry::Size::new(CELL_W as u32, CELL_H as u32)
    }
}

impl embedded_graphics::draw_target::DrawTarget for Cell {
    type Color = embedded_graphics::pixelcolor::BinaryColor;
    type Error = std::convert::Infallible;
    fn draw_iter<I: IntoIterator<Item = embedded_graphics::Pixel<Self::Color>>>(&mut self, pixels: I) -> Result<(), Self::Error> {
        for embedded_graphics::Pixel(p, c) in pixels {
            if c == embedded_graphics::pixelcolor::BinaryColor::On && (0..CELL_W).contains(&p.x) && (0..CELL_H).contains(&p.y) {
                self.0[p.y as usize] |= 1 << (CELL_W - 1 - p.x);
            }
        }
        Ok(())
    }
}

/// ASCII glyph bitmaps of the product's bar font (row masks, bit 5 = left column); the first char of equal bitmaps wins.
fn font_cells() -> HashMap<[u8; CELL_H as usize], char> {
    use embedded_graphics::{mono_font::MonoTextStyle, pixelcolor::BinaryColor, prelude::*, text::Text};
    let mut m = HashMap::new();
    for code in 32u8..127 {
        let mut cell = Cell([0; CELL_H as usize]);
        let s = (code as char).to_string();
        Text::new(&s, Point::new(0, BASE_ROW), MonoTextStyle::new(ui::draw::FONT, BinaryColor::On)).draw(&mut cell).unwrap();
        m.entry(cell.0).or_insert(code as char);
    }
    m
}

fn stock_cell(r: &Rows, x: i32, top: i32, ink: u8) -> [u8; CELL_H as usize] {
    let mut bm = [0u8; CELL_H as usize];
    for (dy, row) in bm.iter_mut().enumerate() {
        for dx in 0..CELL_W {
            if at(r, x + dx, top + dy as i32) == Some(ink) {
                *row |= 1 << (CELL_W - 1 - dx);
            }
        }
    }
    bm
}

/// One bar line of a stock box (cells of 6 px on rows baseline-9 ..= baseline+2): Ok(None) no ink, Ok(Some(text)) read,
/// Err(()) ink no glyph string explains (the line is rejected). `cells` = the pixels the accepted line's cells cover.
fn stock_line(r: &Rows, font: &HashMap<[u8; 12], char>, slot: i32, baseline: i32, ink: Code, covered: &mut HashSet<Px>) -> Result<Option<String>, ()> {
    let (bx0, bx1) = box_cols(slot);
    let (mut x0, mut x1) = (bx0, bx1);
    let top = baseline - BASE_ROW;
    let rows = top..top + CELL_H;
    if ink == stock::BACKGROUND {
        // the highlighted value: BACKGROUND text on the LIGHT_GREY block, read only inside the block
        let grey: Vec<i32> = rows.clone().flat_map(|y| (x0..=x1).map(move |x| (x, y))).filter(|&(x, y)| at(r, x, y) == Some(stock::LIGHT_GREY.value())).map(|p| p.0).collect();
        let (Some(&lo), Some(&hi)) = (grey.iter().min(), grey.iter().max()) else { return Ok(None) };
        (x0, x1) = (lo, hi);
    }
    let inks: Vec<Px> = rows.clone().flat_map(|y| (x0..=x1).map(move |x| (x, y))).filter(|&(x, y)| at(r, x, y) == Some(ink.value())).collect();
    if inks.is_empty() {
        return Ok(None);
    }
    if inks.len() > 6 * 12 * 12 {
        return Err(());
    }
    let xmin = inks.iter().map(|p| p.0).min().unwrap();
    let xmax = inks.iter().map(|p| p.0).max().unwrap();
    let mut found: Vec<(i32, String)> = Vec::new();
    for start in (x0 - 2).max(xmin - 5)..=xmin {
        let n = (xmax - start) / CELL_W + 1;
        if !(1..=13).contains(&n) {
            continue;
        }
        let mut text = String::new();
        let mut ok = true;
        for k in 0..n {
            match font.get(&stock_cell(r, start + k * CELL_W, top, ink.value())) {
                Some(c) => text.push(*c),
                None => {
                    ok = false;
                    break;
                }
            }
        }
        if !ok || text.trim().is_empty() {
            continue;
        }
        // product centring: softkeys::centred (plain) or softkeys::highlighted (block text at hx + 2)
        let w = CELL_W * n;
        let box_w = bx1 - bx0 + 1;
        let centred = bx0 + (box_w - w) / 2;
        let hl = bx0 + (box_w - (w + 4)) / 2 + 2;
        if start == centred || start == hl {
            found.push((start, text));
        }
    }
    match found.first() {
        None => Err(()),
        Some((start, text)) => {
            let n = text.chars().count() as i32;
            for y in rows {
                for x in *start..*start + n * CELL_W {
                    if at(r, x, y) == Some(ink.value()) {
                        covered.insert((x, y));
                    }
                }
            }
            Ok(Some(text.trim_end().to_string()))
        }
    }
}

fn stock_slot(r: &Rows, k: i32) -> Slot {
    let font = font_cells();
    let (tb, vb) = (softkeys::TITLE_BASELINE, softkeys::VALUE_BASELINE);
    let mut slot = Slot::default();
    let mut covered = HashSet::new();
    for base in [(tb + vb) / 2, tb, vb] {
        for ink in [Code::WHITE, stock::BACKGROUND] {
            // a two-line box's middle window overlaps its own lines: that window is only a candidate, never a rejection
            if let Ok(Some(t)) = stock_line(r, &font, k, base, ink, &mut covered) {
                if base == vb { slot.values.push(t) } else { slot.titles.push(t) }
            }
        }
    }
    // WHITE ink in the box not covered by any accepted line (and BACKGROUND text on a LIGHT_GREY block likewise)
    let (x0, x1) = box_cols(k);
    let grey_rows: Vec<i32> = (softkeys::BOX_TOP..=softkeys::BOX_BOTTOM)
        .filter(|&y| (x0..=x1).any(|x| at(r, x, y) == Some(stock::LIGHT_GREY.value())))
        .collect();
    let (gx0, gx1) = {
        let g: Vec<i32> = grey_rows.iter().flat_map(|&y| (x0..=x1).filter(move |&x| at(r, x, y) == Some(stock::LIGHT_GREY.value()))).collect();
        (g.iter().copied().min().unwrap_or(1), g.iter().copied().max().unwrap_or(0))
    };
    for y in softkeys::BOX_TOP..=softkeys::BOX_BOTTOM {
        for x in x0..=x1 {
            let v = at(r, x, y);
            let loose = v == Some(Code::WHITE.value()) || (v == Some(stock::BACKGROUND.value()) && grey_rows.contains(&y) && (gx0..=gx1).contains(&x));
            if loose && !covered.contains(&(x, y)) {
                slot.unexplained += 1;
            }
        }
    }
    slot
}

/// `--read-bar`: print the JSON line; exit 0 (a rejected line is data, not an error), 1 on an unreadable dump.
pub fn run(dump: &Path) -> i32 {
    let text = match fs::read(dump) {
        Ok(t) => String::from_utf8_lossy(&t).into_owned(),
        Err(e) => {
            eprintln!("read-bar: {}: {e}", dump.display());
            return 1;
        }
    };
    match parse(&text) {
        Ok(rows) => {
            println!("{}", read(&rows).json());
            0
        }
        Err(e) => {
            eprintln!("read-bar: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ui::menu::{Key, Setting, UserSettings};

    /// The rows of the product's menu after `keys`, drawn over the product scope screen through `ui::screen::draw`
    /// (as `--bar-dumps`).
    fn menu_rows(keys: &[Key]) -> Rows {
        menu_rows_set(keys, |_| ())
    }

    /// `menu_rows` with settings put in first (`set`), as the menu finds them when the keys open it.
    fn menu_rows_set(keys: &[Key], set: impl FnOnce(&mut UserSettings)) -> Rows {
        let (m, u, _) = crate::uic_dumps::menu_after(keys, set);
        let fx = ui::fixture::Fixture::default();
        let s = fx.screen(ui::screen::Page::Scope, &m, &u, ui::screen::Overlay::None);
        let img = crate::render(|b| ui::screen::draw(b, &s, false));
        (0..H).map(|y| std::array::from_fn(|x| img.get(x, y).value())).collect()
    }

    fn want() -> Look {
        if cfg!(feature = "ui-stock") { Look::Stock } else { Look::Fresh }
    }

    /// (title, value) of slot k, "" when the line is absent; the chevron / page value of the looks are not compared here.
    fn tv(b: &Bar, k: usize) -> (String, String) {
        (b.slots[k].titles.first().cloned().unwrap_or_default(), b.slots[k].values.first().cloned().unwrap_or_default())
    }

    /// The product's own Trigger page 1 and the Save > File page read back as drawn, in the look this binary is built for.
    #[test]
    fn product_menus_read_back() {
        let b = read(&menu_rows(&[Key::Trigger]));
        assert_eq!(b.look, want());
        assert_eq!([tv(&b, 0), tv(&b, 1), tv(&b, 2)], [("Source", "CH1"), ("Coupling", "DC"), ("Type", "Auto")].map(|(t, v)| (t.to_string(), v.to_string())));
        assert_eq!(b.page().as_deref(), Some("1/4"));
        assert!(b.slots.iter().all(|s| s.unexplained == 0), "{b:?}");
        let b = read(&menu_rows(&[Key::Save, Key::F3]));
        assert_eq!([tv(&b, 0).0, tv(&b, 1).0, tv(&b, 3).0], ["Type", "File no.", "Save"].map(String::from));
        assert!(b.slots.iter().all(|s| s.unexplained == 0), "{b:?}");
        assert_eq!(b.page(), None);
        // A time option with the look's micro (fresh "μ" of the menu face, stock "u"); Edge = Holdoff alone on page 4
        let t200us = (0..fpgamap::acq::TRIG_TIMES).position(|i| fpgamap::acq::trig_time_ns(i) == 200_000).unwrap();
        let holdoff_200us = |u: &mut UserSettings| u.set(Setting::TriggerHoldoff, t200us as u8 + 1); // index 0 = Off, then every Time option
        let b = read(&menu_rows_set(&[Key::Trigger, Key::F4, Key::F4, Key::F4], holdoff_200us));
        assert_eq!(tv(&b, 0), ("Holdoff".to_string(), if cfg!(feature = "ui-stock") { "200 us" } else { "200μs" }.to_string()));
        assert_eq!(b.page().as_deref(), Some("4/4"));
        assert!(b.slots.iter().all(|s| s.unexplained == 0), "{b:?}");
    }

    /// A selected tray cell with title and value (the DMM page's soft key F1: WHITE fill, one BLACK ink class for both lines) reads back as two
    /// lines: the lines split at the empty row TOP+12 (the mean of the two baselines cut the value's cap rows, Volt / DC read as unexplained).
    #[cfg(not(feature = "ui-stock"))]
    #[test]
    fn selected_two_line_cell_reads_back() {
        let img = crate::render(|b| {
            tray::ground(b);
            tray::cell(b, 0, &tray::Item { title: "Volt", value: "DC", selected: true, chevron: false });
            tray::cell(b, 1, &tray::Item { title: "Input", value: "V", selected: false, chevron: false });
        });
        let rows: Rows = (0..H).map(|y| std::array::from_fn(|x| img.get(x, y).value())).collect();
        let b = read(&rows);
        assert_eq!((tv(&b, 0), tv(&b, 1)), (("Volt".to_string(), "DC".to_string()), ("Input".to_string(), "V".to_string())));
        assert!(b.slots.iter().take(2).all(|s| s.unexplained == 0), "{b:?}");
    }

    /// The strings that start with `I` read back as `I...` although `l...` draws the same pixels; a string with a
    /// real ambiguity elsewhere is still rejected.
    #[test]
    fn leading_capital_i_wins_over_the_l_lookalike() {
        let fg = FaceGlyphs::of(T2.s);
        let (x0, x1, base) = (box_cols(0).0, box_cols(0).1, tray::TITLE_BASE);
        let ink_of = |text: &str| -> HashSet<Px> {
            let mut ink = HashSet::new();
            let mut pen = x0 + (x1 - x0 + 1 - T2.s.width(text)) / 2;
            for c in text.chars() {
                pen += T2.s.glyph_ink(c, |dx, dy| { ink.insert((pen + dx, base + dy)); }).unwrap();
            }
            ink
        };
        for text in ["Invert", "Input", "Interval", "Image bmp", "IMAGE3"] {
            assert_eq!(explain(&fg, &ink_of(text), &HashSet::new(), base, x0, x1).as_deref(), Some(text));
        }
        // the cause: `l` is `I` one pixel to the left with one less advance
        let (mut i, mut l) = (Vec::new(), Vec::new());
        let (ai, al) = (T2.s.glyph_ink('I', |dx, dy| i.push((dx - 1, dy))).unwrap(), T2.s.glyph_ink('l', |dx, dy| l.push((dx, dy))).unwrap());
        assert_eq!((i, ai), (l, al + 1));
    }

    /// No glyph explains ink the font does not draw: the line is rejected (left out, counted), never guessed.
    #[test]
    fn unexplained_ink_rejects_the_line() {
        let mut r = menu_rows(&[Key::Trigger]);
        let ink = if cfg!(feature = "ui-stock") { Code::WHITE.value() } else { carbon::GREY2.value() };
        let base = if cfg!(feature = "ui-stock") { softkeys::TITLE_BASELINE } else { tray::TITLE_BASE };
        // a 3 x 3 block on the title line of slot 0: no glyph of either face draws a filled block
        for (dx, dy) in [(0, 0), (1, 0), (2, 0), (0, 1), (1, 1), (2, 1), (0, 2), (1, 2), (2, 2)] {
            r[(base - 4 + dy) as usize][(box_cols(0).0 + 2 + dx) as usize] = ink;
        }
        let b = read(&r);
        assert!(b.slots[0].titles.is_empty(), "{b:?}");
        assert!(b.slots[0].unexplained > 0, "{b:?}");
        assert_eq!(tv(&b, 1).0, "Coupling");
    }

    /// No bar in the rows (the scope screen alone): look none, four empty slots.
    #[test]
    fn no_bar_reads_none() {
        let img = crate::render(|b| ui::main_screen::reference(b));
        let r: Rows = (0..H).map(|y| std::array::from_fn(|x| img.get(x, y).value())).collect();
        let b = read(&r);
        assert_eq!(b.look, Look::None);
        assert!(b.slots.iter().all(|s| *s == Slot::default()));
    }

    /// The dump text parses back to the rows (the F lines of a FRAME? dump), a missing bar row is an error.
    #[test]
    fn parse_needs_the_bar_rows() {
        let r = menu_rows(&[Key::Trigger]);
        let dump: String = (0..H).map(|y| format!("F {y:03} {}\r\n", r[y].iter().map(|v| format!("{v:x}")).collect::<String>())).collect();
        assert_eq!(parse(&dump).unwrap(), r);
        assert!(parse(&dump.replace("F 230 ", "X 230 ")).is_err());
    }
}
