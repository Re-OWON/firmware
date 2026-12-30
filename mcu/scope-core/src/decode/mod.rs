//! The bus decoders, one per protocol: UART, I2C, SPI, CAN, LIN, DMX512, 1-Wire, NEC, Modbus,
//! WS2812, DALI.
//! Shared parts: the byte sampler `byte`, the thresholds `level`, the edge tracker `edges`, the
//! options `menu`, the result list `list` with its text `text` and table `table`. The scheduler is
//! `job`; `patterns` holds the pattern lines that the generator and the tests use.

pub mod baud_find;
mod byte;
pub mod can;
pub mod dali;
pub mod dmx;
pub mod edges;
#[cfg(test)]
pub(crate) mod garbage_tests;
pub mod i2c;
/// Held-record decode scheduler: the chunks the fw main loop reads into the decoder.
pub mod job;
pub mod level;
pub mod lin;
/// The one decode result list: 12 B entries of every protocol, 64 of them.
pub mod list;
pub mod menu;
pub mod modbus;
pub mod nec;
pub mod onewire;
#[cfg(test)]
mod options_tests;
pub mod patterns;
pub mod spi;
pub mod table;
#[cfg(test)]
mod test_support;
pub mod text;
/// UART decode of a held record: pure, chunked input, into the job's 64-entry list.
pub mod uart;
pub mod ws2812;
