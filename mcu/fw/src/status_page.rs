//! The upgrade record on the status page (`STATUS_PAGE`): the arm / disarm log and the words 0 to 3
//! (CRC and gate words, never rewritten; layout: settings upgrade_record). Arm and disarm program
//! one erased word each; only a full log is erased and rewritten. When the record reads armed, the
//! own bootloader flashes `1:/REOWON.UPP` at the next boot, then disarms it; the updated app
//! deletes the file.
//! This module is the ONLY internal-flash (FMC) writer of the firmware (guard in the SWD app flash
//! script, toolchain/flash/): one page, one address range, word program + page erase of that page.
//! Never mass erase, never option bytes, never any other page (project flash safety rule).

use gd32f3::gd32f303 as pac;

pub const STATUS_PAGE: u32 = 0x0807_D000;
pub use settings::upgrade_record::{PAGE_BYTES, PAGE_WORDS};
/// The page of this module ends at or below the master calibration record (fpgamap fe.rs
/// MASTER_ADDR = the start of the calibration pages, tied to mcu/boot layout.rs CALIBRATION and
/// the flash map table in toolchain/flash (flashmap) by the flash map test); no write of this
/// module can reach them.
const _: () = assert!(STATUS_PAGE as usize + PAGE_BYTES <= fpgamap::fe::MASTER_ADDR as usize);
pub use settings::upgrade_record::Flag;
use settings::upgrade_record::Plan;

const FMC_UNLOCK_KEY_1: u32 = 0x4567_0123;
const FMC_UNLOCK_KEY_2: u32 = 0xCDEF_89AB;
/// 500 ms in DWT cycles, above the page erase and word program maxima.
/// HYPOTHESIS: the page erase maximum is about 100 ms; the data sheet figure would prove it.
const BUSY_TIMEOUT_CYCLES: u32 = crate::clock::SYSCLK_HZ / 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusError {
    /// Empty log and word 2 is not 0, 1 or erased: unknown bootloader state, refused (nothing written).
    UnknownFlag(u32),
    /// FMC reported a program or write-protect error.
    Program,
    /// The FMC stayed locked after both unlock keys; nothing was written.
    Locked,
    /// The page read back differs from the RAM copy after the write (after one retry).
    Verify,
    /// STAT0 BUSY still set after `BUSY_TIMEOUT_CYCLES` (FMC stuck; LK was set again before returning).
    Timeout,
}

/// FWHOST host double (console_cmd/host_harness.rs; the host has no internal flash): the page of this thread, erased
/// until `load`. `append` programs it; a page erase has no double.
#[cfg(test)]
pub(crate) mod host {
    use std::cell::RefCell;
    std::thread_local!(pub(super) static PAGE: RefCell<[u32; super::PAGE_WORDS]> = const { RefCell::new([u32::MAX; super::PAGE_WORDS]) });

    pub(crate) fn load(words: &[u32]) {
        PAGE.with_borrow_mut(|page| {
            page.fill(u32::MAX);
            page[..words.len()].copy_from_slice(words);
        });
    }
}

#[cfg(test)]
pub fn word(index: usize) -> u32 {
    host::PAGE.with_borrow(|page| page[index])
}

/// Word `index` of the status page (direct flash read).
#[cfg(not(test))]
pub fn word(index: usize) -> u32 {
    if index >= PAGE_WORDS {
        return u32::MAX; // outside the page: reads as erased
    }
    // SAFETY: STATUS_PAGE is a mapped, aligned flash page of PAGE_WORDS words; `index` is checked above; read-only volatile load.
    unsafe { core::ptr::read_volatile((STATUS_PAGE as *const u32).add(index)) }
}

/// The own bootloader's app record (mcu/boot layout.rs RECORD, the last 16 bytes before the status
/// page): magic "ReOW", length and CRC-32 of the flashed image. Without a record the words read
/// erased.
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

/// The flag the record holds (settings upgrade_record `state`).
pub fn flag() -> Flag {
    settings::upgrade_record::state(word)
}

/// What the console `FLAG` reply shows first: word 2 of a page without log, else 1 / 0.
pub fn reported_word() -> u32 {
    settings::upgrade_record::reported_word(word)
}

/// Set the record to armed or disarmed, every other word kept. The RAM copy of a rewrite (full log) is the first
/// PAGE_BYTES of the MSC block lent by `Disk::lend_keep`; `held` = the block still holds the copy of a failed rewrite
/// (the flash page may be erased: the copy stays the source). Returns the result and the new `held` (true after a
/// failed rewrite: the Disk keeps the block, SCSI answers no medium). `kick` = watchdog kick.
pub fn set_update_flag(
    block: &mut [u8],
    held: bool,
    armed: bool,
    kick: &mut dyn FnMut(),
) -> (Result<(), StatusError>, bool) {
    let page = &mut block[..PAGE_BYTES];
    match settings::upgrade_record::plan(page, held, armed, word) {
        Err(flag) => (Err(StatusError::UnknownFlag(flag)), held),
        Ok(Plan::Done) => (Ok(()), false),
        Ok(first @ Plan::Append { .. }) => {
            // A word cut during its program counts as written (settings upgrade_record), so the retry plans again
            // from the flash and continues behind it.
            let mut result = append(first.writes(), kick);
            if result.is_err() {
                result = match settings::upgrade_record::plan(page, false, armed, word) {
                    Ok(second @ Plan::Append { .. }) => append(second.writes(), kick),
                    Ok(Plan::Done) => Ok(()),
                    _ => result,
                };
            }
            if result.is_ok() && !settings::upgrade_record::holds(armed, word) {
                result = Err(StatusError::Verify);
            }
            (result, false)
        }
        Ok(Plan::Rewrite) => {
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

/// Unlock the FMC with the BUSY wait before it; Err = the FMC stayed busy or locked (LK is set again then).
fn open(fmc: &pac::fmc::RegisterBlock, kick: &mut dyn FnMut()) -> Result<(), StatusError> {
    kick();
    if wait_idle(fmc, kick).is_err() {
        lock(fmc);
        return Err(StatusError::Timeout);
    }
    unlock(fmc);
    // a failed unlock leaves LK set; never touch the flash then.
    if fmc.ctl0.read().lk().bit_is_set() {
        return Err(StatusError::Locked);
    }
    clear_flags(fmc);
    Ok(())
}

/// Program one word of the status page (PG set by the caller).
fn program_word(
    fmc: &pac::fmc::RegisterBlock,
    index: usize,
    value: u32,
    kick: &mut dyn FnMut(),
) -> Result<(), StatusError> {
    // SAFETY: STATUS_PAGE + index word is inside the status page (index < PAGE_WORDS from the plan or the copy); the FMC is unlocked and in programming mode (PG set), one aligned word per store.
    unsafe { core::ptr::write_volatile((STATUS_PAGE as *mut u32).add(index), value) };
    if wait_idle(fmc, kick).is_err() {
        return Err(StatusError::Timeout);
    }
    if check_errors(fmc) { Ok(()) } else { Err(StatusError::Program) }
}

/// Host double: a program only clears bits.
#[cfg(test)]
fn append(writes: &[(usize, u32)], _kick: &mut dyn FnMut()) -> Result<(), StatusError> {
    host::PAGE
        .with_borrow_mut(|page| writes.iter().for_each(|&(index, value)| page[index] &= value));
    Ok(())
}

/// Program the planned log words (each erased) and lock again.
#[cfg(not(test))]
#[cfg_attr(target_os = "none", optimize(size))] // cold, fw crate at "s" (the hot path keeps s)
fn append(writes: &[(usize, u32)], kick: &mut dyn FnMut()) -> Result<(), StatusError> {
    // SAFETY: the FMC register block is a fixed peripheral address; every access below goes through its volatile register API.
    let fmc = unsafe { &*pac::FMC::ptr() };
    open(fmc, kick)?;
    fmc.ctl0.modify(|_, w| w.pg().set_bit());
    let mut result = Ok(());
    for &(index, value) in writes {
        result = program_word(fmc, index, value, kick);
        if result.is_err() {
            break;
        }
    }
    fmc.ctl0.modify(|_, w| w.pg().clear_bit());
    lock(fmc);
    result?;
    if writes.iter().any(|&(index, value)| word(index) != value) {
        return Err(StatusError::Verify);
    }
    Ok(())
}

/// Erase the status page and program the image `copy` (a full log: words 0 to 3 only).
#[cfg_attr(target_os = "none", optimize(size))] // cold, fw crate at "s" (the hot path keeps s)
fn write_page(copy: &[u8], kick: &mut dyn FnMut()) -> Result<(), StatusError> {
    // SAFETY: the FMC register block is a fixed peripheral address; every access below goes through its volatile register API.
    let fmc = unsafe { &*pac::FMC::ptr() };
    open(fmc, kick)?;
    // Page erase of STATUS_PAGE only.
    fmc.ctl0.modify(|_, w| w.per().set_bit());
    // SAFETY: STATUS_PAGE is a valid page-aligned flash address for the ADDR0 erase target (erase only runs after unlock + clear_flags).
    fmc.addr0.write(|w| unsafe { w.addr().bits(STATUS_PAGE) });
    fmc.ctl0.modify(|_, w| w.start().set_bit());
    let mut result = if wait_idle(fmc, kick).is_err() { Err(StatusError::Timeout) } else { Ok(()) };
    fmc.ctl0.modify(|_, w| w.per().clear_bit());
    if result.is_ok() && !check_errors(fmc) {
        result = Err(StatusError::Program);
    }
    // Word program; erased words (0xFFFFFFFF) are skipped.
    if result.is_ok() {
        fmc.ctl0.modify(|_, w| w.pg().set_bit());
        for index in 0..PAGE_WORDS {
            let value = settings::upgrade_record::word(copy, index);
            if value == 0xFFFF_FFFF {
                continue;
            }
            result = program_word(fmc, index, value, kick);
            if result.is_err() {
                break;
            }
        }
        fmc.ctl0.modify(|_, w| w.pg().clear_bit());
    }
    // Lock again (LK = 1) whatever happened (also on a BUSY timeout).
    lock(fmc);
    result?;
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
