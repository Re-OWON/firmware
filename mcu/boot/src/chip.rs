//! `boot::Chip` on the GD32F303: page erase / word program of the internal flash, CRC unit,
//! watchdog.

use crate::clock::Clock;
#[cfg(feature = "install")]
use boot::layout::installer_writable as writable;
#[cfg(feature = "restore")]
use boot::layout::restorer_writable as writable;
#[cfg(not(feature = "swap"))]
use boot::layout::writable;
use boot::{Chip, FlashFault};
use drivers::fmc::{BUSY_TIMEOUT_CYCLES, Fmc};
use gd32f3::gd32f303 as pac;

pub struct Hardware {
    fmc: pac::FMC,
    crc: pac::CRC,
    clock: Clock,
}

impl Hardware {
    pub fn new(fmc: pac::FMC, crc: pac::CRC, rcu: &pac::RCU, clock: Clock) -> Self {
        rcu.ahben.modify(|_, w| w.crcen().set_bit());
        Hardware { fmc, crc, clock }
    }

    fn unlock(&self) {
        let fmc = Fmc(&self.fmc);
        fmc.unlock();
        fmc.clear_flags();
    }

    /// Wait for the operation, lock again, report its result.
    fn finish(&self) -> Result<(), FlashFault> {
        let fmc = Fmc(&self.fmc);
        let start = self.clock.now_cycles();
        let mut status = fmc.status();
        while status.busy() && self.clock.now_cycles().wrapping_sub(start) < BUSY_TIMEOUT_CYCLES {
            status = fmc.status();
        }
        fmc.close();
        if status.busy() || status.failed() {
            return Err(FlashFault);
        }
        Ok(())
    }
}

impl Chip for Hardware {
    fn word(&self, address: u32) -> u32 {
        // SAFETY: a `readable` address, by the contract of the trait: every chip of the host tests
        // refuses any other.
        unsafe { core::ptr::read_volatile(address as *const u32) }
    }

    fn erase(&mut self, page: u32) -> Result<(), FlashFault> {
        if !writable(page) {
            return Err(FlashFault);
        }
        self.kick();
        self.unlock();
        Fmc(&self.fmc).start_erase(page);
        self.finish()
    }

    fn program(&mut self, address: u32, word: u32) -> Result<(), FlashFault> {
        if !writable(address) {
            return Err(FlashFault);
        }
        self.unlock();
        let fmc = Fmc(&self.fmc);
        fmc.begin_program();
        // SAFETY: a word start inside the range, both checked by `writable` above, FMC in
        // program mode.
        unsafe { fmc.program(address, word) };
        self.finish()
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

    /// Eight words per pass; the time of this loop is the boot-time budget (tests.rs, boot time
    /// clause). Hand-written because the budget needs it, in the model of that test (computed, not
    /// measured): 54 cycles per 8 words = 6.75 per word. A one-word loop (ldr 2, rbit 1, str 4
    /// waiting for the CRC unit, cmp 1, taken branch 3) takes 11 per word: the longest image
    /// (APP_MAX, 121852 words) then needs 168 ms at the 8 MHz of a failed crystal, above the 150 ms
    /// bound; this loop needs 103 ms.
    #[inline(never)]
    fn crc_flash(&mut self, address: u32, words: u32) {
        let mut from = address;
        let end = address + words / 8 * 32;
        // SAFETY: reads mapped flash below the app end, writes the CRC data register.
        unsafe {
            core::arch::asm!(
                "b 3f",
                "2:",
                "ldmia {from}!, {{r3, r4, r5, r8}}",
                "rbit r3, r3",
                "rbit r4, r4",
                "rbit r5, r5",
                "rbit r8, r8",
                "str r3, [{data}]",
                "str r4, [{data}]",
                "str r5, [{data}]",
                "str r8, [{data}]",
                "ldmia {from}!, {{r3, r4, r5, r8}}",
                "rbit r3, r3",
                "rbit r4, r4",
                "rbit r5, r5",
                "rbit r8, r8",
                "str r3, [{data}]",
                "str r4, [{data}]",
                "str r5, [{data}]",
                "str r8, [{data}]",
                "3:",
                "cmp {from}, {end}",
                "blo 2b",
                from = inout(reg) from,
                end = in(reg) end,
                data = in(reg) self.crc.data.as_ptr(),
                out("r3") _, out("r4") _, out("r5") _, out("r8") _,
            );
        }
        for index in 0..words % 8 {
            let word = self.word(from + index * 4).reverse_bits();
            self.crc_word(word);
        }
    }

    fn kick(&mut self) {
        self.clock.kick();
    }
}
