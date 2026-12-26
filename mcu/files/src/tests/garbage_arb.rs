//! Random-input test: the arb CSV parser (files::arb::Parser, samples_of) on random text; never a
//! panic, one value at most per line, `samples_of` ends (Ok or Bad file) and hands the sink only
//! table points (index < TABLE_LEN), at most TABLE_LEN of them on Ok.
use super::{Vec, garbage};
use crate::arb::samples_of;
use crate::arb_text::Parser;
use scope_core::gen::TABLE_LEN;

const FIELDS: &[&str] = &[
    "0",
    "1",
    "-1",
    "127",
    "-128",
    "32767",
    "-32768",
    "65535",
    "1e3",
    "1E-3",
    "-.5e+2",
    "+.",
    ".",
    "e",
    "E+",
    "1e999999",
    "-1e-999999",
    "123456789012345678901234567890",
    "0.000000000000000000000001",
    "1,5",
    "x",
    "NaN",
    "inf",
    "-",
    "+",
    "--1",
    "1..2",
    "1e",
    "0x10",
    "\"7\"",
    "# c",
    "Time",
    "CH1",
    "",
];
const SEPS: &[&str] = &[",", ",", ";", "\t", " ", ",,", "\r\n", "\n", "\n", "\r", "\"", "#"];

/// A CSV-like text: lines of fields (header lines, empty fields, huge / tiny / malformed numbers)
/// or raw bytes.
fn text(rng: &mut garbage::Lcg) -> Vec<u8> {
    let mut t = Vec::new();
    if rng.chance(5) {
        let len = rng.below(200);
        t.extend(rng.bytes(len as usize));
        return t;
    }
    for _ in 0..rng.below(300) {
        for _ in 0..1 + rng.below(3) {
            t.extend_from_slice(rng.pick(FIELDS).as_bytes());
            t.extend_from_slice(rng.pick(SEPS).as_bytes());
        }
        t.push(b'\n');
        if rng.chance(40) {
            let i = rng.below(t.len() as u32) as usize;
            t[i] = rng.byte();
        }
    }
    if rng.chance(3) {
        t.truncate(rng.below(t.len() as u32 + 1) as usize);
    }
    t
}

#[test]
fn garbage_arb_csv() {
    garbage::run("arb csv parser", 0xA2B0_0001, garbage::ROUNDS, |rng, _| {
        let t = text(rng);
        // the byte parser over random cluster cuts: one value per line at most
        let mut p = Parser::new();
        let (mut values, mut lines) = (0usize, 0usize);
        let mut rest = &t[..];
        while !rest.is_empty() {
            let n = (1 + rng.below(512) as usize).min(rest.len());
            lines += rest[..n].iter().filter(|&&b| b == b'\n').count();
            p.run(&rest[..n], n == rest.len() && rng.chance(2), |_| {
                values += 1;
                true
            });
            rest = &rest[n..];
        }
        assert!(values <= lines + 1, "{values} values from {lines} lines");
        // the whole text: Ok or Bad file; the sink gets at most one sample per table point
        let mut samples = 0usize;
        let mut steps = garbage::Budget::new(1 << 20);
        let r = samples_of(&t, |i, _| {
            steps.tick();
            assert!(i < TABLE_LEN, "sample index {i}");
            samples += 1;
        });
        if r.is_ok() {
            assert!(samples <= TABLE_LEN, "{samples} samples on Ok");
        }
    });
}
