//! The slow side of the ADC: set-up bus, reset, power-down, and the clock chip of the boards that
//! have one.
use crate::board::{ClockChipBall, ClockChipLevels, Half, SetupBall, SetupLevels};
use crate::clock_chip::{ClockChip, ClockFrame};
use crate::frame::{BusLevels, Frame, FrameReceiver};
use crate::record::{Event, Record, What};
use crate::words::{Delays, Meaning, PatternSwitch, SetupWord};

const WORD_BITS: u32 = 24;

#[derive(Clone, Copy, Debug, Default)]
struct Registers {
    delays: Option<Delays>,
    pattern_bytes: Option<[u8; 2]>,
    switch_6c: bool,
    switch_1e: bool,
    pattern_on: bool,
}

#[derive(Clone, Debug, Default)]
pub struct SetupPort {
    levels: Option<SetupLevels>,
    /// Index = `Half as usize`, as for `registers`.
    receivers: [FrameReceiver; 2],
    registers: [Registers; 2],
    restart_needed: bool,
    /// None = the board has none: the sample clock never waits for one.
    clock_chip: Option<ClockChip>,
    running: bool,
    record: Record,
}

impl SetupPort {
    /// The board HDS2202: K3 and the lanes run only after the set-up words of the clock chip.
    /// `default()` is a board without one.
    pub fn with_clock_chip() -> Self {
        SetupPort { clock_chip: Some(ClockChip::default()), ..SetupPort::default() }
    }

    /// The levels of S32 from `at_ps` on, called as `pins`. Without a clock chip nothing takes them.
    pub fn clock_chip_pins(&mut self, at_ps: u64, now: ClockChipLevels) {
        let Some(chip) = &mut self.clock_chip else { return };
        let (before, frame) = chip.pins(now);
        for ball in ClockChipBall::ALL {
            if before.is_none_or(|before| ball.of(&before) != ball.of(&now)) {
                self.log(at_ps, What::ClockChipPin(ball, ball.of(&now)));
            }
        }
        match frame {
            Some(ClockFrame::Word(word)) => self.log(at_ps, What::ClockChipWord(word)),
            Some(ClockFrame::Bad(bits)) => self.log(at_ps, What::BadClockChipFrame(bits)),
            None => {}
        }
        self.run_or_stop(at_ps);
    }

    /// The levels of the slow balls from `at_ps` on. Call it at each change; bits are taken with
    /// the levels that stood before the clock edge.
    pub fn pins(&mut self, at_ps: u64, now: SetupLevels) {
        let before = self.levels.replace(now);
        for ball in SetupBall::ALL {
            if before.is_none_or(|before| ball.of(&before) != ball.of(&now)) {
                self.log(at_ps, What::Pin(ball, ball.of(&now)));
            }
        }
        if !SetupBall::ResetN.of(&now) {
            self.registers = Default::default();
            self.restart_needed = false;
        }
        if let Some(before) = before {
            for half in Half::BOTH {
                let bus = |levels: &SetupLevels| BusLevels {
                    select_n: half.select().of(levels),
                    clock: SetupBall::Clock.of(levels),
                    data: SetupBall::Data.of(levels),
                };
                let ended = self.receivers[half as usize].step(bus(&before), bus(&now));
                if let Some(frame) = ended {
                    self.frame_end(at_ps, half, frame, SetupBall::ResetN.of(&now));
                }
            }
        }
        self.run_or_stop(at_ps);
    }

    fn run_or_stop(&mut self, at_ps: u64) {
        let adc_on = self.levels.is_some_and(|levels| {
            SetupBall::ResetN.of(&levels)
                && !SetupBall::PowerDownR7.of(&levels)
                && !SetupBall::PowerDownP7.of(&levels)
        });
        let running = adc_on && self.clock_chip.is_none_or(|chip| chip.clock_runs());
        if running != self.running {
            self.running = running;
            self.log(at_ps, What::LanesRun(running));
        }
    }

    /// K3 and the lanes run.
    pub fn running(&self) -> bool {
        self.running
    }
    /// Delays were changed since the last reset, after they had been set: lanes may be a sample
    /// off on the chip.
    pub fn restart_needed(&self) -> bool {
        self.restart_needed
    }
    pub fn delays(&self, half: Half) -> Option<Delays> {
        self.registers[half as usize].delays
    }
    /// The two bytes of the test pattern, None = the half sends its samples.
    pub fn pattern(&self, half: Half) -> Option<[u8; 2]> {
        let registers = &self.registers[half as usize];
        registers.pattern_bytes.filter(|_| registers.pattern_on)
    }
    pub fn record(&self) -> &Record {
        &self.record
    }

    fn log(&mut self, at_ps: u64, what: What) {
        self.record.0.push(Event { at_ps, what });
    }

    fn frame_end(&mut self, at_ps: u64, half: Half, frame: Frame, out_of_reset: bool) {
        if frame.bits != WORD_BITS {
            return self.log(at_ps, What::BadFrame(half, frame.bits));
        }
        let [_, address, high, low] = frame.word.to_be_bytes();
        let word = SetupWord { address, value: u16::from_be_bytes([high, low]) };
        if !out_of_reset {
            return self.log(at_ps, What::WordInReset(half, word));
        }
        self.log(at_ps, What::Word(half, word));
        let registers = &mut self.registers[half as usize];
        match word.meaning() {
            Meaning::ClockDelays(delays) => {
                if registers.delays.replace(delays).is_some_and(|old| old != delays) {
                    self.restart_needed = true;
                    self.log(at_ps, What::RestartNeeded(half));
                }
            }
            Meaning::PatternBytes(bytes) => registers.pattern_bytes = Some(bytes),
            Meaning::PatternSwitch(switch, on) => {
                match switch {
                    PatternSwitch::Reg6C => registers.switch_6c = on,
                    PatternSwitch::Reg1E => registers.switch_1e = on,
                }
                if registers.switch_6c == registers.switch_1e {
                    registers.pattern_on = on;
                }
            }
            Meaning::Gain(_) | Meaning::Unknown => {}
        }
    }
}
