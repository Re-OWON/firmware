//! The USBD interrupt during a packet copy of the main loop. A bulk copy runs with interrupts
//! on and loses nothing that the interrupt entry latches meanwhile; an EP0 copy runs with them off.

mod model;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

use model::fw::{Bus, DEVICE_DESCRIPTOR_LENGTH, Fw, GET_DEVICE_DESCRIPTOR, PASS_US, allocator};
use model::{Handshake, SetupBlockedWhen, SetupWhileRxPending, UsbdModel, Variant};
use usb_device::endpoint::{EndpointIn, EndpointOut};
use usbd::Peripheral;

const VERIFIED_HARDWARE: Variant = Variant {
    setup: SetupWhileRxPending::AcceptUnflagged,
    blocked_when: SetupBlockedWhen::RxPending,
};

/// Longest wait for another thread to enter a critical section that nobody holds.
const FREE_WAIT: Duration = Duration::from_secs(1);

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

/// The interrupts are on: the critical section of the host is a lock between threads, so another
/// thread gets it exactly when the copying one does not hold it.
fn interrupts_on() -> bool {
    let (entered, wait) = mpsc::channel();
    thread::spawn(move || critical_section::with(|_| entered.send(())));
    wait.recv_timeout(FREE_WAIT).is_ok()
}

/// Notes whether interrupts are on during the next copy: (`on`, `ran` = the copy happened and the hook ran).
fn watch_next_copy(peripheral: &Peripheral<UsbdModel>) -> (Arc<AtomicBool>, Arc<AtomicBool>) {
    let (on, ran) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let (seen, did_run) = (on.clone(), ran.clone());
    peripheral.hardware().during_next_copy(move |_| {
        seen.store(interrupts_on(), Ordering::SeqCst);
        did_run.store(true, Ordering::SeqCst);
    });
    (on, ran)
}

/// One test: a second one with the lock held would disturb the wait of the first.
#[test]
fn only_an_endpoint_zero_read_holds_interrupts_off() {
    let Endpoints { mut fw, out, in_ } = boot();
    assert_eq!(fw.host_out(out.address().index(), &[1; 64]), Handshake::Ack);
    let (on, ran) = watch_next_copy(fw.peripheral());
    assert_eq!(out.read(&mut [0; 64]), Ok(64));
    assert!(ran.load(Ordering::SeqCst), "the OUT copy ran");
    assert!(on.load(Ordering::SeqCst), "interrupts on in an OUT copy");
    let (on, ran) = watch_next_copy(fw.peripheral());
    assert_eq!(in_.write(&[1; 64]), Ok(64));
    assert!(ran.load(Ordering::SeqCst), "the IN copy ran");
    assert!(on.load(Ordering::SeqCst), "interrupts on in an IN copy");
    assert_eq!(fw.host_setup(GET_DEVICE_DESCRIPTOR), Handshake::Ack);
    let (on, ran) = watch_next_copy(fw.peripheral());
    fw.pass(PASS_US);
    assert!(ran.load(Ordering::SeqCst), "the copy of the SETUP ran");
    assert!(!on.load(Ordering::SeqCst), "interrupts off in the copy of a SETUP");
}

#[test]
fn events_latched_during_a_bulk_copy_are_kept() {
    let Endpoints { mut fw, out, in_ } = boot();
    let (ep_out, ep_in) = (out.address().index(), in_.address().index());
    let peripheral = fw.peripheral();
    let packet: Vec<u8> = (0..64).collect();
    assert_eq!(in_.write(&[7; 5]), Ok(5));
    assert_eq!(fw.host_out(ep_out, &packet), Handshake::Ack);
    fw.model().during_next_copy(move |model| {
        assert_eq!(model.host_in(ep_in), Handshake::Data(vec![7; 5]));
        peripheral.on_interrupt();
        assert_eq!(model.host_setup(0, GET_DEVICE_DESCRIPTOR), Handshake::Ack);
        peripheral.on_interrupt();
        assert_eq!(model.host_out(ep_out, &[9; 64]), Handshake::Nak, "the packet is being read");
    });
    let mut buf = [0u8; 64];
    assert_eq!(out.read(&mut buf), Ok(64));
    assert_eq!(buf[..], packet[..], "the bulk packet is whole");
    assert_eq!(fw.host_out(ep_out, &[9; 64]), Handshake::Ack, "armed again");
    assert_eq!(out.read(&mut buf), Ok(64));
    assert_eq!(buf, [9; 64]);
    let data = fw.finish_control_in(GET_DEVICE_DESCRIPTOR, true, DEVICE_DESCRIPTOR_LENGTH);
    assert!(model::fw::is_device_descriptor(&data), "the SETUP of the copy is answered: {data:?}");
}

/// USB 2.0 9.1.1.3: the reset voids the packet; its buffer belongs to the device after the reset.
#[test]
fn a_bus_reset_during_a_bulk_copy_is_answered() {
    let Endpoints { mut fw, out, .. } = boot();
    let ep_out = out.address().index();
    let peripheral = fw.peripheral();
    assert_eq!(fw.host_out(ep_out, &[1; 64]), Handshake::Ack);
    fw.model().during_next_copy(move |model| {
        model.host_bus_reset();
        peripheral.on_interrupt();
    });
    let _ = out.read(&mut [0; 64]);
    assert_eq!(
        fw.model().endpoint_register(ep_out),
        0,
        "nothing armed before the reset is answered"
    );
    fw.pass(PASS_US);
    assert_eq!(fw.host_out(ep_out, &[2; 64]), Handshake::Ack);
    let mut buf = [0u8; 64];
    assert_eq!(out.read(&mut buf), Ok(64));
    assert_eq!(buf, [2; 64]);
    assert!(fw.get_device_descriptor());
}
