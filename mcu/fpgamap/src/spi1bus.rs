//! SPI1 bus rule: the MCU cannot reset, hold or tri-state the FPGA, and an FPGA without a
//! configured image may still drive the configuration flash bus. So an erase or a program starts
//! only after the bus, sampled with the pins as floating inputs, was quiet for `QUIET_MS`. The
//! sampling is in the one program that writes that flash (`installer/ramloader/src/bus_quiet.rs`).

/// Shortest quiet sample that clears a write.
pub const QUIET_MS: u32 = 50;
