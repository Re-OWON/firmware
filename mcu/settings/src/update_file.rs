//! Header of the update file `1:/REOWON.UPP`, the one definition the bootloader and the app read;
//! the packer in toolchain/package writes it. The file: header, app image, FPGA image, nothing
//! after it. Little endian, zlib CRC-32. 0x00 magic, 0x08 version, 0x0C commit (SHA-1, 20 bytes),
//! 0x20 app load address, 0x24 app length, 0x28 app CRC, 0x2C FPGA length (0 = no FPGA part), 0x30
//! FPGA CRC, 0x34 image id (u16), 0x36 map rev (u16), 0x38 CRC of the header bytes before it.
//! Magic and version keep their place in every version.

use scope_core::crc::crc32;

pub const FILE_NAME: &str = "REOWON.UPP";
pub const HEADER: usize = 0x3C;
pub const MAGIC: [u8; 8] = *b"REOWONUP";
/// The only version this code reads.
pub const VERSION: u32 = 1;

const VERSION_AT: usize = 0x08;
const COMMIT_AT: usize = 0x0C;
const APP_AT: usize = 0x20;
const FPGA_AT: usize = 0x2C;
const CRC_AT: usize = 0x38;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct App {
    /// First flash address of the image, the base it is linked for.
    pub load_address: u32,
    pub len: u32,
    pub crc: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fpga {
    pub len: u32,
    pub crc: u32,
    pub image_id: u16,
    pub map_rev: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// Commit of the source tree the app was built from.
    pub commit: [u8; 20],
    pub app: App,
    pub fpga: Option<Fpga>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderError {
    /// No update file: another magic (the original firmware's container has none), or version 0.
    NotUpdateFile,
    /// Written for a later reader; its fields are unknown here.
    NewerVersion,
    Damaged,
}

impl Header {
    /// Offset of the app image in the file.
    pub const APP_OFFSET: u32 = HEADER as u32;

    /// The checked fields. Whether the lengths fit the file and the flash is the caller's check.
    pub fn parse(bytes: &[u8; HEADER]) -> Result<Header, HeaderError> {
        if bytes[..VERSION_AT] != MAGIC {
            return Err(HeaderError::NotUpdateFile);
        }
        // before the CRC: a later version may keep its CRC elsewhere
        match word(bytes, VERSION_AT) {
            0 => return Err(HeaderError::NotUpdateFile),
            VERSION => {}
            _ => return Err(HeaderError::NewerVersion),
        }
        if crc32(0, &bytes[..CRC_AT]) != word(bytes, CRC_AT) {
            return Err(HeaderError::Damaged);
        }
        let mut commit = [0; 20];
        commit.copy_from_slice(&bytes[COMMIT_AT..APP_AT]);
        let app = App {
            load_address: word(bytes, APP_AT),
            len: word(bytes, APP_AT + 4),
            crc: word(bytes, APP_AT + 8),
        };
        let ids = word(bytes, FPGA_AT + 8);
        let fpga = Fpga {
            len: word(bytes, FPGA_AT),
            crc: word(bytes, FPGA_AT + 4),
            image_id: ids as u16,
            map_rev: (ids >> 16) as u16,
        };
        Ok(Header { commit, app, fpga: (fpga.len != 0).then_some(fpga) })
    }

    /// Offset of the FPGA image in the file; saturates, so a length that is too large lies beyond every file.
    pub fn fpga_offset(&self) -> u32 {
        Self::APP_OFFSET.saturating_add(self.app.len)
    }

    /// Size the whole file must have; saturates like `fpga_offset`.
    pub fn file_len(&self) -> u32 {
        self.fpga_offset().saturating_add(self.fpga.map_or(0, |fpga| fpga.len))
    }
}

fn word(bytes: &[u8; HEADER], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file written by `package_test.py --write`: 600 bytes of app, 100 bytes of FPGA image.
    const FILE: &[u8] = include_bytes!("../../testdata/update_file.bin");

    fn header() -> [u8; HEADER] {
        FILE[..HEADER].try_into().unwrap()
    }

    fn sealed(mut bytes: [u8; HEADER]) -> [u8; HEADER] {
        let crc = crc32(0, &bytes[..CRC_AT]);
        bytes[CRC_AT..].copy_from_slice(&crc.to_le_bytes());
        bytes
    }

    #[test]
    fn reads_the_file_of_the_packer() {
        let header = Header::parse(&header()).unwrap();
        assert_eq!(header.commit, core::array::from_fn(|i| i as u8 * 11));
        assert_eq!(header.app.len, 600);
        // the image is linked for its load address: the reset vector lies just above it
        assert_eq!(
            word(&FILE[HEADER..][..HEADER].try_into().unwrap(), 4),
            header.app.load_address + 0x201
        );
        let fpga = header.fpga.unwrap();
        assert_eq!((fpga.len, fpga.image_id, fpga.map_rev), (100, 0x53C3, 0x0102));
        assert_eq!(header.file_len() as usize, FILE.len());
        let (app, image) = FILE[HEADER..].split_at(600);
        assert_eq!((crc32(0, app), crc32(0, image)), (header.app.crc, fpga.crc));
    }

    #[test]
    fn length_zero_means_no_fpga_part() {
        let mut bytes = header();
        bytes[FPGA_AT..FPGA_AT + 4].fill(0);
        let header = Header::parse(&sealed(bytes)).unwrap();
        assert_eq!((header.fpga, header.file_len()), (None, HEADER as u32 + 600));
    }

    #[test]
    fn every_damaged_bit_is_refused() {
        for bit in 0..HEADER * 8 {
            let mut bytes = header();
            bytes[bit / 8] ^= 1 << (bit % 8);
            let why = match bit / 8 {
                0..=7 => HeaderError::NotUpdateFile,
                8 if bit % 8 == 0 => HeaderError::NotUpdateFile, // version 0
                8..=11 => HeaderError::NewerVersion,
                _ => HeaderError::Damaged,
            };
            assert_eq!(Header::parse(&bytes), Err(why), "bit {bit}");
        }
    }

    #[test]
    fn a_newer_version_is_named_even_with_a_right_crc() {
        for version in [2u32, 256, u32::MAX] {
            let mut bytes = header();
            bytes[VERSION_AT..COMMIT_AT].copy_from_slice(&version.to_le_bytes());
            assert_eq!(Header::parse(&sealed(bytes)), Err(HeaderError::NewerVersion));
        }
    }

    #[test]
    fn lengths_beyond_u32_do_not_wrap_into_a_short_file() {
        for at in [APP_AT + 4, FPGA_AT] {
            let mut bytes = header();
            bytes[at..at + 4].fill(0xFF);
            assert_eq!(Header::parse(&sealed(bytes)).unwrap().file_len(), u32::MAX);
        }
    }
}
