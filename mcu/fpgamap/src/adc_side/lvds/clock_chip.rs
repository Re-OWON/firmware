//! Where the sample clock of the ADC comes from: the FPGA, or a clock chip that needs its set-up
//! before the link starts (`docs/developer/51-lvds-board-2202.md`, "Clock chip").
use super::LEVELS_OFF;
use core::fmt::Debug;
use regs::Bus;
use regs::link_rows::{LINK_CTL, LINK_STATUS, SETUP32_HI, SETUP32_LO, link_ctl, link_status};

/// How far the set-up of the sample clock is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockSetup {
    Running,
    Done,
    /// The bus of the clock chip never gets free.
    Stuck,
}

/// The source of the sample clock; the defaults are those of a source without a set-up.
pub trait SampleClock: Copy + Debug + Eq {
    const NEW: Self;
    /// A whole start of the link comes: with the set-up.
    fn restart(&mut self) {}
    /// One step of the set-up, in front of the start of the ADC.
    fn poll(&mut self, _bus: &mut impl Bus, _now_ms: u32) -> ClockSetup {
        ClockSetup::Done
    }
    /// The start failed although the capture PLL was locked: the next one needs no set-up.
    fn start_failed(&mut self) {}
    /// The capture PLL did not lock. True = this start was without the set-up, the next is with it.
    fn set_up_again(&mut self) -> bool {
        false
    }
}

/// The FPGA makes the sample clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FromFpga;
impl SampleClock for FromFpga {
    const NEW: FromFpga = FromFpga;
}

/// The words of the clock chip 8V97051 in their order. The last one starts its lock.
const WORDS: [u32; 8] = [
    0x02D0_F087,
    0x030C_0006,
    0x0040_0005,
    0x0020_31FC,
    0x0080_801B,
    0x0006_B342,
    0x0000_7FF9,
    0x01F4_0000,
];
/// All words go out twice in a row.
/// HYPOTHESIS: the chip needs them twice; a unit without a lock after one pass would prove it.
const WORDS_SENT: usize = 2 * WORDS.len();
/// A word takes about 0.1 ms on the bus: longer than this after the last one, and it never ends.
pub(super) const BUSY_LIMIT_MS: u32 = 10;

/// The clock chip 8V97051 makes the sample clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockChip {
    /// The ADC and the link go off before the words.
    Hold,
    /// Word `n` of `WORDS_SENT` is next; `since_ms` = time of the one before.
    Word { n: u8, since_ms: u32 },
    /// The words went out in this start.
    Sent,
    /// This start is without the words: those of an earlier start gave a lock.
    Kept,
}

impl SampleClock for ClockChip {
    const NEW: ClockChip = ClockChip::Hold;

    fn restart(&mut self) {
        *self = ClockChip::Hold;
    }

    fn poll(&mut self, bus: &mut impl Bus, now_ms: u32) -> ClockSetup {
        let (n, since_ms) = match *self {
            ClockChip::Hold => {
                bus.set(LINK_CTL, LEVELS_OFF | link_ctl::LINK_RESET.mask());
                *self = ClockChip::Word { n: 0, since_ms: now_ms };
                return ClockSetup::Running;
            }
            ClockChip::Word { n, since_ms } => (n, since_ms),
            ClockChip::Sent | ClockChip::Kept => return ClockSetup::Done,
        };
        // the FPGA ignores a word written while a frame runs
        if bus.read_row(LINK_STATUS) & link_status::S32_BUSY != 0 {
            let stuck = now_ms.wrapping_sub(since_ms) > BUSY_LIMIT_MS;
            return if stuck { ClockSetup::Stuck } else { ClockSetup::Running };
        }
        let word = WORDS[usize::from(n) % WORDS.len()];
        bus.set(SETUP32_LO, word as u16);
        bus.set(SETUP32_HI, (word >> 16) as u16);
        *self = if usize::from(n) + 1 == WORDS_SENT {
            ClockChip::Sent
        } else {
            ClockChip::Word { n: n + 1, since_ms: now_ms }
        };
        ClockSetup::Running
    }

    fn start_failed(&mut self) {
        *self = ClockChip::Kept;
    }

    fn set_up_again(&mut self) -> bool {
        let again = *self == ClockChip::Kept;
        if again {
            *self = ClockChip::Hold;
        }
        again
    }
}
