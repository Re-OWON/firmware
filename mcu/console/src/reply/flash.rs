//! SPI1 flash replies: `S1ID?`, `S1CRC?`, `SREAD?` and the `LOWBAT` refusal of the flash commands.
use super::{line, raw};
use crate::{Line, ReplyText, reply_lit};
use core::fmt::Write;

/// `S1ID <JEDEC id>` as the record `%S1ID <id>` (one word token: signed hex without leading zeros,
/// see raw.rs).
pub fn s1id(id: u32) -> impl ReplyText {
    move |out: &mut Line| raw::put_words(out, "S1ID", &[id])
}

/// `S1CRC <CRC32>` as the record `%S1CRC <crc>` (one word token: signed hex without leading zeros,
/// see raw.rs).
pub fn s1crc(crc: u32) -> impl ReplyText {
    move |out: &mut Line| raw::put_words(out, "S1CRC", &[crc])
}

/// The refusal of a flash write below the battery floor (fw app::low_battery::Low).
pub enum LowBattery {
    /// The reading in mV and the floor it is below.
    Below {
        mv: u32,
        floor_mv: u32,
    },
    NoReading,
}

/// `[<command> ]ERR low battery <mV> mV < <floor>` or `[<command> ]ERR battery unreadable` as the
/// record `%LOWBAT <command: text, may be empty> <below 0|1> <mV> <floor>`.
pub fn low_battery(command: &str, low: LowBattery) -> impl ReplyText + '_ {
    raw::rec("LOWBAT", move |r| {
        r.text(command);
        match low {
            LowBattery::Below { mv, floor_mv } => r.ws(&[1, mv, floor_mv]),
            LowBattery::NoReading => r.ws(&[0, 0, 0]),
        }
    })
}

/// How an `SREAD?` ended.
pub enum Sread<'a> {
    NoFlash,
    DriveBusy,
    ReadFailed,
    /// The page read: `sector`, `page` and its bytes (SREAD_PAGE = 128), `crc` = CRC32 of the
    /// bytes.
    Page {
        sector: u16,
        page: u8,
        data: &'a [u8],
        crc: u32,
    },
}

/// `SREAD s <sector> p <page> n <n> <hex> crc <crc>` or `ERR SREAD <why>`.
pub fn sread(r: Sread<'_>) -> impl ReplyText + '_ {
    move |out: &mut Line| match r {
        Sread::NoFlash => out.say(reply_lit(lit!(b"ERR SREAD no flash"))),
        Sread::DriveBusy => out.say(reply_lit(lit!(b"ERR SREAD drive busy or off, try again"))),
        Sread::ReadFailed => out.say(reply_lit(lit!(b"ERR SREAD flash read"))),
        Sread::Page { sector, page, data, crc } => out.say(line(move |out| {
            let _ = write!(
                out,
                "SREAD s {} p {} n {} ",
                u32::from(sector),
                u32::from(page),
                data.len() as u32
            );
            let _ = out.put_hex(data.iter().copied());
            let _ = write!(out, " crc {crc:08x}");
        })),
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use crate::reply::text;

    #[test]
    fn battery_texts() {
        assert_eq!(
            text(low_battery("RAMLOADGO", LowBattery::Below { mv: 3300, floor_mv: 3400 })),
            "%LOWBAT 9 RAMLOADGO 1 ce4 d48\r\n"
        );
        assert_eq!(text(low_battery("", LowBattery::NoReading)), "%LOWBAT 0  0 0 0\r\n");
        text(low_battery("RAMLOADGO", LowBattery::Below { mv: u32::MAX, floor_mv: u32::MAX }));
    }

    #[test]
    fn sread_texts_and_worst_case() {
        assert_eq!(text(sread(Sread::NoFlash)), "ERR SREAD no flash\r\n");
        assert_eq!(text(sread(Sread::DriveBusy)), "ERR SREAD drive busy or off, try again\r\n");
        assert_eq!(text(sread(Sread::ReadFailed)), "ERR SREAD flash read\r\n");
        assert_eq!(
            text(sread(Sread::Page { sector: 3, page: 1, data: &[0, 0xab, 0xff], crc: 0x1234 })),
            "SREAD s 3 p 1 n 3 00abff crc 00001234\r\n"
        );
        let d = [0xffu8; crate::SREAD_PAGE];
        let t =
            text(sread(Sread::Page { sector: u16::MAX, page: u8::MAX, data: &d, crc: u32::MAX }));
        assert!(
            t.starts_with("SREAD s 65535 p 255 n 128 ffff") && t.ends_with(" crc ffffffff\r\n")
        );
    }

    #[test]
    fn flash_id_and_crc_records_print_signed_hex_and_fit_the_line() {
        assert_eq!(text(s1id(0xef4018)), "%S1ID ef4018\r\n");
        assert_eq!(text(s1id(0x12)), "%S1ID 12\r\n");
        assert_eq!(text(s1crc(0xdead_beef)), "%S1CRC -21524111\r\n");
        assert_eq!(text(s1crc(0xab)), "%S1CRC ab\r\n");
        text(s1id(u32::MAX));
        text(s1crc(u32::MAX));
    }
}
