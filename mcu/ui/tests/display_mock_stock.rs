//! The display_mock tests that pin stock-look pixels of `main_screen::reference` (test rule: gated as a whole on ui-stock).
#![cfg(feature = "ui-stock")]
extern crate std;
mod display_mock_support;
use display_mock_support::*;
use std::string::String;
use ui::WIDTH;

#[test]
fn duplicated_word_is_counted_as_a_shift() {
    let f = main_frame();
    let m = mock(&f);
    // a pixel just before the first colour change of the top bar (x 3 = mode box border, row 5)
    let p = 5 * WIDTH + 2;
    m.borrow_mut().dup_at = Some(p);
    let (r, _) = shot(&m, ui::main_screen::reference);
    assert!(r.mismatched > 0 && r.shift_prev > 0, "{} {}", r.mismatched, r.shift_prev);
    assert_eq!(r.first.map(|(x, y, _, _)| (x, y)), Some((3, 5)));
}

/// Fixture: the usb stream of the composed main screen, as the fw would send it; mcu/host `uirender --shot`
/// renders it and work/main/unit_shot.py's stub run (--shot) replays it. SHOT_FIXTURE_WRITE=1 rewrites the file.
#[test]
fn shot_stream_fixture() {
    let f = main_frame();
    let m = mock(&f);
    m.borrow_mut().composite = composed_main();
    let (text, r, _) = stream_shot(&m, usize::MAX);
    assert_eq!(r, Ok(()));
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../testdata/shot_main.txt");
    if std::env::var_os("SHOT_FIXTURE_WRITE").is_some() {
        std::fs::write(path, &text).unwrap();
    }
    let have = std::fs::read(path).expect("fixture (SHOT_FIXTURE_WRITE=1 writes it)");
    assert!(have == text, "fixture differs: {}", String::from_utf8_lossy(&have[..80.min(have.len())]));
}
