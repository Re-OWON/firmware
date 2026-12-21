//! Reference-waveform replies: `REF?` and the ` ref ..` tail of a `SHADOW?` compare.
use super::line;
use super::raw::Rec;
use crate::Action;
use core::fmt::Write;

/// One slot of `REF?` as printed: (source 0 = CH1 / 1 = CH2, range, tb, probe, crc of the slot's words); the files
/// crate's `refs::SlotInfo` mapped by the fw (fw `file_reply`).
pub type SlotFields = (u8, u8, u8, u8, u32);

/// `SHADOW?` compare tail as record tokens: `0` = no slot shown, `1 <mask of the slots in the model>` (`Ok(have)`, only when `shown`
/// != 0; text ` ref <mask hex>`), `2 <why: text>` (text ` ref ERR <why>`).
pub fn compare_tail(out: &mut Rec, shown: u8, refs: Result<u8, &str>) {
    match refs {
        Ok(have) if shown != 0 => out.ws(&[1, u32::from(have)]),
        Ok(_) => out.w(0),
        Err(e) => {
            out.w(2);
            out.text(e);
        }
    }
}

/// `REF mask <shown> [ R<n> CH<c> range <r> tb <t> probe <p> crc <crc> | R<n> -]... [ ERR <why>]`; `slots` = the slots read
/// before the first failure, `err` = that failure (or `no drive`).
pub fn query(mask: u8, slots: &[Option<SlotFields>], err: Option<&str>) -> Action {
    line(|out| {
        let _ = write!(out, "REF mask {:x}", mask);
        for (n, s) in slots.iter().enumerate() {
            let _ = match s {
                Some((source, range, tb, probe, crc)) => {
                    write!(out, " R{} CH{} range {} tb {} probe {} crc {:08x}", n + 1, u32::from(*source) + 1, u32::from(*range), u32::from(*tb), u32::from(*probe), crc)
                }
                None => write!(out, " R{} -", n + 1),
            };
        }
        if let Some(e) = err {
            let _ = write!(out, " ERR {}", e);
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
        let i = (1, 9, 12, 1, 0xabc);
        assert_eq!(text(query(0x5, &[Some(i), None], None)), "REF mask 5 R1 CH2 range 9 tb 12 probe 1 crc 00000abc R2 -\r\n");
        assert_eq!(text(query(0, &[], Some("no drive"))), "REF mask 0 ERR no drive\r\n");
        assert_eq!(text(query(0xf, &[None, None, None, None], None)), "REF mask f R1 - R2 - R3 - R4 -\r\n");
        let w = || Some((1, u8::MAX, u8::MAX, u8::MAX, u32::MAX));
        text(query(0xf, &[w(), w(), w(), w()], Some("drive busy")));
    }

    /// The REF? lines recorded at 43f683f31 (files test `ref_query_reply_lines_recorded`, files still
    /// formatting), from the values those queries end with.
    #[test]
    fn recorded_lines() {
        let r3 = Some((0, 10, 15, 1, 0xab51_44bb));
        assert_eq!(text(query(0, &[None, None, None, None], None)), "REF mask 0 R1 - R2 - R3 - R4 -\r\n");
        assert_eq!(text(query(4, &[None, None, r3, None], None)), "REF mask 4 R1 - R2 - R3 CH1 range 10 tb 15 probe 1 crc ab5144bb R4 -\r\n");
        assert_eq!(
            text(query(4, &[None, None, r3], Some("drive busy"))),
            "REF mask 4 R1 - R2 - R3 CH1 range 10 tb 15 probe 1 crc ab5144bb ERR drive busy\r\n"
        );
        assert_eq!(text(query(4, &[], Some("drive busy"))), "REF mask 4 ERR drive busy\r\n");
        assert_eq!(text(query(4, &[], Some("no drive"))), "REF mask 4 ERR no drive\r\n");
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
