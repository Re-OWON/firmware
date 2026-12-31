//! Reference waveforms R1 to R4 (Save -> Reference), host-testable: the slots' state machine over a
//! lent drive and an FPGA bus, no hardware access of its own. Record and upload =
//! `fpgamap::refwave`, the file SYSTEM/NREF.BIN = `settings::nref`, the shown state =
//! `scope_core::ref_shown`. File access only through the lent MSC block (`Lend`). Generic over the
//! drive, the FPGA bus and the take run (`TakeRunView`). Display and Save rules: README.md, section
//! "refs".
use fat::Sector;

use fpgamap::refwave;
use scope_core::ref_shown::{
    BAND_SLOT, Band, Missing, RefKey, RefMenuWrite, RefSaved, RefShown, ShownRef,
};
use scope_core::refwave::{COLS, Info, SLOTS, SpectrumView, Stale};
use scope_core::user::{Setting, UserSettings};
use settings::Error;
use settings::nref::RefStore;

use crate::Lend;
use fpgamap::Bus;
use fpgamap::image::scope_image;
use fpgamap::take_run::{TakeRunner, ViewKey};
use scope_core::channel::ChannelId;
use scope_core::fft;
use scope_core::readout::{Claim, Holder, ReadOut};
use scope_core::setup::Setup;
use scope_core::spans::{EMPTY, Span};
use scope_core::timebase::Tb;

/// What `RefIo::key_event` hands back: the LOOP? exempt flag, the redraw request and the menu write
/// of the re-sync (the caller applies it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    /// The drive or the FPGA REF layer was accessed.
    pub io: bool,
    /// The screen changed: the caller asks for a redraw.
    pub redraw: bool,
    /// Reference > Display write (None = the key left the menu values alone).
    pub menu: Option<RefMenuWrite>,
}

/// What `RefIo::poll_save` hands back when a Save ended: how, and the Display write when the slot
/// was shown.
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

/// One lend that loads slot `slot` of NREF.BIN into the lent block: `f` runs on a valid record (its
/// info and the block with the words) = Ok(its result); a slot without a record = Err(why).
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

/// What a Save reads of the take loop (fw: fpgamap::take_run::TakeRunner; host tests: a fake run).
pub trait TakeRunView {
    /// The screen shows a whole frame and no finished frame waits for its upload.
    fn settled(&self) -> bool;
    /// The setup the shown trace was taken with (None: no run finished yet).
    fn setup(&self) -> Option<&Setup>;
    /// The time base the shown trace was drawn with (a held record is looked at with another one
    /// than its own, `RecordView::view`).
    fn picture_tb(&self) -> Option<Tb>;
    /// The shown spans of `ch`, without its `tips`.
    fn trace(&self, ch: ChannelId) -> &[Span];
    /// What `Span::with_tip` joins to them: the tips of the marked spikes; empty = none.
    fn tips(&self) -> &[Span];
    /// The source and the view of the spectrum `trace` of `ch` is; None = a time trace.
    fn spectrum(&self, ch: ChannelId) -> Option<(fft::Source, SpectrumView)>;
    /// Another one after every change of `spectrum`.
    fn view_key(&self) -> ViewKey;
}

impl TakeRunView for TakeRunner<'_> {
    fn settled(&self) -> bool {
        !self.spans_owed() && self.shown_all_valid()
    }
    fn setup(&self) -> Option<&Setup> {
        self.shown_setup()
    }
    fn picture_tb(&self) -> Option<Tb> {
        self.shown_tb()
    }
    fn trace(&self, ch: ChannelId) -> &[Span] {
        self.shown_trace(ch)
    }
    fn tips(&self) -> &[Span] {
        self.shown_tips()
    }
    fn spectrum(&self, ch: ChannelId) -> Option<(fft::Source, SpectrumView)> {
        self.shown_spectrum(ch)
    }
    #[inline(always)] // a load, asked in every pass
    fn view_key(&self) -> ViewKey {
        self.shown_view_key()
    }
}

/// Longest wait of a Save for a finished frame on its way to the screen (one LCD frame) or a host
/// transfer holding the drive buffer.
const SAVE_WAIT_MS: u32 = 1000;

/// SHADOW? compare with REF shown: the mask of the slots in the model (`Ok`), or why the compare
/// models no REF; the fw formats the ` ref ..` tail (fw ref_io `write_compare_refs`).
pub fn compare_have(
    refs: &Result<[Option<&[u16; COLS]>; SLOTS], &'static str>,
) -> Result<u8, &'static str> {
    match refs {
        Ok(r) => Ok(r.iter().enumerate().fold(0, |m, (n, w)| m | u8::from(w.is_some()) << n)),
        Err(why) => Err(why),
    }
}

/// The data of a `REF?` reply; the fw formats the line (fw `file_reply`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RefQuery {
    /// The shown slots.
    pub mask: u8,
    /// Per slot read: its header and the `scope_core::refwave::words_crc` of its words, or why it
    /// holds none; only the first `read` entries were read.
    pub slots: [Result<(Info, u32), Stale>; SLOTS],
    pub read: usize,
    /// Why the read stopped at slot `read`, or why there is no store (`Missing::text`).
    pub err: Option<&'static str>,
}

impl RefQuery {
    /// The slots read before the first failure.
    pub fn read_slots(&self) -> &[Result<(Info, u32), Stale>] {
        &self.slots[..self.read]
    }
}

/// A Save that waits (`RefIo::poll_save`): the choices at the press and the request ms.
struct PendingSave {
    slot: u8,
    /// The channel whose place on the screen is saved.
    lane: ChannelId,
    /// The Probe options of the channels (user::PROBE_FACTOR index).
    probes: [u8; 2],
    since_ms: u32,
    /// The RefSave claim of the read-out arbiter: the take loop starts no run while it holds.
    claim: Claim<'static>,
}

/// The writers of the shown REF state: every ref_shown::RefShown change that writes the FPGA REF
/// layer (fpgamap::refwave); ui reads the state only. Called by `RefIo` (main loop). Free
/// functions: `RefShown` is a type of fpgamap, a trait here would only add methods to it.
pub(crate) mod shown_write {
    use super::*;

    /// Display On / the end of a Save: upload slot `slot` (refwave::upload) and show it with
    /// `what`; a spectrum is not drawn before `RefIo::follow_view`.
    pub fn show<B: Bus>(
        shown: &mut RefShown,
        bus: &mut B,
        slot: usize,
        what: ShownRef,
        words: impl IntoIterator<Item = u16>,
    ) {
        refwave::upload(bus, shown.fpga_mask(), slot, words);
        shown.set_shown(slot, what);
        if matches!(what, ShownRef::HiddenSpectrum(_)) {
            refwave::show_only(bus, shown.fpga_mask());
        }
    }

    /// Hold = Mask has a band: draw it in R4 with one upload (`words`, 300 columns); R4's own state
    /// (mask, info) is kept for `band_end`.
    pub fn band_show<B: Bus>(
        shown: &mut RefShown,
        bus: &mut B,
        words: impl IntoIterator<Item = u16>,
    ) {
        refwave::upload(bus, shown.drawn_mask(), BAND_SLOT, words);
        shown.set_band_on();
    }

    /// Mask left: the band goes from the screen. R4 not shown before: true = nothing more to do. R4
    /// shown before: false until `show` or `hide` of R4 (`Band::Reload`), the caller reloads its
    /// words from NREF.BIN (`RefIo::mask_band_end`).
    pub fn band_end<B: Bus>(shown: &mut RefShown, bus: &mut B) -> bool {
        if shown.leave_band() == Band::On {
            refwave::hide(bus, shown.drawn_mask(), BAND_SLOT);
        }
        shown.band() != Band::Reload
    }

    /// Display Off: one ref_show write with the slot's bit cleared (no file access).
    pub fn hide<B: Bus>(shown: &mut RefShown, bus: &mut B, slot: usize) {
        refwave::hide(bus, shown.fpga_mask(), slot);
        shown.set_hidden(slot);
    }

    /// After every FPGA image load / slot switch and at boot: mask 0, ref_show = 0 written once (an
    /// MCU reset keeps a running FPGA image and its REF layer). `bus` = None when the loaded image
    /// is not this map's (no REF registers): the state is cleared, nothing written.
    pub fn image_loaded<B: Bus>(shown: &mut RefShown, bus: Option<&mut B>) {
        *shown = RefShown::new();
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
    /// The views of the saved spectra among the shown slots.
    views: [Option<SpectrumView>; SLOTS],
    /// The view the shown slots were last compared with; None = a slot was loaded since.
    followed: Option<ViewKey>,
}

impl RefIo {
    pub const fn new() -> RefIo {
        RefIo {
            store: None,
            cause: Missing::NoDrive,
            save: None,
            shown: RefShown::new(),
            views: [None; SLOTS],
            followed: None,
        }
    }

    /// Boot only, before USB connects (may create SYSTEM/NREF.BIN), right after Saver::open with
    /// the same lent MSC block. No store: every Display On / Save / `REF?` names the cause
    /// (`Missing`): no flash, a drive that does not mount, no room to create the file, a file of
    /// another size. The drive and the file stay as found.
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

    /// Why there is no usable store now: the open cause, or "No drive" when the drive went away
    /// since.
    fn unavailable(&self) -> Missing {
        if self.store.is_some() { Missing::NoDrive } else { self.cause }
    }

    /// The shown REF state (main loop only).
    pub fn shown(&self) -> &RefShown {
        &self.shown
    }

    /// Neither the shown view nor a slot changed since `follow_view`.
    #[inline(always)] // part of the hot stub
    pub fn view_followed(&self, take_run: &impl TakeRunView) -> bool {
        self.followed == Some(take_run.view_key())
    }

    /// The view or a slot changed: a saved spectrum is drawn only over a spectrum of its own view.
    #[inline(never)] // `files_body` is built for speed
    #[cfg_attr(target_os = "none", optimize(size))]
    pub fn follow_view(&mut self, take_run: &impl TakeRunView, fpga: &mut impl Bus) {
        self.followed = Some(take_run.view_key());
        // the CH2 lane holds a spectrum in every view with one
        let view = take_run.spectrum(ChannelId::Ch2).map(|(_, view)| view);
        let before = self.shown.fpga_mask();
        self.shown.draw_spectra(self.views.iter().map(|saved| *saved == view));
        if self.shown.fpga_mask() != before {
            refwave::show_only(fpga, self.shown.fpga_mask());
        }
    }

    /// Reference > Display = the mask bit of Reference > Target: after a Target change, after every
    /// menu value replace (recall, Default, Factory, SCPI) and at boot; a "No waveform saved" line
    /// of another slot ends here. Returns the Display write (the caller applies it:
    /// `App::apply_ref_menu`).
    pub fn sync_menu(&mut self, u: &UserSettings) -> RefMenuWrite {
        self.shown.sync_menu(u)
    }

    /// The menu bar closed by the menu time (main loop, Menu::tick): the "No waveform saved" line
    /// ends with it (a key that leaves the Reference menu goes through `RefIo::key_event`).
    #[inline(never)]
    pub fn menu_closed(&mut self) {
        self.shown.menu_seen(false); // the caller redraws (the bar closed)
    }

    /// After every FPGA image load (RELOAD) and at boot: nothing shown, ref_show = 0 written once
    /// (only on this map's image: another image has no REF registers there), a pending Save
    /// dropped, the menu re-synced. Returns the Display write (the caller applies it).
    #[inline(never)]
    pub fn image_loaded(&mut self, fpga: &mut impl Bus, u: &UserSettings) -> RefMenuWrite {
        self.save = None;
        let scope = scope_image(fpga);
        shown_write::image_loaded(&mut self.shown, scope.then_some(&mut *fpga));
        self.sync_menu(u)
    }

    /// A menu key: Target -> re-sync Display; Display On -> `show_slot`, Off -> one ref_show write.
    /// The result says whether the drive or the FPGA REF layer was accessed (LOOP? exempt pass),
    /// whether the screen changed, and carries the Display write of the re-sync (the caller applies
    /// it).
    #[inline(never)]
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
                    shown_write::hide(&mut self.shown, &mut *fpga, slot);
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

    /// Display On of `slot` (also the end of a Save): load the slot from NREF.BIN into the lent
    /// block, upload its words from there (refwave::upload) and set its mask bit; nothing found ->
    /// the bit stays 0 and the info line says why.
    fn show_slot(&mut self, slot: usize, drive: &mut impl Lend, fpga: &mut impl Bus) {
        if let Err(why) = self.load_shown(slot, drive, fpga) {
            self.not_loaded(slot, why, fpga);
        }
    }

    /// Slot `slot` from NREF.BIN to the FPGA REF layer and shown; Err = why it was not, nothing
    /// changed.
    fn load_shown(
        &mut self,
        slot: usize,
        drive: &mut impl Lend,
        fpga: &mut impl Bus,
    ) -> Result<(), Missing> {
        let (shown, view) = (&mut self.shown, &mut self.views[slot.min(SLOTS - 1)]);
        self.followed = None;
        let unavailable = if self.store.is_some() { Missing::NoDrive } else { self.cause };
        match (self.store.as_mut(), drive.present()) {
            _ if !scope_image(fpga) => Err(Missing::NoLayer),
            (Some(store), true) => {
                match load_slot(store, drive, slot, |info, buf| {
                    *view = scope_core::refwave::spectrum(buf);
                    let what = match view {
                        Some(v) => ShownRef::HiddenSpectrum(v.hz_per_div()),
                        None => ShownRef::Trace(info),
                    };
                    shown_write::show(
                        shown,
                        &mut *fpga,
                        slot,
                        what,
                        scope_core::refwave::words(buf),
                    );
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
        if self.shown.slot(slot).is_some() && why != Missing::NoLayer {
            shown_write::hide(&mut self.shown, fpga, slot);
        }
        self.shown.not_shown(slot, why);
    }

    /// Hold = Mask has a band (`words`, 300 columns, the first frame's widened span): one upload to
    /// R4, no file access (NREF.BIN is not written). Only the scope image has the REF layer. true =
    /// uploaded.
    #[inline(never)]
    pub fn mask_band_show(
        &mut self,
        fpga: &mut impl Bus,
        words: impl IntoIterator<Item = u16>,
    ) -> bool {
        let ok = scope_image(fpga);
        if ok {
            shown_write::band_show(&mut self.shown, &mut *fpga, words);
        }
        ok
    }

    /// Mask is off: the band leaves R4 and R4's previous shown state returns (R4 not shown =
    /// hidden; shown = its words reloaded from NREF.BIN by the Display On path, which reads the
    /// file only, no write). Called every pass until `Band::None`: a host transfer that holds the
    /// drive only delays the reload. Some = R4 is back or cannot be read any more: the Display
    /// write (the caller applies it and redraws).
    #[inline(never)]
    pub fn mask_band_end(
        &mut self,
        u: &UserSettings,
        drive: &mut impl Lend,
        fpga: &mut impl Bus,
    ) -> Option<RefMenuWrite> {
        if shown_write::band_end(&mut self.shown, &mut *fpga) {
            return None;
        }
        match self.load_shown(BAND_SLOT, drive, fpga) {
            Ok(()) => {}
            Err(Missing::UsbBusy) => return None,
            Err(why) => self.not_loaded(BAND_SLOT, why, fpga),
        }
        self.shown.end_reload(); // also when the image has no REF layer to write
        Some(self.sync_menu(u))
    }

    /// Save -> Reference pressed (the low-battery and host-writing guards passed, main.rs): the
    /// save of the Target slot waits for `poll_save`. false = refused (the read-out is taken),
    /// nothing waits.
    #[inline(never)]
    #[must_use]
    pub fn request_save(&mut self, u: &UserSettings, ms: u32, readout: &'static ReadOut) -> bool {
        let slot = (u.get(Setting::RefSlot) as usize).min(SLOTS - 1) as u8;
        let held = self.save.take().map(|p| p.claim);
        let Some(claim) = held.or_else(|| readout.claim(Holder::RefSave)) else {
            return false;
        };
        let lane = ChannelId::of(u.get(Setting::RefSource) & 1 != 0);
        let probes = [Setting::Ch1Probe, Setting::Ch2Probe].map(|probe| u.get(probe));
        self.save = Some(PendingSave { slot, lane, probes, since_ms: ms, claim });
        true
    }

    /// A Save waits: the take loop starts no new run (the shown trace must stay).
    pub fn save_waiting(&self) -> bool {
        self.save.is_some()
    }

    /// Every pass: a pending Save once the shown frame is settled. Refused "No wave" when no
    /// acquisition is set up or the channel of the trace is off (of a spectrum its source, with
    /// Math both channels) or no trace is there; one NREF.BIN cluster, then the Display On path of
    /// that slot.
    /// Returns how the save ended (None = still waiting or none pending; Some: the caller redraws),
    /// with the Display write when the saved slot was shown (the caller applies it).
    #[inline(never)]
    pub fn poll_save(
        &mut self,
        take_run: &impl TakeRunView,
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
        if !take_run.settled() {
            if waited {
                return Some(SaveEnd::note(RefSaved::NoWave));
            }
            self.save = Some(p);
            return None;
        }
        let trace = take_run.trace(p.lane);
        let spectrum = take_run.spectrum(p.lane);
        // the channel in the header of the record, and the other one that must be on
        let (of, with) = match spectrum {
            None | Some((fft::Source::Both { .. }, _)) => (p.lane, p.lane),
            Some((fft::Source::Ch1, _)) => (ChannelId::Ch1, ChannelId::Ch1),
            Some((fft::Source::Ch2, _)) => (ChannelId::Ch2, ChannelId::Ch2),
            // the header has no Math; nothing on the screen names the channel of a spectrum
            Some((fft::Source::Math, _)) => (ChannelId::Ch2, ChannelId::Ch1),
        };
        // the trace of an older setup keeps its own range and time base: it is what the screen
        // shows
        let (Some(now), Some(s), Some(tb)) = (acq_setup, take_run.setup(), take_run.picture_tb())
        else {
            return Some(SaveEnd::note(RefSaved::NoWave));
        };
        let on = |setup: &Setup| setup.ch[of as usize].on && setup.ch[with as usize].on;
        if !(on(now) && on(s) && trace.iter().any(|c| *c != EMPTY)) {
            return Some(SaveEnd::note(RefSaved::NoWave));
        }
        let (range, probe) = (s.ch[of as usize].range, p.probes[of as usize]);
        let info = Info { source: of as u8, range, tb, probe };
        let unavailable = self.unavailable();
        let (Some(store), true) = (self.store.as_mut(), drive.present()) else {
            return Some(SaveEnd::note(RefSaved::Missing(unavailable)));
        };
        let slot = p.slot as usize;
        let written = drive
            .lend(|d, buf| {
                store.settle(d, buf).map_err(|_| RefSaved::WriteError)?;
                if !scope_core::refwave::encode(&info, trace, take_run.tips(), buf) {
                    // a span out of the plot rows: never write a record a load rejects
                    return Err(RefSaved::NoWave);
                }
                if let Some((_, view)) = &spectrum {
                    scope_core::refwave::encode_spectrum(view, buf);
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
                if self.shown.slot(slot).is_some() {
                    RefSaved::Shown
                } else {
                    RefSaved::Missing(Missing::ReadError)
                }
            }
        };
        Some(SaveEnd { note, menu })
    }

    /// The shown slots' words (mask bit n = R(n+1)) read from NREF.BIN into the take-run arena (4 x
    /// 600 B), as the refs of fpgamap::glass::compose::Layers, borrowed from the take-run arena
    /// (TakeRunner::compare_bufs; no run starts while they live; the SHADOW? compare). Err when the
    /// drive cannot be read. A slot whose record does not decode any more stays None (the compare
    /// then shows the difference).
    #[inline(never)]
    pub fn ref_words_into_arena<'a>(
        &mut self,
        mask: u8,
        arena: &'a mut fpgamap::take_run::RefWords,
        drive: &mut impl Lend,
    ) -> Result<[Option<&'a [u16; COLS]>; SLOTS], &'static str> {
        let mut refs = [None; SLOTS];
        let unavailable = self.unavailable();
        let (Some(store), true) = (self.store.as_mut(), drive.present()) else {
            return Err(unavailable.text());
        };
        for (slot, (words, out)) in
            arena.iter_mut().zip(refs.iter_mut()).enumerate().filter(|(s, _)| mask >> s & 1 != 0)
        {
            let found = load_slot(store, drive, slot, |_, buf| {
                for (w, v) in words.iter_mut().zip(scope_core::refwave::words(buf)) {
                    *w = v;
                }
            });
            if found.map_err(LoadFail::text)?.is_ok() {
                *out = Some(&*words);
            }
        }
        Ok(refs)
    }

    /// `REF?`: the shown mask, then per slot empty or its NREF.BIN header with the CRC32 of the 300
    /// words in the file, up to the first failure. The fw formats `REF mask <hex>`, then per slot
    /// `[ R<n> -` | `R<n> format` | `R<n> lost` |
    /// `R<n> CH<s> range <r> tb <t> probe <p> crc <hex>]...`, then `[ ERR <why>]` from it.
    #[inline(never)]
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
                    let r = load_slot(store, drive, slot, |i, buf| {
                        (i, scope_core::refwave::words_crc(buf))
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
