//! The USBD block in the GD32F303 memory map: the one place of this crate with raw addresses.

use crate::{Hardware, PACKET_RAM_SIZE};

/// USBD register block and packet RAM (GD32F30x manual memory map).
const REGISTERS: usize = 0x4000_5C00;
const PACKET_RAM: usize = 0x4000_6000;

/// Clock bring-up and the start-up delay are chip-glue functions of the program.
pub struct Mmio {
    enable_clock: fn(),
    startup_delay: fn(),
}

impl Mmio {
    pub(crate) const fn new(enable_clock: fn(), startup_delay: fn()) -> Self {
        Mmio { enable_clock, startup_delay }
    }
}

impl Hardware for Mmio {
    fn read_register(&self, offset: usize) -> u16 {
        // SAFETY: volatile 32-bit access as the block requires. No program gets an `Mmio`, so every
        // offset is one of `registers`; an endpoint number of a request (7 bits at most) keeps
        // `endpoint_register` inside the 1 KB of the block, which holds no memory of the program.
        unsafe { ((REGISTERS + offset) as *const u32).read_volatile() as u16 }
    }

    fn write_register(&self, offset: usize, value: u16) {
        // SAFETY: as read_register.
        unsafe { ((REGISTERS + offset) as *mut u32).write_volatile(u32::from(value)) }
    }

    fn read_packet_ram(&self, address: usize) -> u16 {
        debug_assert!(address < PACKET_RAM_SIZE);
        // SAFETY: Word16x1: the half-word at local address a sits at PACKET_RAM + 2 * a. The
        // callers pass descriptor addresses and buffers cut from PACKET_RAM_SIZE.
        unsafe { ((PACKET_RAM + 2 * address) as *const u16).read_volatile() }
    }

    fn write_packet_ram(&self, address: usize, value: u16) {
        debug_assert!(address < PACKET_RAM_SIZE);
        // SAFETY: as read_packet_ram.
        unsafe { ((PACKET_RAM + 2 * address) as *mut u16).write_volatile(value) }
    }

    fn enable_clock(&self) {
        (self.enable_clock)();
    }

    fn startup_delay(&self) {
        (self.startup_delay)();
    }
}
