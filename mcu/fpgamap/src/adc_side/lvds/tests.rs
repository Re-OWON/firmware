//! The start of the LVDS ADC against a model of the board's FPGA rows: the order of the writes, a
//! start that fails, a link that is lost later. A user would meet a fault here as a scope without a
//! trace, or as an instrument that hangs at power-on.
use super::words::Frame;
use super::*;
use fpga_model::adc_link::{Adc, LinkModel};
use regs::link_rows::{
    CMD_LANE_SNAP, LANE_PICK, LANE_SNAP, LINK_RATE, SETUP24_HI, SETUP24_LO, SETUP32_HI, SETUP32_LO,
};
use std::vec::Vec;

mod clock_chip;

type LvdsLink = super::LvdsLink<Hds2102>;

/// What `run` returns for a link that came up, is started again, or stays off.
const UP: Option<AdcDown> = None;
const STARTING: Option<AdcDown> = Some(AdcDown::Starting);
fn failed(fault: LinkFault) -> Option<AdcDown> {
    Some(AdcDown::Failed(fault))
}

/// Polls every `step_ms` until `for_ms` have passed; `down` after each change reported.
fn run<B: LinkBoard>(
    link: &mut super::LvdsLink<B>,
    fpga: &mut LinkModel,
    step_ms: u32,
    for_ms: u32,
) -> Vec<Option<AdcDown>> {
    let end = fpga.now_ms + for_ms;
    let mut changes = Vec::new();
    while fpga.now_ms < end {
        let now_ms = fpga.now_ms;
        if link.poll(fpga, now_ms) {
            changes.push(link.down());
        }
        fpga.now_ms += step_ms;
    }
    changes
}

/// A final failed start leaves the ADC and the link on, and the firmware touches no row any more: a
/// tester who reads the rows afterwards would else see those of an ADC that is off.
fn stays_off_as_the_start_left_it<B: LinkBoard>(link: &mut super::LvdsLink<B>, fpga: &LinkModel) {
    struct NoAccess;
    impl Bus for NoAccess {
        fn write_raw(&mut self, reg: u8, value: u16) {
            panic!("write {reg:#04x} = {value:#x} after the end");
        }
        fn read_raw(&mut self, reg: u8) -> u16 {
            panic!("read {reg:#04x} after the end");
        }
    }
    let levels = fpga.log.iter().rfind(|entry| entry.0 == 'c');
    assert_eq!(levels, Some(&('c', 0x2)));
    for poll in 0..100 {
        assert!(!link.poll(&mut NoAccess, fpga.now_ms + poll * 100));
    }
}

/// Longer than `STARTS_MAX` starts, or than one start and `UP_GOOD_MS`.
const LONG_MS: u32 = 12_000;

/// The words after 0x2E, the same for both halves; both delays 0, neutral trim.
const SETUP_WORDS: [u32; 15] = [
    0x12_4ADD, 0x29_F101, 0x2A_CC26, 0x30_0007, 0x13_8038, 0x08_E600, 0x24_0127, 0x2D_0044,
    0x15_0103, 0x02_0600, 0x05_0600, 0x08_E600, 0x0B_0600, 0x0E_0600, 0x0F_4008,
];
const NEUTRAL_GAIN: [u32; 6] = [0x02_0600, 0x05_0600, 0x08_0600, 0x0B_0600, 0x0E_0600, 0x11_200E];

/// The first delay of the starts after one whose lanes are out of step; the ninth has 0 again.
const DELAY_ORDER: [u8; 8] = [0, 4, 2, 6, 1, 5, 3, 7];

/// One start up to the wait for the lock: the levels, 6 pattern words, 32 set-up words.
fn start_log(delay: u8) -> Vec<(char, u32)> {
    let mut log = [0xE, 0xE, 0x1, 0x1, 0x2, 0x2].map(|levels| ('c', levels)).to_vec();
    for half in ['5', '6'] {
        log.extend([(half, 0x6C_0004), (half, 0x70_827D), (half, 0x1E_8127)]);
    }
    log.extend([('5', 0x2E_FFFF), ('6', 0x2E_FFFF)]);
    for half in ['5', '6'] {
        let with_delay =
            |word: u32| if word >> 16 == 0x29 { word | u32::from(delay) << 4 } else { word };
        log.extend(SETUP_WORDS.map(|word| (half, with_delay(word))));
    }
    log
}

/// After a good lane check: the pattern off, 12 gain words, the half of P6 first.
fn finish_log() -> Vec<(char, u32)> {
    let mut log = std::vec![('5', 0x6C_0000), ('6', 0x6C_0000), ('5', 0x1E_0127), ('6', 0x1E_0127)];
    for half in ['6', '5'] {
        log.extend(NEUTRAL_GAIN.map(|word| (half, word)));
    }
    log
}

/// A start up to the lane check.
fn checked_start_log(delay: u8) -> Vec<(char, u32)> {
    [start_log(delay), std::vec![('l', 0)]].concat()
}

fn good_start_log(delay: u8) -> Vec<(char, u32)> {
    [checked_start_log(delay), finish_log()].concat()
}

/// The first delays that went out, one per start.
fn delays(fpga: &LinkModel) -> Vec<u8> {
    let of_t5 = fpga.log.iter().filter(|w| w.0 == '5' && w.1 >> 16 == 0x29);
    of_t5.map(|w| (w.1 >> 4 & 7) as u8).collect()
}

#[test]
fn a_good_start_sends_every_word_once_in_order_and_ends_with_the_link_up() {
    for step_ms in [1, 40] {
        let (mut link, mut fpga) = (LvdsLink::NEW, LinkModel::new(Adc::Good));
        assert_eq!(run(&mut link, &mut fpga, step_ms, LONG_MS), [UP]);
        assert_eq!(fpga.log, good_start_log(0), "a poll every {step_ms} ms");
        assert_eq!(fpga.pattern, [false; 2]);
    }
}

#[test]
fn without_a_clock_from_the_adc_the_link_stays_off_with_one_report() {
    let (mut link, mut fpga) = (LvdsLink::NEW, LinkModel::new(Adc::NoClock));
    assert_eq!(run(&mut link, &mut fpga, 1, LONG_MS), [failed(LinkFault::NoLock)]);
    assert_eq!(fpga.log, start_log(0));
    stays_off_as_the_start_left_it(&mut link, &fpga);
}

/// Which delays are good belongs to the FPGA image. With one of them alone the scope would else
/// have no trace on an image whose window leaves out the first try.
#[test]
fn lanes_out_of_step_take_the_next_delay_until_one_is_good() {
    for (starts, good) in (1usize..).zip(DELAY_ORDER) {
        let window = Adc::DelayWindow { good: 1 << good };
        let (mut link, mut fpga) = (LvdsLink::NEW, LinkModel::new(window));
        assert_eq!(run(&mut link, &mut fpga, 1, LONG_MS), [UP]);
        let bad_starts = DELAY_ORDER[..starts - 1].iter().map(|&delay| checked_start_log(delay));
        let bad_starts: Vec<_> = bad_starts.flatten().collect();
        assert_eq!(fpga.log, [bad_starts, good_start_log(good)].concat(), "only {good} is good");
        assert_eq!(link.delay(), Some(good));

        fpga.log.clear();
        fpga.load_image();
        link.restart();
        assert_eq!(run(&mut link, &mut fpga, 1, LONG_MS), [UP]);
        assert_eq!(fpga.log, good_start_log(good), "the delay that worked stays");
    }
}

/// RUN after the end goes on with the values, and a report names the delay the ADC has.
#[test]
fn without_a_good_delay_the_link_stays_off_after_each_was_tried() {
    let (mut link, mut fpga) = (LvdsLink::NEW, LinkModel::new(Adc::DelayWindow { good: 0 }));
    assert_eq!(run(&mut link, &mut fpga, 1, LONG_MS), [failed(LinkFault::LanesOff)]);
    let last = checked_start_log(DELAY_ORDER[0]);
    assert_eq!(fpga.log, [DELAY_ORDER.map(checked_start_log).concat(), last].concat());
    assert_eq!(fpga.pattern, [true; 2], "the lanes can still be read");
    assert_eq!(link.delay(), Some(0));
    stays_off_as_the_start_left_it(&mut link, &fpga);

    fpga.log.clear();
    link.retry();
    run(&mut link, &mut fpga, 1, LONG_MS);
    assert_eq!(delays(&fpga), [4, 2, 6, 1, 5, 3, 7, 0, 4]);
}

/// A start without a clock says nothing about the delay: the one that worked must not be lost.
#[test]
fn without_a_clock_the_delay_stays() {
    let (mut link, mut fpga) = (LvdsLink::NEW, LinkModel::new(Adc::DelayWindow { good: 1 << 2 }));
    assert_eq!(run(&mut link, &mut fpga, 1, LONG_MS), [UP]);
    fpga.adc = Adc::NoClock;
    fpga.log.clear();
    link.restart();
    for _ in 0..3 {
        assert_eq!(run(&mut link, &mut fpga, 1, LONG_MS), [failed(LinkFault::NoLock)]);
        link.retry();
    }
    assert_eq!(delays(&fpga), [2; 3]);
}

/// Bad delays after the loss of a good link lead back to the one that worked.
#[test]
fn a_good_link_that_is_lost_comes_back_after_every_other_delay() {
    let (mut link, mut fpga) = (LvdsLink::NEW, LinkModel::new(Adc::DelayWindow { good: 1 << 6 }));
    assert_eq!(run(&mut link, &mut fpga, 1, UP_GOOD_MS + LONG_MS), [UP]);
    fpga.log.clear();
    fpga.lost = link_status::SLIP;
    assert_eq!(run(&mut link, &mut fpga, 1, LONG_MS), [STARTING, UP]);
    assert_eq!(delays(&fpga), [1, 5, 3, 7, 0, 4, 2, 6]);
}

/// Lanes that never turn are in step with each other. Taken for good, they would give the user a
/// flat trace of a dead channel without a word about it.
#[test]
fn a_group_of_lanes_that_never_turns_is_a_failed_start() {
    for group_b in [false, true] {
        let (mut link, mut fpga) = (LvdsLink::NEW, LinkModel::new(Adc::GroupStill { group_b }));
        assert_eq!(run(&mut link, &mut fpga, 1, LONG_MS), [failed(LinkFault::LanesOff)]);
    }
}

#[test]
fn a_link_lost_later_is_started_again_from_the_levels_on() {
    for lost in [link_status::LOCK_LOST, link_status::SLIP] {
        let (mut link, mut fpga) = (LvdsLink::NEW, LinkModel::new(Adc::Good));
        run(&mut link, &mut fpga, 1, LONG_MS);
        fpga.log.clear();
        fpga.lost = lost;
        assert_eq!(run(&mut link, &mut fpga, 1, LONG_MS), [STARTING, UP]);
        assert_eq!(fpga.log, good_start_log(4), "status bit {lost:#b}");
    }
}

/// A link that comes up and drops out at once must not restart for ever: the trace would come and
/// go with no word about it.
#[test]
fn a_link_lost_within_ten_seconds_counts_as_a_failed_start() {
    let (mut link, mut fpga) = (LvdsLink::NEW, LinkModel::new(Adc::Good));
    let mut come_up_and_lose = |after_ms: u32| {
        let end = fpga.now_ms + LONG_MS;
        while link.down().is_some() && fpga.now_ms < end {
            run(&mut link, &mut fpga, 1, 1);
        }
        assert_eq!(run(&mut link, &mut fpga, 1, after_ms), []);
        fpga.lost = link_status::SLIP;
        run(&mut link, &mut fpga, 1, 1)
    };
    for _ in 1..STARTS_MAX {
        assert_eq!(come_up_and_lose(UP_GOOD_MS - 100), [STARTING]);
    }
    assert_eq!(come_up_and_lose(UP_GOOD_MS + 100), [STARTING], "a good link: a new count");
    for _ in 1..STARTS_MAX {
        assert_eq!(come_up_and_lose(0), [STARTING]);
    }
    assert_eq!(come_up_and_lose(0), [failed(LinkFault::Lost)]);
    stays_off_as_the_start_left_it(&mut link, &fpga);
}

/// The delays go into the word of both halves, the trims into the six gain words of their half.
#[test]
fn delays_and_trims_reach_their_words() {
    let mut link = LvdsLink::NEW;
    link.delays = Delays::new(5, 3).unwrap();
    link.set_gain_cells(|| [0x47, 0x10]);
    let mut fpga = LinkModel::new(Adc::Good);
    run(&mut link, &mut fpga, 1, LONG_MS);
    let delay_words: Vec<_> = fpga.log.iter().filter(|w| w.1 >> 16 == 0x29).copied().collect();
    assert_eq!(delay_words, [('5', 0x29_F157), ('6', 0x29_F157)]);
    assert_eq!(fpga.log[fpga.log.len() - 12..], [gain('6', 0x47), gain('5', 0x10)].concat());
    assert_eq!(Delays::new(8, 0), None);
}

/// The six gain words of one half for a trim.
fn gain(half: char, trim: u32) -> Vec<(char, u32)> {
    let mut words =
        [0x02, 0x05, 0x08, 0x0B, 0x0E].map(|a| (half, a << 16 | 0x0600 | trim)).to_vec();
    words.push((half, 0x11_200E | (trim & 0xF) << 5 | (trim >> 4) << 9));
    words
}

/// A link that is up with the gain cells `cells` of CH1 and CH2, its log empty.
fn up_with(cells: [u16; 2]) -> (LvdsLink, LinkModel) {
    let (mut link, mut fpga) = (LvdsLink::NEW, LinkModel::new(Adc::Good));
    link.set_gain_cells(|| cells);
    assert_eq!(run(&mut link, &mut fpga, 1, 1_000), [UP]);
    fpga.log.clear();
    (link, fpga)
}

/// A user would read a wrong voltage after a range change: the ADC keeps the trim of the old range.
#[test]
fn a_range_change_sends_the_gain_of_that_channel_alone() {
    for (cells, words) in [
        ([5, 9], std::vec![]),
        ([6, 9], gain('6', 6)),
        ([5, 0x7F], gain('5', 0x7F)),
        ([0x33, 0], [gain('6', 0x33), gain('5', 0)].concat()),
        ([128, 0xFFFF], [gain('6', 0x7F), gain('5', 0x7F)].concat()),
    ] {
        for step_ms in [1, 40] {
            let (mut link, mut fpga) = up_with([5, 9]);
            link.set_gain_cells(|| cells);
            assert_eq!(run(&mut link, &mut fpga, step_ms, 1_000), [], "the trace stays");
            assert_eq!(fpga.log, words, "{cells:?}");
        }
    }
}

/// The user turns through the ranges faster than the words go out: the last range counts.
#[test]
fn a_range_change_while_the_words_go_out_ends_with_the_last_range() {
    let (mut link, mut fpga) = up_with([5, 9]);
    link.set_gain_cells(|| [6, 9]);
    run(&mut link, &mut fpga, 1, 25);
    link.set_gain_cells(|| [7, 9]);
    run(&mut link, &mut fpga, 1, 1_000);
    assert_eq!(fpga.log, [gain('6', 6), gain('6', 7)].concat());
}

/// While the link is down no gain word goes out; the start that follows ends with the new one,
/// also when the loss cut the words of a range change.
#[test]
fn a_range_change_while_the_link_is_down_goes_out_with_the_start() {
    let (mut link, mut fpga) = up_with([5, 9]);
    link.set_gain_cells(|| [6, 9]);
    run(&mut link, &mut fpga, 1, 25);
    fpga.lost = link_status::SLIP;
    assert_eq!(run(&mut link, &mut fpga, 1, 100), [STARTING]);
    link.set_gain_cells(|| [6, 0x11]);
    assert_eq!(run(&mut link, &mut fpga, 1, 1_500), [UP]);
    let start = fpga.log.iter().position(|&w| w == ('c', 0xE)).unwrap();
    let pattern_off = finish_log()[..4].to_vec();
    let expected = [checked_start_log(4), pattern_off, gain('6', 6), gain('5', 0x11)].concat();
    assert_eq!(fpga.log[start..], expected);
}

/// The rows of the link lie outside the map every image has: at their addresses the table of the
/// build has no row, or, on the board with the link, the row of the link itself.
#[test]
fn no_link_row_is_a_row_of_the_common_map() {
    let of_link = |name: &str| {
        ["link_", "lane_", "cmd_lane_", "setup24_", "setup32_"]
            .iter()
            .any(|it| name.starts_with(it))
    };
    let mut rows: Vec<u8> = [LINK_CTL, LANE_PICK, SETUP24_LO, SETUP24_HI, SETUP32_LO, SETUP32_HI]
        .into_iter()
        .chain([CMD_LANE_CLEAR, CMD_LANE_SNAP])
        .map(|row| row.addr())
        .chain([LINK_STATUS, LANE_ALIGN_A, LANE_ALIGN_B, LINK_RATE].map(|row| row.addr()))
        .chain(LANE_SNAP.rows())
        .collect();
    rows.sort();
    assert_eq!(rows, (0xE0..=0xEF).collect::<Vec<u8>>());
    let row_kind = |row: &u8| regs::ROW_KIND[usize::from(*row)];
    assert!(rows.iter().filter_map(row_kind).all(|(name, _)| of_link(name)));
}

/// The words of the board hds2202_ls against a recorded start, first delay 2: a wrong one is an ADC
/// without a good lane check on that board alone.
#[test]
fn the_board_with_the_clock_chip_has_other_words_for_two_registers_of_the_adc() {
    let delays = Delays::new(2, 0).unwrap();
    let words = |frame: fn(u8, Delays) -> Option<Frame>| -> Vec<(Half, u32)> {
        let frames = (0..).map_while(|n| frame(n, delays));
        frames
            .map(|f| (f.half, u32::from(f.word.address) << 16 | u32::from(f.word.value)))
            .collect()
    };
    let (first, second) = (words(start_frame::<Hds2102>), words(start_frame::<Hds2202>));
    assert_eq!((first.len(), second.len()), (38, 38));
    let other: Vec<_> =
        second.iter().zip(&first).filter(|(b, a)| a != b).map(|(b, _)| *b).collect();
    let on_both = |half| second.contains(&(half, 0x29_F121));
    assert_eq!(other, [(Half::T5, 0x29_D121), (Half::T5, 0x2A_3C26), (Half::P6, 0x2A_3C26)]);
    assert_eq!([Half::T5, Half::P6].map(on_both), [false, true]);
}
