//! Host f64 reference of a device FFT view row (acceptance: the view's noise floor within 1 row of an f64 reference).
//! stdin: `CODES <hex>` (the RAW record, `SHADOWR?` pages joined: 8192 (8K) or 16384 (16K) i8 codes, 2 hex digits
//! each; the FFT size = the record length), then per row
//! `ROW <name> <Rect|Hann|FlatTop> <start> <zoom> <mode> <k> <lin> <ref> <gain> <marker 0|1>` (the row's SHADOWF? view).
//! stdout per row: `REF <name> <t>/<b>,...` (300 columns, code rows as SHADOWS?) + `MARK <name> <col|->`, and the same
//! for the fw's own spectrum (fft_mcu::Run on the same codes, as fw shadow.rs): `MCU <name> ...` + `MMARK <name> ..`
//! (self-check: MCU == the unit's own SHADOWS? CH2 proves the dump is the shadow's record).
//! Also per row `REFC` / `MCUC <name> <300 column codes>` (the spectra before the display path) and `MPEAK <name> <bin>,<code>`
//! (the fw's own peak): the 16K rows (no FFT view at 16K) compare MCUC + MPEAK with the unit's SHADOWF? columns + peak.
//! Path: f64 DFT power per bin -> FPGA units (dBFS code + 1920 + 128 log2 cg, ../docs/30-take-plan §6 'Level map', fft_mcu
//! fpga_units_offset) -> FPGA fold (column = max of its bins, `fold`) -> the fw's own Trace (one update after
//! a restart, as each unit row) + fft_view::view_spans. Only the spectrum is f64; the rest is the code under test's
//! display path, so a row-level diff vs REF = spectrum error.
//! Run (the example `fft_ref` is the stdin / stdout front of this module):
//! `cargo run --release --target x86_64-unknown-linux-gnu -p scope-core --features test-support --example fft_ref < in.txt`.
//! Host only: the module exists with the `test-support` feature (or in scope-core's own tests), never in the fw; the example, the
//! unit-vector test of fpgamap (tests/unit_vectors.rs) and the python judges share it.
use crate::fft::{Fft, Mode, Window};
use crate::fft_mcu::{Fold, Run, Spectrum, COLUMNS};
use crate::take::{FftSize, FFT_COMPUTE_STEPS};
use crate::fft_view::{view_spans, Trace};
use crate::spans::Span;
use std::boxed::Box;
use std::f64::consts::PI;
use std::string::{String, ToString};
use std::vec::Vec;
use std::format;

/// dB per power code.
pub const DB_PER_CODE: f64 = 3.010299956639812 / 64.0;

fn weights(n: usize, win: Window) -> Vec<f64> {
    (0..n)
        .map(|i| {
            let x = 2.0 * PI * i as f64 / n as f64;
            match win {
                Window::Rect => 1.0,
                Window::Hann => 0.5 - 0.5 * x.cos(),
                Window::FlatTop => [0.21557895, 0.41663158, 0.277263158, 0.083578947, 0.006947368]
                    .iter()
                    .enumerate()
                    .map(|(k, &a)| if k % 2 == 0 { a } else { -a } * (k as f64 * x).cos())
                    .sum(),
            }
        })
        .collect()
}

fn fft_f64(re: &mut [f64], im: &mut [f64]) {
    let n = re.len();
    let bits = n.trailing_zeros();
    for i in 0..n {
        let j = i.reverse_bits() >> (usize::BITS - bits);
        if j > i {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        for g in (0..n).step_by(len) {
            for j in 0..len / 2 {
                let a = -2.0 * PI * j as f64 / len as f64;
                let (c, s) = (a.cos(), a.sin());
                let (u, v) = (g + j, g + j + len / 2);
                let (tr, ti) = (re[v] * c - im[v] * s, re[v] * s + im[v] * c);
                (re[v], im[v]) = (re[u] - tr, im[u] - ti);
                (re[u], im[u]) = (re[u] + tr, im[u] + ti);
            }
        }
        len *= 2;
    }
}

/// The reference model `spectrum`: dBFS per bin 0..N/2-1, floor -200.
pub fn bin_db(codes: &[i8], win: Window) -> Vec<f64> {
    let n = codes.len();
    let w = weights(n, win);
    let mut re: Vec<f64> = codes.iter().zip(&w).map(|(&c, w)| c as f64 * w).collect();
    let mut im = std::vec![0.0; n];
    fft_f64(&mut re, &mut im);
    let scale = w.iter().sum::<f64>() / 2.0 * 128.0;
    (0..n / 2).map(|k| (20.0 * (re[k].hypot(im[k]) / scale).log10()).max(-200.0)).collect()
}

/// FPGA-unit power code per bin 0..N/2 (`bin_db` + the FPGA offset, unrounded).
pub fn bin_codes(codes: &[i8], win: Window) -> Vec<f64> {
    let cg = weights(codes.len(), win).iter().sum::<f64>() / codes.len() as f64;
    bin_db(codes, win).iter().map(|db| db / DB_PER_CODE + 1920.0 + 128.0 * cg.log2()).collect()
}

/// FPGA fold (docs/45 §10): span = B >> zoom (>= 512 bins), start <= B - span, column = (k - start) 300 / span = the
/// max of its bins (unrounded; dB or codes).
pub fn fold(bins: &[f64], start: usize, zoom: u32) -> Vec<f64> {
    let b = bins.len();
    let mut span = b;
    for _ in 0..zoom {
        if span > 512 {
            span /= 2;
        }
    }
    let start = start.min(b - span);
    let mut cols = std::vec![f64::MIN; COLUMNS];
    for (k, &v) in bins.iter().enumerate().skip(start) {
        let c = (k - start) * COLUMNS / span;
        if c < COLUMNS {
            cols[c] = cols[c].max(v);
        }
    }
    cols
}

/// `CODES <hex>`: 8192 (8K) or 16384 (16K) i8 codes, 2 hex digits each (also tests/unit_vectors.rs).
pub fn parse_codes(hex: &str) -> Vec<i8> {
    let h = hex.as_bytes();
    let codes: Vec<i8> = h.chunks(2).map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap() as i8).collect();
    assert!(codes.len() == 8192 || codes.len() == 16384, "CODES: 8192 or 16384 codes, got {}", codes.len());
    codes
}

/// The FFT size of a record: 8192 codes = 8K, 16384 = 16K.
pub fn size_of(codes: &[i8]) -> FftSize {
    if codes.len() == 16384 { FftSize::K16 } else { FftSize::K8 }
}

/// `ROW <name> <win> <start> <zoom> <mode> <k> <lin> <ref> <gain> <marker>` tokens -> the view (also tests/unit_vectors.rs).
pub fn parse_row(t: &[&str]) -> (Window, Fft) {
    let win = match t[2] {
        "Rect" => Window::Rect,
        "Hann" => Window::Hann,
        "FlatTop" => Window::FlatTop,
        w => panic!("window {w}"),
    };
    let n = |i: usize| t[i].parse::<u32>().unwrap();
    let f = Fft {
        on: true,
        window: win,
        zoom: n(4) as u8,
        mode: match n(5) {
            0 => Mode::Normal,
            1 => Mode::Average,
            _ => Mode::MaxHold,
        },
        avg_k: n(6) as u8,
        linear: n(7) == 1,
        start_bin: n(3) as u16,
        ref_code: n(8) as u16,
        gain: n(9),
        marker: n(10) == 1,
        ..Fft::default()
    };
    (win, f)
}

/// The fw's own columns (shadow.rs: Run::view(K8 / K16 by the record length, win, fold, fpga units), 64-pop loads, then
/// the compute steps; 16K = 4 reads of the whole record).
pub fn mcu_spectrum(codes: &[i8], win: Window, f: &Fft) -> Spectrum {
    let size = size_of(codes);
    let mut arena = Box::new([[0i16; 2]; 4096]);
    let bins = codes.len() / 2;
    let mut r = Run::view(size, win, Fold { start: f.start_bin & (bins as u16 - 1), zoom: f.zoom.min(3) }, true);
    let pops: Vec<u16> = codes.iter().map(|&c| c as i16 as u16).collect();
    for read in 0..size.reads() {
        for (i, chunk) in pops.chunks(64).enumerate() {
            r.load(read, i * 64, chunk, &mut arena);
        }
        for step in 0..FFT_COMPUTE_STEPS {
            r.compute(read, step, &mut arena);
        }
    }
    r.spectrum()
}

pub fn spans_of(cols: &[i16; COLUMNS], f: &Fft) -> (String, String) {
    let mut trace = Trace::new();
    trace.restart();
    trace.update(cols, f.mode, f.avg_k);
    let mut out = [Span { top: -128, bottom: 127 }; COLUMNS];
    let m = view_spans(&trace, f, &mut out);
    let s: Vec<String> = out.iter().map(|s| format!("{}/{}", s.top, s.bottom)).collect();
    (s.join(","), m.map_or("-".to_string(), |c| c.to_string()))
}
