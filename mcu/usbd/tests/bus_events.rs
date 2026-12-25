//! Bus events that arrive between two polls: the bus ends in the state of the newest one, and a
//! bus reset is never lost.

mod model;

use model::fw::{Fw, PASS_US};
use model::{SetupBlockedWhen, SetupWhileRxPending, Variant};
use usb_device::device::UsbDeviceState;
use usbd::Hardware;
use usbd::registers::{CONTROL, CONTROL_FORCE_SUSPEND};

const VERIFIED_HARDWARE: Variant = Variant {
    setup: SetupWhileRxPending::AcceptUnflagged,
    blocked_when: SetupBlockedWhen::RxPending,
};

fn boot() -> Fw {
    let mut fw = Fw::boot(VERIFIED_HARDWARE);
    fw.bus_reset();
    assert!(fw.get_device_descriptor());
    polls(&mut fw); // the last status packet: traffic after a suspend would end it
    fw
}

/// Enough polls for every latched event (one per poll).
fn polls(fw: &mut Fw) {
    for _ in 0..4 {
        fw.pass(PASS_US);
    }
}

fn assert_live(fw: &mut Fw) {
    polls(fw);
    assert_ne!(fw.state(), UsbDeviceState::Suspend, "a live bus is not suspended");
    assert_eq!(fw.model().read_register(CONTROL) & CONTROL_FORCE_SUSPEND, 0, "peripheral awake");
    assert!(fw.get_device_descriptor(), "the device answers");
}

#[test]
fn suspend_then_reset_before_one_poll_ends_live() {
    let mut fw = boot();
    let resets = fw.model().resets_answered();
    fw.suspend();
    fw.model().host_bus_reset();
    fw.interrupt();
    assert_live(&mut fw);
    assert_eq!(fw.model().resets_answered(), resets + 1);
}

#[test]
fn suspend_then_resume_before_one_poll_ends_live() {
    let mut fw = boot();
    fw.suspend();
    fw.resume();
    assert_live(&mut fw);
}

/// The interrupt entry was late (the rescue calls it from its loop): one entry finds both flags.
#[test]
fn suspend_and_reset_in_one_interrupt_entry_end_live() {
    let mut fw = boot();
    fw.model().host_suspend();
    fw.model().host_bus_reset();
    fw.interrupt();
    assert_live(&mut fw);
}

#[test]
fn reset_then_suspend_before_one_poll_suspends_and_keeps_the_reset() {
    let mut fw = boot();
    let resets = fw.model().resets_answered();
    fw.model().host_bus_reset();
    fw.interrupt();
    fw.suspend();
    polls(&mut fw);
    assert_eq!(fw.state(), UsbDeviceState::Suspend);
    assert_eq!(fw.model().resets_answered(), resets + 1, "the reset is answered first");
    fw.resume();
    assert_live(&mut fw);
}

#[test]
fn resume_then_suspend_before_one_poll_suspends() {
    let mut fw = boot();
    let force_suspend = |fw: &mut Fw| fw.model().read_register(CONTROL) & CONTROL_FORCE_SUSPEND;
    fw.suspend();
    polls(&mut fw);
    assert_eq!(fw.state(), UsbDeviceState::Suspend);
    assert_ne!(force_suspend(&mut fw), 0, "the first suspend stopped the peripheral");
    // the resume (clears FSUSP) and the suspend that follows are both latched before one poll: only the second one is
    // seen after the polls, so a driver that drops either latch leaves the peripheral awake
    fw.resume();
    fw.suspend();
    polls(&mut fw);
    assert_eq!(fw.state(), UsbDeviceState::Suspend);
    assert_ne!(force_suspend(&mut fw), 0, "the newest suspend stopped the peripheral again");
    fw.resume();
    assert_live(&mut fw);
}
