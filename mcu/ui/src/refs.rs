//! Reference waveforms 1 to 4: the runtime state of what the FPGA REF layer shows.
//! Display = runtime only: every slot Off after boot and after an FPGA image load (no saved mask); Save -> Reference
//! writes SYSTEM/NREF.BIN (settings::nref) and then shows the slot through the same recall path as Display On.
//! The menu's Reference > Display value always equals the mask bit of Reference > Target (`sync_menu`): the fw calls
//! it after a Target change, after every menu value replace (recall, Default, Factory, SCPI) and at boot.
//! The fw owns the one instance (files::refs::RefIo); the state changes that write the FPGA REF layer (show, hide, the
//! Mask band, an image load) are files::refs::ShownWrite; this crate only reads the state (draw) and syncs the menu.
use fpgamap::refwave::{Info, SLOTS};

use crate::menu::{Menu, Setting, UserSettings};

/// The menu write Reference I/O hands back (not applied by the I/O itself): Reference > Display = what is shown.
/// The owner of the choices applies it (`App::apply_ref_menu`; tests: `apply`).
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

/// Why a Display On or a Save showed nothing (the info line "R<n>: <text>", the Save item box, the `REF?` error).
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
    // The wire code of a variant is its position (`SETUP2` missing field): new variants only at the end.
    /// A record of another layout version: save the slot again.
    OtherFormat,
    /// A record that does not decode (CRC, field or word damaged): save the slot again.
    Lost,
    /// The volume cannot be mounted or read at boot (not a FAT volume the fw handles, an I/O error).
    DriveError,
    /// No room to create SYSTEM/NREF.BIN at boot.
    DriveFull,
    /// SYSTEM/NREF.BIN exists with another size or as a directory; it is never written or deleted.
    BadFile,
}

impl From<fpgamap::refwave::Stale> for Missing {
    fn from(s: fpgamap::refwave::Stale) -> Missing {
        match s {
            fpgamap::refwave::Stale::Empty => Missing::Empty,
            fpgamap::refwave::Stale::OtherFormat => Missing::OtherFormat,
            fpgamap::refwave::Stale::Lost => Missing::Lost,
        }
    }
}

impl Missing {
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

/// The shown REF slots: `mask` = the FPGA ref_show value the fw wrote last, `info` = the scales of each shown slot (None
/// = not shown), `missing` = the last Display On that found nothing (slot, why) until the next REF change, a Target
/// change or the menu bar leaving Save > Reference (the info line answers that Display press).
/// Written by files::refs::ShownWrite (fw) or filled directly (host render, tests).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RefShown {
    pub mask: u8,
    pub info: [Option<Info>; SLOTS],
    pub missing: Option<(u8, Missing)>,
    /// The Mask band on slot R4 (`Band`): the FPGA's ref_show has bit 3 set for it, `mask` / `info` stay the
    /// user's (what Display shows, what returns at Mask off)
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

    /// Display On found nothing in slot `slot`: its bit stays 0 (no FPGA write: it was never set by a show), the info
    /// line names the slot and why.
    pub fn not_shown(&mut self, slot: usize, why: Missing) {
        let slot = slot % SLOTS;
        self.missing = Some((slot as u8, why));
    }

    /// Reference > Display = the mask bit of Reference > Target. A `missing` of another slot than Target is dropped:
    /// Target changed (by its key, a recall, SCPI), and "R<n>: No waveform saved" would name a slot that is not selected any more.
    /// Returns the Display value to write (the choices are only read here).
    pub fn sync_menu(&mut self, menu: &UserSettings) -> RefMenuWrite {
        let slot = (menu.get(Setting::RefSlot) as usize).min(SLOTS - 1);
        if self.missing.is_some_and(|(s, _)| s as usize != slot) {
            self.missing = None;
        }
        RefMenuWrite { display: (self.mask >> slot) & 1 }
    }

    /// After a menu key or the menu time: `missing` is dropped once the bar does not show Save > Reference (closed by
    /// a key or the menu time, another menu opened), so the info line does not stay over the plot. true = dropped now
    /// (redraw).
    pub fn menu_seen(&mut self, menu: &Menu) -> bool {
        let on_reference = menu
            .current()
            .is_some_and(|(def, _)| core::ptr::eq(def, &raw const crate::menu::SAVE_REFERENCE));
        !on_reference && self.missing.take().is_some()
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use crate::menu::{Event, Key, Setting};
    use crate::menu_harness::Menu; // the menu + its choices (the fw: Menu + App::settings)

    const INFO: Info = Info { source: 0, range: 9, tb: 15, probe: 1 };

    /// Open Save > Reference (Save menu page 1, Reference = F2).
    fn reference_menu() -> Menu {
        let mut m = Menu::new();
        m.key(Key::Save, 0);
        m.key(Key::F2, 0);
        assert_eq!(m.current().map(|(d, _)| d.name), Some("Reference"));
        m
    }

    /// Display follows the mask bit of Target after a Target change, after a menu value replace and at boot.
    #[test]
    fn display_follows_the_target_mask_bit() {
        let mut r = RefShown::new();
        let mut m = reference_menu();
        (r.mask, r.info[1]) = (0b0010, Some(INFO)); // R2 shown
        // Target change: F2 cycles R1 -> R2 -> R3
        assert_eq!(m.key(Key::F2, 0), Event::Set(Setting::RefSlot, 1));
        r.sync_menu(&m.user).apply(&mut m.user);
        assert_eq!(m.get(Setting::RefDisplay), 1, "R2 shown -> On");
        assert_eq!(m.key(Key::F2, 0), Event::Set(Setting::RefSlot, 2));
        r.sync_menu(&m.user).apply(&mut m.user);
        assert_eq!(m.get(Setting::RefDisplay), 0, "R3 not shown -> Off");
        // a recalled / default record carries any Display value: replaced by the mask bit
        let mut v = m.values();
        v[Setting::RefDisplay as usize] = 1;
        v[Setting::RefSlot as usize] = 3;
        m.set_values(&v);
        assert_eq!(m.get(Setting::RefDisplay), 1);
        r.sync_menu(&m.user).apply(&mut m.user);
        assert_eq!(m.get(Setting::RefDisplay), 0, "R4 not shown -> Off");
        v[Setting::RefSlot as usize] = 1;
        v[Setting::RefDisplay as usize] = 0;
        m.set_values(&v);
        r.sync_menu(&m.user).apply(&mut m.user);
        assert_eq!(m.get(Setting::RefDisplay), 1, "R2 shown -> On");
        // boot: nothing shown, a saved On reads Off
        let mut boot = RefShown::new();
        let mut m2 = Menu::new();
        m2.set_values(&v);
        boot.sync_menu(&m2.user).apply(&mut m2.user);
        assert_eq!(m2.get(Setting::RefDisplay), 0);
    }

    /// A failed Display On names its slot only until Target changes or the bar leaves the
    /// Reference menu (a key or the menu time).
    #[test]
    fn missing_ends_with_target_change_and_menu_close() {
        let mut r = RefShown::new();
        let mut m = reference_menu();
        assert_eq!(m.key(Key::F2, 0), Event::Set(Setting::RefSlot, 1)); // Target R2
        // Display On on R2 finds nothing: the fw path (ref_io::show_slot -> not_shown, then sync_menu)
        assert_eq!(m.key(Key::F3, 0), Event::Set(Setting::RefDisplay, 1));
        r.not_shown(1, Missing::Empty);
        r.sync_menu(&m.user).apply(&mut m.user);
        assert_eq!((m.get(Setting::RefDisplay), r.missing()), (0, Some((1, Missing::Empty))));
        assert!(!r.menu_seen(&m)); // still on Save > Reference: the line stays
        assert_eq!(r.missing(), Some((1, Missing::Empty)));
        // Target -> R3
        assert_eq!(m.key(Key::F2, 0), Event::Set(Setting::RefSlot, 2));
        r.sync_menu(&m.user).apply(&mut m.user);
        assert_eq!(r.missing(), None);
        // again on R3, then the menu time closes the bar
        r.not_shown(2, Missing::Empty);
        r.sync_menu(&m.user).apply(&mut m.user);
        assert!(m.tick(60_000));
        assert!(r.menu_seen(&m));
        assert_eq!(r.missing(), None);
        // and a key that leaves the Reference menu (Return goes up to the Save menu)
        let mut m = reference_menu();
        r.not_shown(0, Missing::Empty);
        r.sync_menu(&m.user).apply(&mut m.user);
        m.key(Key::Return, 0);
        assert!(r.menu_seen(&m));
        assert_eq!(r.missing(), None);
    }

    /// The saver compares `saved_form(values)` with the stored state (fw settings_io::Saver::note,
    /// open): Display On, Save -> Reference and a boot with a stored Display On each leave it equal (no NSETUP write).
    #[test]
    fn ref_display_never_dirties_the_saved_state() {
        use crate::menu::{Act, saved_form};
        let mut r = RefShown::new();
        let mut m = reference_menu();
        let stored = saved_form(m.values());
        // Display On (found): the menu value becomes 1, the saved form stays
        assert_eq!(m.key(Key::F3, 0), Event::Set(Setting::RefDisplay, 1));
        (r.mask, r.info[0]) = (0b0001, Some(INFO)); // R1 shown
        r.sync_menu(&m.user).apply(&mut m.user);
        assert_eq!(m.get(Setting::RefDisplay), 1);
        assert_ne!(m.values(), stored, "the raw values differ (what Saver::note compared before)");
        assert_eq!(saved_form(m.values()), stored);
        // Save -> Reference into R2: the save ends in the Display On path of that slot
        assert_eq!(m.key(Key::F2, 0), Event::Set(Setting::RefSlot, 1));
        let stored = saved_form(m.values()); // the Target change is a real change (saved)
        assert_eq!(m.key(Key::F4, 0), Event::Do(Act::SaveReference));
        (r.mask, r.info[1]) = (0b0011, Some(INFO)); // R2 shown too
        r.sync_menu(&m.user).apply(&mut m.user);
        assert_eq!(m.get(Setting::RefDisplay), 1);
        assert_eq!(saved_form(m.values()), stored);
        // boot with a stored Display On: Saver::open keeps the saved form, the boot sync sets Off -> equal
        let mut record = m.values();
        record[Setting::RefDisplay as usize] = 1;
        let opened = saved_form(record);
        let mut boot = Menu::new();
        boot.set_values(&record);
        assert_eq!(boot.get(Setting::RefDisplay), 1, "the old record loads with its value");
        RefShown::new().sync_menu(&boot.user).apply(&mut boot.user);
        assert_eq!(saved_form(boot.values()), opened);
        assert_eq!(boot.values(), opened);
    }
}
