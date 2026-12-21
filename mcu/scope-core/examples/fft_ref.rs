//! Stdin / stdout front of `scope_core::fft_ref` (the host f64 reference of a device FFT view row; format and run line there).
use scope_core::fft_ref::{bin_codes, fold, mcu_spectrum, parse_codes, parse_row, spans_of};
use scope_core::fft_mcu::{COLUMNS, FLOOR_CODE};
use scope_core::fft_view::CODE_MAX;
use std::io::BufRead;

fn main() {
    let mut codes: Vec<i8> = Vec::new();
    for line in std::io::stdin().lock().lines() {
        let line = line.unwrap();
        let t: Vec<&str> = line.split_whitespace().collect();
        match t.first() {
            Some(&"CODES") => {
                codes = parse_codes(t[1]);
            }
            Some(&"ROW") => {
                let (win, f) = parse_row(&t);
                let refc = fold(&bin_codes(&codes, win), (f.start_bin & (codes.len() as u16 / 2 - 1)) as usize, f.zoom.min(3) as u32);
                let refc: [i16; COLUMNS] = std::array::from_fn(|c| refc[c].round().clamp(FLOOR_CODE as f64, CODE_MAX as f64) as i16);
                let mcu = mcu_spectrum(&codes, win, &f);
                let mcuc = mcu.cols;
                let (s, m) = spans_of(&refc, &f);
                println!("REF {} {s}\nMARK {} {m}", t[1], t[1]);
                let (s, m) = spans_of(&mcuc, &f);
                println!("MCU {} {s}\nMMARK {} {m}", t[1], t[1]);
                // per-column level codes before the display path (DB_PER_CODE dB each): the spectrum diff itself
                let j = |c: &[i16; COLUMNS]| c.iter().map(|v| v.to_string()).collect::<Vec<_>>().join(",");
                println!("REFC {} {}\nMCUC {} {}", t[1], j(&refc), t[1], j(&mcuc));
                println!("MPEAK {} {},{}", t[1], mcu.peak_bin, mcu.peak_code);
            }
            _ => {}
        }
    }
}
