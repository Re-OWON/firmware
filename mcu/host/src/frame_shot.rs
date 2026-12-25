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
/// refs <hex>`; a dump with a fault is the error `FRAME error <e>`, also a dump whose end line says
/// `lanes 0` (partial S lines: no picture is written).
pub(crate) fn frame_render(dump: &Path, png_path: &Path) -> Result<(), String> {
    use dump_collect::frame::{Collector, Error};
    use fpgamap::glass::compose::{Layers, NO_REFS};
    let mut c = Collector::new();
    feed_lines(dump, |line| c.line(line))?;
    let end = c.verdict().map_err(|e| match e {
        Error::PartialLanes => "FRAME error partial lanes: the end line says `lanes 0`, the S \
                                lines are not a whole frame; take FRAME? again"
            .to_string(),
        e => format!("FRAME error {e:?}"),
    })?;
    let layers = Layers { spans: &c.spans, refs: NO_REFS, lane2: Some(&c.lane2) };
    let mut data = Vec::with_capacity(WIDTH * HEIGHT * 3);
    for (y, row) in c.codes.iter().enumerate() {
        for (x, &code) in row.iter().enumerate() {
            data.extend_from_slice(&ui::rgb565_to_888(layers.pixel(code, x, y)));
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
    use dump_collect::shot::Collector;
    let mut c = Collector::new();
    feed_lines(dump, |line| c.line(line))?;
    c.verdict().map_err(|e| format!("SHOT error {e:?}"))?;
    let data: Vec<u8> = c.pixels.iter().flat_map(|&p| ui::rgb565_to_888(p)).collect();
    png_rgb(png_path, (WIDTH, HEIGHT), &data).map_err(path_err(png_path))?;
    println!("SHOT png {}", png_path.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::frame_render;
    use crate::scratch::Scratch;
    use fpgamap::glass::frame_dump::{Dump, End, send_lines};
    use scope_core::spans::{EMPTY, SPAN_COLS};
    use std::{fs, ops::Range};

    /// The fw side of FRAME?: every row code 3, one band, the lines collected as text.
    struct Lines(String);
    impl Dump for Lines {
        fn band(&mut self, band: usize) -> Option<Range<usize>> {
            (band == 0).then_some(0..ui::HEIGHT)
        }
        fn code(&self, _x: usize, _y: usize) -> u8 {
            3
        }
        fn put(&mut self, line: &[u8]) -> bool {
            self.0.push_str(std::str::from_utf8(line).unwrap());
            true
        }
    }

    /// A whole FRAME? dump as the fw sends it, with the end line's `lanes` flag as given.
    fn dump_text(lanes_valid: bool) -> String {
        let mut d = Lines(String::new());
        let lane = [EMPTY; SPAN_COLS];
        let end = End { rows: 0, sum: 0, progress: None, refs: 0, lanes_valid };
        send_lines(&mut d, [&lane, &lane, &lane], end).unwrap();
        d.0
    }

    #[test]
    fn a_dump_with_valid_lanes_is_drawn() {
        let dir = Scratch::new("frame_shot_valid");
        let (dump, png) = (dir.join("dump.txt"), dir.join("out_valid.png"));
        fs::write(&dump, dump_text(true)).unwrap();
        frame_render(&dump, &png).unwrap();
        let mut dec = png::Decoder::new(std::io::BufReader::new(fs::File::open(&png).unwrap()))
            .read_info()
            .unwrap();
        let mut data = vec![0; dec.output_buffer_size().unwrap()];
        let info = dec.next_frame(&mut data).unwrap();
        assert_eq!((info.width as usize, info.height as usize), (ui::WIDTH, ui::HEIGHT));
        let code3 = ui::rgb565_to_888(fpgamap::glass::code_rgb565(3).unwrap());
        for px in data.as_chunks::<3>().0.iter() {
            assert_eq!(px, &code3, "every row code is 3");
        }
    }

    #[test]
    fn a_dump_saved_with_crlf_line_ends_is_drawn() {
        let dir = Scratch::new("frame_shot_crlf");
        let (dump, png) = (dir.join("dump.txt"), dir.join("out.png"));
        fs::write(&dump, dump_text(true).replace('\n', "\r\n")).unwrap();
        frame_render(&dump, &png).unwrap();
    }

    #[test]
    fn a_dump_that_ends_with_lanes_0_is_an_error_and_no_picture() {
        let dir = Scratch::new("frame_shot_partial");
        let (dump, png) = (dir.join("dump.txt"), dir.join("out.png"));
        let text = dump_text(false);
        assert!(text.trim_end().ends_with(" lanes 0"), "the end line of the test dump");
        fs::write(&dump, text).unwrap();
        let err = frame_render(&dump, &png).unwrap_err();
        assert!(err.contains("lanes") && err.contains("again"), "{err}");
        assert!(!png.exists(), "a picture of partial lanes was written");
    }
}
