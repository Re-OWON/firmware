//! Host f64 reference of a device FFT view row. stdin: `CODES <hex>` (the RAW record, the pages of
//! `SHADOWR?` joined: 8192 or 16384 i8 codes, 2 hex digits each; the FFT size = the record length),
//! then per row `ROW <name> <Rect|Hann|FlatTop> <start> <zoom> <mode> <k> <lin> <ref> <gain>
//! <marker 0|1>` (the view of the row's `SHADOWF?`). Run:
//! `cargo run --release --target x86_64-unknown-linux-gnu -p scope-core --example fft_ref < in.txt`

mod reference;
mod rows;

use rows::{mcu_spectrum, parse_codes, parse_row, reference_cols, spans_of};
use scope_core::fft_mcu::COLUMNS;
use std::io::BufRead;

/// stdout per row, from the reference spectrum and from the firmware's own (`mcu_spectrum`), both
/// through the firmware's display path: `REF` / `MCU <name> <t>/<b>,...` (300 columns, code rows as
/// `SHADOWS?`), `MARK` / `MMARK <name> <col|->`, `REFC` / `MCUC <name> <300 column codes>` (before
/// the display path) and `MPEAK <name> <bin>,<code>` (the firmware's peak). A difference of `REF`
/// and `MCU` is of the spectrum; `MCU` = the unit's `SHADOWS?` CH2 shows the dump is its record.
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
                let refc = reference_cols(&codes, win, &f);
                let mcu = mcu_spectrum(&codes, win, &f);
                let mcuc = mcu.cols;
                let (s, m) = spans_of(&refc, &f);
                println!("REF {} {s}\nMARK {} {m}", t[1], t[1]);
                let (s, m) = spans_of(&mcuc, &f);
                println!("MCU {} {s}\nMMARK {} {m}", t[1], t[1]);
                // the level codes before the display path (DB_PER_CODE dB each)
                let j = |c: &[i16; COLUMNS]| {
                    c.iter().map(|v| v.to_string()).collect::<Vec<_>>().join(",")
                };
                println!("REFC {} {}\nMCUC {} {}", t[1], j(&refc), t[1], j(&mcuc));
                println!("MPEAK {} {},{}", t[1], mcu.peak_bin, mcu.peak_code);
            }
            _ => {}
        }
    }
}
