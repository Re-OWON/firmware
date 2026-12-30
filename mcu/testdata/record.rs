//! A made-up settings / calibration record for the host tests, in the layout of `SYSTEM/TABLE.BIN`
//! (offsets: scope-core `fe.rs` and `gen.rs`). The numbers are invented: round values of a
//! plausible size, from no instrument. Used as
//! `#[cfg(test)] #[path = "../../testdata/record.rs"] mod test_record;` (path relative to the
//! including file).

pub const TABLE: &[u8] = &build();

extern crate std;

/// The record of the authors' instrument, only for tests marked
/// `#[recorded("testdata/TABLE.BIN")]`: their expected values were worked out from that record.
pub fn device_table() -> std::vec::Vec<u8> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../testdata/TABLE.BIN");
    std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// Offset DAC mid code of CH1 / CH2 (trace position 0).
const DAC_MID: [u16; 2] = [15_000, 15_040];
/// Half the offset DAC span per range 4..=13 (the attenuator repeats the first five steps at range
/// 9).
const DAC_HALF: [u16; 10] = [140, 280, 700, 1400, 2800, 140, 280, 570, 1430, 2840];
/// Gain word at range 4 of CH1 / CH2; one less per range step.
const GAIN: [u16; 2] = [980, 960];

const fn put(mut r: [u8; 2156], at: usize, v: u16) -> [u8; 2156] {
    let b = v.to_le_bytes();
    r[at] = b[0];
    r[at + 1] = b[1];
    r
}

const fn build() -> [u8; 2156] {
    let mut r = [0u8; 2156];
    let model = b"HDS272SE_1"; // the tag; the name on the case is HDS307S
    let mut i = 0;
    while i < model.len() {
        r[0x22C + i] = model[i];
        i += 1;
    }
    let serial = b"12345678";
    let mut i = 0;
    while i < serial.len() {
        r[0x218 + i] = serial[i]; // fw instrument.rs `SERIAL_FIELD`
        i += 1;
    }
    let mut ch = 0;
    while ch < 2 {
        let mut k = 0;
        while k < DAC_HALF.len() {
            let at = 32 * ch + 2 * (4 + k);
            r = put(r, 0x3EA + at, DAC_MID[ch] + DAC_HALF[k]); // lower end of the trace position
            r = put(r, 0x42A + at, DAC_MID[ch] - DAC_HALF[k]); // upper end
            r = put(r, 0x46A + at, GAIN[ch] - k as u16);
            k += 1;
        }
        ch += 1;
    }
    r = put(r, 0x6A0, 1); // ADC offset trim, lower and upper end
    r = put(r, 0x6A8, 1);
    // generator: flatness mode, correction (1 / 10000) at 30 MHz, 1, 5, 10, 15, 20, 25 MHz
    r = put(r, 0x26E, 1);
    let flat = [2200, 0, 80, 300, 600, 1000, 1500];
    // two amplitude bands: count, PWM words, then per band (mV, gain) at both ends
    let bands = [2, 8500, 2700];
    let points = [20, 1340, 500, 33_300, 501, 5440, 5000, 54_200];
    // offset line: mV -> code
    let line: [i32; 4] = [-1000, 8500, 1000, 5100];
    let mut i = 0;
    while i < points.len() {
        if i < flat.len() {
            r = put(r, 0x3DC + 2 * i, flat[i]);
        }
        if i < bands.len() {
            r = put(r, 0x65A + 2 * i, bands[i]);
        }
        if i < line.len() {
            r = put(r, 0x690 + 4 * i, line[i] as u32 as u16);
            r = put(r, 0x692 + 4 * i, (line[i] as u32 >> 16) as u16);
        }
        r = put(r, 0x666 + 2 * i, points[i]);
        i += 1;
    }
    r
}
