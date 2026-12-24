//! A refused PC WRITE over the whole path: `Disk::handle`, the mass-storage transport and the USBD driver on its register
//! model (usbd/tests/model). The PC of these tests sends nothing else: a class is polled only on a bus event (`UsbDevice::poll`),
//! so a status the transport does not send by itself never comes and Linux resets the device after its 30 s command time.
use super::*;
use crate::{clock, gpio, spi_flash};
use fat::{TableGuard, Volume};
use usb_device::class::UsbClass;
use usbd::ToggleReset;

// allow: dead-code: the model's other users are the tests of crate usbd
#[allow(dead_code)]
#[path = "../../usbd/tests/model/mod.rs"]
mod model;
use model::fw::{allocator, Bus, Fw, PASS_US};
use model::{Handshake, SetupBlockedWhen, SetupWhileRxPending, UsbdModel, Variant};

const VARIANT: Variant = Variant { setup: SetupWhileRxPending::AcceptUnflagged, blocked_when: SetupBlockedWhen::RxPending };
/// The drive's two bulk endpoints are index 1 (IN and OUT).
const EP: usize = 1;
const PACKET: usize = 64;
/// Passes the PC waits for a handshake other than NAK (its 30 s command time).
const PATIENCE: u32 = 200;
const PASSED: u8 = 0;
const FAILED: u8 = 1;
const STALE: (u8, u8) = (0x06, 0x28);
const PROTECTED: (u8, u8) = (0x07, 0x27);

struct Pc {
    fw: Fw,
    drive: ScsiBbb<'static, Bus>,
    toggles: ToggleReset<'static, UsbdModel>,
    disk: Disk<'static>,
    flash: SpiFlash,
    port: PortA,
    tag: u32,
}

impl Pc {
    /// The scope with the test drive, attached to the PC, the TABLE.BIN guard armed.
    fn new() -> Pc {
        let image = crate::test_drive::drive();
        spi_flash::host::load(image.clone());
        clock::host::set_ms(0);
        let (peripheral, bus) = allocator(VARIANT);
        let drive = Scsi::new(bus, PACKET as u16, 0, &mut Box::leak(Box::new([0u8; 512]))[..]).unwrap();
        let mut disk = Disk::new(Box::leak(Box::new([0u8; SECTOR_SIZE])));
        disk.set_data_start(Volume::mount(&mut tests::Mem(image.clone())).map_or(u32::MAX, |v| v.data));
        disk.arm_table_guard(TableGuard::find(&mut tests::Mem(image)));
        let mut fw = Fw::build(peripheral, bus);
        fw.bus_reset();
        let flash = spi_flash::host::flash(clock::host::clock());
        Pc { fw, drive, toggles: ToggleReset::new(peripheral), disk, flash, port: gpio::host_port_a(), tag: 0 }
    }

    /// The scope saves a file while the PC has the drive mounted.
    fn scope_saves_a_file(&mut self) {
        self.disk.mount.guard.host_io();
        self.disk.mount.guard.fw_meta_write();
    }

    /// One main-loop pass: `pass_usb_poll`, then `pass_drive_step`.
    fn pass(&mut self) {
        let Pc { fw, drive, toggles, disk, flash, port, .. } = self;
        let classes: &mut [&mut dyn UsbClass<Bus>] = &mut [toggles, &mut *drive];
        fw.pass_with(classes, PASS_US);
        let mut called = false;
        let _ = drive.poll_command(|command| {
            called = true;
            disk.handle(command, Some(flash), port, &mut || {})
        });
        if !called {
            disk.abort();
        }
    }

    /// One OUT packet, repeated while the scope NAKs. false = never taken.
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

    /// One IN packet, asked for while the scope NAKs. None = never sent.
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

    fn block(&mut self, cdb: &[u8], length: usize, direction_in: bool) -> bool {
        self.tag += 1;
        let mut cbw = Vec::from(*b"USBC");
        cbw.extend_from_slice(&self.tag.to_le_bytes());
        cbw.extend_from_slice(&(length as u32).to_le_bytes());
        cbw.extend_from_slice(&[if direction_in { 0x80 } else { 0 }, 0, cdb.len() as u8]);
        cbw.extend_from_slice(cdb);
        cbw.resize(31, 0);
        self.send(&cbw)
    }

    /// (status, residue) of the command; None = the PC hangs.
    fn status(&mut self) -> Option<(u8, u32)> {
        let csw = self.receive()?;
        assert_eq!((csw.len(), &csw[..4], &csw[4..8]), (13, &b"USBS"[..], &self.tag.to_le_bytes()[..]));
        Some((csw[12], u32::from_le_bytes(csw[8..12].try_into().unwrap())))
    }

    /// WRITE(10) of whole blocks with all its data, as Linux sends it.
    fn write(&mut self, lba: u32, data: &[u8]) -> Option<(u8, u32)> {
        let [a, b, c, d] = lba.to_be_bytes();
        let [high, low] = ((data.len() / SECTOR_SIZE) as u16).to_be_bytes();
        let taken = self.block(&[0x2A, 0, a, b, c, d, 0, high, low, 0], data.len(), false) && data.chunks(PACKET).all(|packet| self.send(packet));
        assert!(taken, "the scope took the command and its data");
        self.status()
    }

    /// REQUEST SENSE: (key, asc).
    fn sense(&mut self) -> (u8, u8) {
        assert!(self.block(&[0x03, 0, 0, 0, 18, 0], 18, true));
        let data = self.receive().expect("sense data");
        assert_eq!(self.status(), Some((PASSED, 0)));
        (data[2], data[12])
    }

    fn unit_ready(&mut self) -> Option<(u8, u32)> {
        assert!(self.block(&[0; 6], 0, false));
        self.status()
    }

    fn read_block(&mut self, lba: u32) -> Vec<u8> {
        let [a, b, c, d] = lba.to_be_bytes();
        assert!(self.block(&[0x28, 0, a, b, c, d, 0, 0, 1, 0], SECTOR_SIZE, true));
        let data = (0..SECTOR_SIZE / PACKET).flat_map(|_| self.receive().expect("read data")).collect();
        assert_eq!(self.status(), Some((PASSED, 0)));
        data
    }

    /// The write ends with a failed status, `residue` bytes not written and `sense`; the next commands work.
    fn refused(&mut self, lba: u32, data: &[u8], residue: usize, sense: (u8, u8)) {
        let what = format!("write of {} blocks at {lba}", data.len() / SECTOR_SIZE);
        assert_eq!(self.write(lba, data), Some((FAILED, residue as u32)), "{what}");
        assert_eq!(self.sense(), sense, "{what}");
        assert_eq!(self.unit_ready(), Some((PASSED, 0)), "{what}: the next command");
    }
}

fn blocks(image: &[u8], lba: u32, count: usize) -> Vec<u8> {
    image[lba as usize * SECTOR_SIZE..][..count * SECTOR_SIZE].to_vec()
}

#[test]
fn a_write_on_a_stale_mount_ends_with_an_error_at_every_length() {
    for count in [1, 2, 25] {
        let mut pc = Pc::new();
        pc.scope_saves_a_file();
        let image = spi_flash::host::image();
        let data = vec![0x5A; count * SECTOR_SIZE];
        pc.refused(0x41, &data, data.len(), STALE);
        pc.refused(0x41, &data, data.len(), STALE); // the PC tries again: the mount is still stale
        assert!(pc.read_block(0x41) == blocks(&image, 0x41, 1), "a read works");
        pc.refused(0x41, &data, data.len(), STALE); // and does not clear the stale state
        assert!(spi_flash::host::image() == image, "flash untouched");
    }
}

#[test]
fn a_write_past_the_end_of_the_drive_ends_with_an_error() {
    for count in [1, 2, 25] {
        let mut pc = Pc::new();
        let data = vec![0x5A; count * SECTOR_SIZE];
        pc.refused(BLOCK_COUNT - count as u32 + 1, &data, data.len(), (SENSE_LBA_OUT_OF_RANGE.key, SENSE_LBA_OUT_OF_RANGE.asc));
    }
}

#[test]
fn a_write_refused_at_table_bin_ends_with_an_error_wherever_the_block_lies() {
    let (table, _) = tests::table_block(&crate::test_drive::drive());
    for (before, count) in [(0, 1), (0, 2), (1, 2), (0, 25), (12, 25), (24, 25)] {
        let mut pc = Pc::new();
        let image = spi_flash::host::image();
        let lba = table - before as u32;
        let mut data = blocks(&image, lba, count);
        data[before * SECTOR_SIZE] ^= 0xFF; // a byte of TABLE.BIN; the other blocks are as in the flash
        let residue = (count - before - 1) * SECTOR_SIZE;
        pc.refused(lba, &data, residue, PROTECTED);
        pc.refused(lba, &data, (count - 1) * SECTOR_SIZE, PROTECTED); // the latch: refused at the first block
        assert!(spi_flash::host::image() == image, "flash untouched");
    }
}

#[test]
fn a_write_that_is_allowed_passes() {
    for count in [1, 2, 25] {
        let mut pc = Pc::new();
        let data = vec![0x5A; count * SECTOR_SIZE];
        assert_eq!(pc.write(1000, &data), Some((PASSED, 0)));
        assert!(blocks(&spi_flash::host::image(), 1000, count) == data);
        assert_eq!(pc.unit_ready(), Some((PASSED, 0)));
    }
}
