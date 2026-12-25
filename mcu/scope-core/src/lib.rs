//! Model and pure analysis of the HDS307S app, no bus access, no row address (it depends on the generated table `regs` for packed register
//! words and values, used only as the field packers `regs::gen_mode` / `fe_ch` / `ser_cfg` (mcu_arch check 3), and not on fpgamap, so `Bus` is not in reach); `no_std`, host-testable.
//! The bus sequences that drive these models are in fpgamap.
//! Host tests (cwd `mcu/`): `cargo test -p scope-core --target x86_64-unknown-linux-gnu`.
#![cfg_attr(not(test), no_std)]
// Arm DSP intrinsics (fft_mcu::rotate: SMUAD / SMUSDX); the module `core::arch::arm` is gated by the NEON feature.
#![cfg_attr(target_arch = "arm", feature(stdarch_arm_dsp, stdarch_arm_neon_intrinsics))]

// the test helpers behind `test-support` use `std` (Box::leak) when another crate's host tests enable the feature
#[cfg(all(feature = "test-support", not(test)))]
extern crate std;

pub mod acq;
pub mod autoset;
pub mod bode;
pub mod chan_math;
pub mod channel;
pub mod crc;
mod decode_byte;
pub mod decode_can;
pub mod decode_dmx;
pub mod decode_edges;
#[cfg(test)]
mod decode_garbage_tests;
pub mod decode_i2c;
/// Held-record decode scheduler: the chunks the fw main loop reads into the decoder.
pub mod decode_job;
pub mod decode_level;
pub mod decode_lin;
/// The one decode result list: 12 B entries of every protocol, 64 of them.
pub mod decode_list;
pub mod decode_menu;
pub mod decode_modbus;
pub mod decode_nec;
pub mod decode_onewire;
#[cfg(test)]
mod decode_options_tests;
pub mod decode_patterns;
pub mod decode_spi;
pub mod decode_table;
pub mod decode_text;
/// UART decode of a held record: pure, chunked input, into the job's 64-entry list.
pub mod decode_uart;
pub mod fe;
pub mod fft;
pub mod fft_mcu;
pub mod fft_peaks;
pub mod fft_view;
pub mod file_result;
pub mod focus;
/// Generator output model (shape tables, register values, calibration record; the bus sequences are `fpgamap::gen`).
pub mod gen;
/// Generator shape kinds and settings fields with their labels.
pub mod gen_field;
/// Generator modulation (sweep / AM / FM / burst settings and their pure maths; the bus writes are `fpgamap::gen`).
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
/// The console `SHADOW` argument types `ShadowLoop` / `FftRequest` (parsed by console, acted on by app + fw).
pub mod shadow_args;
mod slow_str;
pub mod spans;
pub mod start;
pub mod take;
pub mod text;
pub mod tone;
pub mod trig_align;
pub mod user;
pub mod wave_math;
pub mod window;

// The f64 reference spectrum, one source with the example `fft_ref`: it names this crate from
// outside, as the example does.
#[cfg(test)]
extern crate self as scope_core;
#[cfg(test)]
#[path = "../examples/fft_ref/reference.rs"]
mod fft_ref;

// meas_stream.rs and fft_mcu.rs against plain references; test builds only.
#[cfg(test)]
mod reference_tests;

#[cfg(test)]
#[path = "../../testdata/record.rs"]
mod test_record;
