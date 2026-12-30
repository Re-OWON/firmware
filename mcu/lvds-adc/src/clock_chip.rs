//! The clock chip 8V97051 of the HDS2202 board: the bus S32 in, the sample clock of the ADC out.
use crate::board::{ClockChipBall, ClockChipLevels};
use crate::frame::{BusLevels, FrameReceiver};

const WORD_BITS: u32 = 32;

/// A set-up word of the clock chip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClockWord(pub u32);

impl ClockWord {
    /// The low three bits name the register, 0 to 7.
    pub fn register(self) -> usize {
        (self.0 & 7) as usize
    }
}

/// What a frame on S32 brought.
#[derive(Clone, Copy, Debug)]
pub(crate) enum ClockFrame {
    Word(ClockWord),
    /// Another number of clocks than 32.
    Bad(u32),
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ClockChip {
    levels: Option<ClockChipLevels>,
    receiver: FrameReceiver,
    /// Index = the register.
    written: [bool; 8],
}

impl ClockChip {
    /// The levels of S32 from now on; gives the levels before and the frame that ends.
    pub(crate) fn pins(
        &mut self,
        now: ClockChipLevels,
    ) -> (Option<ClockChipLevels>, Option<ClockFrame>) {
        let bus = |levels: &ClockChipLevels| BusLevels {
            select_n: ClockChipBall::Select.of(levels),
            clock: ClockChipBall::Clock.of(levels),
            data: ClockChipBall::Data.of(levels),
        };
        let before = self.levels.replace(now);
        let ended = before.and_then(|before| self.receiver.step(bus(&before), bus(&now)));
        let frame = ended.map(|frame| {
            if frame.bits != WORD_BITS {
                return ClockFrame::Bad(frame.bits);
            }
            let word = ClockWord(frame.word);
            self.written[word.register()] = true;
            ClockFrame::Word(word)
        });
        (before, frame)
    }

    /// The ADC gets its sample clock: every register was written. HYPOTHESIS: the chip needs all
    /// eight and no order of them; K3 on an instrument with a word left out.
    pub(crate) fn clock_runs(&self) -> bool {
        self.written.iter().all(|written| *written)
    }
}
