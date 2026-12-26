//! Random-input test: the engine on random program messages (test tree of tests.rs); never a panic,
//! a message ends (Complete, or Suspended with a bounded number of resumes), the error queue
//! drains.
use super::*;

#[path = "../../../testdata/garbage.rs"]
mod garbage;

/// Pieces a message is built from: the tree's own keywords and the syntax characters around them.
const WORDS: &[&str] = &[
    "CH1",
    "SCALe",
    "DISPlay",
    "SYSTem",
    "ERRor",
    "NEXT",
    "DATA",
    "SLOW",
    "UPLoad",
    "COUNt",
    "DEPMem",
    "WAVE",
    "MEASurement",
    "FREQuency",
    "TEXT",
    "ROOTonly",
    "*IDN",
    "*RST",
    "*CLS",
    "*ESR",
    "*STB",
    "*ESE",
    "*SRE",
    "*OPC",
    "*WAI",
    "1e3",
    "-0.5",
    "1.5E-3",
    "+.",
    "e",
    "ON",
    "OFF",
    "10X",
    "40K",
    "CH2",
    "mV",
    "'a b'",
    "\"x\"",
    "#3003abc",
    "#0",
    "#9",
    "#",
    "(",
    ")",
];
const SYNTAX: &[u8] = b":;,?* \t\r\n'\"#()0123456789.-+eE@";

fn message(rng: &mut garbage::Lcg) -> Vec<u8> {
    let mut m = Vec::new();
    match rng.below(3) {
        // pure bytes
        0 => {
            let len = rng.below(97);
            for _ in 0..len {
                m.push(rng.byte());
            }
        }
        // syntax characters
        1 => {
            let len = rng.below(65);
            for _ in 0..len {
                m.push(*rng.pick(SYNTAX));
            }
        }
        // keywords joined by syntax characters, with random cuts and flips
        _ => {
            for _ in 0..1 + rng.below(8) {
                m.extend_from_slice(rng.pick(WORDS).as_bytes());
                m.push(*rng.pick(SYNTAX));
            }
            if !m.is_empty() && rng.chance(3) {
                let i = rng.below(m.len() as u32) as usize;
                m[i] = rng.byte();
            }
            if rng.chance(4) {
                m.truncate(rng.below(m.len() as u32 + 1) as usize);
            }
        }
    }
    m
}

#[test]
fn garbage_messages() {
    let mut t = T::new();
    garbage::run("scpi messages", 0x5C91_0001, garbage::ROUNDS, |rng, _| {
        let msg = message(rng);
        let mut out =
            if rng.chance(4) { Sink::with_cap(rng.below(64) as usize) } else { Sink::new() };
        t.d.ready = rng.chance(2);
        let mut steps = garbage::Budget::new(32);
        let mut run = t.s.execute(Transport::Usbtmc, &mut t.d, &msg, &mut out);
        while run == Ok(Run::Suspended) {
            steps.tick();
            t.d.ready = rng.chance(2);
            run = t.s.resume(&mut t.d, &msg, &mut out);
        }
        if run == Ok(Run::Complete) {
            assert!(t.s.owner().is_none(), "a complete message leaves no owner");
        }
        if rng.chance(8) {
            t.s.device_clear();
        }
        let mut steps = garbage::Budget::new(1000);
        while !t.s.errors.is_empty() {
            steps.tick();
            t.s.errors.pop();
        }
        let _ = (t.s.esr(), t.s.status_byte(rng.chance(2)));
    });
    // still serving a good message afterwards
    t.s.device_clear();
    assert_eq!(t.run("*IDN?"), "OWON,HDS307S,0,1.0\n");
}
