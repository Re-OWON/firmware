//! In-memory disk for host tests: `fat`'s own tests and, through the `test-support` feature
//! (dev-dependencies only, never the firmware), the tests of the crates that sit on a `Disk`
//! (settings).
extern crate std;
use crate::{Disk, Error, SECTOR, Sector, Volume};
use std::vec::Vec;

/// A RAM image behind `Disk`: every written sector address is logged; `cut` models a power cut.
pub struct MemDisk {
    pub d: Vec<u8>,
    pub writes: Vec<u32>,
    /// Power cut at write number n (0-based): the sector is erased (0xFF), only its first `torn`
    /// bytes programmed, the write fails.
    pub cut: Option<(usize, usize)>,
}

impl MemDisk {
    pub fn new(d: Vec<u8>) -> MemDisk {
        MemDisk { d, writes: Vec::new(), cut: None }
    }

    /// A second disk with the same bytes (empty write log, no power cut).
    pub fn copy_image(&self) -> MemDisk {
        MemDisk::new(self.d.clone())
    }
}

impl Disk for MemDisk {
    type Error = ();
    fn read(&mut self, addr: u32, buf: &mut [u8]) -> Result<(), ()> {
        let a = addr as usize;
        buf.copy_from_slice(self.d.get(a..a + buf.len()).ok_or(())?);
        Ok(())
    }
    fn write_sector(&mut self, addr: u32, data: &Sector) -> Result<(), ()> {
        let a = addr as usize;
        assert_eq!(a % SECTOR, 0, "unaligned sector write {addr:#x}");
        if let Some((n, torn)) = self.cut {
            if self.writes.len() == n {
                self.d[a..a + SECTOR].fill(0xFF);
                self.d[a..a + torn].copy_from_slice(&data[..torn]);
                self.cut = None;
                return Err(());
            }
        }
        self.d[a..a + SECTOR].copy_from_slice(data);
        self.writes.push(addr);
        Ok(())
    }
}

/// A disk that lets the restore through, as the drive of the firmware does while it restores the
/// file.
pub struct Unlocked<'a, D: Disk>(pub &'a mut D);

impl<D: Disk> Disk for Unlocked<'_, D> {
    type Error = D::Error;
    fn read(&mut self, addr: u32, buf: &mut [u8]) -> Result<(), D::Error> {
        self.0.read(addr, buf)
    }
    fn write_sector(&mut self, addr: u32, data: &Sector) -> Result<(), D::Error> {
        self.0.write_sector(addr, data)
    }
    fn program(&mut self, addr: u32, data: &[u8]) -> Result<bool, D::Error> {
        self.0.program(addr, data)
    }
    fn table_open(&self) -> bool {
        true
    }
}

/// The file at `path` looked up and removed (`Volume::remove`); NotFound without one.
pub fn remove_path<D: Disk>(
    v: &Volume,
    disk: &mut D,
    buf: &mut Sector,
    path: &str,
) -> Result<(), Error<D::Error>> {
    let e = v.lookup(disk, path)?.ok_or(Error::NotFound)?;
    v.remove(disk, buf, path.rsplit_once('/').map_or("", |(dir, _)| dir), &e)
}
