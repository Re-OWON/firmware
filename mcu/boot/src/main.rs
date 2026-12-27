//! Own bootloader, hardware side. Order: reset stub (PA1 power hold, Save-held slot failsafe;
//! reset_stub.S) -> start.rs (vector table, RAM) -> `run`: watchdog, 120 MHz clock, rescue key, app
//! check, update, jump. Feature `install`: the installer, an app of the original bootloader; `run`
//! installs instead of starting an app. Feature `restore`: the restorer, an app of ours; `run` puts
//! the original bootloader back. The drivers are the crate `drivers`, shared with the app: one
//! SPI0, clock, port and mass-storage driver.
#![cfg_attr(target_os = "none", no_std, no_main)]

#[cfg(target_os = "none")]
extern crate memloops as _; // the strong memory functions and their ARM names

#[cfg(target_os = "none")]
use drivers::{clock, drive_flash, gpio, ports, power};

#[cfg(target_os = "none")]
mod chip;
#[cfg(all(target_os = "none", feature = "install"))]
mod installer;
#[cfg(all(target_os = "none", feature = "rescue"))]
mod loader_port;
#[cfg(all(target_os = "none", feature = "drive"))]
mod rescue;
#[cfg(target_os = "none")]
mod run;
#[cfg(target_os = "none")]
mod start;

/// Host builds (workspace tests) have no bootloader image.
#[cfg(not(target_os = "none"))]
fn main() {}
