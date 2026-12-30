//! `--bar-dumps`: the FRAME? dump text of the bar screens.
use crate::scene::{Group, Scene, menu_after, scenes};
use crate::screens::{make_dir, put_png};
use std::{fs, path::Path};
use ui::menu::{Key, Menu, Setting, UserSettings};
use ui::{HEIGHT, Image};

/// The FRAME? dump text of a rendered frame (the format the fw sends: F rows, empty span lines, end
/// line).
pub(crate) fn frame_dump_text(img: &Image) -> String {
    use fpgamap::glass::frame_dump::{
        END_MAX, End, ROW_MAX, SPAN_LINES, SPAN_MAX, end_line, lane_line, row,
    };
    use scope_core::spans::{EMPTY, SPAN_COLS};
    let (mut out, mut sum, mut buf, mut sp) =
        (String::new(), 0u32, [0u8; ROW_MAX], [0u8; SPAN_MAX]);
    for y in 0..HEIGHT {
        sum = sum.wrapping_add(row(&|x| img.get(x, y).value(), y, &mut buf));
        out.push_str(std::str::from_utf8(&buf).unwrap());
    }
    let spans = [[EMPTY; SPAN_COLS]; 2];
    for (ch, lane) in spans.iter().enumerate() {
        for part in 0..SPAN_LINES {
            sum = sum.wrapping_add(lane_line(lane, ch, part, &mut sp));
            out.push_str(std::str::from_utf8(&sp).unwrap());
        }
    }
    let mut e = [0u8; END_MAX];
    let n = end_line(
        &End { rows: HEIGHT as u32, sum, progress: None, refs: 0, lanes_valid: true },
        &mut e,
    );
    out.push_str(std::str::from_utf8(&e[..n]).unwrap());
    out
}

/// `menu_after` with the save-file kind and number (`file`) set first.
fn open(keys: &[Key], file: Option<(u8, u8)>) -> (Menu, UserSettings) {
    menu_after(keys, |u| {
        if let Some((kind, number)) = file {
            u.set(Setting::FileKind, kind);
            u.set(Setting::FileNumber, number);
        }
    })
}

/// The product menu screens of `--bar-dumps` as scenes `bar_<scene>`, each over the product scope
/// screen through `ui::screen::draw` (the fw draw_screen call), so the status cells above the open
/// menu show as on the unit.
pub(crate) fn build() -> Vec<Scene> {
    use ui::screen::{Overlay, Page};
    let fx = ui::fixture::Fixture::default();
    let menus = [
        ("system_p1", open(&[Key::System], None)),
        ("system_p2", open(&[Key::System, Key::F4], None)),
        ("system_system", open(&[Key::System, Key::F2], None)),
        ("trigger_p1", open(&[Key::Trigger], None)),
        ("trigger_p2", open(&[Key::Trigger, Key::F4], None)),
        ("trigger_p4_holdoff", {
            // A time option with a micro unit ("200μs"); Edge re-packs page 4 to Holdoff, Qualifier
            let (m, mut u) = open(&[Key::Trigger, Key::F4, Key::F4, Key::F4], None);
            let t200us = (0..scope_core::acq::TRIG_TIMES)
                .position(|i| scope_core::acq::trig_time_ns(i) == 200_000)
                .unwrap();
            // Holdoff index 0 = Off, then every Time option
            u.set(Setting::TriggerHoldoff, t200us as u8 + 1);
            (m, u)
        }),
        ("save_file_wave3", open(&[Key::Save, Key::F3], Some((0, 2)))),
        ("save_file_image3", open(&[Key::Save, Key::F3], Some((1, 2)))),
        ("cursor", {
            let (m, mut u) = open(&[Key::Measure, Key::F2], None);
            // a cursor type shows the A / B / AB radios (selected one on the WHITE cell)
            u.set(Setting::CursorType, 1);
            (m, u)
        }),
        ("ch1", open(&[Key::Ch1], None)),
        ("measure", open(&[Key::Measure], None)),
    ];
    menus
        .iter()
        .map(|(name, (m, u))| {
            let s = fx.screen(Page::Scope, m, u, Overlay::None);
            Scene::product(format!("bar_{name}"), &s, false)
        })
        .collect()
}

/// `--bar-dumps`: FRAME? dumps (`bar_<scene>.txt`, the format the fw sends: F rows, empty span
/// lines, end line) of the product menu screens for the tests of `--read-bar` (the menu-label
/// script's `--selftest`); a PNG per dump too.
pub(crate) fn bar_dumps_render(dir: &Path) -> Result<(), String> {
    make_dir(dir)?;
    for sc in scenes(Group::Bar) {
        let (txt, png) =
            (dir.join(format!("{}.txt", sc.name)), dir.join(format!("{}.png", sc.name)));
        fs::write(&txt, frame_dump_text(&sc.img)).map_err(|e| format!("{}: {e}", txt.display()))?;
        put_png(&sc.img, &png)?;
        println!("{}", txt.display());
    }
    Ok(())
}
