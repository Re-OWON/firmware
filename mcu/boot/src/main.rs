//! Own bootloader, hardware side. Order: reset stub (PA1 power hold, Save-held slot failsafe;
//! reset_stub.S) -> start.rs (vector table, RAM) -> `run`: watchdog, 120 MHz clock, rescue key, app
//! check, then the app or the rescue. The drivers are the crate `drivers`, shared with the app.
#![cfg_attr(target_os = "none", no_std, no_main)]

#[cfg(target_os = "none")]
extern crate memloops as _; // the strong memory functions and their ARM names

#[cfg(target_os = "none")]
use drivers::{clock, gpio, ports, power};

#[cfg(target_os = "none")]
mod chip;
#[cfg(target_os = "none")]
mod loader_port;
#[cfg(target_os = "none")]
mod rescue;
#[cfg(target_os = "none")]
mod run;
#[cfg(target_os = "none")]
mod start;

/// Host builds (workspace tests) have no bootloader image.
#[cfg(not(target_os = "none"))]
fn main() {}
