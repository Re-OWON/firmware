//! The start of the LVDS ADC of a link board and of the link to it, one step per poll, so the rest
//! of the instrument works meanwhile and also when the start fails
//! (`docs/developer/50-lvds-board.md`, "Order at start"). Writes only rows of `regs::link_rows`.
use super::{AdcDown, AdcSide};
use core::fmt::Debug;
use regs::Bus;
use regs::link_rows::{
    CMD_LANE_CLEAR, LANE_ALIGN_A, LANE_ALIGN_B, LINK_CTL, LINK_STATUS, lane_align, link_ctl,
    link_status,
};

pub mod clock_chip;
pub mod words;
use clock_chip::{ClockChip, ClockSetup, FromFpga, SampleClock};
use words::{Delays, GainTrim, Half, finish_frame, gain_frame, start_frame};

/// What differs between the boards with this link.
pub trait LinkBoard: Copy + Debug + Eq {
    type Clock: SampleClock;
    /// The value of ADC register 0x2A, on both halves.
    const CLOCK_RANGE_2A: u16;
    /// The bits of ADC register 0x29 that are 0 on `Half::T5` alone.
    const CLEAR_29_ON_T5: u16;
}

/// The board hds2102_ls: the FPGA makes the sample clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hds2102;
impl LinkBoard for Hds2102 {
    type Clock = FromFpga;
    const CLOCK_RANGE_2A: u16 = 0xCC26;
    const CLEAR_29_ON_T5: u16 = 0;
}

/// The board hds2202_ls: a clock chip makes the sample clock
/// (`docs/developer/51-lvds-board-2202.md`, "Clock chip").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hds2202;
impl LinkBoard for Hds2202 {
    type Clock = ClockChip;
    const CLOCK_RANGE_2A: u16 = 0x3C26;
    const CLEAR_29_ON_T5: u16 = 1 << 13;
}

/// Failed starts in a row before the link stays off: a bad lane check, or a link lost before it was
/// up for `UP_GOOD_MS`. One more than `Delays::next` has values: the delay of a first start that
/// was lost early is tried once more after all the others.
pub const STARTS_MAX: u8 = 9;
/// A link lost after this time was a good one: its loss starts a new count.
pub const UP_GOOD_MS: u32 = 10_000;
/// HYPOTHESIS: the capture PLL is locked within this time after `SETTLE_MS`; the time from the last
/// word to `link_status::PLL0_LOCKED` on a unit would prove it.
pub const LOCK_LIMIT_MS: u32 = 500;
/// The time the lane check watches the lanes.
const LANE_CHECK_MS: u32 = 1;
/// HYPOTHESIS: the four pauses below are enough for the ADC; a good lane check on a unit at every
/// start would prove it.
/// After `LEVELS_OFF` and after `LEVELS_RESET`.
const LEVELS_MS: u32 = 1;
/// After `LEVELS_RUN`, before the first word.
const POWER_UP_MS: u32 = 20;
const WORD_MS: u32 = 9;
/// After the last word of a start, before the lock is asked for.
const SETTLE_MS: u32 = 152;

/// `LINK_CTL` with the ADC off.
/// HYPOTHESIS: the ADC needs off, reset, run before its words; a good lane check would prove it.
/// HYPOTHESIS: level 1 of balls R7 and P7 powers down one half of the ADC each; a look at the lanes
/// of a unit with one level changed would prove it.
const LEVELS_OFF: u16 =
    link_ctl::LEVEL_R5.mask() | link_ctl::LEVEL_R7.mask() | link_ctl::LEVEL_P7.mask();
/// Both halves of the ADC on, the ADC (ball R5 at 0) and the link in reset.
/// HYPOTHESIS: ball R5 is the reset of the ADC, 0 = in reset; a unit whose ADC stops its clock at 0
/// would prove it.
const LEVELS_RESET: u16 = link_ctl::LINK_RESET.mask();
/// The ADC on, the link released: it stays down until the lock of its PLL stands, so a release
/// before the words does no harm.
const LEVELS_RUN: u16 = link_ctl::LEVEL_R5.mask();

/// Why the link stays off until the next `restart` or `retry`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkFault {
    /// No clock from the ADC: the capture PLL did not lock, or the bus of the clock chip that
    /// makes the sample clock never got free.
    NoLock,
    /// The lanes were not in step in the last of `STARTS_MAX` failed starts.
    LanesOff,
    /// The link came up in the last of `STARTS_MAX` failed starts and was lost again.
    Lost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// The set-up of the sample clock, then the ADC off.
    PowerDown,
    ResetLink,
    ReleaseLink,
    /// The next word of `start_frame`.
    Start(u8),
    AwaitLock,
    CheckLanes,
    /// The next word of `finish_frame`.
    Finish(u8),
    Up,
    Off(LinkFault),
}

/// The link and its start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LvdsLink<B: LinkBoard> {
    step: Step,
    /// Failed starts in a row (`STARTS_MAX`).
    failed_starts: u8,
    /// Time of the last step and the pause it asks for.
    stepped_ms: u32,
    pause_ms: u32,
    /// The delays of this start. Which are good belongs to the FPGA image: a start whose lanes are
    /// not in step and a link that is lost move them on, a start without a clock does not.
    delays: Delays,
    /// The gain the ranges ask for, of `Half::T5` (CH2) and `Half::P6` (CH1).
    trims: [GainTrim; 2],
    /// The gain the ADC has, or gets by the words that go out now.
    sent_trims: [GainTrim; 2],
    /// While `Step::Up`: the half whose gain words go out.
    retrim: Option<Retrim>,
    clock: B::Clock,
}

/// The gain words of one half after a range change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Retrim {
    half: Half,
    next_word: u8,
    /// Time of the last word.
    sent_ms: u32,
}

impl<B: LinkBoard> AdcSide for LvdsLink<B> {
    type Down = AdcDown;

    const NEW: LvdsLink<B> = LvdsLink {
        step: Step::PowerDown,
        failed_starts: 0,
        stepped_ms: 0,
        pause_ms: 0,
        delays: Delays::ZERO,
        trims: [GainTrim::NEUTRAL; 2],
        sent_trims: [GainTrim::NEUTRAL; 2],
        retrim: None,
        clock: B::Clock::NEW,
    };

    fn restart(&mut self) {
        (self.step, self.failed_starts, self.pause_ms) = (Step::PowerDown, 0, 0);
        self.clock.restart();
    }

    fn retry(&mut self) {
        if let Step::Off(fault) = self.step {
            if fault != LinkFault::NoLock {
                self.delays = self.delays.next();
            }
            self.restart();
        }
    }

    fn set_gain_cells(&mut self, read: impl FnOnce() -> [u16; 2]) {
        let [ch1, ch2] = read().map(GainTrim::of_cell);
        self.trims[Half::P6.index()] = ch1;
        self.trims[Half::T5.index()] = ch2;
    }

    fn poll(&mut self, bus: &mut impl Bus, now_ms: u32) -> bool {
        let before = self.down();
        self.advance(bus, now_ms);
        self.down() != before
    }

    fn down(&self) -> Option<AdcDown> {
        match self.step {
            Step::Up => None,
            Step::Off(fault) => Some(AdcDown::Failed(fault)),
            _ => Some(AdcDown::Starting),
        }
    }

    fn delay(&self) -> Option<u8> {
        Some(self.delays.first())
    }
}

impl<B: LinkBoard> LvdsLink<B> {
    fn advance(&mut self, bus: &mut impl Bus, now_ms: u32) {
        let waited_ms = now_ms.wrapping_sub(self.stepped_ms);
        if waited_ms < self.pause_ms {
            return;
        }
        match self.step {
            Step::PowerDown => match self.clock.poll(bus, now_ms) {
                ClockSetup::Running => {}
                ClockSetup::Stuck => self.step = Step::Off(LinkFault::NoLock),
                ClockSetup::Done => {
                    start_levels(bus, LEVELS_OFF);
                    self.next(Step::ResetLink, now_ms, LEVELS_MS);
                }
            },
            Step::ResetLink => {
                start_levels(bus, LEVELS_RESET);
                self.next(Step::ReleaseLink, now_ms, LEVELS_MS);
            }
            Step::ReleaseLink => {
                start_levels(bus, LEVELS_RUN);
                self.next(Step::Start(0), now_ms, POWER_UP_MS);
            }
            Step::Start(n) => self.start_word(bus, n, now_ms),
            Step::AwaitLock => {
                if bus.read_row(LINK_STATUS) & link_status::PLL0_LOCKED != 0 {
                    bus.set(CMD_LANE_CLEAR, 0);
                    self.next(Step::CheckLanes, now_ms, LANE_CHECK_MS);
                } else if waited_ms >= LOCK_LIMIT_MS {
                    if self.clock.set_up_again() {
                        self.next(Step::PowerDown, now_ms, 0);
                    } else {
                        self.step = Step::Off(LinkFault::NoLock);
                    }
                }
            }
            Step::CheckLanes => {
                if lanes_good(bus) {
                    (self.sent_trims, self.retrim) = (self.trims, None);
                    self.next(Step::Finish(0), now_ms, 0);
                } else {
                    self.start_failed(LinkFault::LanesOff);
                }
            }
            Step::Finish(n) => self.finish_word(bus, n, now_ms),
            Step::Up => {
                if !in_step(bus.read_row(LINK_STATUS)) {
                    if waited_ms < UP_GOOD_MS {
                        self.start_failed(LinkFault::Lost);
                    } else {
                        self.delays = self.delays.next();
                        self.restart();
                    }
                } else {
                    self.gain_word(bus, now_ms);
                }
            }
            Step::Off(_) => {}
        }
    }

    /// The pause is counted from the coming tick, as the step may be late in the current one.
    fn next(&mut self, step: Step, now_ms: u32, pause_ms: u32) {
        (self.step, self.stepped_ms) = (step, now_ms);
        self.pause_ms = if pause_ms == 0 { 0 } else { pause_ms + 1 };
    }

    fn start_word(&mut self, bus: &mut impl Bus, n: u8, now_ms: u32) {
        if setup_busy(bus) {
            return;
        }
        let Some(frame) = start_frame::<B>(n, self.delays) else {
            return self.next(Step::AwaitLock, now_ms, 0);
        };
        frame.send(bus);
        let last = start_frame::<B>(n + 1, self.delays).is_none();
        self.next(Step::Start(n + 1), now_ms, if last { SETTLE_MS } else { WORD_MS });
    }

    fn finish_word(&mut self, bus: &mut impl Bus, n: u8, now_ms: u32) {
        if setup_busy(bus) {
            return;
        }
        let Some(frame) = finish_frame(n, self.sent_trims) else {
            return self.next(Step::Up, now_ms, 0);
        };
        frame.send(bus);
        self.next(Step::Finish(n + 1), now_ms, WORD_MS);
    }

    /// The next gain word of a half whose range has another trim than the ADC has. A trim that
    /// changes meanwhile goes out after the words of that half.
    fn gain_word(&mut self, bus: &mut impl Bus, now_ms: u32) {
        let Some(run) = self.retrim else {
            let differs = |half: &Half| self.trims[half.index()] != self.sent_trims[half.index()];
            if let Some(half) = Half::GAIN_ORDER.into_iter().find(differs) {
                self.sent_trims[half.index()] = self.trims[half.index()];
                let sent_ms = now_ms.wrapping_sub(WORD_MS + 1); // the first word waits for none
                self.retrim = Some(Retrim { half, next_word: 0, sent_ms });
            }
            return;
        };
        if now_ms.wrapping_sub(run.sent_ms) <= WORD_MS || setup_busy(bus) {
            return;
        }
        self.retrim =
            gain_frame(run.half, usize::from(run.next_word), self.sent_trims).map(|frame| {
                frame.send(bus);
                Retrim { next_word: run.next_word + 1, sent_ms: now_ms, ..run }
            });
    }

    /// The next start, with the next delays, or the end after `STARTS_MAX` of them. The end writes
    /// nothing: the ADC and the link stay on, so that a host can read the rows of the failed start
    /// and its delay.
    #[inline(never)] // two callers: one copy
    fn start_failed(&mut self, fault: LinkFault) {
        self.failed_starts += 1;
        if self.failed_starts == STARTS_MAX {
            self.step = Step::Off(fault);
        } else {
            self.delays = self.delays.next();
            self.clock.start_failed();
            self.next(Step::PowerDown, self.stepped_ms, 0);
        }
    }
}

/// One level of the start.
/// HYPOTHESIS: the ADC needs each value twice; a unit that fails with single writes would prove it.
fn start_levels(bus: &mut impl Bus, levels: u16) {
    bus.set(LINK_CTL, levels);
    bus.set(LINK_CTL, levels);
}

/// The FPGA ignores a word written while a frame runs.
fn setup_busy(bus: &mut impl Bus) -> bool {
    bus.read_row(LINK_STATUS) & link_status::S24_BUSY != 0
}

/// Locked, and neither the lock nor the crossing was lost since `CMD_LANE_CLEAR`.
fn in_step(status: u16) -> bool {
    use link_status::{LOCK_LOST, PLL0_LOCKED, SLIP};
    status & (PLL0_LOCKED | LOCK_LOST | SLIP) == PLL0_LOCKED
}

/// With the test pattern on, all lanes of a group turn over together.
fn lanes_good(bus: &mut impl Bus) -> bool {
    use lane_align::{LANE_0_TOGGLED, LANES_OFF};
    let good = |word: u16| word & (LANES_OFF | LANE_0_TOGGLED) == LANE_0_TOGGLED;
    let status = bus.read_row(LINK_STATUS);
    let (a, b) = (bus.read_row(LANE_ALIGN_A), bus.read_row(LANE_ALIGN_B));
    in_step(status) && good(a) && good(b)
}

#[cfg(test)]
mod tests;
