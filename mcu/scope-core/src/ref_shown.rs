//! Reference waveforms 1 to 4: the state of what the FPGA REF layer shows, and how a Display On or
//! a Save ended. `files::refs` owns the one instance and writes the layer (`ShownWrite`); the
//! screen reads it.
//!
//! Every slot is Off after boot and after an FPGA image load (no saved mask). The menu value
//! Reference > Display always equals the mask bit of Reference > Target (`sync_menu`): the fw calls
//! it after a Target change, after every menu value replace (recall, Default, Factory, SCPI) and at
//! boot.
use crate::refwave::{HzPerDiv, Info, SLOTS, Stale};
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
    /// The item-box text; "Saved" is `FileResult::Saved`'s word (also the note and the SAVE line).
    pub fn text(self) -> &'static str {
        match self {
            RefSaved::Shown => crate::file_result::FileResult::Saved.word(),
            RefSaved::NoWave => "No wave",
            RefSaved::WriteError => "Write error",
            RefSaved::Missing(why) => why.text(),
        }
    }
}

/// What a shown slot prints and draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShownRef {
    /// A time trace with the scales of its source.
    Trace(Info),
    Spectrum(HzPerDiv),
    /// A spectrum that is not drawn: the screen shows another view than its own.
    HiddenSpectrum(HzPerDiv),
}

// `ui::screen::Drawn` holds four of them and has no byte left
const _: () = assert!(core::mem::size_of::<[Option<ShownRef>; SLOTS]>() == 4 * SLOTS);

impl From<Info> for ShownRef {
    fn from(info: Info) -> ShownRef {
        ShownRef::Trace(info)
    }
}

/// The shown REF slots: `info` = the scales of each shown slot (None = not shown; `mask` is made
/// from it), `missing` = the last Display On that found nothing (slot, why) until the next REF
/// change, a Target change or the menu bar leaving Save > Reference (the info line answers that
/// Display press). Changed only by the methods here; files::refs::ShownWrite writes the FPGA layer
/// with them. A slot argument counts modulo `SLOTS` (`slot_index`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RefShown {
    slots: [Option<ShownRef>; SLOTS],
    missing: Option<(u8, Missing)>,
    /// The Mask band on slot R4 (`Band`): the FPGA's ref_show has bit 3 set for it (`fpga_mask`),
    /// `slots` stays the user's (what Display shows, what returns at Mask off)
    band: Band,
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

/// The slot a slot number means: every number names a slot.
const fn slot_index(slot: usize) -> usize {
    slot % SLOTS
}

impl RefShown {
    /// Nothing shown (boot).
    pub const fn new() -> RefShown {
        RefShown { slots: [None; SLOTS], missing: None, band: Band::None }
    }

    /// The state a unit reports (`SETUP2?`): its shown slots and its info line.
    pub fn reported(slots: [Option<ShownRef>; SLOTS], missing: Option<(u8, Missing)>) -> RefShown {
        let missing = missing.map(|(slot, why)| (slot_index(usize::from(slot)) as u8, why));
        RefShown { slots, missing, band: Band::None }
    }

    /// The user's ref_show value (bit n = R(n+1) shown), without the Mask band.
    pub fn mask(&self) -> u8 {
        self.slots.iter().rev().fold(0, |m, i| m << 1 | u8::from(i.is_some()))
    }

    /// `mask` without the slots that are not drawn.
    #[cfg_attr(target_os = "none", optimize(size))] // off the hot path: size
    pub fn drawn_mask(&self) -> u8 {
        self.slots.iter().rev().fold(0, |m, s| {
            m << 1 | u8::from(!matches!(s, None | Some(ShownRef::HiddenSpectrum(_))))
        })
    }

    /// Each shown spectrum is drawn or not, as `drawn` says of its slot.
    pub fn draw_spectra(&mut self, drawn: impl Iterator<Item = bool>) {
        use ShownRef::{HiddenSpectrum, Spectrum};
        for (slot, drawn) in self.slots.iter_mut().zip(drawn) {
            if let Some(Spectrum(hz) | HiddenSpectrum(hz)) = *slot {
                *slot = Some(if drawn { Spectrum(hz) } else { HiddenSpectrum(hz) });
            }
        }
    }

    /// The ref_show value the FPGA has: the drawn slots, R4 shown for the band and
    /// hidden for a reload.
    #[cfg_attr(target_os = "none", optimize(size))] // off the hot path: size
    pub fn fpga_mask(&self) -> u8 {
        match self.band {
            Band::On => self.drawn_mask() | 1 << BAND_SLOT,
            Band::Reload => self.drawn_mask() & !(1 << BAND_SLOT),
            Band::None | Band::Replaced => self.drawn_mask(),
        }
    }

    /// Slot `slot` shows a waveform.
    pub fn set_shown(&mut self, slot: usize, shown: impl Into<ShownRef>) {
        self.set_slot(slot, Some(shown.into()));
    }

    /// Slot `slot` shows nothing.
    pub fn set_hidden(&mut self, slot: usize) {
        self.set_slot(slot, None);
    }

    /// A change of R4 by the user replaces the Mask band or ends its reload.
    fn set_slot(&mut self, slot: usize, shown: Option<ShownRef>) {
        let slot = slot_index(slot);
        if slot == BAND_SLOT {
            self.band = if self.band.settled() { Band::Replaced } else { Band::None };
        }
        self.slots[slot] = shown;
        self.missing = None;
    }

    /// The Mask band is drawn in R4.
    pub fn set_band_on(&mut self) {
        self.band = Band::On;
    }

    /// Mask is left: the band state before. The user's R4 under the band waits for its reload.
    pub fn leave_band(&mut self) -> Band {
        let reload = self.band != Band::Replaced && self.slots[BAND_SLOT].is_some();
        core::mem::replace(&mut self.band, if reload { Band::Reload } else { Band::None })
    }

    /// The reload of the user's R4 is over.
    pub fn end_reload(&mut self) {
        self.band = Band::None;
    }

    /// Slot `slot` is shown: what it holds.
    pub fn slot(&self, slot: usize) -> Option<ShownRef> {
        self.slots.get(slot).copied().flatten()
    }

    /// Slot `slot` shows a time trace: its scales.
    pub fn info(&self, slot: usize) -> Option<Info> {
        match self.slot(slot) {
            Some(ShownRef::Trace(info)) => Some(info),
            _ => None,
        }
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
        self.missing = Some((slot_index(slot) as u8, why));
    }

    /// Reference > Display = the mask bit of Reference > Target. A `missing` of another slot than
    /// Target is dropped: Target changed (by its key, a recall, SCPI), and "R<n>: No waveform
    /// saved" would name a slot that is not selected any more. Returns the Display value to write
    /// (the choices are only read here).
    pub fn sync_menu(&mut self, menu: &UserSettings) -> RefMenuWrite {
        let slot = slot_index(usize::from(menu.get(Setting::RefSlot)));
        if self.missing.is_some_and(|(s, _)| s as usize != slot) {
            self.missing = None;
        }
        RefMenuWrite { display: u8::from(self.slots[slot].is_some()) }
    }

    /// After a menu key or the menu time: `missing` ends once the bar does not show Save >
    /// Reference (`on_reference`), so the info line does not stay over the plot. true = dropped now
    /// (redraw).
    pub fn menu_seen(&mut self, on_reference: bool) -> bool {
        !on_reference && self.missing.take().is_some()
    }
}
