//! SET_INTERFACE (alternate setting 0) puts the data toggles of that interface's endpoints back to
//! DATA0, as the host does with its own (USB 2.0 9.1.1.5); the other interfaces keep theirs.

mod model;

use model::fw::{Bus, Fw, allocator};
use model::{Handshake, SetupBlockedWhen, SetupWhileRxPending, Variant};
use usb_device::class_prelude::*;

const VARIANT: Variant = Variant {
    setup: SetupWhileRxPending::AcceptUnflagged,
    blocked_when: SetupBlockedWhen::RxPending,
};

/// Class-specific descriptor whose bytes look like an endpoint descriptor of endpoint 1.
const FUNCTIONAL_DESCRIPTOR: u8 = 0x24;

/// An interface with a bulk pair.
struct BulkInterface {
    number: InterfaceNumber,
    out: EndpointOut<'static, Bus>,
    inp: EndpointIn<'static, Bus>,
}

impl BulkInterface {
    fn new(bus: &'static UsbBusAllocator<Bus>) -> Self {
        BulkInterface { number: bus.interface(), out: bus.bulk(64), inp: bus.bulk(64) }
    }

    fn ep(&self) -> usize {
        self.out.address().index()
    }
}

impl UsbClass<Bus> for BulkInterface {
    fn get_configuration_descriptors(
        &self,
        writer: &mut DescriptorWriter,
    ) -> usb_device::Result<()> {
        writer.interface(self.number, 0xff, 0, 0)?;
        writer.write(FUNCTIONAL_DESCRIPTOR, &[1, 7, 5, 0x01, 7, 5, 0x81])?;
        writer.endpoint(&self.out)?;
        writer.endpoint(&self.inp)
    }
}

/// Two interfaces, enumerated: the host has read the configuration descriptor.
fn enumerated() -> (Fw, BulkInterface, BulkInterface) {
    let (peripheral, bus) = allocator(VARIANT);
    let mut first = BulkInterface::new(bus);
    let mut second = BulkInterface::new(bus);
    let mut fw = Fw::build(peripheral, bus);
    fw.bus_reset();
    let whole = read_configuration(&mut fw, &mut [&mut first, &mut second], 255);
    assert_eq!(whole.len(), usize::from(whole[2]), "wTotalLength");
    (fw, first, second)
}

/// GET_DESCRIPTOR(CONFIGURATION) of `length` bytes, the classes polled on every pass.
fn read_configuration(fw: &mut Fw, classes: &mut [&mut dyn UsbClass<Bus>], length: u8) -> Vec<u8> {
    assert_eq!(fw.host_setup([0x80, 0x06, 0, 2, 0, 0, length, 0]), Handshake::Ack);
    let mut data = Vec::new();
    loop {
        fw.pass_with(classes, 1000);
        let Handshake::Data(packet) = fw.host_in(0) else { panic!("no data") };
        data.extend_from_slice(&packet);
        if packet.len() < 8 || data.len() >= usize::from(length) {
            break;
        }
    }
    fw.pass_with(classes, 1000);
    assert_eq!(fw.host_out(0, &[]), Handshake::Ack);
    fw.pass_with(classes, 1000);
    data
}

fn set_interface(alternate: u8, interface: u8) -> [u8; 8] {
    [0x01, 0x0b, alternate, 0, interface, 0, 0, 0]
}

/// One packet each way: both toggles of the pair are DATA1 afterwards.
fn one_packet_each_way(fw: &mut Fw, class: &mut BulkInterface) {
    let ep = class.ep();
    exchange(fw, class);
    assert_eq!(fw.model().device_toggles(ep), (true, true));
}

fn exchange(fw: &mut Fw, class: &mut BulkInterface) {
    let ep = class.ep();
    assert_eq!(fw.host_out(ep, &[1; 8]), Handshake::Ack, "kept, not dropped as a repeat");
    fw.pass_with(&mut [&mut *class], 1000);
    assert_eq!(class.out.read(&mut [0u8; 64]), Ok(8));
    assert_eq!(class.inp.write(&[2; 8]), Ok(8));
    assert_eq!(fw.host_in(ep), Handshake::Data(vec![2; 8]));
    fw.pass_with(&mut [&mut *class], 1000);
}

#[test]
fn set_interface_resets_the_endpoints_of_that_interface_only() {
    for selected in [0u8, 1] {
        let (mut fw, mut first, mut second) = enumerated();
        one_packet_each_way(&mut fw, &mut first);
        one_packet_each_way(&mut fw, &mut second);
        let request = set_interface(0, selected);
        assert!(fw.control_no_data(&mut [&mut first, &mut second], request));
        let (reset, kept) =
            if selected == 0 { (&mut first, &mut second) } else { (&mut second, &mut first) };
        fw.model().host_set_interface(&[(reset.ep(), false), (reset.ep(), true)]);
        assert_eq!(fw.model().device_toggles(reset.ep()), (false, false), "{selected}");
        assert_eq!(fw.model().device_toggles(kept.ep()), (true, true), "{selected}");
        exchange(&mut fw, reset);
        exchange(&mut fw, kept);
    }
}

/// `lsusb` and the like read the 9 header bytes again: the interfaces stay known.
#[test]
fn a_later_short_read_of_the_configuration_changes_nothing() {
    let (mut fw, mut first, mut second) = enumerated();
    read_configuration(&mut fw, &mut [&mut first, &mut second], 9);
    one_packet_each_way(&mut fw, &mut first);
    assert!(fw.control_no_data(&mut [&mut first, &mut second], set_interface(0, 0)));
    assert_eq!(fw.model().device_toggles(first.ep()), (false, false));
}

#[test]
fn a_refused_alternate_setting_or_an_unknown_interface_keeps_every_toggle() {
    let (mut fw, mut first, mut second) = enumerated();
    one_packet_each_way(&mut fw, &mut first);
    one_packet_each_way(&mut fw, &mut second);
    for request in [set_interface(1, 0), set_interface(0, 2), set_interface(0, 200)] {
        let _ = fw.control_no_data(&mut [&mut first, &mut second], request);
        assert_eq!(fw.model().device_toggles(first.ep()), (true, true), "{request:?}");
        assert_eq!(fw.model().device_toggles(second.ep()), (true, true), "{request:?}");
    }
}
