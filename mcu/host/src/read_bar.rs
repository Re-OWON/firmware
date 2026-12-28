//! `uirender --read-bar <dump.txt>`: the four bar slots of a FRAME? dump, read by glyph matching
//! with the product's own faces at the product's own cell geometry; one JSON line
//! `{"look":"fresh"|"none","slots":[{"titles":[..],"values":[..],"unexplained":n}x4],`
//! `"page":"p/n"|null}`. No guessed OCR: a run of ink that no glyph string explains rejects its
//! line (the line is left out and its pixels count in `unexplained`), and so does a cell whose
//! string is not ambiguity-free (`explain`). Nothing is copied from the product: geometry, faces
//! and colours are read from the `ui` crate (`read`).

use crate::json::quote;
use std::collections::{HashMap, HashSet};
use std::{fs, path::Path};
use ui::face::{FACE_S, PFont};
use ui::softkeys::{self, box_cols};
use ui::{Code, carbon, tray};

const W: usize = 320;
const H: usize = 240;
/// Rows the reader needs (the first row of the menu bar).
const FIRST_ROW: usize = softkeys::MENU_Y0 as usize;
/// Search effort cap of one line explanation (nodes); beyond it the line is rejected, never
/// guessed.
const NODE_CAP: usize = 400_000;
/// The rows a tray cell fills (inside the GROUND strip of `tray::TOP`).
const CELL_ROWS: (i32, i32) = (tray::TOP + 1, tray::TOP + 23);
/// The empty row between the title and the value line of a two-line cell (`ui::tray::TITLE_BASE`
/// docs): the title descenders end above it, the value caps start below it.
const GAP_ROW: i32 = tray::TOP + 12;

pub type Rows = Vec<[u8; W]>;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Look {
    Fresh,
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
    /// The page marker "p/n": the Page cell's value of slot 3.
    pub fn page(&self) -> Option<String> {
        let s = self.slots.get(3)?;
        s.titles.iter().chain(s.values.iter()).find(|t| is_page(t)).cloned()
    }

    pub fn json(&self) -> String {
        let list = |v: &[String]| {
            format!("[{}]", v.iter().map(|t| quote(t)).collect::<Vec<_>>().join(","))
        };
        let slots: Vec<String> = self
            .slots
            .iter()
            .map(|s| {
                format!(
                    "{{\"titles\":{},\"values\":{},\"unexplained\":{}}}",
                    list(&s.titles),
                    list(&s.values),
                    s.unexplained
                )
            })
            .collect();
        let look = match self.look {
            Look::Fresh => "fresh",
            Look::None => "none",
        };
        format!(
            "{{\"look\":\"{look}\",\"slots\":[{}],\"page\":{}}}",
            slots.join(","),
            self.page().map_or("null".to_string(), |p| quote(&p))
        )
    }
}

fn is_page(t: &str) -> bool {
    let b = t.as_bytes();
    b.len() == 3 && b[0].is_ascii_digit() && b[1] == b'/' && b[2].is_ascii_digit()
}

/// The F rows of a FRAME? dump (`F <y:3> <320 hex>`); rows the dump lacks stay 0. Err when a bar
/// row is missing.
pub fn parse(text: &str) -> Result<Rows, String> {
    let mut rows: Rows = vec![[0; W]; H];
    let mut seen = vec![false; H];
    for line in text.lines() {
        let mut w = line.split_whitespace();
        if w.next() != Some("F") {
            continue;
        }
        let (Some(y), Some(hex)) = (w.next().and_then(|y| y.parse::<usize>().ok()), w.next())
        else {
            continue;
        };
        if y >= H {
            return Err(format!("F row {y}: no such row, the screen has rows 0 to {}", H - 1));
        }
        if hex.len() != W {
            return Err(format!("F row {y}: {} hex digits, want {W}", hex.len()));
        }
        for (x, c) in hex.chars().enumerate() {
            rows[y][x] =
                c.to_digit(16).ok_or_else(|| format!("F row {y}: bad hex digit {c:?}"))? as u8;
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

/// The look of the bar the dump shows: the gap columns between and around the boxes carry GROUND
/// over the tray rows and some box is filled as the tray fills its cells.
pub fn detect(r: &Rows) -> Look {
    let gaps = (0..4).flat_map(|k| [box_cols(k).0 - 1, box_cols(k).1 + 1]);
    let all = |y: i32, c: Code| gaps.clone().all(|x| at(r, x, y) == Some(c.value()));
    let any_box = |y: i32, fills: &[Code]| {
        (0..4)
            .any(|k| at(r, box_cols(k).0, y).is_some_and(|v| fills.iter().any(|c| c.value() == v)))
    };
    let ty = GAP_ROW;
    if all(ty, carbon::GROUND) && any_box(ty, &[carbon::SURFACE, Code::WHITE]) {
        return Look::Fresh;
    }
    Look::None
}

/// Reads the bar slots. The bar is detected from the dump itself (the gaps between the boxes =
/// GROUND over the tray rows); a dump without it reads as `none`. What it takes from the `ui`
/// crate: `tray` (TOP, TITLE_BASE, VALUE_BASE, TITLE_ONLY_BASE, `chevron_pixels`),
/// `softkeys::box_cols` (cell k = box k), `face::FACE_S` through `PFont::chars` / `glyph_ink` (the
/// table is never read directly), and the colours of `carbon`.
pub fn read(r: &Rows) -> Bar {
    let look = detect(r);
    let fg = (look == Look::Fresh).then(|| FaceGlyphs::of(FACE_S));
    let slots = (0..4)
        .map(|k| match &fg {
            Some(fg) => fresh_slot(r, k, fg),
            None => Slot::default(),
        })
        .collect();
    Bar { look, slots }
}

// -------------------------------------------------------------------------------- fresh: face text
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
    /// Pixels of the other text colour of the cell: drawn after this line, so a glyph pixel of this
    /// line may sit under them.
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
            // the string is complete: the pen start must be the product's centring of its width
            // (face::text_c)
            let w = pen - self.start;
            if !self.text.is_empty() && self.start == self.x0 + (self.x1 - self.x0 + 1 - w) / 2 {
                self.found.insert(self.text.clone());
            }
            return;
        }
        if self.text.len() > 24 {
            return;
        }
        let Some(left) = self
            .ink
            .iter()
            .filter(|p| self.covered.get(*p).copied().unwrap_or(0) == 0)
            .map(|p| p.0)
            .min()
        else {
            return;
        };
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
            if !px.iter().all(|&(dx, dy)| {
                self.ink.contains(&(pen + dx, self.base + dy))
                    || self.hidden.contains(&(pen + dx, self.base + dy))
            }) {
                continue;
            }
            let fresh = px
                .iter()
                .filter(|&&(dx, dy)| {
                    self.ink.contains(&(pen + dx, self.base + dy))
                        && self.covered.get(&(pen + dx, self.base + dy)).copied().unwrap_or(0) == 0
                })
                .count();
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

/// The one string whose glyphs, centred in x0..=x1 on `base`, draw exactly `ink`; None = no string,
/// several strings, or too much search (the line is rejected). Empty ink = Some(""). Two different
/// strings that draw the same pixels at the centred pen are ambiguous and give None, with one
/// exception: strings that differ only by `I` / `l` at index 0 read as the one with the capital
/// `I`, because the face draws both alike and the product's menu strings start with `I`.
fn explain(
    fg: &FaceGlyphs,
    ink: &HashSet<Px>,
    hidden: &HashSet<Px>,
    base: i32,
    x0: i32,
    x1: i32,
) -> Option<String> {
    let Some(xmin) = ink.iter().map(|p| p.0).min() else {
        return Some(String::new());
    };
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
    // The S face draws `I` and `l` with the same pixels, so a string that starts with either reads
    // twice; the product's menu strings (Invert, Input, Interval, Image bmp, IMAGE3) start with the
    // capital, so that reading is the answer.
    if found.len() == 2 {
        let mut two: Vec<String> = found.iter().cloned().collect();
        two.sort(); // 'I' sorts before 'l'
        if two[0].starts_with('I') && two[1].starts_with('l') && two[0][1..] == two[1][1..] {
            return Some(two.swap_remove(0));
        }
    }
    if found.len() == 1 { found.into_iter().next() } else { None }
}

/// The pixels of a tray cell by colour, the cell's own fill left out.
fn ink_classes(
    r: &Rows,
    (x0, x1): (i32, i32),
    (y0, y1): (i32, i32),
    fill: u8,
) -> HashMap<u8, HashSet<Px>> {
    let mut class: HashMap<u8, HashSet<Px>> = HashMap::new();
    for y in y0..=y1 {
        for x in x0..=x1 {
            let Some(v) = at(r, x, y) else { continue };
            if v != fill {
                class.entry(v).or_default().insert((x, y));
            }
        }
    }
    class
}

/// Reads one line of ink (`ink` under the pixels `hidden` by the other line) at baseline `base`
/// into the title or the value list of `slot`; an ink no glyph row explains counts as unexplained.
/// True when the ink is explained.
fn read_slot_line(
    fg: &FaceGlyphs,
    (x0, x1): (i32, i32),
    (ink, hidden): (&HashSet<Px>, &HashSet<Px>),
    (base, into_title): (i32, bool),
    slot: &mut Slot,
) -> bool {
    match explain(fg, ink, hidden, base, x0, x1) {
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
}

fn fresh_slot(r: &Rows, k: i32, fg: &FaceGlyphs) -> Slot {
    let (x0, x1) = box_cols(k);
    let (y0, y1) = CELL_ROWS;
    let fill = at(r, x0, y0).unwrap_or(0);
    let selected = fill == Code::WHITE.value();
    let mut slot = Slot::default();
    if !selected && fill != carbon::SURFACE.value() {
        // not a tray cell: whatever is there is not read
        slot.unexplained = (y0..=y1)
            .flat_map(|y| (x0..=x1).map(move |x| (x, y)))
            .filter(|&(x, y)| at(r, x, y) != Some(fill))
            .count();
        return slot;
    }
    // ink classes of the cell: unselected GREY2 = title, WHITE = value; selected BLACK = title and
    // / or value
    let (title_ink, value_ink) =
        if selected { (Code::BLACK, Code::BLACK) } else { (carbon::GREY2, Code::WHITE) };
    let mut class = ink_classes(r, (x0, x1), (y0, y1), fill);
    for (v, px) in &class {
        if *v != title_ink.value() && *v != value_ink.value() {
            slot.unexplained += px.len(); // a colour the tray cell does not draw text in
        }
    }
    let chevron = tray::chevron_pixels(x1);
    let mut chevron_seen = false;
    let (tb, vb) = (tray::TITLE_BASE, tray::VALUE_BASE);
    let none = HashSet::new();
    let read_line =
        |ink: &HashSet<Px>, hidden: &HashSet<Px>, base: i32, into_title: bool, slot: &mut Slot| {
            read_slot_line(fg, (x0, x1), (ink, hidden), (base, into_title), slot)
        };
    if selected {
        let ink = class.remove(&title_ink.value()).unwrap_or_default();
        // one line at the title baseline, at the title-only baseline or at the value baseline, else
        // the two lines split at the row between them
        let baselines = [(tb, true), (tray::TITLE_ONLY_BASE, true), (vb, false)];
        let hit = baselines.iter().find_map(|&(base, into_title)| {
            explain(fg, &ink, &none, base, x0, x1).map(|t| (t, into_title))
        });
        if let Some((t, into_title)) = hit {
            if into_title {
                if !t.is_empty() {
                    slot.titles.push(t);
                }
            } else {
                slot.values.push(t);
            }
        } else {
            // the empty row between the two lines (tray.rs: title descenders end at TOP+11, value
            // caps start at TOP+13); the mean of the two baselines (TOP+15) cut the value's cap
            // rows
            let mid = GAP_ROW;
            let (up, down): (HashSet<Px>, HashSet<Px>) = ink.iter().partition(|p| p.1 <= mid);
            read_line(&up, &none, tb, true, &mut slot);
            read_line(&down, &none, vb, false, &mut slot);
        }
    } else {
        // the value is drawn after the title: its ink may hide a title pixel (a descender under the
        // value's top row)
        let value_px = class.remove(&Code::WHITE.value()).unwrap_or_default();
        let mut title = class.remove(&carbon::GREY2.value()).unwrap_or_default();
        if chevron.iter().all(|p| title.contains(p)) {
            let mut rest = title.clone();
            for p in &chevron {
                rest.remove(p);
            }
            if explain(fg, &rest, &value_px, tb, x0, x1).is_some() {
                title = rest;
                chevron_seen = true;
            }
        }
        if title.is_empty()
            && !value_px.is_empty()
            && explain(fg, &value_px, &none, tray::TITLE_ONLY_BASE, x0, x1).is_some()
        {
            // a title-only cell: WHITE ink alone at the centred baseline (the GREY2 / TITLE_BASE
            // path above stays for the recorded dumps and the two-line cells)
            read_line(&value_px, &none, tray::TITLE_ONLY_BASE, true, &mut slot);
        } else {
            read_line(&title, &value_px, tb, true, &mut slot);
            read_line(&value_px, &none, vb, false, &mut slot);
        }
    }
    if chevron_seen {
        // the Sub cell shows ">" on its value line: same slot shape
        slot.values.push(">".to_string());
    }
    slot
}

/// What is wrong with the dump as a whole, one text each (`--read-bar` reads the rows it has and
/// warns): no valid end line, more than one end line (the rows of the later dump win in `parse`),
/// or the payload sum of the F / S lines differs from the end line's (a damaged row; `parse`
/// accepts any hex digit). The end line is `frame::parse_end`, the sum `frame::line_sum`, the
/// decoders of the same dump format.
fn dump_warnings(text: &str) -> Vec<String> {
    use dump_collect::frame::{line_sum, parse_end};
    let ends: Vec<_> = text.lines().filter_map(|l| parse_end(l.trim_end().as_bytes())).collect();
    let sum = text.lines().map(|l| line_sum(l.trim_end().as_bytes())).fold(0u32, u32::wrapping_add);
    match ends.as_slice() {
        [] => vec!["no valid FRAME? end line in the dump; the rows it has are read".to_string()],
        [end] if end.sum != sum => vec![format!(
            "the payload sum of the rows is {sum:x}, the end line says {:x}: a damaged row",
            end.sum
        )],
        [_] => Vec::new(),
        _ => vec![format!(
            "{} FRAME? end lines in the dump: rows of the later dump replace those of the earlier",
            ends.len()
        )],
    }
}

/// `--read-bar`: print the JSON line (a rejected line is data, not an error); an unreadable or
/// malformed dump is the error.
pub fn run(dump: &Path) -> Result<(), String> {
    let bytes = fs::read(dump).map_err(|e| format!("read-bar: {}: {e}", dump.display()))?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let rows = parse(&text).map_err(|e| format!("read-bar: {e}"))?;
    for warning in dump_warnings(&text) {
        eprintln!("read-bar: warning: {warning}");
    }
    println!("{}", read(&rows).json());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ui::menu::{Key, Setting, UserSettings};

    /// The rows of the product's menu after `keys`, drawn over the product scope screen through
    /// `ui::screen::draw` (as `--bar-dumps`).
    fn menu_rows(keys: &[Key]) -> Rows {
        menu_rows_set(keys, |_| ())
    }

    /// `menu_rows` with settings put in first (`set`), as the menu finds them when the keys open
    /// it.
    fn menu_rows_set(keys: &[Key], set: impl FnOnce(&mut UserSettings)) -> Rows {
        let (m, u, _) = crate::uic_dumps::menu_after(keys, set);
        let fx = ui::fixture::Fixture::default();
        let s = fx.screen(ui::screen::Page::Scope, &m, &u, ui::screen::Overlay::None);
        let img = crate::render(|b| ui::screen::draw(b, &s, false));
        (0..H).map(|y| std::array::from_fn(|x| img.get(x, y).value())).collect()
    }

    fn want() -> Look {
        Look::Fresh
    }

    /// (title, value) of slot k, "" when the line is absent; the chevron / page value of the looks
    /// are not compared here.
    fn tv(b: &Bar, k: usize) -> (String, String) {
        (
            b.slots[k].titles.first().cloned().unwrap_or_default(),
            b.slots[k].values.first().cloned().unwrap_or_default(),
        )
    }

    /// The product's own Trigger page 1 and the Save > File page read back as drawn, in the look
    /// this binary is built for.
    #[test]
    fn product_menus_read_back() {
        let b = read(&menu_rows(&[Key::Trigger]));
        assert_eq!(b.look, want());
        assert_eq!(
            [tv(&b, 0), tv(&b, 1), tv(&b, 2)],
            [("Source", "CH1"), ("Coupling", "DC"), ("Type", "Auto")]
                .map(|(t, v)| (t.to_string(), v.to_string()))
        );
        assert_eq!(b.page().as_deref(), Some("1/4"));
        assert!(b.slots.iter().all(|s| s.unexplained == 0), "{b:?}");
        let b = read(&menu_rows(&[Key::Save, Key::F3]));
        assert_eq!(
            [tv(&b, 0).0, tv(&b, 1).0, tv(&b, 3).0],
            ["Type", "File no.", "Save"].map(String::from)
        );
        assert!(b.slots.iter().all(|s| s.unexplained == 0), "{b:?}");
        assert_eq!(b.page(), None);
        // A time option with the micro "μ" of the menu face; Edge = Holdoff, Qualifier on page 4
        let t200us = (0..scope_core::acq::TRIG_TIMES)
            .position(|i| scope_core::acq::trig_time_ns(i) == 200_000)
            .unwrap();
        // index 0 = Off, then every Time option
        let holdoff_200us = |u: &mut UserSettings| u.set(Setting::TriggerHoldoff, t200us as u8 + 1);
        let b = read(&menu_rows_set(&[Key::Trigger, Key::F4, Key::F4, Key::F4], holdoff_200us));
        assert_eq!(tv(&b, 0), ("Holdoff".to_string(), "200μs".to_string()));
        assert_eq!(tv(&b, 1), ("Qualifier".to_string(), "Off".to_string()));
        assert_eq!(b.page().as_deref(), Some("4/4"));
        assert!(b.slots.iter().all(|s| s.unexplained == 0), "{b:?}");
    }

    /// A selected tray cell with title and value (the DMM page's soft key F1: WHITE fill, one BLACK
    /// ink class for both lines) reads back as two lines: the lines split at the empty row TOP+12
    /// (the mean of the two baselines cut the value's cap rows, Volt / DC read as unexplained).
    #[test]
    fn selected_two_line_cell_reads_back() {
        let img = crate::render(|b| {
            tray::ground(b);
            tray::cell(
                b,
                0,
                &tray::Item { title: "Volt", value: "DC", selected: true, chevron: false },
            );
            tray::cell(
                b,
                1,
                &tray::Item { title: "Input", value: "V", selected: false, chevron: false },
            );
        });
        let rows: Rows = (0..H).map(|y| std::array::from_fn(|x| img.get(x, y).value())).collect();
        let b = read(&rows);
        assert_eq!(
            (tv(&b, 0), tv(&b, 1)),
            (("Volt".to_string(), "DC".to_string()), ("Input".to_string(), "V".to_string()))
        );
        assert!(b.slots.iter().take(2).all(|s| s.unexplained == 0), "{b:?}");
    }

    /// A Sub cell (a title and the chevron) reads as the title with ">" as its value, and the
    /// chevron ink is not taken for part of the title.
    #[test]
    fn sub_cell_reads_back_with_its_chevron() {
        let img = crate::render(|b| {
            tray::ground(b);
            tray::cell(
                b,
                0,
                &tray::Item { title: "Volt", value: "", selected: false, chevron: true },
            );
        });
        let rows: Rows = (0..H).map(|y| std::array::from_fn(|x| img.get(x, y).value())).collect();
        let b = read(&rows);
        assert_eq!(tv(&b, 0), ("Volt".to_string(), ">".to_string()));
        assert_eq!(b.slots[0].unexplained, 0, "{b:?}");
    }

    /// The strings that start with `I` read back as `I...` although `l...` draws the same pixels; a
    /// string with a real ambiguity elsewhere is still rejected.
    #[test]
    fn leading_capital_i_wins_over_the_l_lookalike() {
        let fg = FaceGlyphs::of(FACE_S);
        let (x0, x1, base) = (box_cols(0).0, box_cols(0).1, tray::TITLE_BASE);
        let ink_of = |text: &str| -> HashSet<Px> {
            let mut ink = HashSet::new();
            let mut pen = x0 + (x1 - x0 + 1 - FACE_S.width(text)) / 2;
            for c in text.chars() {
                pen += FACE_S
                    .glyph_ink(c, |dx, dy| {
                        ink.insert((pen + dx, base + dy));
                    })
                    .unwrap();
            }
            ink
        };
        for text in ["Invert", "Input", "Interval", "Image bmp", "IMAGE3"] {
            assert_eq!(
                explain(&fg, &ink_of(text), &HashSet::new(), base, x0, x1).as_deref(),
                Some(text)
            );
        }
        // the cause: `l` is `I` one pixel to the left with one less advance
        let (mut i, mut l) = (Vec::new(), Vec::new());
        let (ai, al) = (
            FACE_S.glyph_ink('I', |dx, dy| i.push((dx - 1, dy))).unwrap(),
            FACE_S.glyph_ink('l', |dx, dy| l.push((dx, dy))).unwrap(),
        );
        assert_eq!((i, ai), (l, al + 1));
    }

    /// No glyph explains ink the font does not draw: the line is rejected (left out, counted),
    /// never guessed.
    #[test]
    fn unexplained_ink_rejects_the_line() {
        let mut r = menu_rows(&[Key::Trigger]);
        let ink = carbon::GREY2.value();
        let base = tray::TITLE_BASE;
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
        let img = crate::render(ui::main_screen::reference);
        let r: Rows = (0..H).map(|y| std::array::from_fn(|x| img.get(x, y).value())).collect();
        let b = read(&r);
        assert_eq!(b.look, Look::None);
        assert!(b.slots.iter().all(|s| *s == Slot::default()));
    }

    /// A dump with a damaged digit, with two dumps or with no end line is warned about, a whole one
    /// is not.
    #[test]
    fn dump_warnings_name_a_damaged_or_doubled_dump() {
        let dump = crate::bar_dumps::frame_dump_text(&ui::Image::new());
        assert_eq!(dump_warnings(&dump), Vec::<String>::new());
        let flipped = dump.replacen("F 230 0", "F 230 1", 1);
        assert_ne!(flipped, dump);
        let w = dump_warnings(&flipped);
        assert!(w.len() == 1 && w[0].contains("payload sum"), "{w:?}");
        let w = dump_warnings(&format!("{dump}{dump}"));
        assert!(w.len() == 1 && w[0].contains("2 FRAME? end lines"), "{w:?}");
        let rows_only: String =
            dump.lines().filter(|l| l.starts_with("F ")).collect::<Vec<_>>().join("\n");
        let w = dump_warnings(&rows_only);
        assert!(w.len() == 1 && w[0].contains("no valid FRAME? end line"), "{w:?}");
    }

    /// The dump text parses back to the rows (the F lines of a FRAME? dump), a missing bar row is
    /// an error.
    #[test]
    fn parse_needs_the_bar_rows() {
        let r = menu_rows(&[Key::Trigger]);
        let dump: String = (0..H)
            .map(|y| {
                format!(
                    "F {y:03} {}\r\n",
                    r[y].iter().map(|v| format!("{v:x}")).collect::<String>()
                )
            })
            .collect();
        assert_eq!(parse(&dump).unwrap(), r);
        assert!(parse(&dump.replace("F 230 ", "X 230 ")).is_err());
        // a row number past the screen is named as that, not as a wrong digit count
        let e = parse(&format!("F {H} {}\r\n", "0".repeat(W))).unwrap_err();
        assert!(e.contains("no such row") && !e.contains("hex digits"), "{e}");
        let e = parse("F 239 00\r\n").unwrap_err();
        assert!(e.contains("2 hex digits, want 320"), "{e}");
    }
}
