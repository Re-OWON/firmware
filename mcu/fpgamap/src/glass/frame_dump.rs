//! `FRAME?` screen dump (CDC console): the overlay codes of all 240 screen
//! rows, the live trace spans under the key and an end line, as ASCII lines; the host turns them into a picture
//! (mcu/host `uirender --frame`). No LCD read-back, no flash: the fw re-renders the bands (`draw_screen`)
//! into its band buffer and formats them here. One format; the encoder is here (no_std, no allocation), the host decoder + `Collector` in `collect` (feature `host-collect`).
//!
//! Lines (each ends CR LF; hex digits lower case):
//!   `F <y:3> <320 hex>`  screen row y (000..239): one hex digit per pixel code, x ascending; byte view = pixels
//!                        (x, x + 1) as two digits, high nibble first (328 B per line, `ROW_MAX`)
//!   `S <ch> <col0:3> <50 x ttbb>`  plot columns col0..col0 + 49 of span lane ch (1|2; 3 = lane 2): per column top then bottom
//!                        as two-digit hex of the i8 (two's complement; EMPTY = 80 7f); 6 lines per lane (`SPAN_MAX`); 18 S lines;
//!                        S lines = the last trace frame written to the span port (XY and no setup = EMPTY; at most one
//!                        LCD frame ahead of the glass while a swap is pending); S lines are the span port content;
//!                        visible only under key pixels (not on DMM/GEN/test screens)
//!   `FRAME end rows 240 sum <u32 hex> progress <0..100|-> refs <mask hex> lanes <0|1>`  sum = wrapping sum of every F payload
//!                        nibble and every S payload byte (`line_sum`); progress = the progress-bar percent the fw
//!                        shows (0x7D; not in the picture), `-` = no bar; refs = the shown REF slot mask;
//!                        lanes = 1 when the S lines (lanes 0..2) are the whole last uploaded frame (`shown_valid` and
//!                        `shown_lane2_valid`), 0 while a run fills them (the S lines are then partial: take FRAME? again)
//!   `FRAME abort <row>`  the host took no bytes (fw: 500 ms, 3 s summed); row = the F row being sent
//! Other lines in the stream (replies queued before the dump) are not part of it (`Collector` skips them).

use crate::spans::{SPAN_COLS, Span};

use crate::glass::lines::{self, HEX, Out, dec3};
#[cfg(any(test, feature = "host-collect"))]
use crate::glass::lines::{hex_value, trim_end};
#[cfg(any(test, feature = "host-collect"))]
mod collect;
use crate::glass::WIDTH;
pub use crate::glass::lines::END_MAX;
#[cfg(any(test, feature = "host-collect"))]
pub use collect::*;

/// Bytes of one `F` line: "F yyy " + 320 digits + CR LF.
pub const ROW_MAX: usize = 6 + WIDTH + 2;
/// Plot columns per `S` line.
pub const SPAN_LINE_COLS: usize = 50;
/// `S` lines per channel.
pub const SPAN_LINES: usize = SPAN_COLS / SPAN_LINE_COLS;
const _: () = assert!(SPAN_LINES * SPAN_LINE_COLS == SPAN_COLS);
/// Bytes of one `S` line: "S c ccc " + 50 x 4 digits + CR LF.
pub const SPAN_MAX: usize = 8 + 4 * SPAN_LINE_COLS + 2;

/// Format screen row `y` into `out` (the whole array is the line); `code_at(x)` = the overlay code
/// (0..=15) of pixel (x, y) (the band holding y must be drawn: rows outside it read as the key).
/// Returns the line's sum contribution (its payload nibbles).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn row(code_at: &dyn Fn(usize) -> u8, y: usize, out: &mut [u8; ROW_MAX]) -> u32 {
    out[..2].copy_from_slice(b"F ");
    dec3(&mut out[2..5], y);
    out[5] = b' ';
    let mut sum = 0;
    for (x, o) in out[6..6 + WIDTH].iter_mut().enumerate() {
        let code = code_at(x) & 0x0F;
        sum += u32::from(code);
        *o = HEX[code as usize];
    }
    out[6 + WIDTH..].copy_from_slice(b"\r\n");
    sum
}

/// `S` line `part` (0..SPAN_LINES) of span lane `lane` (0..=2, printed 1-based: `S 3` = lane 2)
/// from that lane's spans into `out` (the whole array is the line). Returns the line's sum
/// contribution (its payload bytes).
pub fn lane_line(
    spans: &[Span; SPAN_COLS],
    lane: usize,
    part: usize,
    out: &mut [u8; SPAN_MAX],
) -> u32 {
    let col0 = part * SPAN_LINE_COLS;
    out[..2].copy_from_slice(b"S ");
    out[2] = b'1' + lane as u8;
    out[3] = b' ';
    dec3(&mut out[4..7], col0);
    out[7] = b' ';
    let mut sum = 0;
    for (k, s) in spans[col0..col0 + SPAN_LINE_COLS].iter().enumerate() {
        let o = &mut out[8 + 4 * k..12 + 4 * k];
        let (t, b) = (s.top as u8, s.bottom as u8);
        sum += u32::from(t) + u32::from(b);
        o.copy_from_slice(&[
            HEX[(t >> 4) as usize],
            HEX[(t & 15) as usize],
            HEX[(b >> 4) as usize],
            HEX[(b & 15) as usize],
        ]);
    }
    out[SPAN_MAX - 2..].copy_from_slice(b"\r\n");
    sum
}

/// The sum contribution of one F or S line: F = its payload nibbles, S = its payload bytes; 0 for
/// any other line. The text side of the sums `row` and `lane_line` return (host collector, tests).
#[cfg(any(test, feature = "host-collect"))]
pub fn line_sum(line: &[u8]) -> u32 {
    let line = trim_end(line);
    if line.starts_with(b"F ") && line.len() > 6 {
        line[6..].iter().filter_map(|&d| hex_value(d)).map(u32::from).fold(0u32, u32::wrapping_add)
    } else if line.starts_with(b"S ") && line.len() > 8 {
        line[8..]
            .as_chunks::<2>()
            .0
            .iter()
            .filter_map(|p| Some(hex_value(p[0])? << 4 | hex_value(p[1])?))
            .map(u32::from)
            .fold(0u32, u32::wrapping_add)
    } else {
        0
    }
}

/// The end line's fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct End {
    pub rows: u32,
    pub sum: u32,
    /// The progress-bar percent (None = no bar shown).
    pub progress: Option<u8>,
    /// Shown REF slot mask (bit n = R(n + 1)).
    pub refs: u8,
    /// The S lines hold the whole last uploaded frame (spans::FrameUpload::shown_valid && shown_lane2_valid).
    pub lanes_valid: bool,
}

/// Format the end line into `out`; returns its length.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn end_line(end: &End, out: &mut [u8; END_MAX]) -> usize {
    let mut o = Out::new(out);
    o.end_start(b"FRAME", end.rows, end.sum);
    o.bytes(b" progress ");
    match end.progress {
        Some(p) => o.num(p.into(), 10),
        None => o.bytes(b"-"),
    }
    o.bytes(b" refs ");
    o.num(end.refs.into(), 16);
    o.bytes(b" lanes ");
    o.bytes(if end.lanes_valid { b"1" } else { b"0" });
    o.finish()
}

/// Format the abort line (`row` = the F row being sent when the host stopped taking bytes) into `out`.
#[inline(never)]
pub fn abort_line(row: usize, out: &mut [u8; END_MAX]) -> usize {
    lines::abort_line(b"FRAME", row, None, out)
}

/// The caller's side of `send_lines`: the band renderer and the byte sink (fw: the console writer).
pub trait Dump {
    /// Draw band `band` (the fw also feeds the watchdog); its screen rows, None = no such band.
    fn band(&mut self, band: usize) -> Option<core::ops::Range<usize>>;
    /// Overlay code (0..=15) of pixel (x, y), in the band `band` drew last.
    fn code(&self, x: usize, y: usize) -> u8;
    /// Send `line` whole; false = the host took no bytes for too long (the dump ends).
    fn put(&mut self, line: &[u8]) -> bool;
}

/// The whole dump in line order: the `F` rows band by band, the `S` lines of the three span lanes,
/// then the end line (`end`'s rows and sum are set here). Err = the row in flight (`HEIGHT` =
/// during the S / end lines), for the caller's abort line. One buffer for every line: the frame
/// stays below the 1 KB stack limit under the band draw.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn send_lines(d: &mut dyn Dump, lanes: [&[Span; SPAN_COLS]; 3], end: End) -> Result<(), usize> {
    const _: () = assert!(SPAN_MAX <= ROW_MAX && END_MAX <= ROW_MAX);
    use crate::glass::HEIGHT;
    let mut sum = 0u32;
    let mut line = [0u8; ROW_MAX];
    let mut band = 0;
    while let Some(rows) = d.band(band) {
        for y in rows {
            sum = sum.wrapping_add(row(&|x| d.code(x, y), y, &mut line));
            if !d.put(&line) {
                return Err(y);
            }
        }
        band += 1;
    }
    for (lane, spans) in lanes.into_iter().enumerate() {
        for part in 0..SPAN_LINES {
            let Some(s) = line.first_chunk_mut::<SPAN_MAX>() else { return Err(HEIGHT) };
            sum = sum.wrapping_add(lane_line(spans, lane, part, s));
            if !d.put(&line[..SPAN_MAX]) {
                return Err(HEIGHT);
            }
        }
    }
    let Some(e) = line.first_chunk_mut::<END_MAX>() else { return Err(HEIGHT) };
    let n = end_line(&End { rows: HEIGHT as u32, sum, ..end }, e);
    if d.put(&line[..n]) { Ok(()) } else { Err(HEIGHT) }
}

/// FRAME? `S 3` lines (span lane 2).
#[cfg(test)]
mod lane2_line_tests {
    use super::*;

    #[test]
    fn lane_line_prints_lane_2_as_s_3() {
        let mut l = [crate::spans::EMPTY; SPAN_COLS];
        l[SPAN_LINE_COLS] = Span { top: 0x12, bottom: -2 };
        let mut out = [0u8; SPAN_MAX];
        let sum = lane_line(&l, 2, 1, &mut out);
        assert_eq!(sum, line_sum(&out));
        let line = core::str::from_utf8(&out).unwrap();
        assert!(line.starts_with("S 3 ") && line.ends_with("\r\n"), "{line}");
        assert_eq!(&line[4..16], &std::format!("{SPAN_LINE_COLS:03} 12fe807f"));
        // lanes 0 / 1 differ only in the lane digit
        let mut o2 = [0u8; SPAN_MAX];
        lane_line(&l, 1, 1, &mut o2);
        assert_eq!(&o2[..2], b"S ");
        assert_eq!(o2[2], b'2');
        assert_eq!(&o2[3..], &out[3..]);
    }
}
