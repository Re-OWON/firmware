//! The "SAVE <name> <note> ms <n> <tail>" CDC line of a finished or refused file save (CSV waveform, screenshot). The
//! values come from the files crate's `Outcome` (plain data); the `filereply` crate
//! (`filereply::file_reply`) maps it here.
use super::line;
use crate::ReplyText;
use core::fmt::Write as _;

/// `SAVE <name> <note> ms <ms> bytes <len>` (CSV: bytes written).
pub fn bytes<'a>(name: &'a str, note: &'a str, ms: u32, len: u32) -> impl ReplyText + 'a {
    line(move |out| {
        let _ = write!(out, "SAVE {name} {note} ms {ms} bytes {len}");
    })
}

/// `SAVE <name> <note> ms <ms>` (screenshot: nothing besides the note).
pub fn plain<'a>(name: &'a str, note: &'a str, ms: u32) -> impl ReplyText + 'a {
    line(move |out| {
        let _ = write!(out, "SAVE {name} {note} ms {ms}");
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reply::text;

    #[test]
    fn both_forms_pinned() {
        assert_eq!(
            text(bytes("WAVE3.CSV", "Saved", 1234, 98765)),
            "SAVE WAVE3.CSV Saved ms 1234 bytes 98765\r\n"
        );
        assert_eq!(text(plain("IMAGE3.BMP", "No drive", 0)), "SAVE IMAGE3.BMP No drive ms 0\r\n");
    }

    /// The SAVE lines recorded at 43f683f31 (files crate tests `*_save_reply_lines_recorded`, files still
    /// formatting), from the values those saves end with.
    #[test]
    fn recorded_lines() {
        assert_eq!(text(bytes("WAVE6.CSV", "Busy", 0, 0)), "SAVE WAVE6.CSV Busy ms 0 bytes 0\r\n");
        assert_eq!(
            text(bytes("WAVE2.CSV", "Saved", 30, 3434)),
            "SAVE WAVE2.CSV Saved ms 30 bytes 3434\r\n"
        );
        assert_eq!(
            text(bytes("WAVE1.CSV", "No data", 0, 0)),
            "SAVE WAVE1.CSV No data ms 0 bytes 0\r\n"
        );
        assert_eq!(
            text(bytes("WAVE8.CSV", "CH off", 0, 0)),
            "SAVE WAVE8.CSV CH off ms 0 bytes 0\r\n"
        );
        assert_eq!(
            text(bytes("WAVE1.CSV", "No drive", 20, 0)),
            "SAVE WAVE1.CSV No drive ms 20 bytes 0\r\n"
        );
        assert_eq!(text(plain("IMAGE7.BMP", "Saved", 490)), "SAVE IMAGE7.BMP Saved ms 490\r\n");
        assert_eq!(text(plain("IMAGE7.BMP", "Error", 490)), "SAVE IMAGE7.BMP Error ms 490\r\n");
        assert_eq!(text(plain("IMAGE3.BMP", "Busy", 3300)), "SAVE IMAGE3.BMP Busy ms 3300\r\n");
    }

    #[test]
    fn worst_case_fits() {
        text(plain("IMAGE8.BMP", "Exists", u32::MAX));
        text(bytes("WAVE8.CSV", "No data", u32::MAX, u32::MAX));
    }
}
