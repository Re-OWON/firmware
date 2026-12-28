//! `boot::Chip` on the GD32F303: CRC unit and watchdog; the internal flash is only read.

use crate::clock::Clock;
use boot::Chip;
use gd32f3::gd32f303 as pac;

pub struct Hardware {
    crc: pac::CRC,
    clock: Clock,
}

impl Hardware {
    pub fn new(crc: pac::CRC, rcu: &pac::RCU, clock: Clock) -> Self {
        rcu.ahben.modify(|_, w| w.crcen().set_bit());
        Hardware { crc, clock }
    }
}

impl Chip for Hardware {
    fn word(&self, address: u32) -> u32 {
        // SAFETY: a `readable` address, by the contract of the trait: the chip of the host tests
        // refuses any other.
        unsafe { core::ptr::read_volatile(address as *const u32) }
    }

    fn crc_reset(&mut self) {
        self.crc.ctl.write(|w| w.rst().set_bit());
    }

    fn crc_word(&mut self, word: u32) {
        // SAFETY: any word is valid input.
        self.crc.data.write(|w| unsafe { w.bits(word) });
    }

    fn crc_state(&self) -> u32 {
        self.crc.data.read().bits()
    }

    fn kick(&mut self) {
        self.clock.kick();
    }
}
