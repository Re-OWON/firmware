//! Tests of fpgamap::glass::frame_dump over the ui screens (the dump of the band renderer, host collector vs `Image::render`).

extern crate std;
use crate::BandFrame;
use crate::{Code, Frame, HEIGHT, WIDTH};
use dump_collect::frame::*;
use fpgamap::glass::frame_dump::*;
use fpgamap::glass::lines::CutDump;
use scope_core::spans::{EMPTY, SPAN_COLS, Span};
use std::string::String;
use std::vec::Vec;

/// `dump_lanes` with lane 2 EMPTY (Math and Trend off).
fn dump(
    draw: fn(&mut Frame),
    spans: &[[Span; SPAN_COLS]; 2],
    progress: Option<u8>,
    refs: u8,
) -> Vec<u8> {
    dump_lanes(draw, spans, &[EMPTY; SPAN_COLS], progress, refs)
}

/// The band renderer and the sink of one dump (the fw side of `send_lines`: console_cmd/screen
/// `FrameBands`, bands drawn by `draw`, the bytes kept).
struct Bands {
    frame: std::boxed::Box<Frame>,
    draw: fn(&mut Frame),
    out: Vec<u8>,
}

impl Dump for Bands {
    fn band(&mut self, band: usize) -> Option<core::ops::Range<usize>> {
        if band >= crate::BANDS {
            return None;
        }
        self.frame.begin(band);
        (self.draw)(&mut self.frame);
        Some(self.frame.y0()..self.frame.y0() + crate::BAND_ROWS)
    }

    fn code(&self, x: usize, y: usize) -> u8 {
        self.frame.get(x, y).value()
    }

    fn put(&mut self, line: &[u8]) -> bool {
        self.out.extend_from_slice(line);
        true
    }
}

/// The whole dump as the fw sends it: `send_lines`, the one line sequence both use (rows band by
/// band, the span lines of the two channel lanes and the six `S 3` lines of span lane 2, the end).
fn dump_lanes(
    draw: fn(&mut Frame),
    spans: &[[Span; SPAN_COLS]; 2],
    lane2: &[Span; SPAN_COLS],
    progress: Option<u8>,
    refs: u8,
) -> Vec<u8> {
    let mut d = Bands { frame: std::boxed::Box::new(Frame::new()), draw, out: Vec::new() };
    let end = End { rows: 0, sum: 0, progress, refs, lanes_valid: true };
    send_lines(&mut d, [&spans[0], &spans[1], lane2], end).expect("the sink takes every line");
    d.out
}

fn collect(text: &[u8]) -> std::boxed::Box<Collector> {
    let mut c = std::boxed::Box::new(Collector::new());
    for l in text.split(|&b| b == b'\n') {
        if c.line(l) {
            break;
        }
    }
    c
}

/// A trace pattern: both channels drawn, EMPTY columns, the i8 extremes.
fn pattern() -> [[Span; SPAN_COLS]; 2] {
    let mut s = [[EMPTY; SPAN_COLS]; 2];
    for c in 0..SPAN_COLS {
        let v = ((c as i32 * 7) % 160) - 80;
        s[0][c] = Span { top: (v + 3) as i8, bottom: v as i8 };
        s[1][c] = if c % 37 == 5 {
            EMPTY
        } else {
            Span { top: (40 - v / 2) as i8, bottom: (30 - v / 2) as i8 }
        };
    }
    s[0][0] = Span { top: 127, bottom: -128 };
    s[0][299] = EMPTY;
    s
}

/// Span lane 2 (the Math trace): its own pattern, EMPTY every 41st column.
fn lane2_pattern() -> [Span; SPAN_COLS] {
    let mut l = [EMPTY; SPAN_COLS];
    for (c, s) in l.iter_mut().enumerate().filter(|(c, _)| c % 41 != 7) {
        *s = Span {
            top: ((c as i32 * 5) % 150 - 60) as i8 + 4,
            bottom: ((c as i32 * 5) % 150 - 60) as i8,
        };
    }
    l
}

/// A dump of 18 S lines is whole and the collector holds lane 2; a dump without the `S 3` lines (12 S lines) or with a part
/// of them is refused; the `S 3` payload is in the sum.
#[test]
fn three_lane_dump_collects_lane_2() {
    let (spans, l2) = (pattern(), lane2_pattern());
    let text = dump_lanes(crate::main_screen::reference, &spans, &l2, None, 0);
    let c = collect(&text);
    assert!(c.verdict().is_ok(), "{:?}", c.verdict());
    assert_eq!((c.spans, c.lane2), (spans, l2));
    assert_eq!(text.windows(4).filter(|w| *w == b"\nS 3").count(), SPAN_LINES, "six S 3 lines");

    // no S 3 line, the end line's sum that of the 12 lines sent: refused for the missing lines, not for the sum
    let (mut two, mut sum) = (Vec::new(), 0u32);
    for l in text
        .split_inclusive(|&b| b == b'\n')
        .filter(|l| !l.starts_with(b"S 3") && !l.starts_with(b"FRAME end"))
    {
        sum = sum.wrapping_add(line_sum(l));
        two.extend_from_slice(l);
    }
    let mut e = [0u8; END_MAX];
    let n = end_line(
        &End { rows: HEIGHT as u32, sum, progress: None, refs: 0, lanes_valid: true },
        &mut e,
    );
    two.extend_from_slice(&e[..n]);
    assert_eq!(
        collect(&two).verdict(),
        Err(Error::Rows { rows: 240, span_lines: 12, end_rows: 240, bad: 0 })
    );

    // one S 3 line missing: not whole (Rows)
    let at = text.windows(8).position(|w| w == b"S 3 100 ").unwrap();
    let end = at + text[at..].windows(2).position(|w| w == b"\r\n").unwrap() + 2;
    let mut cut = text.clone();
    cut.drain(at..end);
    let c = collect(&cut);
    assert!(matches!(c.verdict(), Err(Error::Rows { span_lines: 17, .. })), "{:?}", c.verdict());

    // a flipped S 3 digit: the payload sum catches it
    let at = text.windows(8).position(|w| w == b"S 3 000 ").unwrap() + 8;
    let mut flipped = text.clone();
    flipped[at] = if flipped[at] == b'3' { b'4' } else { b'3' };
    assert!(matches!(collect(&flipped).verdict(), Err(Error::Sum { .. })));
}

/// Lane 2 renders under CH1 / CH2, over REF, in palette register 10 (compose stage 4), only where the
/// overlay is the key.
#[test]
fn lane_2_draws_in_palette_10_under_the_channels() {
    use fpgamap::glass::compose::{Layers, NO_REFS};
    let mut spans = [[EMPTY; SPAN_COLS]; 2];
    let mut l2 = [EMPTY; SPAN_COLS];
    l2[10] = Span { top: 20, bottom: 10 };
    l2[11] = Span { top: 20, bottom: 10 };
    spans[1][11] = Span { top: 15, bottom: 15 };
    let l = Layers { spans: &spans, refs: NO_REFS, lane2: Some(&l2) };
    let none = Layers { spans: &spans, refs: NO_REFS, lane2: None };
    // plot column 0 = screen x 11, trace y 0 = screen row 119 (compose.rs PLOT_COL0 / CENTRE_ROW)
    let (px10, px11) = (11 + 10, 11 + 11);
    let row = |t: i32| (119 - t) as usize;
    assert_eq!(l.under(px10, row(15)), crate::DEFAULT_PALETTE[10]);
    assert_ne!(none.under(px10, row(15)), crate::DEFAULT_PALETTE[10]);
    assert_eq!(l.under(px11, row(15)), crate::DEFAULT_PALETTE[3], "CH2 over lane 2");
    assert_eq!(l.under(px11, row(12)), crate::DEFAULT_PALETTE[10]);
}

/// Every test screen, dumped row by row from the band renderer, decodes to the codes of `Image::render`.
#[test]
#[expect(
    clippy::assertions_on_constants,
    reason = "the assertion pins a compile-time layout / table fact next to the code that relies on it; a const assertion would hide it from the test report"
)]
fn rows_decode_to_the_rendered_codes() {
    let mut buf = [0u8; ROW_MAX];
    assert!(ROW_MAX <= 328);
    for (name, draw) in crate::screens::ALL {
        let img = crate::tests::image(draw);
        let mut f = std::boxed::Box::new(Frame::new());
        for b in 0..crate::BANDS {
            f.begin(b);
            draw(&mut f);
            for y in f.y0()..f.y0() + crate::BAND_ROWS {
                // the whole array is the line (ROW_MAX bytes), its sum is the text's line_sum
                assert_eq!(row(&|x| f.get(x, y).value(), y, &mut buf), line_sum(&buf));
                assert_eq!(&buf[ROW_MAX - 2..], b"\r\n");
                let mut codes = [0u8; WIDTH];
                assert_eq!(decode_row(&buf, &mut codes), Some(y), "{name} row {y}");
                for (x, c) in codes.iter().enumerate() {
                    assert_eq!(*c, img.get(x, y).value(), "{name} x {x} y {y}");
                }
            }
        }
    }
    // high nibble first: pixels 0 / 1 of a row = the first two digits
    let mut f = std::boxed::Box::new(Frame::new());
    f.begin(0);
    f.set(0, 3, Code::new(0xA));
    f.set(1, 3, Code::new(0x5));
    row(&|x| f.get(x, 3).value(), 3, &mut buf);
    assert_eq!(&buf[..8], b"F 003 a5");
    let mut codes = [0u8; WIDTH];
    for bad in [&b"F 00 00"[..], b"X 000 0", &buf[..ROW_MAX - 3]] {
        assert_eq!(decode_row(bad, &mut codes), None);
    }
    for (at, b) in [(10, b'g'), (2, b'2'), (0, b'S')] {
        let mut wrong = buf;
        wrong[at] = b; // a non-hex digit / row 243 (with the next line) / not an F tag
        if at == 2 {
            wrong[3] = b'4'; // row 243
        }
        assert_eq!(decode_row(&wrong, &mut codes), None, "byte {at}");
    }
}

/// Span lines round trip, EMPTY spans and the i8 extremes included; malformed lines leave the spans untouched.
#[test]
fn span_lines_round_trip() {
    let s = pattern();
    let mut got = [[Span { top: 1, bottom: 1 }; SPAN_COLS]; 2];
    let mut got2 = [Span { top: 1, bottom: 1 }; SPAN_COLS];
    let mut buf = [0u8; SPAN_MAX];
    for (ch, lane) in s.iter().enumerate() {
        for part in 0..SPAN_LINES {
            assert_eq!(lane_line(lane, ch, part, &mut buf), line_sum(&buf));
            assert_eq!(&buf[SPAN_MAX - 2..], b"\r\n");
            assert_eq!(
                decode_span_line(&buf, &mut got, &mut got2),
                Some((ch, part * SPAN_LINE_COLS))
            );
        }
    }
    assert_eq!(got, s);
    assert_eq!(got2, [Span { top: 1, bottom: 1 }; SPAN_COLS], "S 1 / S 2 leave lane 2 alone");
    // `S 3` = span lane 2 -> lane2, the two channel lanes untouched
    let l2 = lane2_pattern();
    for part in 0..SPAN_LINES {
        lane_line(&l2, 2, part, &mut buf);
        assert_eq!(decode_span_line(&buf, &mut got, &mut got2), Some((2, part * SPAN_LINE_COLS)));
    }
    assert_eq!(got2, l2);
    assert_eq!(got, s);
    lane_line(&s[0], 0, 0, &mut buf);
    assert_eq!(&buf[..12], b"S 1 000 7f80");
    lane_line(&s[0], 0, 5, &mut buf);
    assert_eq!(&buf[4..7], b"250");
    assert_eq!(&buf[SPAN_MAX - 6..SPAN_MAX - 2], b"807f"); // column 299 EMPTY
    // the stored columns of part 5 differ from the line's payload, so a decoder that writes before it rejects shows
    let stored = Span { top: 2, bottom: 2 };
    got[0][5 * SPAN_LINE_COLS..].fill(stored);
    let before = got;
    let mut bad = buf;
    bad[2] = b'4';
    assert_eq!(decode_span_line(&bad, &mut got, &mut got2), None);
    let mut bad = buf;
    bad[6] = b'1'; // col0 251
    assert_eq!(decode_span_line(&bad, &mut got, &mut got2), None);
    assert_eq!(decode_span_line(&buf[..SPAN_MAX - 4], &mut got, &mut got2), None);
    assert_eq!(got, before);
    assert_eq!(got2, l2);
}

/// The end line round trips; one flipped nibble of an F row or one changed S byte changes the sum (the
/// collector reports Sum), a missing row is a Rows error, an abort line an Abort.
#[test]
fn end_line_and_sum() {
    let mut e = [0u8; END_MAX];
    for end in [
        End { rows: 240, sum: 0xdead_beef, progress: None, refs: 0, lanes_valid: true },
        End { rows: 240, sum: 0, progress: Some(100), refs: 0xf, lanes_valid: false },
        End { rows: 7, sum: 1, progress: Some(0), refs: 0x5, lanes_valid: true },
    ] {
        let n = end_line(&end, &mut e);
        assert_eq!(parse_end(&e[..n]), Some(end));
    }
    let n = end_line(
        &End { rows: 240, sum: 0x12ab, progress: Some(42), refs: 0x5, lanes_valid: false },
        &mut e,
    );
    assert_eq!(&e[..n], b"FRAME end rows 240 sum 12ab progress 42 refs 5 lanes 0\r\n");
    assert_eq!(parse_end(b"FRAME end rows 240 sum 0 progress 101 refs 0 lanes 1"), None);
    assert_eq!(parse_end(b"FRAME end rows 240 sum 0 progress - refs 0 lanes 1 x"), None);
    assert_eq!(parse_end(b"FRAME end rows 240 sum 0 progress - refs 0 lanes 2"), None);
    assert_eq!(parse_end(b"FRAME end rows 240 sum 0 progress - refs 0"), None);
    let n = CutDump::Frame { row: 17 }.abort_line(&mut e);
    assert_eq!(&e[..n], b"FRAME abort 17\r\n");
    assert_eq!(parse_abort(&e[..n]), Some(17));

    let spans = pattern();
    let text = dump(crate::main_screen::reference, &spans, Some(42), 0x5);
    let good = collect(&text);
    let end = good.verdict().expect("whole dump");
    assert_eq!((end.progress, end.refs), (Some(42), 0x5));
    assert_eq!(good.spans, spans);

    // flip one nibble of row 100: 'x' -> another digit
    let at = text.windows(6).position(|w| w == b"F 100 ").unwrap() + 6 + 77;
    let mut flipped = text.clone();
    flipped[at] = if flipped[at] == b'3' { b'4' } else { b'3' };
    assert!(matches!(collect(&flipped).verdict(), Err(Error::Sum { .. })));
    // one S byte changed
    let at = text.windows(8).position(|w| w == b"S 2 100 ").unwrap() + 8 + 9;
    let mut changed = text.clone();
    changed[at] = if changed[at] == b'0' { b'1' } else { b'0' };
    assert!(matches!(collect(&changed).verdict(), Err(Error::Sum { .. })));
    // a missing row
    let start = text.windows(6).position(|w| w == b"F 017 ").unwrap();
    let mut missing = text.clone();
    missing.drain(start..start + ROW_MAX);
    assert!(matches!(collect(&missing).verdict(), Err(Error::Rows { rows: 239, .. })));
    // an abort after a cut row; foreign reply lines before the dump are skipped
    let mut cut = b"KEY SYSTEM menu\r\n".to_vec();
    cut.extend_from_slice(&text[..start + 100]);
    cut.extend_from_slice(b"\r\nFRAME abort 17\r\n");
    assert_eq!(collect(&cut).verdict(), Err(Error::Abort(17)));
    assert_eq!(collect(&text[..start]).verdict(), Err(Error::NoEnd));
}

/// Fixture: the dump of screen 0 (all key) with the trace pattern, as the fw would send it; mcu/host
/// `uirender --frame` renders it and the unit-shot stub run replays it. FRAME_FIXTURE_WRITE=1
/// rewrites the file.
#[recorded::recorded("testdata/frame_screen0.txt")]
#[test]
fn screen0_fixture() {
    let text = dump(crate::screens::ALL[0].1, &pattern(), None, 0);
    assert!(collect(&text).verdict().is_ok());
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../testdata/frame_screen0.txt");
    if std::env::var_os("FRAME_FIXTURE_WRITE").is_some() {
        std::fs::write(path, &text).unwrap();
    }
    let have = std::fs::read(path).expect("fixture (FRAME_FIXTURE_WRITE=1 writes it)");
    if have != text {
        // the first differing line (an F row, an S line or the end line), both sides
        fn lines(t: &[u8]) -> Vec<&[u8]> {
            t.split_inclusive(|&c| c == b'\n').collect()
        }
        let (a, b) = (lines(&have), lines(&text));
        let at = a.iter().zip(&b).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
        let show = |l: &[&[u8]]| {
            l.get(at).map_or(String::from("(end of dump)"), |l| {
                String::from_utf8_lossy(l).trim_end().into()
            })
        };
        panic!(
            "fixture differs ({} / {} B) at line {at}:\n file: {}\n dump: {}",
            have.len(),
            text.len(),
            show(&a),
            show(&b)
        );
    }
}

/// Frame-spans (the 15:41 FRAME? failure as a regression test, spans review(d)), form: frame A
/// uploaded to the span port and shown, the next run starts (own spans cleared), finishes and is uploaded (its
/// swap pending), a third run starts. The dump made from the shown buffer decodes to the last uploaded frame B (what
/// the glass shows next), not to the cleared own spans (EMPTY).
#[test]
fn dump_of_the_shown_buffer_after_a_run_start_shows_the_last_uploaded_frame() {
    use fpgamap::span_port::SpanPort;
    use fpgamap::spans::FrameUpload;
    let a = pattern();
    let mut b = a;
    b.swap(0, 1);
    let (mut port, mut up) = (SpanPort::bus(), FrameUpload::new());
    up.start();
    *up.cur_mut() = a;
    up.finished(true);
    assert!(up.pass(&mut port, true).uploaded);
    port.frame();
    up.start(); // run 2 start: own spans cleared
    assert_eq!(*up.cur(), [[EMPTY; SPAN_COLS]; 2]);
    *up.cur_mut() = b; // run 2 finished ...
    assert_ne!(b, a);
    up.finished(true);
    assert!(up.pass(&mut port, true).uploaded); // ... uploaded: its swap pending
    up.start(); // run 3 starts
    assert!(!up.pass(&mut port, true).ran);
    port.frame();
    let c = collect(&dump(crate::screens::ALL[0].1, up.shown(), None, 0));
    assert!(c.verdict().is_ok());
    assert_eq!(c.spans, b, "the dump shows the last uploaded frame");
    assert_eq!(c.spans, port.front_spans(), "= the shown spans");
    assert_ne!(c.spans, *up.cur(), "not the cleared own spans");
}

/// Unitfix opaque overlay over the whole plot with non-EMPTY spans renders no trace pixel (S lines show only
/// under key pixels; DMM/GEN screens cover the plot).
#[test]
fn opaque_plot_hides_the_spans() {
    use fpgamap::glass::code_rgb565;
    use fpgamap::glass::compose::{Layers, NO_REFS};
    fn opaque(f: &mut Frame) {
        for y in f.y0()..f.y0() + crate::BAND_ROWS {
            for x in 0..WIDTH {
                f.set(x, y, Code::new(2));
            }
        }
    }
    let spans = pattern();
    assert!(spans[0].iter().any(|s| *s != EMPTY) && spans[1].iter().any(|s| *s != EMPTY));
    let c = collect(&dump(opaque, &spans, None, 0));
    assert!(c.verdict().is_ok());
    let layers = Layers { spans: &c.spans, refs: NO_REFS, lane2: None };
    let traces = [crate::DEFAULT_PALETTE[2], crate::DEFAULT_PALETTE[3]];
    for (y, row) in c.codes.iter().enumerate() {
        for (x, &code) in row.iter().enumerate() {
            let px = layers.pixel(code, x, y);
            assert_eq!(px, code_rgb565(2).unwrap(), "({x},{y})");
            assert!(!traces.contains(&px), "trace pixel at ({x},{y})");
        }
    }
}
