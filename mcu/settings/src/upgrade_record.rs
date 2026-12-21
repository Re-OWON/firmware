//! Upgrade record = the 2 KB status page 0x0807D000 of the stock bootloader (../docs/15 'How the "USB download" /
//! update actually works', docs/17): word 0 = stored app CRC, word 2 = `updata_flag` (1 = on the next boot the
//! bootloader flashes `1:/Scope.upp`), word 3 = model/hw gate field; every other byte is kept. Pure part of the
//! read-modify-write (fw/src/status_page.rs does the flash erase/program). RAM: the RAM copy lives in the first
//! PAGE_BYTES of the USB mass-storage block lent by `Disk::lend_keep` (no own static).

pub const PAGE_BYTES: usize = 2048;
pub const PAGE_WORDS: usize = PAGE_BYTES / 4;
const UPDATE_FLAG_WORD: usize = 2;
const FLAG_ARMED: u32 = 1;
const FLAG_IDLE: u32 = 0;
/// Erased page: the bootloader treats it as not armed (jump), and an erased page with word 2 = 1 still flashes
/// (seen in an emulation of the bootloader), so a failed ARM can be retried from an erased page.
const FLAG_ERASED: u32 = 0xFFFF_FFFF;

/// Word `index` of a page copy (little endian, as the flash holds it).
pub fn word(page: &[u8], index: usize) -> u32 {
    let b = &page[index * 4..index * 4 + 4];
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

fn set_word(page: &mut [u8], index: usize, value: u32) {
    page[index * 4..index * 4 + 4].copy_from_slice(&value.to_le_bytes());
}

/// What word 2 tells the bootloader (classified in one place: `plan` and the menu's Upgrade box both use it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flag {
    /// 0 or erased: the bootloader jumps to the app.
    Idle,
    /// 1: the bootloader flashes `1:/Scope.upp` at the next boot.
    Armed,
    /// Any other value: unknown bootloader state (writes are refused).
    Unknown,
}

pub fn flag(word2: u32) -> Flag {
    match word2 {
        FLAG_IDLE | FLAG_ERASED => Flag::Idle,
        FLAG_ARMED => Flag::Armed,
        _ => Flag::Unknown,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    /// The flash already holds the wanted flag: nothing to write.
    Done,
    /// `page` holds the new page image: erase + program it.
    Write,
}

/// Prepare `page` (>= PAGE_BYTES) for setting the flag to `armed`. `held` = `page` still holds the copy of a failed
/// write (the flash page may be damaged): it stays the source, the flash is not read.
/// Otherwise the page is copied from `flash_word`. Err(flag) = word 2 is not 0, 1 or erased: unknown bootloader
/// state, refused (nothing to write).
pub fn plan(page: &mut [u8], held: bool, armed: bool, flash_word: impl Fn(usize) -> u32) -> Result<Plan, u32> {
    let page = &mut page[..PAGE_BYTES];
    let wanted = if armed { FLAG_ARMED } else { FLAG_IDLE };
    if !held {
        for index in 0..PAGE_WORDS {
            set_word(page, index, flash_word(index));
        }
        let current = word(page, UPDATE_FLAG_WORD);
        // Arm of an erased page is a write (Idle -> 1); disarm of an erased page is done (the bootloader jumps).
        match (flag(current), armed) {
            (Flag::Unknown, _) => return Err(current),
            (Flag::Armed, true) | (Flag::Idle, false) => return Ok(Plan::Done),
            _ => {}
        }
    }
    set_word(page, UPDATE_FLAG_WORD, wanted);
    Ok(Plan::Write)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flash(flag: u32) -> impl Fn(usize) -> u32 {
        move |i| if i == UPDATE_FLAG_WORD { flag } else { 0x1000_0000 + i as u32 }
    }

    #[test]
    fn arm_keeps_every_other_word_and_block_tail() {
        let mut block = [0xA5u8; 4096];
        assert_eq!(plan(&mut block, false, true, flash(FLAG_IDLE)), Ok(Plan::Write));
        for i in 0..PAGE_WORDS {
            let want = if i == UPDATE_FLAG_WORD { FLAG_ARMED } else { 0x1000_0000 + i as u32 };
            assert_eq!(word(&block, i), want, "word {i}");
        }
        assert!(block[PAGE_BYTES..].iter().all(|&b| b == 0xA5), "block past the page untouched");
    }

    #[test]
    fn no_write_when_flag_already_set() {
        let mut block = [0u8; PAGE_BYTES];
        assert_eq!(plan(&mut block, false, true, flash(FLAG_ARMED)), Ok(Plan::Done));
        assert_eq!(plan(&mut block, false, false, flash(FLAG_IDLE)), Ok(Plan::Done));
        // Disarm of an erased page: the bootloader already jumps (not armed).
        assert_eq!(plan(&mut block, false, false, flash(FLAG_ERASED)), Ok(Plan::Done));
        // Arm of an erased page = a write (retry path).
        assert_eq!(plan(&mut block, false, true, flash(FLAG_ERASED)), Ok(Plan::Write));
        assert_eq!(word(&block, UPDATE_FLAG_WORD), FLAG_ARMED);
    }

    #[test]
    fn flag_classes() {
        assert_eq!(flag(FLAG_IDLE), Flag::Idle);
        assert_eq!(flag(FLAG_ERASED), Flag::Idle);
        assert_eq!(flag(FLAG_ARMED), Flag::Armed);
        assert_eq!(flag(7), Flag::Unknown);
        let mut block = [0u8; PAGE_BYTES];
        assert_eq!(plan(&mut block, false, true, flash(7)), Err(7));
    }

    #[test]
    fn unknown_flag_refused() {
        let mut block = [0u8; PAGE_BYTES];
        assert_eq!(plan(&mut block, false, true, flash(7)), Err(7));
        assert_eq!(plan(&mut block, false, false, flash(7)), Err(7));
    }

    #[test]
    fn held_copy_is_the_source() {
        let mut block = [0u8; PAGE_BYTES];
        assert_eq!(plan(&mut block, false, true, flash(FLAG_IDLE)), Ok(Plan::Write));
        // The write failed: the block is held; a retry must not read the (possibly damaged) flash.
        let damaged = |_: usize| -> u32 { panic!("flash read while held") };
        assert_eq!(plan(&mut block, true, true, damaged), Ok(Plan::Write));
        assert_eq!(word(&block, 5), 0x1000_0005);
        // Disarm from the held copy: flag 0, rest kept.
        assert_eq!(plan(&mut block, true, false, damaged), Ok(Plan::Write));
        assert_eq!(word(&block, UPDATE_FLAG_WORD), FLAG_IDLE);
        assert_eq!(word(&block, 0), 0x1000_0000);
    }
}
