//! Random-input test: the console grammar on random lines (every feature set); never a panic, every byte answers
//! at once (feed has no loop), the payload / SCPI accessors of whatever line came last stay inside their buffers.
extern crate std;
use super::*;
use std::vec::Vec;

#[path = "../../testdata/garbage.rs"]
mod garbage;

/// Command heads and forms of the grammar (the lines tests.rs sends, valid and refused).
const HEADS: &[&str] = &[
    "ACQ",
    "ARM",
    "BAT?",
    "BAT FORCE",
    "BL",
    "CRASH?",
    "DECODE?",
    "DISARM",
    "DMA?",
    "DMM?",
    "DMMPWR",
    "DMMUI",
    "ETS?",
    "FE?",
    "FFT?",
    "FFT",
    "FLAG?",
    "FOCUS",
    "FPGA?",
    "FRAME?",
    "GEN?",
    "GEN",
    "GENUI",
    "GENZ",
    "HANG",
    "ID?",
    "KEY?",
    "KEY",
    "KEY RIGHT HOLD",
    "LOOP?",
    "LOOP BANDS?",
    "LOOP BINS?",
    "LOOP CLEAR",
    "LOOP EV?",
    "LOOP NS?",
    "LOOP READY?",
    "LOOP STAGES?",
    "LOOP STEPS?",
    "LOOP SUMS?",
    "LOOP SWEEP?",
    "MASK?",
    "CALIB?",
    "MEAS?",
    "NOTE",
    "NOTE?",
    "PHASE",
    "PHASE DEFER",
    "PHASE LOG?",
    "PHASE SCAN",
    "PIX?",
    "RDUMP?",
    "REBOOT",
    "REF",
    "REF?",
    "REG?",
    "REG",
    "RELOAD",
    "RTAKE?",
    "S1CRC?",
    "S1E",
    "S1ID?",
    "S1W",
    "SCAL?",
    "SCAL SET",
    "SCAL CLEAR",
    "SCPI",
    "SCREEN",
    "SCREENSHOT",
    "SCREENSHOT FLASH",
    "SETUP?",
    "SETUP2?",
    "SETUP3?",
    "SHADOW",
    "SHADOWC?",
    "SHADOW DEFER",
    "SHADOW DEPTH",
    "SHADOWF?",
    "SHADOW FFT",
    "SHADOW LOOP",
    "SHADOW LOOP?",
    "SHADOWM?",
    "SHADOWR?",
    "SHADOW SPREAD",
    "SHADOW CHAIN",
    "SHOT?",
    "SLEEPTEST",
    "SLOT",
    "SLOT?",
    "SLOT CLR",
    "SREAD?",
    "STAT?",
    "UP?",
    "XE",
    "XR",
    "XW",
];
/// Argument tokens.
const TOKENS: &[&str] = &[
    "0",
    "1",
    "2",
    "7",
    "8",
    "63",
    "64",
    "255",
    "256",
    "4095",
    "4096",
    "65535",
    "65536",
    "100000",
    "4294967295",
    "4294967296",
    "99999999999999999999",
    "-1",
    "-0",
    "+4",
    "-4096",
    "x",
    "OFF",
    "ON",
    "A",
    "B",
    "C",
    "H",
    "W",
    "R",
    "D",
    "HI",
    "LO",
    "MID",
    "BW",
    "HANN",
    "FLAT",
    "RECT",
    "RAW",
    "HOLD",
    "FORCE",
    "DEFER",
    "END",
    "00ff",
    "zz",
    "a5",
    "1f0000",
    "B5425",
    "*IDN?",
    ":SYST:ERR?",
    "#",
    "?",
    "1.5",
    "1e9",
    "-",
];

fn line_bytes(rng: &mut garbage::Lcg) -> Vec<u8> {
    let mut l = Vec::new();
    match rng.below(4) {
        0 => {
            let len = rng.below(40);
            l.extend(rng.bytes(len as usize));
        }
        // longer than the line buffer (LINE_MAX)
        1 => {
            l.extend_from_slice(rng.pick(HEADS).as_bytes());
            while l.len() < LINE_MAX + rng.below(40) as usize {
                l.push(b' ');
                l.extend_from_slice(rng.pick(TOKENS).as_bytes());
            }
        }
        _ => {
            l.extend_from_slice(rng.pick(HEADS).as_bytes());
            for _ in 0..rng.below(9) {
                l.extend(core::iter::repeat_n(b' ', 1 + rng.below(2) as usize));
                l.extend_from_slice(rng.pick(TOKENS).as_bytes());
            }
            if rng.chance(3) && !l.is_empty() {
                let i = rng.below(l.len() as u32) as usize;
                l[i] = rng.byte();
            }
            if rng.chance(5) {
                l.truncate(rng.below(l.len() as u32 + 1) as usize);
            }
            if rng.chance(6) {
                l.make_ascii_lowercase();
            }
        }
    }
    l
}

#[test]
fn garbage_lines() {
    let mut c = Console::new();
    garbage::run("console lines", 0xC0A5_0001, garbage::ROUNDS, |rng, _| {
        let l = line_bytes(rng);
        let end = *rng.pick(b"\r\n");
        for &b in l.iter().filter(|&&b| b != b'\r' && b != b'\n') {
            assert!(
                matches!(c.feed(b), Action::None),
                "byte before the line end returned an action"
            );
        }
        let a = c.feed(end);
        if let Action::Reply(r) = &a {
            assert!(r.as_bytes().len() <= LINE_CAP, "reply line {} bytes", r.as_bytes().len());
        }
        if let Action::Flash(FlashCmd::Spi1Write { data, .. }) = &a {
            assert!((1..=S1W_MAX).contains(&data.decode(&mut [0; S1W_MAX]).len()));
        }
        let message = if let Action::Scpi(m) = a { Some(m.to_vec()) } else { None };
        assert_eq!(c.waiting_message(), message.as_deref());
    });
    // still parsing a good line afterwards
    for b in *b"ID?" {
        c.feed(b);
    }
    let Action::Reply(l) = c.feed(b'\n') else { panic!("ID? is answered") };
    assert!(l.as_bytes().starts_with(b"ID Re:OWON HDS307S "), "a clean line after the random run");
}

/// CMD-34: a terminal closed in mid-line leaves half a line; the next terminal that opens (DTR
/// rises) must not continue it. Without `link` the new line `ID?` read as `ID?ID?` (an unknown
/// word).
#[test]
fn a_terminal_that_opens_drops_the_half_line_of_the_one_before() {
    let mut c = Console::new();
    assert!(c.link(true), "the first open is an edge");
    for b in *b"ID?" {
        c.feed(b);
    }
    assert!(!c.link(true), "an open terminal is no edge");
    assert!(!c.link(false));
    assert!(c.link(true), "closed, then open again");
    for b in *b"ID?" {
        c.feed(b);
    }
    let Action::Reply(r) = c.feed(b'\n') else { panic!("a reply") };
    assert!(r.as_bytes().starts_with(b"ID Re:OWON HDS307S "));
    let mut whole = Console::new();
    for b in *b"ID?ID?" {
        whole.feed(b);
    }
    let Action::Reply(r) = whole.feed(b'\n') else { panic!("a reply") };
    assert!(!r.as_bytes().starts_with(b"ID Re:OWON"), "the joined line is refused");
}
