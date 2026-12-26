//! The chip drivers the app (`mcu/fw`) and the own bootloader (`mcu/boot`) share: one source, so
//! both drive the same pins the same way. What differs between the two is a feature (`Cargo.toml`),
//! never a second copy. Project source only: no build script, no included file (the code gate's
//! check `inputs` holds it).
#![no_std]

#[cfg(all(feature = "test-support", target_os = "none"))]
compile_error!("feature test-support is for host tests: it replaces the registers by doubles");
#[cfg(feature = "test-support")]
extern crate std;

pub mod adc;
pub mod clock;
pub mod config_flash;
pub mod drive_flash;
pub mod fmc;
pub mod gpio;
#[cfg(feature = "test-support")]
pub mod host;
#[cfg(feature = "mass-storage")]
pub mod msc;
pub mod nor;
#[cfg(feature = "test-support")]
pub mod nor_host;
pub mod ports;
pub mod power;
