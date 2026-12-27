//! RAM loader of the HDS307S: a program that runs from RAM with its own USB serial port and reads,
//! checks and writes the flash areas on the host's request. The library holds the parts with no
//! hardware: the protocol (`protocol`: the frame codec, the request and reply types and the
//! sequence rules), the map between the wire areas and the flash
//! layout (`areas`, over the loader's own map `layout`, `fpga_image` and the formats it checks:
//! `formats`, `crc`, `swap`, `app_start`, `battery`), the two SPI flash chips (`nor`, `spi_flash`,
//! `bus_quiet`), the write engine (`engine`) that answers every command and the USB serial device
//! (`cdc`, on the driver `usb`). The binary adds the start-up and the register code. `no_std`, no
//! allocation. The wire format and every command are in `ramloader/README.md`. Host tests (cwd
//! `ramloader/`, its own workspace):
//! `cargo test -p ramloader --target x86_64-unknown-linux-gnu`.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod app_start;
pub mod areas;
pub mod battery;
pub mod bootwrite;
pub mod bus_quiet;
pub mod cdc;
pub mod crc;
pub mod engine;
pub mod flash;
pub mod formats;
pub mod fpga_image;
pub mod image_header;
pub mod layout;
pub mod nor;
pub mod protocol;
pub mod runtime;
pub mod spi_flash;
pub mod swap;
pub mod usb;

#[cfg(test)]
mod tests_layout;
