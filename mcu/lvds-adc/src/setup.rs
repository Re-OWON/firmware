//! The slow side of the ADC: set-up bus, reset and power-down.
use crate::board::{Half, SetupBall, SetupLevels};
use crate::record::{Event, Record, What};
use crate::words::{Delays, Meaning, PatternSwitch, SetupWord};

const WORD_BITS: u32 = 24;

#[derive(Clone, Copy, Debug, Default)]
struct Frame {
    shift: u32,
    bits: u32,
}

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
    /// Index = `Half as usize`, as for `registers`. None = no frame runs.
    frames: [Option<Frame>; 2],
    registers: [Registers; 2],
    restart_needed: bool,
    running: bool,
    record: Record,
}

impl SetupPort {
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
                self.frame_step(at_ps, half, &before, &now);
            }
        }
        let running = SetupBall::ResetN.of(&now)
            && !SetupBall::PowerDownR7.of(&now)
            && !SetupBall::PowerDownP7.of(&now);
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

    fn frame_step(&mut self, at_ps: u64, half: Half, before: &SetupLevels, now: &SetupLevels) {
        let frame = &mut self.frames[half as usize];
        let (selected, selects) = (!half.select().of(before), !half.select().of(now));
        if !selected && selects {
            *frame = Some(Frame::default());
        }
        if !selected {
            return;
        }
        if let (Some(frame), false, true) =
            (frame.as_mut(), SetupBall::Clock.of(before), SetupBall::Clock.of(now))
        {
            frame.shift = frame.shift << 1 | u32::from(SetupBall::Data.of(before));
            frame.bits += 1;
        }
        if !selects {
            if let Some(frame) = frame.take() {
                self.frame_end(at_ps, half, frame, SetupBall::ResetN.of(now));
            }
        }
    }

    fn frame_end(&mut self, at_ps: u64, half: Half, frame: Frame, out_of_reset: bool) {
        if frame.bits != WORD_BITS {
            return self.log(at_ps, What::BadFrame(half, frame.bits));
        }
        let [_, address, high, low] = frame.shift.to_be_bytes();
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
