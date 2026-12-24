//! Register blocks in RAM: what the drivers hold in the host tests in place of the PAC singletons
//! (feature `test-support`). A write stays in its register and a read gives the word last stored
//! there; nothing else happens, so a test plays the hardware's part with `set`.

use gd32f3::{Reg, RegisterSpec, gd32f303 as pac};
use std::boxed::Box;

/// The register blocks a test may build.
///
/// # Safety
/// Every field is a plain integer cell or reserved bytes: zeros are a valid value.
pub unsafe trait Registers {}
// SAFETY: svd2rust blocks of `Reg` cells over u32 and reserved byte arrays (all three).
unsafe impl Registers for pac::gpioa::RegisterBlock {}
// SAFETY: as above.
unsafe impl Registers for pac::rcu::RegisterBlock {}
// SAFETY: as above.
unsafe impl Registers for pac::dma0::RegisterBlock {}
// SAFETY: as above.
unsafe impl Registers for pac::usart0::RegisterBlock {}

/// A register block of its own, every register 0; it lives to the end of the test process.
pub fn block<B: Registers>() -> &'static B {
    // SAFETY: `Registers`: zeros are a valid value of every field.
    Box::leak(Box::new(unsafe { core::mem::zeroed::<B>() }))
}

/// The hardware's write: also into a register that is read-only for the drivers.
pub fn set<R: RegisterSpec>(register: &Reg<R>, value: R::Ux) {
    // SAFETY: the pointer is the register's own cell (`Reg` is a `VolatileCell`, so a shared
    // reference allows the write), in a block of `block`.
    unsafe { register.as_ptr().write_volatile(value) }
}
