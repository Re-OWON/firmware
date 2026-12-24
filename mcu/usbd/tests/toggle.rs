//! Data toggles of the bulk endpoints (register model with DTOG bits and a host that keeps its own toggle):
//! - CLEAR_FEATURE(ENDPOINT_HALT) and SET_CONFIGURATION put the toggle back to DATA0 (`usbd::ToggleReset`); without the
//!   class the next packet after an odd count is lost as a repeat (the `without_the_class_*` controls);
//! - a normal unstall of an endpoint that is not halted (usbd-storage does it after every command status) keeps it;
//! - endpoint 0 is not touched by either request.

mod model;

use model::fw::{Bus, Fw, allocator};
use model::{Handshake, SetupBlockedWhen, SetupWhileRxPending, Variant};
use usb_device::UsbError;
use usb_device::class::UsbClass;
use usb_device::endpoint::{EndpointIn, EndpointOut};
use usbd::registers::{EP_TOGGLE_TX, endpoint_register, epr_unchanged};
use usbd::{Hardware, ToggleReset};

const VARIANT: Variant = Variant {
    setup: SetupWhileRxPending::AcceptUnflagged,
    blocked_when: SetupBlockedWhen::RxPending,
};

/// A class with one Bulk-OUT and one Bulk-IN endpoint, nothing else.
struct Bulk {
    out: EndpointOut<'static, Bus>,
    inp: EndpointIn<'static, Bus>,
}

impl UsbClass<Bus> for Bulk {}

const OUT_EP: usize = 1;

fn boot() -> (Fw, Bulk, ToggleReset<'static, model::UsbdModel>) {
    let (peripheral, bus) = allocator(VARIANT);
    let class = Bulk { out: bus.bulk(64), inp: bus.bulk(64) };
    let mut fw = Fw::build(peripheral, bus);
    fw.bus_reset();
    assert_eq!(class.out.address().index(), OUT_EP);
    assert_eq!(class.inp.address().index(), OUT_EP);
    (fw, class, ToggleReset::new(peripheral))
}

fn clear_halt(index: u8) -> [u8; 8] {
    [0x02, 0x01, 0, 0, index, 0, 0, 0] // standard, endpoint recipient, CLEAR_FEATURE, ENDPOINT_HALT
}

const SET_CONFIGURATION_1: [u8; 8] = [0x00, 0x09, 1, 0, 0, 0, 0, 0];

/// One packet each way: both toggles are DATA1 afterwards (an odd count).
fn one_packet_each_way(fw: &mut Fw, class: &mut Bulk, classes_tail: &mut dyn UsbClass<Bus>) {
    assert_eq!(fw.host_out(OUT_EP, &[1; 8]), Handshake::Ack);
    fw.pass_with(&mut [classes_tail], 1000);
    let mut buf = [0u8; 64];
    assert_eq!(class.out.read(&mut buf), Ok(8));
    assert_eq!(class.inp.write(&[2; 8]), Ok(8));
    assert_eq!(fw.host_in(OUT_EP), Handshake::Data(vec![2; 8]));
    assert_eq!(
        fw.model().device_toggles(OUT_EP),
        (true, true),
        "DATA1 expected next, both directions"
    );
}

#[test]
fn clear_halt_resets_both_directions() {
    let (mut fw, mut class, mut toggles) = boot();
    one_packet_each_way(&mut fw, &mut class, &mut toggles);
    // the class halts both endpoints (an invalid command), the host clears each halt
    class.out.stall();
    class.inp.stall();
    assert_eq!(fw.host_out(OUT_EP, &[3; 8]), Handshake::Stall);
    assert_eq!(fw.host_in(OUT_EP), Handshake::Stall);
    for (index, direction_in) in [(0x01u8, false), (0x81, true)] {
        assert!(
            fw.control_no_data(&mut [&mut toggles, &mut class], clear_halt(index)),
            "request {index:#x}"
        );
        fw.model().host_clear_halt(OUT_EP, direction_in);
    }
    assert_eq!(
        fw.model().device_toggles(OUT_EP),
        (false, false),
        "DATA0 after the halt is cleared"
    );
    assert_eq!(fw.host_out(OUT_EP, &[4; 8]), Handshake::Ack, "first packet after the halt is kept");
    let mut buf = [0u8; 64];
    assert_eq!(class.out.read(&mut buf), Ok(8));
    assert_eq!(class.inp.write(&[5; 8]), Ok(8));
    assert_eq!(fw.host_in(OUT_EP), Handshake::Data(vec![5; 8]), "and the first packet to the host");
}

#[test]
fn without_the_class_the_first_packet_after_the_halt_is_lost() {
    let (mut fw, mut class, mut toggles) = boot();
    one_packet_each_way(&mut fw, &mut class, &mut toggles);
    class.out.stall();
    class.inp.stall();
    for (index, direction_in) in [(0x01u8, false), (0x81, true)] {
        assert!(fw.control_no_data(&mut [&mut class], clear_halt(index)), "request {index:#x}");
        fw.model().host_clear_halt(OUT_EP, direction_in);
    }
    assert_eq!(
        fw.host_out(OUT_EP, &[4; 8]),
        Handshake::Discarded,
        "the device still expects DATA1"
    );
    assert_eq!(class.inp.write(&[5; 8]), Ok(8));
    assert_eq!(
        fw.host_in(OUT_EP),
        Handshake::Discarded,
        "the device sends DATA1, the host expects DATA0"
    );
}

#[test]
fn unstall_of_a_running_endpoint_keeps_the_toggle() {
    let (mut fw, mut class, mut toggles) = boot();
    one_packet_each_way(&mut fw, &mut class, &mut toggles);
    // usbd-storage: unstall() on both endpoints after every command status
    class.out.unstall();
    class.inp.unstall();
    assert_eq!(fw.model().device_toggles(OUT_EP), (true, true));
    assert_eq!(fw.host_out(OUT_EP, &[4; 8]), Handshake::Ack, "the host continues with DATA1");
    let mut buf = [0u8; 64];
    assert_eq!(class.out.read(&mut buf), Ok(8));
    assert_eq!(class.inp.write(&[5; 8]), Ok(8));
    assert_eq!(fw.host_in(OUT_EP), Handshake::Data(vec![5; 8]));
    assert_eq!(class.out.read(&mut buf), Err(UsbError::WouldBlock));
}

#[test]
fn clear_halt_of_a_running_endpoint_resets_it() {
    // Linux usbtmc INITIATE_CLEAR / clear_halt on an endpoint that is not halted
    let (mut fw, mut class, mut toggles) = boot();
    one_packet_each_way(&mut fw, &mut class, &mut toggles);
    assert!(fw.control_no_data(&mut [&mut toggles, &mut class], clear_halt(0x01)));
    assert!(fw.control_no_data(&mut [&mut toggles, &mut class], clear_halt(0x81)));
    assert_eq!(fw.model().device_toggles(OUT_EP), (false, false));
}

#[test]
fn set_configuration_resets_all_bulk_toggles() {
    let (mut fw, mut class, mut toggles) = boot();
    one_packet_each_way(&mut fw, &mut class, &mut toggles);
    assert!(fw.control_no_data(&mut [&mut toggles, &mut class], SET_CONFIGURATION_1));
    fw.model().host_set_configuration();
    assert_eq!(fw.model().device_toggles(OUT_EP), (false, false));
    assert_eq!(fw.host_out(OUT_EP, &[4; 8]), Handshake::Ack);
    assert_eq!(class.inp.write(&[5; 8]), Ok(8));
    assert_eq!(fw.host_in(OUT_EP), Handshake::Data(vec![5; 8]));
}

#[test]
fn without_the_class_set_configuration_leaves_the_toggle() {
    let (mut fw, mut class, mut toggles) = boot();
    one_packet_each_way(&mut fw, &mut class, &mut toggles);
    assert!(fw.control_no_data(&mut [&mut class], SET_CONFIGURATION_1));
    fw.model().host_set_configuration();
    assert_eq!(fw.host_out(OUT_EP, &[4; 8]), Handshake::Discarded);
}

#[test]
fn endpoint_zero_keeps_its_toggle() {
    let (mut fw, mut class, mut toggles) = boot();
    // DTOG_TX of EP0 = 1 (the data stage of a control IN leaves it so): written as a toggle request
    let hardware = fw.model();
    let epr = hardware.endpoint_register(0);
    hardware.write_register(endpoint_register(0), epr_unchanged(epr) | EP_TOGGLE_TX);
    let before = fw.model().device_toggles(0);
    assert_eq!(before.1, true);
    for request in [clear_halt(0x00), clear_halt(0x80), SET_CONFIGURATION_1] {
        assert!(fw.control_no_data(&mut [&mut toggles, &mut class], request), "{request:?}");
        assert_eq!(fw.model().device_toggles(0), before, "{request:?}");
    }
}
