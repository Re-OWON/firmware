//! The file table as the GEN screen draws it (`TablePreview`).
use super::{FULL, TABLE_LEN};

/// Columns of the GEN screen's file preview: one period of the preview area (half its 300 px).
pub const PREVIEW_COLS: usize = 150;

/// The file table as the GEN screen draws it, `PREVIEW_COLS` samples of the TABLE_LEN (column c =
/// the first sample at or after c x TABLE_LEN / PREVIEW_COLS) cut to 8 bits, and the file slot
/// (1..=8) they came from (0 = none: no table loaded). The loader feeds it with the samples it
/// feeds `Upload` (no table in RAM otherwise).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TablePreview {
    slot: u8,
    next: u8,
    count: u32,
    cols: [u8; PREVIEW_COLS],
}

impl TablePreview {
    pub const fn new() -> TablePreview {
        TablePreview { slot: 0, next: 0, count: 0, cols: [0; PREVIEW_COLS] }
    }

    /// A load starts, or ends without a table: nothing to draw.
    pub fn clear(&mut self) {
        *self = TablePreview { count: self.count.wrapping_add(1), ..TablePreview::new() };
    }

    /// Table sample `i` = `v` (callers feed i = 0..TABLE_LEN in order).
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn sample(&mut self, i: usize, v: u16) {
        let c = usize::from(self.next);
        if c < PREVIEW_COLS && c * TABLE_LEN <= i * PREVIEW_COLS {
            self.cols[c] = (v.min(FULL) >> 6) as u8;
            self.next += 1;
        }
    }

    /// All samples fed: the table of file slot `slot` is loaded.
    pub fn done(&mut self, slot: u8) {
        self.slot = slot;
        self.count = self.count.wrapping_add(1);
    }

    /// Counts up with every `done` and `clear`: another count = another table or none, also of the
    /// same file slot.
    pub fn count(&self) -> u32 {
        self.count
    }

    /// The file slot the columns came from; 0 = none.
    pub fn slot(&self) -> u8 {
        self.slot
    }

    /// Column `c` (0..PREVIEW_COLS) 0..=255 (the sample >> 6; the table's full scale = 255).
    pub fn col(&self, c: usize) -> u8 {
        self.cols[c % PREVIEW_COLS]
    }
}

impl Default for TablePreview {
    fn default() -> Self {
        TablePreview::new()
    }
}
