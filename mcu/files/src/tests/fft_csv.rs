//! Host tests of the FFT export (fft_csv::FftCsvIo): a held view (synthetic column codes with a 10
//! kHz line at 1 MS/s, 16K points), the file against the columns and the peak table, a CH1+CH2
//! view, refusals and a trace that changes.
use super::*;
use crate::export::SHORT_ROW;
use crate::fft_csv::{FftCsvIo, Scale, Shown};
use scope_core::fft::{Fft, Source as FftSource, Unit};
use scope_core::fft_mcu::COLUMNS;
use scope_core::fft_view::Trace;
use scope_core::timebase::Tb;
use std::println;
use std::string::{String, ToString};

/// The file of the export.
const NAME: &str = "FFT.CSV";

/// No offset, volt probes: the dBFS exports ignore the scale.
const NONE: [Scale; 2] = [Scale { off_tenths: 0, unit: "dBV" }; 2];

/// The columns below half the sample rate at zoom x1: the rows of the file.
const SHOWN: usize = 250;

/// 1 MS/s.
const RATE_MILLI: u64 = 1_000_000_000;

fn view() -> Fft {
    Fft { on: true, peaks: true, ..Fft::default() }
}

/// `view` of whole signals at `RATE_MILLI`.
fn shown(view: Option<Fft>, ch_on: [bool; 2], scale: [Scale; 2]) -> Shown {
    Shown { view, rate_milli_sps: RATE_MILLI, ch_on, scale, too_large: false }
}

/// A trace whose columns are code `base` with a line of `top` at column `at`; the run's peak
/// recorded as the label's (bin of the line, the line's dBFS code).
fn trace(f: &Fft, base: i16, at: usize, top: i16) -> Trace {
    let mut cols = [base; COLUMNS];
    cols[at] = top;
    let mhz = scope_core::fft::columns(f).centre_milli_hz(at, RATE_MILLI);
    let bin = (mhz * u64::from(f.points()) / RATE_MILLI) as u16;
    let mut t = Trace::new();
    t.update(
        &cols,
        f.mode,
        f.avg_k,
        scope_core::fft::Peak { bin, code: top - scope_core::fft::ZERO_DBFS_CODE as i16, fine: 0 },
    );
    t
}

fn lines(d: &mut Ram) -> Vec<String> {
    let f = file(d, NAME).unwrap();
    let text = String::from_utf8(f).unwrap();
    text.split_inclusive("\r\n").map(|s| s.to_string()).collect()
}

fn run(io: &mut FftCsvIo, d: &mut Ram, traces: &[Trace; 2]) -> Outcome {
    for ms in 6..2000 {
        if let Some(o) = io.poll(d, traces, ms) {
            return o;
        }
    }
    panic!("the export did not end");
}

/// One spectrum: header, a row for each column up to half the sample rate (centre frequency
/// rising, level in dBFS tenths), the peak
/// section; the strongest file row is the peak table's row 1 column and the levels agree within 0.1
/// dB.
#[test]
fn export_writes_the_columns_and_the_peak_table() {
    let f = view();
    let traces = [trace(&f, 292, 100, 1792), Trace::new()];
    let (mut d, mut io) = (ram(), FftCsvIo::new());
    without(&mut d, NAME);
    assert!(io.request(&shown(Some(f), [true, false], NONE), &traces, 5).is_none());
    assert_eq!(io.percent(), Some(0));
    let o = run(&mut io, &mut d, &traces);
    assert_eq!((o.note, o.name), (FileResult::Saved, FileName::Fft));
    assert!(io.idle() && io.percent().is_none());
    let l = lines(&mut d);
    assert!(
        l.iter()
            .enumerate()
            .all(|(r, x)| x.ends_with("\r\n")
                && (x.len() == SHORT_ROW || [0, SHOWN + 1].contains(&r))),
        "fixed width but the headers, CRLF ended"
    );
    super::no_blank_at_a_cell_end(&l[0]);
    super::no_blank_at_a_cell_end(&l[SHOWN + 1]);
    assert_eq!(l[0], "Hz,CH1 dBFS\r\n");
    let col: Vec<(f64, f64)> = l[1..=SHOWN]
        .iter()
        .map(|x| {
            let v: Vec<&str> = x.trim().split(',').collect();
            (v[0].parse().unwrap(), v[1].parse().unwrap())
        })
        .collect();
    assert!(col.windows(2).all(|w| w[0].0 < w[1].0), "frequency rises");
    let (best, lvl) = col
        .iter()
        .enumerate()
        .fold((0, f64::MIN), |b, (i, &(_, v))| if v > b.1 { (i, v) } else { b });
    assert_eq!(best, 100);
    assert_eq!(l[SHOWN + 1], "Peak,Hz,dBFS\r\n");
    let p: Vec<&str> = l[SHOWN + 2].trim().split(',').collect();
    assert_eq!(p[0], "1");
    let (pf, pl): (f64, f64) = (p[1].parse().unwrap(), p[2].parse().unwrap());
    assert!((pl - lvl).abs() <= 0.2, "peak row {pl} vs column {lvl}");
    assert!(
        (pf - col[best].0).abs() < 500.0 * 1000.0 / SHOWN as f64,
        "peak frequency {pf} in the column {}",
        col[best].0
    );
    assert_eq!(
        l.len(),
        1 + SHOWN + 2,
        "header, columns, peak header, one peak (a lone line has no harmonic: no THD)"
    );
    println!("{}", l[..4].concat().replace("\r\n", "\n"));
    println!("{}", l[SHOWN + 1..].concat().replace("\r\n", "\n"));
}

/// CH1+CH2 with both shown: a level field per lane, the header names both; refusals: FFT off, no
/// spectrum, a running export.
#[test]
fn both_lanes_and_refusals() {
    let f = Fft { source: FftSource::Both { next_ch2: false }, ..view() };
    let traces = [trace(&f, 292, 100, 1792), trace(&f, 192, 200, 1592)];
    let (mut d, mut io) = (ram(), FftCsvIo::new());
    without(&mut d, NAME);
    assert!(io.request(&shown(Some(f), [true, true], NONE), &traces, 0).is_none());
    let busy = io.request(&shown(Some(f), [true, true], NONE), &traces, 1).unwrap();
    assert_eq!((busy.note, busy.name), (FileResult::Busy, FileName::Fft));
    assert_eq!(run(&mut io, &mut d, &traces).note, FileResult::Saved);
    let l = lines(&mut d);
    assert_eq!(l[0].trim(), "Hz,CH1 dBFS,CH2 dBFS");
    assert_eq!(l[1 + 200].trim().split(',').count(), 3);
    assert_eq!(
        io.request(&shown(None, [true, true], NONE), &traces, 0).unwrap().note,
        FileResult::NoData
    );
    assert_eq!(
        io.request(&shown(Some(Fft { on: false, ..f }), [true, true], NONE), &traces, 0)
            .unwrap()
            .note,
        FileResult::NoData
    );
    assert_eq!(
        io.request(&shown(Some(f), [true, true], NONE), &[Trace::new(), Trace::new()], 0)
            .unwrap()
            .note,
        FileResult::NoData
    );
    assert_eq!(
        io.request(&shown(Some(view()), [true, false], NONE), &[Trace::new(), Trace::new()], 0)
            .unwrap()
            .note,
        FileResult::NoData
    );
}

/// A new FFT run while the file is written (the columns differ from the request's) ends the export
/// "No data".
#[test]
fn a_changed_trace_ends_the_export() {
    let f = view();
    let traces = [trace(&f, 292, 100, 1792), Trace::new()];
    let other = [trace(&f, 292, 101, 1792), Trace::new()];
    let (mut d, mut io) = (ram(), FftCsvIo::new());
    without(&mut d, NAME);
    assert!(io.request(&shown(Some(f), [true, false], NONE), &traces, 0).is_none());
    assert!(io.poll(&mut d, &traces, 1).is_none());
    assert_eq!(run(&mut io, &mut d, &other).note, FileResult::NoData);
    assert!(file(&mut d, NAME).is_none(), "the partial file is removed");
}

/// The same change of the level in two columns 32 apart is a change of the trace.
#[test]
fn an_equal_change_of_two_columns_ends_the_export() {
    let f = view();
    let floor = scope_core::fft::Peak { bin: 0, code: scope_core::fft_mcu::FLOOR_CODE, fine: 0 };
    let flat = |changed: &[usize]| {
        let mut cols = [292i16; COLUMNS];
        changed.iter().for_each(|&c| cols[c] = 300);
        let mut t = Trace::new();
        t.update(&cols, f.mode, f.avg_k, floor);
        [t, Trace::new()]
    };
    let traces = flat(&[]);
    let (mut d, mut io) = (ram(), FftCsvIo::new());
    without(&mut d, NAME);
    assert!(io.request(&shown(Some(f), [true, false], NONE), &traces, 0).is_none());
    assert!(io.poll(&mut d, &traces, 1).is_none());
    assert_eq!(run(&mut io, &mut d, &flat(&[200, 232])).note, FileResult::NoData);
}

/// The dBV Unit: the header and the peak header name dBV and every level is the dBFS export's level
/// plus the channel's offset (CH1+CH2: each lane its own); the Math source stays dBFS.
#[test]
fn dbv_unit_writes_dbv_levels() {
    const OFF: [Scale; 2] =
        [Scale { off_tenths: 112, unit: "dBV" }, Scale { off_tenths: 52, unit: "dBV" }];
    let both = Fft { source: FftSource::Both { next_ch2: false }, ..view() };
    let traces = [trace(&both, 292, 100, 1792), trace(&both, 192, 200, 1592)];
    let export = |f: Fft, off: [Scale; 2], ch_on: [bool; 2]| {
        let (mut d, mut io) = (ram(), FftCsvIo::new());
        without(&mut d, NAME);
        assert!(io.request(&shown(Some(f), ch_on, off), &traces, 0).is_none());
        assert_eq!(run(&mut io, &mut d, &traces).note, FileResult::Saved);
        lines(&mut d)
    };
    let fs = export(both, OFF, [true, true]);
    let v = export(Fft { unit: Unit::DbV, ..both }, OFF, [true, true]);
    assert_eq!(fs.len(), v.len());
    assert_eq!(fs[0].trim(), "Hz,CH1 dBFS,CH2 dBFS");
    assert_eq!(v[0].trim(), "Hz,CH1 dBV,CH2 dBV");
    assert_eq!(v[SHOWN + 1].trim(), "Peak,Hz,dBV");
    let num = |s: &str| s.trim().parse::<f64>().unwrap();
    let mut seen = [0; 2];
    for r in 1..=SHOWN {
        let (a, b): (Vec<&str>, Vec<&str>) =
            (fs[r].trim().split(',').collect(), v[r].trim().split(',').collect());
        for k in 0..2 {
            assert_eq!(a[1 + k].is_empty(), b[1 + k].is_empty(), "the code floor stays empty");
            if !a[1 + k].is_empty() {
                let d = num(b[1 + k]) - num(a[1 + k]);
                assert!((d - [11.2, 5.2][k]).abs() < 0.11, "row {r} lane {k}: {d}");
                seen[k] += 1;
            }
        }
    }
    assert!(seen[0] > 0 && seen[1] > 0);
    let (pa, pv): (Vec<&str>, Vec<&str>) =
        (fs[SHOWN + 2].trim().split(',').collect(), v[SHOWN + 2].trim().split(',').collect());
    assert!((num(pv[2]) - num(pa[2]) - 11.2).abs() < 0.11, "the peak row is the first lane's");
    // Math has no volt scale: dBFS
    let m = export(Fft { unit: Unit::DbV, source: FftSource::Math, ..view() }, OFF, [true, false]);
    assert_eq!(m[0].trim(), "Hz,Math dBFS");
}

/// A current probe: the header names dBA for that channel (the label's rule), the number keeps the
/// probe factor.
#[test]
fn dbv_unit_names_dba_for_a_current_probe() {
    let both = Fft { source: FftSource::Both { next_ch2: false }, unit: Unit::DbV, ..view() };
    let traces = [trace(&both, 292, 100, 1792), trace(&both, 192, 200, 1592)];
    let export = |scale: [Scale; 2]| {
        let (mut d, mut io) = (ram(), FftCsvIo::new());
        without(&mut d, NAME);
        assert!(io.request(&shown(Some(both), [true, true], scale), &traces, 0).is_none());
        assert_eq!(run(&mut io, &mut d, &traces).note, FileResult::Saved);
        lines(&mut d)
    };
    let amps = Scale { off_tenths: 1112, unit: "dBA" };
    let volts = Scale { off_tenths: 52, unit: "dBV" };
    let a = export([amps, volts]);
    assert_eq!(a[0].trim(), "Hz,CH1 dBA,CH2 dBV");
    assert_eq!(a[SHOWN + 1].trim(), "Peak,Hz,dBA");
    let b = export([volts, amps]);
    assert_eq!(b[0].trim(), "Hz,CH1 dBV,CH2 dBA");
    assert_eq!(b[SHOWN + 1].trim(), "Peak,Hz,dBV");
    let v = export([Scale { unit: "dBV", ..amps }, volts]);
    let rest = |l: &[String]| [&l[1..=SHOWN], &l[SHOWN + 2..]].concat();
    assert_eq!(
        rest(&a),
        rest(&v),
        "the probe factor stays in the number, the unit only in the headers"
    );
}

/// The longest rows: one and two channels at their highest sample rate, the lowest and the highest
/// level a column can hold, with the lowest and the highest dBV offset (5 mV/div at 1X, 10 V/div at
/// 1000X). No digit of them is cut.
#[test]
fn the_longest_frequency_and_levels_of_either_sign_are_written_whole() {
    let highest_rate = |both: bool| {
        let rate = |tb| {
            let mut setup = Setup { tb, ..Setup::default() };
            (setup.ch[0].on, setup.ch[1].on) = (true, both);
            setup.acq().derive().rate_milli_sps()
        };
        Tb::ALL.into_iter().map(rate).max().unwrap()
    };
    let top = scope_core::fft_view::CODE_MAX as i16;
    // column codes (base, line); offset; the texts of base and line
    let levels = [((1, 215), -348, ["-119.0", "-109.0"]), ((1, top), 912, ["7.0", "199.5"])];
    // bin 8176 of 8192 is the middle of the last column, the line of a peak whose line the run did
    // not keep; its frequency; the longest row
    let bin = 8176;
    // one channel at 250 MSa/s, on the HDS2202 at 125
    let (one_rate, one_peak_hz, one_longest) = if is_hds2202() {
        (125_000_000_000, "62377929.688", 21)
    } else {
        (250_000_000_000, "124755859.375", 22)
    };
    let views = [
        (false, one_rate, "Hz,CH1 dBV\r\n", one_peak_hz, one_longest),
        (true, 125_000_000_000, "Hz,CH1 dBV,CH2 dBV\r\n", "62377929.688", 26),
    ];
    for (both, rate, header, peak_hz, want_longest) in views {
        assert_eq!(highest_rate(both), rate, "both channels: {both}");
        let source = if both { FftSource::Both { next_ch2: false } } else { FftSource::Ch1 };
        let f = Fft { source, unit: Unit::DbV, ..view() };
        let mut longest = 0;
        for ((base, line), off_tenths, [base_text, line_text]) in levels {
            let mut cols = [base; COLUMNS];
            cols[SHOWN - 1] = line;
            let code = line - scope_core::fft::ZERO_DBFS_CODE as i16;
            let mut t = Trace::new();
            t.update(&cols, f.mode, f.avg_k, scope_core::fft::Peak { bin, code, fine: 0 });
            let traces = [t.clone(), t];

            // the span is 0 .. rate / 2
            let mut rows: Vec<String> = (0..SHOWN as u64)
                .map(|c| {
                    let milli = (2 * c + 1) * (rate / 2) / (2 * SHOWN as u64);
                    let level = if c == SHOWN as u64 - 1 { line_text } else { base_text };
                    let second = if both { std::format!(",{level}") } else { String::new() };
                    std::format!("{}.{:03},{level}{second}", milli / 1000, milli % 1000)
                })
                .collect();
            rows.push(std::format!("1,{peak_hz},{line_text}"));
            longest = rows.iter().map(String::len).fold(longest, usize::max);
            let mut want: Vec<String> = rows.iter().map(|r| std::format!("{r:>30}\r\n")).collect();
            want.insert(0, header.to_string());
            want.insert(SHOWN + 1, "Peak,Hz,dBV\r\n".to_string());

            let (mut d, mut io) = (ram(), FftCsvIo::new());
            without(&mut d, NAME);
            let scale = [Scale { off_tenths, unit: "dBV" }; 2];
            assert!(
                io.request(
                    &Shown { rate_milli_sps: rate, ..shown(Some(f), [true, both], scale) },
                    &traces,
                    0
                )
                .is_none()
            );
            assert_eq!(run(&mut io, &mut d, &traces).note, FileResult::Saved);
            let got = lines(&mut d);
            let at = got.iter().zip(&want).position(|(a, b)| a != b);
            assert_eq!(at.map(|r| (r, &got[r], &want[r])), None, "{header:?} {off_tenths}");
            assert_eq!(got.len(), want.len(), "{header:?} {off_tenths}: lines");
        }
        assert_eq!(longest, want_longest, "{header:?}: of the 30 bytes before CRLF");
    }
}
