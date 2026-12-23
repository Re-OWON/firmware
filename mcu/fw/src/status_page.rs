//! Status page 0x0807D000 = the upgrade record, in the layout of the stock bootloader: word 0 = stored app CRC (stock only;
//! the own bootloader keeps its record at the end of the app region), word 2 = `updata_flag` (1 = on the next boot the own
//! bootloader flashes `1:/REOWON.UPP` and then clears the flag; the updated app deletes the file), word 3 = model/hw gate
//! field. The rest of the 2 KB page is kept byte for byte.
//! This module is the ONLY internal-flash (FMC) writer of the firmware (guard in the SWD app flash script, toolchain/flash/): one page, one address,
//! page erase + word program only. Never mass erase, never option bytes, never any other page (project flash safety rule).
//! The RMW is the one tested on the stock bootloader in an emulation of the stock bootloader (armed -> flasher -> flag back to 0;
//! armed with the file missing -> error blink, flag back to 0, app starts).

use gd32f3::gd32f303 as pac;

pub const STATUS_PAGE: u32 = 0x0807_D000;
pub use settings::upgrade_record::{PAGE_BYTES, PAGE_WORDS};
use settings::upgrade_record::Plan;

const FMC_UNLOCK_KEY_1: u32 = 0x4567_0123;
const FMC_UNLOCK_KEY_2: u32 = 0xCDEF_89AB;
/// 500 ms at 120 MHz (DWT cycles): far above the GD32F303 page erase maximum (datasheet class, HYPOTHESIS: ~100 ms) and the word program maximum.
const BUSY_TIMEOUT_CYCLES: u32 = 60_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusError {
    /// word 2 is not 0, 1 or erased: unknown bootloader state, refused (nothing written).
    UnknownFlag(u32),
    /// FMC reported a program or write-protect error.
    Program,
    /// The page read back differs from the RAM copy after the write (after one retry).
    Verify,
    /// STAT0 BUSY still set after `BUSY_TIMEOUT_CYCLES` (FMC stuck; LK was set again before returning).
    Timeout,
}

/// FWHOST host double (console_cmd/host_harness.rs; the host has no internal flash): the page reads erased, so
/// `updata_flag` reads as settings upgrade_record `FLAG_ERASED` (Flag::Idle, the timers poll's `upgrade_sync`). The
/// writer (`set_update_flag`) is reached only by console ARM / DISARM and the Upgrade menu, neither run in the harness.
#[cfg(test)]
pub fn word(index: usize) -> u32 {
    assert!(index < PAGE_WORDS);
    u32::MAX
}

/// Word `index` of the status page (direct flash read).
#[cfg(not(test))]
pub fn word(index: usize) -> u32 {
    assert!(index < PAGE_WORDS);
    // SAFETY: STATUS_PAGE is a mapped, aligned flash page of PAGE_WORDS words; `index` is asserted in range; read-only volatile load.
    unsafe { core::ptr::read_volatile((STATUS_PAGE as *const u32).add(index)) }
}

/// The own bootloader's app record (mcu/boot layout.rs RECORD, the last 16 bytes before the status page): magic "ReOW",
/// length and CRC-32 of the flashed image. The stock bootloader writes none (the words read erased).
const APP_RECORD: u32 = STATUS_PAGE - 16;
const APP_RECORD_MAGIC: u32 = u32::from_le_bytes(*b"ReOW");

/// FWHOST host double: no internal flash, no record.
#[cfg(test)]
pub fn app_record() -> Option<(u32, u32)> {
    None
}

/// (length, CRC-32) of the flashed image if the own bootloader's record is there (files::package::retire compares it
/// with the update package).
#[cfg(not(test))]
pub fn app_record() -> Option<(u32, u32)> {
    let word = |at: u32| {
        // SAFETY: APP_RECORD..+12 lies inside the mapped internal flash; aligned read-only volatile loads.
        unsafe { core::ptr::read_volatile((APP_RECORD + at) as *const u32) }
    };
    (word(0) == APP_RECORD_MAGIC).then(|| (word(4), word(8)))
}

/// Set `updata_flag` (word 2) to 1 (`armed`) or 0, keeping every other byte. The RAM copy is the first
/// PAGE_BYTES of the MSC block lent by `Disk::lend_keep`; `held` = the block still holds the copy of a failed write (the
/// flash page may be damaged: the copy stays the source). Returns the result and the new `held`
/// (true after a failed write: the Disk keeps the block, SCSI answers no medium). `kick` = watchdog kick.
pub fn set_update_flag(block: &mut [u8], held: bool, armed: bool, kick: &mut dyn FnMut()) -> (Result<(), StatusError>, bool) {
    let page = &mut block[..PAGE_BYTES];
    match settings::upgrade_record::plan(page, held, armed, word) {
        Err(flag) => (Err(StatusError::UnknownFlag(flag)), held),
        Ok(Plan::Done) => (Ok(()), false),
        Ok(Plan::Write) => {
            // One retry from the RAM copy (an interrupted erase/program leaves the page partly written).
            let mut result = write_page(page, kick);
            if result.is_err() {
                result = write_page(page, kick);
            }
            let held = result.is_err();
            (result, held)
        }
    }
}

#[cfg_attr(target_os = "none", optimize(size))] // cold, fw crate at "s" (the hot path keeps s)
fn write_page(copy: &[u8], kick: &mut dyn FnMut()) -> Result<(), StatusError> {
    // SAFETY: the FMC register block is a fixed peripheral address; every access below goes through its volatile register API.
    let fmc = unsafe { &*pac::FMC::ptr() };
    kick();
    if wait_idle(fmc, kick).is_err() {
        lock(fmc);
        return Err(StatusError::Timeout);
    }
    unlock(fmc);
    // a failed unlock leaves LK set; never touch the flash then.
    if fmc.ctl0.read().lk().bit_is_set() {
        return Err(StatusError::Program);
    }
    clear_flags(fmc);
    // Page erase of STATUS_PAGE only.
    fmc.ctl0.modify(|_, w| w.per().set_bit());
    // SAFETY: STATUS_PAGE is a valid page-aligned flash address for the ADDR0 erase target (erase only runs after unlock + clear_flags).
    fmc.addr0.write(|w| unsafe { w.addr().bits(STATUS_PAGE) });
    fmc.ctl0.modify(|_, w| w.start().set_bit());
    let mut timed_out = wait_idle(fmc, kick).is_err();
    fmc.ctl0.modify(|_, w| w.per().clear_bit());
    let mut ok = !timed_out && check_errors(fmc);
    // Word program; erased words (0xFFFFFFFF) are skipped.
    if ok {
        fmc.ctl0.modify(|_, w| w.pg().set_bit());
        for index in 0..PAGE_WORDS {
            let value = settings::upgrade_record::word(copy, index);
            if value == 0xFFFF_FFFF {
                continue;
            }
            // SAFETY: STATUS_PAGE + index word is inside the erased page; the FMC is unlocked and in programming mode (PG set), one aligned word per store.
            unsafe { core::ptr::write_volatile((STATUS_PAGE as *mut u32).add(index), value) };
            timed_out = wait_idle(fmc, kick).is_err();
            if timed_out || !check_errors(fmc) {
                ok = false;
                break;
            }
        }
        fmc.ctl0.modify(|_, w| w.pg().clear_bit());
    }
    // Lock again (LK = 1) whatever happened (also on a BUSY timeout).
    lock(fmc);
    if timed_out {
        return Err(StatusError::Timeout);
    }
    if !ok {
        return Err(StatusError::Program);
    }
    if (0..PAGE_WORDS).any(|index| word(index) != settings::upgrade_record::word(copy, index)) {
        return Err(StatusError::Verify);
    }
    Ok(())
}

fn unlock(fmc: &pac::fmc::RegisterBlock) {
    if fmc.ctl0.read().lk().bit_is_set() {
        // SAFETY: FMC key register: the documented two-word unlock sequence; the bit pattern is the key, any value is a valid register write.
        fmc.key.write(|w| unsafe { w.key().bits(FMC_UNLOCK_KEY_1) });
        // SAFETY: second key word of the same sequence.
        fmc.key.write(|w| unsafe { w.key().bits(FMC_UNLOCK_KEY_2) });
    }
}

/// STAT0 END / PGERR / WPERR are write-1-to-clear.
fn clear_flags(fmc: &pac::fmc::RegisterBlock) {
    fmc.stat0.write(|w| w.end().set_bit().pgerr().set_bit().wperr().set_bit());
}

fn check_errors(fmc: &pac::fmc::RegisterBlock) -> bool {
    let stat = fmc.stat0.read();
    let ok = stat.pgerr().bit_is_clear() && stat.wperr().bit_is_clear();
    clear_flags(fmc);
    ok
}

fn lock(fmc: &pac::fmc::RegisterBlock) {
    fmc.ctl0.modify(|_, w| w.lk().set_bit());
}

/// Waits for STAT0 BUSY to clear; Err = still busy after `BUSY_TIMEOUT_CYCLES` (same DWT counter as `Clock::now_cycles`, which has no public constructor here).
fn wait_idle(fmc: &pac::fmc::RegisterBlock, kick: &mut dyn FnMut()) -> Result<(), StatusError> {
    let start = cortex_m::peripheral::DWT::cycle_count();
    while fmc.stat0.read().busy().bit_is_set() {
        if cortex_m::peripheral::DWT::cycle_count().wrapping_sub(start) > BUSY_TIMEOUT_CYCLES {
            return Err(StatusError::Timeout);
        }
        kick();
    }
    Ok(())
}
