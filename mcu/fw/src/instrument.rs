//! The SCPI instrument: IEEE 488.2 common commands and the command set of the original firmware
//! (app::scpi_tree) through the scpi engine (mcu/scpi). Both transports (USBTMC tmc.rs, CDC console
//! `SCPI <msg>`) share one engine: one error queue, one status byte. The handlers get a `Remote`
//! (safe borrows of the App and the message's fw `Facts`, read on demand: remote_facts) per
//! execute / resume; apply_ops runs the queued ops.
//! `:DATa:WAVe:SCReen:CHn?` suspends its message (one at a time over both transports); main.rs
//! pass/usb_io.rs applies the changes so far (apply_ops), ScreenWait takes the record and polls
//! READY once per main-loop pass, then the owning transport resumes the message (remote_facts).

use scpi::Scpi;

pub use app::scpi_tree::{Facts, Instrument, Remote, SegFacts};

/// `*IDN?` serial field = the USB serial string (pass/boot.rs).
pub const SERIAL: &str = "0001";

/// `*IDN?` version field: `<console::VERSION>+<app build id>` (fw build.rs, TODO; About keeps
/// VERSION: 8-char field), so the replies of two app builds differ. One source for the version:
/// `console::VERSION`.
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

pub fn new() -> Instrument {
    Instrument::new(APP_VERSION, SERIAL)
}

pub fn engine() -> Scpi<Instrument> {
    Scpi::new(&app::scpi_tree::TREE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_idn_version_is_the_console_version_plus_the_build_id() {
        assert_eq!(APP_VERSION, format!("{}+{}", console::VERSION, env!("HDS_APP_BUILD")));
    }
}
