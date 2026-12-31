//! The instrument model behind the SCPI tree: the Instrument state, the per-message Facts and the
//! Remote a handler gets. The ops of a message are in `pending`.

mod pending;

use super::{Need, Suspended, gen_trigger, vocab_word};
use crate::command::{App, end_fft_cursor};
use crate::controls::{self, Means};
use ::dmm::Session;
use core::cell::LazyCell;
use core::fmt::{self, Write};
use scope_core::channel::ChannelId;
use scope_core::decode::menu::{DecodeItem, DecodeOptions};
use scope_core::fe::vdiv_uv;
use scope_core::fft::Fft;
use scope_core::fft_view::Trace;
use scope_core::gen_settings::GenSettings;
use scope_core::measure::Update;
use scope_core::setup::Setup;
use scope_core::spans::LaneOwner;
use scope_core::user;
use scope_core::window::SCREEN_POINTS;
use scpi::{Call, Common, Device, Error, Response, Stop};
use ui::menu::{SETTINGS, Setting, UserSettings};

/// Instrument mode and the top-bar acquisition state: model types (scope_core::instrument),
/// re-exported here.
pub use scope_core::instrument::{Mode, Status};
use scope_core::model::Model;

pub use pending::{Op, PENDING, Pending};

/// The SCPI state the fw keeps between messages (fw: UsbState::instrument): this message's ops, the
/// DMM screen state and the record read-out. Handlers get it inside a `Remote` (one engine run).
pub struct Instrument {
    /// This message's changes in message order (applied by the fw after the message: `pending`,
    /// `clear_pending`).
    pub(super) pending: Pending,
    /// A `:DMM` handler changed `dmm` (state and/or its queued plan; fw:
    /// `dmm::Session::remote_apply` after the message).
    pub dmm_changed: bool,
    /// The DMM screen state (fw DMM_UI): last frame, hold, range goal.
    pub dmm: Session,
    pub version: &'static str,
    /// Model of this scope (`*IDN?`, `:MODel?`, the screen JSON).
    pub(super) model: Model,
    pub serial: &'static str,
    /// A `:MEASurement:CHn:GAIN? / PHASe? / DELay?` is asked since the last `*RST`: its one owner;
    /// the fw passes it to `App::tone_uhz`, which then bins the generator tone for the pair values.
    pub pair_asked: bool,
    /// What a suspended query waits for (fw pass/usb_io.rs `pass_wait_start`, `usb_resume_read`).
    pub suspended: Suspended,
}

/// The fw-only facts of one message, one sample taken when a handler first asks (`ReadFacts`):
/// borrowed by the run's `Remote` next to the App, never copied into the Instrument.
#[derive(Clone, Copy)]
pub struct Facts<'a> {
    /// The calibrated generator level limit (fw: Acquire::gen_cal), applied to the App's generator
    /// settings read here.
    pub gen_cal: Option<scope_core::gen::GenCal>,
    /// A record read-out can start (an acquisition runs, no csv save holds it, no self-cal owns
    /// it): the first CHn? of an executed message asks (`ScreenRead::Unchecked`).
    pub screen_available: bool,
    /// Run/Stop held (fw: the shown acquisition is held); the message's ops overlay it
    /// (`Remote::stopped`).
    pub stopped: bool,
    /// RUN/STOP still waits for the record it holds (`stopped` is true then): a read of the record
    /// waits too (`Remote::settle_stop`).
    pub stopping: bool,
    /// The split of the shown record (`RecordView::split`): the trigger sample of the event list.
    pub record_split: i16,
    /// The time base the shown record is looked at with (`RecordView::view`).
    pub record_view: Option<scope_core::timebase::Tb>,
    /// The top bar's acquisition state (fw main_screen, the shown setup).
    pub status: Status,
    /// Points the next CHn? returns, HEAD `DATALEN` (fw: from the shown acquisition and the last
    /// TAKE_LEN; SCREEN_POINTS less the points without a written sample,
    /// `scope_core::setup::screen_cut`).
    pub screen_len: usize,
    /// Running means of the trigger sources (AC trigger level reference).
    pub means: Means,
    /// The take-run's FFT view (no view set yet = the power-up view). While it is on, menu applies
    /// keep Sample acquisition and its take size as the record depth (`controls::choices_under`).
    pub fft: Fft,
    /// The view and the setup `fft_traces` are read with (`TakeRunner::drawn_view`); None = no
    /// spectrum is shown (`TakeRunner::has_spectrum`) or its signal is cut at the end of its range:
    /// no peaks.
    pub fft_drawn: Option<(Fft, &'a Setup)>,
    /// The spectra of the take-run, read by `:FFT:PEAK?`.
    pub fft_traces: &'a [Trace; 2],
    /// The console `SHADOW DEPTH` record depth override (`FftView::depth`): a menu apply uses it
    /// instead of the menu's depth, as the key path's menu_choices does (else an SCPI menu write
    /// and the next key Set compute two Setups from one menu, and the second restart ends a STOP).
    pub depth_override: Option<scope_core::acq::Depth>,
    /// The segmented record of the shown acquisition (`SegFacts`; all 0 when it is not segmented).
    pub seg: SegFacts,
    /// The generation of the shown record (`RecordView::gen`): the held decode job's list is of it
    /// or old (`DecodeJob::lists_of`).
    pub record_gen: u32,
    /// `RecordView::stopped` of the shown record (RUN/STOP stopped it; `stopped` is the held
    /// check): the display window of a roll record depends on it (`DecodeJob::lists_of`).
    pub record_stopped: bool,
    /// The held decode job (fw AcqState::decode), read by `:DECode:DATA?` / `:DECode:COUNt?`.
    pub decode: &'a scope_core::decode::job::DecodeJob,
    /// The Math measure result of the shown record (`:MEASurement:MATH`); None = no such run.
    pub math: Option<&'a fpgamap::take_run::MathMeas>,
}

/// The facts of a run, read on demand: every call of a run gives the same sample, so a message sees
/// one state, and a message that asks for none reads none.
pub trait ReadFacts {
    fn facts(&self) -> &Facts<'_>;
}

impl<'a, F: FnOnce() -> Facts<'a>> ReadFacts for LazyCell<Facts<'a>, F> {
    fn facts(&self) -> &Facts<'_> {
        self
    }
}

/// The segment state of the shown acquisition, read by fw remote_facts from the FPGA (0 for a
/// record that is not segmented: `fpgamap::start::segment_count`, `Acquire::segment_shown`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SegFacts {
    /// Finished segments (0x1C SEG_COUNT).
    pub count: u8,
    /// The segment shown: the selected one while held (`Acquire::select_segment`), else the newest
    /// finished one.
    pub index: u8,
    /// The shown segment's trigger time after segment 0's, in core clocks
    /// (`fpgamap::start::segment_time_clocks`); meaningful while held with `count` > 0.
    pub time_clocks: u64,
}

/// Facts a test sets field by field.
#[cfg(test)]
impl ReadFacts for Facts<'_> {
    fn facts(&self) -> &Facts<'_> {
        self
    }
}

#[cfg(test)]
impl Default for Facts<'static> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
impl Facts<'static> {
    pub fn new() -> Self {
        /// No key: nothing listed.
        static NO_DECODE: scope_core::decode::job::DecodeJob =
            scope_core::decode::job::DecodeJob::new();
        static NO_SPECTRUM: [Trace; 2] = [Trace::new(), Trace::new()];
        Facts {
            gen_cal: None,
            screen_available: false,
            stopped: false,
            stopping: false,
            record_split: 0,
            record_view: None,
            status: Status::Auto,
            screen_len: SCREEN_POINTS,
            means: controls::NO_MEANS,
            fft: Fft::DEFAULT,
            fft_drawn: None,
            fft_traces: &NO_SPECTRUM,
            depth_override: None,
            seg: SegFacts { count: 0, index: 0, time_clocks: 0 },
            record_gen: 0,
            record_stopped: false,
            decode: &NO_DECODE,
            math: None,
        }
    }
}

/// One engine run's device (`scpi::Device::Run`): the Instrument plus safe borrows of the App
/// (menu, user Setup, generator, mode, measurements, the shown acquisition) and the fw facts. Reads
/// overlay this message's pending ops.
pub struct Remote<'v> {
    pub(super) inst: &'v mut Instrument,
    pub(super) app: &'v App,
    facts: &'v dyn ReadFacts,
    /// The points a `Ready` outcome popped: DATALEN for the rest of the run, whatever the record
    /// holds since.
    popped: Option<usize>,
    /// The run's screen read-out state (`:DATa:WAVe:SCReen:CHn?`, cooperative, the query suspends):
    /// the codes of a `Ready` outcome are borrowed from the fw's read-out buffer for this run only.
    pub screen: ScreenRead<'v>,
}

impl core::ops::Deref for Remote<'_> {
    type Target = Instrument;
    fn deref(&self) -> &Instrument {
        self.inst
    }
}

impl core::ops::DerefMut for Remote<'_> {
    fn deref_mut(&mut self) -> &mut Instrument {
        self.inst
    }
}

impl Device for Instrument {
    type Run<'v> = Remote<'v>;
    type Item = super::TreeItem;
}

/// The record read-out behind `:DATa:WAVe:SCReen:CHn?`. The query never waits: with `Idle` it asks
/// for `Need::Record` and suspends the message (scpi::Stop::Suspended); the fw takes the record,
/// polls READY once per main-loop pass (keys, USB and the watchdog served in between) and resumes
/// the message with `Ready` / `NoRecord`.
#[derive(Clone, Copy, Debug)]
pub enum ScreenRead<'c> {
    /// An executed message: without a record path (`Facts::screen_available`) -230, else `Idle`.
    Unchecked,
    /// A read-out can start.
    Idle,
    /// READY came for the requested channel: the fw popped the record and released it; these are
    /// its screen codes (the screen points of its display window; a roll record: its written points
    /// only).
    Ready(&'c [i8]),
    /// No READY within the fw's deadline, or the acquisition changed meanwhile (released): -230.
    NoRecord,
}

impl Instrument {
    pub fn new(version: &'static str, model: Model, serial: &'static str) -> Self {
        Instrument {
            pending: Pending::new(),
            dmm_changed: false,
            dmm: Session::new(),
            version,
            model,
            serial,
            pair_asked: false,
            suspended: Suspended::Idle,
        }
    }

    /// Anything to apply after the message (ops or a DMM change).
    pub fn has_pending(&self) -> bool {
        !self.pending.ops().is_empty() || self.dmm_changed
    }

    /// This message's ops and staged payloads (the fw walks them in place, then `clear_pending`).
    pub fn pending(&self) -> &Pending {
        &self.pending
    }

    pub fn clear_pending(&mut self) {
        self.pending.clear();
    }
}

impl<'v> Remote<'v> {
    /// The run's device: `inst` with read borrows of the App and this message's fw facts.
    pub fn new(inst: &'v mut Instrument, app: &'v App, facts: &'v dyn ReadFacts) -> Self {
        Remote::resumed(inst, app, facts, ScreenRead::Unchecked)
    }

    /// The resumed run of a message a CHn? query suspended: `read` = the fw's read-out outcome
    /// (`Ready` codes stay in the fw's buffer while this run lives).
    pub fn resumed(
        inst: &'v mut Instrument,
        app: &'v App,
        facts: &'v dyn ReadFacts,
        read: ScreenRead<'v>,
    ) -> Self {
        let popped = if let ScreenRead::Ready(codes) = read { Some(codes.len()) } else { None };
        Remote { inst, app, facts, popped, screen: read }
    }

    pub(super) fn app(&self) -> &App {
        self.app
    }

    /// The fw facts of this message (the first call of the run reads them).
    pub fn facts(&self) -> &'v Facts<'v> {
        self.facts.facts()
    }

    /// An acquisition runs (fw: FPGA up, acq setup present). Without it STOP and Selfcorrec answer
    /// -241; RUN and AUToseton try the start again and answer -241 when it is refused.
    pub fn acquisition(&self) -> bool {
        self.app.acq_setup().is_some()
    }

    /// Last measurement per channel (none after a *RST of this message).
    pub fn meas(&self) -> Option<&[Option<Update>; 2]> {
        (!self.pending.reset).then(|| self.app.meas_last())
    }

    /// The Setup the measurements were taken with = the shown acquisition (else the user's; default
    /// after a *RST).
    pub fn meas_setup(&self) -> Setup {
        if self.pending.reset {
            return Setup::default();
        }
        self.app.acq_setup().unwrap_or(*self.app.user())
    }

    /// HEAD DATALEN (the popped record's points, else `Facts::screen_len`; SCREEN_POINTS after a
    /// *RST of this message).
    pub fn screen_len(&self) -> usize {
        if self.pending.reset {
            return SCREEN_POINTS;
        }
        self.popped.unwrap_or_else(|| self.facts().screen_len)
    }

    /// The shown record as the fw's `Acquire::record` gives it, as far as the display window reads
    /// it (`DecodeJob::lists_of`).
    pub(super) fn shown_record(&self) -> scope_core::record_view::RecordView {
        let f = self.facts();
        scope_core::record_view::RecordView {
            stopped: f.record_stopped,
            shot_hold: false,
            gen: f.record_gen,
            gain: [1024; 2],
            rail: scope_core::meas_stream::Rail::HIGHEST,
            hyst: scope_core::acq::Hyst::full(0, true),
            split: f.record_split,
            view: f.record_view,
            view_steps: 0,
            other_setup: false,
        }
    }

    /// The held record the horizontal position moves, once this message's ops are applied
    /// (`App::held_record`); a *RST or RUN of this message starts the next record.
    pub(super) fn held_record(&self) -> Option<controls::HeldRecord> {
        let shown = (*self.app().acq_setup())?;
        let held = !self.pending.reset && self.stopped();
        held.then(|| controls::HeldRecord { shown, rec: self.shown_record() })
    }

    /// The user's Setup: this message's staged one, else the App's.
    pub fn user(&self) -> &Setup {
        self.pending_user().unwrap_or_else(|| self.app().user())
    }

    /// The Setup a pending SetUser of this message carries.
    pub fn pending_user(&self) -> Option<&Setup> {
        self.pending.has(Op::User).then_some(&self.pending.user)
    }

    /// The user's choices: this message's staged ones, else the App's.
    pub(super) fn settings(&self) -> &UserSettings {
        self.pending.settings().unwrap_or(&self.app.settings)
    }

    /// Menu setting values (Menu::values order), as `settings`.
    pub fn menu(&self) -> &[u8; SETTINGS] {
        self.settings().values_ref()
    }

    /// The Measure > Decode options, as `settings`.
    pub(super) fn decode_opts(&self) -> DecodeOptions {
        self.settings().decode()
    }

    /// The menu's field edit on the Decode options: `item` set to option `v`
    /// (`UserSettings::set_decode`).
    pub(super) fn decode_put(&mut self, item: DecodeItem, v: usize) -> Result<(), Error> {
        let mut next = *self.settings();
        next.set_decode(item.put(next.decode(), v as u8));
        self.stage_choices(next)
    }

    /// The types the screen shows (`UserSettings::choose_measures`).
    pub(super) fn choose_measures(&mut self, types: u32) -> Result<(), Error> {
        let mut next = *self.settings();
        next.choose_measures(types);
        self.stage_choices(next)
    }

    /// The FFT view: this message's staged one, else the take-run's.
    pub(super) fn fft(&self) -> Fft {
        if self.pending.has(Op::Fft) { *self.pending.fft() } else { self.facts().fft }
    }

    /// Stage the FFT view with what follows from it, as its apply (`App::apply_fft_view`): the
    /// choices that exclude it go off, and the user Setup takes its record.
    pub(super) fn set_fft(&mut self, view: Fft) -> Result<(), Error> {
        let mut next = *self.settings();
        if view.on {
            next.take_lane1(LaneOwner::Fft, view.menu_options());
        } else {
            end_fft_cursor(&mut next);
        }
        let u = self.setup_of(&next, &view, *self.user());
        self.stage(&next, &view, &u, false)
    }

    /// Generator settings: this message's staged ones, else the App's with the calibrated limit
    /// (`gen_cal`, also before the first GEN entry, so a remote set in OSC mode or after ':MODe AG'
    /// clamps at the unit's limit).
    pub fn gen(&self) -> GenSettings {
        if self.pending.has(Op::Gen) {
            return self.pending.gen;
        }
        let mut g = *self.app().gen;
        if let Some(c) = &self.facts().gen_cal {
            g.set_cal(c);
        }
        g
    }

    /// Instrument mode: this message's pending Mode, else the App's.
    pub fn mode(&self) -> Mode {
        match self.pending.last(Op::Mode(Mode::Osc)) {
            Some(Op::Mode(m)) => m,
            _ => self.app().mode(),
        }
    }

    /// Run/Stop held once this message's ops are applied: the fw fact, then what each op makes of
    /// it. An autoset runs; a user Setup with another sweep than at the last start or STOP starts a
    /// held record anew (`App::restart_with`), every other one keeps the hold.
    pub fn stopped(&self) -> bool {
        let mut user = self.app.user().sweep;
        let (mut held, mut armed) = (self.facts().stopped, self.app.armed_sweep);
        for op in self.pending.ops() {
            match *op {
                Op::RunStop(stop) => (held, armed) = (stop, user),
                Op::Autoset => held = false,
                Op::User => {
                    user = self.pending.user.sweep;
                    held &= user == armed;
                }
                _ => {}
            }
        }
        held
    }

    /// Before a query reads the record: while a stop of this message is not applied or RUN/STOP
    /// still waits for the record it holds, the message waits (`Need::Stop`), so every read behind
    /// a stop is of the one held record. -230 when the wait ran out. A wait of the query itself is
    /// left to it.
    pub(super) fn settle_stop(&mut self) -> Result<(), Stop> {
        match self.suspended {
            Suspended::Idle if self.stopped() => {
                let asked = self.pending.last(Op::RunStop(true)) == Some(Op::RunStop(true));
                if asked || self.facts().stopping {
                    self.suspended = Suspended::Asked(Need::Stop);
                    return Err(Stop::Suspended);
                }
            }
            Suspended::Continue(Need::Stop) => self.suspended = Suspended::Idle,
            Suspended::Late => {
                self.suspended = Suspended::Idle;
                return Err(Error::DATA_STALE.into());
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn push(&mut self, op: Op) -> Result<(), Error> {
        self.pending.push(op)
    }

    pub(super) fn set_gen(&mut self, g: GenSettings) -> Result<(), Error> {
        self.pending.stage_gen(&g)
    }

    /// Set a menu value (`UserSettings::set`, with its rules between the values).
    pub(super) fn set_menu(&mut self, s: Setting, v: u8) -> Result<(), Error> {
        let mut next = *self.settings();
        next.set(s, v);
        self.stage_choices(next)
    }

    /// Several menu values as one edit: one stage, so a failed push leaves none of them staged.
    pub(super) fn set_menu_many(&mut self, items: [(Setting, u8); 8]) -> Result<(), Error> {
        let mut next = *self.settings();
        for (s, v) in items {
            next.set(s, v);
        }
        self.stage_choices(next)
    }

    /// Stage the choices `next` and the user Setup that follows from them, as the key path's menu
    /// apply. A choice or a Setup that does not change stages nothing (a polling script's repeated
    /// setter must not restart the acquisition or arm the settings saver).
    fn stage_choices(&mut self, next: UserSettings) -> Result<(), Error> {
        let view = self.fft();
        let u = self.setup_of(&next, &view, *self.user());
        self.stage(&next, &view, &u, false)
    }

    /// `u` with the menu fields of the choices `next`, under the console's depth override and the
    /// FFT view `view`.
    fn setup_of(&self, next: &UserSettings, view: &Fft, mut u: Setup) -> Setup {
        let f = self.facts();
        controls::apply_menu(
            &mut u,
            &controls::choices_under(next, f.depth_override, Some(*view)),
            f.means,
            self.held_record().as_ref(),
        );
        u
    }

    /// Queue what of `next`, `view` and `u` differs from the state so far (`all`: the values and
    /// the Setup in any case).
    fn stage(
        &mut self,
        next: &UserSettings,
        view: &Fft,
        u: &Setup,
        all: bool,
    ) -> Result<(), Error> {
        let was = self.settings();
        let tags = [
            (*view != self.fft()).then_some(Op::Fft),
            (next.stored_decode() != was.stored_decode()).then_some(Op::Decode),
            (!next.same_measures(was)).then_some(Op::Measures),
            (all || !next.same_menu(was)).then_some(Op::Menu),
            (all || u != self.user()).then_some(Op::User),
        ];
        if tags == [None; 5] {
            return Ok(());
        }
        self.pending.stage(tags, next, view, u)
    }

    /// Edit a copy of the user's Setup and stage it (`set_user`).
    pub(super) fn edit_user(&mut self, f: impl FnOnce(&mut Setup)) -> Result<(), Error> {
        let mut u = *self.user();
        f(&mut u);
        self.set_user(u)
    }

    /// Edit a copy of the generator settings and stage it (`set_gen`).
    pub(super) fn edit_gen(&mut self, f: impl FnOnce(&mut GenSettings)) -> Result<(), Error> {
        let mut g = self.gen();
        f(&mut g);
        self.set_gen(g)
    }

    /// Clamp positions / levels as the arrows do; a SetUser when the Setup changed.
    fn set_user(&mut self, mut u: Setup) -> Result<(), Error> {
        controls::clamp_ranges(&mut u, self.facts().means, self.held_record().as_ref());
        let mut next = *self.settings();
        next.follow_setup(&u);
        self.stage(&next, &self.fft(), &u, false)
    }

    pub(super) fn probe(&self, c: ChannelId) -> user::Probe {
        let s = [Setting::Ch1Probe, Setting::Ch2Probe][c.index()];
        user::Probe::of_option(self.menu()[s as usize])
    }

    /// V/div at the probe tip in uV.
    pub(super) fn tip_vdiv_uv(&self, c: ChannelId) -> u64 {
        self.tip_vdiv_uv_of(self.user(), c)
    }

    /// V/div at the probe tip in uV of `setup`'s channel `c` (the header reports the shown Setup,
    /// not the user's).
    pub(super) fn tip_vdiv_uv_of(&self, setup: &Setup, c: ChannelId) -> u64 {
        u64::from(vdiv_uv(setup.ch[c.index()].range)) * u64::from(self.probe(c).factor())
    }

    pub(super) fn menu_query(
        &self,
        s: Setting,
        vocab: &str,
        call: &mut Call,
        out: &mut Response,
    ) -> Result<(), Error> {
        call.params.done()?;
        out.write_str(vocab_word(self.menu(), s, vocab))?;
        Ok(())
    }

    pub(super) fn menu_set(
        &mut self,
        s: Setting,
        vocab: &str,
        on_option: Option<u8>,
        call: &mut Call,
    ) -> Result<(), Error> {
        let v = if let Some(on_option) = on_option {
            // a two-word ON / OFF vocabulary: a boolean parameter; `on_option` = the option index
            // of ON
            let on = call.params.boolean()?;
            if on { on_option } else { 1 - on_option }
        } else {
            call.params.choice(vocab)? as u8
        };
        // refused where the menu skips it: 64K as an invalid token, Mode Serial as a conflict, the
        // value unchanged
        if !self.settings().allowed(s, v) {
            return Err(if s == Setting::RecordLength {
                Error::ILLEGAL_PARAMETER_VALUE
            } else {
                Error::SETTINGS_CONFLICT
            });
        }
        call.params.done()?;
        self.set_menu(s, v)
    }
}

impl Common for Remote<'_> {
    fn identify(&mut self, out: &mut dyn Write) -> fmt::Result {
        // Shape the host tools match ("OWON"); the last field: project name and firmware version.
        write!(
            out,
            "OWON,{},{},Re:OWON-{}",
            self.inst.model.profile.name, self.serial, self.version
        )
    }

    /// One manual burst trigger (`*TRG`): as `:FUNCtion:BURSt:TRIGger`.
    fn trigger(&mut self) -> Result<(), Error> {
        gen_trigger(self)
    }

    /// Default scope + generator settings, scope mode, running; `UserSettings::reset` names what
    /// stays. The FFT view goes off, all its fields at their power-up values.
    fn reset(&mut self) {
        // The reset replaces the message's changes so far: an empty queue holds all of it, so no
        // push below can fail. What they set of the kept choices is in `next`.
        const _: () = assert!(PENDING > 8);
        let mut next = *self.settings();
        next.reset();
        let mut gen = GenSettings::default();
        if let Some(c) = self.gen().cal() {
            gen.set_limit(c);
        }
        let self_cal = self.pending.has(Op::SelfCal);
        self.pending.clear();
        if self_cal {
            let _ = self.push(Op::SelfCal);
        }
        let stopped = self.stopped();
        if self.mode() != Mode::Osc {
            let _ = self.push(Op::Mode(Mode::Osc));
        }
        // ahead of the Setup: on a held record its position would be fitted to that record, here
        // (`held_record`) and in `App::restart_with`
        if stopped {
            let _ = self.push(Op::RunStop(false));
        }
        // the depth override stays: the Setup the next key would build from the same choices
        let u = self.setup_of(&next, &Fft::DEFAULT, Setup::default());
        let _ = self.stage(&next, &Fft::DEFAULT, &u, true);
        if self.app().generator.is_some() {
            let _ = self.pending.stage_gen(&gen);
        }
        // the SCPI-side state of a fresh instrument (the chip's DMM state and the fw facts stay;
        // measurements and DATALEN read as fresh for the rest of the message: Pending::reset)
        self.pending.reset = true;
        self.dmm_changed |= self.dmm.drop_sets();
        self.suspended = Suspended::Idle;
        self.pair_asked = false;
    }
}
