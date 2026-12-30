//! What happened at the set-up side of the ADC, with its time.
use crate::board::{ClockChipBall, Half, SetupBall};
use crate::clock_chip::ClockWord;
use crate::words::{Meaning, SetupWord};
use std::fmt;
use std::vec::Vec;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Pin(SetupBall, bool),
    Word(Half, SetupWord),
    /// A word that ended while the chip was in reset; it is lost.
    WordInReset(Half, SetupWord),
    /// A frame of another length than 24 bits; it is no word.
    BadFrame(Half, u32),
    /// Delays changed on a running chip.
    RestartNeeded(Half),
    /// The clock K3 and the lanes run, or stand still.
    LanesRun(bool),
    ClockChipPin(ClockChipBall, bool),
    ClockChipWord(ClockWord),
    /// A frame of the clock chip of another length than 32 bits; it is no word.
    BadClockChipFrame(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    pub at_ps: u64,
    pub what: What,
}

#[derive(Clone, Debug, Default)]
pub struct Record(pub(crate) Vec<Event>);

impl Record {
    pub fn events(&self) -> &[Event] {
        &self.0
    }
    /// The words the clock chip took, in their order.
    pub fn clock_chip_words(&self) -> impl Iterator<Item = ClockWord> + '_ {
        self.0.iter().filter_map(|event| match event.what {
            What::ClockChipWord(word) => Some(word),
            _ => None,
        })
    }
    /// The start-up as the ADC and the clock chip see it: words, bad frames, and the steps of reset
    /// and power-down. The pins of the buses are left out.
    pub fn steps(&self) -> impl Iterator<Item = &Event> {
        self.0.iter().filter(|event| match event.what {
            What::Pin(ball, _) => {
                matches!(ball, SetupBall::ResetN | SetupBall::PowerDownR7 | SetupBall::PowerDownP7)
            }
            What::Word(..)
            | What::WordInReset(..)
            | What::BadFrame(..)
            | What::ClockChipWord(_)
            | What::BadClockChipFrame(_) => true,
            What::RestartNeeded(_) | What::LanesRun(_) | What::ClockChipPin(..) => false,
        })
    }
}

impl fmt::Display for Event {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:>14} ps  ", self.at_ps)?;
        match self.what {
            What::Pin(ball, level) => write!(f, "{} {}", ball.name(), u8::from(level)),
            What::Word(half, word) => {
                write!(f, "{half:?} word 0x{:02X} = 0x{:04X}  ", word.address, word.value)?;
                match word.meaning() {
                    Meaning::Unknown => write!(f, "UNKNOWN"),
                    known => write!(f, "{known:?}"),
                }
            }
            What::WordInReset(half, word) => {
                write!(f, "{half:?} word 0x{:02X} = 0x{:04X}  LOST", word.address, word.value)
            }
            What::BadFrame(half, bits) => write!(f, "{half:?} frame of {bits} bits  LOST"),
            What::RestartNeeded(half) => write!(f, "{half:?} restart needed"),
            What::LanesRun(on) => write!(f, "lanes {}", if on { "run" } else { "stopped" }),
            What::ClockChipPin(ball, level) => write!(f, "{} {}", ball.name(), u8::from(level)),
            What::ClockChipWord(word) => {
                write!(f, "clock chip word 0x{:08X}  register {}", word.0, word.register())
            }
            What::BadClockChipFrame(bits) => {
                write!(f, "clock chip frame of {bits} bits  LOST")
            }
        }
    }
}

impl fmt::Display for Record {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|event| writeln!(f, "{event}"))
    }
}
