//! The start of the app on an older or foreign FPGA image (`pass::image::start_image`) and the
//! console RELOAD, on the host harness: the slots in the flash double, the reloads counted by the
//! FPGA double.
use crate::console_cmd::host_harness::{Harness, drive_with};
use drivers::nor_host::HostSpi;
use fpgamap::image::{HEADER_BYTES, HELD_AT, HELD_LEN, SLOT_B, SLOT_B_END};
use fpgamap::regs::{IMAGE_ID, MAP_REV_V3, addr::SAMPLE_RELOAD_LO};

const POWER_ON: u32 = 1 << 27;
/// Byte of the CRC of the first configuration frame: another value = another image.
const FRAME_CRC: usize = 0x2BC8 + 488;

/// The configuration flash with an image of ours in slot A, `build` in the CRC of a frame.
pub(crate) fn slot_a(build: u8) -> Vec<u8> {
    let mut flash = vec![0; SLOT_B_END as usize];
    let mut header = [0xFF; HEADER_BYTES];
    header[0x20..0x24].copy_from_slice(&[0xCC, 0x55, 0xAA, 0x33]);
    header[0x38..].copy_from_slice(&[0xC3, 0, 0, 6, 0xD2, 0xB0, 0x4B, 0xB1]);
    flash[..HEADER_BYTES].copy_from_slice(&header);
    flash[FRAME_CRC] = build;
    flash
}

/// `flash` with the write of the slot at `slot` cut before its last span.
fn cut(mut flash: Vec<u8>, slot: u32) -> Vec<u8> {
    flash[(slot + HELD_AT) as usize..][..HELD_LEN].fill(0xFF);
    flash
}

/// One start of the app: `loaded` = the words the start before left in the RAM.
fn start(flash: Vec<u8>, id: Option<u16>, reset_flags: u32, loaded: Option<u32>) -> Harness {
    Harness::boot_changed(drive_with(&[]), None, MAP_REV_V3, |hw| {
        HostSpi::Configuration.load(flash);
        if let Some(id) = id {
            hw.fpga.ungated().0.rows.answer(IMAGE_ID.addr(), id);
        }
        hw.reset_flags = reset_flags;
        hw.loaded_image.keep(loaded);
    })
}

fn loads(h: &mut Harness) -> u32 {
    h.s.hw.fpga.ungated().1.loads
}

/// What a power-on with `flash` keeps for the next start.
fn after_power_on(flash: Vec<u8>) -> Option<u32> {
    let mut h = start(flash, None, POWER_ON, None);
    assert_eq!(loads(&mut h), 0, "the power-on loaded slot A");
    h.s.hw.loaded_image.get()
}

#[test]
fn a_newer_slot_a_is_loaded_once_and_not_again_at_the_next_start() {
    let old = after_power_on(slot_a(1));
    assert!(old.is_some());
    // an app that keeps nothing ran before: the same
    for before in [old, None] {
        let mut h = start(slot_a(2), None, 0, before);
        assert_eq!(loads(&mut h), 1);
        assert!(h.s.ui.image.is_match() && !h.s.ui.power_cycle_needed);
        // the double still answers with the build it had: the reload changed nothing
        let kept = h.s.hw.loaded_image.get();
        assert_eq!(loads(&mut start(slot_a(2), None, 0, kept)), 0, "no second reload");
    }
}

#[test]
fn the_same_image_in_slot_a_is_not_loaded() {
    let kept = after_power_on(slot_a(1));
    assert_eq!(loads(&mut start(slot_a(1), None, 0, kept)), 0);
}

#[test]
fn an_empty_foreign_or_half_written_slot_a_is_not_loaded() {
    let kept = after_power_on(slot_a(1));
    let mut no_trigger = slot_a(2);
    no_trigger[0x3F] &= !1;
    for flash in [vec![0xFF; SLOT_B_END as usize], no_trigger, cut(slot_a(2), 0)] {
        let mut h = start(flash, None, 0, kept);
        assert_eq!((loads(&mut h), h.s.ui.power_cycle_needed), (0, false));
    }
}

/// A power-on on a half-written slot A leaves the restore image running: the install that then
/// ends the write must be loaded at the next start.
#[test]
fn a_slot_a_finished_after_a_power_on_is_loaded() {
    let kept = after_power_on(cut(slot_a(2), 0));
    assert_eq!(loads(&mut start(slot_a(2), None, 0, kept)), 1);
}

#[test]
fn a_foreign_running_image_is_reported_on_console_and_scpi_and_not_reloaded() {
    // the original bootloader writes slot A and starts the app without a reset: POWER_ON
    for reset_flags in [0, POWER_ON] {
        let mut h = start(slot_a(2), Some(0x0001), reset_flags, None);
        assert_eq!(loads(&mut h), 0);
        assert_eq!(h.s.hw.loaded_image.get(), None, "slot A is not what the FPGA loaded");
        h.attach();
        let error = h.line(":SYST:ERR?");
        assert!(error.contains("-300") && error.contains("switch off and on"), "{error}");
        let answer = h.line("FPGA?");
        let lines: Vec<_> = answer.split_terminator("\r\n").collect();
        assert!(answer.ends_with("\r\n") && lines[0].starts_with("%FPGA "), "{answer:?}");
        assert_eq!(lines[1..], ["FPGA slot A not loaded: switch the scope off and on"]);
    }
}

/// A RELOAD of an erased slot left the FPGA without an image until a power-on: slot B is erased
/// on a scope that never had an image of ours in it. A slot whose write was cut has a header, but
/// the image does not load.
#[test]
fn a_reload_of_an_empty_or_half_written_slot_is_refused_and_the_acquisition_goes_on() {
    let mut only_b = vec![0xFF; SLOT_B_END as usize];
    only_b[SLOT_B as usize..].copy_from_slice(&slot_a(1)[..(SLOT_B_END - SLOT_B) as usize]);
    let mut only_a = slot_a(1);
    only_a[SLOT_B as usize..].fill(0xFF);
    let mut both = slot_a(1);
    both.copy_within(..(SLOT_B_END - SLOT_B) as usize, SLOT_B as usize);
    for (flash, filled, refused, why) in [
        (only_a, "A", "B", "empty"),
        (only_b, "B", "A", "empty"),
        (cut(both.clone(), SLOT_B), "A", "B", "incomplete"),
        (cut(both, 0), "B", "A", "incomplete"),
    ] {
        let mut h = Harness::boot(drive_with(&[]));
        HostSpi::Configuration.load(flash);
        h.attach();
        h.s.hw.fpga.ungated().0.clear_log();
        let reply = h.line(&format!("RELOAD {refused}"));
        assert!(reply.contains(&format!("slot {refused} {why}")), "{reply}");
        assert_eq!(loads(&mut h), 0);
        let written = h.s.hw.fpga.ungated().0.writes();
        assert!(
            written.iter().all(|w| w.0 != IMAGE_ID.addr() && w.0 != SAMPLE_RELOAD_LO),
            "no key and no acquisition start: {written:02X?}"
        );
        let reply = h.line(&format!("RELOAD {filled}"));
        assert!(reply.contains("match"), "{reply}");
        assert_eq!(loads(&mut h), 1);
    }
}

/// An image without the trigger (the original one) is a bitstream too.
#[test]
fn a_slot_with_a_foreign_image_is_loaded() {
    let mut flash = slot_a(1);
    flash[0x3F] &= !1;
    let mut h = Harness::boot(drive_with(&[]));
    HostSpi::Configuration.load(flash);
    h.attach();
    h.line("RELOAD A");
    assert_eq!(loads(&mut h), 1);
}
