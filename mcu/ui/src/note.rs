//! The note line: one line of text at the top centre
//! of the screen (`BAND`), in every mode, in one of three tones (`Tone`): white information (3 s),
//! a white hint (a refused key or a limit, 5 s), a red failure (not saved, write error, Full, Busy,
//! exists, No drive, USB host writing, battery low, Self-cal fail; 5 s). The result of a long run
//! (Self-cal) and the boot notes of a failed start (settings, calibration record, FPGA clock) stay
//! until the next key; any key clears it and still does its job. The fresh look frames the note box
//! with a 1-px LINE border so it reads as a box over the GEN preview. One slot (`Note`) owned by
//! the fw main loop, drawn last by every screen (`draw`).
//!
//! `Message` lists what the line can say, `Note::show` shows it; a result with no text here stays
//! where it was (the menu item box, `menu::Menu::set_note`) and `show` returns false. A number
//! touches its unit and the Ohm sign as the Greek capital omega (the faces carry it): "2.500Vpp at
//! 50Ω".

use crate::draw::outline;
use crate::draw::{Area, rect, text, text_width};
use crate::gen_screen::GenNote;
use crate::menu::Key;
use crate::menu::slow_str;
use crate::selfcal_note::SelfCalNote;
use crate::{Code, Frame, WIDTH, carbon};
use core::fmt::{self, Write};
use scope_core::selfcal::Fail;
use scope_core::user::QualifierRefused;

/// The note band (the rows of the note box around the 12-row `draw::text` cell, baseline
/// `BASELINE`): inside the trace area, covers the trigger-time marker while shown (`INFO_MS` /
/// `ERROR_MS`). Rows 20..=34 = the LINE frame rows 20 and 34 around the FACE_S glyph rows 22..=32
/// (one PANEL row of air on each side).
pub const BAND: Area = Area { x0: 0, x1: WIDTH as i32 - 1, y0: 20, y1: 34 };
pub(crate) const BASELINE: i32 = 30;
/// Longest note text in bytes: 44 FACE_S characters are 264 px, inside the trace area x 10..=311.
/// A longer fixed text does not compile (`note_text!`, `fits_the_slot`).
pub const MAX_CHARS: usize = 44;

/// True for a text the slot shows whole; `Note::write_str` cuts a longer one.
const fn fits_the_slot(text: &str) -> bool {
    text.len() <= MAX_CHARS
}

/// `slow_str!` of a whole note text: one the slot would cut is a build error.
macro_rules! note_text {
    ($s:literal) => {{
        const _: () = assert!(fits_the_slot($s));
        slow_str!($s)
    }};
}

// below the macro, which it uses
mod cold;
/// Margin of the PANEL fill left and right of the text (the fresh frame takes its outer column).
pub(crate) const PAD: i32 = 4;
/// Time of an `Info` note.
pub const INFO_MS: u32 = 3000;
/// Time of a `Hint` or an `Error` note.
pub const ERROR_MS: u32 = 5000;

pub const UPGRADE_ARMED: &str = "Upgrade armed: switch off and on to update";
pub const BATTERY_LOW: &str = "Battery low - not saved";
pub const USB_HOST_WRITING: &str = "USB host writing - retry";
const _: () = assert!(
    fits_the_slot(UPGRADE_ARMED) && fits_the_slot(BATTERY_LOW) && fits_the_slot(USB_HOST_WRITING)
);
// `BodeRefused::Generator` shows the text of the GEN screen.
const _: () = {
    let mut i = 0;
    while i < GenNote::ALL.len() {
        assert!(fits_the_slot(GenNote::ALL[i].text()));
        i += 1;
    }
};

/// The gap between a number and its unit in the GEN limit notes: none.
pub(crate) const UNIT_GAP: &str = "";
/// The Ohm text of the GEN limit note (the Greek capital omega).
const OHM_TEXT: &str = "\u{3a9}";

/// Keys that belong to the scope screen only: on the DMM and GEN screens they show the scope-key
/// note. Save and System are not in the set (their overlays are).
pub const fn scope_key_refused(key: Key) -> bool {
    // every key number has a bit in the mask
    const _: () = {
        let mut i = 0;
        while i < Key::ALL.len() {
            assert!((Key::ALL[i] as u32) < u32::BITS);
            i += 1;
        }
    };
    // one mask test on the key number (hot flash: the screens' key() call this)
    const MASK: u32 = 1 << Key::Ch1 as u32
        | 1 << Key::Ch2 as u32
        | 1 << Key::Chan as u32
        | 1 << Key::Hor as u32
        | 1 << Key::Cursor as u32;
    MASK >> key as u32 & 1 != 0
}

/// The tone of a note: its ink and its time. Red is kept for what failed; what the unit merely
/// refused or clamped (nothing lost, the user only has to do something else) is a white hint that
/// stays as long as an error.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    /// White, 3 s: a done action (saved, recalled, Self-cal done, upgrade armed).
    Info,
    /// White, 5 s (`ERROR_MS`): a refused key or a limit (scope key on DMM/GEN, GEN limits, empty
    /// slot, no ARB file, no signal for the Trigger Center chord).
    Hint,
    /// Red, 5 s: a failure (data not saved, write error, Full, Busy, file exists, No drive, USB
    /// host writing, battery low, Self-cal fail).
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
    /// The drive is there but the settings file cannot be used (unsupported volume, foreign file,
    /// full, read error).
    NoStore,
}

pub use scope_core::file_result::FileResult;

/// How the update file ended at this start: its FPGA part, or the whole file when the bootloader
/// did not take it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FpgaUpdate {
    /// Right in the flash; only power-on loads it.
    Written,
    OtherApp,
    Damaged,
    BatteryLow,
    /// The image power-on loads is untouched.
    NotWritten,
    /// The image power-on loads is missing, since this start or an earlier one; the running FPGA is
    /// the last one. No key tries the write again without a switch-off, so the text names only what
    /// keeps the scope on.
    Broken,
    /// As `Broken`, but a power-off loses nothing: a power-on found it missing, or no FPGA runs.
    Missing,
    /// An update was armed, but the drive holds no update file.
    NoFile,
    /// An update was armed, but the bootloader did not take the file; the old app runs.
    Refused,
}

/// Why the frequency sweep (Measure > Bode) did not start or ended early.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BodeRefused {
    /// Stop is not above Start.
    Range,
    /// The generator write failed; the GEN screen shows the same text.
    Generator(GenNote),
}

impl SettingsFallback {
    /// The console tag (`NOTE?`) and the text.
    fn line(self) -> (&'static str, &'static str) {
        match self {
            Self::Damaged => ("Lost", note_text!("Settings lost - factory settings loaded")),
            Self::OtherVersion => {
                ("Format", note_text!("Settings format changed - factory settings"))
            }
            Self::NoDrive => ("NoDrive", note_text!("No drive - settings are not kept")),
            // the way out: System > System > Unsafe drive lets a PC check or format the drive
            Self::NoStore => ("NoStore", note_text!("Drive not usable: System > System > Unsafe")),
        }
    }
}

impl FpgaUpdate {
    fn text(self) -> &'static str {
        match self {
            Self::Written => note_text!("FPGA updated: switch off and on"),
            Self::OtherApp => note_text!("Update file: FPGA image of another app"),
            Self::Damaged => note_text!("Update file damaged: copy it again"),
            Self::BatteryLow => note_text!("FPGA update waits: charge, switch off and on"),
            Self::NotWritten => note_text!("FPGA update failed: old image kept"),
            Self::Broken => note_text!("FPGA image missing: charge, press Power"),
            Self::Missing => note_text!("No FPGA image: charge, switch off and on"),
            Self::NoFile => note_text!("No update: no REOWON.UPP on the drive"),
            Self::Refused => note_text!("Update refused: file wrong or damaged"),
        }
    }
}

/// What the note line can say.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Message<'a> {
    /// Save > Setting: the slot is 0-based, shown 1-based.
    SettingSaved(usize),
    SettingRecalled(usize),
    SettingEmpty(usize),
    /// Factory Setting: the defaults run, the write that erases S1..S8 failed and is not tried
    /// again.
    SettingsNotErased,
    /// The end of a file action on the named file. `Note::show` is false for a result with no text:
    /// the caller keeps its `word` in the item box.
    File(FileResult, &'a str),
    BatteryLow,
    UsbHostWriting,
    /// Boot: the stored Self-cal was measured on another FPGA build or fw arithmetic
    /// (settings::selfcal_check).
    SelfCalNeeded,
    /// Boot: the calibration record in the internal flash is erased or damaged (`Cal::parse_master`
    /// refused it), so no acquisition starts.
    CalibrationBad,
    /// A start was refused: the FPGA does not answer with the image of this firmware.
    FpgaImageBad,
    /// Boot: the settings of this start are the factory ones.
    Settings(SettingsFallback),
    /// Boot: SYSTEM/TABLE.BIN (the original firmware's copy of the calibration) differs from the
    /// calibration in this scope's flash. The Restore item of System page 2 writes it again.
    TableChanged,
    /// Boot: the drive has no SYSTEM/TABLE.BIN.
    TableMissing,
    /// The end of System page 2 Restore: true = the file now equals the calibration.
    TableRestored(bool),
    /// The end of a Self-cal in plain words. `Note::show` is false while it runs.
    SelfCal(SelfCalNote),
    /// An amplitude step refused by the limit; `ohm` None = High Z.
    GenLimit {
        max_mv: u32,
        ohm: Option<u16>,
    },
    /// An Offset step refused by the level limit: the largest offset magnitude the amplitude
    /// leaves.
    GenOffsetLimit {
        max_mv: u32,
    },
    /// An Up / Down step that did not move at the field's limit (High, Low, the smallest
    /// Amplitude, the modulation rows ...).
    GenEdge,
    /// A Freq/Period step clamped at the top frequency of the shape of this name (all are >= 1
    /// MHz).
    GenFreqMax {
        max_uhz: u64,
        shape: &'a str,
    },
    /// A Freq/Period step clamped at the lowest frequency.
    GenFreqMin,
    /// A scope key (`scope_key_refused`) on the DMM / GEN screen: one text for every such key, what
    /// was refused - what to do.
    ScopeKey(Key),
    /// Trigger Center (the menu item and the Up+Down chord) with the source off, nothing running or
    /// no record of it.
    NoSignal,
    /// TRIG > Qualifier stays or went Off.
    Qualifier(QualifierRefused),
    /// A setting changed on a held record (STOP or a finished Single): the chrome keeps the held
    /// record's Setup, the change waits for RUN.
    AppliesAtRun,
    /// The image was loaded again after a lost PLL lock (the user may not have been looking). The
    /// settings are back, only the generator output stays off after a load, so the text says so
    /// when it was on.
    FpgaRestarted {
        generator_was_on: bool,
    },
    /// A PLL lost its lock again, or the reload did not start: nothing more is tried.
    FpgaClockFault,
    FpgaUpdate(FpgaUpdate),
    /// Measure > Bode did not start, or ended before its last point.
    Bode(BodeRefused),
    UpgradeArmed,
}

impl Message<'_> {
    /// Ink and time. None = there is no text for it.
    fn tone(&self) -> Option<(Tone, Span)> {
        Some(match *self {
            Message::SettingSaved(_)
            | Message::SettingRecalled(_)
            | Message::File(FileResult::Saved, _)
            | Message::TableRestored(true)
            | Message::UpgradeArmed => (Tone::Info, Span::Timed),
            Message::File(
                FileResult::NoData
                | FileResult::NoList
                | FileResult::ChannelOff
                | FileResult::LogFull
                | FileResult::LogStopped
                | FileResult::BadName,
                _,
            )
            | Message::SelfCal(SelfCalNote::Running) => return None,
            Message::SettingEmpty(_)
            | Message::File(FileResult::NoFile | FileResult::ListCut | FileResult::StopFirst, _)
            | Message::SelfCalNeeded
            | Message::GenLimit { .. }
            | Message::GenOffsetLimit { .. }
            | Message::GenEdge
            | Message::GenFreqMax { .. }
            | Message::GenFreqMin
            | Message::ScopeKey(_)
            | Message::NoSignal
            | Message::Qualifier(_)
            | Message::Bode(BodeRefused::Range)
            | Message::AppliesAtRun => (Tone::Hint, Span::Timed),
            Message::File(..)
            | Message::SettingsNotErased
            | Message::BatteryLow
            | Message::UsbHostWriting
            | Message::Bode(BodeRefused::Generator(_))
            | Message::TableRestored(false) => (Tone::Error, Span::Timed),
            Message::SelfCal(SelfCalNote::Done | SelfCalNote::Cancelled)
            | Message::FpgaUpdate(FpgaUpdate::Written) => (Tone::Info, Span::UntilKey),
            // the format change is the planned reset after an update, the others are failures
            Message::Settings(SettingsFallback::OtherVersion)
            | Message::TableChanged
            | Message::TableMissing => (Tone::Hint, Span::UntilKey),
            Message::CalibrationBad
            | Message::FpgaImageBad
            | Message::Settings(_)
            | Message::SelfCal(_)
            | Message::FpgaRestarted { .. }
            | Message::FpgaClockFault
            | Message::FpgaUpdate(_) => (Tone::Error, Span::UntilKey),
        })
    }

    /// The short tag the console `NOTE?` reads.
    fn tag(&self) -> &'static str {
        match *self {
            Message::Settings(why) => why.line().0,
            Message::SelfCal(end) => end.tag(),
            Message::NoSignal => "NoSig",
            _ => "",
        }
    }
}

impl fmt::Display for Message<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let fixed = match *self {
            Message::SettingSaved(slot) => return write!(f, "Saved to S{}", slot + 1),
            Message::SettingRecalled(slot) => return write!(f, "Recalled S{}", slot + 1),
            Message::SettingEmpty(slot) => return write!(f, "S{} is empty", slot + 1),
            Message::File(result, name) => return file_text(f, result, name),
            Message::GenLimit { max_mv, ohm } => {
                write!(f, "Max {}{UNIT_GAP}Vpp at ", Milli(max_mv))?;
                match ohm {
                    Some(ohm) => return write!(f, "{}{UNIT_GAP}{OHM_TEXT}", u32::from(ohm)),
                    None => "High Z",
                }
            }
            Message::GenOffsetLimit { max_mv } => {
                return write!(f, "Max offset {}{UNIT_GAP}V at this amplitude", Milli(max_mv));
            }
            Message::GenFreqMax { max_uhz, shape } => {
                let max_khz = Milli((max_uhz / 1_000_000_000) as u32);
                return write!(f, "Max {max_khz}{UNIT_GAP}MHz for {shape}");
            }
            Message::FpgaRestarted { generator_was_on } => {
                if generator_was_on {
                    note_text!("FPGA clock fault: restarted, generator off")
                } else {
                    note_text!("FPGA clock fault: restarted")
                }
            }
            Message::SettingsNotErased => note_text!("Write error - S1-S8 not erased"),
            Message::BatteryLow => BATTERY_LOW,
            Message::UsbHostWriting => USB_HOST_WRITING,
            Message::SelfCalNeeded => note_text!("Self-cal needed"),
            Message::CalibrationBad => note_text!("Calibration record bad - no trace"),
            Message::FpgaImageBad => note_text!("FPGA image does not answer - no trace"),
            Message::Settings(why) => why.line().1,
            Message::TableChanged => note_text!("TABLE.BIN changed: System 2/2 > Restore"),
            Message::TableMissing => note_text!("TABLE.BIN missing: System 2/2 > Restore"),
            Message::TableRestored(true) => note_text!("TABLE.BIN restored"),
            Message::TableRestored(false) => note_text!("TABLE.BIN not restored"),
            Message::SelfCal(end) => selfcal_text(end),
            Message::GenEdge => note_text!("At limit"),
            Message::GenFreqMin => return write!(f, "Min 0.1{UNIT_GAP}Hz"),
            Message::ScopeKey(_) => note_text!("Scope key - Mode to the scope"),
            Message::NoSignal => note_text!("No signal"),
            Message::Qualifier(QualifierRefused::Image) => {
                note_text!("Qualifier: FPGA image has none")
            }
            Message::Qualifier(QualifierRefused::OneChannel) => {
                note_text!("Qualifier off: needs CH1 and CH2")
            }
            Message::AppliesAtRun => note_text!("Stopped: applies at Run"),
            Message::FpgaClockFault => note_text!("FPGA clock fault: switch off and on"),
            Message::FpgaUpdate(end) => end.text(),
            Message::Bode(BodeRefused::Range) => note_text!("Bode: Stop must be above Start"),
            Message::Bode(BodeRefused::Generator(why)) => why.text(),
            Message::UpgradeArmed => UPGRADE_ARMED,
        };
        f.write_str(fixed)
    }
}

/// Thousandths as "2.500".
struct Milli(u32);

impl fmt::Display for Milli {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}.{:03}", self.0 / 1000, self.0 % 1000)
    }
}

fn file_text(f: &mut fmt::Formatter, result: FileResult, name: &str) -> fmt::Result {
    let (before, name, after) = match result {
        FileResult::Saved => ("Saved ", name, ""),
        FileResult::ListCut => ("Saved ", name, ", list cut"),
        FileResult::Exists => ("", name, " exists"),
        FileResult::BadFile => ("", name, ": bad file"),
        _ => (Message::nameless_file_text(result), "", ""),
    };
    [before, name, after].into_iter().try_for_each(|part| f.write_str(part))
}

fn selfcal_text(end: SelfCalNote) -> &'static str {
    match end {
        SelfCalNote::Done => note_text!("Self-cal done"),
        SelfCalNote::Failed(Fail::Signal | Fail::Clipped) => {
            note_text!("Inputs not idle - disconnect them")
        }
        SelfCalNote::Failed(Fail::Range) => note_text!("Offset out of range"),
        SelfCalNote::Failed(Fail::NoConverge) => note_text!("Self-cal did not converge"),
        SelfCalNote::Failed(Fail::NoData | Fail::NoMaster | Fail::NoAcq)
        | SelfCalNote::NoAcquisition => note_text!("No acquisition - retry"),
        SelfCalNote::NoCalibration => note_text!("No factory calibration record"),
        SelfCalNote::Cancelled => note_text!("Self-cal cancelled"),
        SelfCalNote::Unsaved => note_text!("Done - not saved, lost at power-off"),
        SelfCalNote::Running => "",
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Span {
    /// Tone's time (`INFO_MS` / `ERROR_MS`) or the next key.
    Timed,
    /// Until the next key (results of long runs, boot notes).
    UntilKey,
}

/// The note slot: text, tone, time of showing, and the short result tag the console reads (`tag`,
/// e.g. Self-cal "Done").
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
        let n = s.floor_char_boundary(room);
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

    /// A note showing `text` in `tone` (the host render of what `SETUP3?` read back; the time of
    /// showing is not part of the picture).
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

    /// A line of text from another module (white, until the next key). Never inlined: one copy of
    /// the `fmt::Arguments` formatting, whose callers are the sleep-test tick only.
    #[inline(never)]
    pub fn show_text(&mut self, now_ms: u32, text: fmt::Arguments) {
        self.put(now_ms, Tone::Info, Span::UntilKey, "", text);
    }

    /// The band rectangle the shown text, its PANEL margin and (fresh) its LINE frame fill (the
    /// whole picture of the note); None = no note.
    pub fn area(&self) -> Option<Area> {
        let s = self.text()?;
        // even: the note stays centred on the 320-px row
        let w = (text_width(s) + 2 * PAD + 1) & !1;
        let x0 = (WIDTH as i32 - w) / 2;
        Some(Area { x0, x1: x0 + w - 1, y0: BAND.y0, y1: BAND.y1 })
    }

    /// Draw the note (last in the screen's draw: it covers what is under it). Nothing when none is
    /// shown.
    pub fn draw(&self, f: &mut Frame) {
        let (Some(s), Some(a)) = (self.text(), self.area()) else { return };
        rect(f, a, carbon::SURFACE);
        {
            use crate::carbon::LINE;
            outline(f, a, LINE);
        }
        let c = match self.tone {
            Tone::Info | Tone::Hint => Code::WHITE,
            Tone::Error => carbon::RED,
        };
        text(f, s, a.x0 + PAD, BASELINE, c);
    }
}
