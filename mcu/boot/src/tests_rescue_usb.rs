//! The rescue drive's class (boot/src/rescue.rs: `Scsi` on the USBD driver) on the register
//! model of usbd (usbd/tests/model): a WRITE the drive refuses ends with a failed status in the
//! poll of the last data packet. The PC of the test sends nothing more after its data: a class
//! is polled only on a bus event (`UsbDevice::poll`), so a status that waits for the next poll
//! is never sent and the PC hangs until its command timeout.
use std::{vec, vec::Vec};
use usb_device::class::UsbClass;
use usbd::ToggleReset;
use usbd_storage::subclass::scsi::Scsi;
use usbd_storage::transport::bbb::BulkOnly;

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
        let _ = self.drive.poll_command(|command| {
            if matches!(command.kind, usbd_storage::subclass::scsi::ScsiCommand::Write { .. }) {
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

    /// The status block (CSW): (status, residue). None = never sent: the PC hangs.
    fn status(&mut self) -> Option<(u8, u32)> {
        for _ in 0..PATIENCE {
            let handshake = self.fw.host_in(EP);
            self.pass();
            match handshake {
                Handshake::Data(csw) => {
                    assert_eq!((csw.len(), &csw[..4]), (13, &b"USBS"[..]));
                    return Some((csw[12], u32::from_le_bytes(csw[8..12].try_into().unwrap())));
                }
                Handshake::Nak => {}
                other => panic!("IN packet: {other:?}"),
            }
        }
        None
    }

    /// The command block and all data of a WRITE(10) of one block at `lba`, as Linux sends it.
    fn write(&mut self, lba: u32, data: &[u8]) {
        self.tag += 1;
        let mut cdb = vec![0x2A, 0];
        cdb.extend_from_slice(&lba.to_be_bytes());
        cdb.extend_from_slice(&[0, 0, (data.len() / BLOCK) as u8, 0]);
        let mut cbw = Vec::from(*b"USBC");
        cbw.extend_from_slice(&self.tag.to_le_bytes());
        cbw.extend_from_slice(&(data.len() as u32).to_le_bytes());
        cbw.extend_from_slice(&[0, 0, cdb.len() as u8]);
        cbw.extend_from_slice(&cdb);
        cbw.resize(31, 0);
        assert!(self.send(&cbw), "the drive took the command");
        assert!(data.chunks(PACKET).all(|packet| self.send(packet)), "and its data");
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
    pc.tag += 1;
    let mut cbw = Vec::from(*b"USBC");
    cbw.extend_from_slice(&pc.tag.to_le_bytes());
    cbw.extend_from_slice(&[0; 4]);
    cbw.extend_from_slice(&[0, 0, 6]);
    cbw.resize(31, 0);
    assert!(pc.send(&cbw));
    assert_eq!(pc.status(), Some((PASSED, 0)));
}
