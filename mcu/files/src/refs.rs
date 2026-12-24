//! Reference waveforms R1 to R4 (Save -> Reference), host-testable: the slots' state machine over a
//! lent drive and an FPGA bus, no hardware access of its own. Record +
//! upload = fpgamap::refwave, the file SYSTEM/NREF.BIN = settings::nref, the shown state =
//! scope_core::ref_shown (`RefIo::shown`, read by draw_screen), its FPGA-writing changes =
//! `ShownWrite`.
//! - Display (Reference > Display): runtime only. On = load the Target slot from NREF.BIN and
//!   upload it into the FPGA REF RAM (`show_slot`); an empty / invalid slot leaves the bit 0, the
//!   menu value back to Off and the info line "R<n>: No waveform saved". Off = one ref_show write,
//!   no file access. Every slot Off at boot and at every FPGA image load (`image_loaded`). The menu
//!   value always = the mask bit of Target (`sync_menu`).
//! - Save: the trace of Source on the screen (Shadow::shown_spans, columns 0..299), with the setup
//!   it was taken with -> one NREF.BIN cluster, then the same recall path as Display On for that
//!   slot (no second upload path). A run in flight or without a trigger does not matter: its frame
//!   is not on the screen. A save waits for a finished frame on its way to the screen (the shadow
//!   loop does not start the next run meanwhile: `save_waiting`), at most SAVE_WAIT_MS.
//! - No static REF word copy: the file is the copy; a SHADOW? compare borrows the shadow arena for
//!   the shown slots' words (`ref_words_into_arena`).
//!
//! File access only through the lent MSC block (msc::Disk::lend: no host transfer in flight), as
//! settings_io. Generic over the drive (`Lend`), the FPGA bus and the shadow run (`ShadowRun`)
//! (host tests tests/refs.rs); fw ref_io.rs passes drive::Drive, FpgaBus, the fw Shadow, the
//! read-out arbiter.
use fat::Sector;

use fpgamap::ref_shown::{BAND_SLOT, Band, Missing, RefKey, RefMenuWrite, RefSaved, RefShown};
use fpgamap::refwave::{self, COLS, Info, SLOTS, Stale};
use fpgamap::user::{Setting, UserSettings};
use settings::Error;
use settings::nref::RefStore;

use crate::Lend;
use fpgamap::Bus;
use fpgamap::image::scope_image;
use fpgamap::readout::{Claim, Holder, ReadOut};
use fpgamap::shadow::Shadow;
use fpgamap::spans::{EMPTY, SPAN_COLS, Span};
use fpgamap::start::Setup;

/// What `RefIo::key_event` hands back: the LOOP? exempt flag, the redraw request and the menu write of the re-sync (the caller applies it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    /// The drive or the FPGA REF layer was accessed.
    pub io: bool,
    /// The screen changed: the caller asks for a redraw.
    pub redraw: bool,
    /// Reference > Display write (None = the key left the menu values alone).
    pub menu: Option<RefMenuWrite>,
}

/// What `RefIo::poll_save` hands back when a Save ended: how, and the Display write when the slot was shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SaveEnd {
    pub note: RefSaved,
    pub menu: Option<RefMenuWrite>,
}

impl SaveEnd {
    /// A Save that ended without showing a slot (no menu write).
    const fn note(note: RefSaved) -> SaveEnd {
        SaveEnd { note, menu: None }
    }
}

/// Why `load_slot` read nothing: the slot's read failed, or the host holds the MSC block.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LoadFail {
    Read,
    Busy,
}

impl LoadFail {
    /// The REF? / SHADOW? error text.
    fn text(self) -> &'static str {
        match self {
            LoadFail::Read => "read error",
            LoadFail::Busy => "drive busy",
        }
    }
}

/// One lend that loads slot `slot` of NREF.BIN into the lent block: `f` runs on a valid record (its info and the block
/// with the words) = Ok(its result); a slot without a record = Err(why).
fn load_slot<D: Lend, R>(
    store: &mut RefStore,
    drive: &mut D,
    slot: usize,
    f: impl FnOnce(Info, &Sector) -> R,
) -> Result<Result<R, Stale>, LoadFail> {
    drive
        .lend(|d, buf| match store.load_slot(d, buf, slot) {
            Ok(found) => Ok(found.map(|info| f(info, buf))),
            Err(_) => Err(LoadFail::Read),
        })
        .unwrap_or(Err(LoadFail::Busy))
}

/// What a Save reads of the shadow loop (fw: fpgamap::shadow::Shadow; host tests: a fake run).
pub trait ShadowRun {
    /// The screen shows a whole frame and no finished frame waits for its upload.
    fn settled(&self) -> bool;
    /// The setup the shown trace was taken with (None: no run finished yet).
    fn setup(&self) -> Option<&Setup>;
    /// The shown spans per channel.
    fn spans(&self) -> &[[Span; SPAN_COLS]; 2];
}

impl ShadowRun for Shadow<'_> {
    fn settled(&self) -> bool {
        !self.spans_owed() && self.shown_all_valid()
    }
    fn setup(&self) -> Option<&Setup> {
        self.shown_setup()
    }
    fn spans(&self) -> &[[Span; SPAN_COLS]; 2] {
        self.shown_spans()
    }
}

/// Longest wait of a Save for a finished frame on its way to the screen (one LCD frame) or a host
/// transfer holding the drive buffer.
const SAVE_WAIT_MS: u32 = 1000;

/// SHADOW? compare with REF shown: the mask of the slots in the model (`Ok`), or why the compare models no REF;
/// the fw formats the ` ref ..` tail (fw ref_io `write_compare_refs`).
pub fn compare_have(
    refs: &Result<[Option<&[u16; COLS]>; SLOTS], &'static str>,
) -> Result<u8, &'static str> {
    refs.as_ref()
        .map(|r| (0..SLOTS).filter(|&n| r[n].is_some()).fold(0u8, |m, n| m | 1 << n))
        .map_err(|e| *e)
}

/// One slot of `REF?`: its NREF.BIN header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotInfo {
    /// 0 = CH1, 1 = CH2.
    pub source: u8,
    pub range: u8,
    pub tb: u8,
    pub probe: u8,
    /// `refwave::words_crc` of the slot's words.
    pub crc: u32,
}

/// The data of a `REF?` reply; the fw formats the line (fw `file_reply`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RefQuery {
    /// The shown slots.
    pub mask: u8,
    /// Per slot read: its header, or why it holds none; only the first `read` entries were read.
    pub slots: [Result<SlotInfo, Stale>; SLOTS],
    pub read: usize,
    /// Why the read stopped at slot `read`, or why there is no store (`Missing::text`).
    pub err: Option<&'static str>,
}

impl RefQuery {
    /// The slots read before the first failure.
    pub fn read_slots(&self) -> &[Result<SlotInfo, Stale>] {
        &self.slots[..self.read]
    }
}

/// A Save that waits (`RefIo::poll_save`): the choices at the press and the request ms.
struct PendingSave {
    slot: u8,
    /// The channel to save (0 = CH1, 1 = CH2) and its Probe option (user::PROBE_FACTOR index).
    source: u8,
    probe: u8,
    since_ms: u32,
    /// The RefSave claim of the read-out arbiter: the shadow loop starts no run while it holds.
    claim: Claim<'static>,
}

/// The writer of the shown REF state: every ref_shown::RefShown change that writes the FPGA REF layer
/// (fpgamap::refwave); ui reads the state only. Called by `RefIo` (main loop).
pub(crate) trait ShownWrite {
    /// Display On / the end of a Save: upload slot `slot` (refwave::upload) and show it with `info`.
    fn show<B: Bus>(
        &mut self,
        bus: &mut B,
        slot: usize,
        info: Info,
        words: impl IntoIterator<Item = u16>,
    );
    /// Hold = Mask has a band: draw it in R4 with one upload (`words`, 300 columns); R4's own state (mask, info) is
    /// kept for `band_end`.
    fn band_show<B: Bus>(&mut self, bus: &mut B, words: impl IntoIterator<Item = u16>);
    /// Mask left: the band goes from the screen. R4 not shown before: true = nothing more to do. R4
    /// shown before: false until `show` or `hide` of R4 (`Band::Reload`), the caller reloads its
    /// words from NREF.BIN (`RefIo::mask_band_end`).
    fn band_end<B: Bus>(&mut self, bus: &mut B) -> bool;
    /// Display Off: one ref_show write with the slot's bit cleared (no file access).
    fn hide<B: Bus>(&mut self, bus: &mut B, slot: usize);
    /// After every FPGA image load / slot switch and at boot: mask 0, ref_show = 0 written once (an MCU reset keeps a
    /// running FPGA image and its REF layer). `bus` = None when the loaded image is not this map's (no REF registers):
    /// the state is cleared, nothing written.
    fn image_loaded<B: Bus>(&mut self, bus: Option<&mut B>);
}

/// The ref_show value the FPGA has: the user's mask, R4 shown for the band and hidden for a reload.
fn fpga_mask(s: &RefShown) -> u8 {
    match s.band {
        Band::On => s.mask | 1 << BAND_SLOT,
        Band::Reload => s.mask & !(1 << BAND_SLOT),
        Band::None | Band::Replaced => s.mask,
    }
}

/// The user's mask after a write of `slot` that returned the FPGA's `written`: the band's bit is not the user's,
/// except a write of R4 itself (the user's R4 replaces the band or ends its reload).
fn mask_after_write(s: &mut RefShown, written: u8, slot: usize) -> u8 {
    if slot == BAND_SLOT {
        s.band = if s.band.settled() { Band::Replaced } else { Band::None };
        written
    } else {
        (written & !(1 << BAND_SLOT)) | (s.mask & (1 << BAND_SLOT))
    }
}

impl ShownWrite for RefShown {
    fn show<B: Bus>(
        &mut self,
        bus: &mut B,
        slot: usize,
        info: Info,
        words: impl IntoIterator<Item = u16>,
    ) {
        let slot = slot % SLOTS;
        let written = refwave::upload(bus, fpga_mask(self), slot, words);
        self.mask = mask_after_write(self, written, slot);
        self.info[slot] = Some(info);
        self.missing = None;
    }

    fn band_show<B: Bus>(&mut self, bus: &mut B, words: impl IntoIterator<Item = u16>) {
        refwave::upload(bus, self.mask, BAND_SLOT, words);
        self.band = Band::On;
    }

    fn band_end<B: Bus>(&mut self, bus: &mut B) -> bool {
        let was = self.band;
        let reload = !matches!(was, Band::Replaced) && self.mask & (1 << BAND_SLOT) != 0;
        self.band = if reload { Band::Reload } else { Band::None };
        if was == Band::On {
            refwave::hide(bus, self.mask, BAND_SLOT);
        }
        !reload
    }

    fn hide<B: Bus>(&mut self, bus: &mut B, slot: usize) {
        let slot = slot % SLOTS;
        let written = refwave::hide(bus, fpga_mask(self), slot);
        self.mask = mask_after_write(self, written, slot);
        self.info[slot] = None;
        self.missing = None;
    }

    fn image_loaded<B: Bus>(&mut self, bus: Option<&mut B>) {
        *self = RefShown::new();
        if let Some(b) = bus {
            refwave::clear(b);
        }
    }
}

/// The drive side: the NREF.BIN store (None: `cause` says why) and a pending Save.
pub struct RefIo {
    store: Option<RefStore>,
    /// Why `store` is None (the open found no usable NREF.BIN); every no-store exit names it.
    cause: Missing,
    save: Option<PendingSave>,
    /// The shown REF state (main loop only; draw_screen reads it).
    shown: RefShown,
}

impl RefIo {
    pub const fn new() -> RefIo {
        RefIo { store: None, cause: Missing::NoDrive, save: None, shown: RefShown::new() }
    }

    /// Boot only, before USB connects (may create SYSTEM/NREF.BIN), right after Saver::open with the same lent MSC
    /// block. No store: every Display On / Save / `REF?` names the cause (`Missing`): no flash, a drive that does not
    /// mount, no room to create the file, a file of another size. The drive and the file stay as found.
    // Cold (boot only): own section, kept out of the fast-flash hot patterns (fw memory.x).
    #[unsafe(link_section = ".text.slow.ref_open")]
    #[inline(never)]
    pub fn open(&mut self, drive: &mut impl Lend, buf: &mut fat::Sector) {
        let opened = if drive.present() {
            RefStore::open(drive, buf, true).map_err(|e| match e {
                Error::Fat(fat::Error::NoSpace | fat::Error::NoDirSpace) => Missing::DriveFull,
                Error::BadFile => Missing::BadFile,
                _ => Missing::DriveError,
            })
        } else {
            Err(Missing::NoDrive)
        };
        (self.store, self.cause) = match opened {
            Ok(store) => (Some(store), Missing::NoDrive),
            Err(why) => (None, why),
        };
    }

    /// Why there is no usable store now: the open cause, or "No drive" when the drive went away since.
    fn unavailable(&self) -> Missing {
        if self.store.is_some() { Missing::NoDrive } else { self.cause }
    }

    /// The shown REF state (main loop only).
    pub fn shown(&self) -> &RefShown {
        &self.shown
    }

    /// Reference > Display = the mask bit of Reference > Target: after a Target change, after every menu value replace
    /// (recall, Default, Factory, SCPI) and at boot; a "No waveform saved" line of another slot ends here.
    #[unsafe(link_section = ".text.slow.ref_sync_menu")]
    #[inline(never)]
    /// Returns the Display write (the caller applies it: `App::apply_ref_menu`).
    pub fn sync_menu(&mut self, u: &UserSettings) -> RefMenuWrite {
        self.shown.sync_menu(u)
    }

    /// The menu bar closed by the menu time (main loop, Menu::tick): the "No waveform saved" line ends with it (block
    /// review; a key that leaves the Reference menu goes through `RefIo::key_event`).
    #[unsafe(link_section = ".text.slow.ref_menu_closed")]
    #[inline(never)]
    pub fn menu_closed(&mut self) {
        self.shown.menu_seen(false); // the caller redraws (the bar closed)
    }

    /// After every FPGA image load (RELOAD) and at boot: nothing shown, ref_show = 0 written once (only on
    /// this map's image: another image has no REF registers there), a pending Save dropped, the menu re-synced.
    #[unsafe(link_section = ".text.slow.ref_image_loaded")]
    #[inline(never)]
    /// Returns the Display write (the caller applies it).
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn image_loaded(&mut self, fpga: &mut impl Bus, u: &UserSettings) -> RefMenuWrite {
        self.save = None;
        let scope = scope_image(fpga);
        self.shown.image_loaded(scope.then_some(&mut *fpga));
        self.sync_menu(u)
    }

    /// A menu key: Target -> re-sync Display; Display On -> `show_slot`, Off -> one ref_show write.
    /// The result says whether the drive or the FPGA REF layer was accessed (LOOP? exempt pass),
    /// whether the screen changed, and carries the Display write of the re-sync (the caller applies
    /// it).
    #[unsafe(link_section = ".text.slow.ref_key_event")]
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn key_event(
        &mut self,
        key: RefKey,
        u: &UserSettings,
        drive: &mut impl Lend,
        fpga: &mut impl Bus,
    ) -> KeyEvent {
        let slot = (u.get(Setting::RefSlot) as usize).min(SLOTS - 1);
        let io = match key {
            RefKey::Display(false) => {
                if scope_image(fpga) {
                    self.shown.hide(&mut *fpga, slot);
                }
                true
            }
            RefKey::Display(true) => {
                self.show_slot(slot, drive, fpga);
                true
            }
            RefKey::Target => false, // sync_menu below drops a missing of the old Target
            RefKey::Other { on_reference } => {
                // the info line of a failed Display On ends when the bar leaves Save > Reference
                let redraw = self.shown.menu_seen(on_reference);
                return KeyEvent { io: false, redraw, menu: None };
            }
        };
        let menu = Some(self.sync_menu(u));
        KeyEvent { io, redraw: true, menu }
    }

    /// Display On of `slot` (also the end of a Save): load the slot from NREF.BIN into the lent block, upload
    /// its words from there (refwave::upload) and set its mask bit; nothing found -> the bit stays 0 and the info
    /// line says why.
    #[unsafe(link_section = ".text.slow.ref_show_slot")]
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn show_slot(&mut self, slot: usize, drive: &mut impl Lend, fpga: &mut impl Bus) {
        if let Err(why) = self.load_shown(slot, drive, fpga) {
            self.not_loaded(slot, why, fpga);
        }
    }

    /// Slot `slot` from NREF.BIN to the FPGA REF layer and shown; Err = why it was not, nothing
    /// changed.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn load_shown(
        &mut self,
        slot: usize,
        drive: &mut impl Lend,
        fpga: &mut impl Bus,
    ) -> Result<(), Missing> {
        let shown = &mut self.shown;
        let unavailable = if self.store.is_some() { Missing::NoDrive } else { self.cause };
        match (self.store.as_mut(), drive.present()) {
            _ if !scope_image(fpga) => Err(Missing::NoLayer),
            (Some(store), true) => {
                match load_slot(store, drive, slot, |info, buf| {
                    shown.show(&mut *fpga, slot, info, refwave::words(buf));
                }) {
                    Ok(Ok(())) => Ok(()),
                    Ok(Err(stale)) => Err(Missing::from(stale)),
                    Err(LoadFail::Read) => Err(Missing::ReadError),
                    Err(LoadFail::Busy) => Err(Missing::UsbBusy),
                }
            }
            _ => Err(unavailable),
        }
    }

    /// Slot `slot` was not loaded: the info line says why. A slot shown before (a Save into a shown
    /// slot whose read-back failed) must not keep its old words.
    fn not_loaded(&mut self, slot: usize, why: Missing, fpga: &mut impl Bus) {
        if self.shown.info(slot).is_some() && why != Missing::NoLayer {
            self.shown.hide(fpga, slot);
        }
        self.shown.not_shown(slot, why);
    }

    /// Hold = Mask has a band (`words`, 300 columns, the first frame's widened span): one upload to R4, no
    /// file access (NREF.BIN is not written). Only the scope image has the REF layer. true = uploaded.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn mask_band_show(
        &mut self,
        fpga: &mut impl Bus,
        words: impl IntoIterator<Item = u16>,
    ) -> bool {
        let ok = scope_image(fpga);
        if ok {
            self.shown.band_show(&mut *fpga, words);
        }
        ok
    }

    /// Mask is off: the band leaves R4 and R4's previous shown state returns (R4 not shown = hidden;
    /// shown = its words reloaded from NREF.BIN by the Display On path, which reads the file only,
    /// no write). Called every pass until `Band::None`: a host transfer that holds the drive only
    /// delays the reload. Some = R4 is back or cannot be read any more: the Display write (the
    /// caller applies it and redraws).
    #[inline(never)]
    pub fn mask_band_end(
        &mut self,
        u: &UserSettings,
        drive: &mut impl Lend,
        fpga: &mut impl Bus,
    ) -> Option<RefMenuWrite> {
        if self.shown.band_end(&mut *fpga) {
            return None;
        }
        match self.load_shown(BAND_SLOT, drive, fpga) {
            Ok(()) => {}
            Err(Missing::UsbBusy) => return None,
            Err(why) => self.not_loaded(BAND_SLOT, why, fpga),
        }
        self.shown.band = Band::None; // also when the image has no REF layer to write
        Some(self.sync_menu(u))
    }

    /// Save -> Reference pressed (the low-battery and host-writing guards passed, main.rs): the save of the Target
    /// slot waits for `poll_save`. false = refused (the read-out is taken), nothing waits.
    #[unsafe(link_section = ".text.slow.ref_request_save")]
    #[inline(never)]
    #[must_use]
    pub fn request_save(&mut self, u: &UserSettings, ms: u32, readout: &'static ReadOut) -> bool {
        let slot = (u.get(Setting::RefSlot) as usize).min(SLOTS - 1) as u8;
        let held = self.save.take().map(|p| p.claim);
        let Some(claim) = held.or_else(|| readout.claim(Holder::RefSave)) else {
            return false;
        };
        let source = u.get(Setting::RefSource) & 1;
        let probe = u.get([Setting::Ch1Probe, Setting::Ch2Probe][source as usize]);
        self.save = Some(PendingSave { slot, source, probe, since_ms: ms, claim });
        true
    }

    /// A Save waits: the shadow loop starts no new run (the shown trace must stay).
    pub fn save_waiting(&self) -> bool {
        self.save.is_some()
    }

    /// Every pass: a pending Save once the shown frame is settled. Refused "No wave" when no
    /// acquisition is set up or the channel is off or shows no trace; one NREF.BIN cluster, then
    /// the Display On path of that slot.
    /// Returns how the save ended (None = still waiting or none pending; Some: the caller redraws),
    /// with the Display write when the saved slot was shown (the caller applies it).
    #[unsafe(link_section = ".text.slow.ref_poll_save")]
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // cold, fw crate at "s" (the hot path keeps s)
    pub fn poll_save(
        &mut self,
        shadow: &impl ShadowRun,
        acq_setup: Option<&Setup>,
        u: &UserSettings,
        ms: u32,
        drive: &mut impl Lend,
        fpga: &mut impl Bus,
    ) -> Option<SaveEnd> {
        let p = self.save.take()?; // put back at the two waiting exits
        if !scope_image(fpga) {
            // not this map's image: no REF layer to show the record on, so it is not written either
            // (the Display On path after a write would only end in "Read error")
            return Some(SaveEnd::note(RefSaved::Missing(Missing::NoLayer)));
        }
        let waited = ms.wrapping_sub(p.since_ms) >= SAVE_WAIT_MS;
        if !shadow.settled() {
            if waited {
                return Some(SaveEnd::note(RefSaved::NoWave));
            }
            self.save = Some(p);
            return None;
        }
        let ch = p.source as usize;
        let trace = &shadow.spans()[ch];
        // the trace of an older setup keeps its own range and time base: it is what the screen shows
        let (Some(now), Some(s)) = (acq_setup, shadow.setup()) else {
            return Some(SaveEnd::note(RefSaved::NoWave));
        };
        if !(now.ch[ch].on && s.ch[ch].on && trace.iter().any(|c| *c != EMPTY)) {
            return Some(SaveEnd::note(RefSaved::NoWave));
        }
        let info = Info { source: p.source, range: s.ch[ch].range, tb: s.tb, probe: p.probe };
        let unavailable = self.unavailable();
        let (Some(store), true) = (self.store.as_mut(), drive.present()) else {
            return Some(SaveEnd::note(RefSaved::Missing(unavailable)));
        };
        let slot = p.slot as usize;
        let written = drive
            .lend(|d, buf| {
                if !refwave::encode(&info, trace, buf) {
                    return Err(RefSaved::NoWave); // a span out of the plot rows: never write a record a load rejects
                }
                store.save_slot(d, buf, slot).map_err(|_| RefSaved::WriteError)
            })
            .ok();
        let mut menu = None;
        let note = match written {
            None if !waited => {
                self.save = Some(p); // a host transfer holds the buffer: next pass
                return None;
            }
            None => RefSaved::Missing(Missing::UsbBusy),
            Some(Err(e)) => e,
            Some(Ok(())) => {
                // The recall path shows it (Display On of this slot, read back from the file)
                self.show_slot(slot, drive, fpga);
                menu = Some(self.sync_menu(u));
                if self.shown.info(slot).is_some() {
                    RefSaved::Shown
                } else {
                    RefSaved::Missing(Missing::ReadError)
                }
            }
        };
        Some(SaveEnd { note, menu })
    }

    /// The shown slots' words (mask bit n = R(n+1)) read from NREF.BIN into the shadow arena (4 x
    /// 600 B), as the refs of fpgamap::glass::compose::Layers, borrowed from the shadow arena
    /// `words` (Shadow::compare_bufs; no run starts while they live; the SHADOW? compare). Err when
    /// the arena is not free (Shadow::ref_arena) or the drive cannot be read. A slot whose record
    /// does not decode any more stays None (the compare then shows the difference).
    #[unsafe(link_section = ".text.slow.ref_words_into_arena")]
    #[inline(never)]
    pub fn ref_words_into_arena<'a>(
        &mut self,
        mask: u8,
        words: Result<&'a mut fpgamap::shadow::RefWords, &'static str>,
        drive: &mut impl Lend,
    ) -> Result<[Option<&'a [u16; COLS]>; SLOTS], &'static str> {
        let mut refs = [None; SLOTS];
        if mask == 0 {
            return Ok(refs);
        }
        let arena = words?;
        let unavailable = self.unavailable();
        let (Some(store), true) = (self.store.as_mut(), drive.present()) else {
            return Err(unavailable.text());
        };
        for (slot, (words, out)) in
            arena.iter_mut().zip(refs.iter_mut()).enumerate().filter(|(s, _)| mask >> s & 1 != 0)
        {
            let found = load_slot(store, drive, slot, |_, buf| {
                for (w, v) in words.iter_mut().zip(refwave::words(buf)) {
                    *w = v;
                }
            });
            if found.map_err(LoadFail::text)?.is_ok() {
                *out = Some(&*words);
            }
        }
        Ok(refs)
    }

    /// `REF?`: the shown mask, then per slot empty or its NREF.BIN header with the CRC-32 of the 300 words in
    /// the file, up to the first failure. The fw formats `REF mask <hex> [ R<n> - | R<n> format | R<n> lost | R<n> CH<s>
    /// range <r> tb <t> probe <p> crc <hex>]... [ ERR <why>]` from it.
    #[unsafe(link_section = ".text.slow.ref_query")]
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn query(&mut self, drive: &mut impl Lend) -> RefQuery {
        let mut q = RefQuery {
            mask: self.shown.mask(),
            slots: [Err(Stale::Empty); SLOTS],
            read: 0,
            err: None,
        };
        let unavailable = self.unavailable();
        match (self.store.as_mut(), drive.present()) {
            (Some(store), true) => {
                for slot in 0..SLOTS {
                    let r = load_slot(store, drive, slot, |i, buf| SlotInfo {
                        source: i.source,
                        range: i.range,
                        tb: i.tb,
                        probe: i.probe,
                        crc: refwave::words_crc(buf),
                    });
                    match r.map_err(LoadFail::text) {
                        Ok(info) => {
                            q.slots[slot] = info;
                            q.read = slot + 1;
                        }
                        Err(e) => {
                            q.err = Some(e);
                            break;
                        }
                    }
                }
            }
            _ => q.err = Some(unavailable.text()),
        }
        q
    }
}

impl Default for RefIo {
    fn default() -> Self {
        Self::new()
    }
}
