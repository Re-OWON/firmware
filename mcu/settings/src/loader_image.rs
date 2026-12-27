//! The image of the RAM loader (crate `ramloader`) as its starters see it: a 32-byte header, then
//! the code. The starters are our app (console commands) and the own bootloader (the serial port of
//! its rescue): both hold the image in RAM, call `check`, put it at `LINK_ADDR` and branch to
//! `LINK_ADDR + entry_offset`. Nothing else is shared with the starter.
//!
//! The image is linked so the header sits first (link script `.header`); the linker fills every
//! field but the CRC, and a small host step fills the CRC once the bytes exist. The constants here
//! are the one owner: `ramloader/build.rs` puts them into the link script.

/// Bytes of the header.
pub const LEN: usize = 32;
/// Offset of the CRC-32 word inside the header.
pub const CRC_AT: usize = 28;
/// First word of the image: `b"RLDR"` little-endian with the top bit of its last byte set, so it is
/// no 7-bit text (bytes 0x52 0x4C 0x44 0xD2).
pub const MAGIC: u32 = u32::from_le_bytes(*b"RLDR") | 0x8000_0000;
/// The header format this module reads and writes.
pub const FORMAT: u16 = 1;
/// Where the image is linked: above the statics of the bootloader, below its stack.
pub const LINK_ADDR: u32 = 0x2000_2000;
/// Most loaded bytes of an image, header included. Both starters hold this much in one piece, and
/// both keep the RAM up to `LINK_ADDR + MAX_LEN` free.
pub const MAX_LEN: usize = 24 * 1024;
/// The loader's working memory, zeroed or filled by the loader itself: above its buffer for a whole
/// bootloader, below the fault record of the app and the bootloader (`mcu/fw/memory.x`, PRESERVED).
pub const WORK: core::ops::Range<u32> = 0x2000_D800..0x2000_FF00;

/// Field offsets inside the header (little-endian words and half-words).
mod at {
    pub const MAGIC: usize = 0;
    pub const FORMAT: usize = 4;
    pub const HEADER_LEN: usize = 6;
    pub const LINK_ADDR: usize = 8;
    pub const ENTRY_OFFSET: usize = 12;
    pub const IMAGE_LENGTH: usize = 16;
    pub const LOADER_VERSION: usize = 20;
}

/// The header as fields, without the CRC (the CRC is read and written on its own: the linker
/// cannot know it and a starter checks it last).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// Where the image is linked and must be placed.
    pub link_addr: u32,
    /// Branch target of a starter, counted from `link_addr`; odd, it carries the Thumb bit.
    pub entry_offset: u32,
    /// Bytes of the whole image, header included.
    pub image_length: u32,
    pub loader_version: u16,
}

impl Header {
    /// The header bytes with `crc` in the CRC word. The other words are the fields.
    pub fn pack(&self, crc: u32) -> [u8; LEN] {
        let mut out = [0u8; LEN];
        put_u32(&mut out, at::MAGIC, MAGIC);
        put_u16(&mut out, at::FORMAT, FORMAT);
        put_u16(&mut out, at::HEADER_LEN, LEN as u16);
        put_u32(&mut out, at::LINK_ADDR, self.link_addr);
        put_u32(&mut out, at::ENTRY_OFFSET, self.entry_offset);
        put_u32(&mut out, at::IMAGE_LENGTH, self.image_length);
        put_u16(&mut out, at::LOADER_VERSION, self.loader_version);
        put_u32(&mut out, CRC_AT, crc);
        out
    }

    /// The fields and the CRC word of a header, or `None` when the magic or the header length does
    /// not match this format.
    pub fn unpack(bytes: &[u8; LEN]) -> Option<(Header, u32)> {
        if get_u32(bytes, at::MAGIC) != MAGIC
            || get_u16(bytes, at::FORMAT) != FORMAT
            || get_u16(bytes, at::HEADER_LEN) as usize != LEN
        {
            return None;
        }
        let header = Header {
            link_addr: get_u32(bytes, at::LINK_ADDR),
            entry_offset: get_u32(bytes, at::ENTRY_OFFSET),
            image_length: get_u32(bytes, at::IMAGE_LENGTH),
            loader_version: get_u16(bytes, at::LOADER_VERSION),
        };
        Some((header, get_u32(bytes, CRC_AT)))
    }
}

/// Why a starter does not start an image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// No header of this format at the start.
    NoHeader,
    /// Linked for another address than `LINK_ADDR`.
    LinkAddress,
    /// Longer than `MAX_LEN`, or not as long as the bytes at hand.
    Length,
    /// The entry is inside the header, outside the image, or not a Thumb address.
    Entry,
    /// The CRC-32 over the image differs from the header's.
    Crc,
}

/// The header of a whole image in `image` that may be started, or why not. `crc32` is the CRC-32
/// (zlib form) of the caller. It runs over the image with the CRC word read as zero, so one pass
/// covers the header fields and the code; the word is put back before the return.
pub fn check(image: &mut [u8], mut crc32: impl FnMut(&[u8]) -> u32) -> Result<Header, Refusal> {
    let (header, stored) = image.first_chunk().and_then(Header::unpack).ok_or(Refusal::NoHeader)?;
    if header.link_addr != LINK_ADDR {
        return Err(Refusal::LinkAddress);
    }
    if image.len() > MAX_LEN || header.image_length as usize != image.len() {
        return Err(Refusal::Length);
    }
    let entry = header.entry_offset;
    if entry & 1 == 0 || (entry as usize) < LEN || entry >= header.image_length {
        return Err(Refusal::Entry);
    }
    image[CRC_AT..LEN].fill(0);
    let found = crc32(image);
    image[CRC_AT..LEN].copy_from_slice(&stored.to_le_bytes());
    if found == stored { Ok(header) } else { Err(Refusal::Crc) }
}

fn put_u16(out: &mut [u8; LEN], at: usize, value: u16) {
    out[at..at + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(out: &mut [u8; LEN], at: usize, value: u32) {
    out[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn get_u16(bytes: &[u8; LEN], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn get_u32(bytes: &[u8; LEN], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: Header =
        Header { link_addr: LINK_ADDR, entry_offset: 0x41, image_length: 256, loader_version: 7 };

    fn crc(bytes: &[u8]) -> u32 {
        scope_core::crc::crc32(0, bytes)
    }

    /// A 256-byte image with `header` and the CRC that fits its bytes.
    fn image(header: Header) -> [u8; 256] {
        let mut bytes: [u8; 256] = core::array::from_fn(|n| n as u8);
        bytes[..LEN].copy_from_slice(&header.pack(0));
        let value = crc(&bytes);
        bytes[..LEN].copy_from_slice(&header.pack(value));
        bytes
    }

    #[test]
    fn a_good_image_passes_and_keeps_its_bytes() {
        let mut bytes = image(GOOD);
        let before = bytes;
        assert_eq!(check(&mut bytes, crc), Ok(GOOD));
        assert_eq!(bytes, before);
    }

    #[test]
    fn every_changed_byte_is_refused() {
        for at in 0..256 {
            let mut bytes = image(GOOD);
            bytes[at] ^= 0x10;
            assert!(check(&mut bytes, crc).is_err(), "byte {at}");
        }
    }

    #[test]
    fn each_field_has_its_own_refusal() {
        let refusal = |header| check(&mut image(header), crc).unwrap_err();
        assert_eq!(refusal(Header { link_addr: 0x2000_0000, ..GOOD }), Refusal::LinkAddress);
        assert_eq!(refusal(Header { image_length: 252, ..GOOD }), Refusal::Length);
        assert_eq!(refusal(Header { image_length: 260, ..GOOD }), Refusal::Length);
        for entry_offset in [0x40, 0x1F, 0x101] {
            assert_eq!(refusal(Header { entry_offset, ..GOOD }), Refusal::Entry);
        }
        let mut foreign = image(GOOD);
        foreign[0] ^= 0xFF;
        assert_eq!(check(&mut foreign, crc), Err(Refusal::NoHeader));
        assert_eq!(check(&mut foreign[..LEN - 1], crc), Err(Refusal::NoHeader));
        let mut damaged = image(GOOD);
        damaged[200] ^= 1;
        assert_eq!(check(&mut damaged, crc), Err(Refusal::Crc));
    }

    #[test]
    fn an_image_above_the_limit_is_refused() {
        let mut long = [0u8; MAX_LEN + 4];
        let header = Header { image_length: long.len() as u32, ..GOOD };
        long[..LEN].copy_from_slice(&header.pack(0));
        assert_eq!(check(&mut long, crc), Err(Refusal::Length));
    }
}
