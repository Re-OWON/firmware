//! FMC steps of the internal flash: unlock, page erase, word program, lock. The caller owns the
//! sequence, the wait for `busy` and above all the range: `start_erase` and `program` take any
//! address, so only the two owners of a checked range call them (the app's status page module and
//! the bootloader's chip module; a source check refuses any other user). Never mass erase, never
//! option bytes.

use gd32f3::gd32f303 as pac;

/// 1 s, above the longest page erase (800 ms, GD32F303xx data sheet Rev 2.0, table 4-22; a word
/// program is shorter). 15 s on the 8 MHz of a failed crystal, still inside the 19 s watchdog.
pub const BUSY_TIMEOUT_CYCLES: u32 = crate::clock::SYSCLK_HZ;
const UNLOCK: [u32; 2] = [0x4567_0123, 0xCDEF_89AB];

pub struct Fmc<'a>(pub &'a pac::fmc::RegisterBlock);

impl Fmc<'_> {
    /// The key sequence, if the controller is locked. A refused sequence leaves it `locked`.
    #[inline(always)]
    pub fn unlock(&self) {
        if self.locked() {
            for key in UNLOCK {
                // SAFETY: the documented key sequence.
                self.0.key.write(|w| unsafe { w.key().bits(key) });
            }
        }
    }

    #[inline(always)]
    pub fn locked(&self) -> bool {
        self.0.ctl0.read().lk().bit_is_set()
    }

    #[inline(always)]
    pub fn lock(&self) {
        self.0.ctl0.modify(|_, w| w.lk().set_bit());
    }

    /// END / PGERR / WPERR are write-1-to-clear.
    #[inline(always)]
    pub fn clear_flags(&self) {
        self.0.stat0.write(|w| w.end().set_bit().pgerr().set_bit().wperr().set_bit());
    }

    #[inline(always)]
    pub fn status(&self) -> Status {
        Status(self.0.stat0.read())
    }

    /// Starts the erase of the page at `page`.
    #[inline(always)]
    pub fn start_erase(&self, page: u32) {
        self.0.ctl0.modify(|_, w| w.per().set_bit());
        // SAFETY: the caller checked the page (module header).
        self.0.addr0.write(|w| unsafe { w.addr().bits(page) });
        self.0.ctl0.modify(|_, w| w.start().set_bit());
    }

    #[inline(always)]
    pub fn end_erase(&self) {
        self.0.ctl0.modify(|_, w| w.per().clear_bit());
    }

    /// Program mode on: `program` may follow, once per word.
    #[inline(always)]
    pub fn begin_program(&self) {
        self.0.ctl0.modify(|_, w| w.pg().set_bit());
    }

    /// Starts the program of one erased, aligned word.
    ///
    /// # Safety
    /// Program mode is on, and `address` is a word of flash that the caller may change: no code
    /// and no constant of the running program.
    #[inline(always)]
    pub unsafe fn program(&self, address: u32, word: u32) {
        // SAFETY: the caller's contract above.
        unsafe { core::ptr::write_volatile(address as *mut u32, word) };
    }

    #[inline(always)]
    pub fn end_program(&self) {
        self.0.ctl0.modify(|_, w| w.pg().clear_bit());
    }

    /// Erase and program mode off and locked, in one write.
    #[inline(always)]
    pub fn close(&self) {
        self.0.ctl0.modify(|_, w| w.per().clear_bit().pg().clear_bit().lk().set_bit());
    }
}

/// STAT0 as read once.
pub struct Status(pac::fmc::stat0::R);

impl Status {
    #[inline(always)]
    pub fn busy(&self) -> bool {
        self.0.busy().bit_is_set()
    }

    /// Program error or write protection.
    #[inline(always)]
    pub fn failed(&self) -> bool {
        self.0.pgerr().bit_is_set() || self.0.wperr().bit_is_set()
    }
}
