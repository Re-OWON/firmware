//! Saved settings on the SPI0 drive (record + A/B logic in crate settings; the drive = drive::Drive): the
//! debounced saver of the main loop.
//! Order (settings crate doc): open/create only at boot before the USB pull-up connects; later only in-place rewrites,
//! with the MSC block buffer lent while no READ/WRITE runs. Save = DEBOUNCE_MS after the last change (and no host
//! block write meanwhile), at most one debounced write per MIN_INTERVAL_MS, and at once on power-off (the key path,
//! before PA1 drops) and before a reboot. Every sector write is read back.
use crate::drive::Drive;
use app::command::App;
use fat::Sector;
use files::Lend as _;
use scope_core::start::Setup;
use ui::menu::SETTINGS;

const _: () = assert!(SETTINGS >= settings::MENU_MIN);

pub type State = settings::State<SETTINGS>;
pub type Saved = settings::Saved<SETTINGS>;
pub type SlotOp = settings::SlotOp<SETTINGS>;

/// Quiet time after the last change before the record is written (several key presses = one flash write).
pub const DEBOUNCE_MS: u32 = 3000;
/// Minimum time between two debounced writes (a PC script changing a setting every few seconds must not
/// wear the 2 sectors out in weeks); power-off and reboot write at once.
pub const MIN_INTERVAL_MS: u32 = 60_000;

/// Defaults = Default Setting (the power-on state): Setup::default() + the menu's power-on values.
pub fn defaults() -> State {
    let u = ui::menu::UserSettings::new();
    State { setup: Setup::default(), menu: u.values(), measures: u.measures() }
}

/// `ui::menu::appended_values`: what a record stored with fewer menu values gets for the rest. One shared copy
/// (not inlined into its two callers).
#[inline(never)]
fn default_menu() -> [u8; SETTINGS] {
    ui::menu::appended_values()
}

/// `st` as the record holds it (ui::menu::saved_form: Reference > Display at 0). Every state entering the Saver goes
/// through it (note, open, Save Setting), so a REF display change never differs from the stored state.
fn saved_form(st: State) -> State {
    State { menu: ui::menu::saved_form(st.menu), ..st }
}

/// What open() found, for the console line.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Opened {
    /// The newest valid record was loaded.
    Loaded,
    /// The file was made at this start (all copies zero): defaults, nothing lost.
    Fresh,
    /// No valid record; every copy with the magic is of another format (an update): defaults, one write is armed.
    OtherVersion,
    /// No valid record for another reason (torn, bad CRC, stray bytes): defaults, one write is armed.
    Damaged,
    /// No flash on the board: defaults, never written.
    NoDrive,
    /// No usable file (unsupported volume, a foreign NSETUP.BIN, drive full, read error): defaults, never written.
    NoStore,
}

impl Opened {
    /// The variant name for the console `STAT?` line (no `derive(Debug)` text).
    pub const fn name(self) -> &'static str {
        match self {
            Opened::Loaded => "Loaded",
            Opened::Fresh => "Fresh",
            Opened::OtherVersion => "OtherVersion",
            Opened::Damaged => "Damaged",
            Opened::NoDrive => "NoDrive",
            Opened::NoStore => "NoStore",
        }
    }

    /// The boot note of this start (None: the saved settings were used, or the file is new and nothing was lost).
    pub const fn fallback(self) -> Option<ui::note::SettingsFallback> {
        use ui::note::SettingsFallback as F;
        // indexed by the variant
        const BY_OPENED: [Option<F>; 6] = [
            None,
            None,
            Some(F::OtherVersion),
            Some(F::Damaged),
            Some(F::NoDrive),
            Some(F::NoStore),
        ];
        BY_OPENED[self as usize]
    }
}

/// Why `Saver::load_slot` found no slot content.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LoadError {
    /// No drive or no store.
    NoDrive,
    /// The MSC buffer is lent to a host transfer.
    UsbBusy,
    /// The slot sector did not read.
    ReadError,
}

impl LoadError {
    /// The note text shown for the error.
    pub const fn note(self) -> &'static str {
        match self {
            LoadError::NoDrive => "No drive",
            LoadError::UsbBusy => "USB busy",
            LoadError::ReadError => "Read error",
        }
    }
}

pub struct Saver {
    store: Option<settings::Store>,
    /// The content as it should be on the drive (current state, self-cal, gen zero, generator state; S1..S8 live on the drive only).
    pub saved: Saved,
    /// A Save Setting / Factory slot change not written yet (rides the next save, no debounce).
    pending: SlotOp,
    /// `saved` changed since the last note: the next pass notes the running state again.
    stale: bool,
    /// ms of the last change not yet written.
    dirty_at: Option<u32>,
    /// A flash error on the last write: the change stays pending but is retried only once at
    /// power-off/reboot, or after the next change.
    hold: bool,
    /// ms of the last debounced write (MIN_INTERVAL_MS).
    written_at: Option<u32>,
    /// msc::Disk::blocks_written as last seen: a host write restarts the debounce.
    host_blocks: u32,
    /// How the last Save Setting (slot, written) ended in `poll`, until the pass takes it (`take_put_end`).
    put_end: Option<(usize, bool)>,
    pub opened: Opened,
    pub writes: u32,
    pub errors: u32,
}

impl Saver {
    /// Defaults, no store yet; open() fills it. #[inline(always)]: built in the caller's (main's, bottom) frame.
    #[inline(always)]
    pub fn new() -> Saver {
        Saver {
            store: None,
            saved: Saved::new(defaults()),
            pending: SlotOp::Keep,
            stale: true,
            dirty_at: None,
            hold: false,
            written_at: None,
            host_blocks: 0,
            put_end: None,
            opened: Opened::NoStore,
            writes: 0,
            errors: 0,
        }
    }

    /// Boot only, before USB connects (may create SYSTEM/NSETUP.BIN). `buf` = the MSC block buffer, not yet lent.
    /// The record is decoded in place into self.saved (stack guard: no stack frame above 1 KB, see stack_guard.rs; S1..S8 stay on the drive).
    /// `master` = `acquire::generator::master_settings_crc()`: the stored self-cal loads only against the master it was measured on.
    pub fn open(&mut self, drive: &mut Drive, buf: &mut Sector, master: u32) {
        if !drive.present() {
            self.opened = Opened::NoDrive;
        // Err: no store (never written); self.saved may hold a valid record read before the error.
        } else if let Ok((st, found)) =
            settings::Store::open(drive, buf, true, master, &mut self.saved)
        {
            self.store = Some(st);
            self.opened = match found {
                settings::Found::Loaded => Opened::Loaded,
                settings::Found::Fresh => Opened::Fresh,
                settings::Found::OtherVersion => Opened::OtherVersion,
                settings::Found::Damaged => Opened::Damaged,
            };
            // The file keeps no valid record until a setting changes; one write now makes the next start load. What the
            // open took from the file (self-cal, gen zero, half gain, phase) is in `saved` and rides it.
            if matches!(self.opened, Opened::OtherVersion | Opened::Damaged) {
                self.touch(0);
            }
        }
        // a record saved with Display On (a pre-8.x-REF build stored it as a plain menu value): kept in saved form, so
        // the boot's Display Off (ref_io::sync_menu) is no change and writes nothing.
        self.saved.current = saved_form(self.saved.current);
    }

    /// A store opened at boot: touch() / note() changes reach NSETUP.BIN (false = RAM only until reboot).
    pub fn has_store(&self) -> bool {
        self.store.is_some()
    }

    /// Why there is no store, the same reason as the boot note (`Opened::fallback`).
    pub fn no_store(&self) -> ui::note::FileResult {
        if self.opened == Opened::NoStore {
            ui::note::FileResult::NotUsable
        } else {
            ui::note::FileResult::NoDrive
        }
    }

    pub fn seq(&self) -> u32 {
        self.store.as_ref().map_or(0, |s| s.seq())
    }

    /// Every pass: records the running state when it may have changed since the last note.
    #[inline(always)] // the check is part of the hot stub
    pub fn follow(&mut self, app: &mut App, ms: u32) {
        if app.take_saved_change() | self.stale {
            self.note(app, ms);
        }
    }

    /// Record the running state (a difference restarts the debounce) and the generator state (taken
    /// silently: a generator change alone arms no write (flash wear), it rides the next save).
    #[inline(never)]
    fn note(&mut self, app: &App, ms: u32) {
        if self.saved.take(saved_form(app.saved_state()), app.gen_settings().saved_bytes()) {
            self.touch(ms);
        }
        self.stale = false;
    }

    /// Mark a slot/reset change (S1..S8 or the whole content replaced) for the next write.
    pub fn touch(&mut self, ms: u32) {
        self.stale = true;
        self.dirty_at = Some(ms);
        self.hold = false;
    }

    /// Change the stored content (current state, self-cal, gen zero) and mark it for the next write.
    pub fn update(&mut self, ms: u32, change: impl FnOnce(&mut Saved)) {
        change(&mut self.saved);
        self.touch(ms);
    }

    /// Save Setting (Put) / console SLOT CLR (Clear) / Factory Setting (ClearAll): the slot change rides the next save, written without the
    /// debounce. false = refused: no drive, or an earlier slot change it would lose is not written yet (USB busy or a
    /// flash error); the user retries.
    pub fn slot_op(&mut self, op: SlotOp, ms: u32) -> bool {
        let replaces = match (self.pending, op) {
            (SlotOp::Keep, _) | (_, SlotOp::ClearAll) => true,
            (SlotOp::Put(a, _) | SlotOp::Clear(a), SlotOp::Put(b, _) | SlotOp::Clear(b)) => a == b,
            _ => false,
        };
        if self.store.is_none() || !replaces {
            return false;
        }
        self.pending = match op {
            SlotOp::Put(i, st) => SlotOp::Put(i, saved_form(st)),
            other => other,
        };
        self.touch(ms);
        true
    }

    /// The end of a Save Setting since the last call: (slot, true = on the drive, false = the write failed and the
    /// setting is not on the drive); None = no Save Setting ended.
    pub fn take_put_end(&mut self) -> Option<(usize, bool)> {
        self.put_end.take()
    }

    /// Recall Setting: slot i from the drive (a slot change not written yet wins). Err = why not (`LoadError::note`).
    pub fn load_slot(&mut self, i: usize, drive: &mut Drive) -> Result<Option<State>, LoadError> {
        match self.pending {
            SlotOp::Put(p, st) if p == i => return Ok(Some(st)),
            SlotOp::Clear(p) if p == i => return Ok(None),
            SlotOp::ClearAll => return Ok(None),
            _ => {}
        }
        let (Some(store), true) = (self.store.as_mut(), drive.present()) else {
            return Err(LoadError::NoDrive);
        };
        match drive.lend(|d, buf| store.load_slot::<_, SETTINGS>(d, buf, &default_menu(), i)).ok() {
            None => Err(LoadError::UsbBusy),
            Some(Ok(st)) => Ok(st),
            Some(Err(_)) => Err(LoadError::ReadError),
        }
    }

    /// Nothing to write (no change since the last write): takes `host_blocks` (the drive's host block write count) as
    /// `poll` would, so the pass may skip `poll`. With a change waiting the count is left to `poll`, which compares it.
    pub fn quiet(&mut self, host_blocks: u32) -> bool {
        let quiet = self.dirty_at.is_none();
        if quiet {
            self.host_blocks = host_blocks;
        }
        quiet
    }

    /// Write when the debounce and the minimum interval have passed and no host block write came meanwhile, or at
    /// once with `now_please` (power-off, reboot: the caller aborts any MSC transfer first); only while the
    /// MSC buffer is free.
    pub fn poll(&mut self, ms: u32, now_please: bool, drive: &mut Drive) {
        let host_wrote = drive.blocks_written() != self.host_blocks;
        self.host_blocks = drive.blocks_written();
        let (Some(at), Some(store), true) = (self.dirty_at, self.store.as_mut(), drive.present())
        else {
            return;
        };
        // a flash error hold waits for touch / now_please; a slot change (Save / Factory) goes out without the debounce.
        if !now_please && self.hold {
            return;
        }
        if !now_please && matches!(self.pending, SlotOp::Keep) {
            if host_wrote {
                // the host may be replacing files (data before the directory entry): wait for quiet.
                self.dirty_at = Some(ms);
                return;
            }
            if ms.wrapping_sub(at) < DEBOUNCE_MS
                || self.written_at.is_some_and(|w| ms.wrapping_sub(w) < MIN_INTERVAL_MS)
            {
                return;
            }
        }
        let (saved, op) = (&self.saved, &self.pending);
        let put_slot = if let SlotOp::Put(i, _) = op { Some(*i) } else { None };
        let r = drive.lend(|d, buf| store.save(d, buf, &default_menu(), saved, op)).ok();
        if let (Some(i), Some(done)) = (put_slot, r.as_ref().map(|r| r.is_ok())) {
            self.put_end = Some((i, done));
        }
        match r {
            None => {} // MSC transfer in progress: next pass
            Some(Ok(wrote)) => {
                self.dirty_at = None;
                self.pending = SlotOp::Keep;
                self.writes += u32::from(wrote);
                if wrote {
                    self.written_at = Some(ms);
                }
            }
            Some(Err(settings::Error::Fat(fat::Error::Disk(_)))) => {
                // Flash error (incl. read-back): keep the change, retry at power-off/reboot or the next change.
                self.hold = true;
                if now_please {
                    // once: a held power key keeps the unit on and asks every pass, and
                    // each try erases sectors
                    self.dirty_at = None;
                }
                self.errors += 1;
            }
            Some(Err(_)) => {
                // A host change (file deleted/replaced over USB) or an invalid record: stop until the next change.
                self.dirty_at = None;
                self.pending = SlotOp::Keep;
                self.errors += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_is_noted_once_and_a_replaced_content_is_noted_again() {
        let mut app = App::new(Setup::default(), ui::menu::UserSettings::new());
        let mut saver = Saver::new();
        saver.follow(&mut app, 5);
        let start = saver.saved.current;
        assert_eq!(start.menu, ui::menu::saved_form(app.saved_state().menu));

        app.advance_file_number();
        saver.dirty_at = None;
        saver.follow(&mut app, 10);
        assert_eq!(saver.dirty_at, Some(10));
        assert_ne!(saver.saved.current.menu, start.menu);
        saver.follow(&mut app, 20);
        assert_eq!(saver.dirty_at, Some(10), "the debounce runs from the change");

        // the stored content replaced behind the App (Factory Setting): the running state comes back
        let running = saver.saved.current;
        saver.saved.current = defaults();
        saver.touch(30);
        saver.follow(&mut app, 40);
        assert_eq!((saver.saved.current, saver.dirty_at), (running, Some(40)));
    }
}
