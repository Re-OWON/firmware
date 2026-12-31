//! Host tests of the USB disk with the firmware's own use of the drive (`mcu/fw/src/drive.rs`):
//! the guard's look-up, the saves, the restore of SYSTEM/TABLE.BIN, on the host flash double
//! (drive_flash::host). The drive is the test drive of crate fat; the rules of the disk alone are
//! tested in `mcu/usb-disk/src/tests.rs`.
use crate::clock;
use crate::console_cmd::host_harness::{Harness, PASS_MS, drive_with};
use crate::console_cmd::save_cut_tests::file;
use crate::drive_flash::{self, SECTOR_SIZE, SpiFlash};
use crate::gpio::{self, PortA};
use drivers::usb_drive::UsbDrive;
use fat::{SECTOR, Sector, TableGuard, Volume};
use files::Lend as _;
use usb_device::device::UsbDeviceState;
use usb_disk::{BLOCK_SIZE, Disk};

pub(super) struct Mem(pub(super) Vec<u8>);
impl fat::Disk for Mem {
    type Error = ();
    fn read(&mut self, addr: u32, buf: &mut [u8]) -> Result<(), ()> {
        let a = addr as usize;
        buf.copy_from_slice(self.0.get(a..a + buf.len()).ok_or(())?);
        Ok(())
    }
    fn write_sector(&mut self, addr: u32, data: &Sector) -> Result<(), ()> {
        self.0[addr as usize..addr as usize + data.len()].copy_from_slice(data);
        Ok(())
    }
}

/// The drive in the host flash, a Disk armed on it (the guard found as at boot).
struct Rig {
    flash: SpiFlash,
    port: PortA,
    disk: Disk<'static>,
}

impl Rig {
    fn new(image: Vec<u8>) -> Rig {
        drive_flash::host::load(image.clone());
        clock::host::set_ms(0);
        let block: &'static mut [u8; SECTOR_SIZE] = Box::leak(Box::new([0u8; SECTOR_SIZE]));
        let mut r = Rig {
            flash: drive_flash::host::flash(clock::host::clock()),
            port: gpio::host_port_a(),
            disk: Disk::new(block, "HDS307S"),
        };
        r.arm(image);
        r
    }
    fn arm(&mut self, image: Vec<u8>) {
        self.disk
            // as drive::table_guard_session
            .set_data_start(Volume::mount(&mut Mem(image.clone())).map_or(u32::MAX, |v| v.data));
        self.disk.arm_table_guard(TableGuard::find(&mut Mem(image)));
    }
    /// The PC's `block`: `write_block` as `write_phase` calls it.
    fn pc_write(&mut self, block: u32, bytes: &[u8]) -> Option<(u8, u8)> {
        let mut device = UsbDrive { flash: &self.flash, port: &self.port, kick: &mut || {} };
        let written = self.disk.write_pc_block(&mut device, block * BLOCK_SIZE, bytes);
        written.err().map(|s| (s.key, s.asc))
    }
    fn flash(&self) -> Vec<u8> {
        drive_flash::host::image()
    }
}

/// The cable out and in again: a Suspend, then the bus reset of the new attach.
fn replug(r: &mut Rig) {
    r.disk.bus_state(UsbDeviceState::Suspend);
    r.disk.bus_state(UsbDeviceState::Default);
}

/// Drive block of the data cluster of TABLE.BIN, and the FAT block.
pub(super) fn table_block(image: &[u8]) -> (u32, u32) {
    let mut m = Mem(image.to_vec());
    let v = Volume::mount(&mut m).unwrap();
    let e = v.lookup(&mut m, "SYSTEM/TABLE.BIN").unwrap().unwrap();
    ((v.data + (u32::from(e.cluster) - 2) * SECTOR as u32) / SECTOR as u32, v.fat / SECTOR as u32)
}

fn block_of(image: &[u8], block: u32) -> Vec<u8> {
    image[block as usize * SECTOR..][..SECTOR].to_vec()
}

/// The same write of TABLE.BIN's sector: refused, accepted once the unsafe drive is on (after the
/// attach that follows, too), refused again by the disk of the next start.
#[test]
fn the_unsafe_drive_takes_a_write_of_the_table_until_the_restart() {
    let image = crate::test_drive::drive();
    let mut r = Rig::new(image.clone());
    let (data, _) = table_block(&image);
    let mut bad = block_of(&image, data);
    bad[0] ^= 0xFF;
    assert_eq!(r.pc_write(data, &bad), Some((0x07, 0x27)));
    r.disk.serve_unprotected();
    replug(&mut r);
    for configured in [false, true] {
        let flash = Some(&r.flash);
        crate::drive::table_guard_session(configured, flash, &r.port, &mut || {}, &mut r.disk);
    }
    assert!(!r.disk.replug_due(), "commands run");
    assert_eq!(r.pc_write(data, &bad), None);
    assert!(block_of(&r.flash(), data) == bad, "the PC's bytes are in the flash");
    let mut next = Rig::new(image.clone());
    assert_eq!(next.pc_write(data, &bad), Some((0x07, 0x27)));
    assert!(next.flash() == image);
}

#[test]
fn session_looks_up_the_guard_only_after_the_bus_left_configured_and_keeps_the_latch() {
    let image = crate::test_drive::drive();
    let mut r = Rig::new(image.clone());
    let (data, _) = table_block(&image);
    let mut bad = block_of(&image, data);
    bad[1] ^= 1;
    assert!(r.pc_write(data, &bad).is_some());
    // Configured with no break in between: nothing is armed again, the latch stays
    crate::drive::table_guard_session(true, Some(&r.flash), &r.port, &mut || {}, &mut r.disk);
    assert!(r.disk.pc_writes_stopped());
    crate::drive::table_guard_session(false, Some(&r.flash), &r.port, &mut || {}, &mut r.disk);
    assert!(r.disk.pc_writes_stopped(), "not Configured: still stopped");
    crate::drive::table_guard_session(true, Some(&r.flash), &r.port, &mut || {}, &mut r.disk);
    assert!(!r.disk.replug_due() && r.disk.pc_writes_stopped(), "found again, the latch stays");
    replug(&mut r); // ends the session
    assert!(!r.disk.pc_writes_stopped());
    assert!(r.pc_write(data, &bad).is_some(), "the guard was found again");
}

/// The latch: a refusal, then a bus reset (not Configured, then Configured) in the middle of the
/// PC's writes: the next write (the directory block of a file whose FAT block was refused) is still
/// refused.
#[test]
fn refusal_bus_reset_configured_next_write_is_still_refused() {
    let image = crate::test_drive::drive();
    let mut r = Rig::new(image.clone());
    let (data, fat) = table_block(&image);
    let mut bad = block_of(&image, data);
    bad[3] ^= 1;
    assert_eq!(r.pc_write(data, &bad), Some((0x07, 0x27)));
    // bus reset
    crate::drive::table_guard_session(false, Some(&r.flash), &r.port, &mut || {}, &mut r.disk);
    // Configured again
    crate::drive::table_guard_session(true, Some(&r.flash), &r.port, &mut || {}, &mut r.disk);
    assert!(r.disk.pc_writes_stopped());
    assert_eq!(r.pc_write(fat + 40, &[0x5A; SECTOR]), Some((0x07, 0x27)));
    assert!(r.flash() == image, "flash untouched");
}

/// A calibration area whose master is the one in the test drive's TABLE.BIN (the drive's file has a
/// wrong check value, so a restore writes it).
fn calibration() -> [u8; settings::calib::LEN] {
    let mut a = [0x5A; settings::calib::LEN];
    let master = &crate::test_drive::record::TABLE[scope_core::fe::MASTER_SHIFT..]
        [..scope_core::fe::MASTER_LEN];
    a[..master.len()].copy_from_slice(master);
    a
}

fn table_state(image: Vec<u8>, flash: &[u8; settings::calib::LEN]) -> settings::table::State {
    settings::table::keep(
        &mut Mem(image),
        &mut [0; SECTOR],
        flash,
        fpgamap::adc_side::GAIN_CELL,
        false,
    )
}

#[test]
fn restore_table_reports_the_changed_drive_and_finds_the_guard_again() {
    let image = crate::test_drive::drive();
    let mut r = Rig::new(image.clone());
    let cal = calibration();
    assert_eq!(table_state(image.clone(), &cal), settings::table::State::Differs);
    assert!(!r.disk.unit_attention && !r.disk.replug_due());
    let state = crate::drive::restore_table(Some(&r.flash), &r.port, &mut || {}, &mut r.disk, &cal);
    assert_eq!(state, Ok(settings::table::State::Equal));
    assert_eq!(
        table_state(r.flash(), &cal),
        settings::table::State::Equal,
        "the drive in the flash holds the file"
    );
    assert!(r.disk.unit_attention, "the PC hears UNIT ATTENTION before its next command");
    assert!(r.disk.replug_due() && !r.disk.pc_writes_stopped());
    // before the PC's next command the session finds the guard of the new file and arms it
    crate::drive::table_guard_session(true, Some(&r.flash), &r.port, &mut || {}, &mut r.disk);
    assert!(!r.disk.replug_due());
    let (data, _) = table_block(&r.flash());
    let mut bad = block_of(&r.flash(), data);
    bad[0x200] ^= 1;
    assert_eq!(r.pc_write(data, &bad), Some((0x07, 0x27)), "the new TABLE.BIN is guarded");
}

#[test]
fn restore_table_keeps_the_latch_set_by_a_refusal() {
    let image = crate::test_drive::drive();
    let mut r = Rig::new(image.clone());
    let (data, _) = table_block(&image);
    let mut bad = block_of(&image, data);
    bad[7] ^= 1;
    assert!(r.pc_write(data, &bad).is_some());
    assert!(r.disk.pc_writes_stopped());
    let state = crate::drive::restore_table(
        Some(&r.flash),
        &r.port,
        &mut || {},
        &mut r.disk,
        &calibration(),
    );
    assert_eq!(state, Ok(settings::table::State::Equal));
    assert!(r.disk.unit_attention, "the PC hears UNIT ATTENTION");
    assert!(
        r.disk.pc_writes_stopped() && r.disk.replug_due(),
        "the guard is looked up again, the latch of the refusal stays"
    );
    let (data, _) = table_block(&r.flash());
    assert!(r.pc_write(data, &bad).is_some(), "every PC write still fails");
    // the next attach arms the guard again; the latch ends with the PC's session
    crate::drive::table_guard_session(true, Some(&r.flash), &r.port, &mut || {}, &mut r.disk);
    assert!(r.disk.pc_writes_stopped() && !r.disk.replug_due());
    r.disk.prevent_allow(false);
    assert!(!r.disk.pc_writes_stopped());
}

// ---- The stale-mount rule on the Disk and on the Drive that reports the firmware metadata writes

/// The scope's own save as `files` does it: a file created in the root through `Drive::lend` (FAT +
/// root directory + journal).
fn fw_save(r: &mut Rig, name: &str) {
    let mut kick = || {};
    let mut drive = crate::drive::Drive::new(Some(&r.flash), &r.port, &mut kick, &mut r.disk);
    drive
        .lend(|d, buf| Volume::mount(d).unwrap().create_len(d, buf, "", name, 9000).unwrap())
        .unwrap();
}

#[test]
fn a_save_while_a_host_reads_makes_the_mount_stale_and_only_allow_or_a_replug_ends_it() {
    let mut r = Rig::new(crate::test_drive::drive());
    r.disk.begin_read(); // the host mounted: it reads the boot sector, the FAT, the root directory
    r.disk.prevent_allow(true); // PREVENT at the mount
    assert!(r.disk.begin_write());
    fw_save(&mut r, "WAVE3.CSV");
    assert!(r.disk.mount.stale());
    // the PC's writes (the FAT, the root directory, a data block) are refused, before any flash
    // access, every time
    assert!(!r.disk.begin_write() && !r.disk.begin_write() && !r.disk.begin_write());
    assert_eq!(r.disk.mount.refused, 3);
    // a probe's reads, the host's re-reads after the unit attention, a bus reset (Disk::abort) and
    // a bus state of Configured clear nothing
    for _ in 0..30 {
        r.disk.begin_read();
    }
    r.disk.abort();
    r.disk.bus_state(UsbDeviceState::Configured);
    r.disk.prevent_allow(true);
    assert!(r.disk.mount.stale() && !r.disk.begin_write());
    // the unmount: ALLOW (the block-63 write before it was refused too), then the next mount is
    // fresh
    r.disk.prevent_allow(false);
    assert!(!r.disk.mount.stale() && !r.disk.mount.session());
    assert!(r.disk.begin_write());
}

#[test]
fn a_save_without_a_host_session_leaves_the_writes_open() {
    let mut r = Rig::new(crate::test_drive::drive());
    fw_save(&mut r, "WAVE3.CSV"); // unplugged / nobody has the drive open
    assert!(!r.disk.mount.stale());
    r.disk.begin_read(); // the mount after it reads the new FAT
    assert!(r.disk.begin_write() && !r.disk.mount.stale());
}

#[test]
fn only_metadata_below_the_mounted_data_start_marks() {
    let mut r = Rig::new(crate::test_drive::drive());
    fw_save(&mut r, "WAVE3.CSV");
    r.disk.begin_read();
    // an in-place rewrite of a data cluster of that file: no FAT, no directory
    {
        let mut kick = || {};
        let mut drive = crate::drive::Drive::new(Some(&r.flash), &r.port, &mut kick, &mut r.disk);
        drive
            .lend(|d, _| {
                let v = Volume::mount(d).unwrap();
                let e = v.lookup(d, "WAVE3.CSV").unwrap().unwrap();
                v.write_block(d, "", &e, 0, &[0x31; SECTOR]).unwrap();
            })
            .unwrap();
    }
    assert!(!r.disk.mount.stale(), "a data cluster is not metadata");
    // a file that goes away: FAT + directory
    {
        let mut kick = || {};
        let mut drive = crate::drive::Drive::new(Some(&r.flash), &r.port, &mut kick, &mut r.disk);
        drive
            .lend(|d, buf| {
                let v = Volume::mount(d).unwrap();
                let e = v.lookup(d, "WAVE3.CSV").unwrap().unwrap();
                v.remove(d, buf, "", &e).unwrap();
            })
            .unwrap();
    }
    assert!(r.disk.mount.stale());
}

/// The scope with its drive open on a PC: the session begins, and the PC may write.
fn pc_opens_the_drive(h: &mut Harness) {
    let disk = &mut h.s.usb.disk;
    assert!(disk.data_start() > 0, "a write is known as data or metadata");
    disk.prevent_allow(false); // no session of the start is left
    disk.begin_read();
    assert!(disk.begin_write());
}

/// The PC has deleted IMAGE1.BMP and put a file into its clusters, its directory is not on the
/// drive yet: the scope's next image 1 goes into the same clusters without a write of metadata.
/// The PC must hear of it at its next write.
#[test]
fn an_image_over_an_image_refuses_the_writes_of_the_pc_from_its_first_block_on() {
    let mut h = Harness::boot(drive_with(&[]));
    assert!(h.s.files.exports.shot.request(0, h.s.acq.acquire.readout()));
    h.passes(5_000 / PASS_MS);
    assert!(!h.s.files.exports.shot.active());
    assert!(file("IMAGE1.BMP").expect("the older image").starts_with(b"BM"));

    pc_opens_the_drive(&mut h);
    assert!(h.s.files.exports.shot.request(0, h.s.acq.acquire.readout()));
    while file("IMAGE1.BMP").unwrap().starts_with(b"BM") {
        assert!(h.s.usb.disk.begin_write(), "nothing of the image is written yet");
        h.passes(1);
    }
    assert!(h.s.files.exports.shot.active(), "the first block is written, more follow");
    assert!(!h.s.usb.disk.begin_write());
    h.passes(5_000 / PASS_MS);
    assert!(!h.s.files.exports.shot.active() && !h.s.usb.disk.begin_write());
    h.s.usb.disk.prevent_allow(false); // the PC ejects the drive
    assert!(h.s.usb.disk.begin_write());
}

#[test]
fn the_rows_of_a_running_log_leave_the_writes_of_the_pc_open() {
    let mut h = Harness::boot(drive_with(&[]));
    let unit = h.s.acq.app.settings().level_unit();
    let source =
        files::logger::LogSource::Scope { mask: 1, ch: scope_core::measure::Source::CH1, unit };
    h.s.files.log.start("LOG1.CSV", 0, source, h.ms).unwrap();
    h.passes(3);
    pc_opens_the_drive(&mut h);
    let before = file("LOG1.CSV").unwrap();
    h.passes(20_000 / PASS_MS);
    assert!(h.s.files.log.logging() && file("LOG1.CSV").unwrap() != before, "rows were written");
    assert!(h.s.usb.disk.begin_write());
}

/// The PC gives the drive a partition table and moves the volume up while the cable stays in: after
/// its ALLOW the data start is the new one and TABLE.BIN is found and guarded there.
#[test]
fn a_new_partition_layout_is_read_again_after_the_unmount() {
    let new = crate::test_drive::drive(); // the volume in the partition at block 63
    let (table, _) = table_block(&new);
    let mut old = new.clone();
    old.rotate_left(63 * SECTOR); // the volume from block 0 on, no partition table
    old[2 * SECTOR..6 * SECTOR].fill(0); // its root directory is empty: no TABLE.BIN
    let mut r = Rig::new(old.clone());
    let session = |r: &mut Rig, configured| {
        crate::drive::table_guard_session(
            configured,
            Some(&r.flash),
            &r.port,
            &mut || {},
            &mut r.disk,
        );
    };
    session(&mut r, true);
    assert_eq!(r.disk.data_start(), 6 * BLOCK_SIZE);
    for block in 0..80 {
        assert_eq!(r.pc_write(block, &block_of(&new, block)), None, "block {block}");
    }
    r.disk.prevent_allow(false); // the PC's unmount
    session(&mut r, true); // the next pass, still Configured
    assert_eq!(r.disk.data_start(), 0x45000, "the data start of the new layout");
    r.disk.begin_read(); // the PC mounts the new volume
    fw_save(&mut r, "WAVE3.CSV");
    assert!(!r.disk.begin_write(), "the scope's file is safe from the PC's old FAT");
    r.disk.prevent_allow(false);
    session(&mut r, true);
    let mut bad = block_of(&new, table);
    bad[0] ^= 0xFF;
    assert_eq!(r.pc_write(table, &bad), Some((0x07, 0x27)), "the new TABLE.BIN is guarded");
}

/// The unit runs on while the power key is held after a power-off, and every pass ends its files
/// again (`pass_power`): only the first one writes.
#[test]
fn a_held_power_key_writes_the_files_once() {
    let mut r = Rig::new(crate::test_drive::drive());
    let files =
        crate::pass::boot::init_files(Box::leak(Box::new(core::mem::MaybeUninit::uninit())));
    let mut kick = || {};
    files.saver.open(
        &mut crate::drive::Drive::boot(Some(&r.flash), &r.port, &mut kick),
        &mut [0; SECTOR_SIZE],
        0,
    );
    assert!(files.saver.has_store());
    files.saver.update(0, |saved| saved.half_gain[0] ^= 1);
    files.log.start("LOG1.CSV", 0, files::logger::LogSource::Dmm, 0).unwrap();
    let mut flush = |files: &mut crate::pass::state::FileState| {
        files.flush_now(&mut crate::drive::Drive::new(
            Some(&r.flash),
            &r.port,
            &mut kick,
            &mut r.disk,
        ));
        drive_flash::host::wear()
    };
    let before = drive_flash::host::wear();
    let first = flush(files);
    assert_ne!(first, before);
    assert_eq!((files.saver.writes, files.log.active()), (1, false));
    for _ in 0..3 {
        assert_eq!(flush(files), first);
    }
}
