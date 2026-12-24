//! The sequences over the FPGA register bus of the HDS307S app (`regs::Bus`): acquisition start /
//! stop / take, window and front-end writes, the generator, events, phase scan, SPI1 image + write
//! gate, the shadow step machine, span upload, CSV. `no_std`, host-testable. The register table +
//! `Bus` / `Burst` are in `regs`; the model and the pure analysis (acq, fe, window, start::Setup,
//! take plan, measurements, FFT, decode, ...) in `scope-core`, whose modules are re-exported here
//! under their old paths (`fpgamap::fft_mcu`, `fpgamap::acq::Acq`, ...); a module that has both
//! halves (acq, fe, window, start, take, spans, refwave) is one fpgamap module = the scope-core
//! items + the bus part. Host tests (cwd `mcu/`): `cargo test -p fpgamap --target
//! x86_64-unknown-linux-gnu` (unit tests in src/tests.rs and the modules, device-record vectors in
//! tests/unit_vectors.rs). Kept on purpose: the CSV text format stays in `csv` (cold by module
//! glob, named in the stack_frames cold list, no second user).
#![cfg_attr(not(test), no_std)]

pub use regs::{self, Burst, Bus};
// modules of scope-core without a bus part (their old fpgamap paths stay valid)
pub use scope_core::{
    autoset, bode, chan_math, crc, decode_can, decode_i2c, decode_job, decode_lin, decode_list,
    decode_menu, decode_spi, decode_table, decode_uart, fft, fft_mcu, fft_peaks, fft_view,
    file_result, focus, gen_settings, half_gain, hold, instrument, interp, key, meas_stream,
    measure, num, numfmt, readout, ref_shown, selfcal, serial_rows, shadow_args, slow_str, text,
    tone, trig_align, user, wave_math,
};
pub mod acq;
pub mod acquire;
pub mod csv;
/// The pops of one decode take into the job (both lanes of I2C / SPI from one take).
pub mod events;
pub mod fe;
pub mod gen;
pub mod glass;
pub mod image;
pub mod lock;
pub mod phase;
pub mod refwave;
pub mod shadow;
/// Slot-A write window (S1E .. S1CRC?): the app refuses the power key and the auto power-off while it is open.
/// Test model of the compositor's span port (fpgamap tests; ui tests via the `span-port-model` feature).
#[cfg(any(test, feature = "span-port-model"))]
pub mod span_port;
pub mod spans;
/// SPI1 bus gate (0x49 / quiet bus) before any configuration flash write.
pub mod spi1bus;
pub mod start;
pub mod stats_regs;
pub mod take;
pub mod window;

#[cfg(test)]
mod tests;

/// The register writes of a model value that is written whole (acq::AcqRegs, acq::TrigRegs, window::Window,
/// window::Render): the value is in scope-core, the writes here.
pub trait WriteRegs {
    fn write<B: Bus>(&self, bus: &mut B);
}

#[cfg(test)]
#[path = "../../testdata/record.rs"]
mod test_record;
