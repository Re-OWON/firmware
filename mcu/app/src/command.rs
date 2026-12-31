//! The one path from "a key / SCPI / the console asked for X" to "registers written": the
//! front-ends turn their input into `Command`s and `App::apply` carries them out over the fw's
//! `ports` (acquisition engine, generator, take-run FFT view). `scope_key` = the key front-end,
//! `generator` = the generator commands; the SCPI front-end is `scpi_link`.
//!
//! `App` owns the application state (the fw keeps one value in its owners): the user Setup, the
//! shown Setup, the last measure results, the autoset run, the Trigger Center wait, the screen
//! mode, the DMM link request and the generator screen state.
use crate::acquisition::StartNote;
use crate::autoset::AutosetRun;
use crate::controls::{self, CentreWait, HeldRecord, Means, fft_math_guard, menu_choices};
use crate::scpi_tree::Mode;
use scope_core::channel::ChannelId;
use scope_core::gen_settings::GenSettings;
use scope_core::measure::Update;
use scope_core::model::Generator;
use scope_core::setup::Setup;
use scope_core::user::CURSOR_NONE;
use ui::cursor::Kind;
use ui::gen_screen::GenUi;
use ui::menu::{Key, KeyResult, Menu, Setting, UserSettings};
use ui::note::Message;
use ui::refs::RefMenuWrite;

pub(crate) mod generator;
mod ports;
mod scope_key;
mod tracked;

pub use ports::{FftView, GenError, Ports};
pub use scope_key::{AfterMenu, KeyDid, KeyReply};
use tracked::Tracked;

mod cold;

/// The DMM link follows a mode change: the fw's DMM service consumes the request.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum DmmRequest {
    Enter,
    Leave,
}

/// The application's error (a failed generator write: its SCPI error).
pub type AppError = scpi::Error;

/// What the front-ends ask the application for. What follows from such a request inside the
/// application (an autoset end, a chord end, the generator off) is a method of `App`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Command<'a> {
    /// The user Setup becomes this (SCPI settings); a change restarts a running acquisition
    /// (`App::restart_with`, which a key that changed the user Setup in place calls).
    SetUser(Setup),
    /// SCPI Measure > Decode options (`Op::Decode`): as the menu's Decode fields, the fw reads them
    /// when it draws / decodes.
    SetDecode(scope_core::decode::menu::DecodeOptions),
    /// SCPI measurement types (`Op::Measures`): the readout shows these
    /// (`UserSettings::choose_measures`).
    ChooseMeasures(u32),
    /// Scope / DMM / GEN screen (Mode key, `:MODe`). Err(-241) = GEN on a model without a
    /// generator.
    Mode(Mode),
    /// SCPI menu values (`Op::Menu`, `Menu::values` order): the user's choices become these
    /// (`ui::menu::load_values`). The fw's follow-ups of a menu change run after it
    /// (`App::apply_ref_menu`).
    MenuValues(&'a [u8; ui::menu::SETTINGS]),
    /// `*RST` (`UserSettings::reset`), ahead of the message's own ops. An FFT view of the Math
    /// stream goes to CH1.
    ResetChoices,
    /// RUN/STOP key: toggle a started acquisition; after a refused start: start.
    RunStopToggle,
    /// `:RUNning RUN|STOP`: a started acquisition to the asked held state; RUN after a refused
    /// start: start, Err(-241) when it is refused again.
    RunStop { stop: bool },
    /// AUTO key / `:AUToseton`: start the autoset passes; `ms` = now.
    /// Err(-241) = the start is refused.
    Autoset { ms: u32 },
    /// Trigger Force on a started acquisition (Ok(false): it changes no state).
    Force,
    /// `:ACQuire:SEGMents:INDex k`: show segment k of the held segmented record
    /// (`Ports::select_segment`); Err(-221) when it refuses (the record changed since the message
    /// is read).
    SelectSegment { k: u8 },
    /// The generator settings become this (`:GEN...`): off, retune on the same table, or a new
    /// configuration.
    Gen(GenSettings),
    /// One key on the GEN screen: output changes go to the generator (digit edits on the same
    /// table: retune, no gap). A failed write turns the output off with the reason on the screen
    /// (`gen_result`; a key: the note is the report). Ok(true) = a GEN key.
    GenKey(Key),
    /// The file selection found no file or its load failed (the fw pass): the Type (and shape kind)
    /// goes back to the one before the selection (`type_fallback`; built-in 0 when there is none);
    /// the fw re-renders the settings. The next Type key steps from the failed slot
    /// (`GenUi::type_failed`): F2 Next walks past a missing ARB<n>.CSV. Only a selection by a
    /// generator key arms that (`arb_by`); it ends on a GEN page entry and on a drive change
    /// (`drive_changed`).
    GenArbRevert,
    /// A recalled setting (the Setup `App::load_state` returned) becomes the user Setup and the
    /// acquisition restarts with it (`Start::Restart`: a running autoset ends). Err(-241) = the
    /// start is refused.
    Recall(Setup),
}

/// The acquisition start sequences whose engine outcome the caller reports (`App::start`). Every
/// one ends with the engine's start; `acq_setup` follows the outcome.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Start {
    /// Restart with the user Setup (console FFT / SHADOW DEPTH / SCAL SET / SCAL ABORT, recall):
    /// the last measure results go, a running autoset and a running frequency sweep end.
    Restart,
    /// Console ACQ: start with this Setup; it becomes the user Setup when the acquisition started;
    /// a running autoset and a running frequency sweep end.
    Acquire(Setup),
    /// An FPGA image is (re)loaded (boot, console RELOAD): the last measure results go, a running
    /// autoset ends, a fresh configuration (`fresh`) gets the generator off (`App::gen_off`), then
    /// the start with the user Setup.
    ImageLoaded { fresh: bool },
    /// One Self-cal step: restart with the model's Setup (its correction is already in force).
    SelfCalStep(Setup),
    /// Self-cal ended (Done / Fail / Cancel / No acq): restart with the user Setup (the stored
    /// correction is in force).
    SelfCalEnd,
}

/// The application state the commands act on: the user Setup, the running acquisition's Setup, the
/// last measurements, the autoset run, the Trigger Center wait, the screen mode, the DMM link
/// request and the generator screen state. The fw keeps one value in its owners; the engine ports
/// (`Ports`) are passed per call.
///
/// The fields are private to this crate: the fw reads them through the getters and changes them
/// through `apply` / `start` / `autoset_step` and the named setters below.
pub struct App {
    /// The user's saved choices (menu option values, measures, decode): the one stored truth of the
    /// Setup's menu-derived fields (`scope_core::user::put_choices` derives them).
    pub(crate) settings: Tracked<UserSettings>,
    pub(crate) user: Tracked<Setup>,
    pub(crate) acq_setup: Option<Setup>,
    pub(crate) meas_last: [Option<Update>; 2],
    pub(crate) autoset: Option<AutosetRun>,
    /// The ms at which the last AUTO, a first press, ended without a signal or a frequency.
    pub(crate) autoset_failed_ms: Option<u32>,
    pub(crate) centre: CentreWait,
    pub(crate) mode: Mode,
    pub(crate) dmm_request: Option<DmmRequest>,
    /// What the last change of the acquisition has to tell the user (`take_start_note`;
    /// key_after_menu and apply_ops clear it first).
    pub(crate) start_note: Option<StartNote>,
    /// The user's sweep at the last start or STOP: another one chosen later arms a held record
    /// (`restart_with`).
    pub(crate) armed_sweep: scope_core::acq::Sweep,
    /// The generator settings: the GEN screen and SCPI read and change these.
    pub(crate) gen: Tracked<GenSettings>,
    /// The generator of this scope's model (`set_generator`); None = it has none.
    pub(crate) generator: Option<Generator>,
    /// The GEN screen's own state: row selection, alternate bits, digit cursors, key notes.
    pub(crate) gen_ui: GenUi,
    /// The (kind, Type) pair (`GenSettings::type_pair`) before the last change of either
    /// (`type_fallback`).
    pub(crate) arb_prev: scope_core::gen_settings::TypePair,
    /// The frequency and sweep stop / FM deviation before that change (`TypeCut`).
    pub(crate) arb_cut: generator::TypeCut,
    /// Who made the last change of the (kind, Type) pair: a failed file selection of a generator
    /// key steers the next Type key (`GenUi::type_failed`), one of a message leaves `arb_error`.
    pub(crate) arb_by: generator::TypeBy,
    /// The error of a message's file selection that failed, until the fw queues it
    /// (`take_file_error`).
    pub(crate) arb_error: Option<scpi::Error>,
    /// What the SCPI message of the `Command::Gen` being applied set itself (`TypeCut`).
    pub(crate) gen_set_by: generator::SetByMessage,
    /// The Self-cal run / its last end (crate::selfcal).
    pub(crate) selfcal: crate::selfcal::SelfCalState,
    /// The frequency-response sweep (crate::bode).
    pub(crate) bode: scope_core::bode::Sweep,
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
    u.load_setup_choices(&st.setup);
    sync(u).apply(u);
    u.load_measures(st.measures, &st.menu);
}

impl App {
    /// The boot state: `settings` = the user's choices (loaded or default), `user` = the user Setup
    /// (loaded or default) with its menu-derived fields from `settings` (`put_choices`), nothing
    /// running, scope screen, no request. The fw starts with `fresh` and `load_boot` instead (the
    /// same App, built in its place).
    pub fn new(user: Setup, settings: UserSettings) -> App {
        let mut app = Self::fresh();
        *app.settings = settings;
        *app.user = user;
        app.derive_user();
        app
    }

    /// The App of the defaults, the first half of the fw's start (`load_boot` is the second).
    /// Inlined, the fw builds it in its slot (pass::boot::new_app). Each value is built in its
    /// field, no copy of it lives beside the App.
    #[inline(always)]
    pub fn fresh() -> App {
        // The generator defaults are built twice: the first value is gone before the App is
        // written.
        let (arb_prev, arb_cut) = {
            let gen = GenSettings::new();
            (gen.type_pair(), generator::TypeCut::new(&gen, &gen, Default::default()))
        };
        App {
            settings: Tracked::new(UserSettings::default()),
            user: Tracked::new(Setup::default()),
            acq_setup: None,
            meas_last: [None; 2],
            autoset: None,
            autoset_failed_ms: None,
            centre: CentreWait::default(),
            mode: Mode::Osc,
            dmm_request: None,
            start_note: None,
            armed_sweep: scope_core::acq::Sweep::Auto,
            gen: Tracked::new(GenSettings::new()),
            generator: scope_core::model::TOP_GENERATOR,
            gen_ui: GenUi::new(),
            arb_prev,
            arb_cut,
            arb_by: generator::TypeBy::Nobody,
            arb_error: None,
            gen_set_by: generator::SetByMessage::default(),
            selfcal: crate::selfcal::SelfCalState::Idle,
            bode: scope_core::bode::Sweep::new(),
        }
    }

    /// What follows from the choices and the user Setup after either is replaced: the Setup's
    /// menu-derived fields (`put_choices`) and the armed sweep (the Setup's).
    fn derive_user(&mut self) {
        scope_core::user::put_choices(&mut self.user, &self.settings.acq_choices());
        self.armed_sweep = self.user.sweep;
    }

    /// The start's second half, on the App of `fresh`: the saved choices load into it in place
    /// (`load_settings`) and the user Setup is the saved one. The App is the one `new(st.setup,
    /// choices)` builds from choices loaded apart; no copy of the choices or the Setup lives in the
    /// boot's frame.
    #[inline(never)]
    pub fn load_boot(&mut self, st: &SavedState, sync: impl FnOnce(&UserSettings) -> RefMenuWrite) {
        load_settings(&mut self.settings, st, sync);
        *self.user = st.setup;
        self.derive_user();
    }

    /// The state the saver records: the user Setup, the menu choices and the chosen measures.
    pub fn saved_state(&self) -> SavedState {
        SavedState {
            setup: *self.user,
            menu: self.settings.values(),
            measures: self.settings.measures_low(),
        }
    }

    /// Something the settings record holds may have changed since the last call (the user Setup,
    /// the menu choices and measures, the generator settings). One reader: the settings saver.
    pub fn take_saved_change(&mut self) -> bool {
        self.user.take_changed() | self.settings.take_changed() | self.gen.take_changed()
    }

    /// Replaces the menu choices and measures by those of `st` (a recalled state) and returns its
    /// Setup for `Command::Recall`: every field the menu holds (the trigger but its level, too)
    /// comes from the choices, as `App::new` does it at the start. `sync` runs after the values
    /// load and returns the Reference > Display write (= what is shown, ui::refs sync_menu).
    /// Invert comes from the stored Setup; Segments are in no record and end Off.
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
        controls::apply_menu(&mut user, &self.view_choices(view), means, None);
        user
    }

    /// The user's saved choices (menu option values, measures, decode). Written only through
    /// `apply` (`Command::MenuValues`, `SetUser`, `Recall`, the trigger chord), `load_state` and
    /// the named setters below.
    pub fn settings(&self) -> &UserSettings {
        &self.settings
    }

    /// A key on the open menu (fw pass keys): the menu edits the choices (`Menu::key`).
    pub fn menu_key(
        &mut self,
        menu: &mut Menu,
        fft: scope_core::fft::MenuOptions,
        key: Key,
        ms: u32,
    ) -> KeyResult {
        menu.key(&mut self.settings, fft, key, ms)
    }

    /// A key on the menu overlay (fw pass keys; `gen_screen` = the GEN screen is shown):
    /// `Menu::overlay_key`.
    pub fn menu_overlay_key(
        &mut self,
        menu: &mut Menu,
        fft: scope_core::fft::MenuOptions,
        key: Key,
        ms: u32,
        gen_screen: bool,
    ) -> KeyResult {
        menu.overlay_key(&mut self.settings, fft, key, ms, gen_screen)
    }

    /// The data logger runs (fw: log start / its end).
    pub fn set_log_running(&mut self, on: bool) {
        self.settings.set_log_running(on);
    }

    /// SYSTEM/TABLE.BIN differs or is missing (fw: the boot and a restore): the System menu offers
    /// Restore.
    pub fn set_table_restore(&mut self, on: bool) {
        self.settings.set_table_restore(on);
    }

    /// The loaded FPGA image has the level qualifier of the edge trigger or not (fw: every image
    /// load, before the acquisition starts on it).
    pub fn set_image_qualifier(&mut self, has: bool) {
        self.settings.set_image_qualifier(has);
        // `put_choices` of the settings alone would end the record depth and mode of an FFT view
        let choices = self.settings.choices();
        self.user.trig_qual = choices.trig_qual;
        self.user.trig_other_probe = self.user.other_probe(choices.probes);
    }

    /// The menu's Hold value (fw: a Setup change left Mask -> Normal).
    pub fn set_hold(&mut self, mode: scope_core::hold::HoldMode) {
        self.settings.set_hold(mode as u8);
    }

    /// File no. advances (fw: after the screenshot of the Shot key is saved).
    pub fn advance_file_number(&mut self) {
        ui::menu::advance_file_number(&mut self.settings);
    }

    /// The Reference I/O's write-back into the choices (files::refs `key_event` / `poll_save` /
    /// `image_loaded` / `sync_menu` return it): Reference > Display = what is shown.
    pub fn apply_ref_menu(&mut self, w: RefMenuWrite) {
        w.apply(&mut self.settings);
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
    /// The take runs measure the Math stream (Measure Source Math with Math on), except while a
    /// Self-cal (also a halves probe and a gain measurement of the ADC halves) or a Bode sweep
    /// runs: their steps read the channel measures, the user's setting is used again after them.
    pub fn runs_measure_math(&self) -> bool {
        self.settings.measure_math() && !self.selfcal.active() && !self.settings.bode_running()
    }
    /// The running autoset, None = none.
    pub fn autoset(&self) -> Option<&AutosetRun> {
        self.autoset.as_ref()
    }
    /// The generator settings (GEN screen, SCPI, console).
    pub fn gen_settings(&self) -> &GenSettings {
        &self.gen
    }
    /// Boot: the saved generator state (settings record, `GenSettings::restore`), its levels within
    /// the limits of the calibration `cal`; false = not a saved form, unchanged.
    pub fn restore_gen(
        &mut self,
        g: &scope_core::gen_settings::GenSaved,
        cal: Option<&scope_core::gen::GenCal>,
    ) -> bool {
        if let Some(c) = cal {
            self.gen.set_cal(c);
        }
        self.gen.restore(g)
    }
    /// Boot: the generator of this scope's model. None: no GEN screen, no generator settings and no
    /// Bode sweep.
    pub fn set_generator(&mut self, generator: Option<Generator>) {
        self.generator = generator;
    }
    /// The generator of this scope's model.
    pub fn generator(&self) -> Option<Generator> {
        self.generator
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
    /// The note of the last change (deferred to RUN on a held record, a refused start), once.
    pub fn take_start_note(&mut self) -> Option<Message<'static>> {
        self.start_note.take()?.message()
    }
    /// The DMM link request, taken by the fw's DMM service.
    pub fn take_dmm_request(&mut self) -> Option<DmmRequest> {
        self.dmm_request.take()
    }
    /// A measure result of channel `ch` (fw readout; None = channel off / no take).
    pub fn set_meas(&mut self, ch: ChannelId, m: Option<Update>) {
        self.meas_last[ch.index()] = m;
    }
    /// The last measure results go (loop hold begins).
    pub fn clear_meas(&mut self) {
        self.meas_last = [None; 2];
    }
    /// Restart the acquisition with the user's Setup; the engine's outcome.
    pub(crate) fn restart_user<P: Ports>(&mut self, ports: &mut P) -> P::Outcome {
        let user = self.setup_to_start();
        self.restart(ports, user)
    }

    /// The menu choices (settings + the view's depth and FFT view) into the user Setup; true = it
    /// changed. No restart here (boot, console SHADOW DEPTH): the caller's `Start::Restart` (or the
    /// boot start) follows. `held` = the held record on the screen, which such a start replaces
    /// (None) and a key leaves.
    pub fn menu_apply<V: FftView + ?Sized>(
        &mut self,
        view: &V,
        means: Means,
        held: Option<&HeldRecord>,
    ) -> bool {
        let choices = self.view_choices(view);
        controls::apply_menu(&mut self.user, &choices, means, held)
    }

    /// `menu_choices` of the view. Every switch of the FFT view and every loaded state pass here.
    fn view_choices<V: FftView + ?Sized>(&mut self, view: &V) -> scope_core::focus::AcqChoices {
        let choices = menu_choices(&self.settings, view);
        if choices.runtime.fft.is_none() {
            end_fft_cursor(&mut self.settings);
        }
        choices
    }
}

/// The FFT view is off: Cursor Type FFT, whose lines stand on the spectrum, ends at None.
pub(crate) fn end_fft_cursor(settings: &mut UserSettings) {
    if Kind::from_menu(settings) == Kind::Freq {
        settings.set(Setting::CursorType, CURSOR_NONE);
    }
}

impl App {
    /// Carry out one command: Ok(true) = it acted (a restart, a toggle, a started autoset, a mode
    /// change ...; Ok(false) for a command that changes no state, like Force), Err = the SCPI error
    /// of a refused request or a failed generator write (the GEN screen shows its note). The screen
    /// bands come from the values (ui::screen::dirty).
    pub fn apply<P: Ports>(&mut self, cmd: Command, ports: &mut P) -> Result<bool, AppError> {
        match cmd {
            Command::SetUser(s) => {
                *self.user = s;
                // the next menu apply (`menu_choices`) keeps its Segments and Invert
                self.settings.follow_setup(&s);
                self.restart_with(ports);
                Ok(true)
            }
            Command::SetDecode(d) => {
                self.settings.set_decode(d);
                Ok(true)
            }
            Command::ChooseMeasures(types) => {
                self.settings.choose_measures(types);
                Ok(true)
            }
            Command::Mode(Mode::Gen) if self.generator.is_none() => {
                Err(scpi::Error::HARDWARE_MISSING)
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
            Command::RunStop { stop: false } if self.bode.own_acquisition() => {
                self.bode_end(ports); // RUN in a sweep: the user's Setup runs
                self.started()?;
                Ok(true)
            }
            Command::RunStop { stop } => {
                let toggle = self.acq_setup.map_or(!stop, |s| ports.held(&s) != stop);
                if toggle && !self.run_stop_shown(ports) {
                    return Err(scpi::Error::HARDWARE_MISSING);
                }
                self.started()?;
                Ok(toggle)
            }
            Command::Autoset { ms } => {
                self.autoset_begin(ports, ms);
                self.started()?;
                Ok(true)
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
            Command::Gen(next) => self.gen_change(ports, next).map(|()| true),
            Command::GenKey(key) => Ok(self.gen_screen_key(ports, key)),
            Command::GenArbRevert => {
                self.gen_type_revert();
                Ok(true)
            }
            Command::Recall(s) => {
                *self.user = s;
                self.settings.follow_setup(&s);
                let _ = self.start(Start::Restart, ports);
                self.started()?;
                Ok(true)
            }
        }
    }

    /// Err(-241) = no acquisition runs, the last start is refused.
    fn started(&self) -> Result<(), AppError> {
        self.acq_setup.map(|_| ()).ok_or(scpi::Error::HARDWARE_MISSING)
    }

    /// A key other than AUTO ended a running autoset: back to the user's Setup, unless the key
    /// already restarted with it (`changed`) or it is the shown one. true = it restarted.
    pub(crate) fn autoset_end_key<P: Ports>(&mut self, ports: &mut P, changed: bool) -> bool {
        let cancelled = self.autoset.take().is_some()
            && !changed
            && self.acq_setup.is_some_and(|a| a != *self.user);
        if cancelled {
            self.restart_user(ports);
        }
        cancelled
    }

    /// A remote change ends a running autoset: a restart with the user's Setup, unless the change
    /// needs none (`restarts`: it carries a Setup, already restarted, or is a STOP, which holds the
    /// record of the pass: `run_stop_shown`).
    pub fn autoset_end_remote<P: Ports>(&mut self, ports: &mut P, restarts: bool) {
        if self.autoset.take().is_some() && !restarts {
            self.restart_with(ports);
        }
    }

    /// Self-cal starts and needs idle inputs: a running autoset and a running frequency sweep end,
    /// the generator output goes off. The steps are `Start::SelfCalStep`.
    pub(crate) fn idle_for_selfcal<P: Ports>(&mut self, ports: &mut P) {
        self.autoset = None;
        self.gen_off(ports);
        self.bode_end(ports); // the output is off already
    }

    /// Carry out one start sequence (`Start`); the engine's outcome for the caller's reply.
    pub fn start<P: Ports>(&mut self, seq: Start, ports: &mut P) -> P::Outcome {
        match seq {
            Start::Restart => {
                // a console / recall restart ends a running autoset and a running frequency sweep
                self.autoset = None;
                self.bode_leave(ports);
                self.restart_user(ports)
            }
            Start::Acquire(s) => {
                self.autoset = None;
                self.bode_leave(ports);
                let outcome = self.restart(ports, s);
                if self.acq_setup.is_some() {
                    *self.user = s;
                    self.settings.follow_setup(&s); // the next menu apply keeps them
                }
                outcome
            }
            Start::ImageLoaded { fresh } => {
                self.meas_last = [None; 2];
                self.autoset = None;
                if fresh {
                    self.gen_off(ports);
                }
                // a running frequency sweep ends with the generator frequency back
                self.bode_leave(ports);
                let user = self.setup_to_start();
                self.start_shown(ports, user)
            }
            Start::SelfCalStep(s) => self.restart(ports, s),
            Start::SelfCalEnd => self.restart_user(ports),
        }
    }

    /// Enter `next`; the DMM link follows (`dmm_request`), the GEN screen takes the generator
    /// calibration's open-circuit limit. Shared by the Mode key and SCPI `:MODe`.
    fn set_mode<P: Ports>(&mut self, ports: &P, next: Mode) {
        let before = self.mode;
        self.mode = next;
        if (next == Mode::Dmm) != (before == Mode::Dmm) {
            // a request not taken yet is undone by the opposite change (the link never moved)
            self.dmm_request = match self.dmm_request {
                Some(_) => None,
                None => Some(if next == Mode::Dmm { DmmRequest::Enter } else { DmmRequest::Leave }),
            };
        }
        if next == Mode::Gen {
            if before != Mode::Gen {
                // a page entry: the next Type key steps from the shown slot
                self.gen_ui.type_from_end();
            }
            if let Some(c) = ports.gen_cal() {
                self.gen.set_cal(&c);
            }
        }
    }

    /// The Mode key: SCOPE -> DMM -> GEN -> SCOPE (HDS300 manual p22, p25); a model without a
    /// generator has no GEN screen.
    #[inline(never)] // inlined it costs the key press more code than the call
    pub fn mode_key<P: Ports>(&mut self, ports: &mut P) {
        let next = match self.mode {
            Mode::Osc => Mode::Dmm,
            Mode::Dmm if self.generator.is_some() => Mode::Gen,
            Mode::Dmm | Mode::Gen => Mode::Osc,
        };
        let _ = self.apply(Command::Mode(next), ports);
    }
}
