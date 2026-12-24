//! The boot decision and the flash write.
//!
//! The app is valid when its record (last 16 bytes of the app region) holds a length and the CRC-32 of the flash
//! matches it. The write order makes a power cut at any point repairable: the record page is erased first, the record
//! is written last (its magic last of all), the update flag is cleared after that (one word programmed, no erase). A cut before the record leaves an
//! app that is not valid, and that alone starts the update again from the file, with or without the flag.

use crate::layout::{APP_BASE, APP_MAX, PAGE, RECORD, RECORD_PAGE, STATUS_PAGE};
use crate::package::{self, Package, Refused};
use crate::{Chip, FlashFault, ReadOnly, Source, crc, u32_at, vendor_package};
use fat::Cursor;
use settings::crash_count::RESCUE_AT;
use settings::upgrade_record as status;

const MAGIC: u32 = u32::from_le_bytes(*b"ReOW");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// Nothing was erased.
    Refused(Refused),
    /// The write failed twice; the app is not valid.
    Write,
}

/// Length and CRC of the app if the flash holds exactly that image.
pub fn valid_app(chip: &mut impl Chip) -> Option<(u32, u32)> {
    let [magic, len, stored] = [0, 4, 8].map(|field| chip.word(RECORD + field));
    if magic != MAGIC || !(8..=APP_MAX).contains(&len) {
        return None;
    }
    package::check_vectors(chip.word(APP_BASE), chip.word(APP_BASE + 4), len).ok()?;
    chip.kick();
    (crc::of_flash(chip, APP_BASE, len) == stored).then_some((len, stored))
}

/// One boot. `restarts` = restarts by the watchdog in a row, this start included. Some = jump to the
/// app, with the count to keep; None = no app to start: it is not valid or crashes at every start.
/// `disk` is opened only when there is something to do.
pub fn boot<S: Source>(
    chip: &mut impl Chip,
    restarts: u32,
    disk: impl FnOnce() -> Option<S>,
    buf: &mut [u8],
) -> Option<u32> {
    let app = valid_app(chip);
    let same_app = (app.is_some() && restarts < RESCUE_AT).then_some(restarts);
    if app.is_some() && status::state(|index| status_word(chip, index)) != status::Flag::Armed {
        return same_app;
    }
    let Some(source) = disk() else { return same_app };
    match update(chip, &mut ReadOnly(source), buf) {
        // the row ends only with another app: a flag that cannot be cleared must not hide a crash
        Ok(()) if app.map(|(_, crc)| crc) != Some(chip.word(RECORD + 8)) => Some(0),
        Ok(()) | Err(Failure::Refused(_)) => same_app,
        Err(Failure::Write) => None,
    }
}

/// Check the package and bring the app to it. The flag is cleared only at the end, with the app read back.
pub fn update(
    chip: &mut impl Chip,
    disk: &mut ReadOnly<impl Source>,
    buf: &mut [u8],
) -> Result<(), Failure> {
    let package = package::check(chip, disk, buf).map_err(Failure::Refused)?;
    // Equal already: the last update was cut between the record and the flag.
    if valid_app(chip) != Some((package.len, package.crc)) {
        let first = write(chip, disk, &package, buf);
        if first.is_err() {
            write(chip, disk, &package, buf).map_err(|_| Failure::Write)?;
        }
    }
    // The app is good whatever happens to the flag: a flag that stays set repeats only the checks at the next boot.
    let _ = clear_flag(chip, buf);
    Ok(())
}

/// Rescue, after the host has written to the drive: true = flash the package on it.
///
/// A host also writes when it only mounts the drive, so a package that was there before or is
/// installed already is left alone; without a valid app any good package is taken. `seen` is the
/// good package of the last look; the first look is before the host gets the drive.
pub fn host_brought_package(
    chip: &mut impl Chip,
    disk: &mut ReadOnly<impl Source>,
    seen: &mut Option<Package>,
    buf: &mut [u8],
) -> bool {
    let before = core::mem::replace(seen, package::check(chip, disk, buf).ok());
    let Some(package) = *seen else { return false };
    match valid_app(chip) {
        Some(app) => before != *seen && app != (package.len, package.crc),
        None => true,
    }
}

/// Set the update flag for the next start; for a program that runs as the app.
pub fn arm(chip: &mut impl Chip, buf: &mut [u8]) -> Result<(), FlashFault> {
    let mut source = status::PageSource::Flash;
    for _ in 0..3 {
        if status::holds(status::Wanted::Armed, |index| status_word(chip, index)) {
            break;
        }
        let step =
            status::plan(buf, source, status::Wanted::Armed, |index| status_word(chip, index))
                .map_err(|_| FlashFault)?;
        let rewrite = step == status::Plan::Rewrite;
        source = if rewrite { status::PageSource::Kept } else { status::PageSource::Flash };
        if rewrite {
            // judged by what the page holds then; `buf` keeps the content for the next round
            let _ = vendor_package::write_status(chip, &|word| u32_at(buf, word as usize * 4));
        }
        for &(index, value) in step.writes() {
            let _ = chip.program(STATUS_PAGE + index as u32 * 4, value);
        }
    }
    if status::holds(status::Wanted::Armed, |index| status_word(chip, index)) {
        Ok(())
    } else {
        Err(FlashFault)
    }
}

fn write(
    chip: &mut impl Chip,
    disk: &mut ReadOnly<impl Source>,
    package: &Package,
    buf: &mut [u8],
) -> Result<(), FlashFault> {
    let buf = &mut buf[..PAGE as usize];
    chip.erase(RECORD_PAGE)?;
    let (mut at, mut cursor) = (0, Cursor::default());
    while at < package.len {
        let count = package.read(disk, at, buf, &mut cursor).map_err(|_| FlashFault)?;
        buf[count..].fill(0xFF);
        if APP_BASE + at != RECORD_PAGE {
            chip.erase(APP_BASE + at)?;
        }
        program(chip, APP_BASE + at, &buf[..count.next_multiple_of(4)])?;
        at += PAGE;
    }
    if crc::of_flash(chip, APP_BASE, package.len) != package.crc {
        return Err(FlashFault);
    }
    chip.program(RECORD + 4, package.len)?;
    chip.program(RECORD + 8, package.crc)?;
    chip.program(RECORD, MAGIC)?;
    match valid_app(chip) {
        Some(_) => Ok(()),
        None => Err(FlashFault),
    }
}

/// `bytes` into erased flash; erased words are skipped.
fn program(chip: &mut impl Chip, address: u32, bytes: &[u8]) -> Result<(), FlashFault> {
    chip.kick();
    for at in (0..bytes.len()).step_by(4) {
        let word = u32_at(bytes, at);
        if word != u32::MAX {
            chip.program(address + at as u32, word)?;
        }
    }
    Ok(())
}

/// Word `index` of the status page.
fn status_word(chip: &impl Chip, index: usize) -> u32 {
    chip.word(STATUS_PAGE + index as u32 * 4)
}

/// Disarm the status page record by programming its disarm word(s); no erase, words 0 to 3 untouched. A record that
/// is not armed or holds an unknown flag is left alone. A word that failed counts as written once it is not erased
/// (settings upgrade_record), so the second round plans behind it.
fn clear_flag(chip: &mut impl Chip, buf: &mut [u8]) -> Result<(), FlashFault> {
    for _ in 0..2 {
        let Ok(step @ status::Plan::Append { .. }) =
            status::plan(buf, status::PageSource::Flash, status::Wanted::Idle, |index| {
                status_word(chip, index)
            })
        else {
            return Ok(());
        };
        for &(index, value) in step.writes() {
            if chip.program(STATUS_PAGE + index as u32 * 4, value).is_err() {
                break;
            }
        }
    }
    if status::holds(status::Wanted::Idle, |index| status_word(chip, index)) {
        Ok(())
    } else {
        Err(FlashFault)
    }
}
