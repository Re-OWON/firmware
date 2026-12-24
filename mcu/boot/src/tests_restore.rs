//! Host tests of the restorer on the unit model of tests_install.rs.

use crate::layout::*;
use crate::original_backup::{self as backup, Fault};
use crate::restore::{Stopped, check, host_brought_package, restore, update};
use crate::tests_install::*;
use crate::{ReadOnly, package::Refused, swap};
use fat::SECTOR;

const PROGRAM: [u32; 2] = [0x2000_FF00, ORIGINAL_BOOTLOADER_END + 0x145];

/// Our bootloader and the restorer in the flash, all files of the way back on the drive.
fn ready() -> Unit {
    let unit = backup_written();
    unit.0.borrow_mut().writable = restorer_writable;
    copy(&unit, "SCOPE.UPP", &vendor_file(9_000, 1));
    let mut state = unit.0.borrow_mut();
    state.flash[..(ORIGINAL_APP_BASE - FLASH_BASE) as usize].fill(0x77);
    state.flash[..PAYLOAD.len()].copy_from_slice(&PAYLOAD);
    state.flash[STATUS..][..PAGE as usize].fill(0xFF); // the words of the original are only in the backup
    drop(state);
    unit.power_on();
    unit
}

fn run(unit: &Unit) -> Result<(), Stopped> {
    restore(&mut unit.chip(), &mut ReadOnly(unit.disk()), PROGRAM, &mut [0; SECTOR])
}

/// The original bootloader and its status page as in the backup, the flag set, nothing else
/// changed.
fn assert_restored(unit: &Unit, before: &Unit) {
    let saved = unit.file("STOCKBL.BIN").unwrap()[backup::HEADER as usize..].to_vec();
    let mut wanted = before.0.borrow().flash.clone();
    let end = (ORIGINAL_BOOTLOADER_END - FLASH_BASE) as usize;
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
    let erased: Vec<u32> = ops
        .iter()
        .filter_map(|op| if let Op::Erase(at) = op { Some((at - FLASH_BASE) / PAGE) } else { None })
        .collect();
    assert_eq!(erased, (0..17).chain([(STATUS_PAGE - FLASH_BASE) / PAGE, 0]).collect::<Vec<_>>());
    assert_eq!(run(&unit), Err(Stopped::Restored), "started by the original bootloader");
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
            // ours starts the restorer, the interim page 0 is the restorer, else the whole
            // original bootloader
            let starts = unit.0.borrow().flash[..PAYLOAD.len()] == **PAYLOAD
                || vectors == PROGRAM
                || unit.0.borrow().flash[..backup::CODE as usize] == **KNOWN_BOOTLOADER;
            assert_eq!(starts, !window, "operation {at} {:?} {torn:?}", ops[at]);
            if window {
                dead += 1;
                continue;
            }
            assert!(
                matches!(run(&unit), Ok(()) | Err(Stopped::Restored)),
                "operation {at} {torn:?}"
            );
            assert_restored(&unit, &before);
        }
    }
    let words =
        KNOWN_BOOTLOADER[..PAGE as usize].chunks(4).filter(|word| **word != [0xFF; 4]).count();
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
    for (name, why) in [
        ("STOCKBL.BIN", Stopped::Backup(Fault::Missing)),
        ("SCOPE.UPP", Stopped::Vendor(Refused::NoFile)),
    ] {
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

fn brought(unit: &Unit, seen: &mut Option<crate::vendor_package::Package>) -> bool {
    host_brought_package(&mut unit.chip(), &mut ReadOnly(unit.disk()), seen, &mut [0; SECTOR])
}

#[test]
fn original_bootloader_without_its_app_gets_a_vendor_file_the_host_brings() {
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

/// REOWON.UPP in our own format and the CRC of the app in it.
fn own_file(seed: u8) -> (Vec<u8>, u32) {
    let mut app: Vec<u8> = (0..6_000).map(|index| index as u8 ^ seed).collect();
    app[..4].copy_from_slice(&PROGRAM[0].to_le_bytes());
    app[4..8].copy_from_slice(&(APP_BASE + 0x201).to_le_bytes());
    let crc = |bytes: &[u8]| !crc_register(bytes);
    let app_crc = crc(&app);
    let mut file = b"REOWONUP".to_vec();
    file.extend(1u32.to_le_bytes());
    file.extend([0; 20]); // commit
    for word in [APP_BASE, app.len() as u32, app_crc, 0, 0, 0] {
        file.extend(word.to_le_bytes()); // the last three: no FPGA image
    }
    let header_crc = crc(&file);
    file.extend(header_crc.to_le_bytes());
    file.extend(app);
    (file, app_crc)
}

#[test]
fn stopped_restorer_has_our_bootloader_install_another_reowon_upp() {
    let armed = |unit: &Unit| {
        settings::upgrade_record::state(|word| {
            crate::Chip::word(&unit.chip(), STATUS_PAGE + word as u32 * 4)
        })
    };
    // a full log is rewritten, any other appended to
    for log in [0, settings::upgrade_record::LOG_PAIRS] {
        let unit = ready();
        copy(&unit, "STOCKBL.BIN", &[0; 4]);
        let (running, crc) = own_file(1);
        copy(&unit, "REOWON.UPP", &running);
        {
            let flash = &mut unit.0.borrow_mut().flash;
            let app = (APP_BASE - FLASH_BASE) as usize;
            flash[app..app + 6_000].copy_from_slice(&running[running.len() - 6_000..]);
            for (at, word) in [(0, u32::from_le_bytes(*b"ReOW")), (4, 6_000), (8, crc)] {
                flash[(RECORD - FLASH_BASE) as usize + at..][..4]
                    .copy_from_slice(&word.to_le_bytes());
            }
            for (index, word) in [0x1234_5678, 0x11, 0, 0x80u32]
                .into_iter()
                .chain([0xA5A5_A5A5, 0x5A5A_5A5A].into_iter().cycle().take(log * 2))
                .enumerate()
            {
                flash[STATUS + index * 4..][..4].copy_from_slice(&word.to_le_bytes());
            }
        }
        assert_eq!(run(&unit), Err(Stopped::Backup(Fault::Damaged)));
        assert!(!brought(&unit, &mut None), "its own file");
        copy(&unit, "REOWON.UPP", &own_file(2).0);
        assert!(brought(&unit, &mut None));
        update(&mut unit.chip(), &mut ReadOnly(unit.disk()), &mut [0; SECTOR]).unwrap();
        assert_eq!(armed(&unit), settings::upgrade_record::Flag::Armed, "{log} pairs");
        assert_eq!(
            unit.0.borrow().flash[STATUS..STATUS + 8],
            [0x78, 0x56, 0x34, 0x12, 0x11, 0, 0, 0]
        );
        assert!(swap::bootloader_starts(&unit.chip()));
        // the interim page 0 has no bootloader that would take it
        unit.0.borrow_mut().flash[4..8].copy_from_slice(&PROGRAM[1].to_le_bytes());
        assert!(!brought(&unit, &mut None));
    }
}

#[test]
fn vendor_file_copied_once_more_counts_as_brought() {
    let unit = ready();
    run(&unit).unwrap();
    let mut seen = check(&mut unit.chip(), &mut ReadOnly(unit.disk()), &mut [0; SECTOR]).ok();
    // only the time in its directory entry differs
    let mut state = unit.0.borrow_mut();
    let at = state.drive.windows(11).position(|name| name == b"SCOPE   UPP").unwrap();
    state.drive[at + 22] ^= 1;
    drop(state);
    assert!(brought(&unit, &mut seen));
}
