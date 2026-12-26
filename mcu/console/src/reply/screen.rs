//! Screen and image replies: `SCREEN`, `SHOT?`, `XW`, `PIX?`, `SCREENSHOT`, abort tails, `FPGA?` /
//! `RELOAD` image text.
use super::raw::{self, words};
use super::{line, line_bare};
use crate::ReplyText;
use core::fmt::Write;
use fpgamap::glass::Mismatch;
use fpgamap::image::ImageId;

/// `SCREEN <n> <name> words <n> us <us>` as the record `%SCREEN <n> <name> <words> <us>`.
pub fn screen(n: usize, name: &str, words: usize, us: u32) -> impl ReplyText + '_ {
    raw::rec("SCREEN", move |r| {
        r.w(n as u32);
        r.tok(name);
        r.ws(&[words as u32, us]);
    })
}

/// `SHOT match .. first ..` (fpgamap::glass::shot_compare::ShotCompare) as the record
/// `%SHOT <match> <mismatch> <key> <timeouts> <prev> <next> <first: 0|1 x y got exp>`.
pub fn shot(r: &fpgamap::glass::shot_compare::ShotCompare) -> impl ReplyText + '_ {
    raw::rec("SHOT", move |o| {
        o.ws(&words![r.matched, r.mismatched, r.key, !r.complete, r.shift_prev, r.shift_next]);
        o.first4(r.first);
    })
}

/// `SCREENSHOT flash IMAGE<n>.BMP`.
pub fn screenshot_flash(file_number: u32) -> impl ReplyText {
    line(move |out| {
        let _ = write!(out, "SCREENSHOT flash IMAGE{}.BMP", file_number + 1);
    })
}

/// `CALIB <state>[: <why>]` (files::calib::CalibText).
pub fn calib<'a>((state, why): (&'a str, &'a str)) -> impl ReplyText + 'a {
    line(move |out| {
        for part in ["CALIB ", state, if why.is_empty() { "" } else { ": " }, why] {
            let _ = out.write_str(part);
        }
    })
}

/// The abort line of a cut FRAME? / SCREENSHOT dump (the text of
/// `fpgamap::glass::lines::CutDump::abort_line`), on its own line.
pub fn abort_tail(text: &[u8]) -> impl ReplyText + '_ {
    line_bare(move |out| {
        let _ = out.put(b"\r\n");
        let _ = out.put(text);
    })
}

/// `ERR <command> needs the fpga image <id> map_rev <n>, read <id> map_rev <n>` (a command that
/// reads the screenshot rows on an image that is not this app's).
pub(crate) fn wrong_image(command: &str, need: ImageId, read: ImageId) -> impl ReplyText + '_ {
    line(move |out| {
        let _ = write!(
            out,
            "ERR {command} needs the fpga image {:04x} map_rev {}, read {:04x} map_rev {}",
            need.id,
            u32::from(need.map_rev),
            read.id,
            u32::from(read.map_rev)
        );
    })
}

/// The p99 / over-5-ms pair read of an `XW D` run (the loop-time gate).
#[derive(Default)]
pub struct XwPairs {
    pub count: u32,
    pub zero: u32,
    pub q_min: u32,
    pub q_max: u32,
    pub ticks_min: u32,
    pub ticks_max: u32,
}

/// The first failing frame of an `XW` run: its number and its first wrong pixel.
#[derive(Clone, Copy)]
pub struct XwFirst {
    pub frame: u8,
    pub at: Mismatch,
}

/// The values of the `XW` reply (fw diag BusWriteResult + the command).
pub struct XwReport {
    pub dset: u8,
    pub regs: (u32, u32),
    pub frames: u8,
    pub words: u32,
    pub bad_frames: u32,
    pub mismatched: u32,
    pub timeouts: u32,
    pub shift_prev: u32,
    pub shift_next: u32,
    pub upload_cycles: u32,
    /// Some = XwMode::Dma (push errors + pair reads shown).
    pub dma: Option<(u32, XwPairs)>,
    /// First failing frame and its first wrong pixel.
    pub first: Option<XwFirst>,
}

/// The record `%XW <dset> <snctl0> <snwtcfg0> <frames> <words> <bad_frames> <mismatch> <timeouts>
/// <prev> <next> <upload_cyc> <dma 0|1> <push_err> <pairs count zero q_min q_max ticks_min
/// ticks_max> <first 0|1 frame x y got exp>` (the host decoder prints the text form).
pub fn xw(r: &XwReport) -> impl ReplyText + '_ {
    raw::rec("XW", move |o| {
        o.ws(&words![
            r.dset,
            r.regs.0,
            r.regs.1,
            r.frames,
            r.words,
            r.bad_frames,
            r.mismatched,
            r.timeouts,
            r.shift_prev,
            r.shift_next,
            r.upload_cycles,
        ]);
        let no_pairs = XwPairs::default();
        let (push, p) = match &r.dma {
            Some((push, p)) => (Some(push), p),
            None => (None, &no_pairs),
        };
        o.ws(&words![
            push.is_some(),
            push.copied().unwrap_or(0),
            p.count,
            p.zero,
            p.q_min,
            p.q_max,
            p.ticks_min,
            p.ticks_max,
        ]);
        let (frame, m) = r.first.map_or((0, Mismatch::default()), |f| (f.frame, f.at));
        o.ws(&words![r.first.is_some(), frame, m.x, m.y, m.got, m.expected,]);
    })
}

/// `PIX <p> <16 hex words>[ timeout]` as the record `%PIX <p> <ready 0|1> <16 words>`.
pub fn pix<'a>(start: u32, words: &'a [u16; 16], ready: bool) -> impl ReplyText + 'a {
    raw::rec("PIX", move |r| {
        r.ws(&words![start, ready]);
        for &w in words {
            r.w(w);
        }
    })
}

/// The loaded FPGA image (fpgamap::image::Loaded + its state name) and what this app expects.
pub struct ImageLoaded<'a> {
    pub id: u16,
    pub map_rev: u16,
    pub build: Option<u16>,
    pub expect: ImageId,
    /// `match` / `mismatch` / `missing` (Loaded::state().name()).
    pub state: &'a str,
}

/// The image tokens of a record:
/// `<id> <map_rev> <has build> <build> <expect id> <expect map_rev> <state>` (the text of
/// `write_image`).
pub fn image_tokens(r: &mut raw::Rec, l: &ImageLoaded) {
    r.ws(&words![
        l.id,
        l.map_rev,
        l.build.is_some(),
        l.build.unwrap_or(0),
        l.expect.id,
        l.expect.map_rev,
    ]);
    r.tok(l.state);
}

/// `FPGA <reg> <ready hex4> <image> bus <ctl>/<wt> image_kind <hex|->`; kind None = not this fw's
/// image. The record `%FPGA <reg> <ready> <image tokens> <ctl> <wt> <has kind> <kind>`.
pub fn fpga<'a>(
    ready_reg: u8,
    ready: u16,
    l: &'a ImageLoaded<'a>,
    bus: (u32, u32),
    kind: Option<u32>,
) -> impl ReplyText + 'a {
    raw::rec("FPGA", move |r| {
        r.ws(&words![ready_reg, ready]);
        image_tokens(r, l);
        r.ws(&words![bus.0, bus.1, kind.is_some(), kind.unwrap_or(0)]);
    })
}

/// How the acquisition restart after a `RELOAD` ended.
pub enum ReloadAcq {
    Started = 0,
    NoCal = 1,
    Refused = 2,
}

impl ReloadAcq {
    /// The number of the value in the console records (a new variant gets the next free one).
    const fn wire_code(self) -> u8 {
        self as u8
    }
}

/// `RELOAD failed no trigger` | `RELOAD failed no image answers` |
/// `RELOAD <target> <image> ACQ <outcome>` as the record `%RELOAD 0 <why: text>` |
/// `%RELOAD 1 <target> <image tokens> <acq 0 started 1 no calibration 2 refused>`; the image text
/// is `id <hex4> map_rev <n> build <hex4|->` `expect <hex4> <n> <state>` (the host decoder
/// `_image`).
pub fn reload<'a>(
    r: Result<(&'a str, ImageLoaded<'a>, ReloadAcq), &'a str>,
) -> impl ReplyText + 'a {
    raw::rec("RELOAD", move |o| match r {
        Err(why) => {
            o.w(0);
            o.text(why);
        }
        Ok((target, l, acq)) => {
            o.w(1);
            o.tok(target);
            image_tokens(o, &l);
            o.w(acq.wire_code());
        }
    })
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use crate::reply::text;

    fn max_mismatch() -> Mismatch {
        Mismatch { x: u16::MAX, y: u16::MAX, got: u16::MAX, expected: u16::MAX }
    }

    fn compare(m: u32) -> fpgamap::glass::shot_compare::ShotCompare {
        fpgamap::glass::shot_compare::ShotCompare {
            matched: m,
            mismatched: m,
            key: m,
            complete: m == 0,
            shift_prev: m,
            shift_next: m,
            first: Some(max_mismatch()),
        }
    }

    #[test]
    fn short_texts() {
        assert_eq!(text(screen(3, "Menu", 19_200, 8_100)), "%SCREEN 3 Menu 4b00 1fa4\r\n");
        assert_eq!(text(screenshot_flash(0)), "SCREENSHOT flash IMAGE1.BMP\r\n");
        assert_eq!(text(abort_tail(b"FRAME ERR row 3")), "\r\nFRAME ERR row 3");
        let mut out = crate::Line::new();
        abort_tail(&[0xff, 0xfe]).write(&mut out);
        assert_eq!(out.as_bytes(), b"\r\n\xff\xfe");
        assert_eq!(
            text(wrong_image(
                "XW",
                ImageId { id: 0x30e1, map_rev: 4 },
                ImageId { id: 0xffff, map_rev: 0 }
            )),
            "ERR XW needs the fpga image 30e1 map_rev 4, read ffff map_rev 0\r\n"
        );
        assert_eq!(
            text(pix(12, &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 0xffff], true)),
            "%PIX c 1 1 2 3 4 5 6 7 8 9 a b c d e f ffff\r\n"
        );
        assert_eq!(
            text(pix(u32::MAX, &[0xffff; 16], false)),
            "%PIX -1 0 ffff ffff ffff ffff ffff ffff ffff ffff ffff ffff ffff ffff ffff ffff ffff ffff\r\n"
        ); // the host decoder: ` timeout` tail
    }

    #[test]
    fn shot_text_and_worst_case() {
        // a different count per field: two fields swapped in the record show
        let mut c = compare(5);
        (c.mismatched, c.key, c.shift_prev, c.shift_next) = (6, 7, 8, 9);
        c.first = None;
        assert_eq!(text(shot(&c)), "%SHOT 5 6 7 1 8 9 0 0 0 0 0\r\n");
        c.complete = true;
        c.first = Some(Mismatch { x: 3, y: 4, got: 0xf800, expected: 0x07e0 });
        assert_eq!(text(shot(&c)), "%SHOT 5 6 7 0 8 9 1 3 4 f800 7e0\r\n");
        text(shot(&compare(u32::MAX)));
    }

    #[test]
    fn xw_text_and_worst_case() {
        let m = u32::MAX;
        let mut r = XwReport {
            dset: 8,
            regs: (0x1234, 0xabcd),
            frames: 3,
            words: 57_600,
            bad_frames: 0,
            mismatched: 0,
            timeouts: 0,
            shift_prev: 0,
            shift_next: 0,
            upload_cycles: 99,
            dma: None,
            first: None,
        };
        assert_eq!(
            text(xw(&r)),
            "%XW 8 1234 abcd 3 e100 0 0 0 0 0 63 0 0 0 0 0 0 0 0 0 0 0 0 0 0\r\n"
        );
        // a different count per field
        (r.bad_frames, r.mismatched, r.timeouts, r.shift_prev, r.shift_next) = (1, 2, 3, 4, 5);
        assert_eq!(
            text(xw(&r)),
            "%XW 8 1234 abcd 3 e100 1 2 3 4 5 63 0 0 0 0 0 0 0 0 0 0 0 0 0 0\r\n"
        );
        r.dma = Some((
            2,
            XwPairs { count: 10, zero: 1, q_min: 5, q_max: 6, ticks_min: 7, ticks_max: 8 },
        ));
        r.first =
            Some(XwFirst { frame: 1, at: Mismatch { x: 2, y: 3, got: 0xaaaa, expected: 0xbbbb } });
        assert_eq!(
            text(xw(&r)),
            "%XW 8 1234 abcd 3 e100 1 2 3 4 5 63 1 2 a 1 5 6 7 8 1 1 2 3 aaaa bbbb\r\n"
        );
        let w = XwReport {
            dset: 15,
            regs: (m, m),
            frames: u8::MAX,
            words: m,
            bad_frames: m,
            mismatched: m,
            timeouts: m,
            shift_prev: m,
            shift_next: m,
            upload_cycles: m,
            dma: Some((
                m,
                XwPairs { count: m, zero: m, q_min: m, q_max: m, ticks_min: m, ticks_max: m },
            )),
            first: Some(XwFirst { frame: u8::MAX, at: max_mismatch() }),
        };
        text(xw(&w));
    }

    #[test]
    fn image_texts() {
        let img = || ImageLoaded {
            id: 0x30e1,
            map_rev: 4,
            build: Some(0xbeef),
            expect: ImageId { id: 0x30e1, map_rev: 4 },
            state: "match",
        };
        let l = img();
        assert_eq!(
            text(fpga(0x49, 1, &l, (0x1111, 0x2222), Some(0x0fff))),
            "%FPGA 49 1 30e1 4 1 beef 30e1 4 match 1111 2222 1 fff\r\n"
        );
        let f = ImageLoaded {
            id: 0xffff,
            map_rev: 0,
            build: None,
            expect: ImageId { id: 0x30e1, map_rev: 4 },
            state: "missing",
        };
        assert_eq!(
            text(fpga(0x49, 0, &f, (0, 0), None)),
            "%FPGA 49 0 ffff 0 0 0 30e1 4 missing 0 0 0 0\r\n"
        );
        assert_eq!(
            text(reload(Ok(("B", img(), ReloadAcq::Started)))),
            "%RELOAD 1 B 30e1 4 1 beef 30e1 4 match 0\r\n"
        );
        assert_eq!(
            text(reload(Ok(("A", img(), ReloadAcq::NoCal)))),
            "%RELOAD 1 A 30e1 4 1 beef 30e1 4 match 1\r\n"
        );
        assert_eq!(
            text(reload(Ok(("A", img(), ReloadAcq::Refused)))),
            "%RELOAD 1 A 30e1 4 1 beef 30e1 4 match 2\r\n"
        );
        assert_eq!(text(reload(Err("no trigger"))), "%RELOAD 0 a no trigger\r\n");
        assert_eq!(text(reload(Err("no image answers"))), "%RELOAD 0 10 no image answers\r\n");
    }
}
