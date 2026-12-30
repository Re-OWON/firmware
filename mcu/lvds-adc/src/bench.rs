//! The ADC and a design on one time line.
use crate::adc::{InputLevels, LvdsAdc, Outputs, SampleClock};
use crate::board::{CAPTURE_CLOCK, ClockChipBall, LANES, SAMPLE_CLOCKS, SetupBall};
use model_library::{Ball, Design};
use std::format;
use std::string::String;

#[derive(Debug)]
pub struct Bench<D, S> {
    /// For the balls that are not the ADC's: MCU bus, 10 MHz clock.
    pub design: D,
    pub adc: LvdsAdc<S>,
    now_ps: u64,
    setup: [Ball; 7],
    /// None = the ADC does not run on a clock of the FPGA.
    sample_clocks: Option<[Ball; 2]>,
    /// None = the board has no clock chip.
    clock_chip: Option<[Ball; 3]>,
    capture_clock: Ball,
    lanes: [Ball; 16],
    /// As last set at the design.
    out: Outputs,
}

fn ball(design: &mut impl Design, name: &str) -> Result<Ball, String> {
    design.find(name).ok_or_else(|| format!("the design has no ball {name}"))
}

pub(crate) fn balls<const N: usize>(
    design: &mut impl Design,
    names: [&str; N],
) -> Result<[Ball; N], String> {
    let mut found = [Ball(0); N];
    for (slot, name) in found.iter_mut().zip(names) {
        *slot = ball(design, name)?;
    }
    Ok(found)
}

impl<D: Design, S: Fn(u64) -> [u8; 2]> Bench<D, S> {
    /// Err = a ball of the ADC that the design has not.
    pub fn new(mut design: D, adc: LvdsAdc<S>) -> Result<Self, String> {
        let setup = balls(&mut design, SetupBall::ALL.map(SetupBall::name))?;
        let sample_clocks = match adc.sample_clock() {
            SampleClock::FromFpga(_) => Some(balls(&mut design, SAMPLE_CLOCKS)?),
            SampleClock::Own { .. } | SampleClock::ClockChip { .. } => None,
        };
        let clock_chip = match adc.sample_clock() {
            SampleClock::ClockChip { .. } => {
                Some(balls(&mut design, ClockChipBall::ALL.map(ClockChipBall::name))?)
            }
            SampleClock::FromFpga(_) | SampleClock::Own { .. } => None,
        };
        let clocks = sample_clocks.iter().flatten().chain(clock_chip.iter().flatten());
        for &input in setup.iter().chain(clocks) {
            design.watch(input);
        }
        let capture_clock = ball(&mut design, CAPTURE_CLOCK)?;
        let lanes = balls(&mut design, LANES)?;
        for &output in lanes.iter().chain([&capture_clock]) {
            design.set(output, false);
        }
        let out = Outputs::default();
        Ok(Bench {
            design,
            adc,
            now_ps: 0,
            setup,
            sample_clocks,
            clock_chip,
            capture_clock,
            lanes,
            out,
        })
    }

    pub fn now_ps(&self) -> u64 {
        self.now_ps
    }

    /// Runs both for `ps`. Err = the design broke the rule of `Design::advance`.
    pub fn run_ps(&mut self, ps: u64) -> Result<(), String> {
        let end = self.now_ps + ps;
        self.exchange();
        while self.now_ps < end {
            let target = self.adc.next_event_ps().map_or(end, |at_ps| at_ps.min(end));
            let wanted = target - self.now_ps;
            let passed = self.design.advance(wanted);
            if !(1..=wanted).contains(&passed) {
                return Err(format!("the design ran {passed} ps of {wanted}"));
            }
            self.now_ps += passed;
            self.exchange();
        }
        Ok(())
    }

    fn exchange(&mut self) {
        let design = &mut self.design;
        if let Some(clock_chip) = self.clock_chip {
            let levels = clock_chip.map(|ball| design.get(ball));
            self.adc.clock_chip_pins(self.now_ps, levels);
        }
        let inputs = InputLevels {
            setup: self.setup.map(|ball| design.get(ball)),
            sample_clocks: self
                .sample_clocks
                .map_or([false; 2], |balls| balls.map(|ball| design.get(ball))),
        };
        let out = self.adc.update(self.now_ps, &inputs);
        if out.capture_clock != self.out.capture_clock {
            design.set(self.capture_clock, out.capture_clock);
        }
        for (k, &lane) in self.lanes.iter().enumerate() {
            if (out.lanes ^ self.out.lanes) >> k & 1 == 1 {
                design.set(lane, out.lanes >> k & 1 == 1);
            }
        }
        self.out = out;
    }
}
