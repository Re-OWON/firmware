//! GEN page drawing tests that pin the stock look's geometry and colours (`ui-stock` only, test rule;
//! the fresh look's are fresh_look/gen_page_tests.rs). Moved unchanged from gen_tests.rs.
use super::*;
use crate::gen_screen::page::{ROW_PITCH, ROW_Y0};
use crate::stock;

#[test]
fn draw_is_opaque_with_green_selection() {
    let mut g = Rig::new();
    for k in [Key::F1, Key::F1, Key::F1] {
        g.key(k);
    }
    let f = crate::tests::image(|b| g.draw(b));
    let mut key_px = 0;
    for y in 0..240 {
        for x in 0..320 {
            if f.get(x, y) == Code::KEY {
                key_px += 1;
            }
        }
    }
    assert_eq!(key_px, 0, "no FPGA layer shows through");
    // Selected row 0: green text; row 1 white.
    let row_has = |f: &crate::Image, row: usize, c: Code| {
        let y0 = (ROW_Y0 - 9 + ROW_PITCH * row as i32) as usize;
        (y0..y0 + 12).any(|y| (0..320).any(|x| f.get(x, y) == c))
    };
    assert!(row_has(&f, 0, stock::GREEN));
    assert!(!row_has(&f, 1, stock::GREEN));
    assert!(row_has(&f, 1, Code::WHITE));
    // The pulse preview: cyan both at the top and the bottom of the box.
    let cyan_rows: std::vec::Vec<usize> =
        (PREVIEW.y0 as usize..=PREVIEW.y1 as usize).filter(|&y| (0..320).any(|x| f.get(x, y) == stock::CYAN)).collect();
    assert_eq!(cyan_rows.first(), Some(&(PREVIEW.y0 as usize + 2)));
    assert_eq!(cyan_rows.last(), Some(&(PREVIEW.y1 as usize - 2)));
}

/// A Type ARB<n> preview draws the table of slot n (a rising ramp: the curve climbs left to right in each of the two
/// periods), and the note "No table loaded" while the table holds another slot or none.
#[test]
fn file_preview_draws_the_loaded_table_or_a_note() {
    use fpgamap::gen::{TablePreview, FULL, TABLE_LEN};
    let mut g = Rig::new();
    g.take(Some(&Gen { shape: Shape::File(3), ..Gen::default() }));
    let v = view(&g.s, &g.ui);
    let cyan = |img: &crate::Image, x: i32| (PREVIEW.y0..=PREVIEW.y1).filter(|&y| img.get(x as usize, y as usize) == stock::CYAN).collect::<std::vec::Vec<_>>();
    let none = TablePreview::new();
    let img = crate::tests::image(|f| draw_with(f, &v, &none));
    assert!((PREVIEW.x0..=PREVIEW.x1).all(|x| cyan(&img, x).is_empty()), "no table: no curve");
    let note_ink = |img: &crate::Image| (PREVIEW.x0..=PREVIEW.x1).any(|x| (PREVIEW.y0..=PREVIEW.y1).any(|y| img.get(x as usize, y as usize) == stock::LIGHT_GREY));
    assert!(note_ink(&img), "no table: the note");
    let mut t = TablePreview::new();
    for i in 0..TABLE_LEN {
        t.sample(i, (i as u32 * u32::from(FULL) / (TABLE_LEN as u32 - 1)) as u16);
    }
    t.done(2);
    let img = crate::tests::image(|f| draw_with(f, &v, &t));
    assert!((PREVIEW.x0..=PREVIEW.x1).all(|x| cyan(&img, x).is_empty()), "another slot's table: no curve");
    t.done(3);
    let img = crate::tests::image(|f| draw_with(f, &v, &t));
    assert!(!note_ink(&img), "the table of slot 3: no note");
    let top = |x: i32| *cyan(&img, x).first().unwrap();
    let (a, b) = (PREVIEW.x0, PREVIEW.x0 + 149);
    assert!(top(a) > top(PREVIEW.x0 + 75) && top(PREVIEW.x0 + 75) > top(b), "the ramp climbs over one period");
    assert!(top(PREVIEW.x0 + 152) > top(PREVIEW.x0 + 225), "and again over the second");
    assert!(top(a) >= PREVIEW.y1 - 4 && top(b) <= PREVIEW.y0 + 6, "from the bottom to the top of the area");
    // a built-in shape ignores the table
    g.take(Some(&Gen::default()));
    let v = view(&g.s, &g.ui);
    let img = crate::tests::image(|f| draw_with(f, &v, &none));
    assert!(!note_ink(&img) && !cyan(&img, PREVIEW.x0 + 10).is_empty(), "Sine draws the sine, no note");
}
