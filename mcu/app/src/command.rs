//! The one path from "a key / SCPI / the console asked for X" to "registers written": the front-ends turn
//! their input into `Command`s and `App::apply` carries them out over the bus and the fw's ports (acquisition engine,
//! generator, shadow FFT view). The key front-end (`App::key_after_menu`, `App::mode_key`) and the Trigger Center wait
//! live here too; the SCPI front-end is `scpi_link`.
//!
//! `App` owns the application state (the fw keeps one value in its owners): the user Setup, the
//! shown Setup, the last measure results, the autoset run, the Trigger Center wait, the screen mode, the DMM link
//! request and the generator screen state.
use crate::acquisition::{AUTOSET_UPDATES, AutosetRun};
use crate::controls::{
    self, Chord, Focus, Means, RemoteEvent, arrow_of, chord_of_key, fft_item_store, fft_key,
    fft_math_guard, focus, menu_choices, source_extremes, trigger_center,
};
use crate::scpi_tree::Mode;
use core::fmt;
use fpgamap::acq::Depth;
use fpgamap::fft::Fft;
use fpgamap::gen::Gen;
use fpgamap::gen_settings::{
    GenSettings, LoadGate, TYPE_COUNT, TYPE_PAIR_ARB0, load_gate, type_fallback,
};
use fpgamap::measure::Update;
use fpgamap::start::Setup;
use ui::gen_screen::GenUi;
use ui::menu::{Act, Event, Key, Menu, UserSettings};
use ui::note::Note;
use ui::refs::RefMenuWrite;

/// The DMM link follows a mode change: the fw's DMM service consumes the request.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum DmmRequest {
    Enter,
    Leave,
}

/// The trigger-centre chord waiting for its second key (`pending`) and when it times out.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct CentreWait {
    pub pending: bool,
    pub deadline_ms: u32,
}

/// The shadow loop's FFT view as the application sees it (fw: shadow::Shadow).
pub trait FftView {
    /// The view config (None = no view set yet).
    fn fft_view(&self) -> Option<Fft>;
    /// A new view config (a start change restarts the trace).
    fn set_fft_view(&mut self, view: &Fft);
    /// The record depth override (console SHADOW DEPTH), None = the menu's.
    fn depth(&self) -> Option<Depth>;
}

/// The fw's shadow holds the view config and the depth override (moved here from the fw, orphan rule).
impl FftView for fpgamap::shadow::Shadow<'_> {
    fn fft_view(&self) -> Option<Fft> {
        self.fft_view_cfg()
    }
    fn set_fft_view(&mut self, view: &Fft) {
        fpgamap::shadow::Shadow::set_fft_view(self, view);
    }
    fn depth(&self) -> Option<Depth> {
        fpgamap::shadow::Shadow::depth(self)
    }
}

/// The acquisition engine and the shadow loop as the application sees them (fw: acquire::Acquire over `&FpgaBus` +
/// shadow::Shadow); the FFT view is the `FftView` supertrait.
pub trait Ports: FftView {
    /// The engine's start result (fw: acquire::Outcome; replies name its variants).
    type Outcome;
    /// Write `setup` and start the acquisition (fw: Acquire::start). Called by `start_shown` only.
    fn start(&mut self, setup: &Setup) -> Self::Outcome;
    /// The outcome is a started acquisition.
    fn started(outcome: &Self::Outcome) -> bool;
    /// A horizontal-position-only change on a held record: pan the shown record (fw: Acquire::pan); None = running,
    /// the caller restarts.
    fn pan(&mut self, shown: &Setup, user: &mut Setup) -> Option<Setup>;
    /// Force a trigger on the started acquisition (fw: the register write of `fpgamap::start`, on the port's bus).
    fn force(&mut self);
    /// The running means of the trigger sources (AC trigger level reference).
    fn trig_means(&self) -> Means;
    /// The shown record is held (stopped or a finished Single).
    fn held(&mut self, shown: &Setup) -> bool;
    /// RUN/STOP on a started acquisition (running -> stopped, held -> running); `shown` follows a resume's split.
    fn run_stop(&mut self, shown: &mut Setup);
    /// Show segment `k` of the held segmented record `shown` (fw: `Acquire::select_segment` with a Console
    /// claim that preempts the shadow loop run). False = nothing written (not held, not segmented, `k` not finished).
    fn select_segment(&mut self, shown: &Setup, k: u8) -> bool;
    /// The generator calibration's open-circuit limit (None = no calibration).
    fn gen_cal(&self) -> Option<fpgamap::gen::GenCal>;
    /// Generator output: Some = configure and switch on, None = off. Ok carries the written registers (None = off);
    /// Err = the reason id (gen_result).
    fn set_gen(&mut self, g: Option<&Gen>) -> Result<Option<fpgamap::gen::GenRegs>, u16>;
    /// Generator output on the same table: new frequency / level only.
    fn retune_gen(&mut self, g: &Gen) -> Result<(), u16>;
    /// An arbitrary-wave file load runs (fw: files::arb `Link::running`). `GenSettings` edits that only write
    /// settings are refused meanwhile (`fpgamap::gen_settings::load_gate`).
    fn arb_loading(&self) -> bool {
        false
    }
    /// The calibration master record (None = it does not parse): the Self-cal model's reference.
    fn cal_master(&self) -> Option<fpgamap::fe::Cal>;
    /// The Self-cal correction in force (the next start applies it on top of the master).
    fn set_correction(&mut self, c: &fpgamap::selfcal::Correction);
}

/// The application's error (a failed generator write: its SCPI error).
pub type AppError = scpi::Error;

/// What `App::apply` did. The screen bands come from its values (ui::screen::dirty); `redraw` says the shown state
/// changed (acted, or an error note) for callers outside the band sweep.
#[derive(Clone, Copy, PartialEq, Debug)]
#[must_use]
pub struct Outcome {
    pub acted: bool,
    pub redraw: bool,
    pub error: Option<AppError>,
}

/// What the front-ends ask the application for.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Command<'a> {
    /// The user Setup becomes this (SCPI settings); a change restarts a running acquisition (`restart_with`).
    SetUser(Setup),
    /// The key policy changed the user Setup in place (menu apply, arrow, chord, centring): `restart_with`.
    UserChanged,
    /// SCPI Measure > Decode options (`Op::Decode`): as the menu's Decode fields, the fw reads them when it draws / decodes.
    SetDecode(fpgamap::decode_menu::DecodeOptions),
    /// Scope / DMM / GEN screen (Mode key, `:MODe`).
    Mode(Mode),
    /// SCPI menu values (`Op::Menu`, `Menu::values` order): the user's choices become these (`ui::menu::load_values`).
    /// The fw's follow-ups of a menu change run after it (`App::apply_ref_menu`). acted = true.
    MenuValues(&'a [u8; ui::menu::SETTINGS]),
    /// `*RST` (`UserSettings::reset`), ahead of the message's own ops. An FFT view of the Math
    /// stream goes to CH1.
    ResetChoices,
    /// RUN/STOP key: toggle a started acquisition.
    RunStopToggle,
    /// `:RUNning RUN|STOP`: a started acquisition to the asked held state.
    RunStop { stop: bool },
    /// AUTO key / `:AUToseton` on a started acquisition: start the autoset passes; `ms` = now.
    Autoset { ms: u32 },
    /// A key other than AUTO ended a running autoset; `changed` = that key already restarted with the user Setup.
    AutosetEndKey { changed: bool },
    /// A remote change ended a running autoset; `setup` = the change carries a Setup (that restarts by itself).
    AutosetEndRemote { setup: bool },
    /// Trigger Force on a started acquisition.
    Force,
    /// `:ACQuire:SEGMents:INDex k`: show segment k of the held segmented record (`Ports::select_segment`);
    /// Err(-221) when it refuses (the record changed since the message was read).
    SelectSegment { k: u8 },
    /// A remote stop / resume / setup change seen by a pending Trigger Center chord.
    Remote(RemoteEvent),
    /// The generator settings become this (`:GEN...`): off, retune on the same table, or a new configuration.
    Gen(GenSettings),
    /// Generator output off with the GEN screen in step (a fresh FPGA configuration powers up with the output on; Self-cal
    /// needs idle inputs). Not clean image: nothing written.
    GenOff,
    /// One key on the GEN screen: output changes go to the generator (digit edits on the same table: retune, no gap). A
    /// failed write turns the output off with the reason on the screen (`gen_result`; a key: the note is the report).
    /// acted = a GEN key.
    GenKey(Key),
    /// Console `GEN`: the setting goes through the GEN screen's state (limits = the generator calibration's), so the
    /// screen shows what was last set by any path; the fw writes what the screen holds (`App::gen_settings`).
    GenTake(Option<Gen>),
    /// Console `GEN` (the whole command): `GenTake`, then the generator write with what the screen holds (a `Bits` pattern
    /// keeps its shape: the screen has no kind for it), a refused write = `GenRefused`. A file load that runs refuses the
    /// edit (`SETTINGS_CONFLICT`, nothing written). The registers written / the refusal: `App::gen_console_result`.
    GenConsole(Option<Gen>),
    /// The file selection found no file or its load failed (the fw pass): the Type (and shape kind) goes back to
    /// the one before the selection (`type_fallback`; built-in 0 when there is none); the fw re-renders the settings. The
    /// next Type key steps from the failed slot (`GenUi::type_failed`): F2 Next walks past a missing ARB<n>.CSV. Only a
    /// selection by a generator key arms that (`arb_by_key`); it ends on a GEN page entry and on a drive change (`drive_changed`).
    GenArbRevert,
    /// The console's generator write failed (reason id): the output is off on the screen too (`gen_result`).
    GenRefused(u16),
    /// Self-cal starts (inputs idle): a running autoset ends, the generator output goes off. The steps are `Start::SelfCalStep`.
    SelfCalStart,
    /// A recalled setting (the Setup `App::load_state` returned) becomes the user Setup; a running
    /// acquisition restarts with it (`Start::Restart`: a running autoset ends). Ok(true) = it restarted.
    Recall(Setup),
}

/// The acquisition start sequences whose engine outcome the caller reports (`App::start`). Every one ends with the
/// engine's start; `acq_setup` follows the outcome.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Start {
    /// Restart with the user Setup (console FFT / SHADOW DEPTH / SCAL CLEAR / SCAL SET / SCAL ABORT, recall): the last
    /// measure results go, a running autoset ends.
    Restart,
    /// Console ACQ: start with this Setup; it becomes the user Setup when the acquisition started; a running autoset ends.
    Acquire(Setup),
    /// An FPGA image is (re)loaded (boot, console RELOAD): the last measure results go, a running autoset ends, a fresh
    /// configuration (`fresh`) gets the generator off (`Command::GenOff`), then the start with the user Setup.
    ImageLoaded { fresh: bool },
    /// One Self-cal step: restart with the model's Setup (its correction is already in force).
    SelfCalStep(Setup),
    /// Self-cal ended (Done / Fail / Cancel / No acq): restart with the user Setup (the stored correction is in force).
    SelfCalEnd,
}

/// What a scope-mode key did beyond the menu (`App::key_after_menu`): RUN/STOP toggled the acquisition, AUTO started the
/// autoset passes. Arrows and chords (acting on the focus) are not named: their reply stays the menu event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyDid {
    Nothing,
    RunStop,
    Autoset,
}

/// The result of `App::key_after_menu`: the redraw request and what the key did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AfterMenu {
    pub redraw: bool,
    pub did: KeyDid,
}

/// One scope-mode key after the menu took it: the press, the menu's `event`, and the focus and the
/// chord (None = no chord, or the menu took the key) as they are before the key acts.
struct ScopeKey {
    press: crate::keyrep::Press,
    event: Event,
    focus: Focus,
    chord: Option<Chord>,
    ms: u32,
}

/// The console `KEY <name> <this>` text: the menu event, except that a key the menu ignored (`Event::Ignored`) which the
/// app then acted on is named by what it did (`RunStop`, `Autoset`), so `Ignored` keeps meaning "nothing happened /
/// no redraw" for those keys.
pub struct KeyReply(pub Event, pub KeyDid);

impl KeyReply {
    /// `RunStop` / `Autoset` when the menu ignored the key and the app acted on it, else `` (the console prints the
    /// menu event then).
    pub const fn done(&self) -> &'static str {
        match (self.0, self.1) {
            (Event::Ignored, KeyDid::RunStop) => "RunStop",
            (Event::Ignored, KeyDid::Autoset) => "Autoset",
            _ => "",
        }
    }
}

impl fmt::Debug for KeyReply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.done() {
            "" => fmt::Debug::fmt(&self.0, f),
            done => f.write_str(done),
        }
    }
}

/// The application state the commands act on: the user Setup, the running acquisition's Setup, the last measurements,
/// the autoset run, the Trigger Center wait, the screen mode, the DMM link request and the generator screen state. The
/// fw keeps one value in its owners; the engine ports (`Ports`) are passed per call.
///
/// The fields are private to this crate; the fw reads them through the getters and changes them only
/// through `apply` / `start` / `autoset_step` and the named setters below (compiler-enforced one command path).
pub struct App {
    /// The user's saved choices (menu option values, measures, decode): the one stored truth of the Setup's
    /// menu-derived fields (`fpgamap::user::put_choices` derives them).
    pub(crate) settings: UserSettings,
    pub(crate) user: Setup,
    pub(crate) acq_setup: Option<Setup>,
    pub(crate) meas_last: [Option<Update>; 2],
    pub(crate) autoset: Option<AutosetRun>,
    pub(crate) centre: CentreWait,
    pub(crate) mode: Mode,
    pub(crate) dmm_request: Option<DmmRequest>,
    /// `restart_with` kept a changed user Setup for RUN on a held record: the front-end shows the note
    /// "Stopped: applies at Run" (`take_stop_note`; key_after_menu and scpi_apply clear it first).
    pub(crate) stop_note: bool,
    /// The generator settings: the GEN screen, SCPI and the console read and change these.
    pub(crate) gen: GenSettings,
    /// The GEN screen's own state: row selection, alternate bits, digit cursors, key notes.
    pub(crate) gen_ui: GenUi,
    /// The last `Command::GenConsole` write: the registers (None = off) or the reason id of the refusal.
    pub(crate) gen_console: Result<Option<fpgamap::gen::GenRegs>, u16>,
    /// The (kind, Type) pair (`GenSettings::type_pair`) before the last change of either (`type_fallback`).
    pub(crate) arb_prev: u8,
    /// The last change of the (kind, Type) pair came from a generator key (not SCPI / the console): only then does a failed
    /// file selection steer the next Type key (`GenUi::type_failed`).
    pub(crate) arb_by_key: bool,
    /// The Self-cal run / its last end (crate::selfcal).
    pub(crate) selfcal: crate::selfcal::SelfCalState,
    /// The frequency-response sweep (crate::bode).
    pub(crate) bode: fpgamap::bode::Sweep,
    /// A remote Gain / Phase / Delay query was asked (`Instrument::pair_asked`, copied by the fw after each message):
    /// the tone is binned for it though no such type is chosen in the Measure menu (`tone_uhz`).
    pub(crate) pair_asked: bool,
}

/// The saved file content of one setup (`App::saved_state`).
pub type SavedState = settings::State<{ ui::menu::SETTINGS }>;

/// `App::load_state` on the choices alone: the boot builds them before the App exists.
pub fn load_settings(
    u: &mut UserSettings,
    st: &SavedState,
    sync: impl FnOnce(&UserSettings) -> RefMenuWrite,
) {
    u.load_decode(&st.menu);
    ui::menu::load_values(u, &st.menu);
    sync(u).apply(u);
    u.set_measures(st.measures);
}

impl App {
    /// The boot state: `settings` = the user's choices (loaded or default), `user` = the user Setup (loaded or default)
    /// with its menu-derived fields from `settings` (`put_choices`), nothing running, scope screen, no request.
    pub fn new(mut user: Setup, settings: UserSettings) -> App {
        fpgamap::user::put_choices(&mut user, &settings.choices());
        App {
            settings,
            user,
            acq_setup: None,
            meas_last: [None; 2],
            autoset: None,
            centre: CentreWait::default(),
            mode: Mode::Osc,
            dmm_request: None,
            stop_note: false,
            gen: GenSettings::new(),
            gen_ui: GenUi::new(),
            gen_console: Ok(None),
            arb_prev: GenSettings::new().type_pair(),
            arb_by_key: false,
            selfcal: crate::selfcal::SelfCalState::Idle,
            bode: fpgamap::bode::Sweep::new(),
            pair_asked: false,
        }
    }

    /// What the last `Command::GenConsole` wrote: the generator registers (None = output off) or the reason id of the
    /// refusal (0 = no generator calibration / master record).
    pub fn gen_console_result(&self) -> Result<Option<fpgamap::gen::GenRegs>, u16> {
        self.gen_console
    }

    /// `Command::GenTake`: the screen state takes the console's setting; a file load that runs refuses a settings edit.
    fn gen_take<P: Ports>(&mut self, ports: &mut P, next: Option<Gen>) -> Result<(), scpi::Error> {
        if let Some(c) = ports.gen_cal() {
            self.gen.set_cal(&c); // the screen limits are the record's, also outside the GEN mode
        }
        let (before, ui_before) = (self.gen, self.gen_ui);
        self.gen_ui.take(&mut self.gen, next.as_ref());
        // GEN OFF always goes through (it ends a running load); a setting that only writes settings waits
        if next.is_some() && load_gate(ports.arb_loading(), &before, &self.gen) == LoadGate::Refuse
        {
            (self.gen, self.gen_ui) = (before, ui_before);
            return Err(scpi::Error::SETTINGS_CONFLICT);
        }
        self.note_type(&before, false);
        Ok(())
    }

    /// `Command::GenConsole`: `gen_take`, then the write with what the screen holds.
    #[cfg_attr(target_os = "none", optimize(size))] // cold: a console command
    fn gen_console_write<P: Ports>(
        &mut self,
        ports: &mut P,
        next: Option<Gen>,
    ) -> Result<(), scpi::Error> {
        self.gen_take(ports, next)?;
        let mut shown = self.gen.gen();
        if let Some(Gen { shape: bits @ fpgamap::gen::Shape::Bits(_), .. }) = next {
            shown.shape = bits; // the screen state holds a sine for it; the output plays the pattern
        }
        self.gen_console = ports.set_gen(next.as_ref().map(|_| &shown));
        if let Err(id) = self.gen_console {
            // the output is off on the screen too
            let _ = gen_result(&mut self.gen, &mut self.gen_ui, Err(id));
        }
        Ok(())
    }

    /// `Command::Gen`: the settings become `next` and the generator follows; the SCPI error of a
    /// refused edit or a failed write.
    #[cfg_attr(target_os = "none", optimize(size))] // cold: a remote command
    fn gen_change<P: Ports>(
        &mut self,
        ports: &mut P,
        next: GenSettings,
    ) -> Result<(), scpi::Error> {
        let before = self.gen;
        if load_gate(ports.arb_loading(), &before, &next) == LoadGate::Refuse {
            return Err(scpi::Error::SETTINGS_CONFLICT); // a file load runs: settings-only writes wait
        }
        self.gen = next;
        // a changed mode / sweep stop / FM deviation moves the amplitude limit
        self.gen.reclamp_levels();
        self.note_type(&before, false);
        self.gen_ui.clamp_sel(&self.gen);
        let result = gen_write(ports, &before, &self.gen);
        match gen_result(&mut self.gen, &mut self.gen_ui, result) {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// `Command::GenKey`: one key on the GEN screen, with its generator write; the screen note is
    /// the report of a refused one. true = a GEN key.
    #[cfg_attr(target_os = "none", optimize(size))] // cold: a key press
    fn gen_screen_key<P: Ports>(&mut self, ports: &mut P, key: Key) -> bool {
        use ui::gen_screen::GenEvent;
        let before = self.gen;
        if self.gen.type_pair() != self.arb_prev {
            // the Type changed since the failed file selection's revert
            self.gen_ui.type_from_end();
        }
        let result = match self.gen_ui.key(&mut self.gen, key) {
            GenEvent::Ignored => return false,
            GenEvent::Redraw => Ok(()),
            GenEvent::Changed | GenEvent::Output(_) => {
                if load_gate(ports.arb_loading(), &before, &self.gen) == LoadGate::Refuse {
                    self.gen = before; // a file load runs: nothing written, the note says so
                    self.gen_ui.note = "Busy";
                    return true;
                }
                self.note_type(&before, true);
                gen_write(ports, &before, &self.gen)
            }
        };
        let _ = gen_result(&mut self.gen, &mut self.gen_ui, result);
        true
    }

    /// `Command::GenArbRevert`: the Type goes back to the one before the failed file selection.
    #[cfg_attr(target_os = "none", optimize(size))] // cold: a failed file selection
    fn gen_type_revert(&mut self) {
        let failed = self.gen.type_pair();
        if failed != self.arb_prev && self.arb_by_key {
            // the next Type key steps on from the failed slot (no trap); a revert of a revert (the
            // landing fails on its replay: failed = arb_prev) keeps the user's first failed slot
            self.gen_ui.type_failed(self.gen.arb());
        }
        let mut to = type_fallback(self.arb_prev, failed);
        if to < TYPE_PAIR_ARB0 {
            // a shape without a Type row: its remembered Type value (a failed file slot) would be
            // the next F1's landing on Arb (the same failure again); the next F1 lands on built-in
            // 0. Arb is the last kind: every pair below its first is another shape
            to -= to % TYPE_COUNT as u8;
        }
        self.gen.set_type_pair(to);
        self.arb_prev = to; // a second failure lands on built-in 0
        self.gen_ui.clamp_sel(&self.gen);
    }

    /// The (kind, Type) the last change left (a file selection that fails goes back to it); `by_key` = a generator key made
    /// the change.
    fn note_type(&mut self, before: &GenSettings, by_key: bool) {
        if before.type_pair() != self.gen.type_pair() {
            self.arb_prev = before.type_pair();
            self.arb_by_key = by_key;
        }
    }

    /// The drive's content changed under the generator (the USB host wrote it: a copied
    /// ARB<n>.CSV):
    /// a failed file selection does not steer the next Type key, so the next one steps from the
    /// shown
    /// slot and reaches the new file.
    pub fn drive_changed(&mut self) {
        self.gen_ui.type_from_end();
    }

    /// The state the saver records: the user Setup, the menu choices and the chosen measures.
    pub fn saved_state(&self) -> SavedState {
        SavedState {
            setup: self.user,
            menu: self.settings.values(),
            measures: self.settings.measures(),
        }
    }

    /// Replaces the menu choices and measures by those of `st` (a recalled state) and returns its
    /// Setup for `Command::Recall`: every field the menu holds (the trigger but its level, too)
    /// comes from the choices, as `App::new` does it at the start. `sync` runs after the values
    /// load and returns the Reference > Display write (= what is shown, ui::refs sync_menu).
    #[cfg_attr(target_os = "none", optimize(size))] // cold: a menu item press
    #[must_use]
    pub fn load_state<V: FftView + ?Sized>(
        &mut self,
        st: &SavedState,
        sync: impl FnOnce(&UserSettings) -> RefMenuWrite,
        view: &V,
        means: Means,
    ) -> Setup {
        load_settings(&mut self.settings, st, sync);
        let mut user = st.setup;
        controls::apply_menu(&mut user, &menu_choices(&self.settings, view), means);
        user
    }

    /// The user's saved choices (menu option values, measures, decode). Written only through `apply`
    /// (`Command::MenuValues`, `SetUser`, `Recall`, the trigger chord), `load_state` and the named setters below.
    pub fn settings(&self) -> &UserSettings {
        &self.settings
    }

    /// A key on the open menu (fw pass keys): the menu edits the choices (`Menu::key`).
    pub fn menu_key(
        &mut self,
        menu: &mut Menu,
        fft: fpgamap::fft::MenuOptions,
        key: Key,
        ms: u32,
    ) -> Event {
        menu.key(&mut self.settings, fft, key, ms)
    }

    /// A key on the menu overlay (fw pass keys; `gen_screen` = the GEN screen is shown): `Menu::overlay_key`.
    pub fn menu_overlay_key(
        &mut self,
        menu: &mut Menu,
        fft: fpgamap::fft::MenuOptions,
        key: Key,
        ms: u32,
        gen_screen: bool,
    ) -> Event {
        menu.overlay_key(&mut self.settings, fft, key, ms, gen_screen)
    }

    /// The data logger runs (fw: log start / its end).
    pub fn set_log_running(&mut self, on: bool) {
        self.settings.set_log_running(on);
    }

    /// SYSTEM/TABLE.BIN differs or is missing (fw: the boot and a restore): the System menu offers Restore.
    pub fn set_table_restore(&mut self, on: bool) {
        self.settings.set_table_restore(on);
    }

    /// The menu's Hold value (fw: a Setup change left Mask -> 0 = Normal).
    pub fn set_hold(&mut self, v: u8) {
        self.settings.set_hold(v);
    }

    /// File no. advances (fw: a screenshot from the Shot key was saved).
    pub fn advance_file_number(&mut self) {
        ui::menu::advance_file_number(&mut self.settings);
    }

    /// The Reference I/O's write-back into the choices (files::refs `key_event` / `poll_save` / `image_loaded` /
    /// `sync_menu` return it): Reference > Display = what is shown.
    pub fn apply_ref_menu(&mut self, w: RefMenuWrite) {
        w.apply(&mut self.settings);
    }

    /// Event list jump: the horizontal position that puts record sample `sample` of the shown record in the
    /// screen centre, clamped like every horizontal move (a held record pans, a running one restarts). false = nothing
    /// started.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // cold, fw crate at "s" (the hot path keeps s)
    pub fn list_jump<P: Ports>(&mut self, ports: &mut P, sample: u32) -> bool {
        let Some(shown) = self.acq_setup else { return false };
        let acq = shown.acq();
        self.user.h_pos_ps =
            fpgamap::decode_table::centre_h_pos_ps(sample, acq.trig_sample(), acq.rate_milli_sps());
        controls::clamp_ranges(&mut self.user, ports.trig_means());
        let _ = self.apply(Command::UserChanged, ports);
        true
    }

    /// The user Setup (menu / SCPI / recall).
    pub fn user(&self) -> &Setup {
        &self.user
    }
    /// The running acquisition's Setup (None = nothing started).
    pub fn acq_setup(&self) -> &Option<Setup> {
        &self.acq_setup
    }
    /// The last measure results per channel.
    pub fn meas_last(&self) -> &[Option<Update>; 2] {
        &self.meas_last
    }
    /// The running autoset, None = none.
    pub fn autoset(&self) -> Option<&AutosetRun> {
        self.autoset.as_ref()
    }
    /// The generator settings (GEN screen, SCPI, console).
    pub fn gen_settings(&self) -> &GenSettings {
        &self.gen
    }
    /// Boot: the saved generator state (settings record, `GenSettings::restore`); false = not a saved form, unchanged.
    pub fn restore_gen(&mut self, g: &fpgamap::gen_settings::GenSaved) -> bool {
        self.gen.restore(g)
    }
    /// The GEN screen's own state.
    pub fn gen_ui(&self) -> &GenUi {
        &self.gen_ui
    }
    /// The Trigger Center wait.
    pub fn centre(&self) -> CentreWait {
        self.centre
    }
    /// The screen mode.
    pub fn mode(&self) -> Mode {
        self.mode
    }
    /// A change was deferred to RUN on a held record since the last clear (taken: false afterwards).
    pub fn take_stop_note(&mut self) -> bool {
        core::mem::take(&mut self.stop_note)
    }
    /// The DMM link request, taken by the fw's DMM service.
    pub fn take_dmm_request(&mut self) -> Option<DmmRequest> {
        self.dmm_request.take()
    }
    /// A key press clears the Trigger Center wait (a chord sets it again).
    pub fn centre_clear(&mut self) {
        self.centre.pending = false;
    }
    /// A measure result of channel `ch` (fw readout; None = channel off / no take).
    pub fn set_meas(&mut self, ch: usize, m: Option<Update>) {
        self.meas_last[ch & 1] = m;
    }
    /// The last measure results go (loop hold begins).
    pub fn clear_meas(&mut self) {
        self.meas_last = [None; 2];
    }
    /// A fresh measure update: counts toward the running autoset's pass (`AUTOSET_UPDATES`).
    pub fn autoset_measured(&mut self) {
        if let Some(r) = self.autoset.as_mut() {
            r.updates = r.updates.saturating_add(1);
        }
    }
    /// Restart the acquisition with the user's Setup; the engine's outcome.
    fn restart_user<P: Ports>(&mut self, ports: &mut P) -> P::Outcome {
        self.restart(ports, self.user)
    }

    /// The menu choices (settings + the view's depth and FFT view) into the user Setup; true = it changed. No restart
    /// here (boot, console SHADOW DEPTH): the caller's `Start::Restart` (or the boot start) follows.
    pub fn menu_apply<V: FftView + ?Sized>(&mut self, view: &V, means: Means) -> bool {
        controls::apply_menu(&mut self.user, &menu_choices(&self.settings, view), means)
    }
}

/// The generator write of a GEN change `before` -> `now`: output off (`None`), a retune on the same table, or a new
/// configuration. A file slot is not rendered: the write hands it to the fw pass, which loads it (also with the
/// output off: the table loads, the output stays off); a running file load is ended by any write of the output off or a
/// new table.
fn gen_write<P: Ports>(ports: &mut P, before: &GenSettings, now: &GenSettings) -> Result<(), u16> {
    let g = now.gen();
    let same = fpgamap::gen::same_table(&before.gen(), &g);
    if now.on {
        if before.on && same { ports.retune_gen(&g) } else { ports.set_gen(Some(&g)).map(|_| ()) }
    } else if before.on {
        ports.set_gen(None).map(|_| ())
    } else if now.file_slot().is_some() && !same {
        ports.set_gen(Some(&g)).map(|_| ())
    } else if ports.arb_loading() && !same {
        ports.set_gen(None).map(|_| ())
    } else {
        Ok(())
    }
}

/// A failed generator write: output off + the screen note; the SCPI error for a remote set (-200 no generator
/// calibration, -241 an image without the generator).
pub fn gen_result(
    s: &mut GenSettings,
    g: &mut GenUi,
    result: Result<(), u16>,
) -> Option<scpi::Error> {
    let id = result.err()?;
    s.on = false;
    g.note = if id == 0 { "No gen cal" } else { "Not clean image" };
    Some(if id == 0 { scpi::Error::EXECUTION } else { scpi::Error::HARDWARE_MISSING })
}

impl App {
    /// The last slice of a built-in table's render failed to finish (fw pass `render_step`: `arb_finish`
    /// refused with reason `id`: the calibration record is gone, the image has no generator): the output goes off in the
    /// engine (`GenOff`: the write the stopped output needs, the live setting dropped) and on the screen with the note of
    /// a failed generator write (`GenRefused`). Not a `Command` variant: a new match arm grows the fast-flash switch tables.
    pub fn gen_render_failed<P: Ports>(&mut self, id: u16, ports: &mut P) {
        let _ = self.apply_inner(Command::GenOff, ports);
        let _ = self.apply_inner(Command::GenRefused(id), ports);
    }

    /// Carry out one command: `Outcome::acted` = it acted (a restart, a toggle, a started autoset, a mode change ...),
    /// `error` = the SCPI error of a failed generator write (the GEN screen shows its note); `redraw` = either.
    pub fn apply<P: Ports>(&mut self, cmd: Command, ports: &mut P) -> Outcome {
        match self.apply_inner(cmd, ports) {
            Ok(acted) => Outcome { acted, redraw: acted, error: None },
            Err(e) => Outcome { acted: false, redraw: true, error: Some(e) },
        }
    }

    #[cfg_attr(target_os = "none", optimize(size))] // cold, fw crate at "s" (the hot path keeps s)
    fn apply_inner<P: Ports>(&mut self, cmd: Command, ports: &mut P) -> Result<bool, scpi::Error> {
        match cmd {
            Command::SetUser(s) => {
                self.user = s;
                self.settings.follow_setup(&s); // the next menu apply (`menu_choices`) keeps its Segments and Invert
                self.restart_with(ports);
                Ok(true)
            }
            Command::UserChanged => {
                self.restart_with(ports);
                Ok(true)
            }
            Command::SetDecode(d) => {
                self.settings.set_decode(d);
                Ok(true)
            }
            Command::Mode(next) => {
                self.set_mode(ports, next);
                Ok(true)
            }
            Command::MenuValues(values) => {
                ui::menu::load_values(&mut self.settings, values);
                Ok(true)
            }
            Command::ResetChoices => {
                self.settings.reset();
                fft_math_guard(false, ports);
                Ok(true)
            }
            Command::RunStopToggle => Ok(self.run_stop_shown(ports)),
            Command::RunStop { stop } => {
                let toggle = self.acq_setup.is_some_and(|s| ports.held(&s) != stop);
                Ok(toggle && self.run_stop_shown(ports))
            }
            Command::Autoset { ms } => {
                if self.acq_setup.is_none() {
                    return Ok(false);
                }
                self.autoset_begin(ports, ms);
                Ok(true)
            }
            Command::AutosetEndKey { changed } => Ok(self.autoset_end_key(ports, changed)),
            Command::AutosetEndRemote { setup } => {
                let ended = self.autoset.take().is_some() && !setup;
                if ended {
                    self.restart_with(ports);
                }
                Ok(ended)
            }
            Command::Force => {
                if self.acq_setup.is_some() {
                    ports.force();
                }
                Ok(false)
            }
            Command::SelectSegment { k } => match self.acq_setup {
                Some(shown) if ports.select_segment(&shown, k) => Ok(true),
                _ => Err(scpi::Error::SETTINGS_CONFLICT),
            },
            Command::Remote(event) => {
                self.centre.pending =
                    controls::centre_pending_after_remote(self.centre.pending, event);
                Ok(false)
            }
            Command::Gen(next) => self.gen_change(ports, next).map(|()| true),
            Command::GenKey(key) => Ok(self.gen_screen_key(ports, key)),
            Command::GenTake(next) => self.gen_take(ports, next).map(|()| true),
            Command::GenConsole(next) => self.gen_console_write(ports, next).map(|()| true),
            Command::GenArbRevert => {
                self.gen_type_revert();
                Ok(true)
            }
            Command::GenRefused(id) => {
                let _ = gen_result(&mut self.gen, &mut self.gen_ui, Err(id));
                Ok(true)
            }
            Command::GenOff => {
                let _ = ports.set_gen(None);
                self.gen.on = false;
                Ok(true)
            }
            Command::SelfCalStart => {
                self.autoset = None;
                let acted = self.apply_inner(Command::GenOff, ports);
                self.bode_end(ports); // a running frequency sweep ends (the output is off already)
                acted
            }
            Command::Recall(s) => Ok(self.recall(ports, s)),
        }
    }

    /// `Command::AutosetEndKey`: back to the user's Setup, unless the key already restarted with it
    /// or it is the shown one. true = it restarted.
    fn autoset_end_key<P: Ports>(&mut self, ports: &mut P, changed: bool) -> bool {
        let cancelled = self.autoset.take().is_some()
            && !changed
            && self.acq_setup.is_some_and(|a| a != self.user);
        if cancelled {
            self.restart_user(ports);
        }
        cancelled
    }

    /// `Command::Recall`: true = an acquisition was running and restarted with `s`.
    #[cfg_attr(target_os = "none", optimize(size))] // cold: a menu item press
    fn recall<P: Ports>(&mut self, ports: &mut P, s: Setup) -> bool {
        self.user = s;
        self.settings.follow_setup(&s);
        let running = self.acq_setup.is_some();
        if running {
            let _ = self.start(Start::Restart, ports);
        }
        running
    }

    /// Carry out one start sequence (`Start`); the engine's outcome for the caller's reply.
    #[cfg_attr(target_os = "none", optimize(size))] // cold, fw crate at "s" (the hot path keeps s)
    pub fn start<P: Ports>(&mut self, seq: Start, ports: &mut P) -> P::Outcome {
        match seq {
            Start::Restart => {
                self.autoset = None; // a console / recall restart ends a running autoset
                self.restart_user(ports)
            }
            Start::Acquire(s) => {
                self.autoset = None;
                let outcome = self.restart(ports, s);
                if self.acq_setup.is_some() {
                    self.user = s;
                }
                outcome
            }
            Start::ImageLoaded { fresh } => {
                self.meas_last = [None; 2];
                self.autoset = None;
                if fresh {
                    let _ = self.apply(Command::GenOff, ports);
                }
                self.bode_end(ports); // a running frequency sweep ends with the generator frequency back
                self.start_shown(ports, self.user)
            }
            Start::SelfCalStep(s) => self.restart(ports, s),
            Start::SelfCalEnd => self.restart_user(ports),
        }
    }

    /// One autoset pass once the running setup has settled (`due_ms` passed, `AUTOSET_UPDATES` fresh measure updates):
    /// the latest measure results into the model, restart with its next Setup; the final one becomes the user Setup and
    /// its trigger choices go into the settings (`UserSettings::set_trigger`), from which the Setup's menu fields are derived
    /// again (`put_choices`). Nothing measured (no channel on) = back to the user Setup.
    /// true = it restarted (redraw). Was the fw autoset pass.
    pub fn autoset_step<P: Ports>(&mut self, ports: &mut P, ms: u32) -> bool {
        let (Some(r), Some(setup)) = (self.autoset.as_mut(), self.acq_setup) else {
            self.autoset = None;
            return false;
        };
        if ms.wrapping_sub(r.due_ms) >= 0x8000_0000 || r.updates < AUTOSET_UPDATES {
            return false;
        }
        let meas_last = &self.meas_last;
        let m = [0, 1].map(|c| {
            meas_last[c]
                .filter(|_| setup.ch[c].on)
                .map(|u| fpgamap::autoset::ch_meas(&u, &setup, c))
        });
        if m == [None, None] {
            // nothing measured (no channel on): end without touching the user's setup.
            self.autoset = None;
            self.restart_user(ports);
            return true;
        }
        let (next, done) = match r.model.step(&setup, m) {
            fpgamap::autoset::Step::Again(n) => (n, false),
            fpgamap::autoset::Step::Done(n) => (n, true),
        };
        r.due_ms = ms.wrapping_add(fpgamap::autoset::fresh_ms(&next));
        r.updates = 0;
        self.restart(ports, next);
        if done || self.acq_setup.is_none() {
            self.autoset = None;
            if done {
                self.settings.set_trigger(next.trig_source, next.slope, next.sweep, next.trig_ac);
                self.user = next;
                fpgamap::user::put_choices(&mut self.user, &menu_choices(&self.settings, ports));
            }
        }
        true
    }

    /// Enter `next`; the DMM link follows (`dmm_request`), the GEN screen takes the generator calibration's open-circuit
    /// limit. Shared by the Mode key and SCPI `:MODe`.
    fn set_mode<P: Ports>(&mut self, ports: &P, next: Mode) {
        let before = self.mode;
        self.mode = next;
        if (next == Mode::Dmm) != (before == Mode::Dmm) {
            self.dmm_request =
                Some(if next == Mode::Dmm { DmmRequest::Enter } else { DmmRequest::Leave });
        }
        if next == Mode::Gen {
            if before != Mode::Gen {
                self.gen_ui.type_from_end(); // a page entry: the next Type key steps from the shown slot
            }
            if let Some(c) = ports.gen_cal() {
                self.gen.set_cal(&c);
            }
        }
    }

    /// The Mode key: SCOPE -> DMM -> GEN -> SCOPE (HDS300 manual p22, p25).
    pub fn mode_key<P: Ports>(&mut self, ports: &mut P) {
        let next = match self.mode {
            Mode::Osc => Mode::Dmm,
            Mode::Dmm => Mode::Gen,
            Mode::Gen => Mode::Osc,
        };
        let _ = self.apply(Command::Mode(next), ports);
    }

    /// The Left+Right / Up+Down chord of the focus (`controls::chord`); true = the Setup changed.
    fn chord_key<P: Ports>(
        &mut self,
        ports: &mut P,
        chord: Chord,
        note: &mut Note,
        ms: u32,
    ) -> bool {
        match chord {
            Chord::HorCentre => controls::hor_centre(&mut self.user),
            Chord::PosCentre(c) => controls::pos_centre(&mut self.user, c),
            Chord::TrigCentre => self.trigger_centre_chord(ports, note, ms),
            // the cursor lines and the FFT view config are not the Setup: `cursor_key` / `fft_key`
            Chord::CursorCentre | Chord::FftRefDefault | Chord::FftStartZero | Chord::None => false,
        }
    }

    /// The Up+Down chord in the Trigger focus: the level to the middle of the source's record now; none yet
    /// while the acquisition runs (the single Up / Down just before restarted it) = centre on the next record
    /// (`CentreWait::pending`); source off / nothing running = red "No signal" on the note line.
    pub(crate) fn trigger_centre_chord<P: Ports>(
        &mut self,
        ports: &mut P,
        note: &mut Note,
        ms: u32,
    ) -> bool {
        use controls::{CentreChord, centre_chord};
        let running = self.acq_setup.is_some();
        let live = running && self.user.ch[self.user.trig_channel()].on;
        let ext = source_extremes(
            &self.user,
            &self.acq_setup.unwrap_or(self.user),
            &self.meas_last,
            ports.trig_means(),
        );
        let out = centre_chord(&mut self.user, ext, live, ports.trig_means());
        self.centre.pending = out == CentreChord::Wait;
        self.centre.deadline_ms = ms.wrapping_add(controls::centre_wait_ms(&self.user));
        match out {
            CentreChord::Centred(changed) => changed,
            CentreChord::Wait => false,
            CentreChord::NoSignal => {
                note.no_signal(ms);
                false
            }
        }
    }

    /// Main loop, `CentreWait::pending` set: the source's record arrived -> the pending chord centres the level now; none by
    /// `CentreWait::deadline_ms` -> red "No signal" note, flag cleared. true = restarted (redraw).
    pub fn centre_tick<P: Ports>(&mut self, ports: &mut P, note: &mut Note, ms: u32) -> bool {
        use controls::{CentreTick, centre_pending_tick};
        let ext = source_extremes(
            &self.user,
            &self.acq_setup.unwrap_or(self.user),
            &self.meas_last,
            ports.trig_means(),
        );
        let deadline = self.centre.deadline_ms;
        let mut restarted = false;
        let tick = centre_pending_tick(&mut self.user, ext, deadline, ms, ports.trig_means());
        match tick {
            CentreTick::Centred(true) => {
                let _ = self.apply(Command::UserChanged, ports);
                restarted = true;
            }
            CentreTick::NoSignal => {
                note.no_signal(ms);
            }
            CentreTick::Centred(false) | CentreTick::Idle => {}
        }
        self.centre.pending = tick == CentreTick::Idle;
        restarted
    }

    /// The scope-mode key after the menu took it (`event` = `Menu::key`), in this order: the cursor
    /// lines or the FFT view (Cursor / FFT focus), the user Setup (a change restarts a running
    /// acquisition, as a settings recall does), then AUTO, the end of a running autoset and
    /// RUN/STOP. `redraw` = the main screen needs a redraw; `did` = which of the keys the menu
    /// ignored acted here (the console KEY reply, `KeyReply`).
    pub fn key_after_menu<P: Ports>(
        &mut self,
        ports: &mut P,
        menu: &mut Menu,
        cursors: &mut ui::cursor::Cursors,
        note: &mut Note,
        press: crate::keyrep::Press,
        event: Event,
        ms: u32,
    ) -> AfterMenu {
        self.stop_note = false;
        let focus = focus(menu, &self.settings);
        let ignored = event == Event::Ignored;
        let chord = chord_of_key(press.key).filter(|_| ignored).map(|k| controls::chord(focus, k));
        let k = ScopeKey { press, event, focus, chord, ms };
        let moved = ignored && self.cursor_key(cursors, &k);
        // The FFT focus keys change the FFT view config (not the Setup: no acquisition restart)
        let fft_moved = ignored && fft_key(focus, press.key, chord, press.repeat, ports);
        let changed = self.setup_key(ports, menu, note, &k);
        if changed {
            let _ = self.apply(Command::UserChanged, ports);
        }
        let (did, autoset_ended) = self.run_key(ports, &k, changed);
        // A key that cancelled a confirm panel and then changed nothing visible still clears the
        // panel.
        let redraw = !ignored
            || moved
            || fft_moved
            || changed
            || did != KeyDid::Nothing
            || autoset_ended
            || menu.panel_cancelled();
        if self.take_stop_note() {
            note.stopped_applies_at_run(ms);
        }
        AfterMenu { redraw, did }
    }

    /// A key the menu ignored, on the cursor lines: the arrows move the active line(s), Up+Down
    /// centres them. true = a line moved. The stored focus decides, not the open menu: the lines
    /// keep moving after the menu closes or times out.
    fn cursor_key(&self, cursors: &mut ui::cursor::Cursors, k: &ScopeKey) -> bool {
        if k.focus != Focus::Cursor {
            return false;
        }
        let kind = ui::cursor::Kind::from_menu(&self.settings);
        let active = self.settings.get(ui::menu::Setting::CursorActive);
        cursors.key_repeat(kind, active, k.press.key, k.press.repeat)
            || (k.chord == Some(Chord::CursorCentre) && cursors.centre(kind, active))
    }

    /// The key's change of the user Setup: the menu's event, or a key the menu ignored on the
    /// focus. true = the Setup changed (the caller restarts). Force and the next segment act here
    /// too; they change no Setup.
    fn setup_key<P: Ports>(
        &mut self,
        ports: &mut P,
        menu: &mut Menu,
        note: &mut Note,
        k: &ScopeKey,
    ) -> bool {
        let means = ports.trig_means();
        let math_on = self.settings.math() != 0;
        match k.event {
            Event::Set(..) | Event::Reapply => {
                fft_math_guard(math_on, ports); // Math off takes the FFT's Math source with it
                self.menu_apply(ports, means)
            }
            // Measure > FFT item: the same config path as the console FFT command (set_fft_view),
            // then the menu apply (Peak -> Sample while the view is on)
            Event::Fft(item) | Event::FftBack(item) => {
                let back = matches!(k.event, Event::FftBack(_));
                fft_item_store(item, back, math_on, ports);
                fft_math_guard(math_on, ports);
                self.menu_apply(ports, means)
            }
            Event::Do(Act::HorCenter) => controls::hor_centre(&mut self.user),
            // HOR page 3 Segments: the choice (`UserSettings::seg_choice`) like any menu value
            Event::Do(Act::Segments) => self.menu_apply(ports, means),
            // HOR page 3 Segment (held, more than one finished): the next segment, wrapping; the
            // fw's seg sync shows the new k
            Event::Do(Act::SegmentNext) => {
                let s = menu.segments();
                if s.finished > 0 {
                    let next = (s.k + 1) % s.finished;
                    let _ = self.apply(Command::SelectSegment { k: next }, ports);
                }
                false
            }
            Event::Do(Act::TriggerCenter) => {
                let shown = self.acq_setup.unwrap_or(self.user);
                trigger_center(&mut self.user, &shown, menu, &self.meas_last, means)
            }
            // one forced trigger of the running acquisition (manual: mainly Normal / Single)
            Event::Do(Act::Force) => {
                let _ = self.apply(Command::Force, ports);
                false
            }
            Event::Ignored => self.focus_key(ports, note, k, means),
            _ => false,
        }
    }

    /// An arrow or chord the menu ignored, on the focus (HDS300 manual p12/p13). In the Cursor
    /// focus the keys belong to the lines (`cursor_key`), except Left+Right = horizontal centre.
    /// true = the user Setup changed.
    fn focus_key<P: Ports>(
        &mut self,
        ports: &mut P,
        note: &mut Note,
        k: &ScopeKey,
        means: Means,
    ) -> bool {
        if k.focus == Focus::Cursor && k.chord != Some(Chord::HorCentre) {
            return false;
        }
        match k.chord {
            Some(chord) => self.chord_key(ports, chord, note, k.ms),
            None => arrow_of(k.press.key).is_some_and(|a| {
                controls::arrow(&mut self.user, k.focus, a, means, k.press.repeat)
            }),
        }
    }

    /// AUTO starts the autoset passes; any other key ends a running autoset (`AutosetEndKey`), and
    /// RUN/STOP then holds or resumes a started acquisition. Both act only when the menu ignored
    /// them. Returns what the key did and whether the end of an autoset restarted the acquisition.
    #[inline(always)] // one caller, whose key path fw/memory.x puts in slow flash
    fn run_key<P: Ports>(&mut self, ports: &mut P, k: &ScopeKey, changed: bool) -> (KeyDid, bool) {
        let ignored = k.event == Event::Ignored;
        if k.press.key == Key::Auto && ignored && self.acq_setup.is_some() {
            let _ = self.apply(Command::Autoset { ms: k.ms }, ports);
            return (KeyDid::Autoset, false);
        }
        let ended = self.apply(Command::AutosetEndKey { changed }, ports).acted;
        let toggled = k.press.key == Key::RunStop
            && ignored
            && self.apply(Command::RunStopToggle, ports).acted;
        (if toggled { KeyDid::RunStop } else { KeyDid::Nothing }, ended)
    }

    /// The console's FFT view (FFT / FFT view: `fft_view_store`) applied as a menu change: the menu
    /// choices now carry fft_on, so Peak gives Sample while the view is on. true = the user Setup
    /// changed on a started acquisition (the caller ends a running self-cal, then
    /// `Command::UserChanged`).
    pub fn console_fft_view<P: Ports>(
        &mut self,
        ports: &mut P,
        menu: &mut Menu,
        view: &Fft,
    ) -> bool {
        controls::fft_view_store(menu, &mut self.settings, view, ports);
        let means = ports.trig_means();
        let changed = self.menu_apply(ports, means);
        if changed && self.acq_setup.is_some() {
            // console FFT view: a setup change
            let _ = self.apply(Command::Remote(RemoteEvent::SetupChange), ports);
            return true;
        }
        false
    }
}
