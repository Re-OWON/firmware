//! A vendor update file `1:/Scope.upp`: it is checked, and the original bootloader told to install it at the next start. The
//! way out of a refused installation, and the last step of the way back.
//!
//! The file is obfuscated: every byte is the plain one plus a key byte. Plain layout (little endian): CRC-32 of all
//! that follows, version, `UpgradePack` at 0x14, then a table of two sections {type, offset, length, CRC-32}: the FPGA,
//! then the app. The type of the app is 1; vendor files give the FPGA the same type.

use crate::crc::Crc;
use crate::layout::{ORIGINAL_APP_BASE, PAGE, STATUS_PAGE};
use crate::package::Refused;
use crate::update::Failure;
use crate::{Chip, FlashFault, ReadFault, ReadOnly, Source, swap, u32_at};
use fat::{Cursor, Entry, Volume};

const FILE_NAME: &str = "Scope.upp";
const KEY: [u8; 8] = [0x94, 0x94, 0x90, 0xA1, 0x91, 0x89, 0x91, 0x92];
const TITLE: &[u8] = b"UpgradePack";
const TITLE_AT: usize = 0x14;
const TABLE: usize = 0x20;
const SECTION: usize = 0x40;
const SECTIONS: usize = 2;
const TABLE_END: usize = TABLE + SECTIONS * SECTION;
const APP: u32 = 1;
/// The original bootloader writes an app of any length; a longer one would reach the status and calibration pages.
const APP_MAX: u32 = STATUS_PAGE - ORIGINAL_APP_BASE;
/// Status word that makes the original bootloader install the file.
const UPDATE_FLAG_WORD: u32 = 2;
const PAGE_WORDS: u32 = PAGE / 4;

/// A checked file: which one it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Package {
    file: Entry,
    /// The directory entry with its times: the same file copied once more is another one.
    entry: [u8; 32],
    crc: u32,
}

/// The whole file is read: the original bootloader clears its flag before it looks at the file, so a bad one would cost
/// the user another round. `buf` holds a multiple of 8 bytes, 0xA0 or more.
pub fn check(
    chip: &mut impl Chip,
    disk: &mut ReadOnly<impl Source>,
    buf: &mut [u8],
) -> Result<Package, Refused> {
    let volume = Volume::mount(disk).map_err(|_| Refused::NoFile)?;
    let file = match volume.lookup(disk, FILE_NAME) {
        Ok(Some(file)) if !file.is_dir() => file,
        _ => return Err(Refused::NoFile),
    };
    if file.size < TABLE_END as u32 {
        return Err(Refused::CutShort);
    }
    let mut entry = [0; 32];
    disk.0.read(file.at, &mut entry).map_err(|ReadFault| Refused::Read)?;
    let mut crc = Crc::start(chip);
    let mut stored = 0;
    let (mut at, mut cursor) = (0, Cursor::default());
    while at < file.size {
        chip.kick();
        let count = (file.size - at).min(buf.len() as u32) as usize;
        let part = &mut buf[..count];
        if volume.read_from(disk, &file, at, part, &mut cursor) != Ok(count) {
            return Err(Refused::Read);
        }
        for (byte, key) in part.iter_mut().zip(KEY.iter().cycle()) {
            *byte = byte.wrapping_sub(*key);
        }
        if at == 0 {
            check_head(part, file.size)?;
            stored = u32_at(part, 0);
            crc.feed(chip, &part[4..]);
        } else {
            crc.feed(chip, part);
        }
        at += count as u32;
    }
    if crc.finish(chip) != stored {
        return Err(Refused::AppCrc);
    }
    Ok(Package { file, entry, crc: stored })
}

fn check_head(plain: &[u8], file_len: u32) -> Result<(), Refused> {
    if !plain[TITLE_AT..].starts_with(TITLE) {
        return Err(Refused::Header(settings::update_file::HeaderError::NotUpdateFile));
    }
    // The original bootloader takes the app from the second slot; the first one, the FPGA, has the same type word in its files.
    let app = &plain[TABLE + SECTION..TABLE_END];
    if u32_at(app, 0) != APP {
        return Err(Refused::AppLength);
    }
    let (offset, len) = (u32_at(app, 4), u32_at(app, 8));
    if len == 0 || len > APP_MAX || offset.checked_add(len).is_none_or(|end| end > file_len) {
        return Err(Refused::AppLength);
    }
    Ok(())
}

/// After the host has written to the drive: true = it brought a good file and a bootloader is there to install it.
/// `seen` is the good file of the last look; the first look is before the host gets the drive.
pub fn host_brought_package(
    chip: &mut impl Chip,
    disk: &mut ReadOnly<impl Source>,
    seen: &mut Option<Package>,
    buf: &mut [u8],
) -> bool {
    let before = core::mem::replace(seen, check(chip, disk, buf).ok());
    seen.is_some() && before != *seen && swap::bootloader_starts(chip)
}

/// Check the file once more and set the update flag of the original bootloader.
pub fn update(
    chip: &mut impl Chip,
    disk: &mut ReadOnly<impl Source>,
    buf: &mut [u8],
) -> Result<(), Failure> {
    check(chip, disk, buf).map_err(Failure::Refused)?;
    arm(chip, buf).map_err(|_| Failure::Write)
}

/// The flag changes from 0 to 1, so the page is erased; its other words are kept. A power cut in between leaves the flag
/// clear: the next start is this program again.
#[expect(
    clippy::chunks_exact_to_as_chunks,
    reason = "the chunk size is the record layout of the data (words / pairs on the wire or in the arena); the slice loop is the form the size and stack measurements were taken with"
)]
fn arm(chip: &mut impl Chip, buf: &mut [u8]) -> Result<(), FlashFault> {
    let page = &mut buf[..PAGE as usize];
    for (word, bytes) in (0..).zip(page.chunks_exact_mut(4)) {
        bytes.copy_from_slice(&chip.word(STATUS_PAGE + word * 4).to_le_bytes());
    }
    write_armed(chip, page)
}

/// Bring the status page to the content `page` with the flag of the original bootloader set, the flag last.
pub(crate) fn write_armed(chip: &mut impl Chip, page: &mut [u8]) -> Result<(), FlashFault> {
    let address = |word: u32| STATUS_PAGE + word * 4;
    page[UPDATE_FLAG_WORD as usize * 4..][..4].copy_from_slice(&1u32.to_le_bytes());
    let wanted = |word: u32| u32_at(page, word as usize * 4);
    let holds =
        |chip: &_| (0..PAGE_WORDS).all(|word| Chip::word(chip, address(word)) == wanted(word));
    for _ in 0..3 {
        if holds(chip) {
            break;
        }
        let _ = write_status(chip, &wanted); // judged by what the page holds then
    }
    if holds(chip) { Ok(()) } else { Err(FlashFault) }
}

/// Erase and program the status page, the flag word last.
pub(crate) fn write_status(
    chip: &mut impl Chip,
    wanted: &impl Fn(u32) -> u32,
) -> Result<(), FlashFault> {
    chip.erase(STATUS_PAGE)?;
    let others = (0..PAGE_WORDS).filter(|&word| word != UPDATE_FLAG_WORD);
    for word in others.chain([UPDATE_FLAG_WORD]) {
        if wanted(word) != u32::MAX {
            chip.program(STATUS_PAGE + word * 4, wanted(word))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plain head of a file: the two sections as (type, offset, length).
    fn head(sections: [(u32, u32, u32); SECTIONS]) -> [u8; TABLE_END] {
        let mut plain = [0; TABLE_END];
        plain[TITLE_AT..][..TITLE.len()].copy_from_slice(TITLE);
        for (slot, (kind, offset, len)) in
            plain[TABLE..].as_chunks_mut::<SECTION>().0.iter_mut().zip(sections)
        {
            for (word, value) in slot.as_chunks_mut::<4>().0.iter_mut().zip([kind, offset, len]) {
                word.copy_from_slice(&value.to_le_bytes());
            }
        }
        plain
    }

    #[test]
    fn the_app_is_the_second_section_whatever_the_type_of_the_first() {
        let (fpga, app) = (742_437, 200_000);
        let size = 0xA0 + fpga + app;
        for fpga_type in [0, 1] {
            let sections = [(fpga_type, 0xA0, fpga), (APP, 0xA0 + fpga, app)];
            assert_eq!(
                check_head(&head(sections), size),
                Ok(()),
                "FPGA section of type {fpga_type}"
            );
        }
        for second in
            [(0, 0xA0, app), (APP, 0xA0, 0), (APP, 0xA0, APP_MAX + 1), (APP, size - app + 1, app)]
        {
            assert_eq!(
                check_head(&head([(APP, 0xA0, app), second]), size),
                Err(Refused::AppLength),
                "{second:?}"
            );
        }
    }
}
