//! The SCPI instrument: IEEE 488.2 common commands through the scpi engine (mcu/scpi) and the
//! stock command tree on the instrument model (app::scpi_tree). Both transports (USBTMC tmc.rs, CDC console
//! `SCPI <msg>` lines) share one engine, so one error queue and one status byte. The handlers get a `Remote`
//! (the Instrument + safe borrows of the App and the message's fw `Facts`, built by scpi_sync) for each execute / resume;
//! scpi_apply runs the queued ops.
//! `:DATa:WAVe:SCReen:CHn?` suspends its message (one message at a time over both transports); main.rs
//! pass/usb_io.rs applies the changes so far (scpi_apply), ScreenWait takes the record and polls READY once per main-loop pass, then the owning
//! transport resumes the message (scpi_sync, then the read-out outcome into the model).

use scpi::Scpi;

pub use app::scpi_tree::{Facts, Instrument, Remote, SegFacts};

/// `*IDN?` serial field = the USB serial string (pass/boot.rs).
pub const SERIAL: &str = "0001";

/// `*IDN?` version field: `<console::VERSION>+<app build id>` (fw build.rs, TODO; About keeps VERSION: 8-char field),
/// so the replies of two app builds differ.
pub const APP_VERSION: &str = concat!("0.1+", env!("HDS_APP_BUILD"));
const _: () = assert!(starts_with(APP_VERSION.as_bytes(), console::VERSION.as_bytes()));

const fn starts_with(s: &[u8], p: &[u8]) -> bool {
    if s.len() <= p.len() || s[p.len()] != b'+' {
        return false;
    }
    let mut i = 0;
    while i < p.len() {
        if s[i] != p[i] {
            return false;
        }
        i += 1;
    }
    true
}

pub fn new() -> Instrument {
    Instrument::new(APP_VERSION, SERIAL)
}

pub fn engine() -> Scpi<Instrument> {
    Scpi::new(&app::scpi_tree::TREE)
}
