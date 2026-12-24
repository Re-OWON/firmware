//! Own bootloader, hardware side. Order: reset stub (PA1 power hold, Save-held slot failsafe; reset_stub.S) -> start.rs
//! (vector table, RAM) -> `run`: watchdog, 120 MHz clock, rescue key, app check, update, jump.
//! Feature `install`: the installer, an app of the original bootloader; `run` installs instead of starting an app.
//! Feature `restore`: the restorer, an app of ours; `run` puts the original bootloader back.
//! The drivers are the app's own source files (`#[path]`), so there is one SPI0, clock, port and mass-storage driver.
#![cfg_attr(target_os = "none", no_std, no_main)]

#[cfg(target_os = "none")]
mod chip;
#[cfg(target_os = "none")]
#[path = "../../fw/src/clock.rs"]
#[allow(dead_code)]
mod clock;
#[cfg(target_os = "none")]
#[path = "../../fw/src/gpio.rs"]
#[allow(dead_code)]
mod gpio;
#[cfg(all(target_os = "none", feature = "install"))]
mod installer;
#[cfg(all(target_os = "none", feature = "rescue"))]
#[path = "../../fw/src/msc.rs"]
#[allow(dead_code)]
mod msc;
#[cfg(target_os = "none")]
#[path = "../../fw/src/nor.rs"]
#[allow(dead_code)]
mod nor;
#[cfg(target_os = "none")]
#[path = "../../fw/src/ports.rs"]
#[allow(dead_code)]
mod ports;
#[cfg(all(target_os = "none", feature = "rescue"))]
mod rescue;
#[cfg(target_os = "none")]
mod run;
#[cfg(target_os = "none")]
#[path = "../../fw/src/spi_flash.rs"]
#[allow(dead_code)]
mod spi_flash;
#[cfg(target_os = "none")]
mod start;
/// The app's task trait, as far as msc.rs implements it.
#[cfg(all(target_os = "none", feature = "rescue"))]
mod task {
    #[allow(dead_code)]
    pub(crate) trait Task {
        fn busy(&self) -> bool;
    }
}

/// Host builds (workspace tests) have no bootloader image.
#[cfg(not(target_os = "none"))]
fn main() {}
