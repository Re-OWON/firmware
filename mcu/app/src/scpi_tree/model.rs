//! The instrument model behind the SCPI tree: pending ops, the Instrument state, the per-message Facts and the Remote a handler gets.

use super::*;
use fpgamap::decode_menu::{DecodeItem, DecodeOptions};



/// Instrument mode and the top-bar acquisition state: model types (scope_core::instrument), old paths kept.
pub use fpgamap::instrument::{Mode, Status};

/// Kinds of pending `Op`s as bits (`Op::change_bit`; `Instrument::take_changes`, a host-test digest of a message).
#[cfg(test)]
pub mod change {
    /// `menu` values changed (fw: Menu::set_values; redraw).
    pub const MENU: u16 = 1 << 0;
    /// `user` Setup changed (fw: restart a running acquisition, as a menu change does).
    pub const SETUP: u16 = 1 << 1;
    /// `gen` changed (fw: generator output as after a generator key).
    pub const GEN: u16 = 1 << 2;
    /// `mode` changed (fw: as the Mode key).
    pub const MODE: u16 = 1 << 3;
    /// `stopped` changed (fw: Run/Stop toggle).
    pub const RUN: u16 = 1 << 4;
    /// AUToseton (fw: as the Auto key).
    pub const AUTOSET: u16 = 1 << 5;
    /// Selfcorrec (fw: self-calibration, as the System menu action).
    pub const SELFCAL: u16 = 1 << 6;
    /// `dmm` changed (hold, range goal, note, its queued chip plan) (fw: `dmm::Session::remote_apply`).
    pub const DMM: u16 = 1 << 7;
    /// A manual burst trigger (fw: one gen_mode[3] toggle; scpi_link `Applied::gen_trigs`).
    pub const GEN_TRIG: u16 = 1 << 8;
    /// A segment of the held segmented record was selected (`:ACQuire:SEGMents:INDex`; fw: playback).
    pub const SEGMENT: u16 = 1 << 9;
    /// The Measure > Decode options changed (`:DECode:TYPE` / `:BAUD` / `:INPut`; fw: `Command::SetDecode`).
    pub const DECODE: u16 = 1 << 10;
}

/// One change a handler emits, as a small tag; the payloads of the state ops (menu values, user Setup, generator) are
/// staged once per kind in `Pending`. The fw applies the tags after the message in message order
/// (app::scpi_link::scpi_apply walks them in place).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Op {
    /// The staged menu values (Menu::values order; Command::MenuValues, then the fw's follow-ups).
    Menu,
    /// The staged user Setup (Command::SetUser).
    User,
    /// The staged generator settings (Command::Gen).
    Gen,
    /// Command::Mode.
    Mode(Mode),
    /// Command::RunStop to the given state (true = stop).
    RunStop(bool),
    /// Command::Autoset (its `ms` = the apply time).
    Autoset,
    /// Self-calibration start (fw: the System menu action).
    SelfCal,
    /// One manual burst trigger (`*TRG`, `:FUNCtion:BURSt:TRIGger`), after the message's generator op.
    GenTrig,
    /// Show segment k (0-based) of the held segmented record (Command::SelectSegment).
    Segment(u8),
    /// The staged Measure > Decode options (Command::SetDecode).
    Decode,
}

impl Op {
    /// A state op: its end state does not depend on its order against the other state ops.
    fn is_state(&self) -> bool {
        matches!(self, Op::Menu | Op::User | Op::Gen | Op::Decode)
    }

    fn same_kind(&self, other: &Op) -> bool {
        core::mem::discriminant(self) == core::mem::discriminant(other)
    }

    /// This op's `change` bit.
    #[cfg(test)]
    pub fn change_bit(&self) -> u16 {
        match self {
            Op::Menu => change::MENU,
            Op::SelfCal => change::SELFCAL,
            Op::User => change::SETUP,
            Op::Gen => change::GEN,
            Op::Mode(_) => change::MODE,
            Op::RunStop(_) => change::RUN,
            Op::Autoset => change::AUTOSET,
            Op::GenTrig => change::GEN_TRIG,
            Op::Segment(_) => change::SEGMENT,
            Op::Decode => change::DECODE,
        }
    }
}

/// Ops one message may queue after the state-op merge (a whole *RST = 6).
pub const PENDING: usize = 12;

/// A message's ops in message order (small tags) plus one staged payload per state kind (the
/// queue is no longer 12 by-value Commands; one copy of each payload).
///
/// A state op of a kind already queued replaces nothing in the order when only state ops follow its tag (the same end
/// state with one acquisition restart); after a non-state op it gets a second tag, and every tag of a kind applies the
/// kind's staged (= last) payload: the end state and the order against Run/Stop / Mode / Autoset are the message's,
/// an intermediate payload between two non-state ops is not replayed (the next tag sets the last one anyway).
#[derive(Clone, Debug)]
pub struct Pending {
    pub(super) ops: [Op; PENDING],
    pub(super) len: u8,
    /// A *RST ran in this message: the fw facts of the message start (measurements, depth override, DATALEN) are void.
    pub(super) reset: bool,
    pub(super) menu: [u8; SETTINGS],
    pub(super) user: Setup,
    pub(super) gen: GenSettings,
    pub(super) decode: DecodeOptions,
}

impl Pending {
    pub fn new() -> Self {
        Pending {
            ops: [Op::SelfCal; PENDING],
            len: 0,
            reset: false,
            menu: [0; SETTINGS],
            user: Setup::default(),
            gen: GenSettings::default(),
            decode: 0,
        }
    }

    pub fn ops(&self) -> &[Op] {
        &self.ops[..self.len as usize]
    }

    /// The staged menu values (valid while an `Op::Menu` is queued).
    pub fn menu(&self) -> &[u8; SETTINGS] {
        &self.menu
    }

    /// The staged user Setup (valid while an `Op::User` is queued).
    pub fn user(&self) -> &Setup {
        &self.user
    }

    /// The staged generator settings (valid while an `Op::Gen` is queued).
    pub fn gen(&self) -> &GenSettings {
        &self.gen
    }

    /// The staged Decode options (valid while an `Op::Decode` is queued).
    pub fn decode(&self) -> DecodeOptions {
        self.decode
    }

    pub(super) fn has(&self, op: Op) -> bool {
        self.ops().iter().any(|o| o.same_kind(&op))
    }

    /// The last queued op of `op`'s kind.
    pub(super) fn last(&self, op: Op) -> Option<Op> {
        self.ops().iter().rev().find(|o| o.same_kind(&op)).copied()
    }

    /// Empty (after the fw applied the ops).
    pub fn clear(&mut self) {
        self.len = 0;
        self.reset = false;
    }

    /// Queue `op` (see the type). The one overflow place: more than PENDING ops in a message = -223 (Too much
    /// data), `op` dropped (its payload is not staged: `stage_*` check here first).
    pub fn push(&mut self, op: Op) -> Result<(), Error> {
        let n = self.len as usize;
        if op.is_state() {
            if let Some(j) = self.ops[..n].iter().rposition(|o| o.same_kind(&op)) {
                if self.ops[j + 1..n].iter().all(Op::is_state) {
                    return Ok(());
                }
            }
        }
        if n == PENDING {
            return Err(Error::TOO_MUCH_DATA);
        }
        self.ops[n] = op;
        self.len += 1;
        Ok(())
    }

    fn stage_menu(&mut self, v: &[u8; SETTINGS]) -> Result<(), Error> {
        self.push(Op::Menu)?;
        self.menu = *v;
        Ok(())
    }

    fn stage_user(&mut self, u: &Setup) -> Result<(), Error> {
        self.push(Op::User)?;
        self.user = *u;
        Ok(())
    }

    fn stage_decode(&mut self, d: DecodeOptions) -> Result<(), Error> {
        self.push(Op::Decode)?;
        self.decode = d;
        // ahead of a Menu op of the same run: the App checks Mode Serial of the menu values against its decode options
        let ops = &mut self.ops[..self.len as usize];
        if let Some(j) = ops.iter().rposition(|o| *o == Op::Menu) {
            if ops[j..].iter().all(Op::is_state) {
                ops[j..].rotate_right(1);
            }
        }
        Ok(())
    }

    fn stage_gen(&mut self, g: &GenSettings) -> Result<(), Error> {
        self.push(Op::Gen)?;
        self.gen = *g;
        Ok(())
    }
}

/// The model the tree reads and changes (one copy of the fw state per program message).
/// The SCPI state the fw keeps between messages (fw: UsbState::instrument): this message's ops, the DMM screen state
/// and the record read-out. Handlers get it inside a `Remote` (one engine run).
pub struct Instrument {
    /// This message's changes in message order (applied by the fw after the message: `pending`, `clear_pending`).
    pub(super) pending: Pending,
    /// A `:DMM` handler changed `dmm` (state and/or its queued plan; fw: `dmm::Session::remote_apply` after the message).
    pub dmm_changed: bool,
    /// The DMM screen state (fw DMM_UI): last frame, hold, range goal.
    pub dmm: Session,
    /// The REL / AUTO state a `:DMM` set asked for, kept until a frame shows it or `ASK_FRAMES` frames passed (the
    /// chip takes REL and AUTO-off as key presses: a set sent again before the frame shows the first must not press twice).
    pub(super) dmm_ask: DmmAsk,
    pub version: &'static str,
    pub serial: &'static str,
    /// Set by a suspending CHn? query: the channel whose record the fw takes (fw pass_usb_service takes it).
    pub screen_request: Option<usize>,
    /// A `:MEASurement:CHn:GAIN? / PHASe? / DELay?` was asked since the last `*RST`: the fw copies it into the App
    /// (`App::set_pair_asked`), which then bins the generator tone for the pair values (`App::tone_uhz`).
    pub pair_asked: bool,
    /// Set by a `:DECode:DATA? p` query whose list page is not the one the job holds: the fw moves the event list's
    /// table to that page (`scpi_after`) while the query is suspended (`decode_wait`).
    pub decode_page: Option<u8>,
    /// Set with that suspension (scpi::Error::SUSPEND): the page the query waits for. The fw takes it, polls the job
    /// once per pass and resumes the message when the page is held or its deadline passed (usb_io usb_resume_read).
    pub decode_wait: Option<u8>,
    /// Set by the fw just before it resumes a `:DECode:DATA?` suspension: the resumed run answers the page or -230
    /// (deadline), never suspends again. The query takes it.
    pub decode_resumed: bool,
    /// Set by a `:DECode:DATA? p` query whose next row does not fit the transport's reply buffer (fw USBTMC
    /// OUTPUT_SIZE / CDC TxQueue: 1024 B, a 64-row page up to 3.7 KB): the fw sends the partial reply (USBTMC: a
    /// transfer without EOM) and resumes the message once it left or its deadline passed (usb_io usb_resume_read).
    pub decode_drain: bool,
    /// The page and its next entry of a `:DECode:DATA?` that suspended on a full reply buffer (`decode_drain`): the
    /// resumed run continues there (-230 when the fw resumed it at the deadline: `decode_resumed`). Dropped with the
    /// message (device clear).
    pub decode_next: Option<(u8, u8)>,
}

/// The fw-only facts of one message (fw scpi_sync builds them before execute / resume): borrowed by
/// the run's `Remote` next to the App, never copied into the Instrument.
#[derive(Clone, Copy)]
pub struct Facts<'a> {
    /// The calibrated generator level limit (fw: Acquire::gen_cal), applied to the App's generator settings read here.
    pub gen_cal: Option<fpgamap::gen::GenCal>,
    /// A record read-out can start (an acquisition runs, no csv save holds it, no self-cal owns it): a CHn? query of
    /// an executed message starts with `ScreenRead::Idle`, else `ScreenRead::Unavailable` (`Remote::new`).
    pub screen_available: bool,
    /// Run/Stop held (fw: the shown acquisition is held); a pending Run/Stop overlays it (`Remote::stopped`).
    pub stopped: bool,
    /// The top bar's acquisition state (fw main_screen, the shown setup).
    pub status: Status,
    /// Points the next CHn? returns, HEAD `DATALEN` (fw: from the shown acquisition and the last TAKE_LEN;
    /// SCREEN_POINTS except a running roll record, `scope_core::start::screen_cut` / `Window::screen_skip`).
    pub screen_len: usize,
    /// Running means of the trigger sources (AC trigger level reference).
    pub means: Means,
    /// The fw's FFT view is on: menu applies keep Sample acquisition then and the record depth =
    /// `fft_size` (controls::apply_menu).
    pub fft_on: bool,
    /// The FFT view's take size (controls::MenuChoices::fft_size), read with `fft_on`.
    pub fft_size: fpgamap::take::FftSize,
    /// The console `SHADOW DEPTH` record depth override (shadow::depth): a menu apply uses it instead of the menu's
    /// depth, as the key path's menu_choices does (else an SCPI menu write and the next key Set compute two Setups
    /// from one menu, and the second restart ends a STOP; 8.x-REF unit run).
    pub depth_override: Option<fpgamap::acq::Depth>,
    /// The segmented record of the shown acquisition (`SegFacts`; all 0 when it is not segmented).
    pub seg: SegFacts,
    /// The held decode job (fw AcqState::decode), read by `:DECode:DATA?` / `:DECode:COUNt?`.
    pub decode: &'a fpgamap::decode_job::DecodeJob,
}

/// The decode job of `Facts::new` (no key: nothing listed).
static NO_DECODE: fpgamap::decode_job::DecodeJob = fpgamap::decode_job::DecodeJob::new();

/// The segment state of the shown acquisition, read by fw scpi_sync from the FPGA (0 for a record that is not
/// segmented: `fpgamap::start::segment_count`, `Acquire::segment_shown`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SegFacts {
    /// Finished segments (0x1C SEG_COUNT).
    pub count: u8,
    /// The segment shown: the selected one while held (`Acquire::select_segment`), else the newest finished one.
    pub index: u8,
    /// The shown segment's trigger time after segment 0's, in core clocks (`fpgamap::start::segment_time_clocks`);
    /// meaningful while held with `count` > 0.
    pub time_clocks: u64,
}

impl Facts<'static> {
    pub const fn new() -> Self {
        Facts {
            gen_cal: None,
            screen_available: false,
            stopped: false,
            status: Status::Auto,
            screen_len: SCREEN_POINTS,
            means: controls::NO_MEANS,
            fft_on: false,
            fft_size: fpgamap::take::FftSize::K8,
            depth_override: None,
            seg: SegFacts { count: 0, index: 0, time_clocks: 0 },
            decode: &NO_DECODE,
        }
    }
}

/// One engine run's device (`scpi::Device::Run`): the Instrument plus safe borrows of the App (menu, user Setup,
/// generator, mode, measurements, the shown acquisition) and the fw facts. Reads overlay this message's pending ops.
pub struct Remote<'v> {
    pub(super) inst: &'v mut Instrument,
    pub(super) app: &'v App,
    pub(super) facts: &'v Facts<'v>,
    /// The run's screen read-out state (`:DATa:WAVe:SCReen:CHn?`, cooperative, the query suspends): the codes of a
    /// `Ready` outcome are borrowed from the fw's read-out buffer for this run only.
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
}

/// The record read-out behind `:DATa:WAVe:SCReen:CHn?`. The query never waits: with `Idle` it sets
/// `screen_request` and suspends the message (scpi::Error::SUSPEND); the fw takes the record, polls READY once per
/// main-loop pass (keys, USB and the watchdog served in between) and resumes the message with `Ready` / `NoRecord`.
#[derive(Clone, Copy, Debug)]
pub enum ScreenRead<'c> {
    /// No record path (no acquisition hardware / no running acquisition / a csv save holds it): -230.
    Unavailable,
    /// A read-out can start.
    Idle,
    /// READY came for the requested channel: the fw popped the record and released it; these are its screen codes
    /// (the stock screen points of its display window; a running roll record: its written points only).
    Ready(&'c [i8]),
    /// No READY within the fw's deadline, or the acquisition changed meanwhile (released): -230.
    NoRecord,
}

/// System settings *RST leaves as they are (SCPI-99 *RST: no communication / display preferences).
const KEPT_ON_RESET: [Setting; 6] = [
    Setting::Brightness,
    Setting::BacklightTime,
    Setting::MenuTime,
    Setting::LogInterval,
    Setting::ShutdownTime,
    Setting::AutoDim,
];

/// A flag a `:DMM` set asked for and the frame count (`Session::frames`) it was asked at.
#[derive(Clone, Copy, Default)]
pub(super) struct DmmAsk {
    pub rel: Option<(bool, u32)>,
    pub auto: Option<(bool, u32)>,
}

/// Frames a key press may take to show in the chip's flags (twice the settle wait of a range goal); after that the
/// frame flag is the state again, so a press the chip refused does not hold a wrong answer.
pub(super) const ASK_FRAMES: u32 = 2 * ::dmm::GOAL_SETTLE_FRAMES as u32;

impl DmmAsk {
    /// The state of a flag: the asked one while its frame has not shown it and fewer than `ASK_FRAMES` frames
    /// passed (a smaller frame count = a new DMM start: expired), else `shown`; an ask that ended is dropped.
    pub(super) fn state(ask: &mut Option<(bool, u32)>, frames: u32, shown: bool) -> bool {
        match *ask {
            Some((on, at)) if on != shown && frames >= at && frames - at < ASK_FRAMES => on,
            _ => {
                *ask = None;
                shown
            }
        }
    }
}

/// The model name: the one source of `:MODel?`, `*IDN?` and the DMM session variant.
pub const MODEL: &str = "HDS307S";

/// A fresh DMM session whose variant follows `MODEL` (stock: the variant comes from the *IDN model string).
pub fn dmm_session() -> Session {
    let mut s = Session::new();
    s.variant = ::dmm::Variant::from_model(MODEL);
    s
}

impl Instrument {
    pub fn new(version: &'static str, serial: &'static str) -> Self {
        Instrument {
            pending: Pending::new(),
            dmm_changed: false,
            dmm: dmm_session(),
            dmm_ask: DmmAsk::default(),
            version,
            serial,
            screen_request: None,
            pair_asked: false,
            decode_page: None,
            decode_wait: None,
            decode_resumed: false,
            decode_drain: false,
            decode_next: None,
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

    /// The pending ops' kinds (+ DMM) as `change` bits, cleared with them (host tests).
    #[cfg(test)]
    pub fn take_changes(&mut self) -> u16 {
        let dmm = if core::mem::take(&mut self.dmm_changed) { change::DMM } else { 0 };
        let c = self.pending.ops().iter().fold(dmm, |c, o| c | o.change_bit());
        self.pending.clear();
        c
    }
}

static NO_MEAS: [Option<Update>; 2] = [None; 2];

impl<'v> Remote<'v> {
    /// The run's device: `inst` with read borrows of the App and this message's fw facts; the screen read-out is
    /// `Idle` / `Unavailable` (`Facts::screen_available`).
    pub fn new(inst: &'v mut Instrument, app: &'v App, facts: &'v Facts<'v>) -> Self {
        let screen = if facts.screen_available { ScreenRead::Idle } else { ScreenRead::Unavailable };
        Remote { inst, app, facts, screen }
    }

    /// The resumed run of a message a CHn? query suspended: `read` = the fw's read-out outcome (`Ready` codes stay
    /// in the fw's buffer while this run lives).
    pub fn resumed(inst: &'v mut Instrument, app: &'v App, facts: &'v Facts<'v>, read: ScreenRead<'v>) -> Self {
        Remote { inst, app, facts, screen: read }
    }

    pub(super) fn app(&self) -> &App {
        self.app
    }

    /// The fw facts of this message.
    pub fn facts(&self) -> &Facts<'v> {
        self.facts
    }

    /// An acquisition runs (fw: FPGA up, acq setup present). Without it RUN/STOP, AUToseton and Selfcorrec answer -241
    /// instead of a silent no-op.
    pub fn acquisition(&self) -> bool {
        self.app.acq_setup().is_some()
    }

    /// Last measurement per channel (none after a *RST of this message).
    pub fn meas(&self) -> &[Option<Update>; 2] {
        if self.pending.reset { &NO_MEAS } else { self.app.meas_last() }
    }

    /// The Setup the measurements were taken with = the shown acquisition (else the user's; default after a *RST).
    pub fn meas_setup(&self) -> Setup {
        if self.pending.reset {
            return Setup::default();
        }
        self.app.acq_setup().unwrap_or(*self.app.user())
    }

    /// HEAD DATALEN (`Facts::screen_len`; SCREEN_POINTS after a *RST of this message).
    pub fn screen_len(&self) -> usize {
        if self.pending.reset { SCREEN_POINTS } else { self.facts.screen_len }
    }

    /// The console depth override (none after a *RST of this message).
    fn depth_override(&self) -> Option<fpgamap::acq::Depth> {
        if self.pending.reset { None } else { self.facts.depth_override }
    }

    /// The user's Setup: this message's staged one, else the App's.
    pub fn user(&self) -> &Setup {
        self.pending_user().unwrap_or_else(|| self.app().user())
    }

    /// The Setup a pending SetUser of this message carries.
    pub fn pending_user(&self) -> Option<&Setup> {
        self.pending.has(Op::User).then_some(&self.pending.user)
    }

    /// Menu setting values (Menu::values order): this message's staged ones, else the App's.
    pub fn menu(&self) -> [u8; SETTINGS] {
        if self.pending.has(Op::Menu) {
            self.pending.menu
        } else {
            self.app().settings.values()
        }
    }

    /// A Math option is on (no command changes it, so it is never staged).
    fn math_on(&self) -> bool {
        self.app().settings.math() != 0
    }

    /// The Measure > Decode options: this message's staged ones, else the App's.
    pub(super) fn decode_opts(&self) -> DecodeOptions {
        if self.pending.has(Op::Decode) {
            self.pending.decode
        } else {
            self.app().settings.decode()
        }
    }

    /// The menu's field edit on the Decode options: `item` set to option `v`, staged (`UserSettings::set_decode` after the message); nothing staged when the word does not change.
    pub(super) fn decode_put(&mut self, item: DecodeItem, v: usize) -> Result<(), Error> {
        let cur = self.decode_opts();
        let o = item.put(cur, v as u8);
        // an unchanged word stages nothing (a polling script's repeated setter must not apply a command / arm the settings saver)
        if o == cur {
            return Ok(());
        }
        self.pending.stage_decode(o)?;
        // the serial trigger follows the protocol, as on the key path; a protocol it cannot run for ends it
        let mut values = self.menu();
        let kind = &mut values[Setting::TriggerType as usize];
        if *kind != fpgamap::acq::TrigKind::Serial as u8 {
            return Ok(());
        }
        if !fpgamap::user::serial_trigger_ok(&self.menu(), o) {
            *kind = fpgamap::acq::TrigKind::Edge as u8;
            self.pending.stage_menu(&values)?;
        }
        self.derive_user(&values)
    }

    /// Generator settings: this message's staged ones, else the App's with the calibrated limit (`gen_cal`, also
    /// before the first GEN entry, so a remote set in OSC mode or after ':MODe AG' clamps at the unit's limit).
    pub fn gen(&self) -> GenSettings {
        if self.pending.has(Op::Gen) {
            return self.pending.gen;
        }
        let mut g = self.app().gen;
        if let Some(c) = &self.facts.gen_cal {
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

    /// Run/Stop held: this message's pending Run/Stop, else the fw fact.
    pub fn stopped(&self) -> bool {
        match self.pending.last(Op::RunStop(false)) {
            Some(Op::RunStop(stop)) => stop,
            _ => self.facts.stopped,
        }
    }

    pub(super) fn push(&mut self, op: Op) -> Result<(), Error> {
        self.pending.push(op)
    }

    pub(super) fn set_gen(&mut self, g: GenSettings) -> Result<(), Error> {
        self.pending.stage_gen(&g)
    }

    /// Set a menu value and put the menu choices into the user's Setup (as the key path's apply_menu).
    pub(super) fn set_menu(&mut self, s: Setting, v: u8) -> Result<(), Error> {
        let mut values = self.menu();
        let mut changed = values[s as usize] != v;
        values[s as usize] = v;
        // a channel switched on at 64K stores 32K
        changed |= menu::coerce_length(&mut values, self.math_on());
        // Mode Serial that cannot run (I2C / SPI with a channel off) is stored as Edge, as `UserSettings::set` does
        if values[Setting::TriggerType as usize] == fpgamap::acq::TrigKind::Serial as u8 && !fpgamap::user::serial_trigger_ok(&values, self.decode_opts()) {
            values[Setting::TriggerType as usize] = 0;
            changed = true;
        }
        if changed {
            self.pending.stage_menu(&values)?;
        }
        self.derive_user(&values)
    }

    /// The menu choices of `values` and the decode options (staged ones first) into the user's Setup.
    fn derive_user(&mut self, values: &[u8; SETTINGS]) -> Result<(), Error> {
        let mut u = *self.user();
        // Invert is not a menu value (runtime only): the user setup keeps its own
        // nor is the Segments choice (`:ACQuire:SEGMents` sets it in the user setup; SetUser syncs the menu)
        let (invert, segments) = ([u.ch[0].invert, u.ch[1].invert], u.segments());
        // the key path's builder (`UserSettings::choices_of`: serial options, Math coercion) over the staged values;
        // the user setup's own invert / segments and the facts' FFT view replace the record's
        let mut m = self.app().settings.choices_of(values, self.decode_opts());
        m.invert = invert;
        m.segments = segments;
        m.fft_on = self.facts.fft_on;
        m.fft_size = self.facts.fft_size;
        if let Some(d) = self.depth_override() {
            m.depth = d;
        }
        controls::apply_menu(&mut u, &m, self.facts.means);
        self.set_user(u)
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
        controls::clamp_ranges(&mut u, self.facts.means);
        if u != *self.user() {
            self.pending.stage_user(&u)?;
        }
        Ok(())
    }

    pub(super) fn probe(&self, c: usize) -> u64 {
        let s = [Setting::Ch1Probe, Setting::Ch2Probe][c & 1];
        u64::from(user::PROBE_FACTOR[(self.menu()[s as usize] as usize).min(user::PROBE_FACTOR.len() - 1)])
    }

    /// V/div at the probe tip in uV.
    pub(super) fn tip_vdiv_uv(&self, c: usize) -> u64 {
        self.tip_vdiv_uv_of(self.user(), c)
    }

    /// V/div at the probe tip in uV of `setup`'s channel `c` (the header reports the shown Setup, not the user's).
    pub(super) fn tip_vdiv_uv_of(&self, setup: &Setup, c: usize) -> u64 {
        vdiv_uv(setup.ch[c & 1].range) as u64 * self.probe(c)
    }

    pub(super) fn menu_query(&self, s: Setting, vocab: &[&str], call: &mut Call, out: &mut Response) -> Result<(), Error> {
        call.params.done()?;
        out.write_str(vocab_word(&self.menu(), s, vocab))?;
        Ok(())
    }

    pub(super) fn menu_set(&mut self, s: Setting, vocab: &[&str], flag: bool, call: &mut Call) -> Result<(), Error> {
        let v = if flag {
            // a two-word ON / OFF vocabulary: a boolean parameter, the index = whether the word order puts ON second
            let on = call.params.boolean()?;
            (on == (vocab[1] == "ON")) as u8
        } else {
            call.params.choice(vocab)? as u8
        };
        // a 64K that is not offered is refused as an invalid token, value unchanged
        if s == Setting::RecordLength && v == menu::LENGTH_64K && !menu::length_64k_allowed(&self.menu(), self.math_on()) {
            return Err(Error::ILLEGAL_PARAMETER_VALUE);
        }
        // refused where the menu skips it
        if s == Setting::TriggerType && v == fpgamap::acq::TrigKind::Serial as u8 {
            if !fpgamap::user::serial_trigger_ok(&self.menu(), self.decode_opts()) {
                return Err(Error::SETTINGS_CONFLICT);
            }
        }
        call.params.done()?;
        self.set_menu(s, v)
    }
}

impl Common for Remote<'_> {
    fn identify(&mut self, out: &mut dyn Write) -> fmt::Result {
        // Stock shape (tools match "OWON"); the version field names the own firmware.
        write!(out, "OWON,{},{},newmcu-{}", MODEL, self.serial, self.version)
    }

    /// One manual burst trigger (`*TRG`): as `:FUNCtion:BURSt:TRIGger`.
    fn trigger(&mut self) -> Result<(), Error> {
        gen_trigger(self)
    }

    /// Default scope + generator settings, scope mode, running; system settings (KEPT_ON_RESET) stay.
    fn reset(&mut self) {
        // the ops in the old apply order (Mode, menu values, user Setup, generator, Run); a full queue drops the rest
        // (-223 at the message's next op; an empty queue holds a whole reset, PENDING >= 6)
        let fresh = menu::UserSettings::new().values();
        let mut values = self.menu();
        for (s, v) in values.iter_mut().enumerate() {
            if !KEPT_ON_RESET.iter().any(|&k| k as usize == s) {
                *v = fresh[s];
            }
        }
        let mut gen = GenSettings::default();
        if let Some(c) = self.gen().cal() {
            gen.set_limit(c);
        }
        let stopped = self.stopped();
        if self.mode() != Mode::Osc {
            let _ = self.push(Op::Mode(Mode::Osc));
        }
        // the decode options live outside the menu values: type, input, baud and the rest return to their defaults
        if self.decode_opts() != fpgamap::decode_menu::DEFAULT {
            let _ = self.pending.stage_decode(fpgamap::decode_menu::DEFAULT);
        }
        let _ = self.pending.stage_menu(&values);
        let _ = self.pending.stage_user(&Setup::default());
        // the FFT view and the depth override stay on: the Setup the next key would build from the same choices
        let _ = self.derive_user(&values);
        let _ = self.pending.stage_gen(&gen);
        if stopped {
            let _ = self.push(Op::RunStop(false));
        }
        // the SCPI-side state of a fresh instrument (the chip's DMM state and the fw facts stay; measurements, depth
        // override and DATALEN read as fresh for the rest of the message: Pending::reset)
        self.pending.reset = true;
        self.dmm.drop_plan();
        self.dmm_ask = DmmAsk::default();
        self.screen_request = None;
        self.decode_page = None;
        self.decode_wait = None;
        self.decode_next = None;
        self.decode_drain = false;
        self.pair_asked = false;
    }
}
