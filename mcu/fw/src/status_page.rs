//! The upgrade record on the status page (`STATUS_PAGE`): the arm / disarm log and the words 0 to 3
//! (CRC and gate words, never rewritten; layout: settings upgrade_record). Arm and disarm program
//! one erased word each; only a full log is erased and rewritten. When the record reads armed, the
//! own bootloader flashes `1:/REOWON.UPP` at the next boot, then disarms it; the updated app
//! deletes the file.
//! This module is the ONLY internal-flash (FMC) writer of the firmware (guard in the SWD app flash
//! script, toolchain/flash/): one page, one address range, word program + page erase of that page.
//! Never mass erase, never option bytes, never any other page (project flash safety rule).

use drivers::fmc::{BUSY_TIMEOUT_CYCLES, Fmc};
use gd32f3::gd32f303 as pac;

pub const STATUS_PAGE: u32 = 0x0807_D000;
pub use settings::upgrade_record::{PAGE_BYTES, PAGE_WORDS};
/// The page of this module ends at or below the master calibration record (fpgamap fe.rs
/// MASTER_ADDR = the start of the calibration pages, tied to mcu/boot layout.rs CALIBRATION and
/// the flash map table in toolchain/flash (flashmap) by the flash map test); no write of this
/// module can reach them.
const _: () = assert!(STATUS_PAGE as usize + PAGE_BYTES <= scope_core::fe::MASTER_ADDR as usize);
pub use settings::upgrade_record::Flag;
use settings::upgrade_record::Plan;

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
    use settings::upgrade_record::{PageSource, Wanted, holds, plan};
    let page = &mut block[..PAGE_BYTES];
    let wanted = if armed { Wanted::Armed } else { Wanted::Idle };
    let source = if held { PageSource::Kept } else { PageSource::Flash };
    match plan(page, source, wanted, word) {
        Err(flag) => (Err(StatusError::UnknownFlag(flag)), held),
        Ok(Plan::Done) => (Ok(()), false),
        Ok(first @ Plan::Append { .. }) => {
            // A word cut during its program counts as written (settings upgrade_record), so the retry plans again
            // from the flash and continues behind it.
            let mut result = append(first.writes(), kick);
            if result.is_err() {
                result = match plan(page, PageSource::Flash, wanted, word) {
                    Ok(second @ Plan::Append { .. }) => append(second.writes(), kick),
                    Ok(Plan::Done) => Ok(()),
                    _ => result,
                };
            }
            if result.is_ok() && !holds(wanted, word) {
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

/// The FMC; this module is its one user in the app (module header).
fn fmc() -> Fmc<'static> {
    // SAFETY: a fixed peripheral address; `Fmc` accesses it through the volatile register API.
    Fmc(unsafe { &*pac::FMC::ptr() })
}

/// Unlock the FMC with the BUSY wait before it; Err = the FMC stayed busy or locked (LK is set again then).
fn open(fmc: &Fmc, kick: &mut dyn FnMut()) -> Result<(), StatusError> {
    kick();
    if wait_idle(fmc, kick).is_err() {
        fmc.lock();
        return Err(StatusError::Timeout);
    }
    fmc.unlock();
    // a failed unlock leaves LK set; never touch the flash then.
    if fmc.locked() {
        return Err(StatusError::Locked);
    }
    fmc.clear_flags();
    Ok(())
}

/// Erase the status page, that page only (the FMC unlocked by the caller).
fn erase_page(fmc: &Fmc, kick: &mut dyn FnMut()) -> Result<(), StatusError> {
    fmc.start_erase(STATUS_PAGE);
    let ended = wait_idle(fmc, kick);
    fmc.end_erase();
    ended?;
    if check_errors(fmc) { Ok(()) } else { Err(StatusError::Program) }
}

/// Program the (index, value) words up to the first error (the FMC unlocked by the caller).
fn program_words(
    fmc: &Fmc,
    mut words: impl Iterator<Item = (usize, u32)>,
    kick: &mut dyn FnMut(),
) -> Result<(), StatusError> {
    fmc.begin_program();
    let result = words.try_for_each(|(index, value)| program_word(fmc, index, value, kick));
    fmc.end_program();
    result
}

/// Program one word of the status page (program mode on by the caller).
fn program_word(
    fmc: &Fmc,
    index: usize,
    value: u32,
    kick: &mut dyn FnMut(),
) -> Result<(), StatusError> {
    // SAFETY: STATUS_PAGE + index word is inside the status page (index < PAGE_WORDS from the
    // plan or the copy); the FMC is unlocked and in program mode, one aligned word.
    unsafe { fmc.program(STATUS_PAGE + index as u32 * 4, value) };
    wait_idle(fmc, kick)?;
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
fn append(writes: &[(usize, u32)], kick: &mut dyn FnMut()) -> Result<(), StatusError> {
    let fmc = &fmc();
    open(fmc, kick)?;
    let result = program_words(fmc, writes.iter().copied(), kick);
    fmc.lock();
    result?;
    if writes.iter().any(|&(index, value)| word(index) != value) {
        return Err(StatusError::Verify);
    }
    Ok(())
}

/// Erase the status page and program the image `copy` (a full log: words 0 to 3 only).
fn write_page(copy: &[u8], kick: &mut dyn FnMut()) -> Result<(), StatusError> {
    let fmc = &fmc();
    open(fmc, kick)?;
    let result = erase_page(fmc, kick).and_then(|()| {
        // erased words are skipped
        let words = (0..PAGE_WORDS)
            .map(|index| (index, settings::upgrade_record::word(copy, index)))
            .filter(|&(_, value)| value != 0xFFFF_FFFF);
        program_words(fmc, words, kick)
    });
    // Lock again (LK = 1) whatever happened (also on a BUSY timeout).
    fmc.lock();
    result?;
    if (0..PAGE_WORDS).any(|index| word(index) != settings::upgrade_record::word(copy, index)) {
        return Err(StatusError::Verify);
    }
    Ok(())
}

/// No program error since the last `clear_flags`; clears the flags.
fn check_errors(fmc: &Fmc) -> bool {
    let ok = !fmc.status().failed();
    fmc.clear_flags();
    ok
}

/// Waits for STAT0 BUSY to clear; Err = still busy after `BUSY_TIMEOUT_CYCLES` (same DWT counter as `Clock::now_cycles`, which has no public constructor here).
fn wait_idle(fmc: &Fmc, kick: &mut dyn FnMut()) -> Result<(), StatusError> {
    let start = cortex_m::peripheral::DWT::cycle_count();
    while fmc.status().busy() {
        if cortex_m::peripheral::DWT::cycle_count().wrapping_sub(start) > BUSY_TIMEOUT_CYCLES {
            return Err(StatusError::Timeout);
        }
        kick();
    }
    Ok(())
}
