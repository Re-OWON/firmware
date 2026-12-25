#![no_std]
//! Debug / rescue console on the CDC ACM (USB serial) port: one ASCII command per line (CR or LF).
//! This crate only parses commands into `Action`s and formats reply lines (`Line`); the fw performs
//! them (`console_dispatch`, mcu/fw/src/console_cmd/mod.rs). Every command with its reply is one row
//! of the table in mcu/console/README.md, its grammar one row of mcu/console/src/parse/table.rs.
//! "TakeRunner" = the MCU's own analysis of a record (trace spans, measurements, FFT:
//! mcu/fpgamap/src/take_run/, mcu/fpgamap/src/take.rs). Without the feature `debug-cmds`
//! (mcu/console/Cargo.toml) only the rescue set parses.

use core::fmt::Write;

mod resetcause;

/// A console literal as a named static `LIT` (`&'static [u8]`). Its rodata section carries the
/// static's path, so the mcu/fw/memory.x cold block (`.rodata.*_7console5parse*`,
/// `.rodata.*_7console4args*`, `.rodata.*_7console5reply*`, `.rodata.*11console_cmd*`: use it in
/// those modules) places it in the cold flash zone; a plain literal is anonymous rodata
/// (`.rodata..Lanon.*`, no module in its name under fat LTO) and lands in the fast-flash hot zone.
/// The grammar runs once per received line, never per pass. A reply that is one fixed text is
/// `reply_lit(lit!(b".."))` (reply::*, fw console_cmd via `console::lit!`); `reply(&str)` is for
/// built text.
#[macro_export]
macro_rules! lit {
    ($s:literal) => {{
        static LIT: [u8; $s.len()] = *$s;
        &LIT as &'static [u8]
    }};
}
mod args;
mod command;
mod gate;
mod line;
pub mod loop_stat;
mod parse;
pub mod reply;

pub use args::{
    BusWriteTest, GenModCmd, S1wData, WRITE_DSET_MAX, WRITE_DSET_MIN, XW_MAX_FRAMES, XwMode,
};
pub use command::*;
pub use gate::{ReadBack, Refusal};
pub use line::*;
use parse::*;

/// The workspace version (mcu/Cargo.toml): the `ID?` reply, the `*IDN?` version field, About.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// `HANG`: the no-kick spin bound, ms (> the ~19 s FWDGT period; < the 35.8 s DWT wrap at 120 MHz: one u32 cycle span).
pub const HANG_MS: u32 = 25_000;

/// Smallest `SHADOW SPREAD` value (us): shorter than the slowest non-compute step the loop pass limits would break.
pub const TAKE_RUN_SPREAD_MIN_US: u32 = 3_000;

/// Room for the longest accepted line: `S1W <8 hex addr> <256 hex digits>` is 269 B (a 256-byte
/// SCPI program message `SCPI <msg>` is 261 B), 288 B leaves a margin. The buffer lives in main's
/// stack frame: S1W carries half a page per line.
const LINE_MAX: usize = 288;

/// Largest S1W payload (bytes per line, inside one 256-byte page).
pub const S1W_MAX: usize = 128;

/// RDUMP? page size (codes) and the last page of the deepest record (64K single, deep-depth).
pub const DUMP_PAGE: usize = 128;

pub const DUMP_PAGES_MAX: u32 = 65536 / DUMP_PAGE as u32 - 1;

/// SREAD? geometry (= drive_flash SECTOR_SIZE / CAPACITY, checked by a const assert in the fw):
/// 2048 sectors of 4096 B, 32 pages of 128 B.
pub const SREAD_SECTORS: u32 = 2048;

pub const SREAD_PAGE: usize = 128;

pub const SREAD_PAGES: u32 = 4096 / SREAD_PAGE as u32;

pub struct Console {
    line: [u8; LINE_MAX],
    len: usize,
    overflow: bool,
    /// The program message in `line` when the last byte ended a `SCPI <m>` line.
    message: Option<core::ops::Range<usize>>,
    /// The terminal was open at the last `link` call (DTR of the CDC port).
    open: bool,
}

impl Console {
    pub fn new() -> Self {
        Console { line: [0; LINE_MAX], len: 0, overflow: false, message: None, open: false }
    }

    /// Feed one received byte; a complete line returns the action.
    pub fn feed(&mut self, byte: u8) -> Action<'_> {
        self.message = None;
        if byte != b'\r' && byte != b'\n' {
            if self.len < LINE_MAX {
                self.line[self.len] = byte;
                self.len += 1;
            } else {
                self.overflow = true;
            }
            return Action::None;
        }
        let len = core::mem::replace(&mut self.len, 0);
        if core::mem::replace(&mut self.overflow, false) {
            return err_line_too_long();
        }
        let line = &self.line[..len];
        if line.is_empty() {
            return Action::None;
        }
        let action = parse_line(line);
        if let Action::Scpi(message) = &action {
            self.message = Some(len - message.len()..len);
        }
        action
    }

    /// The program message of the `Action::Scpi` line, for a query that waits after `feed`
    /// returned: None as soon as another byte is fed or a terminal opens.
    pub fn waiting_message(&self) -> Option<&[u8]> {
        self.message.clone().map(|m| &self.line[m])
    }
}

impl Default for Console {
    fn default() -> Self {
        Self::new()
    }
}

/// The `FFT?` reply: `FFT off`, or `FFT hz_per_div <Hz> start_hz <Hz> stop_hz <Hz> peak_hz <Hz|-> peak_db <dB|->` printed
/// by ui::fft_label::FftLabel::query, the same values the screen label and range text show.
/// `label` = `FftLabel::new(fft, AcqDerived::rate_milli_sps, shown_peak(..))` (no view = no peak).
pub fn fft_query_reply(label: Option<&ui::fft_label::FftLabel>) -> impl ReplyText + '_ {
    reply::line(move |out| {
        let _ = match label {
            Some(l) => l.query(out),
            None => out.write_str("FFT off"),
        };
    })
}

/// Most reads per `XR` command: 250000 reads at ~0.15 us take ~37.5 ms, longer than one main-loop
/// pass (the host sends
/// 4 commands for 10^6 reads).
pub const XR_MAX_READS: u32 = 250_000;

mod link;
#[cfg(all(test, feature = "debug-cmds"))]
mod tests;
#[cfg(test)]
mod tests_garbage;
#[cfg(all(test, not(feature = "debug-cmds")))]
mod tests_rescue;
#[cfg(test)]
mod tests_words;
