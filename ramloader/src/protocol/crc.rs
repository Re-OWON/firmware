//! The frame CRC: the CRC-32 of `crate::crc` (zlib form), on any `CrcUnit`, so the loader runs
//! the same code on the GD32 CRC unit as the bootloader, and the host tests run it on a model of
//! that unit.

/// CRC-32 (zlib: reflected 0xEDB88320, start and end all ones) of a byte slice.
pub trait Crc32 {
    fn crc32(&mut self, bytes: &[u8]) -> u32;
}

impl<C: crate::crc::CrcUnit> Crc32 for C {
    fn crc32(&mut self, bytes: &[u8]) -> u32 {
        let mut crc = crate::crc::Crc::start(self);
        crc.feed(self, bytes);
        crc.finish(self)
    }
}
