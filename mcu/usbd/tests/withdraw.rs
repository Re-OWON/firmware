//! `Peripheral::withdraw_on_out`: a Bulk-IN packet nobody reads any more is taken back when the
//! next Bulk-OUT packet comes. A fault here is a PC that gets the old answer, or none, after a read
//! that timed out.

mod model;

use model::fw::{Bus, Fw, allocator};
use model::{Handshake, SetupBlockedWhen, SetupWhileRxPending, Variant};
use usb_device::UsbError;
use usb_device::endpoint::{EndpointIn, EndpointOut};

const VARIANT: Variant = Variant {
    setup: SetupWhileRxPending::AcceptUnflagged,
    blocked_when: SetupBlockedWhen::RxPending,
};

struct Endpoints {
    bulk_out: EndpointOut<'static, Bus>,
    bulk_in: EndpointIn<'static, Bus>,
    index: usize,
}

fn boot() -> (Fw, Endpoints) {
    let (peripheral, bus) = allocator(VARIANT);
    let bulk_out: EndpointOut<'static, Bus> = bus.bulk(64);
    let bulk_in: EndpointIn<'static, Bus> = bus.bulk(64);
    let index = bulk_in.address().index();
    assert_eq!(bulk_out.address().index(), index);
    peripheral.withdraw_on_out(bulk_in.address());
    let mut fw = Fw::build(peripheral, bus);
    fw.bus_reset();
    (fw, Endpoints { bulk_out, bulk_in, index })
}

/// The host sees NAK at once, then the packet written next: with either toggle, which stays as it
/// was.
#[test]
fn the_host_gets_the_next_packet_instead() {
    let (mut fw, ep) = boot();
    let address = ep.bulk_in.address();
    for round in 0..2u8 {
        assert_eq!(ep.bulk_in.write(&[1; 64]), Ok(64));
        assert_eq!(fw.host_out(ep.index, &[round; 12]), Handshake::Ack);
        assert_eq!(fw.host_in(ep.index), Handshake::Nak);
        assert!(fw.peripheral().in_packet_waiting(address), "not collected");
        assert_eq!(ep.bulk_out.read(&mut [0; 64]), Ok(12));
        assert!(fw.peripheral().take_withdrawn(address));
        assert!(!fw.peripheral().take_withdrawn(address), "told once");
        assert_eq!(ep.bulk_in.write(&[round; 8]), Ok(8));
        assert_eq!(fw.host_in(ep.index), Handshake::Data(vec![round; 8]), "not a repeat");
        assert!(!fw.peripheral().in_packet_waiting(address), "collected");
    }
}

/// The host takes the packet between the interrupt entry's read of the endpoint register and its
/// write: the old packet is not sent again, and the next one is not dropped as a repeat.
#[test]
fn a_packet_taken_at_that_moment_is_not_sent_twice() {
    let (mut fw, ep) = boot();
    let index = ep.index;
    assert_eq!(ep.bulk_in.write(&[1; 8]), Ok(8));
    fw.model().before_next_register_write(move |model| {
        assert_eq!(model.host_in(index), Handshake::Data(vec![1; 8]));
    });
    assert_eq!(fw.host_out(index, &[0; 12]), Handshake::Ack);
    assert_eq!(fw.host_in(index), Handshake::Nak);
    assert_eq!(ep.bulk_out.read(&mut [0; 64]), Ok(12));
    fw.peripheral().take_withdrawn(ep.bulk_in.address());
    assert_eq!(ep.bulk_in.write(&[2; 8]), Ok(8));
    assert_eq!(fw.host_in(index), Handshake::Data(vec![2; 8]));
}

/// A packet built before the driver has read the host's next one is old already: it is not loaded,
/// be the host's packet latched or come in during the copy.
#[test]
fn no_old_packet_is_loaded_behind_an_unread_one() {
    let (mut fw, ep) = boot();
    let index = ep.index;
    assert_eq!(fw.host_out(index, &[0; 12]), Handshake::Ack);
    assert_eq!(ep.bulk_in.write(&[1; 8]), Err(UsbError::WouldBlock));
    assert_eq!(ep.bulk_out.read(&mut [0; 64]), Ok(12));
    fw.model().during_next_copy(move |model| {
        assert_eq!(model.host_out(index, &[0; 12]), Handshake::Ack);
    });
    assert_eq!(ep.bulk_in.write(&[1; 8]), Err(UsbError::WouldBlock));
    fw.interrupt();
    assert_eq!(fw.host_in(index), Handshake::Nak);
    assert_eq!(ep.bulk_out.read(&mut [0; 64]), Ok(12));
    assert_eq!(ep.bulk_in.write(&[2; 8]), Ok(8));
    assert_eq!(fw.host_in(index), Handshake::Data(vec![2; 8]));
}
