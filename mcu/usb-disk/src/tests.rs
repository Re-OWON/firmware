//! Host tests of the PC-write guard and the PC's session on a RAM disk that holds the test drive
//! (with SYSTEM/TABLE.BIN); a "PC block" is what `write_phase` leaves in `Disk::block`.
use super::*;
use crate::test_drive::drive;
use fat::test_support::MemDisk;
use fat::{TableGuard, Volume};
use std::boxed::Box;
use std::vec;
use std::vec::Vec;

const DRIVE_BYTES: usize = 0x80_0000;

impl BlockDevice for MemDisk {
    type Error = ();
    const BLOCK_COUNT: u32 = DRIVE_BYTES as u32 / BLOCK_SIZE;
    fn read(&mut self, address: u32, buf: &mut [u8]) -> Result<(), ()> {
        fat::Disk::read(self, address, buf)
    }
    fn equals(&mut self, address: u32, data: &Sector) -> Result<bool, ()> {
        Ok(self.d.get(address as usize..).ok_or(())?.starts_with(data))
    }
    fn write_sector(&mut self, address: u32, data: &Sector) -> Result<(), ()> {
        fat::Disk::write_sector(self, address, data)
    }
}

/// The drive in RAM, a Disk armed on it (the guard found as at boot).
struct Rig {
    ram: MemDisk,
    disk: Disk<'static>,
}

impl Rig {
    fn new(image: &[u8]) -> Rig {
        let disk = Disk::new(Box::leak(Box::new([0; SECTOR])), "HDS307S");
        let mut r = Rig { ram: MemDisk::new(image.to_vec()), disk };
        r.arm(image);
        r
    }
    fn arm(&mut self, image: &[u8]) {
        let mut found = MemDisk::new(image.to_vec());
        // as fw drive::table_guard_session
        self.disk.set_data_start(Volume::mount(&mut found).map_or(u32::MAX, |v| v.data));
        self.disk.arm_table_guard(TableGuard::find(&mut found));
    }
    /// The PC's `block`: `write_block` as `write_phase` calls it.
    fn pc_write(&mut self, block: u32, bytes: &[u8]) -> Option<(u8, u8)> {
        let written = self.disk.write_pc_block(&mut self.ram, block * BLOCK_SIZE, bytes);
        written.err().map(|s| (s.key, s.asc))
    }
}

/// The cable out and in again: a Suspend, then the bus reset of the new attach.
fn replug(r: &mut Rig) {
    r.disk.bus_state(UsbDeviceState::Suspend);
    r.disk.bus_state(UsbDeviceState::Default);
}

/// Drive block of the data cluster of TABLE.BIN, and the FAT block.
fn table_block(image: &[u8]) -> (u32, u32) {
    let mut m = MemDisk::new(image.to_vec());
    let v = Volume::mount(&mut m).unwrap();
    let e = v.lookup(&mut m, "SYSTEM/TABLE.BIN").unwrap().unwrap();
    (v.data / BLOCK_SIZE + u32::from(e.cluster) - 2, v.fat / BLOCK_SIZE)
}

fn block_of(image: &[u8], block: u32) -> Vec<u8> {
    image[block as usize * SECTOR..][..SECTOR].to_vec()
}

#[test]
fn refused_write_keeps_flash_gives_07_27_and_stops_later_writes() {
    let image = drive();
    let mut r = Rig::new(&image);
    let (data, fat) = table_block(&image);
    let mut bad = block_of(&image, data);
    bad[0] ^= 0xFF; // a byte of TABLE.BIN
    assert_eq!((r.pc_write(data, &bad)), Some((0x07, 0x27)));
    assert_eq!((r.disk.table_refused, r.disk.pc_writes_stopped()), (1, true));
    assert!(r.ram.d == image, "drive untouched");
    // a harmless write (a free data block) fails too, and so does an equal block
    let free = fat + 40;
    assert_eq!((r.pc_write(free, &[0x5A; SECTOR])), Some((0x07, 0x27)));
    assert_eq!((r.pc_write(data, &block_of(&image, data))), Some((0x07, 0x27)));
    assert_eq!((r.disk.table_refused, r.disk.blocks_written(), r.disk.blocks_skipped()), (1, 0, 0));
    assert!(r.ram.d == image);
}

#[test]
fn replug_arms_the_guard_again_and_the_session_end_clears_the_latch() {
    let image = drive();
    let mut r = Rig::new(&image);
    let (data, fat) = table_block(&image);
    let mut bad = block_of(&image, data);
    bad[7] ^= 1;
    assert!(r.pc_write(data, &bad).is_some());
    assert!(r.disk.pc_writes_stopped());
    // the bus leaves Configured, comes back: fw drive::table_guard_session finds the guard again;
    // the latch stays
    r.disk.unplugged();
    assert!(r.disk.replug_due());
    r.arm(&image);
    assert!(r.disk.pc_writes_stopped());
    assert!(r.pc_write(fat + 40, &[0x5A; SECTOR]).is_some());
    // the PC's session ends (ALLOW): writes pass again
    r.disk.prevent_allow(false);
    assert!(!r.disk.pc_writes_stopped());
    assert_eq!(r.pc_write(fat + 40, &[0x5A; SECTOR]), None);
    assert_eq!(r.disk.blocks_written(), 1);
    assert_eq!(r.ram.d[(fat as usize + 40) * SECTOR..][..SECTOR], [0x5A; SECTOR]);
    assert_eq!(r.disk.table_refused, 1, "the count is since start");
    // the table itself is still refused
    assert!(r.pc_write(data, &bad).is_some());
}

#[test]
fn normal_copy_and_delete_pass_with_no_refusal() {
    let image = drive();
    let mut r = Rig::new(&image);
    // the PC copies two files into the root, then deletes the first: the blocks each step changes,
    // as the PC writes them
    let mut after = MemDisk::new(image.clone());
    let v = Volume::mount(&mut after).unwrap();
    let mut s = [0u8; SECTOR];
    for (name, len) in [("PHOTO.BMP", 9000usize), ("NOTES.TXT", 300)] {
        let e = v.create_len(&mut after, &mut s, "", name, len as u32).unwrap();
        for c in 0..(len as u32).div_ceil(SECTOR as u32) {
            v.write_block(&mut after, "", &e, c, &[0x30 + c as u8; SECTOR]).unwrap();
        }
    }
    let photo = v.lookup(&mut after, "PHOTO.BMP").unwrap().unwrap();
    v.remove(&mut after, &mut s, "", &photo).unwrap();
    let mut changed = 0;
    for block in 0..(after.d.len() / SECTOR) as u32 {
        let new = block_of(&after.d, block);
        if new != block_of(&image, block) {
            assert_eq!(r.pc_write(block, &new), None, "block {block}");
            changed += 1;
        }
    }
    assert!(changed >= 3);
    assert_eq!((r.disk.table_refused, r.disk.pc_writes_stopped()), (0, false));
    assert!(r.ram.d == after.d);
}

#[test]
fn equal_block_passes_without_the_guard_judging_it() {
    let image = drive();
    let (data, fat) = table_block(&image);
    // The guard comes from the good drive; the flash then holds a FAT in which the file's entry is
    // not an end of chain (`check_fat` refuses that block as soon as it is judged).
    let mut other = image.clone();
    let mut m = MemDisk::new(image.clone());
    let v = Volume::mount(&mut m).unwrap();
    let e = v.lookup(&mut m, "SYSTEM/TABLE.BIN").unwrap().unwrap();
    let at = fat as usize * SECTOR + e.cluster as usize * 3 / 2;
    other[at] ^= 0xFF;
    let mut r = Rig::new(&image);
    r.ram = MemDisk::new(other.clone());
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
    let (data, _) = table_block(&drive());
    let mut r = Rig::new(&vec![0xFF; DRIVE_BYTES]); // blank drive: no volume
    assert_eq!(r.pc_write(data, &[1; SECTOR]), None);
    assert_eq!((r.disk.blocks_written(), r.disk.table_refused), (1, 0));
}

/// The latch: ALLOW (prevent = 0) and a replug end the PC's session: the next session writes
/// normally again.
#[test]
fn allow_and_a_replug_end_the_latch_and_the_next_session_writes() {
    let image = drive();
    let (data, fat) = table_block(&image);
    let mut bad = block_of(&image, data);
    bad[3] ^= 1;
    for ender in 0..3 {
        let mut r = Rig::new(&image);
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

#[test]
fn a_suspend_repeated_keeps_the_mount_stale_and_a_bus_reset_ends_the_session() {
    let mut r = Rig::new(&drive());
    r.disk.begin_read();
    r.disk.after_access(STALE); // the scope saves a file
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
        let mut r = Rig::new(&drive());
        r.disk.begin_read();
        r.disk.after_access(STALE); // the scope saves a file
        for &state in states {
            assert!(r.disk.mount.stale(), "case {n}: before the last state");
            r.disk.bus_state(state);
        }
        assert_eq!(r.disk.mount.stale(), !ends, "case {n}");
        assert_eq!(r.disk.begin_write(), ends, "case {n}");
    }
}

/// A failed write has erased the block: the settings save waits for quiet and the file lists are
/// read again, as after a good write.
#[test]
fn a_failed_write_counts_as_a_change_of_the_drive() {
    let mut r = Rig::new(&vec![0xFF; DRIVE_BYTES]);
    assert!(!r.disk.take_host_write());
    let written = r.disk.blocks_written();
    r.ram.cut = Some((0, 0));
    assert_eq!(r.pc_write(40, &[0x5A; SECTOR]), Some((0x03, 0x0C)));
    assert_ne!(r.disk.blocks_written(), written, "the settings save sees the write");
    assert!(r.disk.take_host_write() && !r.disk.take_host_write());
}

/// INQUIRY data: 36 bytes, the additional-length byte counts the bytes after it, vendor 8 and
/// product 16 bytes in ASCII, padded with spaces (SPC-2 T10 vendor identification at 8..16, product
/// identification at 16..32, revision at 32..36). The PC shows them as the name of the drive.
#[test]
fn inquiry_names_the_model_and_fills_its_fields() {
    let fields = [
        ("HDS307S", b"HDS307S         "),
        ("unknown model", b"unknown model   "),
        ("a name of 17 char", b"a name of 17 cha"),
    ];
    for (product, field) in fields {
        let data = inquiry(product);
        assert_eq!(data[4] as usize, data.len() - 5);
        assert_eq!(&data[8..16], b"Re:OWON ");
        assert_eq!(&data[16..32], field);
        assert_eq!(&data[32..], b"0.1 ");
    }
}
