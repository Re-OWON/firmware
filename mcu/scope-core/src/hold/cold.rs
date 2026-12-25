//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

/// The band words from the source spans in their newer halves, in place: column c = the union of
/// the source columns c-MASK_COLS..=c+MASK_COLS (inside the screen), grown by MASK_ROWS rows each
/// way inside Y_BOTTOM..=Y_TOP; no drawn source column in reach = an empty band column. The
/// source columns already overwritten are kept in `behind` (no 1200 B copy).
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub(super) fn widen(words: &mut [u32; SPAN_COLS]) {
    let src = |w: u32| gens_word(w).0;
    let mut behind = [EMPTY; MASK_COLS]; // source columns c-MASK_COLS..c, oldest first
    for c in 0..SPAN_COLS {
        let cur = src(words[c]);
        let mut u = behind.iter().fold(cur, |u, s| union(u, *s));
        for w in &words[c + 1..(c + 1 + MASK_COLS).min(SPAN_COLS)] {
            u = union(u, src(*w));
        }
        let band = if u.is_empty() {
            EMPTY
        } else {
            let grow = |row: i8, by: i32| (i32::from(row) + by).clamp(Y_BOTTOM, Y_TOP) as i8;
            Span { top: grow(u.top, MASK_ROWS), bottom: grow(u.bottom, -MASK_ROWS) }
        };
        words[c] = gens_pack(band, EMPTY);
        behind.copy_within(1.., 0);
        behind[MASK_COLS - 1] = cur;
    }
}
