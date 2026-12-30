//! The SCPI instrument: IEEE 488.2 common commands and the command set of the original firmware
//! (app::scpi_tree) through the scpi engine (mcu/scpi). Both transports (USBTMC tmc.rs, CDC console
//! SCPI lines) share one engine: one error queue, one status byte. The handlers get a `Remote`
//! (safe borrows of the App and the message's fw `Facts`, read on demand: remote_facts) per
//! execute / resume; apply_ops runs the queued ops. `:DATa:WAVe:SCReen:CHn?` suspends its message
//! (one at a time over both transports); the main loop (pass/usb_io.rs) applies the changes so
//! far (apply_ops), ScreenWait takes the record and polls READY once per main-loop pass, then the
//! owning transport resumes the message (remote_facts).

use scpi::Scpi;

pub use app::scpi_tree::{Facts, Instrument, Remote, SegFacts};

mod cold;
pub use cold::{display, model, serial};

/// The serial number in the identity area at `scope_core::fe::MASTER_ADDR`: ASCII digits, then
/// zeros up to the next field. The original firmware prints it as a C string.
const SERIAL_FIELD: core::ops::Range<usize> = 0x28..0x3C;

/// The serial of a scope whose field is erased or damaged: IEEE 488.2 names "0" for a `*IDN?` field
/// that is not available.
const SERIAL_UNKNOWN: &str = "0";

/// `*IDN?` version field: `<console::VERSION>+<app build id>` (the build id comes from fw build.rs;
/// About keeps VERSION: 8-char field), so the replies of two app builds differ. One source for the
/// version: `console::VERSION`.
pub const APP_VERSION: &str = match core::str::from_utf8(&JOINED) {
    Ok(text) => text,
    Err(_) => panic!("APP_VERSION is not UTF-8"),
};
const BUILD: &str = env!("HDS_APP_BUILD");
const JOINED: [u8; console::VERSION.len() + 1 + BUILD.len()] = {
    let mut out = [b'+'; console::VERSION.len() + 1 + BUILD.len()];
    let (version, build) = (console::VERSION.as_bytes(), BUILD.as_bytes());
    let mut i = 0;
    while i < version.len() {
        out[i] = version[i];
        i += 1;
    }
    i = 0;
    while i < build.len() {
        out[version.len() + 1 + i] = build[i];
        i += 1;
    }
    out
};

pub fn new(serial: &'static str) -> Instrument {
    Instrument::new(APP_VERSION, model(), serial)
}

pub fn engine() -> Scpi<Instrument> {
    Scpi::new(&app::scpi_tree::TREE)
}

#[cfg(test)]
mod tests {
    use super::cold::serial_in;
    use super::*;
    use settings::calib::LEN;

    /// An identity area whose serial field starts with `text`; the next field follows it.
    fn area(text: &[u8]) -> [u8; LEN] {
        let mut area = [0; LEN];
        area[SERIAL_FIELD.start..][..text.len()].copy_from_slice(text);
        area[SERIAL_FIELD.end..][..4].copy_from_slice(b"NEXT");
        area
    }

    #[test]
    fn a_serial_ends_at_its_first_zero() {
        assert_eq!(serial_in(&area(b"12345678")), "12345678");
        assert_eq!(serial_in(&area(b"AB12\x0099")), "AB12");
    }

    #[test]
    fn the_longest_serial_leaves_one_zero_in_its_field() {
        assert_eq!(serial_in(&area(b"1234567890123456789")), "1234567890123456789");
        assert_eq!(serial_in(&area(b"12345678901234567890")), SERIAL_UNKNOWN, "no end");
    }

    #[test]
    fn an_erased_or_empty_serial_field_reads_as_unknown() {
        assert_eq!(serial_in(&[0xFF; LEN]), SERIAL_UNKNOWN);
        assert_eq!(serial_in(&[0; LEN]), SERIAL_UNKNOWN);
    }

    #[test]
    fn a_serial_with_another_character_than_digits_and_letters_reads_as_unknown() {
        for text in [&b"1234\xFF678"[..], b"1234\n678", b"1234,678", b"1234 678", b"\xC3\xA9123"] {
            assert_eq!(serial_in(&area(text)), SERIAL_UNKNOWN, "{text:?}");
        }
    }

    #[test]
    fn the_idn_version_is_the_console_version_plus_the_build_id() {
        assert_eq!(APP_VERSION, format!("{}+{}", console::VERSION, env!("HDS_APP_BUILD")));
    }
}
