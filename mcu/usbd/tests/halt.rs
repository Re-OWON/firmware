//! A halt (STALL) and the packet buffers are kept apart: reading or writing does not end a halt,
//! and the end of a halt does not give a buffer with an unread packet back to the host.
//! The host chooses the endpoint of SET_FEATURE / CLEAR_FEATURE(ENDPOINT_HALT): a number or
//! direction without a buffer reaches no register.

mod model;

use model::fw::{Bus, DEVICE_DESCRIPTOR_LENGTH, Fw, GET_DEVICE_DESCRIPTOR, PASS_US, allocator};
use model::{Handshake, SetupBlockedWhen, SetupWhileRxPending, Variant};
use usb_device::UsbError;
use usb_device::endpoint::{EndpointIn, EndpointOut};
use usbd::Hardware;
use usbd::registers::CONTROL;

const VERIFIED_HARDWARE: Variant = Variant {
    setup: SetupWhileRxPending::AcceptUnflagged,
    blocked_when: SetupBlockedWhen::RxPending,
};

struct Endpoints {
    fw: Fw,
    out: EndpointOut<'static, Bus>,
    in_: EndpointIn<'static, Bus>,
}

fn boot() -> Endpoints {
    let (peripheral, bus) = allocator(VERIFIED_HARDWARE);
    let (out, in_) = (bus.bulk(64), bus.bulk(64));
    let mut fw = Fw::build(peripheral, bus);
    fw.bus_reset();
    Endpoints { fw, out, in_ }
}

#[test]
fn a_read_after_the_halt_keeps_the_halt() {
    let Endpoints { mut fw, out, .. } = boot();
    let ep = out.address().index();
    let mut buf = [0u8; 64];
    assert_eq!(fw.host_out(ep, &[1; 64]), Handshake::Ack);
    assert_eq!(out.read(&mut buf), Ok(64));
    assert_eq!(fw.host_out(ep, &[2; 64]), Handshake::Ack, "waits before the halt");
    out.stall();
    assert_eq!(out.read(&mut buf), Ok(64));
    assert_eq!(buf, [2; 64]);
    assert_eq!(fw.host_out(ep, &[3; 64]), Handshake::Stall, "still halted");
    out.unstall();
    assert_eq!(fw.host_out(ep, &[3; 64]), Handshake::Ack, "open after the halt");
}

#[test]
fn the_end_of_a_halt_keeps_an_unread_packet() {
    let Endpoints { mut fw, out, .. } = boot();
    let ep = out.address().index();
    let mut buf = [0u8; 64];
    assert_eq!(fw.host_out(ep, &[1; 64]), Handshake::Ack);
    out.stall();
    out.unstall();
    assert_eq!(fw.host_out(ep, &[2; 64]), Handshake::Nak, "the buffer is not free yet");
    assert_eq!(out.read(&mut buf), Ok(64));
    assert_eq!(buf, [1; 64]);
    assert_eq!(fw.host_out(ep, &[2; 64]), Handshake::Ack);
}

/// The rescue calls the interrupt entry from its loop: the packet may not be latched yet.
#[test]
fn the_end_of_a_halt_keeps_a_packet_the_interrupt_entry_has_not_seen() {
    let Endpoints { mut fw, out, .. } = boot();
    let ep = out.address().index();
    let mut buf = [0u8; 64];
    assert_eq!(fw.model().host_out(ep, &[1; 64]), Handshake::Ack);
    out.stall();
    out.unstall();
    assert_eq!(fw.model().host_out(ep, &[2; 64]), Handshake::Nak, "the buffer is not free yet");
    fw.interrupt();
    assert_eq!(out.read(&mut buf), Ok(64));
    assert_eq!(buf, [1; 64]);
}

#[test]
fn a_write_does_not_end_a_halt() {
    let Endpoints { mut fw, in_, .. } = boot();
    let ep = in_.address().index();
    in_.stall();
    assert_eq!(in_.write(&[1; 8]), Err(UsbError::WouldBlock));
    assert_eq!(fw.host_in(ep), Handshake::Stall, "still halted");
    in_.unstall();
    assert_eq!(fw.host_in(ep), Handshake::Nak, "nothing was loaded");
    assert_eq!(in_.write(&[1; 8]), Ok(8));
    assert_eq!(fw.host_in(ep), Handshake::Data(vec![1; 8]));
}

/// EP0 ends its halt with the next SETUP (USB 2.0 8.5.3.4), not with a CLEAR_FEATURE.
#[test]
fn endpoint_zero_answers_the_request_after_a_refused_one() {
    let Endpoints { mut fw, .. } = boot();
    let vendor_request = [0xC0, 0x55, 0, 0, 0, 0, 8, 0];
    assert_eq!(fw.host_setup(vendor_request), Handshake::Ack);
    fw.pass(PASS_US);
    assert_eq!(fw.host_in(0), Handshake::Stall);
    assert_eq!(fw.host_setup(GET_DEVICE_DESCRIPTOR), Handshake::Ack);
    let data = fw.finish_control_in(GET_DEVICE_DESCRIPTOR, true, DEVICE_DESCRIPTOR_LENGTH);
    assert!(model::fw::is_device_descriptor(&data), "{data:?}");
}

/// Endpoint registers 1 to 7 and the control register (endpoint 0 changes with every request).
fn registers_beyond_endpoint_zero(fw: &Fw) -> Vec<u16> {
    let mut registers: Vec<u16> = (1..8).map(|ep| fw.model().endpoint_register(ep)).collect();
    registers.push(fw.model().read_register(CONTROL));
    registers
}

/// GET_STATUS(endpoint): bit 0 = halted.
fn endpoint_status(fw: &mut Fw, index: u8) -> Option<Vec<u8>> {
    let request = [0x82, 0x00, 0, 0, index, 0, 2, 0];
    let acked = fw.host_setup(request) == Handshake::Ack;
    fw.finish_control_in(request, acked, 2)
}

/// 5 and 15: no class uses them; 0x85: the IN direction of 5.
#[test]
fn a_halt_request_for_an_endpoint_nobody_allocated_changes_no_register() {
    for index in [0x05u8, 0x85, 0x0f, 0x8f] {
        let Endpoints { mut fw, out, .. } = boot();
        let before = registers_beyond_endpoint_zero(&fw);
        for feature in [0x03u8, 0x01] {
            let request = [0x02, feature, 0, 0, index, 0, 0, 0];
            assert!(fw.control_no_data(&mut [], request), "{request:?}");
            assert_eq!(registers_beyond_endpoint_zero(&fw), before, "{request:?}");
        }
        assert_eq!(endpoint_status(&mut fw, index), Some(vec![0, 0]), "{index:#x} is not halted");
        assert_eq!(fw.host_out(out.address().index(), &[1; 8]), Handshake::Ack, "{index:#x}");
    }
}

/// Endpoint 1 has an OUT buffer only: the IN direction of the number is no endpoint.
#[test]
fn a_halt_request_for_a_direction_without_a_buffer_changes_no_register() {
    let (peripheral, bus) = allocator(VERIFIED_HARDWARE);
    let out = bus.bulk::<usb_device::endpoint::Out>(64);
    let mut fw = Fw::build(peripheral, bus);
    fw.bus_reset();
    let before = registers_beyond_endpoint_zero(&fw);
    for feature in [0x03u8, 0x01] {
        let request = [0x02, feature, 0, 0, 0x81, 0, 0, 0];
        assert!(fw.control_no_data(&mut [], request), "{request:?}");
        assert_eq!(registers_beyond_endpoint_zero(&fw), before, "{request:?}");
    }
    assert_eq!(endpoint_status(&mut fw, 0x81), Some(vec![0, 0]));
    assert_eq!(fw.host_out(out.address().index(), &[1; 8]), Handshake::Ack);
}
