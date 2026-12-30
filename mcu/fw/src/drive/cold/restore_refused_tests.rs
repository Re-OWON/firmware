//! Host tests of `restore_table` when `lend` does not run: nothing was written, so the state of the
//! PC's disk stays as before the call.
use crate::drive_flash::SECTOR_SIZE;
use crate::gpio;
use usb_disk::Disk;

#[test]
fn restore_table_without_a_drive_leaves_the_pc_disk_as_it_was() {
    let block: &'static mut [u8; SECTOR_SIZE] = Box::leak(Box::new([0u8; SECTOR_SIZE]));
    let mut disk = Disk::new(block, "HDS307S");
    let port = gpio::host_port_a();
    disk.arm_table_guard(None); // as after the boot: no replug due
    assert!(!disk.unit_attention && !disk.replug_due());
    let cal = [0u8; settings::calib::LEN];
    let state = super::restore_table(None, &port, &mut || {}, &mut disk, &cal);
    assert_eq!(state, Err(crate::drive::NotLent::NoDrive));
    assert!(!disk.unit_attention, "no UNIT ATTENTION: the drive did not change");
    assert!(!disk.replug_due(), "no replug: the next command of the PC is not failed");
}
