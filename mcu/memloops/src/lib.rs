//! The memory functions of the images short of space, as a crate for the own bootloader. The RAM
//! loader takes `loops.rs` as a module: a crate outside its workspace puts the path of the checkout
//! into the crate hash, and the order of the functions in the image follows it.
#![no_std]

mod loops;
pub use loops::*;

#[cfg(test)]
mod tests;
