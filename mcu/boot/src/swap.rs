//! Replaces the bootloader at the start of the flash by code that runs above it. The installer and the restorer use it.
//!
//! Page 0 holds the vectors a reset starts from. It first gets an interim content: only the stack pointer and the reset
//! vector of the running program, so a power cut from there on starts that program again, which goes on here. Then the
//! pages behind it are written, page 0 last of all. In a page the two vector words are written last, the reset vector
//! after the stack pointer: a page 0 with a reset vector is complete.
//!
//! The unit does not start after a power cut in one of two spans: from an erase of page 0 until its reset vector is
//! written, once for the interim and once for the final content.

use crate::layout::{FLASH_BASE, ORIGINAL_BOOTLOADER_END, PAGE};
use crate::{Chip, FlashFault, u32_at};

const PAGE_WORDS: u32 = PAGE / 4;
/// Attempts per page. A page 0 without vectors is worth more than one, a worn cell does not get better by many.
const TRIES: usize = 5;

/// True from the interim page 0 on: a reset starts the program with these two vector words.
pub fn begun(chip: &impl Chip, program: [u32; 2]) -> bool {
    [chip.word(FLASH_BASE), chip.word(FLASH_BASE + 4)] == program
}

/// True when a reset starts a bootloader: not a program above it, not an erased page 0.
pub fn bootloader_starts(chip: &impl Chip) -> bool {
    (FLASH_BASE..ORIGINAL_BOOTLOADER_END).contains(&chip.word(FLASH_BASE + 4))
}

/// Write `pages` pages from `FLASH_BASE` on. `program` = the vector words of the caller, `read` fills a buffer of one
/// page with the new content of page n. A page that holds its content already is left alone. `before_start` runs, with a
/// buffer of one page, when all pages but page 0 hold their content: what the new bootloader finds at its first start.
///
/// Every page is read once before the first erase, and each is in RAM before it is erased, so a failing `read` never
/// leaves page 0 without vectors.
pub fn replace<C: Chip>(
    chip: &mut C,
    program: [u32; 2],
    pages: u32,
    mut read: impl FnMut(u32, &mut [u8]) -> Result<(), FlashFault>,
    before_start: impl FnOnce(&mut C, &mut [u8]) -> Result<(), FlashFault>,
    buf: &mut [u8],
) -> Result<(), FlashFault> {
    let buf = &mut buf[..PAGE as usize];
    for index in 0..pages {
        chip.kick();
        read(index, buf)?;
    }
    if !begun(chip, program) {
        write_page(chip, 0, |word| interim(program, word))?;
    }
    for index in 1..pages {
        read(index, buf)?;
        write_page(chip, index, |word| u32_at(buf, word as usize * 4))?;
    }
    before_start(chip, buf)?;
    read(0, buf)?;
    let last = write_page(chip, 0, |word| u32_at(buf, word as usize * 4));
    if last.is_err() {
        // better a unit that tries again at the next start than one that does not start
        let _ = write_page(chip, 0, |word| interim(program, word));
    }
    last
}

fn interim(program: [u32; 2], word: u32) -> u32 {
    program.get(word as usize).copied().unwrap_or(u32::MAX)
}

fn write_page(
    chip: &mut impl Chip,
    index: u32,
    content: impl Fn(u32) -> u32,
) -> Result<(), FlashFault> {
    let page = FLASH_BASE + index * PAGE;
    for _ in 0..TRIES {
        if holds(chip, page, &content) {
            return Ok(());
        }
        chip.kick();
        let _ = erase_and_program(chip, page, &content); // judged by what the page holds then
    }
    if holds(chip, page, &content) { Ok(()) } else { Err(FlashFault) }
}

fn holds(chip: &impl Chip, page: u32, content: &impl Fn(u32) -> u32) -> bool {
    (0..PAGE_WORDS).all(|word| chip.word(page + word * 4) == content(word))
}

fn erase_and_program(
    chip: &mut impl Chip,
    page: u32,
    content: &impl Fn(u32) -> u32,
) -> Result<(), FlashFault> {
    chip.erase(page)?;
    for word in (2..PAGE_WORDS).chain(0..2) {
        let value = content(word);
        if value != u32::MAX {
            chip.program(page + word * 4, value)?;
        }
    }
    Ok(())
}
