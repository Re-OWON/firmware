//! SPI1 flash replies: `S1ID?`, `S1CRC?` (read-only probes of the on-board flash).
use super::{line, raw};
use crate::{Line, ReplyText};
use core::fmt::{Display, Write};
use scope_core::slow_str;
use ui::menu::FlagError;

/// `S1ID <JEDEC id>` as the record `%S1ID <id>` (one word token: signed hex without leading zeros,
/// see raw.rs).
pub fn s1id(id: u32) -> impl ReplyText {
    move |out: &mut Line| raw::put_words(out, "S1ID", &[id])
}

/// `S1CRC <CRC-32>` as the record `%S1CRC <crc>` (one word token: signed hex without leading zeros,
/// see raw.rs).
pub fn s1crc(crc: u32) -> impl ReplyText {
    move |out: &mut Line| raw::put_words(out, "S1CRC", &[crc])
}

/// How an S1E / S1W SPI1 operation ended (fw spi1_flash::Spi1Error).
pub enum Spi1Result<'a> {
    Ok,
    /// The gate refusal (spi1bus::Busy Display text).
    BusBusy(&'a dyn Display),
    /// Any other error: the `Spi1Error` variant name and its number (`NoChip(<id>)`).
    Failed(&'static str, Option<u32>),
}

/// `<cmd> ok` | `<cmd> ERR bus busy ...` | `<cmd> ERR <error>` (cmd `S1E` / `S1W`).
pub fn spi1_result<'a>(cmd: &'a str, r: Spi1Result<'a>) -> impl ReplyText + 'a {
    line(move |out| {
        let _ = match r {
            Spi1Result::Ok => write!(out, "{cmd} ok"),
            Spi1Result::BusBusy(b) => write!(out, "{cmd} ERR {b}"),
            Spi1Result::Failed(e, None) => write!(out, "{cmd} ERR {e}"),
            Spi1Result::Failed(e, Some(n)) => write!(out, "{cmd} ERR {e}({n})"),
        };
    })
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

/// `<prefix>ERR low battery <mV> mV < <floor>` or `<prefix>ERR battery unreadable` (prefix `` for ARM, `S1E `) as the record
/// `%LOWBAT <prefix: text> <below 0|1> <mV> <floor>`.
pub fn low_battery(prefix: &str, low: LowBattery) -> impl ReplyText + '_ {
    raw::rec("LOWBAT", move |r| {
        r.text(prefix); // first: a trailing blank of the last text field would be stripped with the line end
        match low {
            LowBattery::Below { mv, floor_mv } => r.ws(&[1, mv, floor_mv]),
            LowBattery::NoReading => r.ws(&[0, 0, 0]),
        }
    })
}

/// Why the update flag was not written, as `ARM`, `DISARM` and `KEY` say it.
pub fn flag_error(e: FlagError) -> &'static str {
    match e {
        FlagError::DriveBusy => slow_str!("ERR mass storage transfer in progress, try again"),
        FlagError::UnknownFlag => slow_str!("ERR flag word not 0/1/erased, nothing written"),
        FlagError::Program => slow_str!("ERR program (USB drive off until a write succeeds)"),
        FlagError::Verify => slow_str!("ERR verify (USB drive off until a write succeeds)"),
        FlagError::Timeout => {
            slow_str!("ERR flash busy timeout (USB drive off until a write succeeds)")
        }
    }
}

/// How an `SREAD?` ended.
pub enum Sread<'a> {
    NoFlash,
    DriveBusy,
    ReadFailed,
    /// The page read: `sector`, `page` and its bytes (SREAD_PAGE = 128), `crc` = CRC-32 of the bytes.
    Page {
        sector: u16,
        page: u8,
        data: &'a [u8],
        crc: u32,
    },
}

/// `SREAD s <sector> p <page> n <n> <hex> crc <crc>` or `ERR SREAD <why>`.
pub fn sread(r: Sread<'_>) -> impl ReplyText + '_ {
    line(move |out| {
        let _ = match r {
            Sread::NoFlash => write!(out, "ERR SREAD no flash"),
            Sread::DriveBusy => write!(out, "ERR SREAD drive busy or off, try again"),
            Sread::ReadFailed => write!(out, "ERR SREAD flash read"),
            Sread::Page { sector, page, data, crc } => {
                let _ = write!(
                    out,
                    "SREAD s {} p {} n {} ",
                    u32::from(sector),
                    u32::from(page),
                    data.len()
                );
                let _ = out.put_hex(data.iter().copied());
                write!(out, " crc {crc:08x}")
            }
        };
    })
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use crate::reply::text;

    struct Busy;
    impl Display for Busy {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            write!(f, "bus busy 49 0002 ready 3/20 us 5 n 7")
        }
    }

    #[test]
    fn spi1_result_and_battery_texts() {
        assert_eq!(text(spi1_result("S1E", Spi1Result::Ok)), "S1E ok\r\n");
        assert_eq!(
            text(spi1_result("S1W", Spi1Result::BusBusy(&Busy))),
            "S1W ERR bus busy 49 0002 ready 3/20 us 5 n 7\r\n"
        );
        assert_eq!(
            text(spi1_result("S1W", Spi1Result::Failed("NoChip", Some(0xffffff)))),
            "S1W ERR NoChip(16777215)\r\n"
        );
        assert_eq!(
            text(low_battery("S1E ", LowBattery::Below { mv: 3300, floor_mv: 3400 })),
            "%LOWBAT 4 S1E  1 ce4 d48\r\n"
        );
        assert_eq!(text(low_battery("", LowBattery::NoReading)), "%LOWBAT 0  0 0 0\r\n");
        text(low_battery("S1E ", LowBattery::Below { mv: u32::MAX, floor_mv: u32::MAX }));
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
    fn s1_texts_and_worst_case() {
        assert_eq!(text(s1id(0xef4018)), "%S1ID ef4018\r\n");
        assert_eq!(text(s1id(0x12)), "%S1ID 12\r\n");
        assert_eq!(text(s1crc(0xdead_beef)), "%S1CRC -21524111\r\n");
        assert_eq!(text(s1crc(0xab)), "%S1CRC ab\r\n");
        text(s1id(u32::MAX));
        text(s1crc(u32::MAX));
    }
}
