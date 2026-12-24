//! The one path from "a key / SCPI / the console asked for X" to "registers written": the front-ends
//! turn their input into `Command`s and `App::apply` carries them out over the fw's `ports`
//! (acquisition engine, generator, shadow FFT view). `scope_key` = the key front-end, `generator` =
//! the generator commands; the SCPI front-end is `scpi_link`.
//!
//! `App` owns the application state (the fw keeps one value in its owners): the user Setup, the shown
//! Setup, the last measure results, the autoset run, the Trigger Center wait, the screen mode, the
//! DMM link request and the generator screen state.
use crate::acquisition::{AUTOSET_UPDATES, AutosetRun};
use crate::controls::{self, Means, RemoteEvent, fft_math_guard, menu_choices};
use crate::scpi_tree::Mode;
use crate::timers::reached;
use fpgamap::gen::Gen;
use fpgamap::gen_settings::GenSettings;
use fpgamap::measure::Update;
use fpgamap::start::Setup;
use generator::gen_result;
use ui::gen_screen::GenUi;
use ui::menu::{Event, Key, Menu, UserSettings};
use ui::refs::RefMenuWrite;

mod generator;
mod ports;
mod scope_key;

pub use ports::{FftView, GenError, Ports};
pub use scope_key::{AfterMenu, KeyDid, KeyReply};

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
    GenRefused(GenError),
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

/// The application state the commands act on: the user Setup, the running acquisition's Setup, the last measurements,
/// the autoset run, the Trigger Center wait, the screen mode, the DMM link request and the generator screen state. The
/// fw keeps one value in its owners; the engine ports (`Ports`) are passed per call.
///
/// The fields are private to this crate: the fw reads them through the getters and changes them
/// through `apply` / `start` / `autoset_step` and the named setters below.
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
    pub(crate) gen_console: Result<Option<fpgamap::gen::GenRegs>, GenError>,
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
    u.clear_unstored_choices(); // Invert and Segments are in no record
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
    /// Invert and Segments are in no record: both end Off.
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
    /// A measure result of channel `ch` = 0 or 1 (fw readout; None = channel off / no take).
    pub fn set_meas(&mut self, ch: usize, m: Option<Update>) {
        debug_assert!(ch < self.meas_last.len(), "no channel {ch}");
        if let Some(last) = self.meas_last.get_mut(ch) {
            *last = m;
        }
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

impl App {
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
            Command::GenRefused(why) => {
                let _ = gen_result(&mut self.gen, &mut self.gen_ui, Err(why));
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
        if !reached(ms, r.due_ms) || r.updates < AUTOSET_UPDATES {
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
}
