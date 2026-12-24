//! Host tests of what a drive write costs the flash: the drivers on the chip double
//! (drivers/src/nor_host.rs).

use crate::drive::Drive;
use crate::spi_flash::{self, SECTOR_SIZE};
use crate::{clock, gpio};
use drivers::nor_host::Wear;
use fat::Disk;

const AT: u32 = 5 * SECTOR_SIZE as u32;

/// A drive whose sector `AT` holds `old` and gets `new` by a file write: the wear of it.
fn file_write(old: &fat::Sector, new: &fat::Sector) -> Wear {
    let mut image = vec![0xA5; spi_flash::CAPACITY as usize];
    image[AT as usize..][..SECTOR_SIZE].copy_from_slice(old);
    spi_flash::host::load(image.clone());
    let flash = spi_flash::host::flash(clock::host::clock());
    let port = gpio::host_port_a();
    Drive::boot(Some(&flash), &port, &mut || {}).write_sector(AT, new).unwrap();
    image[AT as usize..][..SECTOR_SIZE].copy_from_slice(new);
    assert!(spi_flash::host::image() == image, "the new sector, and nothing beside it");
    spi_flash::host::wear()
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

/// The first bytes of a FAT sector are struck out before it is written (`fat::journal`), so it is
/// erased also when a power cut left the sector with cells that only read as erased.
#[test]
fn a_struck_out_sector_is_erased_even_when_the_image_only_clears_bits() {
    let mut old = [0xFF; SECTOR_SIZE];
    old[1] = 0x0F;
    spi_flash::host::load(vec![0xFF; spi_flash::CAPACITY as usize]);
    let flash = spi_flash::host::flash(clock::host::clock());
    let port = gpio::host_port_a();
    let kick: &mut dyn FnMut() = &mut || {};
    flash.update_sector(&port, AT, &old, kick).unwrap();
    let mut new = old;
    new[300] = 0x7F;
    let before = spi_flash::host::wear().erases;
    assert!(flash.program(&port, AT, &[0; 3], kick).is_ok());
    flash.update_sector(&port, AT, &new, kick).unwrap();
    assert_eq!(spi_flash::host::wear().erases - before, 1);
}
