//! `ramloader::layout` and `ramloader::bootwrite` against `boot::layout`: every constant, every
//! area row and the answer of every permission over each area in steps of its erase unit and one
//! step beyond each end.

use crate::common::addresses;
use boot::layout as owner;
use ramloader::layout as copy;

/// The areas of both sides, in the order of the owner, by name.
fn areas() -> Vec<(copy::Area, owner::Area)> {
    assert_eq!(copy::AREAS.len(), owner::AREAS.len());
    copy::AREAS
        .iter()
        .zip(owner::AREAS)
        .map(|(&mine, theirs)| {
            assert_eq!(format!("{mine:?}"), format!("{theirs:?}"));
            (mine, theirs)
        })
        .collect()
}

fn grants() -> Vec<(copy::Grant, owner::Grant)> {
    let mut out = Vec::new();
    for ours in [false, true] {
        for unfreeze in [false, true] {
            out.push((copy::Grant { ours, unfreeze }, owner::Grant { ours, unfreeze }));
        }
    }
    out
}

/// Offsets: each unit step from 0 to one step past the end, and a few bytes after each.
fn offsets(spec: &copy::Spec) -> Vec<u32> {
    let steps = spec.size / spec.unit + 2;
    (0..steps)
        .flat_map(|step| [0, 1, 3, 4, 252, 256].map(|extra| (step * spec.unit).wrapping_add(extra)))
        .chain([u32::MAX, u32::MAX - 3])
        .collect()
}

/// Lengths: small ones, the unit, and those that end exactly at, before and after the area end.
fn lengths(spec: &copy::Spec, offset: u32) -> Vec<u32> {
    let to_end = spec.size.wrapping_sub(offset);
    vec![
        0,
        1,
        3,
        4,
        8,
        252,
        256,
        260,
        spec.unit,
        spec.unit + 4,
        2 * spec.unit,
        spec.size,
        spec.size + spec.unit,
        to_end,
        to_end.wrapping_add(spec.unit),
        to_end.wrapping_sub(spec.unit),
        u32::MAX,
        u32::MAX - 3,
    ]
}

#[test]
fn layout_constants_are_those_of_the_bootloader() {
    assert_eq!(copy::PAGE, owner::PAGE);
    assert_eq!(copy::FLASH_BASE, owner::FLASH_BASE);
    assert_eq!(copy::ORIGINAL_BOOTLOADER_END, owner::ORIGINAL_BOOTLOADER_END);
    assert_eq!(copy::APP_BASE, owner::APP_BASE);
    assert_eq!(copy::APP_END, owner::APP_END);
    assert_eq!(copy::STATUS_PAGE, owner::STATUS_PAGE);
    assert_eq!(copy::RECORD, owner::RECORD);
    assert_eq!(copy::RECORD_PAGE, owner::RECORD_PAGE);
    assert_eq!(copy::APP_MAX, owner::APP_MAX);
    assert_eq!(copy::CALIBRATION, owner::CALIBRATION);
    assert_eq!(copy::RAM_START, owner::RAM_START);
    assert_eq!(copy::RAM_END, owner::RAM_END);
    assert_eq!(copy::OPT, owner::OPT);
    assert_eq!(copy::DRIVE_BYTES, owner::DRIVE_BYTES);
    assert_eq!(copy::DRIVE_SECTOR, owner::DRIVE_SECTOR);
    assert_eq!(copy::PROGRAM_PAGE, owner::PROGRAM_PAGE);
}

#[test]
fn area_rows_are_those_of_the_bootloader() {
    for (mine, theirs) in areas() {
        let (a, b) = (copy::spec(mine), owner::spec(theirs));
        let name = format!("{mine:?}");
        assert_eq!(format!("{:?}", a.space), format!("{:?}", b.space), "{name} space");
        assert_eq!((a.start, a.size, a.unit), (b.start, b.size, b.unit), "{name} start size unit");
        assert_eq!(format!("{:?}", a.rule), format!("{:?}", b.rule), "{name} rule");
    }
}

#[test]
fn read_permission_is_that_of_the_bootloader() {
    for (mine, theirs) in areas() {
        let spec = copy::spec(mine);
        for offset in offsets(&spec) {
            for len in lengths(&spec, offset) {
                let at = format!("{mine:?} {offset:#x} {len:#x}");
                assert_eq!(
                    copy::read_ok(mine, offset, len),
                    owner::read_ok(theirs, offset, len),
                    "{at}"
                );
            }
        }
    }
}

#[test]
fn erase_permission_is_that_of_the_bootloader() {
    for (mine, theirs) in areas() {
        let spec = copy::spec(mine);
        for (grant, their_grant) in grants() {
            for offset in offsets(&spec) {
                for len in lengths(&spec, offset) {
                    let at = format!("{mine:?} {offset:#x} {len:#x} {grant:?}");
                    assert_eq!(
                        copy::erase_ok(mine, offset, len, grant),
                        owner::erase_ok(theirs, offset, len, their_grant),
                        "{at}"
                    );
                }
            }
        }
    }
}

#[test]
fn program_permission_is_that_of_the_bootloader() {
    for (mine, theirs) in areas() {
        let spec = copy::spec(mine);
        for (grant, their_grant) in grants() {
            for offset in offsets(&spec) {
                for len in lengths(&spec, offset) {
                    let at = format!("{mine:?} {offset:#x} {len:#x} {grant:?}");
                    assert_eq!(
                        copy::program_ok(mine, offset, len, grant),
                        owner::program_ok(theirs, offset, len, their_grant),
                        "{at}"
                    );
                }
            }
        }
    }
}

#[test]
fn writable_pages_are_those_of_the_bootloader() {
    for address in addresses() {
        assert_eq!(
            copy::loader_app_writable(address),
            owner::loader_app_writable(address),
            "app {address:#x}"
        );
        // the loader's bootloader write = the installer's pages below the app
        assert_eq!(
            ramloader::bootwrite::loader_boot_writable(address),
            owner::installer_writable(address) && address < owner::APP_BASE,
            "bootloader {address:#x}"
        );
    }
}

#[test]
fn stack_pointer_form_is_that_of_the_package_check() {
    let len = 100;
    for sp in addresses().into_iter().chain([0x2000_8000, 0x2000_FFFC, 0x2001_0000, 0x2001_0004]) {
        let refused = matches!(
            boot::package::check_vectors(sp, owner::APP_BASE + 9, len),
            Err(boot::package::Refused::StackPointer)
        );
        assert_eq!(ramloader::bootwrite::stack_pointer_ok(sp), !refused, "{sp:#x}");
    }
}

#[test]
fn drive_units_and_the_fpga_unit_are_those_of_the_chip_drivers() {
    use drivers::drive_flash;
    let drive = copy::spec(copy::Area::Drive);
    assert_eq!(drive.unit as usize, drive_flash::SECTOR_SIZE);
    assert_eq!(drive.size, drive_flash::CAPACITY);
    assert_eq!(copy::PROGRAM_PAGE as usize, drive_flash::PAGE_SIZE);
    assert_eq!(copy::spec(copy::Area::FpgaA).unit, fpgamap::image::BLOCK);
    // a program command of the drive stays in one page; reads are whole words in the flash
    let ours = copy::Grant { ours: true, unfreeze: false };
    assert!(
        copy::program_ok(copy::Area::Drive, 0xF0, 0x10, ours)
            && !copy::program_ok(copy::Area::Drive, 0xF0, 0x11, ours)
    );
    assert!(copy::read_ok(copy::Area::Cal, 0, 4) && !copy::read_ok(copy::Area::Cal, 2, 4));
    assert!(copy::read_ok(copy::Area::Drive, 3, 5));
}
