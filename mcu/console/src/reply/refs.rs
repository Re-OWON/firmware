//! Reference-waveform replies: `REF?` and the ` ref ..` tail of a `SHADOW?` compare.
use super::line;
use super::raw::{Rec, words};
use crate::ReplyText;
use core::fmt::Write;
use scope_core::refwave::{Info, Stale};

/// One slot of `REF?`: the header and the CRC of the words (`refwave::words_crc`), or why the slot
/// holds none (`R<n> -`, `R<n> format`, `R<n> lost`).
pub type Slot = Result<(Info, u32), Stale>;

/// `SHADOW?` compare tail as record tokens: `0` = no slot shown,
/// `1 <mask of the slots in the model>` (`Ok(have)`, only when `shown` != 0; text
/// ` ref <mask hex>`), `2 <why: text>` (text ` ref ERR <why>`).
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

/// `REF mask <shown>`, then per slot one of `[ R<n> CH<c> range <r> tb <t> probe <p> crc <crc>` |
/// `R<n> -` | `R<n> format` | `R<n> lost]...`, then `[ ERR <why>]`; `slots` = the slots read before
/// the first failure, `err` = that failure or the reason there is no store (`Missing::text`).
pub fn query<'a>(mask: u8, slots: &'a [Slot], err: Option<&'a str>) -> impl ReplyText + 'a {
    line(move |out| {
        let _ = write!(out, "REF mask {mask:x}");
        for (n, s) in slots.iter().enumerate() {
            let _ = match s {
                Ok((Info { source, range, tb, probe }, crc)) => {
                    write!(
                        out,
                        " R{} CH{} range {} tb {} probe {} crc {:08x}",
                        n + 1,
                        u32::from(*source) + 1,
                        u32::from(*range),
                        u32::from(*tb as u8),
                        u32::from(*probe),
                        crc
                    )
                }
                Err(Stale::Empty) => write!(out, " R{} -", n + 1),
                Err(Stale::OtherFormat) => write!(out, " R{} format", n + 1),
                Err(Stale::Lost) => write!(out, " R{} lost", n + 1),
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
    use scope_core::timebase::Tb;

    #[test]
    fn query_texts_and_worst_case() {
        let i = Ok((Info { source: 1, range: 9, tb: Tb::Us50, probe: 1 }, 0xabc));
        assert_eq!(
            text(query(0x5, &[i, Err(Stale::Empty)], None)),
            "REF mask 5 R1 CH2 range 9 tb 12 probe 1 crc 00000abc R2 -\r\n"
        );
        assert_eq!(text(query(0, &[], Some("No drive"))), "REF mask 0 ERR No drive\r\n");
        assert_eq!(
            text(query(
                1,
                &[Err(Stale::OtherFormat), Err(Stale::Lost), Err(Stale::Empty)],
                Some("Bad NREF.BIN")
            )),
            "REF mask 1 R1 format R2 lost R3 - ERR Bad NREF.BIN\r\n"
        );
        assert_eq!(
            text(query(0xf, &[Err(Stale::Empty); 4], None)),
            "REF mask f R1 - R2 - R3 - R4 -\r\n"
        );
        let w =
            || Ok((Info { source: 1, range: u8::MAX, tb: Tb::SLOWEST, probe: u8::MAX }, u32::MAX));
        text(query(0xf, &[w(), w(), w(), w()], Some("drive busy")));
    }

    /// The REF? lines of a recorded session (the files crate test `ref_query_reply_lines_recorded`
    /// formats the same lines), from the values those queries end with.
    #[test]
    fn recorded_lines() {
        let r3 = Ok((Info { source: 0, range: 10, tb: Tb::Us500, probe: 1 }, 0xab51_44bb));
        assert_eq!(
            text(query(0, &[Err(Stale::Empty); 4], None)),
            "REF mask 0 R1 - R2 - R3 - R4 -\r\n"
        );
        assert_eq!(
            text(query(4, &[Err(Stale::Empty), Err(Stale::Empty), r3, Err(Stale::Empty)], None)),
            "REF mask 4 R1 - R2 - R3 CH1 range 10 tb 15 probe 1 crc ab5144bb R4 -\r\n"
        );
        assert_eq!(
            text(query(4, &[Err(Stale::Empty), Err(Stale::Empty), r3], Some("drive busy"))),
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
