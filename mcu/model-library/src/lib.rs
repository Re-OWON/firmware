//! Verilator models built as shared libraries, for host tests: the loader, and a design seen from
//! its balls. Host only: on the target this crate is empty.
#![cfg_attr(target_os = "none", no_std)]

#[cfg(not(target_os = "none"))]
mod balls;
#[cfg(not(target_os = "none"))]
mod loader;
#[cfg(not(target_os = "none"))]
pub use balls::{Ball, BallLibrary, Design};
#[cfg(not(target_os = "none"))]
pub use loader::ModelLibrary;
