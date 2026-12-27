//! Console replies as formatters over plain values: the fw handlers in `fw/src/console_cmd/` read
//! the hardware / app state and hand plain values to these functions; the text is pinned by the
//! host tests in each file (exact bytes copied from the pre-change fw format strings, worst case <=
//! `LINE_CAP`). One file per command domain of the table in lib.rs; the generator replies have no
//! file of their own: `GEN?`, `GEN MOD` and `GEN TRIM` are in device.rs, `GEN` and `GENUI?` in
//! keys.rs.
//!
//! A text reply (`write!`) widens every small number to `u32` / `i32` first: each further integer
//! type it prints links its own `Display` code (i8 and i16 cost 174 and 228 B of flash). A record
//! takes the values as they are (`raw::words!`, `Rec::w`).
pub mod bus;
pub mod device;
pub mod fields;
pub mod flash;
pub mod held;
pub mod keys;
pub mod loop_stat;
pub mod names;
pub mod pages;
pub mod raw;
pub mod record;
pub mod refs;
pub mod save;
pub mod screen;
pub mod selfcal;
pub mod take_run;

#[cfg(test)]
pub(crate) extern crate std;

use crate::{Line, ReplyText};
use core::fmt::Write;

impl Line {
    /// Writes each byte as two lower-case hex digits (a dump line); `Err` when the line is cut.
    pub(crate) fn put_hex(&mut self, bytes: impl IntoIterator<Item = u8>) -> core::fmt::Result {
        bytes.into_iter().try_for_each(|b| write!(self, "{:02x}", u32::from(b)))
    }
}

/// The reply written by `f` and ended with the line end `\r\n` (the formatters write no line end
/// themselves); a write that does not fit leaves the line cut (`Line::is_cut`), as the handlers
/// always did.
pub(crate) fn line<'a>(f: impl FnOnce(&mut Line) + 'a) -> impl ReplyText + 'a {
    move |out: &mut Line| {
        f(out);
        let _ = out.write_str("\r\n");
    }
}

/// The reply written by `f` with no line end added: the abort tail of a cut dump (the
/// dump's own line end comes first, `screen::abort_tail`).
pub(crate) fn line_bare<'a>(f: impl FnOnce(&mut Line) + 'a) -> impl ReplyText + 'a {
    f
}

/// Test helper: the reply's text; fails when the line was cut or is longer than `LINE_CAP`.
#[cfg(test)]
pub(crate) fn text(r: impl ReplyText) -> std::string::String {
    let mut l = Line::new();
    l.say(r);
    assert!(!l.is_cut(), "reply cut");
    assert!(l.as_bytes().len() <= crate::LINE_CAP);
    std::string::String::from_utf8(l.as_bytes().to_vec()).unwrap()
}

/// Five console replies byte-equal to the ones the unit answered (two recorded console logs of a
/// restore; the log lines are stripped of their line end, the console sends `\r\n`).
#[cfg(test)]
mod recorded {
    use super::text;
    use super::{device, flash, keys, screen};
    use fpgamap::image::ImageId;

    #[test]
    fn five_replies_equal_the_recorded_bytes() {
        // log "CDC S1ID?   -> S1ID c84015"
        // the host decoder's selftest decodes it to the log line
        assert_eq!(text(flash::s1id(0xc84015)), "%S1ID c84015\r\n");
        // log "CDC S1CRC? 100000 bee79 -> S1CRC 6c3cb26c"
        assert_eq!(text(flash::s1crc(0x6c3cb26c)), "%S1CRC 6c3cb26c\r\n");
        // log "CDC BAT?    -> BAT mV 4315 raw 3604 vref 1462 (1460..1472) vdda 3361 ext 1"
        let b = device::Battery {
            mv: 4315,
            raw: 3604,
            vref: 1462,
            vref_min: 1460,
            vref_max: 1472,
            vdda_mv: 3361,
            external_power: true,
        };
        // the record is decoded back to that log line by the host decoder (selftest case)
        assert_eq!(text(device::battery(Ok(b))), "%BAT 1 10db e14 5b6 5b4 5c0 d21 1\r\n");
        // log "C GEN SIN 1000 2000 0 HZ -> GEN on band 0a8c ref 6767 gain 21693 phase 0000008637bd"
        let g = keys::GenOutcome::On {
            band_word: 0x0a8c,
            band_ref: 6767,
            gain: 21693,
            phase: 0x8637bd,
        };
        assert_eq!(
            text(keys::gen(g)),
            "GEN on band 0a8c ref 6767 gain 21693 phase 0000008637bd\r\n"
        );
        // log "CDC RELOAD -> RELOAD A id 53c3 map_rev 6 build 5d37 expect 53c3 6 match ACQ started"
        let l = screen::ImageLoaded {
            id: 0x53c3,
            map_rev: 6,
            build: Some(0x5d37),
            expect: ImageId { id: 0x53c3, map_rev: 6 },
            state: "match",
        };
        assert_eq!(
            text(screen::reload(Ok(("A", l, screen::ReloadAcq::Started)))),
            "%RELOAD 1 A 53c3 6 1 5d37 53c3 6 match 0\r\n"
        );
    }
}
