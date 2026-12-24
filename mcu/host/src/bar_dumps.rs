//! `--bar-dumps`: the FRAME? dump text of the bar screens.
use crate::render;
use crate::screens::{make_dir, put_png};
use crate::uic_dumps;
use std::{fs, path::Path};
use ui::{HEIGHT, Image};

/// The FRAME? dump text of a rendered frame (the format the fw sends: F rows, empty span lines, end
/// line); the one writer of
/// `--bar-dumps` and `--uic-dumps`.
pub(crate) fn frame_dump_text(img: &Image) -> String {
    use fpgamap::glass::frame_dump::{
        END_MAX, End, ROW_MAX, SPAN_LINES, SPAN_MAX, end_line, line_sum, row, span_line,
    };
    use fpgamap::spans::{EMPTY, SPAN_COLS};
    let (mut out, mut sum, mut buf, mut sp) =
        (String::new(), 0u32, [0u8; ROW_MAX], [0u8; SPAN_MAX]);
    for y in 0..HEIGHT {
        let n = row(&|x| img.get(x, y).value(), y, &mut buf);
        sum = sum.wrapping_add(line_sum(&buf[..n]));
        out.push_str(std::str::from_utf8(&buf[..n]).unwrap());
    }
    let spans = [[EMPTY; SPAN_COLS]; 2];
    for ch in 0..2 {
        for part in 0..SPAN_LINES {
            let n = span_line(&spans, ch, part, &mut sp);
            sum = sum.wrapping_add(line_sum(&sp[..n]));
            out.push_str(std::str::from_utf8(&sp[..n]).unwrap());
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

/// `--bar-dumps`: FRAME? dumps (`bar_<scene>.txt`, the format the fw sends: F rows, empty span
/// lines, end line) of product menu screens
/// for the tests of `--read-bar` (the menu-label script's `--selftest`); a PNG per dump too. each
/// over the product
/// scope screen through `ui::screen::draw` (the fw draw_screen call), so the status cells above the
/// open menu show as on the unit.
pub(crate) fn bar_dumps_render(dir: &Path) -> Result<(), String> {
    use ui::menu::{Key, Setting};
    use ui::screen::{Overlay, Page, draw};
    make_dir(dir)?;
    let fx = ui::fixture::Fixture::default();
    let open = uic_dumps::menu_open;
    let scenes = [
        ("system_p1", open(&[Key::System], None)),
        ("system_p2", open(&[Key::System, Key::F4], None)),
        ("system_system", open(&[Key::System, Key::F2], None)),
        ("trigger_p1", open(&[Key::Trigger], None)),
        ("trigger_p2", open(&[Key::Trigger, Key::F4], None)),
        ("trigger_p4_holdoff", {
            // A time option with a micro unit ("200μs"); Edge re-packs page 4 to Holdoff alone
            let (m, mut u) = open(&[Key::Trigger, Key::F4, Key::F4, Key::F4], None);
            let t200us = (0..fpgamap::acq::TRIG_TIMES)
                .position(|i| fpgamap::acq::trig_time_ns(i) == 200_000)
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
    for (name, (m, u)) in &scenes {
        let s = fx.screen(Page::Scope, m, u, Overlay::None);
        let img = render(|b| draw(b, &s, false));
        let out = frame_dump_text(&img);
        let (txt, png) = (dir.join(format!("bar_{name}.txt")), dir.join(format!("bar_{name}.png")));
        fs::write(&txt, out).map_err(|e| format!("{}: {e}", txt.display()))?;
        put_png(&img, &png, 1)?;
        println!("{}", txt.display());
    }
    Ok(())
}
