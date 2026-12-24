//! The preview curve of the generator screen: two periods of the shape, with the cached period the
//! bands of an unchanged setting are drawn from.
use super::*;

/// A Type ARB<n> preview whose file table is not loaded (`table` holds another slot or none): the
/// page draws its note.
pub(super) fn table_missing(shape: gen::Shape, table: &gen::TablePreview) -> bool {
    matches!(shape, gen::Shape::File(n) if table.slot() != n)
}

/// The preview curve, two periods over the `PREVIEW` columns: `put(f, px, lo, hi)` draws column
/// `px` from row `lo` to row `hi` (the rows between the last column's sample and this one's; the
/// first column lo = hi). A sample's row offset (sample x PREVIEW_H / full) counts up from the
/// page's `CURVE_BOTTOM`. The caller checks the band and the note.
pub(super) fn curve(
    f: &mut Frame,
    shape: gen::Shape,
    f_uhz: u64,
    table: &gen::TablePreview,
    cache: &PreviewCache,
    mut put: impl FnMut(&mut Frame, i32, i32, i32),
) {
    let a = PREVIEW;
    let h = page::PREVIEW_H;
    let w = (a.x1 - a.x0 + 1) as usize;
    let file = matches!(shape, gen::Shape::File(_));
    // The cached period of this setting; else (no or another setting cached: `draw`, a band draw
    // before `update`) this draw fills its own, so a curve is sampled only by `PreviewCache::fill`
    let mut own;
    let vals = if file {
        None
    } else if let Some(held) = cache.get(shape, f_uhz) {
        Some(held)
    } else {
        own = PreviewCache::EMPTY;
        Some(own.fill(shape, f_uhz))
    };
    let mut last: Option<i32> = None;
    for x in 0..w {
        // the row offset of the column's sample above the bottom row (s x h / full)
        let off = match vals {
            // column x of the second period = column x - PREVIEW_COLS (`PreviewCache::fill`; it
            // holds the offset itself)
            Some(c) => i64::from(c[x % gen::PREVIEW_COLS]),
            None => {
                // two periods over the area; a file table keeps PREVIEW_COLS columns of one period
                // (w = 2 x PREVIEW_COLS, `col` wraps the second period)
                #[cfg(test)]
                sample_count::bump();
                i64::from(table.col(x)) * h / 255
            }
        };
        let y = page::CURVE_BOTTOM - off as i32;
        let px = a.x0 + x as i32;
        let l = last.unwrap_or(y);
        put(f, px, l.min(y), l.max(y));
        last = Some(y);
    }
}

// the preview's two periods are PREVIEW_COLS columns each (`PreviewCache` holds one period)
const _: () = assert!((PREVIEW.x1 - PREVIEW.x0 + 1) as usize == 2 * gen::PREVIEW_COLS);

/// One period of the GEN preview curve (`gen::PREVIEW_COLS` table samples, column c = sample c x
/// TABLE_LEN / PREVIEW_COLS = the sample `preview` takes for columns c and c + PREVIEW_COLS) of the
/// setting `key`. Held as the drawn row offset (sample x PREVIEW_H / FULL, < 256), one byte per
/// column, not the 12-bit sample: the y `preview` draws from it is the same, the fw static
/// (UiState) 150 B smaller. The fw keeps one (UiState::gen_preview) and calls `update` each pass
/// before the band draw: it samples only when the shown setting plays another table
/// (`gen::same_table`), so the bands of an unchanged setting take no sample.
#[derive(Clone, Copy)]
pub struct PreviewCache {
    /// The setting the values are of (shape + frequency; the other fields do not change the table);
    /// None = empty.
    key: Option<Gen>,
    vals: [u8; gen::PREVIEW_COLS],
}

/// The preview's curve height in rows (the page's `PREVIEW_H`); the row offset of a sample fits a
/// u8.
const PREVIEW_H: i64 = page::PREVIEW_H;
const _: () = assert!(PREVIEW_H >= 0 && PREVIEW_H <= u8::MAX as i64);

/// The row offset (above the curve's bottom row) of the table sample `s`, as `preview` draws a
/// sampled column (`gen::Sampler::at` gives 0..=FULL, so the offset is <= PREVIEW_H and fits).
fn row_off(s: u16) -> u8 {
    u8::try_from(i64::from(s) * PREVIEW_H / i64::from(gen::FULL)).unwrap_or(u8::MAX)
}

impl PreviewCache {
    pub const EMPTY: PreviewCache = PreviewCache { key: None, vals: [0; gen::PREVIEW_COLS] };

    /// Hold the curve of the setting `s` shows: refilled (PREVIEW_COLS `Sampler::at`) only when the
    /// cached setting plays another table; a file ARB is drawn from its loaded table
    /// (`TablePreview`) and takes none.
    pub fn update(&mut self, s: &GenSettings) {
        self.fill(s.shape(), s.f_uhz());
    }

    /// The period of (shape, f_uhz), sampled unless held (a file ARB: none, not read).
    fn fill(&mut self, shape: gen::Shape, f_uhz: u64) -> &[u8; gen::PREVIEW_COLS] {
        if matches!(shape, gen::Shape::File(_)) || self.get(shape, f_uhz).is_some() {
            return &self.vals;
        }
        let sampler = gen::Sampler::new(shape, f_uhz);
        for (c, v) in self.vals.iter_mut().enumerate() {
            #[cfg(test)]
            sample_count::bump_at();
            *v = row_off(sampler.at(c * gen::TABLE_LEN / gen::PREVIEW_COLS));
        }
        self.key = Some(Gen { shape, f_uhz, ..Gen::default() });
        &self.vals
    }

    /// The cached period when it is the table of (shape, f_uhz).
    fn get(&self, shape: gen::Shape, f_uhz: u64) -> Option<&[u8; gen::PREVIEW_COLS]> {
        let want = Gen { shape, f_uhz, ..Gen::default() };
        self.key.filter(|k| gen::same_table(k, &want)).map(|_| &self.vals)
    }
}

impl Default for PreviewCache {
    fn default() -> Self {
        PreviewCache::EMPTY
    }
}

/// The preview samples taken on this thread (one per file-table column drawn, one per
/// `gen::Sampler::at` of `PreviewCache::fill`); `take_at` = the `gen::Sampler::at` calls alone.
#[cfg(test)]
pub(crate) mod sample_count {
    extern crate std;
    std::thread_local!(static N: core::cell::Cell<u32> = const { core::cell::Cell::new(0) });
    pub(crate) fn bump() {
        N.with(|n| n.set(n.get() + 1));
    }
    /// The count since the last `take`.
    pub(crate) fn take() -> u32 {
        N.with(|n| n.replace(0))
    }
    std::thread_local!(static AT: core::cell::Cell<u32> = const { core::cell::Cell::new(0) });
    /// A `gen::Sampler::at` (`take` counts it too).
    pub(crate) fn bump_at() {
        bump();
        AT.with(|n| n.set(n.get() + 1));
    }
    /// The `gen::Sampler::at` count since the last `take_at`.
    pub(crate) fn take_at() -> u32 {
        AT.with(|n| n.replace(0))
    }
}

#[cfg(test)]
mod preview_tests {
    extern crate std;
    use super::*;

    /// Pixel column x of a file table's preview shows table column x (x mod `PREVIEW_COLS`): the
    /// curve is not one column late.
    #[test]
    fn file_preview_pixel_column_reads_its_own_table_column() {
        let mut t = gen::TablePreview::new();
        for i in 0..gen::TABLE_LEN {
            // the column the sample belongs to, scrambled so a neighbouring column reads another
            // height
            let c = i * gen::PREVIEW_COLS / gen::TABLE_LEN;
            t.sample(i, ((c * 7 % 256) as u16) << 6);
        }
        t.done(1);
        let mut spans = std::vec::Vec::new();
        crate::tests::image(|f| {
            spans.clear();
            curve(
                f,
                gen::Shape::File(1),
                1_000_000_000,
                &t,
                &PreviewCache::EMPTY,
                |_, px, lo, hi| spans.push((px, lo, hi)),
            );
        });
        assert_eq!(spans.len(), 2 * gen::PREVIEW_COLS);
        for &(px, lo, hi) in &spans {
            let x = (px - PREVIEW.x0) as usize;
            let y = page::CURVE_BOTTOM - (i64::from(t.col(x)) * page::PREVIEW_H / 255) as i32;
            assert!(lo <= y && y <= hi, "pixel column {x} does not reach table column {x}");
        }
    }
}
