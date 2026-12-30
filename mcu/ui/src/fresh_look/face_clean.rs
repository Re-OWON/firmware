//! Cleanliness check on the device faces (the same definitions as the host form, here over
//! `PFont::glyph_ink` + the pub `Glyph` fields). A face is clean when its glyph-set metrics agree
//! (stem, x-height, digit advance), no counter is lost, and no two neighbouring glyphs of a drawn
//! string touch: an ink pixel of the left glyph 8-adjacent to or on an ink pixel of the right one
//! at the pen positions of `face::text`. `assert_text` is called from the `put` of the chrome, dmm
//! and gen slot-fit recorders, so every string those pages can show is checked; `face_clean` checks
//! the menu strings.
extern crate std;
use crate::face::{FACE_M, FACE_S, FACE_XL, Glyph, PFont};
use crate::menu::*;
use crate::menu_tests::{each_menu, titles};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::string::String;
use std::vec::Vec;

/// The ink pixels of `ch` as (x, y) from the pen at the baseline, with its advance; None for a
/// character the face lacks.
fn ink_of(f: &PFont, ch: char) -> Option<(i32, Vec<(i32, i32)>)> {
    let mut v = Vec::new();
    let adv = f.glyph_ink(ch, |x, y| v.push((x, y)))?;
    Some((adv, v))
}

/// True when the ink of `l` (pen 0) is 8-adjacent to or overlaps the ink of `r` (pen at the advance
/// of `l`).
fn touches(f: &PFont, l: char, r: char) -> bool {
    let (Some((adv, a)), Some((_, b))) = (ink_of(f, l), ink_of(f, r)) else { return false };
    a.iter().any(|&(ax, ay)| {
        b.iter().any(|&(bx, by)| (ax - (bx + adv)).abs() <= 1 && (ay - by).abs() <= 1)
    })
}

std::thread_local! {
    /// (face table address, left, right) -> touching, so a recorder that puts 10^6 strings pays one
    /// pair test per pair.
    static MEMO: RefCell<HashMap<(usize, char, char), bool>> = RefCell::new(HashMap::new());
}

fn touches_memo(f: &PFont, l: char, r: char) -> bool {
    let key = (f as *const PFont as usize, l, r);
    if let Some(t) = MEMO.with(|m| m.borrow().get(&key).copied()) {
        return t;
    }
    let t = touches(f, l, r);
    MEMO.with(|m| m.borrow_mut().insert(key, t));
    t
}

/// Panics when `text` has a character `f` lacks (a glyphless character would draw as a space) or
/// two neighbouring characters whose ink touches (XL included: its pairs are also pinned by
/// `xl_shared_row_gap`).
pub fn assert_text(f: &PFont, text: &str) {
    let cs: Vec<char> = text.chars().collect();
    for &c in &cs {
        assert!(f.glyph_ink(c, |_, _| {}).is_some(), "glyphless char {c:?} in {text:?}");
    }
    for w in cs.windows(2) {
        assert!(
            !touches_memo(f, w[0], w[1]),
            "touching pair {:?}{:?} in {text:?} (face cap {})",
            w[0],
            w[1],
            f.cap
        );
    }
}

/// Value of a per-glyph measure over a set: Some(v) when all glyphs agree.
fn same(v: Vec<i32>) -> Option<i32> {
    v.iter().all(|&x| x == v[0]).then_some(v[0])
}

/// The most frequent horizontal ink-run length over all rows of the glyph (a tie goes to the
/// smaller length).
fn stem_of(f: &PFont, ch: char) -> i32 {
    let ink: BTreeSet<(i32, i32)> =
        ink_of(f, ch).map(|g| g.1).unwrap_or_default().into_iter().collect();
    let mut count = BTreeMap::<i32, usize>::new();
    let g = f.glyph(ch).unwrap();
    for y in i32::from(g.dy)..i32::from(g.dy) + i32::from(g.h) {
        let mut run = 0;
        for x in i32::from(g.dx)..=i32::from(g.dx) + i32::from(g.w) {
            if ink.contains(&(x, y)) {
                run += 1;
            } else if run > 0 {
                *count.entry(run).or_default() += 1;
                run = 0;
            }
        }
    }
    count.iter().fold((0, 0), |best, (&len, &n)| if n > best.1 { (len, n) } else { best }).0
}

/// Rows from the baseline to the topmost ink row.
fn top_of(f: &PFont, ch: char) -> i32 {
    ink_of(f, ch).map_or(0, |g| g.1.iter().map(|&(_, y)| -y).max().unwrap_or(0))
}

/// Background regions of the glyph box that are 4-connected, do not reach the box edge and are not
/// ink.
fn enclosed(f: &PFont, ch: char) -> usize {
    let g: &Glyph = f.glyph(ch).unwrap();
    let (w, h) = (g.w as usize, g.h as usize);
    let mut ink = std::vec![false; w * h];
    for (x, y) in ink_of(f, ch).map(|g| g.1).unwrap_or_default() {
        ink[(y - i32::from(g.dy)) as usize * w + (x - i32::from(g.dx)) as usize] = true;
    }
    let mut seen = std::vec![false; w * h];
    let mut regions = 0;
    for start in 0..w * h {
        if ink[start] || seen[start] {
            continue;
        }
        let (mut stack, mut edge) = (std::vec![start], false);
        seen[start] = true;
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            edge |= x == 0 || y == 0 || x == w - 1 || y == h - 1;
            for (nx, ny) in [(x.wrapping_sub(1), y), (x + 1, y), (x, y.wrapping_sub(1)), (x, y + 1)]
            {
                if nx < w && ny < h && !ink[ny * w + nx] && !seen[ny * w + nx] {
                    seen[ny * w + nx] = true;
                    stack.push(ny * w + nx);
                }
            }
        }
        regions += usize::from(!edge);
    }
    regions
}

/// Glyph-set measures of one face; each of the first four must hold exactly (stem / xh / digadv one
/// value, no lost counter).
fn metrics(f: &PFont) -> (Option<i32>, Option<i32>, Option<i32>, usize) {
    let per = |set: &str, m: &dyn Fn(char) -> i32| same(set.chars().map(m).collect());
    let lost = [('e', 1), ('a', 1), ('o', 1), ('0', 1), ('8', 2), ('B', 2)]
        .iter()
        .filter(|&&(c, want)| enclosed(f, c) < want)
        .count();
    (
        per("lIHn1", &|c| stem_of(f, c)),
        per("acemnorsuvwxz", &|c| top_of(f, c)),
        per("0123456789", &|c| f.glyph(c).map_or(0, |g| i32::from(g.adv))),
        lost,
    )
}

/// The distinct touching (left, right) pairs among `strings`.
fn touching_pairs(f: &PFont, strings: &BTreeSet<String>) -> BTreeSet<(char, char)> {
    let mut hit = BTreeSet::new();
    for s in strings {
        let cs: Vec<char> = s.chars().collect();
        for w in cs.windows(2) {
            if touches_memo(f, w[0], w[1]) {
                hit.insert((w[0], w[1]));
            }
        }
    }
    hit
}

/// Digit pairs and each digit with `. - + : /` in both orders.
fn digit_set() -> BTreeSet<String> {
    let mut v = BTreeSet::new();
    for a in "0123456789".chars() {
        for b in "0123456789".chars() {
            v.insert(std::format!("{a}{b}"));
        }
        for p in ".-+:/".chars() {
            v.insert(std::format!("{a}{p}"));
            v.insert(std::format!("{p}{a}"));
        }
    }
    v
}

/// Every ordered pair of the face charset (100 x 100 for S and for M: ASCII 0x20..=0x7E plus
/// `Ω μ Δ ± °`).
fn charset_pairs(f: &PFont) -> BTreeSet<String> {
    let cs: Vec<char> = f.chars().collect();
    cs.iter().flat_map(|&a| cs.iter().map(move |&b| std::format!("{a}{b}"))).collect()
}

/// S strings of the menus (tab names upper case, every title, option and peek entry, the Page cell)
/// and M strings (none: the menus draw S only; the M texts come from the recorders' `put`).
fn menu_strings() -> BTreeSet<String> {
    let mut v = BTreeSet::new();
    each_menu(&mut |def| {
        v.insert(def.name.to_ascii_uppercase());
        for item in def.pages.iter().flatten() {
            for t in titles(item) {
                v.insert(t.into());
            }
            if let Item::Choice { setting, options, .. } = item {
                let entries: Vec<&str> = if *setting == Setting::FileNumber {
                    FILE_NAMES.iter().flat_map(|names| names.iter()).collect()
                } else {
                    options.iter().collect()
                };
                for e in entries {
                    v.insert(e.into());
                }
            }
        }
    });
    v.insert("Page".into());
    v.insert("1/4".into());
    v
}

/// Of the product faces S and M: zero defects on the menu strings, the digit set, all 100 x 100
/// ordered pairs of the face charset and the glyph-set measures; the recorders of the chrome / dmm
/// / gen pages assert their own texts through `assert_text`. The counts print with `--nocapture`
/// (one line per face: the touching pairs of the digit set and of all pairs).
#[test]
fn face_clean() {
    let menus = menu_strings();
    let digits = digit_set();
    let mut bad = Vec::new();
    for (name, f) in [("S", FACE_S), ("M", FACE_M)] {
        let mut shown: BTreeSet<String> = digits.clone();
        if name == "S" {
            shown.extend(menus.iter().cloned());
        }
        for s in &shown {
            for c in s.chars() {
                assert!(f.glyph_ink(c, |_, _| {}).is_some(), "{name}: glyphless {c:?} in {s:?}");
            }
        }
        let shown_hit = touching_pairs(f, &shown);
        let all_hit = touching_pairs(f, &charset_pairs(f));
        let m = metrics(f);
        std::println!(
            "FACE-CLEAN {name} touching shown {} all-pairs {} stem/xh/digadv/lost {m:?} shown pairs {shown_hit:?}",
            shown_hit.len(),
            all_hit.len()
        );
        if !shown_hit.is_empty()
            || !all_hit.is_empty()
            || m.0.is_none()
            || m.1.is_none()
            || m.2.is_none()
            || m.3 != 0
        {
            bad.push(std::format!(
                "{name}: touching shown {shown_hit:?} all-pairs {all_hit:?} metrics {m:?}"
            ));
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}

/// XL: over all ordered pairs of the 14 inked XL glyphs, at the pen positions of `face::text` no
/// two ink pixels touch and every row both glyphs ink has at least 4 empty columns between them.
#[test]
#[expect(
    clippy::type_complexity,
    reason = "the tuple / closure type is the shape of one table row or callback, read once at this place; an alias used once only adds an indirection"
)]
fn xl_shared_row_gap() {
    let glyphs: Vec<(char, i32, Vec<(i32, i32)>)> = "-.0123456789LO"
        .chars()
        .map(|c| {
            let (adv, ink) = ink_of(FACE_XL, c).unwrap_or_else(|| panic!("XL glyphless {c:?}"));
            (c, adv, ink)
        })
        .collect();
    assert_eq!(glyphs.len(), 14);
    let mut min_gap = i32::MAX;
    for (l, adv, a) in &glyphs {
        for (r, _, b) in &glyphs {
            assert!(!touches(FACE_XL, *l, *r), "XL touching pair {l:?}{r:?}");
            let rows: BTreeSet<i32> =
                a.iter().map(|p| p.1).filter(|y| b.iter().any(|q| q.1 == *y)).collect();
            for y in rows {
                let right_edge = a.iter().filter(|p| p.1 == y).map(|p| p.0).max().unwrap();
                let left_edge = b.iter().filter(|q| q.1 == y).map(|q| q.0 + adv).min().unwrap();
                let gap = left_edge - right_edge - 1;
                assert!(gap >= 4, "XL pair {l:?}{r:?} row {y}: {gap} empty columns");
                min_gap = min_gap.min(gap);
            }
        }
    }
    std::println!("FACE-CLEAN XL min shared-row empty columns over 196 ordered pairs {min_gap}");
}
