//! `--frame` / `--shot`: the picture of a FRAME? dump or a SCREENSHOT dump.
use crate::screens::{path_err, png_rgb};
use std::{fs, path::Path};
use ui::{HEIGHT, WIDTH};

/// Gives every line of the dump file to `line` until it returns true (the end of the dump).
fn feed_lines(dump: &Path, mut line: impl FnMut(&[u8]) -> bool) -> Result<(), String> {
    let text = fs::read(dump).map_err(path_err(dump))?;
    for l in text.split(|&b| b == b'\n') {
        if line(l) {
            break;
        }
    }
    Ok(())
}

/// `--frame`: decode a FRAME? dump and write its picture; prints `FRAME png <path> progress <n|->
/// refs <hex>`; a dump with a fault is the error `FRAME error <e>`.
pub(crate) fn frame_render(dump: &Path, png_path: &Path) -> Result<(), String> {
    use fpgamap::glass::compose::{Layers, NO_REFS};
    use fpgamap::glass::frame_dump::Collector;
    let mut c = Box::new(Collector::new());
    feed_lines(dump, |line| c.line(line))?;
    let end = c.verdict().map_err(|e| format!("FRAME error {e:?}"))?;
    let layers = Layers { spans: &c.spans, refs: NO_REFS, lane2: Some(&c.lane2) };
    let mut data = Vec::with_capacity(WIDTH * HEIGHT * 3);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            data.extend_from_slice(&ui::rgb565_to_888(layers.pixel(c.image.get(x, y), x, y)));
        }
    }
    png_rgb(png_path, (WIDTH, HEIGHT), &data).map_err(path_err(png_path))?;
    let progress = end.progress.map_or("-".to_string(), |p| p.to_string());
    println!("FRAME png {} progress {progress} refs {:x}", png_path.display(), end.refs);
    Ok(())
}

/// `--shot`: decode a SCREENSHOT stream and write its picture; prints `SHOT png <path>`; a stream
/// with a fault is the error `SHOT error <e>`.
pub(crate) fn shot_render(dump: &Path, png_path: &Path) -> Result<(), String> {
    use fpgamap::glass::shot_stream::Collector;
    let mut c = Box::new(Collector::new());
    feed_lines(dump, |line| c.line(line))?;
    c.verdict().map_err(|e| format!("SHOT error {e:?}"))?;
    let data: Vec<u8> = c.pixels.iter().flat_map(|&p| ui::rgb565_to_888(p)).collect();
    png_rgb(png_path, (WIDTH, HEIGHT), &data).map_err(path_err(png_path))?;
    println!("SHOT png {}", png_path.display());
    Ok(())
}
