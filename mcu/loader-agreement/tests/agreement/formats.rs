//! `ramloader::formats` against `boot::update` (the app record), `boot::package` (the vectors),
//! `boot::layout` (the marker and the sign of our layout) and `boot::original_backup`, on
//! good and broken flash images.

use crate::common::{Double, Rng, zlib_crc};
use boot::layout as owner;
use ramloader::formats as copy;
use ramloader::layout::{APP_BASE, APP_MAX, CALIBRATION, FLASH_BASE, RAM_END, RAM_START, RECORD};

const SP: u32 = 0x2000_8000;
const RESET: u32 = APP_BASE + 9;

fn blank() -> Double {
    Double::erased((CALIBRATION.end - FLASH_BASE) as usize)
}

/// The app image of `len` bytes (vectors first) and its record, as the app write leaves them.
fn app(len: u32, sp: u32, reset: u32) -> Double {
    let mut image = Rng(u64::from(len) + 1).bytes(len as usize);
    image[..4].copy_from_slice(&sp.to_le_bytes());
    image[4..8].copy_from_slice(&reset.to_le_bytes());
    let mut chip = blank();
    chip.set_bytes(APP_BASE, &image);
    chip.set(RECORD, copy::APP_MAGIC);
    chip.set(RECORD + 4, len);
    chip.set(RECORD + 8, zlib_crc(&image));
    chip
}

/// Length and CRC of a valid app.
type Valid = Option<(u32, u32)>;

fn both(chip: &Double) -> (Valid, Valid) {
    (copy::valid_app(&mut chip.clone()), boot::update::valid_app(&mut chip.clone()))
}

#[test]
fn app_magic_and_marker_are_those_of_the_bootloader() {
    assert_eq!(copy::APP_MAGIC, boot::update::MAGIC);
    assert_eq!(copy::BOOT_MARKER, owner::BOOT_MARKER);
    assert_eq!(copy::BOOT_MARKER_AT, owner::BOOT_MARKER_AT);
}

#[test]
fn app_record_check_gives_the_answer_of_the_bootloader() {
    let mut cases = Vec::new();
    for len in [8, 9, 12, 100, 4097, APP_MAX] {
        cases.push((format!("good {len}"), app(len, SP, RESET)));
        let mut bad = app(len, SP, RESET);
        bad.set(RECORD, copy::APP_MAGIC ^ 1);
        cases.push((format!("magic {len}"), bad));
        let mut bad = app(len, SP, RESET);
        bad.set(RECORD + 8, zlib_crc(&[1, 2, 3]));
        cases.push((format!("crc {len}"), bad));
        let mut bad = app(len, SP, RESET);
        bad.flash[(APP_BASE - FLASH_BASE + len - 1) as usize] ^= 0x10;
        cases.push((format!("flipped bit {len}"), bad));
    }
    for bad_len in [0, 1, 7, APP_MAX + 1, APP_MAX + 4, u32::MAX] {
        let mut chip = app(100, SP, RESET);
        chip.set(RECORD + 4, bad_len);
        cases.push((format!("length {bad_len:#x}"), chip));
    }
    // an image that runs over the record into it, with a CRC that fits: only the length refuses it
    let mut over = app(100, SP, RESET);
    over.set(RECORD + 4, APP_MAX + 4);
    let start = (APP_BASE - FLASH_BASE) as usize;
    over.set(RECORD + 8, zlib_crc(&over.flash[start..start + APP_MAX as usize + 4]));
    cases.push(("over the record".into(), over));
    cases.push(("erased".into(), blank()));
    let mut no_record = app(100, SP, RESET);
    no_record.set(RECORD, u32::MAX);
    cases.push(("no record".into(), no_record));
    for (name, chip) in cases {
        let (mine, theirs) = both(&chip);
        assert_eq!(mine, theirs, "{name}");
    }
    let good = app(100, SP, RESET);
    let image = &good.flash[(APP_BASE - FLASH_BASE) as usize..][..100];
    assert_eq!(both(&good), (Some((100, zlib_crc(image))), Some((100, zlib_crc(image)))));
}

#[test]
fn vector_check_gives_the_answer_of_the_bootloader() {
    let words = [
        0,
        4,
        RAM_START - 4,
        RAM_START,
        RAM_START + 1,
        RAM_START + 4,
        SP,
        SP + 2,
        RAM_END - 4,
        RAM_END,
        RAM_END + 4,
        u32::MAX,
    ];
    let resets = |len: u32| {
        [
            0,
            1,
            APP_BASE,
            APP_BASE + 1,
            APP_BASE + 7,
            APP_BASE + 8,
            APP_BASE + 9,
            APP_BASE + len - 2,
            APP_BASE + len - 1,
            APP_BASE + len,
            APP_BASE + len + 1,
            u32::MAX,
        ]
    };
    for len in [8, 9, 16, 100, APP_MAX] {
        for sp in words {
            for reset in resets(len) {
                let theirs = boot::package::check_vectors(sp, reset, len).is_ok();
                assert_eq!(copy::vectors_ok(sp, reset, len), theirs, "{sp:#x} {reset:#x} {len}");
            }
        }
    }
}

#[test]
fn the_vector_check_of_the_record_is_part_of_the_answer() {
    // the record is good (magic, length, CRC) and only the vectors are not
    for (sp, reset) in [(0, RESET), (SP + 2, RESET), (SP, RESET - 1), (SP, APP_BASE + 4), (SP, 0)] {
        let (mine, theirs) = both(&app(100, sp, reset));
        assert_eq!((mine, theirs), (None, None), "{sp:#x} {reset:#x}");
    }
}

#[test]
fn layout_sign_gives_the_answer_of_the_bootloader() {
    let mut cases = vec![blank()];
    let mut with = blank();
    with.set(owner::BOOT_MARKER_AT, owner::BOOT_MARKER[0]);
    with.set(owner::BOOT_MARKER_AT + 4, owner::BOOT_MARKER[1]);
    cases.push(with.clone());
    for byte in 0..8 {
        let mut broken = with.clone();
        broken.flash[(owner::BOOT_MARKER_AT - FLASH_BASE) as usize + byte] ^= 0x20;
        cases.push(broken);
    }
    let mut half = blank();
    half.set(owner::BOOT_MARKER_AT, owner::BOOT_MARKER[0]);
    cases.push(half);
    let mut record = blank();
    record.set(RECORD, boot::update::MAGIC);
    cases.push(record.clone());
    record.set(RECORD, boot::update::MAGIC ^ 0x100);
    cases.push(record);
    cases.push(app(100, SP, RESET));
    let mut ours = 0;
    for (index, chip) in cases.iter().enumerate() {
        let (mine, theirs) = (copy::is_ours(chip), owner::is_ours(chip));
        assert_eq!(mine, theirs, "case {index}");
        ours += usize::from(mine);
    }
    assert!(ours >= 3 && ours < cases.len(), "both answers occur: {ours}");
}

#[test]
fn the_original_bootloader_is_the_one_the_installer_may_replace() {
    use boot::original_backup as original;
    assert_eq!(copy::ORIGINAL_CODE_BYTES, original::CODE);
    assert!(original::known(copy::ORIGINAL_CODE_CRC));
}

#[test]
fn the_app_of_the_original_layout_begins_where_the_bootloader_says() {
    assert_eq!(ramloader::app_start::ORIGINAL_APP_BASE, boot::layout::ORIGINAL_APP_BASE);
}
