//! Record replies: `RTAKE?`, `RDUMP?` (header, record / display pages) and their `ERR` lines.
use super::line;
use crate::ReplyText;
use core::fmt::{Display, Write};
use scope_core::channel::ChannelId;
use scope_core::text::Signed;

/// `ERR <cmd> <why>` (cmd `RTAKE` / `RDUMP`; why = the refusal text or the fw error).
pub fn err<'a>(cmd: &'a str, why: &'a dyn Display) -> impl ReplyText + 'a {
    line(move |out| {
        let _ = write!(out, "ERR {cmd} {why}");
    })
}

/// One lane of an `RTAKE?` result: the take statistics and `same`, the number of takes that equal
/// the first take.
pub struct TakeLane {
    pub n: u32,
    pub crc: u32,
    pub same: u8,
    pub min: i8,
    pub max: i8,
    pub jumps: u32,
}

/// `RTAKE depth <n> reps <n> us <us> [L1 ..] [L2 ..]`.
pub fn rtake<'a>(
    depth: u32,
    reps: u8,
    max_us: u32,
    lanes: &'a [Option<TakeLane>; 2],
) -> impl ReplyText + 'a {
    line(move |out| {
        let _ = write!(out, "RTAKE depth {} reps {} us {}", depth, u32::from(reps), max_us);
        for (ch, l) in (1u32..).zip(lanes) {
            if let Some(l) = l {
                let _ = write!(
                    out,
                    " L{} n {} crc {:08x} same {} min {} max {} jumps {}",
                    ch,
                    l.n,
                    l.crc,
                    u32::from(l.same),
                    Signed(l.min.into()),
                    Signed(l.max.into()),
                    l.jumps
                );
            }
        }
    })
}

/// The values of the `RDUMP? <lane> H` line.
pub struct DumpHeader<'a> {
    pub lane: ChannelId,
    pub depth: u32,
    /// `pass` / `zip` / `interp` and its factor.
    pub mode: &'a str,
    pub factor: u16,
    pub win_start: i32,
    pub win_len: u16,
    pub rec_n: u32,
    pub rec_crc: u32,
    pub disp_n: u32,
    pub disp_crc: u32,
}

pub fn dump_header<'a>(h: &'a DumpHeader<'a>) -> impl ReplyText + 'a {
    line(move |out| {
        let _ = write!(
            out,
            "RDUMP L{} depth {} mode {} {} start {} len {} R n {} crc {:08x} D n {} crc {:08x}",
            h.lane.index() as u32 + 1,
            h.depth,
            h.mode,
            u32::from(h.factor),
            Signed(h.win_start),
            u32::from(h.win_len),
            h.rec_n,
            h.rec_crc,
            h.disp_n,
            h.disp_crc
        );
    })
}

/// The written part of the held record's take (`RDUMP? <lane> W`): samples [lo, hi) of 0..depth and
/// the part kind (`whole`: every sample, `cut`: a deep record cut by a stop request, `roll`: a roll
/// record).
pub struct DumpWritten<'a> {
    pub lane: ChannelId,
    pub lo: u32,
    pub hi: u32,
    pub part: &'a str,
}

/// `RDUMP L<lane> W lo <lo> hi <hi> part <part>`.
pub fn dump_written<'a>(w: &'a DumpWritten<'a>) -> impl ReplyText + 'a {
    line(move |out| {
        let _ = write!(
            out,
            "RDUMP L{} W lo {} hi {} part {}",
            w.lane.index() as u32 + 1,
            w.lo,
            w.hi,
            w.part
        );
    })
}

/// `RDUMP L<lane> R|D p <p> n <n> crc <crc of the n codes> <codes as 2 hex digits each>` (
/// `display` = D).
pub fn dump_page(
    lane: ChannelId,
    display: bool,
    p: u16,
    n: usize,
    crc: u32,
    codes: &[i8],
) -> impl ReplyText + '_ {
    line(move |out| {
        let _ = write!(
            out,
            "RDUMP L{} {} p {} n {} crc {:08x} ",
            lane.index() as u32 + 1,
            if display { "D" } else { "R" },
            u32::from(p),
            n as u32,
            crc
        );
        let _ = out.put_hex(codes.iter().map(|&c| c as u8));
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reply::text;
    use crate::{DUMP_PAGE, DUMP_PAGES_MAX};

    #[test]
    fn err_and_rtake_texts() {
        assert_eq!(text(err("RTAKE", &"read-out busy")), "ERR RTAKE read-out busy\r\n");
        assert_eq!(text(err("RDUMP", &"record not held")), "ERR RDUMP record not held\r\n");
        let l = |n| Some(TakeLane { n, crc: 0xdead_beef, same: 1, min: -128, max: 127, jumps: 3 });
        assert_eq!(
            text(rtake(8192, 2, 1500, &[l(8192), None])),
            "RTAKE depth 8192 reps 2 us 1500 L1 n 8192 crc deadbeef same 1 min -128 max 127 jumps 3\r\n"
        );
        assert_eq!(
            text(rtake(8192, 2, 1500, &[None, l(5)])),
            "RTAKE depth 8192 reps 2 us 1500 L2 n 5 crc deadbeef same 1 min -128 max 127 jumps 3\r\n"
        );
        let w = |n| {
            Some(TakeLane {
                n,
                crc: u32::MAX,
                same: u8::MAX,
                min: i8::MIN,
                max: i8::MIN,
                jumps: u32::MAX,
            })
        };
        text(rtake(u32::MAX, u8::MAX, u32::MAX, &[w(u32::MAX), w(u32::MAX)]));
    }

    #[test]
    fn dump_texts_and_worst_case() {
        let h = DumpHeader {
            lane: ChannelId::Ch2,
            depth: 8192,
            mode: "interp",
            factor: 4,
            win_start: -10,
            win_len: 600,
            rec_n: 8192,
            rec_crc: 1,
            disp_n: 600,
            disp_crc: 2,
        };
        assert_eq!(
            text(dump_header(&h)),
            "RDUMP L2 depth 8192 mode interp 4 start -10 len 600 R n 8192 crc 00000001 D n 600 crc 00000002\r\n"
        );
        let m = u32::MAX;
        text(dump_header(&DumpHeader {
            lane: ChannelId::Ch2,
            depth: m,
            mode: "interp",
            factor: u16::MAX,
            win_start: i32::MIN,
            win_len: u16::MAX,
            rec_n: m,
            rec_crc: m,
            disp_n: m,
            disp_crc: m,
        }));
        let w = DumpWritten { lane: ChannelId::Ch1, lo: 0, hi: 44982, part: "cut" };
        assert_eq!(text(dump_written(&w)), "RDUMP L1 W lo 0 hi 44982 part cut\r\n");
        assert_eq!(
            text(dump_page(ChannelId::Ch1, false, 3, 4, 0xabc, &[1, -1, 127, -128])),
            "RDUMP L1 R p 3 n 4 crc 00000abc 01ff7f80\r\n"
        );
        // a full page of 128 codes as 2 hex chars each (max page index)
        let codes = [-1i8; DUMP_PAGE];
        let t = text(dump_page(ChannelId::Ch2, true, DUMP_PAGES_MAX as u16, DUMP_PAGE, m, &codes));
        assert!(t.starts_with("RDUMP L2 D p 511 n 128 crc ffffffff ffff") && t.ends_with("ff\r\n"));
    }
}
