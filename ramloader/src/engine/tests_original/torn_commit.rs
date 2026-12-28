//! A power cut inside one of the two erases of page 0 while a COMMIT replaces the original
//! bootloader: what such an erase can leave, and the two ways on from there, the install sent again
//! and the three streams of the way back.

use super::boot::{Backup, below_the_app, send};
use super::torn::{set_page_0, torn_pages, with_reset};
use super::*;
use crate::engine::tests_commit::{boot, bootloader, commit, holds_bootloader, replace};
use crate::formats::ORIGINAL_CODE_BYTES;
use crate::tests_layout::{original_bootloader, with_original_crc};
use std::string::String;
use std::vec::Vec;

const PAGE_LEN: usize = PAGE as usize;
const DONE: Answer = Ok(Stage::Done);

/// A backup whose page 0 is full of code; the pages behind it hold few words, as in `Backup::new`.
fn full_page_0() -> Backup {
    let mut backup = Backup::new();
    let end = ORIGINAL_CODE_BYTES as usize;
    let mut code = backup.boot[..end - 4].to_vec();
    code[..PAGE_LEN].copy_from_slice(&original_bootloader()[..PAGE_LEN]);
    backup.boot[..end].copy_from_slice(&with_original_crc(code));
    backup
}

/// A unit with its original firmware, all as the backup has it.
fn original(backup: &Backup) -> Loader {
    let mut device = Fake::new();
    device.set_up_erased(FLASH_BASE);
    device.set_up_bytes(Space::Internal, FLASH_BASE, &backup.boot).unwrap();
    device.set_up_bytes(Space::Internal, ORIGINAL_APP_BASE, &backup.app).unwrap();
    device.set_up_bytes(Space::Spi1, 0, &backup.fpga).unwrap();
    let mut eng = Engine::new(device, LOADER_IMAGE, Box::leak(Box::default()));
    restarted(&mut eng)
}

/// What the host sends to install: our app first on our own layout, where a COMMIT wants a valid
/// one, else behind the COMMIT, which makes the area writable.
fn install(eng: &mut Loader, own: &[u8], app: &[u8]) -> Answer {
    let write_app = |eng: &mut Loader| {
        check(eng, Area::App, 0, app, zlib(app))?;
        write(eng, Area::App, 0, app, zlib(app)).map(|_| ())
    };
    let app_first = eng.ours();
    if app_first {
        write_app(eng)?;
    }
    boot(eng, own)?;
    commit(eng, own)?;
    eng.run_commit();
    if !app_first {
        write_app(eng)?;
    }
    DONE
}

/// The operations of a whole COMMIT that erase page 0.
fn page_0_erases(before: &mut Loader, own: &[u8]) -> [usize; 2] {
    let mut whole = restarted(before);
    replace(&mut whole, own);
    let ops = &whole.device_mut().ops;
    let page_0 = |at: &usize| ops[*at].kind == OpKind::Erase && ops[*at].addr == FLASH_BASE;
    let found: Vec<usize> = (0..ops.len()).filter(page_0).collect();
    found.try_into().expect("page 0 is erased twice")
}

/// The unit after the power went at an operation of the COMMIT.
fn cut_at(before: &mut Loader, own: &[u8], at: usize, torn: Torn) -> Loader {
    let mut eng = restarted(before);
    eng.device_mut().cut = Some((at, torn));
    replace(&mut eng, own);
    restarted(&mut eng)
}

/// The torn pages of `torn` and those whose reset vector starts nothing.
fn states(page: &[u8]) -> Vec<(String, Bytes)> {
    let mut found = torn_pages(page);
    for erased in [false, true] {
        let mut torn = with_reset(page, 0, erased);
        torn[6] |= 1;
        found.push((std::format!("reset vector outside, rest erased {erased}"), torn));
    }
    found.push((String::from("all erased"), std::vec![0xFF; PAGE_LEN]));
    found
}

#[test]
fn a_page_0_a_cut_erase_of_a_commit_left_takes_the_install_again_and_the_way_back() {
    let backup = full_page_0();
    let (own, app) = (bootloader(3 * PAGE - 98, 9), app_image(PAGE));
    let mut before = original(&backup);
    let mut stuck = Vec::new();
    for (nr, at) in page_0_erases(&mut before, &own).into_iter().enumerate() {
        let mut cut = cut_at(&mut before, &own, at, Torn::Before);
        let old = internal(&mut cut, FLASH_BASE, PAGE_LEN);
        for (what, page) in states(&old) {
            set_page_0(&mut cut, &page);
            let mut eng = restarted(&mut cut);
            let again = install(&mut eng, &own, &app);
            if again == DONE {
                assert!(holds_bootloader(&mut eng, &own), "erase {nr}, {what}");
                assert!(eng.device_mut().app_valid().is_some(), "erase {nr}, {what}");
            }
            let mut eng = restarted(&mut cut);
            let back = send(&mut eng, &backup.streams());
            if back == DONE {
                assert_eq!(below_the_app(&mut eng), backup.boot, "erase {nr}, {what}");
                assert!(holds(&mut eng, &backup.app), "erase {nr}, {what}");
            }
            if (again, back) != (DONE, DONE) {
                stuck.push(std::format!("erase {nr}, {what}: install {again:?}, back {back:?}"));
            }
        }
    }
    assert!(stuck.is_empty(), "refused:\n{}", stuck.join("\n"));
}
