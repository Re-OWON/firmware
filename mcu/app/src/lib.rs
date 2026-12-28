//! HDS307S application layer: between "a key / SCPI asked for X" and "registers written".
//! `controls` = the key policy (menu choices, arrows, chords, centring -> the acquisition Setup);
//! `scpi_tree` = the SCPI command tree on the instrument model; `command` = Command -> App::apply
//! (the one path of the key and SCPI front-ends, `scpi_link` = the SCPI one). `no_std`, no
//! allocation, no device access: the fw supplies the bus. Second job: the fw main-loop logic that
//! needs host tests lives here too (`diag`, `keyscan`, `keyrep`, `timers`, `low_battery`,
//! `loophold`, `scangate`, `frame_hold`); the fw main loop feeds it readings and does the I/O. Host
//! tests (cwd `mcu/`): `cargo test -p app --target x86_64-unknown-linux-gnu`.
#![no_std]
#![forbid(unsafe_code)]

pub mod acquisition;
pub mod autoset;
pub mod bode;
pub mod command;
pub mod controls;
pub mod crash_record;
pub mod diag;
pub mod frame_hold;
pub mod key_route;
pub mod keyrep;
pub mod keyscan;
pub mod loophold;
pub mod low_battery;
pub mod ram_loader;
pub mod readout_view;
pub mod run_light;
pub mod save_guard;
pub mod scangate;
pub mod scpi_link;
pub mod scpi_tree;
pub mod selfcal;
pub mod take_loop;
// the sleep-current test of the console SLEEPTEST (debug set)
#[cfg(any(test, feature = "debug-cmds"))]
pub mod sleeptest;
pub mod timers;

#[cfg(test)]
extern crate std;
#[cfg(test)]
mod command_tests;
#[cfg(test)]
mod frame_hold_tests;
#[cfg(test)]
mod keyrep_cursor_tests;
#[cfg(test)]
mod load_tests;
#[cfg(test)]
mod loop_gate_tests;
#[cfg(test)]
mod menu_key_tests;
#[cfg(test)]
mod scpi_tree_tests;
#[cfg(test)]
mod settings_rules_tests;
#[cfg(test)]
mod step_costs_tests;
