//! A refused PC WRITE and a USB suspend over the whole path: `Disk::handle`, the mass-storage
//! transport and the USBD driver on its register model (usbd/tests/model). The PC of these tests
//! sends nothing else: a class is polled only on a bus event (`UsbDevice::poll`), so a status the
//! transport does not send by itself never comes and Linux resets the device after its 30 s command
//! time.
use crate::clock;
use crate::drive_flash::{self, SECTOR_SIZE, SpiFlash};
use crate::gpio::{self, PortA};
use crate::msc_tests as tests;
use crate::usb::host::VARIANT;
use crate::usbd_model::Handshake;
use crate::usbd_model::fw::{Bus, Fw, PASS_US, allocator};
use drivers::usb_drive::UsbDrive;
use fat::{TableGuard, Volume};
use usb_device::class::UsbClass;
use usb_device::device::UsbDeviceState;
use usb_disk::{BlockDevice, Disk, SENSE_LBA_OUT_OF_RANGE, ScsiBbb};
use usbmsc::subclass::scsi::Scsi;

/// The drive's two bulk endpoints are index 1 (IN and OUT).
const EP: usize = 1;
const PACKET: usize = 64;
/// Passes the PC waits for a handshake other than NAK (its 30 s command time).
const PATIENCE: u32 = 200;
const PASSED: u8 = 0;
const FAILED: u8 = 1;
const STALE: (u8, u8) = (0x06, 0x28);
const PROTECTED: (u8, u8) = (0x07, 0x27);
const ABORTED: (u8, u8) = (0x0B, 0x00);
const INVALID_FIELD: (u8, u8) = (0x05, 0x24);
const INVALID_OPCODE: (u8, u8) = (0x05, 0x20);
const NO_MEDIUM: (u8, u8) = (0x02, 0x3A);
/// SET_CONFIGURATION(1)
const SET_CONFIGURATION: [u8; 8] = [0x00, 0x09, 1, 0, 0, 0, 0, 0];
const PACKETS_PER_BLOCK: usize = SECTOR_SIZE / PACKET;

struct Pc {
    fw: Fw,
    drive: ScsiBbb<'static, Bus>,
    disk: Disk<'static>,
    flash: SpiFlash,
    port: PortA,
    tag: u32,
    /// The scope flushes every pass (a low-battery power-off that does not cut the power).
    flushing: bool,
}

impl Pc {
    /// The scope with the test drive, attached to the PC, the TABLE.BIN guard armed.
    fn new() -> Pc {
        Pc::build(false)
    }

    /// The scope with the unsafe drive on (`Disk::serve_unprotected`): no TABLE.BIN guard.
    fn unprotected() -> Pc {
        Pc::build(true)
    }

    fn build(unprotected: bool) -> Pc {
        let image = crate::test_drive::drive();
        drive_flash::host::load(image.clone());
        clock::host::set_ms(0);
        let (peripheral, bus) = allocator(VARIANT);
        let drive =
            Scsi::new(bus, PACKET as u16, 0, &mut Box::leak(Box::new([0u8; 512]))[..]).unwrap();
        let mut disk = Disk::new(Box::leak(Box::new([0u8; SECTOR_SIZE])), "HDS307S");
        if unprotected {
            disk.serve_unprotected();
        } else {
            disk.set_data_start(
                Volume::mount(&mut tests::Mem(image.clone())).map_or(u32::MAX, |v| v.data),
            );
            disk.arm_table_guard(TableGuard::find(&mut tests::Mem(image)));
        }
        let fw = Fw::build(peripheral, bus);
        let flash = drive_flash::host::flash(clock::host::clock());
        let mut pc =
            Pc { fw, drive, disk, flash, port: gpio::host_port_a(), tag: 0, flushing: false };
        pc.bus_reset();
        pc
    }

    /// The PC resets the bus and configures the scope again.
    fn bus_reset(&mut self) {
        self.fw.model().host_bus_reset();
        self.fw.interrupt();
        self.pass();
        self.configure();
    }

    /// The cable comes back: the bus reset of the new attach also wakes the suspended chip. The
    /// driver reports the wake-up first and the reset in the next poll, also when one interrupt
    /// entry (`together`) has latched both.
    fn attach_after_suspend(&mut self, together: bool) {
        self.fw.model().host_resume();
        if together {
            self.fw.model().host_bus_reset();
        }
        self.fw.interrupt();
        self.pass();
        assert!(self.fw.state() == UsbDeviceState::Configured, "the wake-up alone");
        if !together {
            self.fw.model().host_bus_reset();
            self.fw.interrupt();
        }
        self.pass();
        assert!(self.fw.state() == UsbDeviceState::Default, "the bus reset");
        self.configure();
    }

    fn configure(&mut self) {
        self.fw.model().host_set_configuration();
        let classes: &mut [&mut dyn UsbClass<Bus>] = &mut [&mut self.drive];
        assert!(self.fw.control_no_data(classes, SET_CONFIGURATION));
        assert!(self.fw.state() == UsbDeviceState::Configured);
        self.pass();
    }

    /// The bus stops for some passes; meanwhile the drive is free for the scope's own files and the
    /// auto power-off.
    fn suspend(&mut self) {
        self.fw.suspend();
        for _ in 0..3 {
            self.pass();
            assert!(self.fw.state() == UsbDeviceState::Suspend);
            assert!(!self.disk.busy(), "a suspended command holds the drive");
        }
    }

    fn resume(&mut self) {
        self.fw.resume();
        self.pass();
        assert!(self.fw.state() == UsbDeviceState::Configured);
    }

    /// The scope saves a file while the PC has the drive mounted.
    fn scope_saves_a_file(&mut self) {
        self.disk.firmware_saves();
    }

    /// One main-loop pass: a poll of this test's own class list (the drive alone; the production
    /// lists are in `pass_usb_poll`), then `pass_drive_step`.
    fn pass(&mut self) {
        if self.flushing {
            self.flush();
        }
        let Pc { fw, drive, disk, flash, port, .. } = self;
        let classes: &mut [&mut dyn UsbClass<Bus>] = &mut [&mut *drive];
        fw.pass_with(classes, PASS_US);
        let state = fw.state();
        crate::drive::table_guard_session(
            state == UsbDeviceState::Configured,
            Some(flash),
            port,
            &mut || {},
            disk,
        );
        disk.bus_state(state);
        let mut called = false;
        let mut device = UsbDrive { flash, port, kick: &mut || {} };
        let _ = drive.poll_command(|command| {
            called = true;
            disk.handle(command, Some(&mut device))
        });
        if !called || state != UsbDeviceState::Configured {
            disk.abort();
        }
    }

    /// `FileState::flush_now` at the start: `Drive::abort`, then its first lend of the block, which
    /// clobbers it.
    fn flush(&mut self) {
        self.disk.flush_abort();
        let lent = self.disk.lend().map(|block| block.fill(0xEE));
        assert!(lent.is_some(), "the flush gets the block at once");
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
        assert_eq!(
            (csw.len(), &csw[..4], &csw[4..8]),
            (13, &b"USBS"[..], &self.tag.to_le_bytes()[..])
        );
        Some((csw[12], u32::from_le_bytes(csw[8..12].try_into().unwrap())))
    }

    /// The command block of a WRITE(10) (`read` false) or a READ(10) of `length` bytes = whole
    /// blocks.
    fn transfer(&mut self, read: bool, lba: u32, length: usize) -> bool {
        let [a, b, c, d] = lba.to_be_bytes();
        let [high, low] = ((length / SECTOR_SIZE) as u16).to_be_bytes();
        self.block(&[if read { 0x28 } else { 0x2A }, 0, a, b, c, d, 0, high, low, 0], length, read)
    }

    fn send_all(&mut self, data: &[u8]) -> bool {
        data.chunks(PACKET).all(|packet| self.send(packet))
    }

    /// WRITE(10) of whole blocks with all its data, as Linux sends it.
    fn write(&mut self, lba: u32, data: &[u8]) -> Option<(u8, u32)> {
        let taken = self.transfer(false, lba, data.len()) && self.send_all(data);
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
        assert!(self.transfer(true, lba, SECTOR_SIZE));
        let data =
            (0..SECTOR_SIZE / PACKET).flat_map(|_| self.receive().expect("read data")).collect();
        assert_eq!(self.status(), Some((PASSED, 0)));
        data
    }

    /// The write ends with a failed status, `residue` bytes not written and `sense`; the next
    /// commands work.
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
        let image = drive_flash::host::image();
        let data = vec![0x5A; count * SECTOR_SIZE];
        pc.refused(0x41, &data, data.len(), STALE);
        pc.refused(0x41, &data, data.len(), STALE); // the PC tries again: the mount is still stale
        assert!(pc.read_block(0x41) == blocks(&image, 0x41, 1), "a read works");
        pc.refused(0x41, &data, data.len(), STALE); // and does not clear the stale state
        assert!(drive_flash::host::image() == image, "flash untouched");
    }
}

#[test]
fn a_write_past_the_end_of_the_drive_ends_with_an_error() {
    for count in [1, 2, 25] {
        let mut pc = Pc::new();
        let data = vec![0x5A; count * SECTOR_SIZE];
        pc.refused(
            UsbDrive::BLOCK_COUNT - count as u32 + 1,
            &data,
            data.len(),
            (SENSE_LBA_OUT_OF_RANGE.key, SENSE_LBA_OUT_OF_RANGE.asc),
        );
    }
}

/// A write that ends exactly on the last block of the drive is taken.
#[test]
fn a_write_that_ends_on_the_last_block_of_the_drive_passes() {
    for count in [1, 2, 25] {
        let mut pc = Pc::new();
        let lba = UsbDrive::BLOCK_COUNT - count as u32;
        let data = vec![0x5A; count * SECTOR_SIZE];
        assert_eq!(pc.write(lba, &data), Some((PASSED, 0)), "{count} blocks at {lba}");
        assert!(blocks(&drive_flash::host::image(), lba, count) == data);
    }
}

#[test]
fn a_write_refused_at_table_bin_ends_with_an_error_wherever_the_block_lies() {
    let (table, _) = tests::table_block(&crate::test_drive::drive());
    for (before, count) in [(0, 1), (0, 2), (1, 2), (0, 25), (12, 25), (24, 25)] {
        let mut pc = Pc::new();
        let image = drive_flash::host::image();
        let lba = table - before as u32;
        let mut data = blocks(&image, lba, count);
        // a byte of TABLE.BIN; the other blocks are as in the flash
        data[before * SECTOR_SIZE] ^= 0xFF;
        let residue = (count - before - 1) * SECTOR_SIZE;
        pc.refused(lba, &data, residue, PROTECTED);
        // the latch: refused at the first block
        pc.refused(lba, &data, (count - 1) * SECTOR_SIZE, PROTECTED);
        assert!(drive_flash::host::image() == image, "flash untouched");
    }
}

#[test]
fn a_write_that_is_allowed_passes() {
    for count in [1, 2, 25] {
        let mut pc = Pc::new();
        let data = vec![0x5A; count * SECTOR_SIZE];
        assert_eq!(pc.write(1000, &data), Some((PASSED, 0)));
        assert!(blocks(&drive_flash::host::image(), 1000, count) == data);
        assert_eq!(pc.unit_ready(), Some((PASSED, 0)));
    }
}

/// `count` blocks, every packet different, so a shifted packet shows.
fn numbered(count: usize) -> Vec<u8> {
    (0..count * PACKETS_PER_BLOCK)
        .flat_map(|n| [(n as u16).to_le_bytes(); PACKET / 2].concat())
        .collect()
}

/// The flash holds the first `written` bytes of `data` at block `lba`; every other byte is as in
/// `before`.
fn assert_only_written(before: &[u8], lba: u32, data: &[u8], written: usize, what: &str) {
    let mut expected = before.to_vec();
    expected[lba as usize * SECTOR_SIZE..][..written].copy_from_slice(&data[..written]);
    let wrong: Vec<usize> = drive_flash::host::image()
        .chunks(SECTOR_SIZE)
        .zip(expected.chunks(SECTOR_SIZE))
        .enumerate()
        .filter(|(_, (is, want))| is != want)
        .map(|(block, _)| block)
        .collect();
    assert!(wrong.is_empty(), "{what}: wrong blocks {wrong:?}");
}

/// The suspend tests move `BLOCKS` blocks = `ALL` packets; `STOPS` = packets sent or received
/// before the suspend.
const BLOCKS: usize = 8;
const ALL: usize = BLOCKS * PACKETS_PER_BLOCK;
const STOPS: [usize; 9] = [
    0,
    1,
    PACKETS_PER_BLOCK - 1,
    PACKETS_PER_BLOCK,
    PACKETS_PER_BLOCK + 1,
    3 * PACKETS_PER_BLOCK,
    3 * PACKETS_PER_BLOCK + 10,
    ALL / 2,
    ALL - 1,
];

/// The write fails with ABORTED COMMAND; sent again, it is right.
#[test]
fn a_suspend_in_a_write_fails_it_with_no_block_out_of_place() {
    for stop in STOPS {
        let what = format!("suspend after {stop} packets");
        let mut pc = Pc::new();
        let (before, data) = (drive_flash::host::image(), numbered(BLOCKS));
        let (sent, rest) = data.split_at(stop * PACKET);
        assert!(pc.transfer(false, 1000, data.len()) && pc.send_all(sent), "{what}");
        pc.suspend();
        pc.resume();
        assert!(pc.send_all(rest), "{what}: the rest is taken");
        let status = pc.status();
        assert_only_written(&before, 1000, &data, sent.len() / SECTOR_SIZE * SECTOR_SIZE, &what);
        assert_eq!(status, Some((FAILED, rest.len() as u32)), "{what}");
        assert_eq!(pc.sense(), ABORTED, "{what}");
        assert_eq!(pc.write(1000, &data), Some((PASSED, 0)), "{what}: sent again");
        assert_only_written(&before, 1000, &data, data.len(), &what);
    }
}

#[test]
fn a_suspend_after_the_last_data_of_a_write_keeps_its_passed_status() {
    let mut pc = Pc::new();
    let (before, data) = (drive_flash::host::image(), numbered(BLOCKS));
    assert!(pc.transfer(false, 1000, data.len()) && pc.send_all(&data));
    pc.suspend();
    pc.resume();
    assert_eq!(pc.status(), Some((PASSED, 0)));
    assert_only_written(&before, 1000, &data, data.len(), "all sent");
    assert_eq!(pc.unit_ready(), Some((PASSED, 0)));
}

/// A write refused at TABLE.BIN before the suspend keeps its own status and sense.
#[test]
fn a_suspend_in_a_refused_write_keeps_the_refusal() {
    let (table, _) = tests::table_block(&crate::test_drive::drive());
    let mut pc = Pc::new();
    let before = drive_flash::host::image();
    let mut data = blocks(&before, table, BLOCKS);
    data[0] ^= 0xFF;
    let (sent, rest) = data.split_at(SECTOR_SIZE + 3 * PACKET);
    assert!(pc.transfer(false, table, data.len()) && pc.send_all(sent));
    pc.suspend();
    pc.resume();
    assert!(pc.send_all(rest));
    assert_eq!(pc.status(), Some((FAILED, (data.len() - SECTOR_SIZE) as u32)));
    assert_eq!(pc.sense(), PROTECTED);
    assert!(drive_flash::host::image() == before, "flash untouched");
}

#[test]
fn a_bus_reset_after_a_suspend_in_a_write_leaves_no_block_out_of_place() {
    for stop in STOPS {
        let what = format!("suspend after {stop} packets");
        let mut pc = Pc::new();
        let (before, data) = (drive_flash::host::image(), numbered(BLOCKS));
        assert!(
            pc.transfer(false, 1000, data.len()) && pc.send_all(&data[..stop * PACKET]),
            "{what}"
        );
        pc.suspend();
        pc.bus_reset();
        assert_only_written(&before, 1000, &data, stop / PACKETS_PER_BLOCK * SECTOR_SIZE, &what);
        assert_eq!(pc.unit_ready(), Some((PASSED, 0)), "{what}");
        assert_eq!(pc.write(1000, &data), Some((PASSED, 0)), "{what}: sent again");
        assert_only_written(&before, 1000, &data, data.len(), &what);
    }
}

/// A PC that forgets the command and starts it again without the reset the transport asks for: the
/// new command block and data are taken as the rest of the old data and dropped; the old tag in the
/// status makes the PC reset the bus.
#[test]
fn a_write_started_again_after_a_suspend_without_a_reset_writes_nothing() {
    let mut pc = Pc::new();
    let (before, data) = (drive_flash::host::image(), numbered(BLOCKS));
    let sent = 2 * PACKETS_PER_BLOCK + 3;
    assert!(pc.transfer(false, 1000, data.len()) && pc.send_all(&data[..sent * PACKET]));
    let old_tag = pc.tag.to_le_bytes();
    pc.suspend();
    pc.resume();
    assert!(pc.transfer(false, 1000, data.len()) && pc.send_all(&data[..(ALL - sent) * PACKET]));
    let status = pc.receive().expect("a status");
    assert_eq!((&status[4..8], status[12]), (&old_tag[..], FAILED));
    assert_only_written(&before, 1000, &data, 2 * SECTOR_SIZE, "started again");
    pc.bus_reset();
    assert_eq!(pc.write(1000, &data), Some((PASSED, 0)));
    assert_only_written(&before, 1000, &data, data.len(), "after the reset");
}

/// The rest of the data is filler, the failed status says so, and the PC reads again.
#[test]
fn a_suspend_in_a_read_fails_it_and_the_next_read_is_right() {
    for (stop, reset) in STOPS.into_iter().flat_map(|stop| [(stop, false), (stop, true)]) {
        let what = format!("suspend after {stop} packets, bus reset {reset}");
        let mut pc = Pc::new();
        let data = numbered(BLOCKS);
        assert_eq!(pc.write(1000, &data), Some((PASSED, 0)));
        assert!(pc.transfer(true, 1000, data.len()));
        for packet in data.chunks(PACKET).take(stop) {
            assert!(pc.receive().as_deref() == Some(packet), "{what}");
        }
        pc.suspend();
        if reset {
            pc.bus_reset();
        } else {
            pc.resume();
            let rest: Vec<Vec<u8>> =
                (stop..ALL).map(|_| pc.receive().expect("the rest of the data")).collect();
            let (status, _) = pc.status().expect("a status");
            if status == PASSED {
                assert!(rest.concat() == data[stop * PACKET..], "{what}: passed with wrong data");
            } else {
                assert_eq!(pc.sense(), ABORTED, "{what}");
            }
        }
        for block in 0..BLOCKS {
            assert!(
                pc.read_block(1000 + block as u32) == blocks(&data, block as u32, 1),
                "{what}: read again"
            );
        }
    }
}

#[test]
fn a_suspend_between_two_commands_changes_nothing() {
    for reset in [false, true] {
        let mut pc = Pc::new();
        let (before, data) = (drive_flash::host::image(), numbered(BLOCKS));
        assert_eq!(pc.unit_ready(), Some((PASSED, 0)));
        pc.suspend();
        if reset {
            pc.bus_reset();
        } else {
            pc.resume();
        }
        assert_eq!(pc.write(1000, &data), Some((PASSED, 0)));
        assert_only_written(&before, 1000, &data, data.len(), "write after a suspend");
        assert!(pc.read_block(1001) == blocks(&data, 1, 1));
    }
}

/// The unsafe drive, a suspend at each stop of a WRITE: the blocks sent before are in place,
/// nothing else changed, one FAILED status with ABORTED COMMAND; the same write sent again is right
/// and counts as the host's write.
#[test]
fn unsafe_drive_a_suspend_in_a_write_fails_it_with_no_block_out_of_place() {
    for (stop, reset) in STOPS.into_iter().flat_map(|stop| [(stop, false), (stop, true)]) {
        let what = format!("unsafe drive, suspend after {stop} packets, bus reset {reset}");
        let mut pc = Pc::unprotected();
        let (before, data) = (drive_flash::host::image(), numbered(BLOCKS));
        let (sent, rest) = data.split_at(stop * PACKET);
        assert!(pc.transfer(false, 1000, data.len()) && pc.send_all(sent), "{what}");
        pc.suspend();
        if reset {
            pc.bus_reset();
            // The transport dropped the command with the reset: the PC starts a command again, no
            // status of the old one.
            assert_only_written(
                &before,
                1000,
                &data,
                sent.len() / SECTOR_SIZE * SECTOR_SIZE,
                &what,
            );
        } else {
            pc.resume();
            assert!(pc.send_all(rest), "{what}: the rest is taken");
            let status = pc.status();
            assert_only_written(
                &before,
                1000,
                &data,
                sent.len() / SECTOR_SIZE * SECTOR_SIZE,
                &what,
            );
            assert_eq!(status, Some((FAILED, rest.len() as u32)), "{what}");
            assert_eq!(pc.sense(), ABORTED, "{what}");
        }
        assert_eq!(pc.write(1000, &data), Some((PASSED, 0)), "{what}: sent again");
        assert_only_written(&before, 1000, &data, data.len(), &what);
        assert!(pc.disk.take_host_write(), "{what}");
    }
}

/// The unsafe drive: a suspend after the last data keeps the passed status, a suspend between
/// commands changes nothing.
#[test]
fn unsafe_drive_a_suspend_after_the_data_or_between_commands_changes_nothing() {
    let mut pc = Pc::unprotected();
    let (before, data) = (drive_flash::host::image(), numbered(BLOCKS));
    assert_eq!(pc.unit_ready(), Some((PASSED, 0)));
    pc.suspend();
    pc.resume();
    assert!(pc.transfer(false, 1000, data.len()) && pc.send_all(&data));
    assert_eq!(pc.status(), Some((PASSED, 0)));
    pc.suspend();
    pc.resume();
    assert_only_written(&before, 1000, &data, data.len(), "unsafe drive write, suspend after it");
    assert!(pc.read_block(1001) == blocks(&data, 1, 1));
}

/// The unsafe drive: PREVENT ALLOW MEDIUM REMOVAL (either bit) passes with no residue, as it did
/// when the class passed it on as an unknown opcode; the drive does not change.
#[test]
fn unsafe_drive_prevent_allow_medium_removal_passes() {
    let mut pc = Pc::unprotected();
    let before = drive_flash::host::image();
    for prevent in [1u8, 0] {
        assert!(pc.block(&[0x1E, 0, 0, 0, prevent, 0], 0, false));
        assert_eq!(pc.status(), Some((PASSED, 0)), "prevent {prevent}");
    }
    assert_eq!(pc.unit_ready(), Some((PASSED, 0)));
    assert!(drive_flash::host::image() == before && !pc.disk.take_host_write());
}

/// The unsafe drive: the normal copy (no suspend) is written in place and seen by
/// `take_host_write`.
#[test]
fn unsafe_drive_a_normal_copy_is_written_in_place() {
    let mut pc = Pc::unprotected();
    let (before, data) = (drive_flash::host::image(), numbered(BLOCKS));
    assert!(!pc.disk.take_host_write());
    assert_eq!(pc.write(1000, &data), Some((PASSED, 0)));
    assert_only_written(&before, 1000, &data, data.len(), "unsafe drive copy");
    assert!(pc.disk.take_host_write() && !pc.disk.take_host_write());
}

/// The flush in a running WRITE with the unit still powered: the blocks before it are in place, the
/// command ends FAILED once.
#[test]
fn a_flush_in_a_write_fails_it_with_no_block_out_of_place() {
    for stop in STOPS {
        let what = format!("flush after {stop} packets");
        let mut pc = Pc::new();
        let (before, data) = (drive_flash::host::image(), numbered(BLOCKS));
        let (sent, rest) = data.split_at(stop * PACKET);
        assert!(pc.transfer(false, 1000, data.len()) && pc.send_all(sent), "{what}");
        pc.flush();
        assert!(pc.send_all(rest), "{what}: the rest is taken");
        let status = pc.status();
        if stop == 0 {
            // no data moved yet: nothing of the command is lost, it runs on (see the test below)
            assert_eq!(status, Some((PASSED, 0)), "{what}");
            assert_only_written(&before, 1000, &data, data.len(), &what);
            continue;
        }
        assert_only_written(&before, 1000, &data, sent.len() / SECTOR_SIZE * SECTOR_SIZE, &what);
        assert_eq!(status, Some((FAILED, rest.len() as u32)), "{what}");
        assert_eq!(pc.sense(), ABORTED, "{what}");
        assert_eq!(pc.unit_ready(), Some((PASSED, 0)), "{what}: the next command");
        assert_eq!(pc.write(1000, &data), Some((PASSED, 0)), "{what}: sent again");
        assert_only_written(&before, 1000, &data, data.len(), &what);
    }
}

/// No data moved yet: the flush takes nothing the command needs, it runs on and passes.
#[test]
fn a_flush_before_the_first_data_of_a_write_leaves_it_alone() {
    let mut pc = Pc::new();
    let (before, data) = (drive_flash::host::image(), numbered(BLOCKS));
    assert!(pc.transfer(false, 1000, data.len()));
    pc.flush();
    assert!(pc.send_all(&data));
    assert_eq!(pc.status(), Some((PASSED, 0)));
    assert_only_written(&before, 1000, &data, data.len(), "flush before the data");
}

/// The flush every pass (low battery that does not cut the power): no hang, no shifted block, and
/// an idle flush fails nothing.
#[test]
fn a_flush_every_pass_in_a_write_fails_it_once_and_the_next_command_runs() {
    for stop in STOPS {
        let what = format!("flush every pass from {stop} packets");
        let mut pc = Pc::new();
        let (before, data) = (drive_flash::host::image(), numbered(BLOCKS));
        let (sent, rest) = data.split_at(stop * PACKET);
        assert!(pc.transfer(false, 1000, data.len()) && pc.send_all(sent), "{what}");
        pc.flushing = true;
        assert!(pc.send_all(rest), "{what}: the rest is taken");
        let status = pc.status();
        let written = if stop == 0 { 0 } else { sent.len() / SECTOR_SIZE * SECTOR_SIZE };
        assert_only_written(&before, 1000, &data, written, &what);
        assert!(matches!(status, Some((FAILED, _))), "{what}: {status:?}");
        assert_eq!(pc.sense(), ABORTED, "{what}");
        for _ in 0..4 {
            assert_eq!(pc.unit_ready(), Some((PASSED, 0)), "{what}: idle flushes fail nothing");
        }
        pc.flushing = false;
        assert_eq!(
            pc.read_block(1000),
            drive_flash::host::image()[1000 * SECTOR_SIZE..][..SECTOR_SIZE].to_vec(),
            "{what}: a read"
        );
        assert_eq!(pc.write(1000, &data), Some((PASSED, 0)), "{what}: sent again");
        assert_only_written(&before, 1000, &data, data.len(), &what);
    }
}

/// A flush with no command running does not fail the next command, a write included.
#[test]
fn a_flush_with_no_command_fails_nothing() {
    let mut pc = Pc::new();
    let (before, data) = (drive_flash::host::image(), numbered(BLOCKS));
    for _ in 0..5 {
        pc.flush();
        pc.pass();
    }
    assert_eq!(pc.unit_ready(), Some((PASSED, 0)));
    assert_eq!(pc.write(1000, &data), Some((PASSED, 0)));
    assert_only_written(&before, 1000, &data, data.len(), "write after idle flushes");
}

/// Commands whose USB data length or direction does not fit: (command, what the PC announces, IN).
/// Each ends with a failed status and INVALID FIELD, and the drive is free for the scope's saves.
#[test]
fn a_command_whose_data_phase_does_not_fit_ends_with_an_error() {
    let read = [0x28, 0, 0, 0, 0, 40, 0, 0, 2, 0];
    let cases: [(&str, &[u8], usize, bool); 9] = [
        ("INQUIRY, too short", &[0x12, 0, 0, 0, 36, 0], 5, true),
        ("INQUIRY, no data", &[0x12, 0, 0, 0, 36, 0], 0, true),
        ("REQUEST SENSE, too short", &[0x03, 0, 0, 0, 18, 0], 8, true),
        ("READ CAPACITY, too short", &[0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0], 4, true),
        ("READ, one of two blocks", &read, SECTOR_SIZE, true),
        ("READ, a cut block", &read, SECTOR_SIZE + 100, true),
        ("READ, no data", &read, 0, true),
        ("READ, data to the scope", &read, 2 * SECTOR_SIZE, false),
        ("INQUIRY, data to the scope", &[0x12, 0, 0, 0, 36, 0], 36, false),
    ];
    for ((what, cdb, length, direction_in), unprotected) in
        cases.into_iter().flat_map(|case| [(case, false), (case, true)])
    {
        let mut pc = Pc::build(unprotected);
        assert!(pc.block(cdb, length, direction_in), "{what}");
        if direction_in {
            for _ in 0..length.div_ceil(PACKET) {
                assert!(pc.receive().is_some(), "{what}: data");
            }
        } else {
            assert!(pc.send_all(&vec![0; length]), "{what}: data");
        }
        assert!(matches!(pc.status(), Some((FAILED, _))), "{what}");
        assert!(!pc.disk.busy(), "{what}: the drive is free");
        assert_eq!(pc.sense(), INVALID_FIELD, "{what}");
        assert_eq!(pc.unit_ready(), Some((PASSED, 0)), "{what}: the next command");
    }
}

/// REQUEST SENSE gives the reason of the last failure once. While the scope holds the block of a
/// failed status write the PC sees no medium: the answer is NOT READY, and the reason stays.
#[test]
fn request_sense_tells_the_reason_once_and_keeps_it_while_there_is_no_medium() {
    let mut pc = Pc::new();
    assert!(pc.block(&[0xFF; 10], 0, false));
    assert_eq!(pc.status(), Some((FAILED, 0)), "an unknown command");
    pc.disk.lend_keep(|_, _| ((), true)).expect("the drive is free");
    assert_eq!(pc.sense(), NO_MEDIUM);
    assert_eq!(pc.sense(), NO_MEDIUM, "told at each request");
    pc.disk.lend_keep(|_, _| ((), false)).expect("the drive is free");
    assert_eq!(pc.sense(), INVALID_OPCODE, "the reason from before");
    assert_eq!(pc.sense(), (0, 0), "told once");
}

/// A WRITE of two blocks whose PC announces fewer bytes to USB: whole packets, a short last packet,
/// one byte short. It ends with a failed status when the announced bytes are in; the whole blocks
/// are written, a cut block is not.
#[test]
fn a_write_with_less_usb_data_than_its_blocks_ends_with_an_error() {
    let block = SECTOR_SIZE;
    let lengths = [PACKET, 100, block - 1, block, block + PACKET, block + 100, 2 * block - 1];
    for (announced, unprotected) in lengths.into_iter().flat_map(|n| [(n, false), (n, true)]) {
        let what = format!("two blocks, {announced} bytes announced, unprotected {unprotected}");
        let mut pc = Pc::build(unprotected);
        let (before, data) = (drive_flash::host::image(), numbered(2));
        assert!(pc.block(&[0x2A, 0, 0, 0, 0x03, 0xE8, 0, 0, 2, 0], announced, false), "{what}");
        assert!(pc.send_all(&data[..announced]), "{what}: the data is taken");
        assert_eq!(pc.status(), Some((FAILED, 0)), "{what}");
        assert!(!pc.disk.busy(), "{what}: the drive is free");
        assert_only_written(&before, 1000, &data, announced / block * block, &what);
        assert_eq!(pc.sense(), INVALID_FIELD, "{what}");
        assert_eq!(pc.unit_ready(), Some((PASSED, 0)), "{what}: the next command");
        assert_eq!(pc.write(1000, &data), Some((PASSED, 0)), "{what}: a whole write");
        assert_only_written(&before, 1000, &data, data.len(), &what);
    }
}

/// VERIFY(10) with BYTCHK = 1 asks for a compare with data it sends: refused, never "equal" without
/// a look. Without data it passes.
#[test]
fn a_verify_with_data_to_compare_is_refused_and_one_without_passes() {
    for unprotected in [false, true] {
        let mut pc = Pc::build(unprotected);
        let before = drive_flash::host::image();
        assert!(pc.block(&[0x2F, 0x02, 0, 0, 0, 40, 0, 0, 1, 0], SECTOR_SIZE, false));
        assert!(pc.send_all(&[0xA5; SECTOR_SIZE]));
        assert_eq!(pc.status(), Some((FAILED, SECTOR_SIZE as u32)), "unprotected {unprotected}");
        assert_eq!(pc.sense(), INVALID_FIELD, "unprotected {unprotected}");
        assert!(pc.block(&[0x2F, 0, 0, 0, 0, 40, 0, 0, 1, 0], 0, false));
        assert_eq!(pc.status(), Some((PASSED, 0)), "unprotected {unprotected}");
        assert!(drive_flash::host::image() == before, "flash untouched");
    }
}

/// The PC sleeps with the drive mounted: its view of the FAT outlives a resume, so a file the scope
/// saved before or during the sleep stays safe from the PC's old FAT.
#[test]
fn a_mount_stays_stale_over_a_suspend_and_resume() {
    for save_in_the_sleep in [false, true] {
        let mut pc = Pc::new();
        pc.read_block(0x40);
        if !save_in_the_sleep {
            pc.scope_saves_a_file();
        }
        pc.suspend();
        if save_in_the_sleep {
            pc.disk.firmware_saves_metadata();
        }
        pc.resume();
        let image = drive_flash::host::image();
        pc.refused(1000, &[0x5A; SECTOR_SIZE], SECTOR_SIZE, STALE);
        assert!(drive_flash::host::image() == image, "flash untouched");
    }
}

/// A pulled cable is a suspend that a bus reset ends: the PC mounts anew and writes.
#[test]
fn a_replug_ends_the_stale_mount() {
    let mut pc = Pc::new();
    pc.read_block(0x40);
    pc.suspend();
    pc.disk.firmware_saves_metadata();
    pc.bus_reset();
    assert_eq!(pc.write(1000, &[0x5A; SECTOR_SIZE]), Some((PASSED, 0)));
}

#[test]
fn a_replug_that_wakes_the_bus_before_its_reset_ends_the_stale_mount() {
    for together in [true, false] {
        let mut pc = Pc::new();
        pc.read_block(0x40);
        pc.suspend();
        pc.disk.firmware_saves_metadata();
        pc.attach_after_suspend(together);
        let written = pc.write(1000, &[0x5A; SECTOR_SIZE]);
        assert_eq!(written, Some((PASSED, 0)), "one interrupt entry: {together}");
    }
}

/// The PC slept and went on with its mount; a bus reset later is its error handling.
#[test]
fn a_bus_reset_after_a_resumed_sleep_keeps_the_mount_stale() {
    let mut pc = Pc::new();
    pc.read_block(0x40);
    pc.suspend();
    pc.disk.firmware_saves_metadata();
    pc.resume();
    pc.pass();
    pc.bus_reset();
    pc.refused(1000, &[0x5A; SECTOR_SIZE], SECTOR_SIZE, STALE);
}

/// A bus reset without a suspend is the PC's error handling: it keeps its mount.
#[test]
fn a_bus_reset_alone_keeps_the_mount_stale() {
    let mut pc = Pc::new();
    pc.scope_saves_a_file();
    pc.bus_reset();
    pc.refused(1000, &[0x5A; SECTOR_SIZE], SECTOR_SIZE, STALE);
}
