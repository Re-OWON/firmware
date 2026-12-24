//! Pixel goldens: one CRC-32 per named state of the product screen over the whole 320 x 240 frame, taken twice
//! (the screen swept band by band in order, and every band drawn alone in reverse order into a fresh buffer).
//! The table is `pixel_golden_table.rs`; a changed picture fails by state name.

extern crate std;
use crate::menu::{Key, Setting};
use crate::menu_harness::Menu;
use crate::screen::{self, Overlay, Page, Screen};
use crate::{Frame, Image, BANDS, BAND_BYTES, FRAME_BYTES};
use std::boxed::Box;
use std::format;
use std::string::String;
use std::vec::Vec;

#[path = "pixel_golden_table.rs"]
mod table;

/// One state: what `screen::draw` needs, owned.
struct Case {
    name: String,
    menu: Menu,
    fx: crate::fixture::Fixture,
    page: Page,
    overlay: Overlay<'static>,
    held: bool,
    /// Changes of the screen fields the fixture does not hold.
    edit: for<'a> fn(Screen<'a>) -> Screen<'a>,
}

fn same<'a>(v: Screen<'a>) -> Screen<'a> {
    v
}

impl Case {
    fn new(name: impl Into<String>) -> Case {
        Case {
            name: name.into(),
            menu: Menu::default(),
            fx: crate::fixture::Fixture::default(),
            page: Page::Scope,
            overlay: Overlay::None,
            held: false,
            edit: same,
        }
    }

    fn draw(&self, f: &mut Frame) {
        let v = self.fx.screen(self.page, &self.menu.menu, &self.menu.user, self.overlay);
        let v = (self.edit)(Screen { trig_means: [3, -4], ..v });
        screen::draw(f, &v, self.held);
    }
}

/// CRC-32 (IEEE, reflected) of `bytes`.
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

/// The screen swept band by band, 0 to 29, through one buffer (as the firmware draws a full frame).
fn swept(c: &Case) -> Box<Image> {
    let mut img = Box::new(Image::new());
    img.render(&mut Frame::new(), |f| c.draw(f));
    img
}

/// Every band drawn alone, last first, each into its own buffer.
fn banded(c: &Case) -> Vec<u8> {
    let mut out = std::vec![0u8; FRAME_BYTES];
    for b in (0..BANDS).rev() {
        let mut f = Box::new(Frame::new());
        f.begin(b);
        c.draw(&mut f);
        out[b * BAND_BYTES..(b + 1) * BAND_BYTES].copy_from_slice(f.as_bytes());
    }
    out
}

fn menu_after(keys: &[Key]) -> Menu {
    let mut m = Menu::default();
    for (i, k) in keys.iter().enumerate() {
        m.key(*k, 100 * (i as u32 + 1));
    }
    m
}

/// Every page of every menu level, the menu open over the scope screen. Reached with the path code
/// (`[top + 1, page, slot, page, slot, page]`, the way the keys reach it).
fn menu_page_cases() -> Vec<Case> {
    use crate::menu::{shown_page_for, Item, PATH_END, TOP};
    let u = crate::menu::UserSettings::new();
    let mut out = Vec::new();
    // (code so far, def at this level, name so far)
    fn walk(code: [u8; 6], level: usize, def: &'static crate::menu::MenuDef, name: String, out: &mut Vec<Case>) {
        let u = crate::menu::UserSettings::new();
        for page in 0..def.pages.len() as u8 {
            let mut c = code;
            c[2 * level + 1] = page;
            let label = format!("{name}/p{page}");
            let mut case = Case::new(format!("menu {label}"));
            // The Decode item opens the menu of the chosen protocol; its sub-menus are not under the Off menu.
            let Some(m) = crate::menu::Menu::from_path_code(c, &case.menu.user, fpgamap::fft::MenuItem::options_of(&case.menu.fft), false) else {
                continue;
            };
            case.menu.menu = m;
            out.push(case);
            if level + 1 >= 3 {
                continue;
            }
            for (slot, item) in shown_page_for(def, page, &u).iter().enumerate() {
                if let Item::Sub { menu, .. } = *item {
                    let mut d = c;
                    d[2 * level + 2] = slot as u8;
                    walk(d, level + 1, menu, format!("{label}>{}", menu.name), out);
                }
            }
        }
    }
    let _ = (&u, PATH_END);
    for (i, (_, def)) in TOP.iter().enumerate() {
        walk([i as u8 + 1, 0, PATH_END, 0, PATH_END, 0], 0, def, def.name.into(), &mut out);
    }
    out
}

fn scope_cases() -> Vec<Case> {
    let mut out = Vec::new();
    out.push(Case::new("scope default"));
    let mut c = Case::new("scope CH1 only");
    c.menu.set(Setting::Ch2Switch, 1);
    out.push(c);
    let mut c = Case::new("scope CH2 only");
    c.menu.set(Setting::Ch1Switch, 1);
    out.push(c);
    let mut c = Case::new("scope stopped");
    c.held = true;
    c.fx.stats = fpgamap::measure::Stats::new();
    c.edit = |v| Screen { running: false, ..v };
    out.push(c);
    let mut c = Case::new("scope not triggered");
    c.edit = |v| Screen { triggered: false, ..v };
    out.push(c);
    for (name, kind) in [("cursor CH1 V", 1), ("cursor CH2 V", 2), ("cursor time", 3)] {
        let mut c = Case::new(format!("scope {name}"));
        c.menu.set(Setting::CursorType, kind);
        out.push(c);
    }
    let mut c = Case::new("scope FFT");
    c.edit = |v| Screen {
        fft_cfg: Some(fpgamap::fft::Fft { on: true, ..fpgamap::fft::Fft::default() }),
        fft_peak: Some(((1000u16, 100i16), true)),
        ..v
    };
    out.push(c);
    let mut c = Case::new("scope XY");
    c.menu.set(Setting::XyMode, 1);
    out.push(c);
    for (i, (name, _)) in crate::screens::ALL.iter().enumerate() {
        let mut c = Case::new(format!("test screen {name}"));
        c.page = Page::Test(i);
        out.push(c);
    }
    out
}

fn corpus() -> Vec<Case> {
    let mut out = scope_cases();
    out.extend(menu_page_cases());
    let _ = menu_after;
    out
}

#[test]
fn the_screens_keep_their_pixels() {
    let cases = corpus();
    let mut seen = std::collections::BTreeSet::new();
    let mut got: Vec<(String, u32)> = Vec::new();
    let mut bad: Vec<String> = Vec::new();
    for c in &cases {
        assert!(seen.insert(c.name.clone()), "two states are named '{}'", c.name);
        let img = swept(c);
        let crc = crc32(img.as_bytes());
        if crc32(&banded(c)) != crc {
            bad.push(format!("{}: the bands drawn alone give another picture than the swept frame", c.name));
        }
        got.push((c.name.clone(), crc));
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    if std::env::var_os("PIXEL_GOLDEN_RENEW").is_some() {
        let mut text = String::from("//! CRC-32 of the frame bytes of each named state (`pixel_golden_tests.rs`).\n\npub(super) const GOLDEN: &[(&str, u32)] = &[\n");
        for (n, h) in &got {
            text.push_str(&format!("    ({n:?}, {h:#010X}),\n"));
        }
        text.push_str("];\n");
        std::fs::write(concat!(env!("CARGO_MANIFEST_DIR"), "/src/pixel_golden_table.rs"), text).unwrap();
        return;
    }
    let mut fails = Vec::new();
    for (n, h) in &got {
        match table::GOLDEN.iter().find(|(g, _)| g == n) {
            None => fails.push(format!("{n}: not in the table (got {h:#010X})")),
            Some((_, w)) if w != h => fails.push(format!("{n}: {h:#010X}, the table has {w:#010X}")),
            _ => {}
        }
    }
    for (g, _) in table::GOLDEN {
        if !got.iter().any(|(n, _)| n == g) {
            fails.push(format!("{g}: in the table, no longer drawn"));
        }
    }
    assert!(
        fails.is_empty(),
        "{} state(s) look different:\n{}\nIf the change is wanted, look at the host render of each state, then renew the table with\n  cd hds307s/mcu && PIXEL_GOLDEN_RENEW=1 cargo test -p ui --target x86_64-unknown-linux-gnu the_screens_keep_their_pixels\nand commit the diff of ui/src/pixel_golden_table.rs.",
        fails.len(),
        fails.join("\n")
    );
}
