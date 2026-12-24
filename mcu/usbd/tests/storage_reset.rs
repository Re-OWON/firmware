//! The drive class (usbd-storage 4.0.0, as in the app; the rescue stays on 3.0.0, see boot/Cargo.toml) on the register
//! model: after an invalid command block
//! the class stalls both bulk endpoints and waits for the Bulk-Only Mass Storage Reset (USB MSC BOT 5.3.4); the host then
//! clears both halts (two CLEAR_FEATURE) and sends the next command. The class handles the reset request itself
//! (usbd-storage 4.0.0 `control_out`; 3.0.0 had it in `control_in`, where usb-device never calls it for a host-to-device
//! request); the toggles of both endpoints are `usbd::ToggleReset`'s (one invalid block = an odd packet count).

mod model;

use model::fw::{Bus, Fw, allocator};
use model::{Handshake, SetupBlockedWhen, SetupWhileRxPending, Variant};
use usbd::ToggleReset;
use usbd_storage::subclass::scsi::Scsi;
use usbd_storage::transport::bbb::BulkOnly;

const VARIANT: Variant = Variant {
    setup: SetupWhileRxPending::AcceptUnflagged,
    blocked_when: SetupBlockedWhen::RxPending,
};

type Drive = Scsi<BulkOnly<'static, Bus, &'static mut [u8]>>;

/// The drive's two bulk endpoints are index 1 (IN and OUT).
const EP: usize = 1;

const BOMSR: [u8; 8] = [0x21, 0xFF, 0, 0, 0, 0, 0, 0]; // class, interface 0, Bulk-Only Mass Storage Reset
const fn clear_halt(index: u8) -> [u8; 8] {
    [0x02, 0x01, 0, 0, index, 0, 0, 0]
}

/// CBW "USBC", tag, no data, TEST UNIT READY (6-byte command, all zero).
fn test_unit_ready(tag: u32) -> Vec<u8> {
    let mut cbw = Vec::new();
    cbw.extend_from_slice(&0x43425355u32.to_le_bytes());
    cbw.extend_from_slice(&tag.to_le_bytes());
    cbw.extend_from_slice(&0u32.to_le_bytes());
    cbw.extend_from_slice(&[0, 0, 6]);
    cbw.extend_from_slice(&[0; 16]);
    assert_eq!(cbw.len(), 31);
    cbw
}

fn boot() -> (Fw, Drive, ToggleReset<'static, model::UsbdModel>) {
    let (peripheral, bus) = allocator(VARIANT);
    let buffer: &'static mut [u8] = Box::leak(vec![0u8; 512].into_boxed_slice());
    let drive = Scsi::new(bus, 64, 0, buffer).unwrap();
    let mut fw = Fw::build(peripheral, bus);
    fw.bus_reset();
    (fw, drive, ToggleReset::new(peripheral))
}

/// A command block the drive does not accept: 31 bytes with a wrong signature (one OUT packet = an odd count).
fn invalid_block() -> Vec<u8> {
    let mut cbw = test_unit_ready(1);
    cbw[0] ^= 0xFF;
    cbw
}

/// Send `cbw` as one OUT packet of at most 64 bytes and run the drive's command (TEST UNIT READY: pass).
fn command(
    fw: &mut Fw,
    drive: &mut Drive,
    toggles: &mut ToggleReset<'static, model::UsbdModel>,
    cbw: &[u8],
) -> Handshake {
    let handshake = fw.host_out(EP, cbw);
    fw.pass_with(&mut [toggles, drive], 1000);
    let _ = drive.poll_command(|command| {
        command.pass(0);
        Ok(())
    });
    fw.pass_with(&mut [toggles, drive], 1000);
    handshake
}

fn status_block(fw: &mut Fw) -> Handshake {
    fw.host_in(EP)
}

fn is_csw_passed(handshake: &Handshake, tag: u32) -> bool {
    let Handshake::Data(csw) = handshake else { return false };
    csw.len() == 13
        && csw[..4] == 0x53425355u32.to_le_bytes()
        && csw[4..8] == tag.to_le_bytes()
        && csw[12] == 0
}

#[test]
fn a_command_runs_and_the_next_one_too() {
    let (mut fw, mut drive, mut toggles) = boot();
    assert_eq!(command(&mut fw, &mut drive, &mut toggles, &test_unit_ready(7)), Handshake::Ack);
    assert!(is_csw_passed(&status_block(&mut fw), 7));
    assert_eq!(command(&mut fw, &mut drive, &mut toggles, &test_unit_ready(8)), Handshake::Ack);
    assert!(
        is_csw_passed(&status_block(&mut fw), 8),
        "the unstall after each status leaves the toggles alone"
    );
}

#[test]
fn storage_reset_and_two_clear_halts_bring_the_drive_back() {
    let (mut fw, mut drive, mut toggles) = boot();
    assert_eq!(command(&mut fw, &mut drive, &mut toggles, &invalid_block()), Handshake::Ack);
    assert_eq!(fw.host_out(EP, &test_unit_ready(2)), Handshake::Stall, "OUT halted");
    assert_eq!(fw.host_in(EP), Handshake::Stall, "IN halted");
    assert!(
        fw.control_no_data(&mut [&mut toggles, &mut drive], BOMSR),
        "storage reset request answered"
    );
    for (index, direction_in) in [(0x01u8, false), (0x81, true)] {
        assert!(fw.control_no_data(&mut [&mut toggles, &mut drive], clear_halt(index)));
        fw.model().host_clear_halt(EP, direction_in);
    }
    assert_eq!(
        command(&mut fw, &mut drive, &mut toggles, &test_unit_ready(3)),
        Handshake::Ack,
        "command after the reset is kept"
    );
    assert!(is_csw_passed(&status_block(&mut fw), 3), "and answered");
}

#[test]
fn without_the_storage_reset_the_drive_stays_halted() {
    let (mut fw, mut drive, mut toggles) = boot();
    assert_eq!(command(&mut fw, &mut drive, &mut toggles, &invalid_block()), Handshake::Ack);
    for (index, direction_in) in [(0x01u8, false), (0x81, true)] {
        assert!(fw.control_no_data(&mut [&mut toggles, &mut drive], clear_halt(index)));
        fw.model().host_clear_halt(EP, direction_in);
    }
    // the clears alone unstall the endpoints, but the drive is still waiting for the reset: the next poll halts them again
    fw.pass_with(&mut [&mut toggles, &mut drive], 1000);
    assert_eq!(fw.host_out(EP, &test_unit_ready(4)), Handshake::Stall);
}

#[test]
fn without_the_toggle_class_the_command_after_the_reset_is_lost() {
    let (mut fw, mut drive, _toggles) = boot();
    assert_eq!(fw.host_out(EP, &invalid_block()), Handshake::Ack);
    fw.pass_with(&mut [&mut drive], 1000);
    assert!(fw.control_no_data(&mut [&mut drive], BOMSR));
    for (index, direction_in) in [(0x01u8, false), (0x81, true)] {
        assert!(fw.control_no_data(&mut [&mut drive], clear_halt(index)));
        fw.model().host_clear_halt(EP, direction_in);
    }
    assert_eq!(fw.host_out(EP, &test_unit_ready(5)), Handshake::Discarded);
}
