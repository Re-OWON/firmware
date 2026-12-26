//! The sequences over the FPGA register bus of the HDS307S app (`regs::Bus`): acquisition start /
//! stop / take, window and front-end writes, the generator, events, phase scan, SPI1 image + write
//! gate, the take-run step machine, span upload, CSV. `no_std`, host-testable. The register table +
//! `Bus` / `Burst` are in `regs`; the model and the pure analysis (acq, fe, window, start::Setup,
//! take plan, measurements, FFT, decode, ...) in `scope-core` (`scope_core::fft_mcu`,
//! `scope_core::acq::Acq`, ...); a module that has both halves (acq, fe, window, start, take,
//! spans, refwave) is a module of each crate with the same name: the model there, the bus part
//! here.
//! Host tests (cwd `mcu/`): `cargo test -p fpgamap --target
//! x86_64-unknown-linux-gnu` (unit tests in src/tests.rs and the modules, device-record vectors in
//! tests/unit_vectors.rs).
#![cfg_attr(not(test), no_std)]

pub use regs::{self, Burst, Bus};
pub mod acq;
pub mod acquire;
/// The FPGA events register: read once per pass, cleared, the error events counted.
pub mod events;
pub mod fe;
pub mod gen;
pub mod glass;
pub mod image;
pub mod lock;
pub mod phase;
pub mod refwave;
pub mod screen_wait;
/// Test model of the compositor's span port (fpgamap tests; ui tests via the `span-port-model`
/// feature).
#[cfg(any(test, feature = "span-port-model"))]
pub mod span_port;
pub mod spans;
/// SPI1 bus gate (0x49 / quiet bus) before any configuration flash write.
pub mod spi1bus;
pub mod start;
pub mod stats_regs;
pub mod take;
pub mod take_run;
pub mod window;

#[cfg(test)]
mod tests;

/// The register writes of a model value that is written whole (acq::AcqRegs, acq::TrigRegs,
/// window::Window, window::Render): the value is in scope-core, the writes here.
pub trait WriteRegs {
    fn write<B: Bus>(&self, bus: &mut B);
}

#[cfg(test)]
#[path = "../../testdata/record.rs"]
mod test_record;
