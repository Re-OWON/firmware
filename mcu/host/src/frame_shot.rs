//! `--frame` / `--shot`: the picture of a FRAME? dump or a SCREENSHOT dump.
use crate::screens::png_rgb;
use std::{fs, path::Path};
use ui::{HEIGHT, WIDTH};

/// Gives every line of the dump file to `line` until it returns true (the end of the dump).
fn feed_lines(dump: &Path, mut line: impl FnMut(&[u8]) -> bool) {
    let text = fs::read(dump).unwrap_or_else(|e| panic!("{}: {e}", dump.display()));
    for l in text.split(|&b| b == b'\n') {
        if line(l) {
            break;
        }
    }
}

/// `--frame`: decode a FRAME? dump and write its picture; prints `FRAME png <path> progress <n|->
/// refs <hex>`, or `FRAME error <e>` and exit 1.
pub(crate) fn frame_render(dump: &Path, png_path: &Path) -> i32 {
    use fpgamap::glass::compose::{Layers, NO_REFS};
    use fpgamap::glass::frame_dump::Collector;
    let mut c = Box::new(Collector::new());
    feed_lines(dump, |line| c.line(line));
    let end = match c.verdict() {
        Ok(end) => end,
        Err(e) => {
            println!("FRAME error {e:?}");
            return 1;
        }
    };
    let layers = Layers { spans: &c.spans, refs: NO_REFS, lane2: Some(&c.lane2) };
    let mut data = Vec::with_capacity(WIDTH * HEIGHT * 3);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            data.extend_from_slice(&ui::rgb565_to_888(layers.pixel(c.image.get(x, y), x, y)));
        }
    }
    png_rgb(png_path, (WIDTH, HEIGHT), &data)
        .unwrap_or_else(|e| panic!("{}: {e}", png_path.display()));
    let progress = end.progress.map_or("-".to_string(), |p| p.to_string());
    println!("FRAME png {} progress {progress} refs {:x}", png_path.display(), end.refs);
    0
}

/// `--shot`: decode a SCREENSHOT stream and write its picture; prints `SHOT png <path>`, or `SHOT
/// error <e>` and exit 1.
pub(crate) fn shot_render(dump: &Path, png_path: &Path) -> i32 {
    use fpgamap::glass::shot_stream::Collector;
    let mut c = Box::new(Collector::new());
    feed_lines(dump, |line| c.line(line));
    if let Err(e) = c.verdict() {
        println!("SHOT error {e:?}");
        return 1;
    }
    let data: Vec<u8> = c.pixels.iter().flat_map(|&p| ui::rgb565_to_888(p)).collect();
    png_rgb(png_path, (WIDTH, HEIGHT), &data)
        .unwrap_or_else(|e| panic!("{}: {e}", png_path.display()));
    println!("SHOT png {}", png_path.display());
    0
}
