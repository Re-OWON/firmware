//! Reference-waveform replies: `REF?` and the ` ref ..` tail of a `SHADOW?` compare.
use super::line;
use super::raw::{Rec, words};
use crate::ReplyText;
use core::fmt::Write;

/// One slot of `REF?` as printed; the files crate's `refs::SlotInfo` mapped by fw `console_cmd::file_lines`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotFields {
    /// 0 = CH1, 1 = CH2.
    pub source: u8,
    pub range: u8,
    pub tb: u8,
    pub probe: u8,
    /// Crc of the slot's words.
    pub crc: u32,
}

/// One slot of `REF?`: what its cluster holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    /// Never saved (`R<n> -`).
    Empty,
    /// A record of another layout version (`R<n> format`).
    Format,
    /// A saved record that does not decode (`R<n> lost`).
    Lost,
    /// A valid record.
    Saved(SlotFields),
}

/// `SHADOW?` compare tail as record tokens: `0` = no slot shown, `1 <mask of the slots in the model>` (`Ok(have)`, only when `shown`
/// != 0; text ` ref <mask hex>`), `2 <why: text>` (text ` ref ERR <why>`).
pub fn compare_tail(out: &mut Rec, shown: u8, refs: Result<u8, &str>) {
    match refs {
        Ok(have) if shown != 0 => out.ws(&words![1, have]),
        Ok(_) => out.w(0),
        Err(e) => {
            out.w(2);
            out.text(e);
        }
    }
}

/// `REF mask <shown> [ R<n> CH<c> range <r> tb <t> probe <p> crc <crc> | R<n> - | R<n> format | R<n> lost]... [ ERR <why>]`; `slots` = the slots read
/// before the first failure, `err` = that failure or the reason there is no store (`ui::refs::Missing::text`).
pub fn query<'a>(mask: u8, slots: &'a [Slot], err: Option<&'a str>) -> impl ReplyText + 'a {
    line(move |out| {
        let _ = write!(out, "REF mask {mask:x}");
        for (n, s) in slots.iter().enumerate() {
            let _ = match s {
                Slot::Saved(SlotFields { source, range, tb, probe, crc }) => {
                    write!(
                        out,
                        " R{} CH{} range {} tb {} probe {} crc {:08x}",
                        n + 1,
                        u32::from(*source) + 1,
                        u32::from(*range),
                        u32::from(*tb),
                        u32::from(*probe),
                        crc
                    )
                }
                Slot::Empty => write!(out, " R{} -", n + 1),
                Slot::Format => write!(out, " R{} format", n + 1),
                Slot::Lost => write!(out, " R{} lost", n + 1),
            };
        }
        if let Some(e) = err {
            let _ = write!(out, " ERR {e}");
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Line;
    use crate::reply::text;

    #[test]
    fn query_texts_and_worst_case() {
        let i = Slot::Saved(SlotFields { source: 1, range: 9, tb: 12, probe: 1, crc: 0xabc });
        assert_eq!(
            text(query(0x5, &[i, Slot::Empty], None)),
            "REF mask 5 R1 CH2 range 9 tb 12 probe 1 crc 00000abc R2 -\r\n"
        );
        assert_eq!(text(query(0, &[], Some("No drive"))), "REF mask 0 ERR No drive\r\n");
        assert_eq!(
            text(query(1, &[Slot::Format, Slot::Lost, Slot::Empty], Some("Bad NREF.BIN"))),
            "REF mask 1 R1 format R2 lost R3 - ERR Bad NREF.BIN\r\n"
        );
        assert_eq!(text(query(0xf, &[Slot::Empty; 4], None)), "REF mask f R1 - R2 - R3 - R4 -\r\n");
        let w = || {
            Slot::Saved(SlotFields {
                source: 1,
                range: u8::MAX,
                tb: u8::MAX,
                probe: u8::MAX,
                crc: u32::MAX,
            })
        };
        text(query(0xf, &[w(), w(), w(), w()], Some("drive busy")));
    }

    /// The REF? lines recorded at 43f683f31 (files test `ref_query_reply_lines_recorded`, files still
    /// formatting), from the values those queries end with.
    #[test]
    fn recorded_lines() {
        let r3 =
            Slot::Saved(SlotFields { source: 0, range: 10, tb: 15, probe: 1, crc: 0xab51_44bb });
        assert_eq!(text(query(0, &[Slot::Empty; 4], None)), "REF mask 0 R1 - R2 - R3 - R4 -\r\n");
        assert_eq!(
            text(query(4, &[Slot::Empty, Slot::Empty, r3, Slot::Empty], None)),
            "REF mask 4 R1 - R2 - R3 CH1 range 10 tb 15 probe 1 crc ab5144bb R4 -\r\n"
        );
        assert_eq!(
            text(query(4, &[Slot::Empty, Slot::Empty, r3], Some("drive busy"))),
            "REF mask 4 R1 - R2 - R3 CH1 range 10 tb 15 probe 1 crc ab5144bb ERR drive busy\r\n"
        );
        assert_eq!(text(query(4, &[], Some("drive busy"))), "REF mask 4 ERR drive busy\r\n");
        assert_eq!(text(query(4, &[], Some("No drive"))), "REF mask 4 ERR No drive\r\n");
    }

    #[test]
    fn compare_tail_tokens() {
        let t = |shown, refs, want: &str| {
            let mut l = Line::new();
            compare_tail(&mut crate::reply::raw::rec_of(&mut l), shown, refs);
            assert_eq!(core::str::from_utf8(l.as_bytes()).unwrap(), want);
        };
        t(5, Ok(0x5), " 1 5");
        t(0, Ok(0), " 0");
        t(1, Err("drive busy"), " 2 a drive busy");
        t(0, Err("read error"), " 2 a read error");
    }
}
