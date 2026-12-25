//! The rescue drive's class (boot/src/rescue.rs: `Scsi` on the USBD driver) on the register
//! model of usbd (usbd/tests/model): a WRITE the drive refuses ends with a failed status in the
//! poll of the last data packet. The PC of the test sends nothing more after its data: a class
//! is polled only on a bus event (`UsbDevice::poll`), so a status that waits for the next poll
//! is never sent and the PC hangs until its command timeout.
use std::{format, vec, vec::Vec};
use usb_device::UsbError;
use usb_device::class::UsbClass;
use usbd::ToggleReset;
use usbmsc::subclass::Command;
use usbmsc::subclass::scsi::{Scsi, ScsiCommand};
use usbmsc::transport::TransportError;
use usbmsc::transport::bbb::{BulkOnly, BulkOnlyError};

#[path = "../../usbd/tests/model/mod.rs"]
mod model;
use model::fw::{Bus, Fw, PASS_US, allocator};
use model::{Handshake, SetupBlockedWhen, SetupWhileRxPending, UsbdModel, Variant};

const VARIANT: Variant = Variant {
    setup: SetupWhileRxPending::AcceptUnflagged,
    blocked_when: SetupBlockedWhen::RxPending,
};
/// The drive's two bulk endpoints are index 1 (IN and OUT).
const EP: usize = 1;
const PACKET: usize = 64;
/// One drive block (boot/src/run.rs `Drive`: a flash sector) = this many data packets.
const BLOCK: usize = 512;
/// Passes the PC waits for a handshake other than NAK (its 30 s command time).
const PATIENCE: u32 = 200;
const FAILED: u8 = 1;
const PASSED: u8 = 0;
/// SET_CONFIGURATION(1)
const SET_CONFIGURATION: [u8; 8] = [0x00, 0x09, 1, 0, 0, 0, 0, 0];

type Drive = Scsi<BulkOnly<'static, Bus, &'static mut [u8]>>;

struct Pc {
    fw: Fw,
    drive: Drive,
    toggles: ToggleReset<'static, UsbdModel>,
    tag: u32,
    /// The drive moves the data of a WRITE and a READ instead of refusing the WRITE.
    moves_data: bool,
}

impl Pc {
    /// The rescue drive, attached and configured by the PC.
    fn new() -> Pc {
        let (peripheral, bus) = allocator(VARIANT);
        let buffer: &'static mut [u8] = Box::leak(vec![0u8; 512].into_boxed_slice());
        let drive = Scsi::new(bus, PACKET as u16, 0, buffer).unwrap();
        let mut pc = Pc {
            fw: Fw::build(peripheral, bus),
            drive,
            toggles: ToggleReset::new(peripheral),
            tag: 0,
            moves_data: false,
        };
        pc.fw.bus_reset();
        pc.fw.model().host_set_configuration();
        let classes: &mut [&mut dyn UsbClass<Bus>] = &mut [&mut pc.toggles, &mut pc.drive];
        assert!(pc.fw.control_no_data(classes, SET_CONFIGURATION));
        pc
    }

    /// One pass of the rescue loop: `UsbDevice::poll`, then the command of the class. A WRITE is
    /// refused, any other command passes (the refusal is `command.fail(bytes moved)`, as in the
    /// drive of the rescue: drivers/src/msc.rs `Disk::handle`).
    fn pass(&mut self) {
        self.fw.pass_with(&mut [&mut self.toggles, &mut self.drive], PASS_US);
        let moves_data = self.moves_data;
        let _ = self.drive.poll_command(|command| {
            if moves_data {
                return move_data(command);
            }
            if matches!(command.kind, ScsiCommand::Write { .. }) {
                command.fail(0);
            } else {
                command.pass(0);
            }
            Ok(())
        });
    }

    fn send(&mut self, packet: &[u8]) -> bool {
        for _ in 0..PATIENCE {
            let handshake = self.fw.host_out(EP, packet);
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
        for _ in 0..PATIENCE {
            let handshake = self.fw.host_in(EP);
            self.pass();
            match handshake {
                Handshake::Data(packet) => return Some(packet),
                Handshake::Nak => {}
                other => panic!("IN packet: {other:?}"),
            }
        }
        None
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

/// The end of a command whose blocks are more than the PC's USB data, as in drivers/src/msc.rs
/// `write_phase` and `read_phase`: the drive moves what it can and fails when nothing is left.
fn move_data(
    mut command: Command<'_, ScsiCommand, Drive>,
) -> Result<(), TransportError<BulkOnlyError>> {
    let mut block = [0; BLOCK];
    match command.kind {
        ScsiCommand::Write { .. } => {
            if command.read_data(&mut block)? == 0 && command.host_data_complete() {
                command.fail(0);
                return Ok(());
            }
            Err(TransportError::Usb(UsbError::WouldBlock))
        }
        ScsiCommand::Read { .. } => {
            if command.write_data(&block).is_err() {
                command.fail(0);
            }
            Ok(())
        }
        _ => {
            command.pass(0);
            Ok(())
        }
    }
}

#[test]
fn a_write_with_less_usb_data_than_its_blocks_ends_with_an_error() {
    for length in [PACKET, 100, BLOCK - 1, BLOCK] {
        let mut pc = Pc::new();
        pc.moves_data = true;
        assert!(pc.command(&[0x2A, 0, 0, 0, 0, 0x41, 0, 0, 2, 0], length, false));
        assert!(vec![0x5A; length].chunks(PACKET).all(|packet| pc.send(packet)));
        assert_eq!(pc.status(), Some((FAILED, length as u32)), "{length} bytes announced");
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
        pc.moves_data = true;
        assert!(pc.command(&[0x28, 0, 0, 0, 0, 0x41, 0, 0, 2, 0], length, direction_in));
        for packet in vec![0; length].chunks(PACKET) {
            let moved = if direction_in { pc.receive().is_some() } else { pc.send(packet) };
            assert!(moved, "{what}: data");
        }
        assert_eq!(pc.status(), Some((FAILED, length as u32)), "{what}");
        assert!(pc.command(&[0; 6], 0, false));
        assert_eq!(pc.status(), Some((PASSED, 0)), "{what}: the next command");
    }
}

#[test]
fn a_refused_write_sends_its_status_in_the_poll_of_the_last_data_packet() {
    for blocks in [1, 2] {
        let mut pc = Pc::new();
        pc.write(0x41, &vec![0x5A; blocks * BLOCK]);
        assert_eq!(
            pc.status(),
            Some((FAILED, (blocks * BLOCK) as u32)),
            "write of {blocks} blocks: the PC waits for the status of the refused write"
        );
    }
}

#[test]
fn the_command_after_a_refused_write_passes() {
    let mut pc = Pc::new();
    pc.write(0x41, &[0x5A; BLOCK]);
    assert_eq!(pc.status(), Some((FAILED, BLOCK as u32)));
    assert!(pc.command(&[0; 6], 0, false));
    assert_eq!(pc.status(), Some((PASSED, 0)));
}
