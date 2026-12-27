//! Flash and RAM layout as the bootloader sees it.
//!
//! App base: chosen from the measured images (`--profile boot`, bytes of the .bin, vector table to
//! the end of .data; the reset stub is 308 B of it, the 260 B before boot_start are padding). Rule:
//! 0x08004000 if variant R <= 14336 B, else 0x08006000 if R <= 22528 B.
//!   variant N (no USB)      7388 B
//!   variant R (`rescue`)   22320 B  -> 0x08006000, 208 B below the 22528 B limit

use crate::{Chip, update};
use core::ops::Range;
use fpgamap::image;

pub const PAGE: u32 = 2048;
pub const FLASH_BASE: u32 = 0x0800_0000;
/// End of the pages the original bootloader fills; erased flash from here to `ORIGINAL_APP_BASE`.
/// The restorer runs here.
pub const ORIGINAL_BOOTLOADER_END: u32 = 0x0800_8800;
/// First address of the app region of the original bootloader; the installer runs here.
pub const ORIGINAL_APP_BASE: u32 = 0x0800_C800;
// APP_BASE and APP_END (FLASH line) and PRESERVED (RAM line) of mcu/fw/memory.x, BOOTLOADER_MAX
// (FLASH line) of mcu/boot/link.x, by build.rs.
include!(concat!(env!("OUT_DIR"), "/app_region.rs"));
/// The status page follows the app region.
pub const STATUS_PAGE: u32 = APP_END;
/// The app record = the last 16 bytes of the app region: magic, image length, CRC-32, reserved
/// (erased).
pub const RECORD: u32 = APP_END - 16;
pub const RECORD_PAGE: u32 = APP_END - PAGE;
/// Longest image: up to the record.
pub const APP_MAX: u32 = RECORD - APP_BASE;

/// The factory identity + calibration pages (the app reads the master record at their start,
/// fpgamap fe.rs MASTER_ADDR): up to the end of the flash. Never written by our code; the original
/// programs may write them. Three tied copies: this range, MASTER_ADDR (fe.rs), `CALIBRATION` in
/// toolchain/flash/flashmap.py (flashmap_test.py).
pub const CALIBRATION: Range<u32> = 0x0807_D800..0x0808_0000;

pub const RAM_START: u32 = 0x2000_0000;
pub const RAM_END: u32 = 0x2001_0000;

/// The one owner of the word check: the start of a word (a page start is one).
/// `Chip::program` writes the word at the address it gets, so the three `*writable` ranges and
/// `readable` all refuse any other address.
const fn word_start(address: u32) -> bool {
    address.is_multiple_of(4)
}

/// A whole word of the internal flash: what `Chip::word` may read.
pub const fn readable(address: u32) -> bool {
    word_start(address) && address >= FLASH_BASE && address < CALIBRATION.end
}

/// The pages the bootloader may erase or program: the app region and the status page, nothing else.
pub const fn writable(address: u32) -> bool {
    word_start(address) && address >= APP_BASE && address < STATUS_PAGE + PAGE
}

/// The pages the RAM loader may erase or program in the internal flash: the app region only
/// (image + record). The status page, calibration, identity/option bytes, the bootloader and its
/// data pages are all outside it and refused.
pub const fn loader_app_writable(address: u32) -> bool {
    word_start(address) && address >= APP_BASE && address < APP_END
}

/// The pages the RAM loader may erase or program when it replaces the bootloader: those below the
/// app, nothing else.
pub const fn loader_boot_writable(address: u32) -> bool {
    word_start(address) && address >= FLASH_BASE && address < APP_BASE
}

/// A stack pointer a program of this chip starts with: a word address above the first byte of the
/// RAM, at most its end.
pub const fn stack_pointer_ok(sp: u32) -> bool {
    word_start(sp) && sp > RAM_START && sp <= RAM_END
}

/// The pages the installer may erase or program: the bootloader below the app, and the status page.
pub const fn installer_writable(address: u32) -> bool {
    word_start(address)
        && ((address >= FLASH_BASE && address < APP_BASE)
            || (address >= STATUS_PAGE && address < STATUS_PAGE + PAGE))
}

/// The pages the restorer may erase or program: those of the original bootloader, all below its own
/// code, and the status page.
pub const fn restorer_writable(address: u32) -> bool {
    word_start(address)
        && ((address >= FLASH_BASE && address < ORIGINAL_BOOTLOADER_END)
            || (address >= STATUS_PAGE && address < STATUS_PAGE + PAGE))
}

// Compile-time proof: no page start and no last word of the calibration range is writable by the
// bootloader, the installer or the restorer.
const _: () = {
    assert!(
        CALIBRATION.start.is_multiple_of(PAGE)
            && CALIBRATION.end.is_multiple_of(PAGE)
            && CALIBRATION.start == STATUS_PAGE + PAGE
    );
    let mut address = CALIBRATION.start;
    while address < CALIBRATION.end {
        assert!(!writable(address) && !installer_writable(address) && !restorer_writable(address));
        address += PAGE;
    }
    let last_word = CALIBRATION.end - 4;
    assert!(
        !writable(last_word) && !installer_writable(last_word) && !restorer_writable(last_word)
    );
};

// Compile-time proof: the RAM loader writes the app region only. The status page, every page of
// the calibration range (and its last word), the option bytes and the bootloader below the app are
// all refused; the app image, its record and the record page are allowed.
const _: () = {
    assert!(!loader_app_writable(STATUS_PAGE) && !loader_app_writable(STATUS_PAGE + PAGE - 4));
    let mut address = CALIBRATION.start;
    while address < CALIBRATION.end {
        assert!(!loader_app_writable(address));
        address += PAGE;
    }
    assert!(!loader_app_writable(CALIBRATION.end - 4));
    assert!(!loader_app_writable(OPT.start) && !loader_app_writable(OPT.end - 4));
    assert!(!loader_app_writable(FLASH_BASE) && !loader_app_writable(APP_BASE - 4));
    assert!(loader_app_writable(APP_BASE) && loader_app_writable(APP_END - 4));
    assert!(loader_app_writable(RECORD) && loader_app_writable(RECORD_PAGE));
};

// Compile-time proof: with the bootloader write of the RAM loader the app, the status page, the
// calibration range and the option bytes are refused; the longest bootloader fits its pages.
const _: () = {
    let mut address = APP_BASE;
    while address < CALIBRATION.end {
        assert!(!loader_boot_writable(address) && !loader_boot_writable(address + PAGE - 4));
        address += PAGE;
    }
    assert!(!loader_boot_writable(OPT.start) && !loader_boot_writable(OPT.end - 4));
    assert!(loader_boot_writable(FLASH_BASE) && loader_boot_writable(APP_BASE - 4));
    assert!(FLASH_BASE + BOOTLOADER_MAX <= APP_BASE);
};

/// Offset of the marker of our bootloader image: right behind the 16-word vector table, in the
/// padding before `boot_start` (link.x `.boot_marker`, start.rs). The original bootloader has no
/// such text there.
pub const BOOT_MARKER_AT: u32 = FLASH_BASE + 0x40;
/// The 8 bytes of the marker as two words.
pub const BOOT_MARKER: [u32; 2] = [u32::from_le_bytes(*b"REOW"), u32::from_le_bytes(*b"BOOT")];

/// The flash layout is ours (the areas below may be written) when our bootloader is recognised at
/// the flash base (marker) OR the magic of the app record is there. The record alone would refuse
/// the repair after a power cut in an app write (no record then). Neither sign: every area is
/// read only.
pub fn is_ours(chip: &impl Chip) -> bool {
    BOOT_MARKER.iter().zip([0, 4]).all(|(word, at)| chip.word(BOOT_MARKER_AT + at) == *word)
        || chip.word(RECORD) == update::MAGIC
}

// ---- Areas of the RAM loader: the host names an area and an offset + length inside it. ----

/// The memories of an area: the internal flash (and its system memory, `Opt`), the user drive on
/// SPI0 and the FPGA configuration flash on SPI1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Space {
    Internal,
    Spi0,
    Spi1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Area {
    /// Our bootloader.
    Boot,
    /// App image + record; the loader writes the record last.
    App,
    /// The status page.
    Status,
    /// Identity + calibration pages.
    Cal,
    /// Chip id words and option bytes.
    Opt,
    /// The user drive, SPI0, the whole chip.
    Drive,
    /// FPGA image slot A.
    FpgaA,
    /// SPI1 between the slots, jump record included.
    Gap,
    /// FPGA failsafe image, slot B.
    FpgaB,
}

pub const AREAS: [Area; 9] = [
    Area::Boot,
    Area::App,
    Area::Status,
    Area::Cal,
    Area::Opt,
    Area::Drive,
    Area::FpgaA,
    Area::Gap,
    Area::FpgaB,
];

/// What a write may do in an area.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    ReadOnly,
    /// Erase only the whole area.
    Whole,
    /// Any range of whole erase units.
    Range,
    /// Any range of whole erase units, and only with the unfreeze flag.
    RangeUnfrozen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spec {
    pub space: Space,
    /// First address (offset in the chip for SPI memories).
    pub start: u32,
    pub size: u32,
    /// Erase unit = unit of offset and length of an erase.
    pub unit: u32,
    pub rule: Rule,
}

/// The user drive (SPI0 NOR): its size, erase sector and program page. `drivers` is a dependency
/// of the target build only, so these are the values of `drivers::drive_flash` (CAPACITY,
/// SECTOR_SIZE, PAGE_SIZE); a host test holds them equal.
pub const DRIVE_BYTES: u32 = 8 * 1024 * 1024;
pub const DRIVE_SECTOR: u32 = 4096;
pub const PROGRAM_PAGE: u32 = 256;

/// System memory words: flash size 0x1FFFF7E0, unique id from 0x1FFFF7E8 (GD32F30x), option bytes
/// 0x1FFFF800 + 16 B. One read-only area from the first to the last of them.
pub const OPT: Range<u32> = 0x1FFF_F7E0..0x1FFF_F810;

const fn internal(start: u32, end: u32, unit: u32, rule: Rule) -> Spec {
    Spec { space: Space::Internal, start, size: end - start, unit, rule }
}

const fn spi1(start: u32, end: u32, rule: Rule) -> Spec {
    Spec { space: Space::Spi1, start, size: end - start, unit: image::BLOCK, rule }
}

pub const fn spec(area: Area) -> Spec {
    match area {
        Area::Boot => internal(FLASH_BASE, APP_BASE, PAGE, Rule::Whole),
        Area::App => internal(APP_BASE, APP_END, PAGE, Rule::Whole),
        Area::Status => internal(STATUS_PAGE, STATUS_PAGE + PAGE, PAGE, Rule::ReadOnly),
        Area::Cal => internal(CALIBRATION.start, CALIBRATION.end, PAGE, Rule::ReadOnly),
        Area::Opt => internal(OPT.start, OPT.end, 4, Rule::ReadOnly),
        Area::Drive => Spec {
            space: Space::Spi0,
            start: 0,
            size: DRIVE_BYTES,
            unit: DRIVE_SECTOR,
            rule: Rule::Range,
        },
        Area::FpgaA => spi1(0, image::SLOT_A_END, Rule::Range),
        Area::Gap => spi1(image::SLOT_A_END, image::SLOT_B, Rule::ReadOnly),
        Area::FpgaB => spi1(image::SLOT_B, image::SLOT_B_END, Rule::RangeUnfrozen),
    }
}

/// What the host asked for besides the area: `ours` = `is_ours` of the flash, `unfreeze` = the
/// explicit flag of the host for FPGA_B.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grant {
    pub ours: bool,
    pub unfreeze: bool,
}

/// `len` bytes at `offset` lie inside the area. `offset + len` is never formed: no overflow.
const fn within(spec: Spec, offset: u32, len: u32) -> bool {
    len > 0 && len <= spec.size && offset <= spec.size - len
}

/// A read of `len` bytes at `offset` of the area (whole words in the internal flash). Allowed in
/// every area and on every layout: the backup works on the original firmware.
pub const fn read_ok(area: Area, offset: u32, len: u32) -> bool {
    let spec = spec(area);
    within(spec, offset, len)
        && (!matches!(spec.space, Space::Internal) || (word_start(offset) && word_start(len)))
}

/// An erase of whole units: `len` bytes at `offset` of the area. SPI1 blocks also pass
/// `fpgamap::image::erase_ok`, the rule of the app.
pub const fn erase_ok(area: Area, offset: u32, len: u32, grant: Grant) -> bool {
    let spec = spec(area);
    if !grant.ours
        || !within(spec, offset, len)
        || !offset.is_multiple_of(spec.unit)
        || !len.is_multiple_of(spec.unit)
        || !rule_allows(spec.rule, grant)
        || (matches!(spec.rule, Rule::Whole) && (offset != 0 || len != spec.size))
    {
        return false;
    }
    if matches!(spec.space, Space::Spi1) {
        let mut at = spec.start + offset;
        let end = at + len;
        while at < end {
            if !image::erase_ok(at) {
                return false;
            }
            at += image::BLOCK;
        }
    }
    true
}

/// One program command of `len` bytes at `offset`: a word of the internal flash, up to one page
/// of the drive, or what `fpgamap::image::program_ok` allows on SPI1. The area's erase rule is the
/// one that decides which area may be written at all.
pub const fn program_ok(area: Area, offset: u32, len: u32, grant: Grant) -> bool {
    let spec = spec(area);
    if !grant.ours || !within(spec, offset, len) || !rule_allows(spec.rule, grant) {
        return false;
    }
    match spec.space {
        Space::Internal => len == 4 && word_start(offset),
        Space::Spi0 => offset % PROGRAM_PAGE + len <= PROGRAM_PAGE,
        Space::Spi1 => image::program_ok(spec.start + offset, len),
    }
}

const fn rule_allows(rule: Rule, grant: Grant) -> bool {
    match rule {
        Rule::ReadOnly => false,
        Rule::Whole | Rule::Range => true,
        Rule::RangeUnfrozen => grant.unfreeze,
    }
}

// Compile-time proof of the area table: the internal areas tile the flash and agree with the
// ranges above; no unit of STATUS, CAL, OPT and GAP is erased or programmed on any grant; with
// neither sign of our layout nothing is writable; no range check overflows (the extremes of
// offset and length are evaluated here: an overflow would stop the build).
const _: () = {
    let (boot, app, status, cal) =
        (spec(Area::Boot), spec(Area::App), spec(Area::Status), spec(Area::Cal));
    assert!(boot.start == FLASH_BASE && boot.start + boot.size == app.start);
    assert!(app.start + app.size == status.start && status.start + status.size == cal.start);
    assert!(
        cal.start + cal.size == CALIBRATION.end && cal.size == CALIBRATION.end - CALIBRATION.start
    );
    assert!(boot.size % PAGE == 0 && app.size % PAGE == 0 && status.size == PAGE);
    assert!(writable(app.start) && writable(app.start + app.size - 4) && !writable(boot.start));
    assert!(installer_writable(boot.start) && installer_writable(boot.start + boot.size - 4));
    assert!(spec(Area::Opt).start == OPT.start && spec(Area::Opt).size == OPT.end - OPT.start);
    let (a, gap, b) = (spec(Area::FpgaA), spec(Area::Gap), spec(Area::FpgaB));
    assert!(a.start == 0 && a.start + a.size == gap.start && gap.start + gap.size == b.start);
    assert!(b.start + b.size == image::SPI1_SIZE && !image::erase_ok(image::SPI1_SIZE));
    assert!(spec(Area::Drive).size.is_multiple_of(spec(Area::Drive).unit));
    assert!(image::BLOCK.is_multiple_of(PROGRAM_PAGE) && image::PAGE == PROGRAM_PAGE);

    let mut flags = 0;
    while flags < 4 {
        let grant = Grant { ours: flags & 1 != 0, unfreeze: flags & 2 != 0 };
        let mut index = 0;
        while index < AREAS.len() {
            let area = AREAS[index];
            let spec = spec(area);
            let (first, last) = (spec.size - spec.unit, spec.size - 4);
            // the extremes: no sum of offset and length is formed
            assert!(!read_ok(area, u32::MAX, 1) && !read_ok(area, 1, u32::MAX));
            assert!(!read_ok(area, u32::MAX, u32::MAX) && !read_ok(area, 0, 0));
            assert!(
                !erase_ok(area, u32::MAX, u32::MAX, grant) && !erase_ok(area, u32::MAX, 1, grant)
            );
            assert!(
                !erase_ok(area, 0, u32::MAX, grant) && !erase_ok(area, spec.size, spec.unit, grant)
            );
            assert!(!program_ok(area, u32::MAX, 1, grant) && !program_ok(area, 0, u32::MAX, grant));
            assert!(!program_ok(area, spec.size, 1, grant) && !program_ok(area, last, 8, grant));
            assert!(read_ok(area, 0, 4) && read_ok(area, last, 4));
            let never = matches!(area, Area::Status | Area::Cal | Area::Opt | Area::Gap);
            if !grant.ours || never {
                // the four areas by name, not by rule: all units, program pages, whole, ends
                assert!(
                    !erase_ok(area, 0, spec.size, grant) && !erase_ok(area, 0, spec.unit, grant)
                );
                assert!(!erase_ok(area, first, spec.unit, grant));
                let mut at = 0;
                while at < spec.size {
                    assert!(!program_ok(area, at, 4, grant) && !program_ok(area, at, 1, grant));
                    at += if spec.unit > PROGRAM_PAGE { PROGRAM_PAGE } else { spec.unit };
                }
                assert!(!program_ok(area, last, 4, grant));
            }
            index += 1;
        }
        flags += 1;
    }
    // the gap and its jump record: not even by the app's own erase rule
    assert!(!image::erase_ok(0x0D_0000) && !image::program_ok(0x0D_0000, 1));
    // FPGA_B only with the unfreeze flag; the three writable areas do work with `ours`
    let ours = Grant { ours: true, unfreeze: false };
    assert!(!erase_ok(Area::FpgaB, 0, image::BLOCK, ours));
    assert!(erase_ok(Area::FpgaB, 0, image::BLOCK, Grant { unfreeze: true, ..ours }));
    assert!(erase_ok(Area::Boot, 0, boot.size, ours) && !erase_ok(Area::Boot, 0, PAGE, ours));
    assert!(
        erase_ok(Area::App, 0, app.size, ours) && !erase_ok(Area::App, PAGE, app.size - PAGE, ours)
    );
    assert!(erase_ok(Area::Drive, 0, spec(Area::Drive).size, ours));
    assert!(erase_ok(Area::FpgaA, 0, a.size, ours));
};
