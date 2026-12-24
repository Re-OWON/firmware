//! The note line: one line of text at the top centre
//! of the screen (`BAND`), in every mode, in one of three tones (`Tone`): white information (3 s), a white hint (a refused
//! key or a limit, 5 s), a red failure (not saved, write error, Full, Busy, exists, No drive, USB host writing, battery
//! low, Self-cal fail; 5 s). The result of a long run (Self-cal) and
//! the boot notes of a failed start (settings, calibration record, FPGA clock) stay until the next key; any key clears it and still does its job. The fresh look frames the note box with a 1-px
//! LINE border so it reads as a box over the GEN preview. One slot (`Note`) owned by the fw main loop, drawn last by
//! every screen (`draw`).
//!
//! The texts are the fixed ones below only; a result with no text here stays where it was (the menu item
//! box, `menu::Menu::set_note`) and its method here returns false (the caller keeps the old path). A number touches its unit and the Ohm sign as the Greek capital omega (the faces carry it): "2.500Vpp at
//! 50Ω".

use crate::draw::outline;
use crate::draw::{Area, rect, text, text_width};
use crate::menu::Key;
use crate::selfcal_note::SelfCalNote;
use crate::{Code, Frame, WIDTH, palette};
use core::fmt::{self, Write};
use fpgamap::selfcal::Fail;

/// The note band (the rows of the note box around the 12-row `draw::text` cell, baseline `BASELINE`): inside the trace
/// area, covers the trigger-time marker while shown (accepted for 3 s). Rows 20..=34 = the LINE frame
/// rows 20 and 34 around the FACE_S glyph rows 22..=32 (one PANEL row of air on each side).
pub const BAND: Area = Area { x0: 0, x1: WIDTH as i32 - 1, y0: 20, y1: 34 };
pub(crate) const BASELINE: i32 = 30;
/// Longest note text. The longest text, "Upgrade armed: switch off and on to update",
/// is 42 characters, so the slot takes 44 (264 px, inside the trace area x 10..=311).
pub const MAX_CHARS: usize = 44;
/// Margin of the PANEL fill left and right of the text (the fresh frame takes its outer column).
pub(crate) const PAD: i32 = 4;
/// Time of an `Info` note.
pub const INFO_MS: u32 = 3000;
/// Time of a `Hint` or an `Error` note.
pub const ERROR_MS: u32 = 5000;

pub const UPGRADE_ARMED: &str = "Upgrade armed: switch off and on to update";
pub const BATTERY_LOW: &str = "Battery low - not saved";
pub const USB_HOST_WRITING: &str = "USB host writing - retry";

/// The gap between a number and its unit in the GEN limit notes: none.
pub(crate) const UNIT_GAP: &str = "";
/// The Ohm text of the GEN limit note (the Greek capital omega).
const OHM_TEXT: &str = "\u{3a9}";

/// Keys that belong to the scope screen only: on the DMM and GEN screens they show the scope-key note.
/// Save and System are not in the set (their overlays are).
pub const fn scope_key_refused(key: Key) -> bool {
    // one mask test on the key number (hot flash: the screens' key() call this)
    const MASK: u32 = 1 << Key::Ch1 as u32
        | 1 << Key::Ch2 as u32
        | 1 << Key::Chan as u32
        | 1 << Key::Hor as u32
        | 1 << Key::Cursor as u32;
    MASK >> key as u32 & 1 != 0
}

/// The tone of a note: its ink and its time. Red is kept for what failed; what the unit merely refused or clamped
/// (nothing lost, the user only has to do something else) is a white hint that stays as long as an error.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    /// White, 3 s: a done action (saved, recalled, Self-cal done, upgrade armed).
    Info,
    /// White, 5 s (`ERROR_MS`): a refused key or a limit (scope key on DMM/GEN, GEN limits, empty slot, no ARB file,
    /// no signal for the Trigger Center chord).
    Hint,
    /// Red, 5 s: a failure (data not saved, write error, Full, Busy, file exists, No drive, USB host writing, battery
    /// low, Self-cal fail).
    Error,
}

/// Why a start runs on the factory settings although the settings file should hold the saved ones.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SettingsFallback {
    /// The file holds no valid copy and was not made at this start.
    Damaged,
    /// The file is of another format than this build reads (an update): a planned reset.
    OtherVersion,
    /// The drive has no flash: nothing is kept.
    NoDrive,
    /// The drive is there but the settings file cannot be used (unsupported volume, foreign file, full, read error).
    NoStore,
}

/// How a file action ended: a save, an export, a data log, a Gen > Type ARB<n> load. The one type between the crate that
/// does it (files) and what shows it; the texts are here only: `Note::file_result` (note line), `word` (menu item box,
/// DMM note line, console `SAVE` line).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileResult {
    Saved,
    /// No free cluster or directory slot.
    Full,
    /// The name is taken by something that is never replaced (a directory, a read-only file, for a log any file).
    Exists,
    /// A read or write failed after the file was opened, or the directory could not be read.
    WriteError,
    /// The scope has no flash drive.
    NoDrive,
    /// The drive is there but holds no volume the scope can mount.
    NotUsable,
    /// Another save runs, or a PC held the drive too long.
    Busy,
    /// Nothing to load.
    NoFile,
    /// The file is no wave.
    BadFile,
    NoData,
    /// Decode export: no done event list or no entry in it.
    NoList,
    ChannelOff,
    /// The log ended because its file ran full (its rows are saved).
    LogFull,
    /// The log ended on a failed write: the file stays as it is.
    LogStopped,
    BadName,
}

impl FileResult {
    /// The short word. Host scripts read it in the `SAVE` line.
    #[inline(never)]
    pub fn word(self) -> &'static str {
        use crate::menu::slow_str;
        match self {
            FileResult::Saved => slow_str!("Saved"),
            FileResult::Full => slow_str!("Full"),
            FileResult::Exists => slow_str!("Exists"),
            FileResult::WriteError => slow_str!("Error"),
            FileResult::NoDrive => slow_str!("No drive"),
            FileResult::NotUsable => slow_str!("Drive not usable"),
            FileResult::Busy => slow_str!("Busy"),
            FileResult::NoFile => slow_str!("No file"),
            FileResult::BadFile => slow_str!("Bad file"),
            FileResult::NoData => slow_str!("No data"),
            FileResult::NoList => slow_str!("No list"),
            FileResult::ChannelOff => slow_str!("CH off"),
            FileResult::LogFull => slow_str!("Log full"),
            FileResult::LogStopped => slow_str!("Log stopped"),
            FileResult::BadName => slow_str!("Bad name"),
        }
    }
}

/// How the update file ended at this start: its FPGA part, or the whole file when the bootloader did not take it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FpgaUpdate {
    /// Right in the flash; only power-on loads it.
    Written,
    OtherApp,
    Damaged,
    BatteryLow,
    /// The image power-on loads is untouched.
    NotWritten,
    /// The image power-on loads is missing, since this start or an earlier one; the running FPGA is the last one. No key
    /// tries the write again without a switch-off, so the text names only what keeps the scope on.
    Broken,
    /// As `Broken`, but a power-off loses nothing: the start was a power-on, or no FPGA runs.
    Missing,
    /// An update was armed, but the drive holds no update file.
    NoFile,
    /// An update was armed, but the bootloader did not take the file; the old app runs.
    Refused,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Span {
    /// Tone's time (`INFO_MS` / `ERROR_MS`) or the next key.
    Timed,
    /// Until the next key (results of long runs).
    UntilKey,
}

/// The note slot: text, tone, time of showing, and the short result tag the console reads (`tag`, e.g. Self-cal "Done").
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Note {
    buf: [u8; MAX_CHARS],
    len: u8,
    shown: bool,
    tone: Tone,
    span: Span,
    since_ms: u32,
    tag: &'static str,
}

impl Default for Note {
    fn default() -> Self {
        Self::new()
    }
}

impl Write for Note {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let room = MAX_CHARS - self.len as usize;
        let n = s.len().min(room);
        self.buf[self.len as usize..self.len as usize + n].copy_from_slice(&s.as_bytes()[..n]);
        self.len += n as u8;
        if n < s.len() { Err(fmt::Error) } else { Ok(()) }
    }
}

impl Note {
    pub const fn new() -> Note {
        Note {
            buf: [0; MAX_CHARS],
            len: 0,
            shown: false,
            tone: Tone::Info,
            span: Span::Timed,
            since_ms: 0,
            tag: "",
        }
    }

    /// A note showing `text` in `tone` (the host render of what `SETUP3?` read back; the time of showing is not part of the picture).
    pub fn showing(text: &str, tone: Tone) -> Note {
        let mut n = Note::new();
        n.put(0, tone, Span::UntilKey, "", format_args!("{text}"));
        n
    }

    /// The text shown now; None = no note.
    pub fn text(&self) -> Option<&str> {
        self.shown.then(|| core::str::from_utf8(&self.buf[..self.len as usize]).unwrap_or(""))
    }

    pub fn tone(&self) -> Tone {
        self.tone
    }

    /// The short tag of the note, for the console (`selfcal_note::console_tag`, `NOTE?`).
    /// "" when no note is shown.
    pub fn tag(&self) -> &'static str {
        if self.shown { self.tag } else { "" }
    }

    #[inline(never)]
    fn put(
        &mut self,
        now_ms: u32,
        tone: Tone,
        span: Span,
        tag: &'static str,
        args: fmt::Arguments,
    ) {
        self.len = 0;
        // an overlong text keeps its first MAX_CHARS bytes
        let _ = fmt::write(self, args);
        (self.shown, self.tone, self.span, self.since_ms, self.tag) =
            (true, tone, span, now_ms, tag);
    }

    /// Any key: the note goes. True = a note was shown (the band needs a redraw).
    pub fn clear(&mut self) -> bool {
        core::mem::replace(&mut self.shown, false)
    }

    /// The time of a timed note has passed. True = it just went (the band needs a redraw).
    pub fn expire(&mut self, now_ms: u32) -> bool {
        let limit = match (self.span, self.tone) {
            (Span::UntilKey, _) => return false,
            (Span::Timed, Tone::Info) => INFO_MS,
            (Span::Timed, Tone::Hint | Tone::Error) => ERROR_MS,
        };
        self.shown && now_ms.wrapping_sub(self.since_ms) >= limit && self.clear()
    }

    // ---- Save > Setting: the slot is 0-based, shown 1-based ----

    #[inline(never)]
    pub fn setting_saved(&mut self, now_ms: u32, slot: usize) {
        self.put(now_ms, Tone::Info, Span::Timed, "", format_args!("Saved to S{}", slot + 1));
    }

    #[inline(never)]
    pub fn setting_recalled(&mut self, now_ms: u32, slot: usize) {
        self.put(now_ms, Tone::Info, Span::Timed, "", format_args!("Recalled S{}", slot + 1));
    }

    #[inline(never)]
    pub fn setting_empty(&mut self, now_ms: u32, slot: usize) {
        self.put(now_ms, Tone::Hint, Span::Timed, "", format_args!("S{} is empty", slot + 1));
    }

    // ---- File save ----

    /// The end of a file action on `name`: a file that was not saved is an `Error`, nothing to load a `Hint`. False = the
    /// result has no note text: the caller keeps its `word` in the item box.
    #[inline(never)]
    pub fn file_result(&mut self, now_ms: u32, result: FileResult, name: &str) -> bool {
        let tone = match result {
            FileResult::Saved => Tone::Info,
            FileResult::NoFile => Tone::Hint,
            _ => Tone::Error,
        };
        let (before, name, after) = match result {
            FileResult::Saved => ("Saved ", name, ""),
            FileResult::Exists => ("", name, " exists"),
            FileResult::BadFile => ("", name, ": bad file"),
            FileResult::Busy => ("Busy - retry", "", ""),
            FileResult::WriteError => ("Write error - not saved", "", ""),
            FileResult::Full | FileResult::NoDrive | FileResult::NotUsable | FileResult::NoFile => {
                (result.word(), "", "")
            }
            FileResult::NoData
            | FileResult::NoList
            | FileResult::ChannelOff
            | FileResult::LogFull
            | FileResult::LogStopped
            | FileResult::BadName => return false,
        };
        self.put(now_ms, tone, Span::Timed, "", format_args!("{before}{name}{after}"));
        true
    }

    #[inline(never)]
    pub fn battery_low(&mut self, now_ms: u32) {
        self.put(now_ms, Tone::Error, Span::Timed, "", format_args!("{BATTERY_LOW}"));
    }

    #[inline(never)]
    pub fn usb_host_writing(&mut self, now_ms: u32) {
        self.put(now_ms, Tone::Error, Span::Timed, "", format_args!("{USB_HOST_WRITING}"));
    }

    /// Boot: the stored Self-cal was measured on another FPGA build or fw arithmetic (settings::selfcal_check).
    #[inline(never)]
    pub fn selfcal_needed(&mut self, now_ms: u32) {
        self.put(now_ms, Tone::Hint, Span::Timed, "", format_args!("Self-cal needed"));
    }

    /// Boot: the calibration record in the internal flash is erased or damaged (`Cal::parse_master` refused it), so no
    /// acquisition starts; stays until the next key.
    #[inline(never)]
    pub fn cal_refused(&mut self, now_ms: u32) {
        self.put(
            now_ms,
            Tone::Error,
            Span::UntilKey,
            "",
            format_args!("Calibration record bad - no trace"),
        );
    }

    /// Boot: the settings of this start are the factory ones (`SettingsFallback`); stays until the next key. Tags for the
    /// console `NOTE?`: "Lost", "Format", "NoDrive", "NoStore".
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // boot only, cold
    pub fn settings_fallback(&mut self, now_ms: u32, why: SettingsFallback) {
        // indexed by the enum; the two drive notes share their tail
        const ROWS: [(&str, &str); 4] = [
            ("Lost", "Settings lost - factory settings loaded"),
            ("Format", "Settings format changed - factory settings"),
            ("NoDrive", "No drive - settings are not kept"),
            // the way out: System > System > Unsafe drive lets a PC check or format the drive
            ("NoStore", "Drive not usable: System > System > Unsafe"),
        ];
        let (tag, text) = ROWS[why as usize];
        // the format change is the planned reset after an update: a hint, the others failures
        let tone = if why == SettingsFallback::OtherVersion { Tone::Hint } else { Tone::Error };
        self.put(now_ms, tone, Span::UntilKey, tag, format_args!("{text}"));
    }

    /// Boot: SYSTEM/TABLE.BIN (the original firmware's copy of the calibration) differs from the calibration in this
    /// scope's flash or is missing; stays until the next key. The Restore item of System page 2 writes it again.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // boot only, cold
    pub fn table_changed(&mut self, now_ms: u32, missing: bool) {
        let what = if missing { "missing" } else { "changed" };
        self.put(
            now_ms,
            Tone::Hint,
            Span::UntilKey,
            "",
            format_args!("TABLE.BIN {what}: System 2/2 > Restore"),
        );
    }

    /// The end of System page 2 Restore: the file now equals the calibration (white, 3 s), else red, 5 s.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // one menu action, cold
    pub fn table_restored(&mut self, now_ms: u32, ok: bool) {
        if ok {
            self.put(now_ms, Tone::Info, Span::Timed, "", format_args!("TABLE.BIN restored"));
        } else {
            self.put(now_ms, Tone::Error, Span::Timed, "", format_args!("TABLE.BIN not restored"));
        }
    }

    // ---- Self-cal: plain words, stays until the next key ----

    /// The end of a Self-cal in plain words. False = nothing to show: no end, or a result that no
    /// store keeps.
    #[inline(never)]
    pub fn selfcal_result(&mut self, now_ms: u32, end: SelfCalNote) -> bool {
        let (text, tone) = match end {
            SelfCalNote::Done => ("Done", Tone::Info),
            SelfCalNote::Failed(Fail::Signal | Fail::Clipped) => {
                ("Inputs not idle - disconnect them", Tone::Error)
            }
            SelfCalNote::Failed(Fail::Range) => ("Offset out of range", Tone::Error),
            SelfCalNote::Failed(Fail::NoConverge) => ("Did not converge", Tone::Error),
            SelfCalNote::Failed(Fail::NoData)
            | SelfCalNote::NoCalibration
            | SelfCalNote::NoAcquisition => ("No acquisition - retry", Tone::Error),
            SelfCalNote::Cancelled => ("Cancelled", Tone::Info),
            SelfCalNote::Running | SelfCalNote::Unsaved => return false,
        };
        self.put(now_ms, tone, Span::UntilKey, end.tag(), format_args!("{text}"));
        true
    }

    // ---- sleep-current test (console SLEEPTEST) ----

    /// The sleep-current test line (stays until the next key): "2/6 ADC SLEEP 60s" with the seconds left, or the bare end
    /// text ("SLEEPTEST DONE", "SLEEPTEST ABORTED") with `left_s` 0.
    #[inline(never)]
    pub fn sleeptest(&mut self, now_ms: u32, text: &str, left_s: u32) {
        match left_s {
            0 => self.put(now_ms, Tone::Info, Span::UntilKey, "", format_args!("{text}")),
            s => self.put(now_ms, Tone::Info, Span::UntilKey, "", format_args!("{text} {s}s")),
        }
    }

    // ---- GEN limit ----

    /// An amplitude step refused by the limit (a `Hint`, as every GEN limit note): "Max 2.500Vpp at 50Ω".
    /// `ohm` None = High Z (same pattern).
    #[inline(never)]
    pub fn gen_limit(&mut self, now_ms: u32, max_mv: i64, ohm: Option<u16>) {
        let (v, mv) = (max_mv / 1000, max_mv % 1000);
        match ohm {
            Some(o) => {
                let o = u32::from(o);
                self.put(
                    now_ms,
                    Tone::Hint,
                    Span::Timed,
                    "",
                    format_args!("Max {v}.{mv:03}{UNIT_GAP}Vpp at {o}{UNIT_GAP}{OHM_TEXT}"),
                );
            }
            None => self.put(
                now_ms,
                Tone::Hint,
                Span::Timed,
                "",
                format_args!("Max {v}.{mv:03}{UNIT_GAP}Vpp at High Z"),
            ),
        }
    }

    /// An Offset step refused by the level limit: "Max offset 1.250V at this amplitude".
    /// `max_mv` = the largest offset magnitude the amplitude leaves, in mV.
    #[inline(never)]
    pub fn gen_offset_limit(&mut self, now_ms: u32, max_mv: i64) {
        let (v, mv) = (max_mv / 1000, max_mv % 1000);
        self.put(
            now_ms,
            Tone::Hint,
            Span::Timed,
            "",
            format_args!("Max offset {v}.{mv:03}{UNIT_GAP}V at this amplitude"),
        );
    }

    /// A Freq/Period step clamped at the shape's top frequency: "Max 25.000MHz for Sine".
    /// `max_uhz` = the shape's highest frequency in uHz (all shapes are >= 1 MHz), `shape` = its name.
    #[inline(never)]
    pub fn gen_freq_max(&mut self, now_ms: u32, max_uhz: u64, shape: &str) {
        let (mhz, khz) = (max_uhz / 1_000_000_000_000, max_uhz % 1_000_000_000_000 / 1_000_000_000);
        self.put(
            now_ms,
            Tone::Hint,
            Span::Timed,
            "",
            format_args!("Max {mhz}.{khz:03}{UNIT_GAP}MHz for {shape}"),
        );
    }

    /// A Freq/Period step clamped at the lowest frequency: "Min 0.1Hz".
    #[inline(never)]
    pub fn gen_freq_min(&mut self, now_ms: u32) {
        self.put(now_ms, Tone::Hint, Span::Timed, "", format_args!("Min 0.1{UNIT_GAP}Hz"));
    }

    /// A scope key (`scope_key_refused`: CH1, CH2, CH1/2, HOR, Cursor) on the DMM / GEN screen: a white `Hint`, 5 s, one
    /// text for every such key, "Scope key - Mode to the scope" (what was refused - what to do, as "Busy - retry";
    /// replaced the second "CH1/2: scope key - .." text).
    #[inline(never)]
    pub fn scope_key(&mut self, now_ms: u32, key: Key) {
        debug_assert!(scope_key_refused(key), "{key:?} is no scope key");
        // slow_str: the bytes stay out of the hot.rodata_fast (fw margin, worker B: a plain literal cost 48 B hot).
        let text = crate::menu::slow_str!("Scope key - Mode to the scope");
        self.put(now_ms, Tone::Hint, Span::Timed, "", format_args!("{text}"));
    }

    /// The Up+Down Trigger Center chord with the source off / nothing running: a white `Hint` "No signal" (the menu item
    /// keeps its item-box note). Tag "NoSig" for the console `NOTE?`.
    #[inline(never)]
    pub fn no_signal(&mut self, now_ms: u32) {
        let text = crate::menu::slow_str!("No signal");
        self.put(now_ms, Tone::Hint, Span::Timed, "NoSig", format_args!("{text}"));
    }

    /// A setting changed on a held record (STOP or a finished Single): the chrome keeps the held record's Setup, the
    /// change waits for RUN. A white `Hint`, no tag.
    #[inline(never)]
    pub fn stopped_applies_at_run(&mut self, now_ms: u32) {
        let text = crate::menu::slow_str!("Stopped: applies at Run");
        self.put(now_ms, Tone::Hint, Span::Timed, "", format_args!("{text}"));
    }

    // ---- FPGA clock (fw pass/image.rs `lock_poll`) ----

    /// The image was loaded again after a lost PLL lock: red, until the next key (the user may not have been looking).
    /// The settings are back, only the generator output stays off after a load, so the text says so when it was on.
    #[inline(never)]
    pub fn fpga_restarted(&mut self, now_ms: u32, generator_was_on: bool) {
        let text = crate::menu::slow_str!("FPGA clock fault: restarted, generator off");
        let len = if generator_was_on { text.len() } else { text.len() - ", generator off".len() };
        self.put(now_ms, Tone::Error, Span::UntilKey, "", format_args!("{}", &text[..len]));
    }

    /// A PLL lost its lock again, or the reload did not start: nothing more is tried.
    #[inline(never)]
    pub fn fpga_clock_fault(&mut self, now_ms: u32) {
        let text = crate::menu::slow_str!("FPGA clock fault: switch off and on");
        self.put(now_ms, Tone::Error, Span::UntilKey, "", format_args!("{text}"));
    }

    // ---- Upgrade ----

    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))]
    pub fn fpga_update(&mut self, now_ms: u32, end: FpgaUpdate) {
        let text = match end {
            FpgaUpdate::Written => crate::menu::slow_str!("FPGA updated: switch off and on"),
            FpgaUpdate::OtherApp => {
                crate::menu::slow_str!("Update file: FPGA image of another app")
            }
            FpgaUpdate::Damaged => crate::menu::slow_str!("Update file damaged: copy it again"),
            FpgaUpdate::BatteryLow => {
                crate::menu::slow_str!("FPGA update waits: charge, switch off and on")
            }
            FpgaUpdate::NotWritten => crate::menu::slow_str!("FPGA update failed: old image kept"),
            FpgaUpdate::Broken => crate::menu::slow_str!("FPGA image missing: charge, press Power"),
            FpgaUpdate::Missing => {
                crate::menu::slow_str!("No FPGA image: charge, switch off and on")
            }
            FpgaUpdate::NoFile => crate::menu::slow_str!("No update: no REOWON.UPP on the drive"),
            FpgaUpdate::Refused => crate::menu::slow_str!("Update refused: file wrong or damaged"),
        };
        let tone = if end == FpgaUpdate::Written { Tone::Info } else { Tone::Error };
        self.put(now_ms, tone, Span::UntilKey, "", format_args!("{text}"));
    }

    #[inline(never)]
    pub fn upgrade_armed(&mut self, now_ms: u32) {
        self.put(now_ms, Tone::Info, Span::Timed, "", format_args!("{UPGRADE_ARMED}"));
    }

    /// The band rectangle the shown text, its PANEL margin and (fresh) its LINE frame fill (the whole picture of the note);
    /// None = no note.
    pub fn area(&self) -> Option<Area> {
        let s = self.text()?;
        let w = (text_width(s) + 2 * PAD + 1) & !1; // even: the note stays centred on the 320-px row
        let x0 = (WIDTH as i32 - w) / 2;
        Some(Area { x0, x1: x0 + w - 1, y0: BAND.y0, y1: BAND.y1 })
    }

    /// Draw the note (last in the screen's draw: it covers what is under it). Nothing when none is shown.
    pub fn draw(&self, f: &mut Frame) {
        let (Some(s), Some(a)) = (self.text(), self.area()) else { return };
        rect(f, a, palette::PANEL);
        {
            use crate::carbon::LINE;
            outline(f, a, LINE);
        }
        let c = match self.tone {
            Tone::Info | Tone::Hint => Code::WHITE,
            Tone::Error => palette::RED,
        };
        text(f, s, a.x0 + PAD, BASELINE, c);
    }
}
