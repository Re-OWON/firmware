//! The MCU at the balls of the design: its bus cycles and the 10 MHz clock. The balls are the same
//! on every board of the family.
use crate::bench::{Bench, balls};
use model_library::{Ball, Design};
use std::string::String;

const ADDRESS: [&str; 8] = ["E11", "D11", "D12", "G14", "F14", "F13", "E13", "H13"];
/// D0 to D15 of the MCU. Decoded netlists name A14 as bit 14 and B15 as bit 13.
const DATA: [&str; 16] = [
    "C15", "C16", "E16", "F15", "C11", "A11", "B12", "A12", "C13", "A13", "B14", "C10", "E10",
    "A14", "B15", "B16",
];
/// Chip select, write, read; all three low active.
const STROBES: [&str; 3] = ["D14", "D16", "E15"];
const CLOCK: &str = "T7";
const CLOCK_HALF_PERIOD_PS: u64 = 50_000;

/// All time of the bench has to pass through `run_ps` here, else the 10 MHz clock stands still.
#[derive(Debug)]
pub struct McuBus {
    address: [Ball; 8],
    data: [Ball; 16],
    select: Ball,
    write: Ball,
    read: Ball,
    clock: Ball,
    clock_level: bool,
    next_clock_edge_ps: u64,
}

impl McuBus {
    /// Err = a ball of the bus that the design has not.
    pub fn new<D: Design, S: Fn(u64) -> [u8; 2]>(bench: &mut Bench<D, S>) -> Result<Self, String> {
        let next_clock_edge_ps = bench.now_ps() + CLOCK_HALF_PERIOD_PS;
        let design = &mut bench.design;
        let [select, write, read] = balls(design, STROBES)?;
        let [clock] = balls(design, [CLOCK])?;
        for strobe in [select, write, read] {
            design.set(strobe, true);
        }
        design.set(clock, false);
        Ok(McuBus {
            address: balls(design, ADDRESS)?,
            data: balls(design, DATA)?,
            select,
            write,
            read,
            clock,
            clock_level: false,
            next_clock_edge_ps,
        })
    }

    pub fn run_ps<D: Design, S: Fn(u64) -> [u8; 2]>(
        &mut self,
        bench: &mut Bench<D, S>,
        ps: u64,
    ) -> Result<(), String> {
        let end = bench.now_ps() + ps;
        while bench.now_ps() < end {
            let stop = self.next_clock_edge_ps.min(end);
            bench.run_ps(stop - bench.now_ps())?;
            if stop == self.next_clock_edge_ps {
                self.clock_level = !self.clock_level;
                bench.design.set(self.clock, self.clock_level);
                self.next_clock_edge_ps += CLOCK_HALF_PERIOD_PS;
            }
        }
        Ok(())
    }

    pub fn write<D: Design, S: Fn(u64) -> [u8; 2]>(
        &mut self,
        bench: &mut Bench<D, S>,
        address: u8,
        value: u16,
    ) -> Result<(), String> {
        self.address(bench, address)?;
        bench.design.set(self.select, false);
        for (k, &ball) in self.data.iter().enumerate() {
            bench.design.set(ball, value >> k & 1 == 1);
        }
        self.run_ps(bench, 20_000)?;
        bench.design.set(self.write, false);
        self.run_ps(bench, 40_000)?;
        bench.design.set(self.write, true);
        self.run_ps(bench, 10_000)?;
        bench.design.set(self.select, true);
        self.run_ps(bench, 10_000)?;
        for ball in self.data {
            bench.design.release(ball);
        }
        self.run_ps(bench, 10_000)
    }

    pub fn read<D: Design, S: Fn(u64) -> [u8; 2]>(
        &mut self,
        bench: &mut Bench<D, S>,
        address: u8,
    ) -> Result<u16, String> {
        self.address(bench, address)?;
        bench.design.set(self.select, false);
        bench.design.set(self.read, false);
        self.run_ps(bench, 60_000)?;
        let bits = self.data.iter().enumerate();
        let value = bits.fold(0, |v, (k, &ball)| v | u16::from(bench.design.get(ball)) << k);
        bench.design.set(self.read, true);
        self.run_ps(bench, 10_000)?;
        bench.design.set(self.select, true);
        self.run_ps(bench, 20_000)?;
        Ok(value)
    }

    fn address<D: Design, S: Fn(u64) -> [u8; 2]>(
        &mut self,
        bench: &mut Bench<D, S>,
        address: u8,
    ) -> Result<(), String> {
        for (k, &ball) in self.address.iter().enumerate() {
            bench.design.set(ball, address >> k & 1 == 1);
        }
        self.run_ps(bench, 10_000)
    }
}
