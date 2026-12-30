//! The board hds2202_ls: when the words of the clock chip go out, and that a bus that hangs ends as
//! a fault. A user would meet a fault here as a scope without a trace, or as one that hangs at
//! power-on.
use super::*;

type LvdsLink = super::super::LvdsLink<Hds2202>;

/// The ADC and the link off, then the words of a recorded start, twice in a row.
fn chip_log() -> Vec<(char, u32)> {
    let words = [
        0x02D0_F087,
        0x030C_0006,
        0x0040_0005,
        0x0020_31FC,
        0x0080_801B,
        0x0006_B342,
        0x0000_7FF9,
        0x01F4_0000,
    ];
    let mut log = std::vec![('c', 0xF)];
    log.extend([words, words].concat().into_iter().map(|word| ('k', word)));
    log
}

/// `log` with the words of the ADC that this board has.
fn of_this_board(log: Vec<(char, u32)>) -> Vec<(char, u32)> {
    let word = |(half, word): (char, u32)| match (half, word >> 16) {
        ('5' | '6', 0x2A) => (half, 0x2A_3C26),
        ('5', 0x29) => (half, word & !(1 << 13)),
        _ => (half, word),
    };
    log.into_iter().map(word).collect()
}

fn up_with_words(delay: u8) -> Vec<(char, u32)> {
    [chip_log(), of_this_board(good_start_log(delay))].concat()
}

/// A link that is up, its log empty.
fn up() -> (LvdsLink, LinkModel) {
    let (mut link, mut fpga) = (LvdsLink::NEW, LinkModel::with_clock_chip(Adc::Good));
    assert_eq!(run(&mut link, &mut fpga, 1, 1_000), [UP]);
    fpga.log.clear();
    (link, fpga)
}

#[test]
fn every_whole_start_sends_the_words_first() {
    for step_ms in [1, 40] {
        let (mut link, mut fpga) = (LvdsLink::NEW, LinkModel::with_clock_chip(Adc::Good));
        assert_eq!(run(&mut link, &mut fpga, step_ms, LONG_MS), [UP]);
        assert_eq!(fpga.log, up_with_words(0), "a poll every {step_ms} ms");
        // a new image, then the loss of a good link
        fpga.log.clear();
        fpga.load_image();
        link.restart();
        assert_eq!(run(&mut link, &mut fpga, step_ms, UP_GOOD_MS + LONG_MS), [UP]);
        assert_eq!(fpga.log, up_with_words(0));
        fpga.log.clear();
        fpga.lost = link_status::SLIP;
        assert_eq!(run(&mut link, &mut fpga, step_ms, LONG_MS), [STARTING, UP]);
        assert_eq!(fpga.log, up_with_words(4));
    }
}

/// The search for the delay takes up to nine starts: the clock chip runs on through it.
#[test]
fn a_start_after_lanes_out_of_step_sends_no_words() {
    let window = Adc::DelayWindow { good: 1 << 2 };
    let (mut link, mut fpga) = (LvdsLink::NEW, LinkModel::with_clock_chip(window));
    assert_eq!(run(&mut link, &mut fpga, 1, LONG_MS), [UP]);
    let starts = [checked_start_log(0), checked_start_log(4), good_start_log(2)].concat();
    assert_eq!(fpga.log, [chip_log(), of_this_board(starts)].concat());
}

/// No lock is what a clock chip without its set-up looks like. Without an end the user would never
/// get the message.
#[test]
fn without_a_lock_the_words_go_out_once_more_and_then_the_link_stays_off() {
    let (mut link, mut fpga) = up();
    fpga.lost = link_status::LOCK_LOST;
    fpga.clock_chip.as_mut().unwrap().written = 0;
    assert_eq!(run(&mut link, &mut fpga, 1, LONG_MS), [STARTING, UP]);
    assert_eq!(fpga.log, [of_this_board(start_log(4)), up_with_words(4)].concat());

    let (mut link, mut fpga) = up();
    (fpga.lost, fpga.adc) = (link_status::LOCK_LOST, Adc::NoClock);
    let ends = [STARTING, failed(LinkFault::NoLock)];
    assert_eq!(run(&mut link, &mut fpga, 1, LONG_MS), ends);
    let start = of_this_board(start_log(4));
    assert_eq!(fpga.log, [start.clone(), chip_log(), start.clone()].concat());
    stays_off_as_the_start_left_it(&mut link, &fpga);

    // the user presses RUN: a whole start, and no second one as the words went out in it
    fpga.log.clear();
    link.retry();
    assert_eq!(run(&mut link, &mut fpga, 1, LONG_MS), [failed(LinkFault::NoLock)]);
    assert_eq!(fpga.log, [chip_log(), start].concat());
}

#[test]
fn a_bus_of_the_clock_chip_that_never_gets_free_is_a_fault_until_the_next_run() {
    let (mut link, mut fpga) = (LvdsLink::NEW, LinkModel::with_clock_chip(Adc::Good));
    fpga.clock_chip.as_mut().unwrap().bus_stuck = true;
    let limit_ms = super::super::clock_chip::BUSY_LIMIT_MS;
    assert_eq!(run(&mut link, &mut fpga, 1, limit_ms + 1), []);
    assert_eq!(run(&mut link, &mut fpga, 1, 1), [failed(LinkFault::NoLock)]);
    assert_eq!(run(&mut link, &mut fpga, 1, LONG_MS), []);
    assert_eq!(fpga.log, [('c', 0xF)]);

    fpga.clock_chip.as_mut().unwrap().bus_stuck = false;
    link.retry();
    assert_eq!(run(&mut link, &mut fpga, 1, LONG_MS), [UP]);
}
