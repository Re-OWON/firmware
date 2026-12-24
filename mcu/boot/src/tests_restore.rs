//! Host tests of the restorer on the unit model of tests_install.rs.

use crate::layout::*;
use crate::restore::{check, host_brought_package, restore, update, Stopped};
use crate::stock_backup::{self as backup, Fault};
use crate::tests_install::*;
use crate::{package::Refused, swap, ReadOnly};
use fat::SECTOR;

const PROGRAM: [u32; 2] = [0x2000_FF00, STOCK_BOOTLOADER_END + 0x145];

/// Our bootloader and the restorer in the flash, all files of the way back on the drive.
fn ready() -> Unit {
    let unit = backup_written();
    unit.0.borrow_mut().writable = restorer_writable;
    copy(&unit, "SCOPE.UPP", &vendor_file(9_000, 1));
    let mut state = unit.0.borrow_mut();
    state.flash[..(STOCK_APP_BASE - FLASH_BASE) as usize].fill(0x77);
    state.flash[..PAYLOAD.len()].copy_from_slice(&PAYLOAD);
    state.flash[STATUS..][..PAGE as usize].fill(0xFF); // the words of the original are only in the backup
    drop(state);
    unit.power_on();
    unit
}

fn run(unit: &Unit) -> Result<(), Stopped> {
    restore(&mut unit.chip(), &mut ReadOnly(unit.disk()), PROGRAM, &mut [0; SECTOR])
}

/// The stock bootloader and its status page as in the backup, the flag set, nothing else changed.
fn assert_restored(unit: &Unit, before: &Unit) {
    let saved = unit.file("STOCKBL.BIN").unwrap()[backup::HEADER as usize..].to_vec();
    let mut wanted = before.0.borrow().flash.clone();
    let end = (STOCK_BOOTLOADER_END - FLASH_BASE) as usize;
    wanted[..end].copy_from_slice(&saved[..end]);
    wanted[STATUS..][..PAGE as usize].copy_from_slice(&saved[backup::BOOTLOADER as usize..]);
    wanted[STATUS + 8..STATUS + 12].copy_from_slice(&[1, 0, 0, 0]);
    assert!(unit.0.borrow().flash == wanted);
    assert!(unit.0.borrow().drive == before.0.borrow().drive, "the drive is only read");
}

#[test]
fn restorer_puts_the_backup_in_place_and_arms_the_vendor_file() {
    let (unit, before) = (ready(), ready());
    assert_eq!(run(&unit), Ok(()));
    assert_restored(&unit, &before);
    let ops = unit.0.borrow().ops.clone();
    let erased: Vec<u32> = ops.iter().filter_map(|op| if let Op::Erase(at) = op { Some((at - FLASH_BASE) / PAGE) } else { None }).collect();
    assert_eq!(erased, (0..17).chain([(STATUS_PAGE - FLASH_BASE) / PAGE, 0]).collect::<Vec<_>>());
    assert_eq!(run(&unit), Err(Stopped::Restored), "started by the stock bootloader");
}

#[test]
fn power_cut_anywhere_goes_on_outside_the_two_page_0_windows() {
    let before = ready();
    let whole = ready();
    run(&whole).unwrap();
    let ops = whole.0.borrow().ops.clone();
    let mut dead = 0;
    for at in 0..ops.len() {
        for torn in [Torn::Before, Torn::Half, Torn::After].into_iter().skip(usize::from(at > 0)) {
            let unit = ready();
            unit.0.borrow_mut().cut = Some((at, torn));
            assert!(run(&unit).is_err() || (at, torn) == (ops.len() - 1, Torn::After));
            unit.power_on();
            let window = in_window(&ops, at, torn);
            let vectors = [0, 4].map(|at| crate::u32_at(&unit.0.borrow().flash, at));
            // ours starts the restorer, the interim page 0 is the restorer, else the whole stock bootloader
            let starts = unit.0.borrow().flash[..PAYLOAD.len()] == **PAYLOAD
                || vectors == PROGRAM
                || unit.0.borrow().flash[..backup::CODE as usize] == **KNOWN_BOOTLOADER;
            assert_eq!(starts, !window, "operation {at} {:?} {torn:?}", ops[at]);
            if window {
                dead += 1;
                continue;
            }
            assert!(matches!(run(&unit), Ok(()) | Err(Stopped::Restored)), "operation {at} {torn:?}");
            assert_restored(&unit, &before);
        }
    }
    let words = KNOWN_BOOTLOADER[..PAGE as usize].chunks(4).filter(|word| **word != [0xFF; 4]).count();
    assert_eq!(dead, 2 * (1 + 2) - 1 + 2 * (1 + words) - 1);
}

#[test]
fn nothing_is_written_without_a_good_backup_and_a_good_vendor_file() {
    let refused = |unit: &Unit, why: Stopped| {
        let before = unit.0.borrow().flash.clone();
        assert_eq!(run(unit), Err(why));
        assert!(unit.0.borrow().ops.is_empty() && unit.0.borrow().flash == before, "{why:?}");
        assert!(swap::bootloader_starts(&unit.chip()), "{why:?}");
    };
    let with = |name: &str, bytes: &[u8]| {
        let unit = ready();
        copy(&unit, name, bytes);
        unit
    };
    let saved = ready().file("STOCKBL.BIN").unwrap();
    let changed = |bytes: &[u8], at: usize| {
        let mut bytes = bytes.to_vec();
        bytes[at] ^= 1;
        bytes
    };
    let vendor = vendor_file(9_000, 1);
    refused(&with("STOCKBL.BIN", &saved[1..]), Stopped::Backup(Fault::Damaged));
    refused(&with("STOCKBL.BIN", &changed(&saved, 30_000)), Stopped::Backup(Fault::Damaged));
    refused(&with("SCOPE.UPP", &changed(&vendor, 5_000)), Stopped::Vendor(Refused::AppCrc));
    refused(&with("SCOPE.UPP", &vendor_file(0, 1)), Stopped::Vendor(Refused::AppLength));
    for (name, why) in [("STOCKBL.BIN", Stopped::Backup(Fault::Missing)), ("SCOPE.UPP", Stopped::Vendor(Refused::NoFile))] {
        let unit = with(name, &[0; 4]);
        rename(&unit, name);
        refused(&unit, why);
        // the host brings the missing file: the next start goes on
        let mut seen = None;
        assert!(!brought(&unit, &mut seen));
        copy(&unit, name, if name == "SCOPE.UPP" { &vendor } else { &saved });
        assert!(brought(&unit, &mut seen));
        update(&mut unit.chip(), &mut ReadOnly(unit.disk()), &mut [0; SECTOR]).unwrap();
        assert!(unit.0.borrow().ops.is_empty(), "nothing to arm");
        assert_eq!(run(&unit), Ok(()));
    }
}

fn rename(unit: &Unit, name: &str) {
    let base = name.split('.').next().unwrap().as_bytes();
    let mut state = unit.0.borrow_mut();
    let at = state.drive.windows(base.len()).position(|part| part == base).unwrap();
    state.drive[at] = b'X';
}

fn brought(unit: &Unit, seen: &mut Option<crate::stock_package::Package>) -> bool {
    host_brought_package(&mut unit.chip(), &mut ReadOnly(unit.disk()), seen, &mut [0; SECTOR])
}

#[test]
fn stock_bootloader_without_its_app_gets_a_vendor_file_the_host_brings() {
    let unit = ready();
    run(&unit).unwrap();
    unit.0.borrow_mut().flash[STATUS + 8] = 0; // the flag is cleared before the file is installed
    let mut seen = check(&mut unit.chip(), &mut ReadOnly(unit.disk()), &mut [0; SECTOR]).ok();
    assert!(seen.is_some() && !brought(&unit, &mut seen), "there before");
    copy(&unit, "SCOPE.UPP", &vendor_file(9_000, 2));
    assert!(brought(&unit, &mut seen));
    update(&mut unit.chip(), &mut ReadOnly(unit.disk()), &mut [0; SECTOR]).unwrap();
    assert_eq!(unit.0.borrow().flash[STATUS + 8], 1);
}
