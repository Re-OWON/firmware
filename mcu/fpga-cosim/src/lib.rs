//! The real FPGA design as a `regs::Bus` for host tests: the co-simulation model of
//! `fpga/scope/verify/cosim` (a shared library, loaded when a test opens it), and the time of that
//! model as the clock of the test. Host only: on the target this crate is empty. See
//! `fpga/scope/verify/cosim/README.md` for the model and its stimulus.
#![cfg_attr(target_os = "none", no_std)]

#[cfg(not(target_os = "none"))]
mod input;
#[cfg(not(target_os = "none"))]
mod library;
#[cfg(not(target_os = "none"))]
mod model;
#[cfg(not(target_os = "none"))]
pub use input::{InputBoard, InputNoise, InputRange, Shape, Signal};
#[cfg(not(target_os = "none"))]
pub use model::{AdcSource, LIBRARY_ENV, Model, advance_ns, now_ns};
