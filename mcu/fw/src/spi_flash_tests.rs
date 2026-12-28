//! Host tests of what a drive write costs the flash: the drivers on the chip double
//! (drivers/src/nor_host.rs).

use crate::drive::Drive;
use crate::drive_flash::{self, SECTOR_SIZE};
use crate::{clock, gpio};
use drivers::nor_host::Wear;
use fat::Disk;

const AT: u32 = 5 * SECTOR_SIZE as u32;

/// A drive whose sector `AT` holds `old` and gets `new` by a file write: the wear of it.
fn file_write(old: &fat::Sector, new: &fat::Sector) -> Wear {
    let mut image = vec![0xA5; drive_flash::CAPACITY as usize];
    image[AT as usize..][..SECTOR_SIZE].copy_from_slice(old);
    drive_flash::host::load(image.clone());
    let flash = drive_flash::host::flash(clock::host::clock());
    let port = gpio::host_port_a();
    Drive::boot(Some(&flash), &port, &mut || {}).write_sector(AT, new).unwrap();
    image[AT as usize..][..SECTOR_SIZE].copy_from_slice(new);
    assert!(drive_flash::host::image() == image, "the new sector, and nothing beside it");
    drive_flash::host::wear()
}

#[test]
fn an_equal_sector_costs_no_erase_and_no_program() {
    let sector = [0x3C; SECTOR_SIZE];
    assert_eq!(file_write(&sector, &sector), Wear { erases: 0, programs: 0 });
}

#[test]
fn a_sector_that_only_clears_bits_is_programmed_without_an_erase() {
    let old = [0xFF; SECTOR_SIZE];
    let mut new = old;
    new[300] = 0x7F; // one page
    new[4095] = 0; // another
    assert_eq!(file_write(&old, &new), Wear { erases: 0, programs: 2 });
}

#[test]
fn a_sector_that_sets_a_bit_is_erased_once() {
    let old = [0x3C; SECTOR_SIZE];
    let mut new = [0xFF; SECTOR_SIZE];
    new[0] = 0x3D;
    assert_eq!(file_write(&old, &new), Wear { erases: 1, programs: 1 });
}

/// The first bytes of a FAT sector are struck out before it is written (`fat::journal`): the new
/// image has bits to set there again, so the sector is erased (one erase, one program).
#[test]
fn a_sector_with_struck_out_first_bytes_that_the_image_sets_again_is_erased() {
    let mut old = [0xFF; SECTOR_SIZE];
    old[1] = 0x0F;
    drive_flash::host::load(vec![0xFF; drive_flash::CAPACITY as usize]);
    let flash = drive_flash::host::flash(clock::host::clock());
    let port = gpio::host_port_a();
    let kick: &mut dyn FnMut() = &mut || {};
    flash.update_sector(&port, AT, &old, kick).unwrap();
    let mut new = old;
    new[300] = 0x7F;
    let before = drive_flash::host::wear().erases;
    assert!(flash.program(&port, AT, &[0; 3], kick).is_ok());
    flash.update_sector(&port, AT, &new, kick).unwrap();
    assert_eq!(drive_flash::host::wear().erases - before, 1);
}

/// `erase_sector` brings one sector to all-0xFF without touching the rest, and refuses a
/// non-sector-aligned address (the RAM loader erases a sector before it programs it).
#[test]
fn erase_sector_clears_one_sector_and_refuses_an_unaligned_address() {
    let mut image = vec![0xA5; drive_flash::CAPACITY as usize];
    image[AT as usize..][..SECTOR_SIZE].copy_from_slice(&[0x3C; SECTOR_SIZE]);
    drive_flash::host::load(image.clone());
    let flash = drive_flash::host::flash(clock::host::clock());
    let port = gpio::host_port_a();
    flash.erase_sector(&port, AT, &mut || {}).unwrap();
    image[AT as usize..][..SECTOR_SIZE].copy_from_slice(&[0xFF; SECTOR_SIZE]);
    assert!(drive_flash::host::image() == image, "only the one sector is erased");
    assert_eq!(
        flash.erase_sector(&port, AT + 4, &mut || {}),
        Err(drive_flash::FlashError::OutOfRange),
    );
}

/// The SPI flags stop coming, in the middle of a command or before it: every operation ends with an
/// error (a failed read may leave part of the sector in the buffer: it is no data), and the next
/// one works once the block does.
#[test]
fn a_stuck_spi_block_ends_every_operation_with_an_error() {
    use drivers::nor::NorError::Timeout;
    use drivers::nor_host::HostSpi;
    let stuck = Err(drive_flash::FlashError::Nor(Timeout));
    let old = [0xA5; SECTOR_SIZE];
    for bytes in [0, 1, 4, 100] {
        drive_flash::host::load(vec![0xA5; drive_flash::CAPACITY as usize]);
        let flash = drive_flash::host::flash(clock::host::clock());
        let port = gpio::host_port_a();
        let stall = || HostSpi::Drive.stall_after(Some(bytes));
        let mut buf = [0; SECTOR_SIZE];
        stall();
        assert_eq!(flash.read(&port, AT, &mut buf), stuck, "read, {bytes}");
        stall();
        assert_eq!(flash.equals(&port, AT, &old).map(|_| ()), stuck, "equals, {bytes}");
        stall();
        assert_eq!(flash.write_sector(&port, AT, &[0; SECTOR_SIZE], &mut || {}), stuck, "{bytes}");
        stall();
        assert_eq!(flash.update_sector(&port, AT, &[0; SECTOR_SIZE], &mut || {}), stuck, "{bytes}");
        HostSpi::Drive.stall_after(None);
        assert_eq!(flash.read(&port, AT, &mut buf), Ok(()));
        assert_eq!(flash.update_sector(&port, AT, &old, &mut || {}), Ok(()));
    }
}
