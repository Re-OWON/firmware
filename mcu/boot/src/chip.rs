//! `boot::Chip` on the GD32F303: FMC page erase / word program (the sequence of the app's status_page.rs), CRC unit,
//! watchdog.

use crate::clock::Clock;
#[cfg(feature = "install")]
use boot::layout::installer_writable as writable;
#[cfg(feature = "restore")]
use boot::layout::restorer_writable as writable;
#[cfg(not(feature = "swap"))]
use boot::layout::writable;
use boot::{Chip, FlashFault};
use gd32f3::gd32f303 as pac;

/// Flash busy timeout: 500 ms at 120 MHz, far above the page erase maximum.
/// HYPOTHESIS: the page erase maximum is ~100 ms; an erase measured above that would show it wrong.
const BUSY_TIMEOUT_CYCLES: u32 = 60_000_000;
const UNLOCK: [u32; 2] = [0x4567_0123, 0xCDEF_89AB];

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
        if self.fmc.ctl0.read().lk().bit_is_set() {
            for key in UNLOCK {
                // SAFETY: the documented key sequence.
                self.fmc.key.write(|w| unsafe { w.key().bits(key) });
            }
        }
        self.clear_flags();
    }

    /// END / PGERR / WPERR are write-1-to-clear.
    fn clear_flags(&self) {
        self.fmc.stat0.write(|w| w.end().set_bit().pgerr().set_bit().wperr().set_bit());
    }

    /// Wait for the operation, lock again, report its result.
    fn finish(&self) -> Result<(), FlashFault> {
        let start = self.clock.now_cycles();
        let mut stat = self.fmc.stat0.read();
        while stat.busy().bit_is_set()
            && self.clock.now_cycles().wrapping_sub(start) < BUSY_TIMEOUT_CYCLES
        {
            stat = self.fmc.stat0.read();
        }
        self.fmc.ctl0.modify(|_, w| w.per().clear_bit().pg().clear_bit().lk().set_bit());
        if stat.busy().bit_is_set() || stat.pgerr().bit_is_set() || stat.wperr().bit_is_set() {
            return Err(FlashFault);
        }
        Ok(())
    }
}

impl Chip for Hardware {
    fn word(&self, address: u32) -> u32 {
        // SAFETY: callers read the internal flash only: mapped, word aligned.
        unsafe { core::ptr::read_volatile(address as *const u32) }
    }

    fn erase(&mut self, page: u32) -> Result<(), FlashFault> {
        if !writable(page) {
            return Err(FlashFault);
        }
        self.kick();
        self.unlock();
        self.fmc.ctl0.modify(|_, w| w.per().set_bit());
        // SAFETY: a page address inside the range checked above.
        self.fmc.addr0.write(|w| unsafe { w.addr().bits(page) });
        self.fmc.ctl0.modify(|_, w| w.start().set_bit());
        self.finish()
    }

    fn program(&mut self, address: u32, word: u32) -> Result<(), FlashFault> {
        if !writable(address) {
            return Err(FlashFault);
        }
        self.unlock();
        self.fmc.ctl0.modify(|_, w| w.pg().set_bit());
        // SAFETY: an aligned word inside the range checked above, FMC in program mode.
        unsafe { core::ptr::write_volatile(address as *mut u32, word) };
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

    /// Eight words per pass; the time of this loop is the boot-time budget (tests.rs, boot time clause).
    /// Hand-written because the budget needs it, in the model of that test (computed, not
    /// measured): 54 cycles per 8 words = 6.75 per word. A one-word loop (ldr 2, rbit 1, str 4
    /// waiting for the CRC unit, cmp 1, taken branch 3) takes 11 per word: the longest image
    /// (APP_MAX, 121852 words) then needs 168 ms at the 8 MHz of a failed crystal, above the
    /// 150 ms bound; this loop needs 103 ms.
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
