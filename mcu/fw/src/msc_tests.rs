//! Host tests of the PC-write guard in `Disk::write_block` (drivers/src/msc.rs) on the host flash
//! double (drive_flash::host): the drive is the test drive of crate fat (with SYSTEM/TABLE.BIN); a
//! "PC block" is what `write_phase` leaves in `Disk::block`.
use crate::clock;
use crate::drive_flash::{self, SECTOR_SIZE, SpiFlash};
use crate::gpio::{self, PortA};
use crate::msc::{BLOCK_SIZE, Disk, INQUIRY};
use fat::{SECTOR, Sector, TableGuard, Volume};
use files::Lend as _;
use usb_device::device::UsbDeviceState;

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
            disk: Disk::new(block),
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
        self.disk
            .write_pc_block(&self.flash, &self.port, block * BLOCK_SIZE, bytes)
            .err()
            .map(|s| (s.key, s.asc))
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

#[test]
fn refused_write_keeps_flash_gives_07_27_and_stops_later_writes() {
    let image = crate::test_drive::drive();
    let mut r = Rig::new(image.clone());
    let (data, fat) = table_block(&image);
    let mut bad = block_of(&image, data);
    bad[0] ^= 0xFF; // a byte of TABLE.BIN
    assert_eq!((r.pc_write(data, &bad)), Some((0x07, 0x27)));
    assert_eq!((r.disk.table_refused, r.disk.pc_writes_stopped()), (1, true));
    assert!(r.flash() == image, "flash untouched");
    // a harmless write (a free data block) fails too, and so does an equal block
    let free = fat + 40;
    assert_eq!((r.pc_write(free, &[0x5A; SECTOR])), Some((0x07, 0x27)));
    assert_eq!((r.pc_write(data, &block_of(&image, data))), Some((0x07, 0x27)));
    assert_eq!((r.disk.table_refused, r.disk.blocks_written(), r.disk.blocks_skipped()), (1, 0, 0));
    assert!(r.flash() == image);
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
fn replug_arms_the_guard_again_and_the_session_end_clears_the_latch() {
    let image = crate::test_drive::drive();
    let mut r = Rig::new(image.clone());
    let (data, fat) = table_block(&image);
    let mut bad = block_of(&image, data);
    bad[7] ^= 1;
    assert!(r.pc_write(data, &bad).is_some());
    assert!(r.disk.pc_writes_stopped());
    // the bus leaves Configured, comes back: drive::table_guard_session finds the guard again; the
    // latch stays
    r.disk.unplugged();
    assert!(r.disk.replug_due());
    r.arm(image.clone());
    assert!(r.disk.pc_writes_stopped());
    assert!(r.pc_write(fat + 40, &[0x5A; SECTOR]).is_some());
    // the PC's session ends (ALLOW): writes pass again
    r.disk.prevent_allow(false);
    assert!(!r.disk.pc_writes_stopped());
    assert_eq!(r.pc_write(fat + 40, &[0x5A; SECTOR]), None);
    assert_eq!(r.disk.blocks_written(), 1);
    assert_eq!(r.flash()[(fat as usize + 40) * SECTOR..][..SECTOR], [0x5A; SECTOR]);
    assert_eq!(r.disk.table_refused, 1, "the count is since start");
    // the table itself is still refused
    assert!(r.pc_write(data, &bad).is_some());
}

#[test]
fn normal_copy_and_delete_pass_with_no_refusal() {
    let image = crate::test_drive::drive();
    let mut r = Rig::new(image.clone());
    // the PC copies two files into the root, then deletes the first: the blocks each step changes,
    // as the PC writes them
    let mut after = Mem(image.clone());
    let v = Volume::mount(&mut after).unwrap();
    let mut s = [0u8; SECTOR];
    for (name, len) in [("PHOTO.BMP", 9000usize), ("NOTES.TXT", 300)] {
        let e = v.create_len(&mut after, &mut s, "", name, len as u32).unwrap();
        for c in 0..(len as u32).div_ceil(SECTOR as u32) {
            v.write_block_at(&mut after, name, &e, c, &[0x30 + c as u8; SECTOR]).unwrap();
        }
    }
    let photo = v.lookup(&mut after, "PHOTO.BMP").unwrap().unwrap();
    v.remove(&mut after, &mut s, "", &photo).unwrap();
    let mut changed = 0;
    for block in 0..(after.0.len() / SECTOR) as u32 {
        let new = block_of(&after.0, block);
        if new != block_of(&image, block) {
            assert_eq!(r.pc_write(block, &new), None, "block {block}");
            changed += 1;
        }
    }
    assert!(changed >= 3);
    assert_eq!((r.disk.table_refused, r.disk.pc_writes_stopped()), (0, false));
    assert!(r.flash() == after.0);
}

#[test]
fn equal_block_passes_without_the_guard_judging_it() {
    let image = crate::test_drive::drive();
    let (data, fat) = table_block(&image);
    // The guard comes from the good drive; the flash then holds a FAT in which the file's entry is
    // not an end of chain (`check_fat` refuses that block as soon as it is judged).
    let mut other = image.clone();
    let mut m = Mem(image.clone());
    let v = Volume::mount(&mut m).unwrap();
    let e = v.lookup(&mut m, "SYSTEM/TABLE.BIN").unwrap().unwrap();
    let at = fat as usize * SECTOR + e.cluster as usize * 3 / 2;
    other[at] ^= 0xFF;
    let mut r = Rig::new(image.clone());
    drive_flash::host::load(other.clone());
    let same = block_of(&other, fat);
    assert_eq!(r.pc_write(fat, &same), None);
    assert_eq!((r.disk.blocks_skipped(), r.disk.blocks_written(), r.disk.table_refused), (1, 0, 0));
    // One byte elsewhere in that block makes it differ: now it is judged. The broken entry passes,
    // the drive has it already.
    let mut changed = same.clone();
    changed[SECTOR - 1] ^= 1;
    assert_eq!(r.pc_write(fat, &changed), None);
    assert_eq!((r.disk.blocks_written(), r.disk.table_refused), (1, 0));
    // another broken value in the file's entry is a new fault: refused
    changed[at % SECTOR] ^= 0x10;
    assert!(r.pc_write(fat, &changed).is_some());
    assert_eq!((r.disk.blocks_written(), r.disk.table_refused), (1, 1));
    let _ = data;
}

#[test]
fn no_guard_writes_pass_as_before() {
    let (data, _) = table_block(&crate::test_drive::drive());
    let mut r = Rig::new(vec![0xFF; drive_flash::CAPACITY as usize]); // blank drive: no volume
    assert_eq!(r.pc_write(data, &[1; SECTOR]), None);
    assert_eq!((r.disk.blocks_written(), r.disk.table_refused), (1, 0));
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

/// The latch: ALLOW (prevent = 0) and a replug end the PC's session: the next session writes
/// normally again.
#[test]
fn allow_and_a_replug_end_the_latch_and_the_next_session_writes() {
    let image = crate::test_drive::drive();
    let (data, fat) = table_block(&image);
    let mut bad = block_of(&image, data);
    bad[3] ^= 1;
    for ender in 0..3 {
        let mut r = Rig::new(image.clone());
        assert!(r.pc_write(data, &bad).is_some());
        match ender {
            0 => r.disk.prevent_allow(true), // PREVENT does not end it
            1 => r.disk.prevent_allow(false),
            _ => replug(&mut r),
        }
        assert_eq!(r.disk.pc_writes_stopped(), ender == 0, "ender {ender}");
        if ender == 0 {
            r.disk.bus_state(UsbDeviceState::Configured); // no Suspend before it
            assert_eq!(r.pc_write(fat + 40, &[0x5A; SECTOR]), Some((0x07, 0x27)));
            continue;
        }
        assert_eq!(
            r.pc_write(fat + 40, &[0x5A; SECTOR]),
            None,
            "ender {ender}: the next session writes"
        );
        assert!(r.pc_write(data, &bad).is_some(), "the guard still refuses TABLE.BIN");
    }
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
    settings::table::keep(&mut Mem(image), &mut [0; SECTOR], flash, false)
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
                v.write_block_at(d, "WAVE3.CSV", &e, 0, &[0x31; SECTOR]).unwrap();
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

#[test]
fn a_suspend_repeated_keeps_the_mount_stale_and_a_bus_reset_ends_the_session() {
    let mut r = Rig::new(crate::test_drive::drive());
    r.disk.begin_read();
    fw_save(&mut r, "WAVE3.CSV");
    assert!(r.disk.mount.stale());
    r.disk.bus_state(UsbDeviceState::Suspend);
    r.disk.bus_state(UsbDeviceState::Suspend);
    assert!(r.disk.mount.stale(), "the PC may only sleep");
    r.disk.bus_state(UsbDeviceState::Default); // the bus reset of a new attach
    assert!(!r.disk.mount.stale() && !r.disk.mount.session());
    assert!(r.disk.begin_write());
}

/// The bus driver reports the wake-up one poll before the reset: only a reset right after the
/// wake-up belongs to the Suspend.
#[test]
fn a_reset_ends_the_session_only_right_after_the_wake_up() {
    use UsbDeviceState::{Configured, Default, Suspend};
    let cases: [(&[UsbDeviceState], bool); 5] = [
        (&[Suspend, Configured, Default], true),
        (&[Suspend, Configured, Suspend, Configured, Default], true),
        (&[Suspend, Configured], false),
        (&[Suspend, Configured, Configured, Default], false),
        (&[Configured, Default], false),
    ];
    for (n, (states, ends)) in cases.into_iter().enumerate() {
        let mut r = Rig::new(crate::test_drive::drive());
        r.disk.begin_read();
        fw_save(&mut r, "WAVE3.CSV");
        for &state in states {
            assert!(r.disk.mount.stale(), "case {n}: before the last state");
            r.disk.bus_state(state);
        }
        assert_eq!(r.disk.mount.stale(), !ends, "case {n}");
        assert_eq!(r.disk.begin_write(), ends, "case {n}");
    }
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

/// A failed write has erased the block: the settings save waits for quiet and the file lists are
/// read again, as after a good write. (The flash double refuses an address off the sector grid.)
#[test]
fn a_failed_write_counts_as_a_change_of_the_drive() {
    let mut r = Rig::new(vec![0xFF; drive_flash::CAPACITY as usize]);
    assert!(!r.disk.take_host_write());
    let written = r.disk.blocks_written();
    let failed =
        r.disk.write_pc_block(&r.flash, &r.port, 40 * BLOCK_SIZE + 1, &[0x5A; SECTOR]).err();
    assert_eq!(failed.map(|s| (s.key, s.asc)), Some((0x03, 0x0C)));
    assert_ne!(r.disk.blocks_written(), written, "the settings save sees the write");
    assert!(r.disk.take_host_write() && !r.disk.take_host_write());
}

/// INQUIRY data: 36 bytes, the additional-length byte counts the bytes after it, vendor 8 and
/// product 16 bytes in ASCII, padded with spaces (SPC-2 T10 vendor identification at 8..16, product
/// identification at 16..32, revision at 32..36).
#[test]
fn inquiry_names_fill_their_fields() {
    assert_eq!(INQUIRY.len(), 36);
    assert_eq!(INQUIRY[4] as usize, INQUIRY.len() - 5);
    assert_eq!(&INQUIRY[8..16], b"Re:OWON ");
    assert_eq!(&INQUIRY[16..32], b"HDS307S         ");
    assert!(INQUIRY[8..36].iter().all(|b| (0x20..0x7F).contains(b)));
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
