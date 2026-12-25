//! `--dmm`: the DMM screen of hex frames.
use crate::render;
use crate::screens::{path_err, write_png};
use std::path::Path;

/// The note whose text is `text`: every text the DMM page draws is one of the `Note`s.
fn note_of_text(text: &str) -> Result<dmm::Note, String> {
    use ui::note::FileResult as F;
    let files = [
        F::Saved,
        F::Full,
        F::Exists,
        F::WriteError,
        F::NoDrive,
        F::NotUsable,
        F::Busy,
        F::NoFile,
        F::BadFile,
        F::NoData,
        F::NoList,
        F::ListCut,
        F::ChannelOff,
        F::StopFirst,
        F::LogFull,
        F::LogStopped,
        F::BadName,
    ];
    let fixed = [
        dmm::Note::StartFailed,
        dmm::Note::RangeNotReached,
        dmm::Note::NoRangeSteps,
        dmm::Note::RelRefused,
        dmm::Note::StatsOff,
        dmm::Note::NoReadingToHold,
        dmm::Note::Logging,
        dmm::Note::Stopping,
        dmm::Note::NoLogHere,
    ];
    fixed
        .into_iter()
        .chain(files.into_iter().map(dmm::Note::File))
        .find(|n| ui::dmm_screen::note_text(Some(*n)) == text)
        .ok_or_else(|| format!("NOTE={text}: not a text the DMM page draws"))
}

/// The DMM session after `--dmm` operands: frames of hex bytes separated by a lone "/", fed in
/// order after `enter()`; a lone `HOLD` operand then presses
/// Run/Stop through `ui::dmm_screen::key` (the fw's own key path, so the HOLD chip, the frozen
/// reading or the refusal note come from the ui code; the latch is
/// not in the chip's frames; the REL chip needs no operand: it is the frames' REL flag,
/// `Session::rel_active`); a `NOTE=<text>` operand then sets the
/// session note line (the fw's `dmm_ui.note` of a log start / stop, `NOTE?` reads it back with the
/// DMM page up, the unit check also decodes it from the screenshot). A byte that is not hex or a
/// note text the page never draws is an error.
fn dmm_session_after(operands: &[String]) -> Result<dmm::Session, String> {
    let mut d = dmm::Session::new();
    let _ = d.enter();
    let note = operands.iter().find_map(|t| t.strip_prefix("NOTE="));
    let hold = operands.iter().any(|t| t == "HOLD");
    let operands: Vec<String> =
        operands.iter().filter(|t| !t.starts_with("NOTE=") && *t != "HOLD").cloned().collect();
    for frame in operands.split(|t| t == "/").filter(|f| !f.is_empty()) {
        let p = frame
            .iter()
            .map(|h| u8::from_str_radix(h, 16).map_err(|e| format!("hex byte {h:?}: {e}")))
            .collect::<Result<Vec<u8>, String>>()?;
        let _ = d.frame(&p);
    }
    if hold {
        let _ = ui::dmm_screen::key(&mut d, ui::menu::Key::RunStop);
    }
    if let Some(n) = note {
        d.set_note(note_of_text(n)?);
    }
    Ok(d)
}

pub(crate) fn dmm_render(prefix: &str, operands: &[String]) -> Result<(), String> {
    let d = dmm_session_after(operands)?;
    let f = render(|b| ui::dmm_screen::draw(b, &ui::dmm_screen::view(&d)));
    let png = format!("{prefix}.png");
    write_png(&f, Path::new(&png), 1).map_err(path_err(Path::new(&png)))?;
    println!("{:?}", d.shown());
    // soft keys as drawn (c4: Input '-' outside voltage / current), one parseable line
    let labels: Vec<String> = ui::dmm_screen::soft_key_labels(&d)
        .iter()
        .map(|(n, v, on)| format!("{}={}{}", n, v, if *on { "*" } else { "" }))
        .collect();
    println!("KEYS {}", labels.join(" "));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ui::Image;

    /// `NOTE=<text>` is accepted for the text of every `FileResult` (`dmm::Note::File` holds any of
    /// them; the list of `note_of_text` is kept by hand): a new variant fails to compile here.
    #[test]
    fn every_file_result_text_is_a_dmm_note() {
        use ui::note::FileResult as F;
        let all = [
            F::Saved,
            F::Full,
            F::Exists,
            F::WriteError,
            F::NoDrive,
            F::NotUsable,
            F::Busy,
            F::NoFile,
            F::BadFile,
            F::NoData,
            F::NoList,
            F::ListCut,
            F::ChannelOff,
            F::StopFirst,
            F::LogFull,
            F::LogStopped,
            F::BadName,
        ];
        for f in all {
            match f {
                F::Saved
                | F::Full
                | F::Exists
                | F::WriteError
                | F::NoDrive
                | F::NotUsable
                | F::Busy
                | F::NoFile
                | F::BadFile
                | F::NoData
                | F::NoList
                | F::ListCut
                | F::ChannelOff
                | F::StopFirst
                | F::LogFull
                | F::LogStopped
                | F::BadName => {}
            }
            let text = ui::dmm_screen::note_text(Some(dmm::Note::File(f)));
            assert_eq!(note_of_text(text), Ok(dmm::Note::File(f)), "{f:?}: {text:?}");
        }
    }

    /// `--dmm` frames split on a lone "/" reach one session in order, so a measuring frame
    /// followed by one that measures nothing (same V input) leaves no value shown but the last
    /// function offered.
    #[test]
    fn dmm_operands_feed_a_frame_sequence() {
        let ops = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        let dcv = "31 00 12 0c 01 20 00";
        let zero_v = "30 00 00 00 00 20 00";
        let one = dmm_session_after(&ops(dcv)).expect("session");
        assert!(one.shown().is_some());
        let two = dmm_session_after(&ops(&format!("{dcv} / {zero_v}"))).expect("session");
        assert_eq!(two.shown(), None);
        assert_eq!(two.last_function().map(|r| r.func), Some(Some(dmm::Func::Dcv)));
        let leading = dmm_session_after(&ops(&format!("/ {dcv} / / {zero_v} /"))).expect("session");
        assert_eq!(leading, two, "empty frames between separators are skipped");
    }

    /// A `HOLD` operand draws the HOLD chip through the fw's Run/Stop path; the REL chip is the
    /// frames' REL flag (b7 bit 6): both are
    /// drawn by `ui::dmm_screen::draw`, and the chip columns of the page differ from the plain page
    /// in exactly their own chip rect.
    #[test]
    fn dmm_hold_and_rel_chips_are_drawn() {
        let mut rects = std::collections::HashMap::new();
        ui::rects::entries(&mut |n, v| {
            rects.insert(n.to_string(), v.to_vec());
        });
        let hold_chip = &rects["dmm_page.hold_chip"]; // [x0, x1, y0, y1]
        let rel_cols = &rects["dmm_page.REL_COLS"];
        let (hold_cols, rel_cols, chip_rows) = (
            (hold_chip[0], hold_chip[1]),
            (rel_cols[0], rel_cols[1]),
            (hold_chip[2], hold_chip[3]),
        );
        let ops = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        let dcv = "31 00 12 0c 01 20 00";
        let rel = "31 00 12 0c 01 20 40";
        let img = |s: &str| {
            let d = dmm_session_after(&ops(s)).expect("session");
            render(|b| ui::dmm_screen::draw(b, &ui::dmm_screen::view(&d)))
        };
        let plain = img(dcv);
        let held = img(&format!("{dcv} HOLD"));
        let relf = img(rel);
        let diff = |a: &Image, b: &Image| {
            let (mut x0, mut x1, mut y0, mut y1) = (i32::MAX, i32::MIN, i32::MAX, i32::MIN);
            for y in 0..240 {
                for x in 0..320 {
                    if a.get(x as usize, y as usize) != b.get(x as usize, y as usize) {
                        (x0, x1, y0, y1) = (x0.min(x), x1.max(x), y0.min(y), y1.max(y));
                    }
                }
            }
            (x0, x1, y0, y1)
        };
        let (hx0, hx1, hy0, hy1) = diff(&plain, &held);
        assert!(hx0 <= hx1, "both chips are drawn (a changed pixel each)");
        assert!(
            hx0 >= hold_cols.0 && hx1 <= hold_cols.1 && hy0 >= chip_rows.0 && hy1 <= chip_rows.1,
            "HOLD operand changes only the HOLD chip rect"
        );
        let (rx0, rx1, ry0, ry1) = diff(&plain, &relf);
        assert!(rx0 <= rx1, "the REL frame flag draws a chip");
        assert!(
            rx0 >= rel_cols.0 && rx1 <= rel_cols.1 && ry0 >= chip_rows.0 && ry1 <= chip_rows.1,
            "the REL frame flag changes only the REL chip rect"
        );
    }
}
