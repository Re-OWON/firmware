//! The rows of the example `fft_ref`: their text forms, the firmware's own spectrum of a record and
//! the spans of a trace. Also a module of `mcu/fpgamap/tests/unit_vectors.rs`.
use super::reference::{DB_PER_CODE, bin_db, fold};
use scope_core::fft::{Fft, Mode, Peak, Unit, Window, ZERO_DBFS_CODE, columns};
use scope_core::fft_mcu::{COLUMNS, FLOOR_CODE, Fold, Lines, Run, Spectrum};
use scope_core::fft_view::{CODE_MAX, Trace, view_spans};
use scope_core::spans::Span;
use scope_core::take::{ComputeStep, FftSize};

/// `CODES <hex>`: 8192 (8K) or 16384 (16K) i8 codes, 2 hex digits each.
pub fn parse_codes(hex: &str) -> Vec<i8> {
    let h = hex.as_bytes();
    let codes: Vec<i8> = h
        .chunks(2)
        .map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap() as i8)
        .collect();
    assert!(
        codes.len() == 8192 || codes.len() == 16384,
        "CODES: 8192 or 16384 codes, got {}",
        codes.len()
    );
    codes
}

/// The FFT size of a record: 8192 codes = 8K, 16384 = 16K.
pub fn size_of(codes: &[i8]) -> FftSize {
    if codes.len() == 16384 { FftSize::K16 } else { FftSize::K8 }
}

/// `ROW <name> <win> <start> <zoom> <mode> <k> <lin> <ref> <gain> <marker>` tokens -> the view.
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
        unit: if n(7) == 1 { Unit::Linear } else { Unit::Db },
        start_bin: n(3) as u16,
        ref_code: n(8) as u16,
        gain: n(9),
        marker: n(10) == 1,
        ..Fft::default()
    };
    (win, f)
}

/// The columns of the f64 reference spectrum in power codes.
pub fn reference_cols(codes: &[i8], win: Window, f: &Fft) -> [i16; COLUMNS] {
    let zero = f64::from(ZERO_DBFS_CODE);
    let bins: Vec<f64> = bin_db(codes, win).iter().map(|db| db / DB_PER_CODE + zero).collect();
    let start = usize::from(f.start_bin) & (bins.len() - 1);
    let cols = fold(&bins, start, u32::from(f.zoom.min(3)));
    let code = |c: usize| cols[c].round().clamp(f64::from(FLOOR_CODE), f64::from(CODE_MAX)) as i16;
    std::array::from_fn(code)
}

/// The firmware's own columns, in the call order of `mcu/fpgamap/src/take_run`: 64-pop loads, then
/// the compute steps; 16K = 2 reads of the whole record.
pub fn mcu_spectrum(codes: &[i8], win: Window, f: &Fft) -> Spectrum {
    let size = size_of(codes);
    let mut arena = Box::new([[0i16; 2]; 4096]);
    let bins = codes.len() / 2;
    let mut r =
        Run::view(size, win, Fold { start: f.start_bin & (bins as u16 - 1), zoom: f.zoom.min(3) });
    let pops: Vec<u16> = codes.iter().map(|&c| i16::from(c) as u16).collect();
    let mut lines = Lines::EMPTY;
    for read in 0..size.reads() {
        for (i, chunk) in pops.chunks(64).enumerate() {
            r.load(read, i * 64, chunk, &mut arena);
        }
        for step in ComputeStep::ALL {
            r.compute(read, step, &mut arena, &mut lines);
        }
    }
    r.spectrum()
}

/// The spans of the column codes `cols` and the marker column. The recorded unit rows this is
/// compared with have the marker in the first column of the largest plot row: the peak goes there.
pub fn spans_of(cols: &[i16; COLUMNS], f: &Fft) -> (String, String) {
    let mut trace = Trace::new();
    let mut update = |bin| {
        trace.restart();
        trace.update(cols, f.mode, f.avg_k, Peak { bin, code: 0, fine: 0 });
        trace.rows(f)
    };
    let y = update(0);
    let largest = (0..COLUMNS).fold(0, |b, c| if y[c] > y[b] { c } else { b });
    update(columns(f).bins(largest).end as u16 - 1);
    let mut out = [Span { top: -128, bottom: 127 }; COLUMNS];
    let m = view_spans(&trace, f, 0, &mut out);
    let s: Vec<String> = out.iter().map(|s| format!("{}/{}", s.top, s.bottom)).collect();
    (s.join(","), m.map_or("-".to_string(), |c| c.to_string()))
}
