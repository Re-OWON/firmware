//! The set-up port against the edges of bus S24 that the FPGA block of the set-up buses makes. The
//! bench of that block compares its edges with the same file.
use lvds_adc::*;

/// A line per change: time in ps, the levels of T4 P5 T5 P6 R7 P7.
const EDGES: &str = include_str!("../../../fpga/scope/verify/setup_bus/s24_edges.txt");

#[test]
fn the_words_of_the_fpga_block_arrive_at_the_half_they_were_sent_to() {
    let mut port = SetupPort::default();
    for line in EDGES.lines() {
        let (at_ps, levels) = line.split_once(' ').unwrap();
        let bit = |n: usize| levels.as_bytes()[n] == b'1';
        // in the order of `SetupBall`; R5 is no line of the block: the chip is out of reset
        port.pins(at_ps.parse().unwrap(), [bit(0), bit(1), bit(2), bit(3), true, bit(4), bit(5)]);
    }
    let words: Vec<What> = port
        .record()
        .steps()
        .map(|event| event.what)
        .filter(|what| !matches!(what, What::Pin(..)))
        .collect();
    assert_eq!(
        words,
        [
            What::Word(Half::T5, SetupWord { address: 0xB7, value: 0x8421 }),
            What::Word(Half::P6, SetupWord { address: 0x48, value: 0x7BDE }),
            What::Word(Half::T5, SetupWord { address: 0x29, value: 0xF121 }),
            What::Word(Half::P6, SetupWord { address: 0x29, value: 0xF121 }),
        ]
    );
}
