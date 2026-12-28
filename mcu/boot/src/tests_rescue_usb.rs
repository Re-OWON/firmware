//! The rescue's serial port on the register model of usbd (usbd/tests/model): the rows of the RAM
//! loader (`crate::load`) from the PC's packets to the start. A class is polled only on a bus
//! event (`UsbDevice::poll`).
use crate::load::{Load, PACKET_BYTES, Port};
use crate::tests::Flash;
use crate::tests_load::{ENTRY, image, rows};
use settings::loader_image::{LINK_ADDR, MAX_LEN};
use std::{format, string::String, vec, vec::Vec};
use usbd_serial::CdcAcmClass;

#[path = "../../usbd/tests/model/mod.rs"]
mod model;
use model::fw::{Bus, Fw, PASS_US, allocator};
use model::{Handshake, SetupBlockedWhen, SetupWhileRxPending, Variant};

const VARIANT: Variant = Variant {
    setup: SetupWhileRxPending::AcceptUnflagged,
    blocked_when: SetupBlockedWhen::RxPending,
};
/// The serial port's two bulk endpoints (index 1 is its notification endpoint).
const EP: usize = 2;
const PACKET: usize = 64;
/// Passes the PC waits for a handshake other than NAK (its time-out).
const PATIENCE: u32 = 200;
/// SET_CONFIGURATION(1)
const SET_CONFIGURATION: [u8; 8] = [0x00, 0x09, 1, 0, 0, 0, 0, 0];

/// The port of the rescue on the model (boot/src/loader_port.rs `Serial`).
struct Serial(CdcAcmClass<'static, Bus>);

impl Port for Serial {
    fn read(&mut self, packet: &mut [u8; PACKET_BYTES]) -> usize {
        self.0.read_packet(packet).unwrap_or(0)
    }
    fn write(&mut self, packet: &[u8]) -> bool {
        self.0.write_packet(packet).is_ok()
    }
}

struct Pc {
    fw: Fw,
    serial: Serial,
    load: Load<'static>,
    chip: Flash,
    /// The address the loader was started at.
    started: Option<u32>,
}

impl Pc {
    /// The rescue, attached and configured by the PC.
    fn new() -> Pc {
        let (peripheral, bus) = allocator(VARIANT);
        let serial = Serial(CdcAcmClass::new(bus, PACKET as u16));
        let mut pc = Pc {
            fw: Fw::build_three_strings(peripheral, bus),
            serial,
            load: Load::new(Box::leak(Box::new([0; MAX_LEN]))),
            chip: Flash::new(),
            started: None,
        };
        pc.fw.bus_reset();
        pc.fw.model().host_set_configuration();
        assert!(pc.fw.control_no_data(&mut [&mut pc.serial.0], SET_CONFIGURATION));
        pc
    }

    /// One pass of the rescue loop (boot/src/rescue.rs `run`): `UsbDevice::poll`, then the rows of
    /// the port, handled by the code that ships.
    fn pass(&mut self) {
        self.fw.pass_with(&mut [&mut self.serial.0], PASS_US);
        let started = self.load.poll(&mut self.serial, &mut self.chip);
        self.started = self.started.or(started);
    }

    fn send_to(&mut self, ep: usize, packet: &[u8]) -> bool {
        for _ in 0..PATIENCE {
            let handshake = self.fw.host_out(ep, packet);
            self.pass();
            match handshake {
                Handshake::Ack => return true,
                Handshake::Nak => {}
                other => panic!("OUT packet: {other:?}"),
            }
        }
        false
    }

    /// One IN packet. None = never sent.
    fn receive_from(&mut self, ep: usize) -> Option<Vec<u8>> {
        for _ in 0..PATIENCE {
            let handshake = self.fw.host_in(ep);
            self.pass();
            match handshake {
                Handshake::Data(packet) => return Some(packet),
                Handshake::Nak => {}
                other => panic!("IN packet: {other:?}"),
            }
        }
        None
    }

    /// The configuration descriptor, read as every PC does.
    fn configuration(&mut self) -> Vec<u8> {
        assert_eq!(self.fw.host_setup([0x80, 0x06, 0, 2, 0, 0, 255, 0]), Handshake::Ack);
        let mut data = vec![];
        while data.len() % 8 == 0 {
            data.extend(self.receive_from(0).expect("the descriptor"));
        }
        assert!(self.send_to(0, &[]), "its status stage");
        data
    }

    fn send_line(&mut self, line: &str) -> bool {
        format!("{line}\n").as_bytes().chunks(PACKET).all(|packet| self.send_to(EP, packet))
    }

    /// The next answer of the port. None = there is none.
    fn answer(&mut self) -> Option<String> {
        Some(String::from_utf8(self.receive_from(EP)?).unwrap())
    }
}

#[test]
fn the_rescue_enumerates_as_a_serial_port_only() {
    let configuration = Pc::new().configuration();
    let mut interfaces = vec![];
    let mut endpoints = vec![];
    let mut rest = &configuration[..];
    while let [length, kind, ..] = *rest {
        match kind {
            4 => interfaces.push((rest[2], rest[5])), // number, class
            5 => endpoints.push(rest[2]),
            _ => {}
        }
        rest = &rest[usize::from(length)..];
    }
    let total = usize::from(u16::from_le_bytes([configuration[2], configuration[3]]));
    assert_eq!(total, configuration.len());
    assert_eq!(interfaces, [(0, 0x02), (1, 0x0A)], "port control, port data");
    assert_eq!(endpoints.len(), 3);
    assert!(endpoints.contains(&(EP as u8)) && endpoints.contains(&(0x80 | EP as u8)));
}

#[test]
fn an_image_is_taken_and_started() {
    let mut pc = Pc::new();
    for row in rows(&image()) {
        assert!(pc.send_line(&row), "{row}");
        let word = row.split(' ').next().unwrap();
        assert_eq!(pc.answer(), Some(format!("{word} ok\r\n")), "{row}");
    }
    assert!(pc.send_line("RAMLOADGO"));
    assert_eq!(pc.answer(), None, "a start has no answer");
    assert_eq!(pc.started, Some(LINK_ADDR + ENTRY));
}

/// Answer 1 waits in the endpoint, answer 2 behind it: line 3 stays in the endpoint and the PC's
/// next packet is not taken.
#[test]
fn an_uncollected_answer_blocks_reading_until_it_is_collected() {
    let mut pc = Pc::new();
    for line in ["RAMLOAD 0", "RAMLOADX", "RAMLOAD 300"] {
        assert!(pc.send_line(line), "{line}");
    }
    assert!(!pc.send_line("NOPE"), "a fourth line is taken with no answer collected");
    assert_eq!(pc.answer().as_deref(), Some("ERR length\r\n"));
    assert_eq!(pc.answer().as_deref(), Some("RAMLOADX ok\r\n"));
    assert_eq!(pc.answer().as_deref(), Some("RAMLOAD ok\r\n"));
    assert!(pc.send_line("NOPE"), "the port reads again");
    assert_eq!(pc.answer().as_deref(), Some("ERR syntax\r\n"));
}
