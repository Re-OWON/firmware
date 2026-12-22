//! Host tests of `display` against a register mock of the FPGA overlay + read-back.
//! Mock model (interface v3, register 0x03): 0x03 = word address of the next 0x01 word, each 0x01 word + 1 (19199 -> 0);
//! 0x60 = 1 starts a capture of 1,920 composite pixels from 0x61/0x62; for `stale_us` after the start 0x64 still
//! shows the previous request's "done"; the scan fills the FIFO at `fill_us`; 0x63 before the fill reads 0x0000
//! (an empty FIFO) and consumes nothing. Time advances only through the test's `wait_us` closure.
extern crate std;
#[path = "../../testdata/record.rs"]
mod test_record;
mod display_mock_support;
use display_mock_support::*;
use fpgamap::regs::addr::{BACKLIGHT, OVERLAY_DATA, OVERLAY_PTR, PALETTE_0, SHOT_ENABLE, SHOT_STROBE};
use fpgamap::Bus as _;
use fpgamap::glass::display::*;
use ui::{screens, Frame, Image, BAND_WORDS, FRAME_WORDS, HEIGHT, UI_PALETTE, WIDTH};
use std::boxed::Box;
use std::string::String;
use std::vec::Vec;


/// Band upload: a sweep = per band overlay_ptr (0x03) = band x BAND_WORDS, then its BAND_WORDS data words, nothing
/// else (no register 0x02 write); the FPGA overlay ends equal to the full-screen image.
/// Dirty band:
/// one band uploaded alone (any order) lands on its own words only; register traffic does not move the pointer; the
/// pointer wraps 19199 -> 0.
#[test]
fn upload_all_sweeps_every_band_in_contract_order() {
    let img = main_frame();
    let m = mock(&img);
    let mut band = Box::new(Frame::new());
    assert_eq!(upload_all(&mut &m, &mut *band, &mut |b| ui::main_screen::reference(b)), FRAME_WORDS);
    let w = m.borrow().writes();
    assert_eq!(w.len(), FRAME_WORDS + ui::BANDS, "per band: its pointer + its words");
    assert!(w.iter().all(|&(r, _)| r == OVERLAY_PTR || r == OVERLAY_DATA), "only 0x03 / 0x01 writes");
    for b in 0..ui::BANDS {
        let at = b * (BAND_WORDS + 1);
        assert_eq!(w[at], (OVERLAY_PTR, (b * BAND_WORDS) as u16), "band {b} pointer");
        assert!(w[at + 1..at + 1 + BAND_WORDS].iter().all(|&(r, _)| r == OVERLAY_DATA));
    }
    assert_eq!(m.borrow().overlay, img.words().collect::<Vec<_>>());
    // dirty band: on a fresh FPGA, band 7 alone, then band 3 with palette traffic between, then the rest out of order
    let m = mock(&img);
    let all: Vec<u16> = img.words().collect();
    for (k, &b) in [7usize, 3].iter().enumerate() {
        band.begin(b);
        ui::main_screen::reference(&mut band);
        assert_eq!(upload_band(&mut &m, &*band), BAND_WORDS);
        write_palette(&mut &m);
        let ov = m.borrow();
        for (i, &v) in ov.overlay.iter().enumerate() {
            let shown = [7usize, 3][..=k].contains(&(i / BAND_WORDS));
            assert_eq!(v, if shown { all[i] } else { 0 }, "word {i} after band {b}");
        }
    }
    for b in (0..ui::BANDS).rev().filter(|b| ![7, 3].contains(b)) {
        band.begin(b);
        ui::main_screen::reference(&mut band);
        upload_band(&mut &m, &*band);
    }
    assert_eq!(m.borrow().overlay, all, "bands in any order = the full image");
    // one-band redraw (fw Sweep, P7): a readout-row change = mask of its band only -> one pointer write + its words,
    // every other word keeps the earlier image
    let dirty = ui::band_mask(100, 100);
    m.borrow_mut().clear_log();
    let mut b = ui::next_band(dirty, 0);
    while let Some(i) = b {
        band.begin(i);
        for y in band.y0()..band.y0() + ui::BAND_ROWS {
            for x in 0..ui::WIDTH {
                band.set(x, y, ui::Code::WHITE);
            }
        }
        upload_band(&mut &m, &*band);
        b = ui::next_band(dirty, i + 1);
    }
    let w = m.borrow().writes();
    let one = 100 / ui::BAND_ROWS;
    assert_eq!(w.len(), 1 + BAND_WORDS, "one band: its pointer + its words");
    assert_eq!(w[0], (OVERLAY_PTR, (one * BAND_WORDS) as u16));
    for (i, &v) in m.borrow().overlay.iter().enumerate() {
        if i / BAND_WORDS != one {
            assert_eq!(v, all[i], "word {i} outside the dirty band unchanged");
        } else {
            assert_eq!(v, band.words().next().unwrap(), "dirty band word {i} = the new (all-white) band");
        }
    }
    // wrap 19199 -> 0
    (&mut &m).write_raw(OVERLAY_PTR, (FRAME_WORDS - 1) as u16);
    (&mut &m).write_raw(OVERLAY_DATA, 0x1234);
    (&mut &m).write_raw(OVERLAY_DATA, 0x5678);
    assert_eq!((m.borrow().overlay[FRAME_WORDS - 1], m.borrow().overlay[0]), (0x1234, 0x5678));
}

#[test]
fn palette_and_backlight_registers() {
    let m = mock(&Image::new());
    write_palette(&mut &m);
    for (i, &c) in UI_PALETTE.iter().enumerate() {
        assert_eq!(m.borrow().written().or(PALETTE_0 + i as u8, 0), c);
    }
    assert_eq!(set_backlight(&mut &m, 5000), BACKLIGHT_MAX);
    assert_eq!(m.borrow().written().or(BACKLIGHT, 0), BACKLIGHT_MAX);
}


#[test]
fn capture_compare_clean_composite_matches_every_overlay_pixel() {
    for (name, draw) in screens::ALL {
        let f = image(draw);
        let m = mock(&f);
        let (r, kicks) = shot(&m, draw);
        let key = key_pixels(&f);
        assert_eq!((r.mismatched, r.ready_timeouts, r.key), (0, 0, key), "{name}");
        assert_eq!(r.matched + r.key, PIXELS as u32, "{name}");
        assert_eq!(kicks, 40, "watchdog kick per block");
        assert_eq!((r.ready0_seen, r.ready0_missed), (fpgamap::glass::readback::WINDOWS as u16, 0), "SHOT? ready0 {name}");
        assert_eq!(m.borrow().written().or(SHOT_ENABLE, 0), 0, "capture disabled at the end");
    }
}

/// The ready handshake (fpgamap::glass::readback) waits out a stale "done" of 8 us (a fixed 5 us wait did not); a stale "done"
/// longer than its STALE_MAX_US = reads from an unfilled FIFO = 0x0000 words. The mock must show that failure (else
/// the clean test above proves nothing about the stale-ready wait).
#[test]
fn stale_ready_is_waited_out_and_a_longer_one_shows_mismatches() {
    let f = main_frame();
    let m = mock(&f);
    m.borrow_mut().stale_us = 8;
    let (r, _) = shot(&m, ui::main_screen::reference);
    assert_eq!(r.mismatched, 0);
    m.borrow_mut().stale_us = 30;
    let (r, _) = shot(&m, ui::main_screen::reference);
    assert!(r.mismatched > 1000, "stale ready not modelled: {}", r.mismatched);
    assert!(r.ready0_missed > 0, "SHOT? ready0 shows the missed ready 0: {}/{}", r.ready0_seen, r.ready0_missed);
}

#[test]
fn never_ready_stops_with_one_timeout() {
    let f = main_frame();
    let m = mock(&f);
    m.borrow_mut().never_ready = true;
    let (r, kicks) = shot(&m, ui::main_screen::reference);
    assert_eq!((r.ready_timeouts, r.matched, r.mismatched, kicks), (1, 0, 0, 1));
    assert_eq!(m.borrow().written().or(SHOT_ENABLE, 0), 0);
    let mut out = [0u16; 16];
    assert!(!read_pixels(&mut &m, 0, &mut out, |us| m.borrow_mut().wait(us), 50_000));
}


#[test]
fn read_pixels_returns_the_window_from_start() {
    let f = main_frame();
    let m = mock(&f);
    let mut out = [0u16; 16];
    let start = 230 * WIDTH + 140;
    assert!(read_pixels(&mut &m, start as u32, &mut out, |us| m.borrow_mut().wait(us), 50_000));
    assert_eq!(&out[..], &m.borrow().composite[start..start + 16]);
}

// ---- BMP screenshot state machine (shot.rs) ----

/// Run a whole screenshot: `ms` advances 1 per pass, the caller confirms every cluster except the first hand-out
/// of `unconfirmed` (it must come again). Returns the file bytes (FILE_BYTES) or the failure.
fn run_shot(m: &Mock, unconfirmed: Option<u32>) -> Result<(std::vec::Vec<u8>, fpgamap::glass::shot::Shot), fpgamap::glass::shot::Error> {
    use fpgamap::glass::shot::*;
    let mut sector = [0u8; SECTOR];
    let mut s = Shot::new();
    s.start(&mut { m }, 0);
    let mut file = Vec::new();
    let mut skipped = unconfirmed;
    for ms in 0..10_000u32 {
        match s.poll(&mut { m }, ms) {
            Poll::Busy => {}
            Poll::Cluster(n) => {
                if ms < SETTLE_MS {
                    panic!("cluster before the settle time");
                }
                if skipped == Some(n) {
                    skipped = None; // not written (MSC busy): must come again
                    continue;
                }
                s.fill(&mut { m }, n, &mut sector, |us| m.borrow_mut().wait(us), 50_000)?;
                assert_eq!(file.len(), n as usize * SECTOR, "clusters strictly in order");
                file.extend_from_slice(&sector);
                s.written();
            }
            Poll::Done => {
                assert_eq!(file.len(), FILE_CLUSTERS as usize * SECTOR);
                assert!(file[FILE_BYTES as usize..].iter().all(|&b| b == 0), "zero tail after the file size");
                file.truncate(FILE_BYTES as usize);
                return Ok((file, s));
            }
            Poll::Failed(e) => return Err(e),
        }
    }
    panic!("screenshot did not finish");
}

/// 8.x-REF the composed picture (fpgamap::glass::compose, what the read-back shows) of a scene with R1 shown differs from
/// the same scene without it exactly at the REF pixels (key overlay pixels where the REF colour shows).
#[test]
fn composed_picture_with_ref() {
    use fpgamap::glass::compose::{Layers, NO_REFS, REF_COLOUR};
    use fpgamap::refwave;
    use fpgamap::spans::{Span, SPAN_COLS};
    let mut spans = [[fpgamap::spans::EMPTY; SPAN_COLS]; 2];
    let mut r1 = [refwave::EMPTY_WORD; refwave::COLS];
    for c in 0..300 {
        spans[0][c] = Span { top: (c % 90) as i8, bottom: (c % 90) as i8 - 3 };
        r1[c] = refwave::word(Span { top: (c % 120) as i8 - 40, bottom: (c % 120) as i8 - 60 });
    }
    let with = Layers { spans: &spans, refs: [Some(&r1), None, None, None], grid_solid: false, lane2: None };
    let without = Layers { spans: &spans, refs: NO_REFS, grid_solid: false, lane2: None };
    let image = main_frame();
    let mut ref_pixels = 0;
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let (pa, pb) = (with.pixel(image.get(x, y).value(), x, y), without.pixel(image.get(x, y).value(), x, y));
            let is_ref = image.get(x, y) == ui::Code::KEY && with.under(x, y) == REF_COLOUR;
            ref_pixels += is_ref as u32;
            assert_eq!(pa != pb, is_ref, "pixel {x},{y}");
            if is_ref {
                assert_eq!(pa, REF_COLOUR);
            }
        }
    }
    assert!(ref_pixels > 2000, "the REF trace is visible ({ref_pixels} pixels)");
}

/// 8.x-REF the REF info lines (0, 1 and 4 shown slots, the empty-slot text): upper left in the plot, REF colour,
/// never on the top bar; nothing drawn with no REF state.
#[test]
fn ref_info_lines() {
    use ui::draw::KEY_AREA;
    use ui::main_screen::{ref_info, ref_info_line, REF_INFO_PITCH, REF_INFO_ROW};
    use ui::refs::{Missing, RefShown};
    use fpgamap::refwave::Info;
    let info = Info { source: 0, range: 7, tb: 15, probe: 1 }; // 100 mV/div at the BNC x 10X
    let mut t = ui::text::Text24::new();
    ref_info_line(&mut t, 0, &info).unwrap();
    // the look's chrome formats: stock "1.00 V" / "500us", fresh "1.00V" / "500μs"
    let (one_volt, hundred_volt, micro_tb) =
        if cfg!(feature = "ui-stock") { ("1.00 V", "100 V", "500us") } else { ("1.00V", "100V", "500μs") };
    assert_eq!(t.as_str(), std::format!("R1 CH1 {one_volt} {micro_tb}"));
    let mut t = ui::text::Text24::new();
    ref_info_line(&mut t, 3, &Info { source: 1, range: 13, tb: 34, probe: 1 }).unwrap();
    assert_eq!(t.as_str(), std::format!("R4 CH2 {hundred_volt} 1000s"));
    let plain = main_frame();
    let render = |r: &RefShown| {
        let mut img = Box::new(Image::new());
        img.render(&mut Frame::new(), |f| {
            ui::main_screen::reference(f);
            ref_info(f, r, ui::main_screen::REF_INFO_ROW);
        });
        img
    };
    // rows that differ from the plain screen, and whether every changed pixel is inside the plot below the top bar
    let changed = |img: &Image| {
        let mut rows = std::collections::BTreeSet::new();
        let mut magenta = 0;
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                if img.get(x, y) != plain.get(x, y) {
                    rows.insert(y as i32);
                    assert!(KEY_AREA.contains(x as i32, y as i32) && y as i32 >= REF_INFO_ROW, "pixel {x},{y} outside the plot");
                    magenta += (img.get(x, y) == ui::stock::MAGENTA) as u32;
                }
            }
        }
        (rows, magenta)
    };
    let (rows, _) = changed(&render(&RefShown::new()));
    assert!(rows.is_empty(), "nothing without a REF state");
    let mut one = RefShown::new();
    (one.mask, one.info[0]) = (0b0001, Some(info));
    let (rows, magenta) = changed(&render(&one));
    assert!(magenta > 50);
    assert!(*rows.first().unwrap() >= REF_INFO_ROW && *rows.last().unwrap() < REF_INFO_ROW + REF_INFO_PITCH, "one line: {rows:?}");
    let four = RefShown { mask: 0b1111, info: [Some(info); 4], ..RefShown::new() };
    let (rows, _) = changed(&render(&four));
    assert!(*rows.last().unwrap() >= REF_INFO_ROW + 3 * REF_INFO_PITCH && *rows.last().unwrap() < REF_INFO_ROW + 4 * REF_INFO_PITCH, "four lines");
    let mut empty = RefShown::new();
    empty.not_shown(1, Missing::Empty);
    let img = render(&empty);
    let (rows, _) = changed(&img);
    assert!(*rows.last().unwrap() < REF_INFO_ROW + REF_INFO_PITCH, "one line");
    // the empty-slot text is wider than any info line of one slot: "R2: No waveform saved" = 21 glyphs
    let ink: std::vec::Vec<usize> = (0..WIDTH).filter(|&x| (0..HEIGHT).any(|y| img.get(x, y) == ui::stock::MAGENTA)).collect();
    let width = ink.last().unwrap() - ink.first().unwrap() + 1;
    #[cfg(feature = "ui-stock")]
    let (lo, hi) = (6 * 20, 6 * 21);
    // fresh look: FACE_S (proportional): the ink spans the pen advance less the last glyph's right bearing
    #[cfg(not(feature = "ui-stock"))]
    let (lo, hi) = {
        let pen = ui::face::T2.s.width("R2: No waveform saved") as usize;
        (pen - 6, pen)
    };
    assert!(width > lo && width <= hi, "{width} columns of text");
}

fn numbered_composite(m: &Mock) {
    m.borrow_mut().composite = (0..PIXELS).map(|p| (p as u32).wrapping_mul(40_503) as u16).collect();
}

#[test]
fn shot_bmp_header_and_every_pixel_bottom_up() {
    use fpgamap::glass::shot::*;
    let f = main_frame();
    let m = mock(&f);
    numbered_composite(&m);
    let (file, s) = run_shot(&m, Some(3)).expect("no failure");
    if let Ok(path) = std::env::var("SHOT_BMP_OUT") {
        std::fs::write(path, &file).unwrap(); // independent decode check (PIL) by hand
    }
    let u32_at = |o: usize| u32::from_le_bytes(file[o..o + 4].try_into().unwrap());
    assert_eq!(&file[..2], b"BM");
    assert_eq!((u32_at(2), u32_at(10), u32_at(14)), (FILE_BYTES, HEADER_BYTES as u32, 40));
    assert_eq!((u32_at(18), u32_at(22), u32_at(30)), (WIDTH as u32, HEIGHT as u32, 3));
    assert_eq!(u16::from_le_bytes([file[28], file[29]]), 16);
    assert_eq!((u32_at(54), u32_at(58), u32_at(62)), (0xF800, 0x07E0, 0x001F));
    assert_eq!(FILE_CLUSTERS, 38);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let o = HEADER_BYTES + (HEIGHT - 1 - y) * WIDTH * 2 + 2 * x;
            assert_eq!(u16::from_le_bytes([file[o], file[o + 1]]), m.borrow().composite[y * WIDTH + x], "pixel {x},{y}");
        }
    }
    let starts = m.borrow().writes().iter().filter(|(r, v)| *r == SHOT_STROBE && *v == 1).count();
    assert_eq!((s.readback.zero_seen as usize, s.readback.zero_missed), (starts, 0), "each window: stale 1 -> 0 -> ready");
    assert!(starts <= 2 * FILE_CLUSTERS as usize);
    assert_eq!(m.borrow().written().or(SHOT_ENABLE, 0), 0);
    // No block request before the settle time; 0x65 = 1 first.
    let w = m.borrow().writes();
    assert_eq!(w[0], (SHOT_ENABLE, 1));
}

#[test]
fn shot_fill_slower_than_the_stale_window_still_waits_for_the_new_ready() {
    // Damage case for the handshake: with a fixed 5 us wait a stale window of 8 us read the previous "done".
    let f = main_frame();
    let m = mock(&f);
    numbered_composite(&m);
    m.borrow_mut().stale_us = 8;
    let (file, s) = run_shot(&m, None).expect("no failure");
    let o = fpgamap::glass::shot::HEADER_BYTES + (HEIGHT - 1) * WIDTH * 2;
    assert_eq!(u16::from_le_bytes([file[o], file[o + 1]]), m.borrow().composite[0]);
    assert_eq!(s.readback.zero_missed, 0);
}

#[test]
fn shot_never_ready_fails_on_the_first_cluster_and_releases_shot_enable() {
    let f = main_frame();
    let m = mock(&f);
    m.borrow_mut().never_ready = true;
    assert_eq!(run_shot(&m, None).err(), Some(fpgamap::glass::shot::Error::Timeout(0)));
    assert_eq!(m.borrow().written().or(SHOT_ENABLE, 0), 0);
}

/// The progress bar words (0x7D) written so far: every word but the last shown (bit 0) with a percent 0..=100 that
/// never goes down, the last one 0 (hidden). Returns the percents shown.
fn assert_bar(m: &Mock) -> Vec<u8> {
    let words: Vec<u16> = m.borrow().writes().iter().filter(|w| w.0 == fpgamap::regs::addr::PROGRESS).map(|w| w.1).collect();
    let (last, shown) = words.split_last().expect("bar written");
    assert_eq!(*last, 0, "last write hides the bar: {:?}", words);
    let percents: Vec<u8> = shown
        .iter()
        .map(|&w| {
            assert_eq!(w & 1, 1, "shown: {:?}", words);
            assert!(w >> 1 <= 100, "percent: {:?}", words);
            (w >> 1) as u8
        })
        .collect();
    assert!(percents.windows(2).all(|p| p[0] <= p[1]), "monotonic: {:?}", percents);
    percents
}

#[test]
fn progress_word_layout_matches_compose() {
    // compose.py: bar_show = bit 0, bar_percent = bits 7:1 (clamped to 100 by the FPGA)
    assert_eq!(progress_word(None), 0);
    assert_eq!(progress_word(Some(0)), 1);
    assert_eq!(progress_word(Some(37)), 37 << 1 | 1);
    assert_eq!(progress_word(Some(250)), 100 << 1 | 1);
    assert_eq!((percent_of(0, 38), percent_of(19, 38), percent_of(38, 38), percent_of(50, 38), percent_of(0, 0)), (0, 50, 100, 100, 100));
    // the bar writes on a change only
    let m = mock(&Image::new());
    let mut bar = ProgressBar::new();
    for p in [Some(0), Some(0), Some(5), Some(5), None, None] {
        bar.set(&mut &m, p);
    }
    assert_eq!(m.borrow().writes().as_slice(), &[(fpgamap::regs::addr::PROGRESS, 1), (fpgamap::regs::addr::PROGRESS, 11), (fpgamap::regs::addr::PROGRESS, 0)]);
}

/// Self-cal as the firmware drives it: one model step per pass, the bar from `run.map(percent)`; the run ends Done
/// (idle inputs), Failed (a signal on the inputs, p2p 40) or cancelled by a key after `cancel_after` steps.
fn selfcal_bar(p2p: u8, cancel_after: Option<u32>) -> (Vec<u8>, Option<fpgamap::selfcal::Progress>) {
    use fpgamap::selfcal::{Progress, Sample, SelfCal};
    let master = fpgamap::fe::Cal::parse(test_record::TABLE).unwrap();
    let m = mock(&Image::new());
    let mut bar = ProgressBar::new();
    let mut run = Some(SelfCal::new());
    let mut end = None;
    let mut steps = 0;
    bar.set(&mut &m, run.as_ref().map(SelfCal::percent));
    while let Some(sc) = run.as_mut() {
        steps += 1;
        // idle inputs: every channel reads its GND marker exactly (the trace position)
        let s = sc.setup();
        let samples = [0, 1].map(|c| {
            let pos = s.ch[c].pos;
            Some(Sample { mean_milli_code: pos * 1000, p2p, top: pos as i8, base: pos as i8 })
        });
        if cancel_after == Some(steps) {
            run = None;
        } else {
            match sc.step(&master, samples) {
                Progress::Again => {}
                p => {
                    end = Some(p);
                    run = None;
                }
            }
        }
        bar.set(&mut &m, run.as_ref().map(SelfCal::percent));
        assert!(steps < 1000);
    }
    (assert_bar(&m), end)
}

#[test]
fn progress_selfcal_done_failed_cancelled() {
    let (done, end) = selfcal_bar(2, None);
    assert!(matches!(end, Some(fpgamap::selfcal::Progress::Done(_))), "{:?}", end);
    assert_eq!(done.first(), Some(&0));
    assert!(*done.last().unwrap() >= 90, "{:?}", done);
    let (failed, end) = selfcal_bar(40, None);
    assert!(matches!(end, Some(fpgamap::selfcal::Progress::Failed(fpgamap::selfcal::Fail::Signal, _))), "{:?}", end);
    assert_eq!(failed, [0]);
    let (cancelled, end) = selfcal_bar(2, Some(10));
    assert_eq!(end, None);
    assert!(cancelled.len() > 1 && *cancelled.last().unwrap() < 100, "{:?}", cancelled);
}

/// CSV save as fw csv_io (CsvIo::percent) steps it: 0 while the record is taken and the file opened, then file
/// bytes written / file bytes per written cluster (one per pass), hidden at the end ('Saved', or 'Busy' / 'Error'
/// at cluster `stop_at`). The file = a full display window (WIN_MAX rows).
#[test]
fn progress_csv_done_and_stopped() {
    const SECTOR: u32 = 4096;
    let samples: Vec<i8> = (0..fpgamap::window::WIN_MAX).map(|i| (i % 200) as i8).collect();
    let csv = fpgamap::csv::Csv {
        ch: 0,
        freq_milli_hz: Some(1_000_000),
        period_ps: Some(1_000_000_000),
        pkpk_uv: Some(1_000_000),
        mean_uv: Some(0),
        pos_uv: 0,
        probe: 10,
        amp: false,
        uv_per_code: 40_000,
        interval_ps: 10_000,
        samples: &samples,
    };
    let len = csv.len();
    let clusters = len.div_ceil(SECTOR);
    assert!(clusters >= 3, "{} B", len);
    for stop_at in [None, Some(1)] {
        let m = mock(&Image::new());
        let mut bar = ProgressBar::new();
        // request, Wait (READY), Open, Free (old chain): Some(0)
        for _ in 0..4 {
            bar.set(&mut &m, Some(0));
        }
        // Write: one cluster per pass; the pass after the last one (or the failed one) is idle
        for c in 0..clusters {
            bar.set(&mut &m, Some(percent_of(c * SECTOR, len)));
            if stop_at == Some(c) {
                break;
            }
        }
        bar.set(&mut &m, None);
        let shown = assert_bar(&m);
        assert_eq!(shown[0], 0);
        match stop_at {
            None => assert_eq!(shown.len(), clusters as usize, "{:?}", shown),
            Some(c) => assert_eq!(shown.last(), Some(&percent_of(c * SECTOR, len))),
        }
    }
}

// ---- usb screenshot stream (shot_stream.rs) ----


fn collect_stream(text: &[u8]) -> Box<fpgamap::glass::shot_stream::Collector> {
    let mut c = Box::new(fpgamap::glass::shot_stream::Collector::new());
    for l in text.split(|&b| b == b'\n') {
        if c.line(l) {
            break;
        }
    }
    c
}


/// The stream of a numbered composite (every pixel its own colour: worst case, every run 1) and of the composed
/// main screen decodes to the read-back pixels; 0x65 = 1 first, 0 at the end; one kick per window (+ the settle).
#[test]
fn shot_stream_round_trip() {
    use fpgamap::glass::shot_stream::*;
    let f = main_frame();
    let m = mock(&f);
    for composite in [None, Some(composed_main())] {
        match composite {
            Some(c) => m.borrow_mut().composite = c,
            None => numbered_composite(&m),
        }
        m.borrow_mut().clear_log();
        let (text, r, kicks) = stream_shot(&m, usize::MAX);
        assert_eq!(r, Ok(()));
        assert_eq!(kicks, 1 + fpgamap::glass::readback::WINDOWS as u32);
        let c = collect_stream(&text);
        assert_eq!(c.verdict().map(|e| e.rows), Ok(HEIGHT as u32));
        assert!(c.pixels[..] == m.borrow().composite[..], "pixels differ");
        let w = m.borrow().writes();
        assert_eq!(w[0], (SHOT_ENABLE, 1));
        assert_eq!(*w.last().unwrap(), (SHOT_ENABLE, 0));
        assert!(text.ends_with(b"\r\n") && text.starts_with(b"P 000 "));
    }
    // a run longer than RUN_MAX is split; one row of one colour = 255 + 65
    let mut e = Encoder::new();
    let mut out = Vec::new();
    for _ in 0..WIDTH {
        assert!(e.pixel(0xf800, &mut |b: &[u8]| {
            out.extend_from_slice(b);
            true
        }));
    }
    assert!(e.flush(&mut |b: &[u8]| {
        out.extend_from_slice(b);
        true
    }));
    assert_eq!(&out[..], b"P 000 f800fff80041\r\n");
    let mut row = [0u16; WIDTH];
    assert_eq!(decode_row(&out, &mut row), Some(0));
    assert!(row.iter().all(|&c| c == 0xf800));
    // malformed rows: runs short / long, run 0, non-hex, row 240
    for bad in [&b"P 000 f800ff"[..], b"P 000 f800fff80042", b"P 000 f80000f800fff80041", b"P 000 f800fgf80041", b"P 240 f800fff80041"] {
        assert_eq!(decode_row(bad, &mut row), None, "{}", String::from_utf8_lossy(bad));
    }
}

/// End / abort lines round trip; a flipped colour nibble changes the sum, a missing row is a Rows error, an abort
/// line an Abort; foreign reply lines before the stream are skipped.
#[test]
fn shot_stream_end_abort_and_sum() {
    use fpgamap::glass::frame_dump::END_MAX;
    use fpgamap::glass::shot_stream::*;
    let mut b = [0u8; END_MAX];
    let n = end_line(&End { rows: 240, sum: 0x12ab }, &mut b);
    assert_eq!(&b[..n], b"SHOT end rows 240 sum 12ab\r\n");
    assert_eq!(parse_end(&b[..n]), Some(End { rows: 240, sum: 0x12ab }));
    assert_eq!(parse_end(b"SHOT end rows 240 sum 12ab x"), None);
    for (row, why, text) in [(17, Abort::Host, &b"SHOT abort 17 host\r\n"[..]), (0, Abort::Ready, b"SHOT abort 0 ready\r\n"), (240, Abort::Stale, b"SHOT abort 240 stale\r\n")] {
        let n = abort_line(row, why, &mut b);
        assert_eq!(&b[..n], text);
        assert_eq!(parse_abort(&b[..n]), Some((row as u32, why)));
    }
    assert_eq!(parse_abort(b"SHOT abort 17 later"), None);

    let f = main_frame();
    let m = mock(&f);
    m.borrow_mut().composite = composed_main();
    let (text, _, _) = stream_shot(&m, usize::MAX);
    let mut with_reply = b"KEY SYSTEM menu\r\n".to_vec();
    with_reply.extend_from_slice(&text);
    assert!(collect_stream(&with_reply).verdict().is_ok());
    // flip one colour nibble of row 100 (the first digit of its first pair)
    let at = text.windows(6).position(|w| w == b"P 100 ").unwrap() + 6;
    let mut flipped = text.clone();
    flipped[at] = if flipped[at] == b'3' { b'4' } else { b'3' };
    assert!(matches!(collect_stream(&flipped).verdict(), Err(Error::Sum { .. })));
    // a missing row
    let start = text.windows(6).position(|w| w == b"P 017 ").unwrap();
    let len = text[start..].iter().position(|&c| c == b'\n').unwrap() + 1;
    let mut missing = text.clone();
    missing.drain(start..start + len);
    assert!(matches!(collect_stream(&missing).verdict(), Err(Error::Rows { rows: 239, .. })));
    // a cut row, then the abort line
    let mut cut = text[..start + 20].to_vec();
    cut.extend_from_slice(b"\r\nSHOT abort 17 host\r\n");
    assert_eq!(collect_stream(&cut).verdict(), Err(Error::Abort(17, Abort::Host)));
    assert_eq!(collect_stream(&text[..start]).verdict(), Err(Error::NoEnd));
}

/// Every early end releases 0x65: the host stops taking bytes (row in flight), 0x64 never ready, a window whose
/// ready 0 was not seen (stale, no end line).
#[test]
fn shot_stream_aborts_release_shot_enable() {
    use fpgamap::glass::shot_stream::Abort;
    let f = main_frame();
    let m = mock(&f);
    m.borrow_mut().composite = composed_main();
    let (whole, _, _) = stream_shot(&m, usize::MAX);
    let row50 = whole.windows(6).position(|w| w == b"P 050 ").unwrap();
    let (got, r, _) = stream_shot(&m, row50 + 10);
    assert!(matches!(r, Err((50 | 51, Abort::Host))), "{r:?}"); // the row whose bytes were in the refused chunk
    assert!(got.len() <= row50 + 10);
    assert_eq!(m.borrow().written().or(SHOT_ENABLE, 0), 0);
    let (_, r, _) = stream_shot(&m, whole.len() - 5); // the end line refused
    assert_eq!(r, Err((HEIGHT, Abort::Host)));
    assert_eq!(m.borrow().written().or(SHOT_ENABLE, 0), 0);
    m.borrow_mut().never_ready = true;
    let (got, r, kicks) = stream_shot(&m, usize::MAX);
    assert_eq!((got.len(), r, kicks), (0, Err((0, Abort::Ready)), 2));
    assert_eq!(m.borrow().written().or(SHOT_ENABLE, 0), 0);
    m.borrow_mut().never_ready = false;
    m.borrow_mut().stale_us = 30; // longer than the handshake's STALE_MAX_US: the ready 0 is never seen
    let (got, r, _) = stream_shot(&m, usize::MAX);
    assert_eq!(r, Err((HEIGHT, Abort::Stale)));
    assert!(!got.windows(9).any(|w| w == b"SHOT end "), "no end line");
    assert_eq!(m.borrow().written().or(SHOT_ENABLE, 0), 0);
}

