//! Reference waveforms 1 to 4: the state of what the FPGA REF layer shows, and how a Display On or
//! a Save ended. `files::refs` owns the one instance and writes the layer (`ShownWrite`); the
//! screen reads it.
//!
//! Every slot is Off after boot and after an FPGA image load (no saved mask). The menu value
//! Reference > Display always equals the mask bit of Reference > Target (`sync_menu`): the fw calls
//! it after a Target change, after every menu value replace (recall, Default, Factory, SCPI) and at
//! boot.
use crate::refwave::{Info, SLOTS, Stale};
use crate::user::{Setting, UserSettings};

/// The menu write Reference I/O hands back (not applied by the I/O itself): Reference > Display =
/// what is shown. The owner of the choices applies it (`App::apply_ref_menu`; tests: `apply`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RefMenuWrite {
    /// The Reference > Display value (0 = Off, 1 = On).
    pub display: u8,
}

impl RefMenuWrite {
    /// Writes the Display value into `u`.
    pub fn apply(self, u: &mut UserSettings) {
        u.set(Setting::RefDisplay, self.display);
    }
}

/// What a menu key means for the reference waveforms (`ui::refs::ref_key` makes it from the menu's
/// event).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefKey {
    /// Reference > Display: true = On.
    Display(bool),
    /// Reference > Target.
    Target,
    /// Any other key: does the bar show Save > Reference now?
    Other { on_reference: bool },
}

/// Why a Display On or a Save showed nothing (the info line "R<n>: <text>", the Save item box, the
/// `REF?` error).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Missing {
    /// The slot was never saved: no record magic (erased, zeroed or foreign cluster).
    Empty,
    /// No flash drive.
    NoDrive,
    /// The host holds the drive buffer (an MSC transfer runs).
    UsbBusy,
    /// Flash read error or the file changed under us.
    ReadError,
    /// The loaded FPGA image is not this fw's map (no REF layer registers).
    NoLayer,
    // The wire code of a variant is its position (`SETUP2` missing field): new variants only at the
    // end.
    /// A record of another layout version: save the slot again.
    OtherFormat,
    /// A record that does not decode (CRC, field or word damaged): save the slot again.
    Lost,
    /// The volume cannot be mounted or read at boot (not a FAT volume the fw handles, an I/O
    /// error).
    DriveError,
    /// No room to create SYSTEM/NREF.BIN at boot.
    DriveFull,
    /// SYSTEM/NREF.BIN exists with another size or as a directory; it is never written or deleted.
    BadFile,
}

impl From<Stale> for Missing {
    fn from(s: Stale) -> Missing {
        match s {
            Stale::Empty => Missing::Empty,
            Stale::OtherFormat => Missing::OtherFormat,
            Stale::Lost => Missing::Lost,
        }
    }
}

impl Missing {
    /// Every value; the position is the wire word of `SETUP2` (the order of the variants).
    pub const ALL: [Missing; 10] = [
        Missing::Empty,
        Missing::NoDrive,
        Missing::UsbBusy,
        Missing::ReadError,
        Missing::NoLayer,
        Missing::OtherFormat,
        Missing::Lost,
        Missing::DriveError,
        Missing::DriveFull,
        Missing::BadFile,
    ];

    /// The variant name: the word of the `SETUP?` text and of `rawrec` records.
    pub const fn name(self) -> &'static str {
        match self {
            Missing::Empty => "Empty",
            Missing::NoDrive => "NoDrive",
            Missing::UsbBusy => "UsbBusy",
            Missing::ReadError => "ReadError",
            Missing::NoLayer => "NoLayer",
            Missing::OtherFormat => "OtherFormat",
            Missing::Lost => "Lost",
            Missing::DriveError => "DriveError",
            Missing::DriveFull => "DriveFull",
            Missing::BadFile => "BadFile",
        }
    }

    /// The value named `name` (the inverse of `name`).
    pub fn from_name(name: &str) -> Option<Missing> {
        Missing::ALL.iter().copied().find(|v| v.name() == name)
    }

    pub const fn text(self) -> &'static str {
        match self {
            Missing::Empty => "No waveform saved",
            Missing::OtherFormat => "Other format",
            Missing::Lost => "Waveform lost",
            Missing::NoDrive => "No drive",
            Missing::DriveError => "Drive error",
            Missing::DriveFull => "Drive full",
            Missing::BadFile => "Bad NREF.BIN",
            Missing::UsbBusy => "USB busy",
            Missing::ReadError => "Read error",
            Missing::NoLayer => "No REF layer",
        }
    }
}

/// How a Save -> Reference ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefSaved {
    /// Written and shown.
    Shown,
    /// No finished waveform of the running setup.
    NoWave,
    WriteError,
    /// Not written, or written and not shown.
    Missing(Missing),
}

impl RefSaved {
    pub const fn text(self) -> &'static str {
        match self {
            RefSaved::Shown => "Saved",
            RefSaved::NoWave => "No wave",
            RefSaved::WriteError => "Write error",
            RefSaved::Missing(why) => why.text(),
        }
    }
}

/// The shown REF slots: `mask` = the FPGA ref_show value the fw wrote last, `info` = the scales of
/// each shown slot (None = not shown), `missing` = the last Display On that found nothing (slot,
/// why) until the next REF change, a Target change or the menu bar leaving Save > Reference (the
/// info line answers that Display press). Written by files::refs::ShownWrite (fw) or filled
/// directly (host render, tests).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RefShown {
    pub mask: u8,
    pub info: [Option<Info>; SLOTS],
    pub missing: Option<(u8, Missing)>,
    /// The Mask band on slot R4 (`Band`): the FPGA's ref_show has bit 3 set for it, `mask` / `info`
    /// stay the user's (what Display shows, what returns at Mask off)
    pub band: Band,
}

/// The state of the Hold = Mask band in REF slot R4.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Band {
    /// not drawn (not in Mask, or no band yet)
    None,
    /// R4 holds the band (one upload per Mask entry)
    On,
    /// the user's Display / Save of R4 replaced the band: no new band until Mask is left
    Replaced,
    /// Mask was left and the user's R4 waits for its words from the drive: `mask` has its bit, the
    /// FPGA's ref_show not yet
    Reload,
}

impl Band {
    /// Mask needs no upload of its band: R4 holds it, or the user's R4 took its place.
    pub fn settled(self) -> bool {
        matches!(self, Band::On | Band::Replaced)
    }
}

/// The R4 slot (index 3) of the band.
pub const BAND_SLOT: usize = 3;

impl Default for RefShown {
    fn default() -> Self {
        Self::new()
    }
}

impl RefShown {
    /// Nothing shown (boot).
    pub const fn new() -> RefShown {
        RefShown { mask: 0, info: [None; SLOTS], missing: None, band: Band::None }
    }

    /// The ref_show value (bit n = R(n+1) shown).
    pub fn mask(&self) -> u8 {
        self.mask
    }

    /// Slot `slot` is shown: its scales.
    pub fn info(&self, slot: usize) -> Option<Info> {
        self.info.get(slot).copied().flatten()
    }

    pub fn missing(&self) -> Option<(u8, Missing)> {
        self.missing
    }

    /// The band state (Mask in R4).
    pub fn band(&self) -> Band {
        self.band
    }

    /// Display On found nothing in slot `slot`: its bit stays 0 (no FPGA write: it was never set by
    /// a show), the info line names the slot and why.
    pub fn not_shown(&mut self, slot: usize, why: Missing) {
        let slot = slot % SLOTS;
        self.missing = Some((slot as u8, why));
    }

    /// Reference > Display = the mask bit of Reference > Target. A `missing` of another slot than
    /// Target is dropped: Target changed (by its key, a recall, SCPI), and "R<n>: No waveform
    /// saved" would name a slot that is not selected any more. Returns the Display value to write
    /// (the choices are only read here).
    pub fn sync_menu(&mut self, menu: &UserSettings) -> RefMenuWrite {
        let slot = (menu.get(Setting::RefSlot) as usize).min(SLOTS - 1);
        if self.missing.is_some_and(|(s, _)| s as usize != slot) {
            self.missing = None;
        }
        RefMenuWrite { display: (self.mask >> slot) & 1 }
    }

    /// After a menu key or the menu time: `missing` ends once the bar does not show Save >
    /// Reference (`on_reference`), so the info line does not stay over the plot. true = dropped now
    /// (redraw).
    pub fn menu_seen(&mut self, on_reference: bool) -> bool {
        !on_reference && self.missing.take().is_some()
    }
}
