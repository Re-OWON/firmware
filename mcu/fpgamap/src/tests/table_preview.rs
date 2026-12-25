//! Host tests of fpgamap: `TablePreview` of the generator table.

/// `TablePreview` keeps 150 columns of the table (the first sample at or after c x TABLE_LEN / 150,
/// shifted right by 6), the slot only once done, and clear drops both.
#[test]
fn table_preview_keeps_columns_and_slot() {
    use scope_core::gen::{FULL, PREVIEW_COLS, TABLE_LEN, TablePreview};
    let mut t = TablePreview::new();
    assert_eq!(t.slot(), 0);
    for i in 0..TABLE_LEN {
        t.sample(i, (i % 16384) as u16);
    }
    assert_eq!(t.slot(), 0, "samples alone are no loaded table");
    t.done(5);
    assert_eq!(t.slot(), 5);
    for c in 0..PREVIEW_COLS {
        let i = (c * TABLE_LEN).div_ceil(PREVIEW_COLS);
        assert_eq!(u16::from(t.col(c)), ((i % 16384) as u16) >> 6, "column {c} = sample {i}");
    }
    let mut full = TablePreview::new();
    for i in 0..TABLE_LEN {
        full.sample(i, FULL);
    }
    assert_eq!(full.col(PREVIEW_COLS - 1), 255);
    t.clear();
    assert_eq!((t.slot(), t.col(10)), (0, 0));
}
