//! OUT packet handling of the interrupt-time capture.
//! - held Bulk-OUT packet: one interrupt entry clears the pending interrupt (no storm while the
//!   class holds the packet), the host is NAKed meanwhile, the packet is readable later and the
//!   endpoint re-armed by that read;
//! - `read()` checks the length before consuming: a too-small buffer gets BufferOverflow and the
//!   packet stays;
//! - an EP0 SETUP stored during the copy of the previous SETUP: `read()` returns WouldBlock, the
//!   newer SETUP is delivered next; the same for the copy of a control data packet.
//!   (Under the `RxPendingOrNak` trigger of the unverified
//!   assumption in model/mod.rs, such a SETUP would be stored unflagged and not detected; it needs
//!   a host abort within one 8-byte copy.)

mod model;

use model::fw::{DEVICE_DESCRIPTOR_LENGTH, Fw, GET_DEVICE_DESCRIPTOR, PASS_US, allocator};
use model::{Handshake, SetupBlockedWhen, SetupWhileRxPending, Variant};
use usb_device::class::{ControlOut, UsbClass};
use usb_device::endpoint::EndpointAddress;
use usb_device::{UsbError, endpoint::EndpointOut};

use model::fw::Bus;

const VERIFIED_HARDWARE: Variant = Variant {
    setup: SetupWhileRxPending::AcceptUnflagged,
    blocked_when: SetupBlockedWhen::RxPending,
};

/// A class with one Bulk-OUT endpoint that reads only when the test says so.
struct HeldBulkOut {
    ep: EndpointOut<'static, Bus>,
    endpoint_out_calls: u32,
}

impl UsbClass<Bus> for HeldBulkOut {
    fn endpoint_out(&mut self, addr: EndpointAddress) {
        if addr == self.ep.address() {
            self.endpoint_out_calls += 1;
        }
    }
}

fn boot_with_bulk_out() -> (Fw, HeldBulkOut) {
    let (peripheral, bus) = allocator(VERIFIED_HARDWARE);
    let class = HeldBulkOut { ep: bus.bulk(64), endpoint_out_calls: 0 };
    let mut fw = Fw::build(peripheral, bus);
    fw.bus_reset();
    (fw, class)
}

fn packet(seed: u8) -> Vec<u8> {
    (0..64).map(|i| seed.wrapping_add(i)).collect()
}

#[test]
fn held_bulk_out_packet() {
    let (mut fw, mut class) = boot_with_bulk_out();
    let ep = class.ep.address().index();
    let entries = fw.interrupt_entries;
    assert_eq!(fw.host_out(ep, &packet(1)), Handshake::Ack);
    assert_eq!(fw.interrupt_entries, entries + 1, "one interrupt entry");
    assert!(!fw.model().interrupt_requested(), "interrupt line released while the packet is held");
    for _ in 0..5 {
        fw.pass_with(&mut [&mut class], PASS_US);
    }
    assert_eq!(class.endpoint_out_calls, 5, "reported on every pass until read");
    assert_eq!(fw.host_out(ep, &packet(2)), Handshake::Nak, "host NAKed while the packet is held");

    let mut buf = [0u8; 64];
    assert_eq!(class.ep.read(&mut buf), Ok(64));
    assert_eq!(buf.to_vec(), packet(1));
    assert_eq!(class.ep.read(&mut buf), Err(UsbError::WouldBlock), "consumed once");
    assert_eq!(fw.host_out(ep, &packet(2)), Handshake::Ack, "re-armed by the read");
    assert_eq!(class.ep.read(&mut buf), Ok(64));
    assert_eq!(buf.to_vec(), packet(2));
    assert_eq!(fw.interrupt_left_requested, 0);
}

#[test]
fn read_checks_length_before_consuming() {
    let (mut fw, class) = boot_with_bulk_out();
    let ep = class.ep.address().index();
    assert_eq!(fw.host_out(ep, &packet(7)), Handshake::Ack);
    let mut small = [0u8; 8];
    assert_eq!(class.ep.read(&mut small), Err(UsbError::BufferOverflow));
    assert_eq!(fw.host_out(ep, &packet(8)), Handshake::Nak, "not re-armed by the failed read");
    let mut buf = [0u8; 64];
    assert_eq!(class.ep.read(&mut buf), Ok(64), "packet kept after the failed read");
    assert_eq!(buf.to_vec(), packet(7));
}

/// A class that notes the control writes it gets.
#[derive(Default)]
struct ControlWrites(Vec<Vec<u8>>);

impl UsbClass<Bus> for ControlWrites {
    fn control_out(&mut self, xfer: ControlOut<Bus>) {
        self.0.push(xfer.data().to_vec());
        let _ = xfer.accept();
    }
}

#[test]
fn setup_stored_during_control_data_copy() {
    // a class request with 7 data bytes (the length of CDC SET_LINE_CODING)
    let control_write = [0x21, 0x20, 0, 0, 0, 0, 7, 0];
    for aborted in [false, true] {
        let mut fw = Fw::boot(VERIFIED_HARDWARE);
        fw.bus_reset();
        let mut class = ControlWrites::default();
        assert_eq!(fw.host_setup(control_write), Handshake::Ack);
        fw.pass_with(&mut [&mut class], PASS_US);
        if aborted {
            fw.model().setup_during_next_copy(GET_DEVICE_DESCRIPTOR);
        }
        assert_eq!(fw.host_out(0, &[1, 2, 3, 4, 5, 6, 7]), Handshake::Ack);
        fw.pass_with(&mut [&mut class], PASS_US);
        if !aborted {
            assert_eq!(class.0, [[1, 2, 3, 4, 5, 6, 7]]);
            continue;
        }
        assert!(class.0.is_empty(), "mixed bytes reached the class: {:?}", class.0);
        fw.interrupt(); // the newer SETUP's CTR_RX, after the critical section
        let data = fw.finish_control_in(GET_DEVICE_DESCRIPTOR, true, DEVICE_DESCRIPTOR_LENGTH);
        assert!(model::fw::is_device_descriptor(&data), "the newer SETUP is answered: {data:?}");
    }
}

#[test]
fn setup_stored_during_setup_copy() {
    let mut fw = Fw::boot(VERIFIED_HARDWARE);
    fw.bus_reset();
    // GET_STATUS(DEVICE); the host aborts it with GET_DESCRIPTOR(DEVICE) while the driver copies
    // the first SETUP
    let get_status = [0x80, 0x00, 0, 0, 0, 0, 2, 0];
    fw.model().setup_during_next_copy(GET_DEVICE_DESCRIPTOR);
    assert_eq!(fw.host_setup(get_status), Handshake::Ack);
    fw.pass(PASS_US); // handle_setup: read() sees CTR_RX again after the copy -> WouldBlock
    assert_eq!(fw.peripheral().ep0_counters().setups, 1);
    fw.interrupt(); // the newer SETUP's CTR_RX, after the critical section
    assert_eq!(fw.peripheral().ep0_counters().setups, 2);
    let data = fw.finish_control_in(GET_DEVICE_DESCRIPTOR, true, DEVICE_DESCRIPTOR_LENGTH);
    assert!(model::fw::is_device_descriptor(&data), "the newer SETUP is answered: {data:?}");
    assert!(fw.get_device_descriptor(), "EP0 alive afterwards");
}
