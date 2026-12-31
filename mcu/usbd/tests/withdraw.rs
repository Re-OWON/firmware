//! `Peripheral::withdraw_in_packet`: a Bulk-IN packet nobody reads any more is taken back. A fault
//! here is a PC that gets the old answer, or none, after a read that timed out.

mod model;

use model::fw::{Bus, Fw, allocator};
use model::{Handshake, SetupBlockedWhen, SetupWhileRxPending, Variant};
use usb_device::endpoint::EndpointIn;

const VARIANT: Variant = Variant {
    setup: SetupWhileRxPending::AcceptUnflagged,
    blocked_when: SetupBlockedWhen::RxPending,
};

fn boot() -> (Fw, EndpointIn<'static, Bus>, usize) {
    let (peripheral, bus) = allocator(VARIANT);
    let endpoint: EndpointIn<'static, Bus> = bus.bulk(64);
    let mut fw = Fw::build(peripheral, bus);
    fw.bus_reset();
    let index = endpoint.address().index();
    (fw, endpoint, index)
}

/// The host sees NAK, then the packet written next: with either toggle, which stays as it was.
#[test]
fn the_host_gets_the_next_packet_instead() {
    let (mut fw, endpoint, index) = boot();
    for round in 0..2u8 {
        assert!(!fw.peripheral().withdraw_in_packet(endpoint.address()), "nothing loaded");
        assert_eq!(endpoint.write(&[1; 64]), Ok(64));
        assert!(fw.peripheral().withdraw_in_packet(endpoint.address()));
        assert_eq!(fw.host_in(index), Handshake::Nak);
        assert_eq!(endpoint.write(&[round; 8]), Ok(8));
        assert_eq!(fw.host_in(index), Handshake::Data(vec![round; 8]), "not a repeat");
    }
}

/// The host takes the packet between the driver's read of the endpoint register and its write: the
/// old packet is not sent again, and the next one is not dropped as a repeat.
#[test]
fn a_packet_taken_at_that_moment_is_not_sent_twice() {
    let (mut fw, endpoint, index) = boot();
    assert_eq!(endpoint.write(&[1; 8]), Ok(8));
    fw.model().before_next_register_write(move |model| {
        assert_eq!(model.host_in(index), Handshake::Data(vec![1; 8]));
    });
    assert!(fw.peripheral().withdraw_in_packet(endpoint.address()));
    fw.interrupt();
    assert_eq!(fw.host_in(index), Handshake::Nak);
    assert_eq!(endpoint.write(&[2; 8]), Ok(8));
    assert_eq!(fw.host_in(index), Handshake::Data(vec![2; 8]));
}
