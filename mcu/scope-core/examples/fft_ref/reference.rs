//! The f64 reference spectrum of a record and its fold to the plot columns. Host only: a module of
//! the example `fft_ref` and of the tests of scope-core (`mcu/scope-core/src/lib.rs`).
use scope_core::fft::Window;
use scope_core::fft_mcu::COLUMNS;
use std::f64::consts::PI;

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

/// The level of each bin 0..N/2-1 in dBFS (0 = a full-scale sine on the bin centre), at least -200,
/// of the record less its mean as the window weighs it (the position of a trace is not in its
/// spectrum), in the 1/128 code `Run` takes it off by.
pub fn bin_db(codes: &[i8], win: Window) -> Vec<f64> {
    let n = codes.len();
    let w = weights(n, win);
    let sum_w = w.iter().sum::<f64>();
    let mean = codes.iter().zip(&w).map(|(&c, w)| f64::from(c) * w).sum::<f64>() / sum_w;
    let mean = (mean * 128.0).round() / 128.0;
    let mut re: Vec<f64> = codes.iter().zip(&w).map(|(&c, w)| (f64::from(c) - mean) * w).collect();
    let mut im = vec![0.0; n];
    fft_f64(&mut re, &mut im);
    let scale = sum_w / 2.0 * 128.0;
    (0..n / 2).map(|k| (20.0 * (re[k].hypot(im[k]) / scale).log10()).max(-200.0)).collect()
}

/// The view's fold: span = B >> zoom (>= 512 bins), start <= B - span, column = (k - start) 300 /
/// span = the max of its bins (unrounded; dB or codes).
pub fn fold(bins: &[f64], start: usize, zoom: u32) -> Vec<f64> {
    let b = bins.len();
    let mut span = b;
    for _ in 0..zoom {
        if span > 512 {
            span /= 2;
        }
    }
    let start = start.min(b - span);
    let mut cols = vec![f64::MIN; COLUMNS];
    for (k, &v) in bins.iter().enumerate().skip(start) {
        let c = (k - start) * COLUMNS / span;
        if c < COLUMNS {
            cols[c] = cols[c].max(v);
        }
    }
    cols
}
