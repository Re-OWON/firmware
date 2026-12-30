//! Host tests of fpgamap: capture phase record measurement (`phase::measure`).
use super::*;

#[test]
fn phase_measure_record() {
    let (win, rows) = scan_window();
    // The record contract: the FIFO word is {CH2, CH1}; one word per point
    let mut f = fifo(2, -120, 0);
    let mut waits = 0;
    // lane a all negative (-120: also a glitch), lane b zero: one glitch and one negative sample
    // per word and lane a
    assert_eq!(
        phase::measure(&mut f, &mut test_claim(Scan), &win, 10, &mut || waits += 1),
        Some(phase::Record {
            lane_glitches: [phase::WORDS as u32, 0],
            negative: [phase::WORDS as u16, 0]
        })
    );
    assert_eq!(waits, 2);
    // the take's own window rows first (the FPGA copies them at CMD_TAKE), then the take, the pops,
    // the release
    let ops = f.ops();
    assert_eq!(ops[..3], rows.map(|r| ('w', r.0)));
    assert_eq!(f.writes()[..3], rows);
    assert_eq!(ops[3], ('w', CMD_TAKE));
    assert_eq!(ops.last(), Some(&('w', CMD_RELEASE)));
    assert_eq!(pops(&f), phase::WORDS);
    // never ready: no pops, still released
    let mut f = fifo(99, 0, 0);
    assert_eq!(phase::measure(&mut f, &mut test_claim(Scan), &win, 5, &mut || {}), None);
    assert_eq!(pops(&f), 0);
    assert_eq!(f.ops().last(), Some(&('w', CMD_RELEASE)));
}

#[test]
fn phase_measure_mixed_needs_both_signs_on_both_lanes() {
    needs_phase_stepper!();
    // device samples at GND: 0 / -2 alternate = 256 negative, 256 other of the 512 per lane
    let win = scan_window().0;
    let mut f = eye(0, 0);
    phase::apply(&mut f, phase::FALLBACK);
    assert_eq!(
        phase::measure(&mut f, &mut test_claim(Scan), &win, 10, &mut || {}),
        Some(phase::Record { lane_glitches: [0; 2], negative: [256, 256] })
    );
    // lane b all 0000 (not flipping): not mixed, even without glitches
    let mut f = eye(0, u32::MAX);
    phase::apply(&mut f, phase::FALLBACK);
    assert_eq!(
        phase::measure(&mut f, &mut test_claim(Scan), &win, 10, &mut || {}),
        Some(phase::Record { lane_glitches: [0; 2], negative: [256, 0] })
    );
}
