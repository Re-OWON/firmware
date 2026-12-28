//! The rescue drive's class (boot/src/rescue.rs: `Scsi` on the USBD driver) on the register
//! model of usbd (usbd/tests/model): a WRITE the drive refuses ends with a failed status in the
//! poll of the last data packet. The PC of the test sends nothing more after its data: a class
//! is polled only on a bus event (`UsbDevice::poll`), so a status that waits for the next poll
//! is never sent and the PC hangs until its command timeout.
//! The device is the whole rescue: the drive and beside it the serial port with the rows of the RAM
//! loader (`crate::load`).
use crate::load::{Load, PACKET_BYTES, Port};
use crate::tests::Model;
use crate::tests_load::{ENTRY, image, rows};
use drivers::drive_flash::{self, SECTOR_SIZE, SpiFlash};
use drivers::gpio::{self, PortA};
use drivers::msc::Disk;
use drivers::{clock, drive_flash::CAPACITY};
use settings::loader_image::{LINK_ADDR, MAX_LEN};
use std::{format, string::String, vec, vec::Vec};
use usb_device::class::UsbClass;
use usbd_serial::CdcAcmClass;
use usbmsc::subclass::scsi::Scsi;
use usbmsc::transport::bbb::BulkOnly;

#[path = "../../usbd/tests/model/mod.rs"]
mod model;
use model::fw::{Bus, Fw, PASS_US, allocator};
use model::{Handshake, SetupBlockedWhen, SetupWhileRxPending, Variant};

const VARIANT: Variant = Variant {
    setup: SetupWhileRxPending::AcceptUnflagged,
    blocked_when: SetupBlockedWhen::RxPending,
};
/// The drive's two bulk endpoints are index 1 (IN and OUT).
const EP: usize = 1;
/// The serial port's two bulk endpoints (index 2 is its notification endpoint).
const SERIAL_EP: usize = 3;
const PACKET: usize = 64;
/// One drive block: a flash sector.
const BLOCK: usize = SECTOR_SIZE;
/// Passes the PC waits for a handshake other than NAK (its 30 s command time).
const PATIENCE: u32 = 200;
const FAILED: u8 = 1;
const PASSED: u8 = 0;
/// SET_CONFIGURATION(1)
const SET_CONFIGURATION: [u8; 8] = [0x00, 0x09, 1, 0, 0, 0, 0, 0];

type Drive = Scsi<BulkOnly<'static, Bus, &'static mut [u8]>>;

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
    drive: Drive,
    serial: Serial,
    load: Load<'static>,
    chip: Model,
    /// The PC has written to the drive.
    written: bool,
    /// The address the loader was started at.
    started: Option<u32>,
    tag: u32,
    /// The handler the rescue shares with the app: `drivers::msc::Disk` on the flash double.
    disk: Disk<'static>,
    flash: SpiFlash,
    port: PortA,
}

impl Pc {
    /// The rescue, attached and configured by the PC.
    fn new() -> Pc {
        let (peripheral, bus) = allocator(VARIANT);
        let buffer: &'static mut [u8] = Box::leak(vec![0u8; 512].into_boxed_slice());
        let drive = Scsi::new(bus, PACKET as u16, 0, buffer).unwrap();
        let serial = Serial(CdcAcmClass::new(bus, PACKET as u16));
        drive_flash::host::load(vec![0xFF; CAPACITY as usize]);
        let block: &'static mut [u8; SECTOR_SIZE] = Box::leak(Box::new([0; SECTOR_SIZE]));
        let mut pc = Pc {
            fw: Fw::build_three_strings(peripheral, bus),
            drive,
            serial,
            load: Load::new(Box::leak(Box::new([0; MAX_LEN]))),
            chip: Model::new(),
            written: false,
            started: None,
            tag: 0,
            disk: Disk::new(block),
            flash: drive_flash::host::flash(clock::host::clock()),
            port: gpio::host_port_a(),
        };
        pc.fw.bus_reset();
        pc.fw.model().host_set_configuration();
        let classes: &mut [&mut dyn UsbClass<Bus>] = &mut [&mut pc.drive, &mut pc.serial.0];
        assert!(pc.fw.control_no_data(classes, SET_CONFIGURATION));
        pc
    }

    /// One pass of the rescue loop (boot/src/rescue.rs `run`): `UsbDevice::poll`, then the command
    /// of the class and the rows of the port, handled by the code that ships.
    fn pass(&mut self) {
        self.fw.pass_with(&mut [&mut self.drive, &mut self.serial.0], PASS_US);
        self.disk.attached();
        let (disk, flash, port) = (&mut self.disk, &self.flash, &self.port);
        let mut called = false;
        let _ = self.drive.poll_command(|command| {
            called = true;
            disk.handle(command, Some(flash), port, &mut || {})
        });
        if !called {
            self.disk.abort();
        }
        self.written |= self.disk.take_host_write();
        let at_rest = !self.written && !self.disk.busy();
        let started = self.load.poll(&mut self.serial, &mut self.chip, at_rest);
        self.started = self.started.or(started);
    }

    fn send(&mut self, packet: &[u8]) -> bool {
        self.send_to(EP, packet)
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

    /// One IN packet. None = never sent: the PC hangs.
    fn receive(&mut self) -> Option<Vec<u8>> {
        self.receive_from(EP)
    }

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
        format!("{line}\n").as_bytes().chunks(PACKET).all(|packet| self.send_to(SERIAL_EP, packet))
    }

    /// The next answer of the port. None = there is none.
    fn answer(&mut self) -> Option<String> {
        Some(String::from_utf8(self.receive_from(SERIAL_EP)?).unwrap())
    }

    /// The command block of a READ(10) of one block at `lba`.
    fn begin_read(&mut self, lba: u8) {
        assert!(self.command(&[0x28, 0, 0, 0, 0, lba, 0, 0, 1, 0], BLOCK, true));
    }

    /// The status block (CSW): (status, residue). None = never sent: the PC hangs.
    fn status(&mut self) -> Option<(u8, u32)> {
        let csw = self.receive()?;
        assert_eq!((csw.len(), &csw[..4]), (13, &b"USBS"[..]));
        Some((csw[12], u32::from_le_bytes(csw[8..12].try_into().unwrap())))
    }

    /// The command block `cdb`, with `length` bytes of USB data announced.
    fn command(&mut self, cdb: &[u8], length: usize, direction_in: bool) -> bool {
        self.tag += 1;
        let mut cbw = Vec::from(*b"USBC");
        cbw.extend_from_slice(&self.tag.to_le_bytes());
        cbw.extend_from_slice(&(length as u32).to_le_bytes());
        cbw.extend_from_slice(&[if direction_in { 0x80 } else { 0 }, 0, cdb.len() as u8]);
        cbw.extend_from_slice(cdb);
        cbw.resize(31, 0);
        self.send(&cbw)
    }

    /// The command block and all data of a WRITE(10) of one block at `lba`, as Linux sends it.
    fn write(&mut self, lba: u32, data: &[u8]) {
        let mut cdb = vec![0x2A, 0];
        cdb.extend_from_slice(&lba.to_be_bytes());
        cdb.extend_from_slice(&[0, 0, (data.len() / BLOCK) as u8, 0]);
        assert!(self.command(&cdb, data.len(), false), "the drive took the command");
        assert!(data.chunks(PACKET).all(|packet| self.send(packet)), "and its data");
    }
}

#[test]
fn a_write_with_less_usb_data_than_its_blocks_ends_with_an_error() {
    for length in [PACKET, 100, BLOCK - 1, BLOCK] {
        let mut pc = Pc::new();
        assert!(pc.command(&[0x2A, 0, 0, 0, 0, 0x41, 0, 0, 2, 0], length, false));
        assert!(vec![0x5A; length].chunks(PACKET).all(|packet| pc.send(packet)));
        assert_eq!(pc.status(), Some((FAILED, 0)), "{length} bytes announced");
        assert!(pc.command(&[0; 6], 0, false));
        assert_eq!(pc.status(), Some((PASSED, 0)), "{length} bytes: the next command");
    }
}

/// Less data than the blocks, none, or data in the wrong direction.
#[test]
fn a_read_whose_usb_data_does_not_fit_ends_with_an_error() {
    for (length, direction_in) in [(BLOCK, true), (100, true), (0, true), (BLOCK, false)] {
        let what = format!("{length} bytes announced, to the PC: {direction_in}");
        let mut pc = Pc::new();
        assert!(pc.command(&[0x28, 0, 0, 0, 0, 0x41, 0, 0, 2, 0], length, direction_in));
        for packet in vec![0; length].chunks(PACKET) {
            let moved = if direction_in { pc.receive().is_some() } else { pc.send(packet) };
            assert!(moved, "{what}: data");
        }
        // residue = announced bytes not moved: none to the PC, all of them against the direction
        let residue = if direction_in { 0 } else { length as u32 };
        assert_eq!(pc.status(), Some((FAILED, residue)), "{what}");
        assert!(pc.command(&[0; 6], 0, false));
        assert_eq!(pc.status(), Some((PASSED, 0)), "{what}: the next command");
    }
}

#[test]
fn a_refused_write_sends_its_status_in_the_poll_of_the_last_data_packet() {
    for blocks in [1, 2] {
        let mut pc = Pc::new();
        drive_flash::host::wear_out();
        pc.write(0x41, &vec![0x5A; blocks * BLOCK]);
        assert_eq!(
            pc.status(),
            Some((FAILED, ((blocks - 1) * BLOCK) as u32)),
            "write of {blocks} blocks: the PC waits for the status of the refused write"
        );
    }
}

#[test]
fn the_command_after_a_refused_write_passes() {
    let mut pc = Pc::new();
    drive_flash::host::wear_out();
    pc.write(0x41, &[0x5A; BLOCK]);
    assert_eq!(pc.status(), Some((FAILED, 0)));
    assert!(pc.command(&[0; 6], 0, false));
    assert_eq!(pc.status(), Some((PASSED, 0)));
}

#[test]
fn the_rescue_enumerates_as_a_drive_and_a_serial_port() {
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
    assert_eq!(interfaces, [(0, 0x08), (1, 0x02), (2, 0x0A)], "drive, port control, port data");
    assert_eq!(endpoints.len(), 5);
    for wanted in [EP, SERIAL_EP] {
        assert!(endpoints.contains(&(wanted as u8)) && endpoints.contains(&(0x80 | wanted as u8)));
    }
}

/// Every row goes out in the middle of a READ, whose data and status stay right.
#[test]
fn an_image_is_taken_and_started_while_the_drive_is_read() {
    let mut pc = Pc::new();
    let content: Vec<u8> = (0..CAPACITY as usize).map(|at| (at * 7 + at / 256) as u8).collect();
    drive_flash::host::load(content.clone());
    let image = image();
    for (at, row) in rows(&image).iter().enumerate() {
        let lba = at as u8;
        pc.begin_read(lba);
        let mut data = pc.receive().expect("the first packet of the block");
        assert!(pc.send_line(row), "row {at}");
        let word = row.split(' ').next().unwrap();
        assert_eq!(pc.answer(), Some(format!("{word} ok\r\n")), "row {at}");
        while data.len() < BLOCK {
            data.extend(pc.receive().expect("the rest of the block"));
        }
        assert!(data == content[at * BLOCK..][..BLOCK], "block {at}");
        assert_eq!(pc.status(), Some((PASSED, 0)), "row {at}");
    }
    assert!(pc.send_line("RAMLOADGO"));
    assert_eq!(pc.answer(), None, "a start has no answer");
    assert_eq!(pc.started, Some(LINK_ADDR + ENTRY));
}

#[test]
fn a_start_refused_while_the_drive_is_busy_keeps_the_take() {
    let mut pc = Pc::new();
    for row in rows(&image()) {
        assert!(pc.send_line(&row));
        assert!(pc.answer().is_some_and(|answer| answer.ends_with(" ok\r\n")), "{row}");
    }
    pc.begin_read(0);
    assert!(pc.receive().is_some(), "the READ runs");
    assert!(pc.send_line("RAMLOADGO"));
    assert_eq!(pc.answer().as_deref(), Some("ERR drive busy\r\n"));
    assert_eq!(pc.started, None);
    for _ in 1..BLOCK / PACKET {
        assert!(pc.receive().is_some(), "the READ goes on");
    }
    assert_eq!(pc.status(), Some((PASSED, 0)));
    assert!(pc.send_line("RAMLOADGO"));
    assert_eq!((pc.answer(), pc.started), (None, Some(LINK_ADDR + ENTRY)));
}

/// A file the PC has written waits for its judgement: it may be a package.
#[test]
fn a_start_after_a_write_to_the_drive_is_refused() {
    let mut pc = Pc::new();
    for row in rows(&image()) {
        assert!(pc.send_line(&row));
        assert!(pc.answer().is_some_and(|answer| answer.ends_with(" ok\r\n")), "{row}");
    }
    pc.write(0x41, &[0x5A; BLOCK]);
    assert_eq!(pc.status(), Some((PASSED, 0)));
    assert!(pc.send_line("RAMLOADGO"));
    assert_eq!(pc.answer().as_deref(), Some("ERR drive busy\r\n"));
    assert_eq!(pc.started, None);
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
