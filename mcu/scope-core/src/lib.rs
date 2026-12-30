//! Model and pure analysis of the HDS307S app: no bus access, no row address, `no_std`,
//! host-testable. It reads the generated table `regs` only for the field packers `regs::gen_mode` /
//! `fe_ch` / `ser_cfg` (held by the architecture checks) and does not depend on fpgamap, so `Bus`
//! is not in reach. The bus sequences that drive these models are in fpgamap. Host tests (cwd
//! `mcu/`): `cargo test -p scope-core --target x86_64-unknown-linux-gnu`.
#![cfg_attr(not(test), no_std)]
// Arm DSP intrinsics (fft_mcu::rotate: SMUAD / SMUSDX); the module `core::arch::arm` is gated by
// the NEON feature.
#![cfg_attr(target_arch = "arm", feature(stdarch_arm_dsp, stdarch_arm_neon_intrinsics))]

// the test helpers behind `test-support` use `std` (Box::leak) when another crate's host tests
// enable the feature
#[cfg(all(feature = "test-support", not(test)))]
extern crate std;

#[macro_use]
mod listed_enum;

pub mod acq;
pub mod autoset;
pub mod bode;
pub mod chan_math;
pub mod channel;
pub mod decode;
pub mod display_id;
pub mod fe;
pub mod fft;
pub mod fft_mcu;
pub mod fft_peaks;
pub mod fft_view;
pub mod file_result;
pub mod focus;
/// Generator output model (shape tables, register values, calibration record; the bus sequences are
/// `fpgamap::gen`).
pub mod gen;
/// Generator shape kinds and settings fields with their labels.
pub mod gen_field;
/// Generator modulation (sweep / AM / FM / burst settings and their pure maths; the bus writes are
/// `fpgamap::gen`).
pub mod gen_mod;
/// Generator settings model (shape / frequency / levels at the load; the modulation is `gen_mod`).
pub mod gen_settings;
pub mod half_gain;
pub mod hold;
pub mod instrument;
pub mod interp;
pub mod key;
pub mod meas_stream;
pub mod measure;
pub mod model;
pub mod num;
pub mod numfmt;
pub mod phase;
pub mod readout;
pub mod record_view;
pub mod ref_shown;
pub mod refwave;
#[cfg(test)]
mod runtime_choices_tests;
pub mod selfcal;
pub mod serial_rows;
pub mod setup;
mod slow_str;
pub mod spans;
pub mod take;
/// The console `SHADOW` argument types `TakeLoop` / `FftRequest` (parsed by console, acted on by
/// app + fw).
pub mod take_loop_args;
pub mod text;
pub mod timebase;
pub mod tone;
pub mod trig_align;
pub mod user;
pub mod wave_math;
pub mod window;
pub mod words;

// The f64 reference spectrum, one source with the example `fft_ref`: it names this crate from
// outside, as the example does.
#[cfg(test)]
extern crate self as scope_core;
#[cfg(test)]
#[path = "../examples/fft_ref/reference.rs"]
mod fft_ref;

/// The board of this build is the HDS2202: each channel has its own converter at 125 MSa/s at
/// most, so there is no SINGLE record and no 64K. Told by the board the build names, never by the
/// constant the code under test reads.
#[cfg(test)]
pub(crate) fn is_hds2202() -> bool {
    option_env!("HDS_BOARD") == Some("hds2202_ls")
}

// meas_stream.rs and fft_mcu.rs against plain references; test builds only.
#[cfg(test)]
mod reference_tests;

#[cfg(test)]
#[path = "../../testdata/record.rs"]
mod test_record;
