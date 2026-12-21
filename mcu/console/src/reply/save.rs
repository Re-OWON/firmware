//! The "SAVE <name> <note> ms <n> <tail>" CDC line of a finished or refused file save (CSV waveform, screenshot). The
//! values come from the files crate's `Outcome` (plain data); the fw maps it here (fw `file_reply`).
use super::line;
use crate::Action;
use core::fmt::Write as _;

/// `SAVE <name> <note> ms <ms> bytes <len>` (CSV: bytes written).
pub fn bytes(name: &str, note: &str, ms: u32, len: u32) -> Action {
    line(|out| {
        let _ = write!(out, "SAVE {} {} ms {} bytes {}", name, note, ms, len);
    })
}

/// `SAVE <name> <note> ms <ms> ready0 <seen>/<missed>` (screenshot: read-out READY0 seen / missed counts).
pub fn ready0(name: &str, note: &str, ms: u32, seen: u16, missed: u16) -> Action {
    line(|out| {
        let _ = write!(out, "SAVE {} {} ms {} ready0 {}/{}", name, note, ms, u32::from(seen), u32::from(missed));
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reply::text;

    #[test]
    fn both_forms_pinned() {
        assert_eq!(text(bytes("WAVE3.CSV", "Saved", 1234, 98765)), "SAVE WAVE3.CSV Saved ms 1234 bytes 98765\r\n");
        assert_eq!(text(ready0("IMAGE3.BMP", "No drive", 0, 2, 1)), "SAVE IMAGE3.BMP No drive ms 0 ready0 2/1\r\n");
    }

    /// The SAVE lines recorded at 43f683f31 (files crate tests `*_save_reply_lines_recorded`, files still
    /// formatting), from the values those saves end with.
    #[test]
    fn recorded_lines() {
        assert_eq!(text(bytes("WAVE6.CSV", "Busy", 0, 0)), "SAVE WAVE6.CSV Busy ms 0 bytes 0\r\n");
        assert_eq!(text(bytes("WAVE2.CSV", "Saved", 30, 3434)), "SAVE WAVE2.CSV Saved ms 30 bytes 3434\r\n");
        assert_eq!(text(bytes("WAVE1.CSV", "No data", 0, 0)), "SAVE WAVE1.CSV No data ms 0 bytes 0\r\n");
        assert_eq!(text(bytes("WAVE8.CSV", "CH off", 0, 0)), "SAVE WAVE8.CSV CH off ms 0 bytes 0\r\n");
        assert_eq!(text(bytes("WAVE1.CSV", "No drive", 20, 0)), "SAVE WAVE1.CSV No drive ms 20 bytes 0\r\n");
        assert_eq!(text(ready0("IMAGE7.BMP", "Saved", 490, 75, 0)), "SAVE IMAGE7.BMP Saved ms 490 ready0 75/0\r\n");
        assert_eq!(text(ready0("IMAGE7.BMP", "Error", 490, 0, 75)), "SAVE IMAGE7.BMP Error ms 490 ready0 0/75\r\n");
        assert_eq!(text(ready0("IMAGE3.BMP", "Busy", 3300, 2, 0)), "SAVE IMAGE3.BMP Busy ms 3300 ready0 2/0\r\n");
    }

    #[test]
    fn worst_case_fits() {
        text(ready0("IMAGE8.BMP", "Exists", u32::MAX, u16::MAX, u16::MAX));
        text(bytes("WAVE8.CSV", "No data", u32::MAX, u32::MAX));
    }
}
