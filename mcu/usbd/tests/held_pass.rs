//! Passes that hold the main loop for seconds (console `SHADOW?` compare, 3.59 s on the unit)
//! against a host that reads one 4 KiB block of the drive (usbmsc) and then resets the
//! port. The pass is the fw's: `device.poll`, the console command, one step of the drive command.
//! `served` = the command also does both every `SERVE_US` (fw console_cmd/screen.rs
//! `HeldUsb::serve`).

mod model;

use model::fw::{
    Bus, DEVICE_DESCRIPTOR_LENGTH, Fw, GET_DEVICE_DESCRIPTOR, allocator, is_device_descriptor,
};
use model::{Handshake, SetupBlockedWhen, SetupWhileRxPending, Variant};
use usbmsc::subclass::scsi::Scsi;
use usbmsc::transport::bbb::BulkOnly;

const VARIANT: Variant = Variant {
    setup: SetupWhileRxPending::AcceptUnflagged,
    blocked_when: SetupBlockedWhen::RxPending,
};
type Drive = Scsi<BulkOnly<'static, Bus, &'static mut [u8]>>;

const EP: usize = 1;
const BLOCK: usize = 4096;
/// `LOOP?` exmax of the unit run
const HELD_PASS_US: u64 = 3_589_033;
/// one served step: 64 read-back pixels of the compare (3.59 s / 76800 px x 64)
const SERVE_US: u64 = 3_000;
/// Linux sd command time
const COMMAND_US: u64 = 30_000_000;

struct Unit {
    fw: Fw,
    drive: Drive,
    done: usize,
    received: Vec<u8>,
}

impl Unit {
    fn boot() -> Unit {
        let (peripheral, bus) = allocator(VARIANT);
        let buffer: &'static mut [u8] = Box::leak(vec![0u8; 512].into_boxed_slice());
        let drive = Scsi::new(bus, 64, 0, buffer).unwrap();
        let mut fw = Fw::build(peripheral, bus);
        fw.bus_reset();
        Unit { fw, drive, done: 0, received: Vec::new() }
    }

    fn poll(&mut self) {
        self.fw.pass_with(&mut [&mut self.drive], 0);
    }

    /// drivers msc.rs `read_phase`
    fn serve_drive(&mut self) {
        let done = &mut self.done;
        let _ = self.drive.poll_command(|mut command| {
            if *done < BLOCK {
                *done += command.write_data(&[0xA5; BLOCK][*done..])?;
            }
            if *done >= BLOCK {
                command.pass(BLOCK as u32);
            }
            Ok(())
        });
    }

    /// The host's IN tokens arrive all the time: it takes whatever is loaded.
    fn host_takes(&mut self) {
        while let Handshake::Data(data) = self.fw.host_in(EP) {
            self.received.extend_from_slice(&data);
        }
    }

    /// One main pass (main.rs `main_pass`: poll, console command, `pass_usb_resume`).
    fn held_pass(&mut self, served: bool) {
        self.poll();
        self.host_takes();
        if served {
            for _ in 0..HELD_PASS_US / SERVE_US {
                self.poll();
                self.serve_drive();
                self.host_takes();
            }
        }
        self.fw.now_us += HELD_PASS_US;
        self.serve_drive();
        self.host_takes();
    }

    /// READ(10) of one block, then held passes until the block and its status are there or the host
    /// gives up.
    fn read_block(&mut self, served: bool) -> usize {
        let mut cbw = Vec::new();
        cbw.extend_from_slice(&0x43425355u32.to_le_bytes());
        cbw.extend_from_slice(&1u32.to_le_bytes());
        cbw.extend_from_slice(&(BLOCK as u32).to_le_bytes());
        cbw.extend_from_slice(&[0x80, 0, 10, 0x28, 0, 0, 0, 0x07, 0xb6, 0, 0, 1, 0]);
        cbw.resize(31, 0);
        assert_eq!(self.fw.host_out(EP, &cbw), Handshake::Ack);
        let start = self.fw.now_us;
        while self.received.len() < BLOCK + 13 && self.fw.now_us - start < COMMAND_US {
            self.held_pass(served);
        }
        self.received.len()
    }
}

#[test]
fn a_read_under_held_passes_runs_out_of_time_on_a_packet_boundary() {
    let mut unit = Unit::boot();
    let got = unit.read_block(false);
    println!("{got} B in {COMMAND_US} us");
    // the model serves at most 2 packets per held pass (the unit moved 28 packets = 1792 B in
    // this time: the model is the stricter one); 30 s = 9 held passes, 17 packets in them
    let passes = COMMAND_US.div_ceil(HELD_PASS_US);
    assert_eq!((passes, got), (9, 17 * 64), "{got} B");
}

#[test]
fn a_served_read_ends_in_the_first_held_pass() {
    let mut unit = Unit::boot();
    let start = unit.fw.now_us;
    assert_eq!(unit.read_block(true), BLOCK + 13);
    assert_eq!(unit.fw.now_us - start, HELD_PASS_US);
    assert!(unit.received[..BLOCK].iter().all(|&byte| byte == 0xA5));
    // the status block: 'USBS', the tag of the command, residue 0, status Passed
    let csw = &unit.received[BLOCK..];
    assert_eq!(csw[..4], 0x53425355u32.to_le_bytes());
    assert_eq!(csw[4..8], 1u32.to_le_bytes());
    assert_eq!(csw[8..12], [0; 4]);
    assert_eq!(csw[12], 0);
}

#[test]
fn a_port_reset_is_answered_only_by_a_poll() {
    let mut unit = Unit::boot();
    unit.fw.model().host_bus_reset();
    unit.fw.interrupt();
    // the held pass: interrupts run, no poll. No handshake = the host's error -71.
    assert_eq!(unit.fw.host_setup(GET_DEVICE_DESCRIPTOR), Handshake::None);
    unit.poll();
    let acked = unit.fw.host_setup(GET_DEVICE_DESCRIPTOR) == Handshake::Ack;
    assert!(acked);
    assert!(is_device_descriptor(&unit.fw.finish_control_in(
        GET_DEVICE_DESCRIPTOR,
        acked,
        DEVICE_DESCRIPTOR_LENGTH
    )));
}
