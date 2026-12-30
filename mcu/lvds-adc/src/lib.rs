//! The LVDS ADC of the LVDS boards as a program at the balls of the FPGA. It never knows which
//! design it faces. What it does and how well each part is known: `BEHAVIOURS`. A set-up word
//! without a known meaning is recorded as UNKNOWN and changes nothing. Host only: on the target
//! this crate is empty. See `mcu/lvds-adc/README.md`.
#![cfg_attr(target_os = "none", no_std)]
#![forbid(unsafe_code)]

#[cfg(not(target_os = "none"))]
mod adc;
#[cfg(not(target_os = "none"))]
mod behaviour;
#[cfg(not(target_os = "none"))]
mod bench;
#[cfg(not(target_os = "none"))]
mod board;
#[cfg(not(target_os = "none"))]
mod clock_chip;
#[cfg(not(target_os = "none"))]
mod frame;
#[cfg(not(target_os = "none"))]
mod mcu;
#[cfg(not(target_os = "none"))]
mod record;
#[cfg(not(target_os = "none"))]
mod samples;
#[cfg(not(target_os = "none"))]
mod setup;
#[cfg(not(target_os = "none"))]
mod words;
#[cfg(not(target_os = "none"))]
pub use adc::{InputLevels, LvdsAdc, Outputs, SampleClock, SampleOn};
#[cfg(not(target_os = "none"))]
pub use behaviour::{BEHAVIOURS, Behaviour, Grade};
#[cfg(not(target_os = "none"))]
pub use bench::Bench;
#[cfg(not(target_os = "none"))]
pub use board::{
    CAPTURE_CLOCK, ClockChipBall, ClockChipLevels, HDS2202_SAMPLE_FS, Half, LANES, Lane,
    SAMPLE_CLOCKS, SetupBall, SetupLevels,
};
#[cfg(not(target_os = "none"))]
pub use clock_chip::ClockWord;
#[cfg(not(target_os = "none"))]
pub use mcu::McuBus;
#[cfg(not(target_os = "none"))]
pub use record::{Event, Record, What};
#[cfg(not(target_os = "none"))]
pub use samples::{Fault, LaneStream, LaneWords, WordSamples, noise, ramp};
#[cfg(not(target_os = "none"))]
pub use setup::SetupPort;
#[cfg(not(target_os = "none"))]
pub use words::{Delays, Meaning, SetupWord, Trim};
