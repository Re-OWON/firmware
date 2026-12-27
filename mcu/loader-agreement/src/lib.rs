//! Tests only: the RAM loader (`ramloader`) takes no code from the bootloader, the app or the FPGA
//! crate, so its numbers and formats are copies, and a copy that drifts would write an app the
//! bootloader refuses. The tests of `tests/agreement` run each copy and its owner on the same
//! inputs and demand the same answer. Nothing here is linked into a firmware image, and the loader
//! has no edge to this crate. Host tests (cwd `mcu/`): `cargo test -p loader-agreement
//! --target x86_64-unknown-linux-gnu`.
#![no_std]
#![forbid(unsafe_code)]
