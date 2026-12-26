//! Host tests: the key path and the SCPI path (FFT: the console FFT path, there is no SCPI FFT node) give
//! equal register-write logs and equal Setups for timebase, channel on/off, Run/Stop, Autoset, Mode and FFT on. Both
//! front-ends run as the fw runs them (fw keys.rs menu_key, fw scpi_link.rs remote_facts /
//! apply_ops, fw keys.rs fft_view_apply) over the real start sequence on a logging bus.
extern crate std;
use crate::acquisition::StartRefused;
use std::format;
use std::string::String;
use std::vec::Vec;

use crate::command::*;
use crate::controls::{Means, NO_MEANS, apply_menu, fft_item_store, fft_view_store, menu_choices};
use crate::scpi_tree::{Facts, Instrument, Mode, Remote, SegFacts, TREE};
use fpga_model::RegFile;
use fpgamap::Bus;
use fpgamap::regs::addr::GEN_ON;
use scope_core::acq::Depth;
use scope_core::fe::Cal;
use scope_core::fft::{Fft, MenuItem};
use scope_core::gen::Gen;
use scope_core::setup::Setup;
use scpi::test_support::Sink;
use scpi::{Run, Scpi, Transport};
use ui::menu::{Event, Key, Menu, UserSettings};

/// Engine model. start = fpgamap::start::start, the register sequence of fw acquire::Acquire::start (zero calibration
/// record; the capture-phase writes of the fw are not modelled); held / run_stop = fw Acquire::held /
/// run_stop on the stopped flag (stop: fpgamap::start::stop, resume: fpgamap::start::resume_setup); FFT view and depth =
/// fw take_run::TakeRunner::fft_view_cfg / set_fft_view / depth; the generator writes one marker
/// row (GEN_ON) per call.
pub(crate) struct Engine {
    cal: Cal,
    stopped: bool,
    /// As fpgamap::acquire::Acquire: the split of the last start or resume (`RecordView::split`).
    split: i16,
    /// SEG_COUNT of the model (fw: the FPGA row 0x1C) and the segments `select_segment` showed
    seg_count: u8,
    picked: Vec<u8>,
    view: Option<Fft>,
    /// The record depth override (console `SHADOW DEPTH`).
    pub(crate) depth: Option<Depth>,
    /// cal_master gives `cal` (fw Acquire::master: the parsed master record), false = it does not parse
    master: bool,
    /// the correction in force (fw Acquire::set_correction: stored for the next start)
    correction: scope_core::selfcal::Correction,
    /// the file-load side
    pub(crate) arb: ArbModel,
    /// the logging bus the port writes to (fw: AppPorts' `&FpgaBus`)
    pub(crate) bus: RegFile,
}
/// The fw's file-load mirror (files::arb `Link::running`) and the generator writes the engine saw (fw
/// Acquire::set_gen / retune_gen: a file slot is only requested there, never rendered).
#[derive(Default)]
pub(crate) struct ArbModel {
    pub(crate) loading: bool,
    pub(crate) sets: Vec<Option<Gen>>,
    retunes: usize,
    /// `set_gen` and `retune_gen` answer this refusal (fw Acquire: `scope_check`, `gen_cal`)
    pub(crate) refuse: Option<GenError>,
}
impl Engine {
    /// An Engine with no FFT view yet (the shape the FFT view tests and the SCPI bench use).
    pub(crate) fn default_for_fft_test() -> Engine {
        Engine {
            cal: plain_cal(),
            stopped: false,
            split: 0,
            seg_count: 0,
            picked: Vec::new(),
            view: None,
            depth: None,
            master: true,
            correction: scope_core::selfcal::ZERO,
            arb: ArbModel::default(),
            bus: RegFile::default(),
        }
    }
}
impl FftView for Engine {
    fn fft_view(&self) -> Option<Fft> {
        self.view
    }
    fn set_fft_view(&mut self, view: &Fft) {
        self.view = Some(*view);
    }
    fn depth(&self) -> Option<Depth> {
        self.depth
    }
}
impl Ports for Engine {
    type Outcome = bool;
    fn start(&mut self, setup: &Setup) -> bool {
        // fpgamap/src/acquire.rs start_gate: no calibration record = refused, nothing written
        if !self.master {
            return false;
        }
        fpgamap::start::start(&mut self.bus, &self.cal, setup);
        self.split = setup.acq().split_i16();
        self.stopped = false;
        true
    }
    fn refused(outcome: &bool) -> Option<StartRefused> {
        (!outcome).then_some(StartRefused::Calibration)
    }
    /// As fpgamap::acquire::Acquire::pan: a held record pans, a running one restarts (None). The
    /// window registers and the clamp of h_pos are not modelled.
    fn pan(&mut self, _shown: &Setup, user: &Setup) -> Option<i64> {
        self.stopped.then_some(user.h_pos_ps)
    }
    fn record_split(&self) -> i16 {
        self.split
    }
    fn force(&mut self) {
        fpgamap::start::force(&mut self.bus);
    }
    fn trig_means(&self) -> Means {
        NO_MEANS
    }
    fn held(&mut self, __shown: &Setup) -> bool {
        self.stopped
    }
    fn run_stop(&mut self, shown: &Setup) {
        let stop = !self.stopped;
        if stop {
            fpgamap::start::stop(&mut self.bus, shown);
        } else {
            fpgamap::start::resume_setup(&mut self.bus, shown, &mut self.split);
        }
        self.stopped = stop;
    }
    /// fw fpgamap::acquire::Acquire::select_segment: held and segmented and k < SEG_COUNT, else nothing written; the
    /// write is fpgamap::start::select_segment's SEG_SEL (RELEASE / TAKE need a read-out claim: not modelled).
    fn select_segment(&mut self, shown: &Setup, k: u8) -> bool {
        if shown.acq().derive().segments() <= 1 || !self.stopped || k >= self.seg_count {
            return false;
        }
        fpgamap::Bus::set(&mut self.bus, fpgamap::regs::SEG_SEL, u16::from(k));
        self.picked.push(k);
        true
    }
    fn gen_cal(&self) -> Option<scope_core::gen::GenCal> {
        None
    }
    fn set_gen(&mut self, g: Option<&Gen>) -> Result<Option<scope_core::gen::GenRegs>, GenError> {
        self.arb.sets.push(g.copied());
        self.bus.write_raw(GEN_ON, 0);
        if let Some(id) = self.arb.refuse {
            return Err(id);
        }
        // the model's registers: a recognisable word per setting (fw Acquire::set_gen returns gen::apply's GenRegs)
        Ok(g.map(|g| scope_core::gen::GenRegs {
            band_word: g.ampl_mv as u16,
            band_ref: 7,
            gain: 9,
            phase: g.f_uhz,
        }))
    }
    fn retune_gen(&mut self, _g: &Gen) -> Result<(), GenError> {
        self.arb.retunes += 1;
        if let Some(why) = self.arb.refuse {
            return Err(why);
        }
        self.bus.write_raw(GEN_ON, 1);
        Ok(())
    }
    fn arb_loading(&self) -> bool {
        self.arb.loading
    }
    fn cal_master(&self) -> Option<Cal> {
        self.master.then(|| self.cal.clone())
    }
    fn set_correction(&mut self, c: &scope_core::selfcal::Correction) {
        self.correction = *c;
    }
}

/// One unit: the App, the menu, the fw screen state a key route touches, the engine and the bus (menu_key_tests uses
/// it for the key route tests).
pub(crate) struct Unit {
    pub(crate) app: App,
    pub(crate) menu: Menu,
    cursors: ui::cursor::Cursors,
    pub(crate) note: ui::note::Note,
    pub(crate) dmm: dmm::Session,
    pub(crate) act: Option<ui::menu::Act>,
    pub(crate) redraw: ui::sweep::Redraw,
    pub(crate) engine: Engine,
    scpi: Scpi<Instrument>,
    i: Instrument,
}

impl Unit {
    /// Boot as the fw does: the menu choices into the default Setup (fw boot), one start_shown; the log starts empty.
    pub(crate) fn boot() -> Unit {
        let mut u = Unit {
            app: App::new(Setup::default(), UserSettings::new()),
            menu: Menu::new(),
            cursors: ui::cursor::Cursors::default(),
            note: ui::note::Note::new(),
            dmm: dmm::Session::new(),
            act: None,
            redraw: ui::sweep::Redraw::default(),
            engine: Engine {
                cal: plain_cal(),
                stopped: false,
                split: 0,
                seg_count: 0,
                picked: Vec::new(),
                view: None,
                depth: None,
                master: true,
                correction: scope_core::selfcal::ZERO,
                arb: ArbModel::default(),
                bus: RegFile::default(),
            },
            scpi: Scpi::new(&TREE),
            i: Instrument::new("v1", "0001"),
        };
        apply_menu(&mut u.app.user, &menu_choices(&u.app.settings, &u.engine), NO_MEANS);
        u.app.start_shown(&mut u.engine, *u.app.user);
        assert!(u.app.acq_setup.is_some());
        u.engine.bus.clear_log();
        u
    }

    /// One key as fw menu_key routes it (no About page open): `App::key`, then for a scope key `key_after_menu`.
    pub(crate) fn key(&mut self, key: Key) -> Event {
        self.key_did(key).0
    }

    /// `key` with the console KEY reply text (fw console_cmd keys: `KEY <name> <KeyReply>`).
    fn key_reply(&mut self, key: Key) -> String {
        let (event, did) = self.key_did(key);
        format!("{:?}", crate::command::KeyReply(event, did))
    }

    /// The fw menu_key stages without the hardware menu effects (disk, kick, battery: fw `menu_effects`).
    fn key_did(&mut self, key: Key) -> (Event, crate::command::KeyDid) {
        let ms = 1000;
        let u = self;
        let mut k = crate::key_route::KeyUi {
            menu: &mut u.menu,
            note: &mut u.note,
            dmm: &mut u.dmm,
            act: &mut u.act,
            redraw: &mut u.redraw,
            about_open: false,
        };
        match u.app.key(&mut u.engine, &mut k, key, ms) {
            crate::key_route::KeyStep::Done(event) => (event, crate::command::KeyDid::Nothing),
            crate::key_route::KeyStep::AboutClose => {
                (Event::Redraw, crate::command::KeyDid::Nothing)
            }
            crate::key_route::KeyStep::Menu { result, overlay: true } => {
                (result.event, crate::command::KeyDid::Nothing)
            }
            crate::key_route::KeyStep::Menu { result, overlay: false } => {
                let press = crate::keyrep::Press { key, repeat: 0 };
                let after = u.app.key_after_menu(
                    &mut u.engine,
                    &mut u.menu,
                    &mut u.cursors,
                    &mut u.note,
                    press,
                    result,
                    ms,
                );
                (result.event, after.did)
            }
        }
    }

    /// The fw facts from the unit state (fw remote_facts: the facts these commands read).
    fn sync(&mut self) -> Facts<'static> {
        let i = &mut self.i;
        i.dmm = ::dmm::Session::new();
        let mc = menu_choices(&self.app.settings, &self.engine);
        Facts {
            screen_available: true,
            stopped: self.app.acq_setup.is_some() && self.engine.stopped,
            record_split: self.engine.split,
            means: NO_MEANS,
            fft_on: mc.runtime.fft.is_some(),
            fft_size: mc.runtime.fft.unwrap_or(scope_core::take::FftSize::K8),
            depth_override: self.engine.depth(),
            seg: SegFacts {
                count: self.engine.seg_count,
                index: self
                    .engine
                    .picked
                    .last()
                    .copied()
                    .unwrap_or(self.engine.seg_count.saturating_sub(1)),
                time_clocks: 0,
            },
            ..Facts::new()
        }
    }

    /// One SCPI message as the fw runs it (remote_facts, execute, apply_ops); the reply without LF.
    pub(crate) fn scpi(&mut self, msg: &str) -> String {
        self.scpi_between(msg, |_| ())
    }

    /// `scpi` with `between` run after the message staged its changes and before they are applied.
    pub(crate) fn scpi_between(&mut self, msg: &str, between: impl FnOnce(&mut App)) -> String {
        let facts = self.sync();
        let mut out = Sink::new();
        let run = self
            .scpi
            .execute(
                Transport::Usbtmc,
                &mut Remote::new(&mut self.i, &self.app, &facts),
                msg.as_bytes(),
                &mut out,
            )
            .unwrap();
        assert_eq!(run, Run::Complete);
        let u = self;
        between(&mut u.app);
        if u.i.has_pending() {
            let done = crate::scpi_link::apply_ops(
                &mut u.app,
                &mut u.engine,
                &mut u.i,
                |_| ui::refs::RefMenuWrite { display: 0 },
                1000,
            );
            assert_eq!(done.failed, None);
            if let Some(message) = done.start_note {
                // fw pass/scpi_link.rs apply_ops: the note line after the app ops
                u.note.show(1000, message);
            }
        }
        let s = String::from_utf8(out.0).unwrap();
        s.strip_suffix('\n').unwrap_or(&s).into()
    }

    /// The console FFT view switch as fw console FFT runs it (fw fft_view_apply; no self-cal runs).
    fn console_fft(&mut self, on: bool) {
        self.console_fft_view(&Fft { on, ..Default::default() });
    }

    /// The console `FFT view` command with a whole view config.
    pub(crate) fn console_fft_view(&mut self, view: &Fft) {
        let u = self;
        if u.app.console_fft_view(&mut u.engine, &mut u.menu, view) {
            u.app.restart_with(&mut u.engine);
        }
    }
}

/// The key unit and the SCPI unit after their action: equal register-write logs, user Setup, shown Setup, mode, run state.
fn assert_same(k: &Unit, s: &Unit, what: &str) {
    assert_eq!(k.engine.bus.writes(), s.engine.bus.writes(), "{what}: register writes");
    assert_eq!(*k.app.user, *s.app.user, "{what}: user Setup");
    assert_eq!(k.app.acq_setup, s.app.acq_setup, "{what}: shown Setup");
    assert_eq!(
        (k.app.mode, k.app.dmm_request, k.engine.stopped),
        (s.app.mode, s.app.dmm_request, s.engine.stopped),
        "{what}: mode / run state"
    );
    assert_eq!(
        k.app.autoset.as_ref().map(|a| a.due_ms),
        s.app.autoset.as_ref().map(|a| a.due_ms),
        "{what}: autoset"
    );
}

#[test]
fn timebase_key_and_scpi_write_the_same() {
    let mut k = Unit::boot();
    let tb = k.app.user.tb;
    for key in [Key::Hor, Key::Return, Key::Up] {
        k.key(key);
    }
    assert_eq!(k.app.user.tb, tb + 1, "HOR focus Up: the next timebase");
    assert!(!k.engine.bus.writes().is_empty(), "a restart");
    let scale = k.scpi(":HOR:SCAL?");
    let mut s = Unit::boot();
    s.scpi(&std::format!(":HOR:SCAL {scale}"));
    assert_same(&k, &s, "timebase");
}

#[test]
fn channel_on_off_key_and_scpi_write_the_same() {
    for round in 0..2 {
        let mut k = Unit::boot();
        let mut s = Unit::boot();
        if round == 1 {
            // CH2 (on at power-up) off first on both units, then on
            s.scpi(":CH2:DISP OFF");
            for key in [Key::Ch2, Key::F1, Key::Ch2] {
                k.key(key);
            }
            k.engine.bus.clear_log();
            s.engine.bus.clear_log();
        }
        let on = k.app.user.ch[1].on;
        for key in [Key::Ch2, Key::F1, Key::Ch2] {
            k.key(key);
        }
        assert_eq!(k.app.user.ch[1].on, !on, "CH2 Switch");
        assert!(!k.engine.bus.writes().is_empty(), "a restart");
        s.scpi(if on { ":CH2:DISP OFF" } else { ":CH2:DISP ON" });
        assert_same(&k, &s, "channel on/off");
    }
}

#[test]
fn run_stop_key_and_scpi_write_the_same() {
    let (mut k, mut s) = (Unit::boot(), Unit::boot());
    k.key(Key::RunStop);
    s.scpi(":RUNNing STOP");
    assert!(k.engine.stopped && !k.engine.bus.writes().is_empty());
    assert_same(&k, &s, "stop");
    k.key(Key::RunStop);
    s.scpi(":RUNNing RUN");
    assert!(!k.engine.stopped);
    assert_same(&k, &s, "run");
}

/// A user-function change in STOP keeps STOP (our design).
/// The held record and its shown Setup stay; `:RUNNing?` stays STOP; RUN starts with the changed
/// user Setup. The SCPI menu write (`:CH1:COUPling AC`) and the CH1 page-1 Coupling key (KEY CH1 F2
/// `Set(Ch1Coupling, n)`) alike.
#[test]
fn a_setting_change_in_stop_keeps_stop_and_run_starts_with_it() {
    let (mut k, mut s) = (Unit::boot(), Unit::boot());
    for u in [&mut k, &mut s] {
        u.key(Key::RunStop);
        assert!(u.engine.stopped);
    }
    let shown = s.app.acq_setup;
    s.scpi(":CH1:COUP AC");
    assert_eq!(s.scpi(":CH1:COUP?").trim(), "AC");
    k.key(Key::Ch1);
    assert!(k.key_reply(Key::F2).starts_with("Set(Ch1Coupling, "), "CH1 page 1 F2 = Coupling");
    for (u, what) in [(&mut k, "key Set"), (&mut s, "SCPI menu write")] {
        assert_ne!(Some(*u.app.user), shown, "{what}: the user Setup changed");
        assert!(u.engine.stopped, "{what}: still STOP");
        assert_eq!(u.scpi(":RUNN?").trim(), "STOP", "{what}: :RUNNing? STOP");
        assert_eq!(u.app.acq_setup, shown, "{what}: the held record's Setup stays shown");
        assert_eq!(u.note.text(), Some("Stopped: applies at Run"), "{what}: the note line says so");
        u.key(Key::RunStop);
        assert!(!u.engine.stopped, "{what}: RUN");
        assert_eq!(u.app.acq_setup, Some(*u.app.user), "{what}: RUN starts with the changed Setup");
    }
}

/// A finished Single (held by `stops_by_itself`; the model's `stopped` stands for the held record) re-arms on
/// `:TRIG:SWE AUTO` then `:TRIG:SWE SING` (the unit script re-arms each take so): every sweep write is a start, the
/// unit answers `:RUNN?` RUN.
#[test]
fn finished_single_sweep_auto_then_single_restarts() {
    let mut u = Unit::boot();
    u.scpi(":TRIG:SWE SING");
    u.engine.stopped = true; // the Single finished: held
    assert_eq!(u.scpi(":RUNN?").trim(), "STOP");
    u.engine.bus.clear_log();
    u.scpi(":TRIG:SWE AUTO");
    assert!(!u.engine.bus.writes().is_empty(), "AUTO on a finished Single: start +1");
    assert_eq!(u.scpi(":RUNN?").trim(), "RUN");
    u.engine.stopped = true;
    u.engine.bus.clear_log();
    u.scpi(":TRIG:SWE SING");
    assert!(!u.engine.bus.writes().is_empty(), "SING: start +1");
    assert_eq!(u.scpi(":RUNN?").trim(), "RUN", "armed");
    assert_eq!(u.app.acq_setup, Some(*u.app.user));
}

/// `:TRIG:SWE SING` alone arms a finished Single again, also behind an AUTO of the same message,
/// with the settings written meanwhile; one that still waits is left alone.
#[test]
fn sweep_single_arms_a_finished_single_again() {
    let twice = ":TRIG:SWE SING;:TRIG:SWE SING";
    for msg in [":TRIG:SWE SING", ":TRIG:SWE AUTO;:TRIG:SWE SING", twice] {
        let mut u = Unit::boot();
        u.scpi(":TRIG:SWE SING");
        u.engine.bus.clear_log();
        u.scpi(msg);
        // AUTO in the message is a change of the running sweep: a restart
        assert_eq!(u.engine.bus.writes().is_empty(), !msg.contains("AUTO"), "{msg}: armed already");
        u.engine.stopped = true; // the Single finished: held
        u.scpi(":CH1:SCAL 5");
        assert_eq!(u.scpi(":RUNN?"), "STOP", "{msg}");
        u.scpi(msg);
        assert_eq!(u.scpi(":RUNN?;:TRIG:SWE?"), "RUN;SINGle", "{msg}");
        assert_eq!(u.app.acq_setup, Some(*u.app.user), "{msg}");
        assert_eq!(u.app.user.sweep, scope_core::acq::Sweep::Single, "{msg}");
    }
    let mut u = Unit::boot();
    u.scpi(":RUNN STOP");
    u.scpi(":TRIG:SWE AUTO");
    assert_eq!(u.scpi(":RUNN?"), "STOP", "only SINGle arms");
}

/// A STOP after a change that starts a held record anew holds it again, as two messages do.
#[test]
fn stop_in_the_message_of_a_restart_holds() {
    for change in [":TRIG:SWE AUTO", ":TRIG:SWE NORM", ":RUNN STOP;:TRIG:SWE AUTO", ":AUT"] {
        let finished = || {
            let mut u = Unit::boot();
            u.scpi(":TRIG:SWE SING");
            u.engine.stopped = true; // the Single finished: held
            u
        };
        let (mut one, mut two) = (finished(), finished());
        one.scpi(&format!("{change};:RUNN STOP"));
        two.scpi(change);
        assert_eq!(two.scpi(":RUNN?"), "RUN", "{change}: starts");
        two.scpi(":RUNN STOP");
        assert_eq!(two.scpi(":RUNN?"), "STOP", "{change}: two messages");
        assert_eq!(one.scpi(":RUNN?"), "STOP", "{change}: one message");
        assert_eq!(one.scpi(":TRIG:SWE?"), two.scpi(":TRIG:SWE?"), "{change}");
        assert_eq!(one.app.acq_setup, two.app.acq_setup, "{change}");
    }
    // a change that keeps the hold: the STOP does not toggle it, and its repeats queue nothing
    let mut u = Unit::boot();
    u.scpi(":RUNN STOP");
    let msg = format!(":CH1:SCAL 5{}", ";:RUNN STOP".repeat(20));
    u.scpi(&msg);
    assert_eq!(u.scpi(":RUNN?;:SYST:ERR?"), "STOP;0,\"No error\"");
}

/// `:RUNNing?` answers what the changes ahead of it in the message lead to: the same as in a
/// message of its own, and the same as the next message reads.
#[test]
fn running_query_behind_a_change_answers_as_a_message_of_its_own() {
    let states: [(&str, bool); 3] = [(":TRIG:SWE SING", true), (":RUNN STOP", true), ("", false)];
    let changes = [
        ":TRIG:SWE AUTO",
        ":TRIG:SWE NORM",
        ":TRIG:SWE SING",
        ":TRIG:SWE AUTO;:TRIG:SWE SING",
        ":TRIG:SWE NORM;:TRIG:SWE AUTO",
        ":AUT",
        ":CH1:SCAL 5",
        ":HOR:OFFS 1",
        ":RUNN STOP;:TRIG:SWE NORM",
        ":CH1:SCAL 5;:RUNN STOP;:TRIG:SWE NORM",
        ":TRIG:SWE NORM;:RUNN STOP",
        ":TRIG:SWE NORM;:RUNN STOP;:CH1:SCAL 5",
        ":AUT;:RUNN STOP",
        ":AUT;:RUNN STOP;:TRIG:SWE NORM",
        ":AUT;:RUNN RUN",
        ":AUT;:CH1:SCAL 5",
        "*RST",
    ];
    let mut wrong = Vec::new();
    for (state, held) in states {
        for change in changes {
            let unit = || {
                let mut u = Unit::boot();
                u.scpi(state);
                u.engine.stopped = held;
                u
            };
            let (mut one, mut parts) = (unit(), unit());
            let answer = one.scpi(&format!("{change};:RUNN?"));
            for part in change.split(';') {
                parts.scpi(part);
            }
            let (next, own) = (one.scpi(":RUNN?"), parts.scpi(":RUNN?"));
            if answer != next || answer != own {
                wrong.push(format!("{state} | {change}: {answer}, then {next}, in parts {own}"));
            }
            let result = |u: &Unit| (u.app.autoset.is_some(), *u.app.user);
            assert_eq!(result(&one), result(&parts), "{state} | {change}");
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// STOP, then Single chosen (menu or SCPI) arms.
#[test]
fn stop_then_sweep_single_arms() {
    let mut u = Unit::boot();
    u.key(Key::RunStop);
    assert!(u.engine.stopped);
    u.engine.bus.clear_log();
    u.scpi(":TRIG:SWE SING");
    assert!(!u.engine.bus.writes().is_empty(), "a start");
    assert!(!u.engine.stopped);
    assert_eq!(u.scpi(":RUNN?").trim(), "RUN");
    assert_eq!(u.app.acq_setup.map(|a| a.sweep), Some(scope_core::acq::Sweep::Single));
}

/// F5: a settings recall replaces the whole Setup, so it restarts and runs even from STOP (`Command::Recall` ->
/// `Start::Restart`); every other write keeps STOP.
#[test]
fn recall_in_stop_runs() {
    let mut u = Unit::boot();
    u.key(Key::RunStop);
    assert!(u.engine.stopped);
    let s = Setup { tb: u.app.user().tb + 1, ..*u.app.user() };
    assert_eq!(u.app.apply(Command::Recall(s), &mut u.engine), Ok(true));
    assert!(!u.engine.stopped, "the recall started the acquisition");
    assert_eq!(u.scpi(":RUNN?").trim(), "RUN");
    assert_eq!((*u.app.user(), *u.app.acq_setup()), (s, Some(s)));
}

/// RUN/STOP and AUTO are handled outside the menu (key_after_menu); the console reply names what they
/// did instead of the menu's `Ignored`; keys that did nothing (AUTO without an acquisition) and arrows stay `Ignored`.
#[test]
fn key_reply_names_run_stop_and_autoset() {
    let mut u = Unit::boot();
    assert_eq!(u.key_reply(Key::RunStop), "RunStop");
    assert!(u.engine.stopped);
    assert_eq!(u.key_reply(Key::RunStop), "RunStop");
    assert!(!u.engine.stopped);
    assert_eq!(u.key_reply(Key::Auto), "Autoset");
    assert!(u.app.autoset.is_some());
    // the menu's own events keep their text; an arrow the menu ignores keeps `Ignored` (it acts on the focus)
    let hor = Unit::boot().key(Key::Hor);
    assert_ne!(hor, Event::Ignored);
    assert_eq!(Unit::boot().key_reply(Key::Hor), format!("{hor:?}"));
    assert_eq!(Unit::boot().key_reply(Key::Up), "Ignored");
    // the start is refused: AUTO started nothing, the reply stays Ignored
    let mut n = Unit::boot();
    n.engine.master = false;
    n.app.acq_setup = None;
    assert_eq!(n.key_reply(Key::Auto), "Ignored");
}

#[test]
fn autoset_key_and_scpi_write_the_same() {
    let (mut k, mut s) = (Unit::boot(), Unit::boot());
    k.key(Key::Auto);
    s.scpi(":AUToseton");
    assert!(k.app.autoset.is_some() && !k.engine.bus.writes().is_empty());
    assert_same(&k, &s, "autoset");
    // the next key (the HOR menu) / a remote Setup change ends it: back to the user's Setup on both paths
    k.key(Key::Hor);
    s.scpi(":HOR:SCAL 1ms");
    for u in [&k, &s] {
        assert!(u.app.autoset.is_none());
        assert_eq!(u.app.acq_setup, Some(*u.app.user));
    }
}

/// An op after `:AUToseton` in one message ends the autoset as the same op in a second message does.
#[test]
fn an_op_after_autoset_in_one_message_ends_it() {
    for then in [":CH1:SCAL 1", ":RUNN STOP"] {
        let (mut one, mut two) = (Unit::boot(), Unit::boot());
        one.scpi(&std::format!(":AUToseton;{then}"));
        two.scpi(":AUToseton");
        two.scpi(then);
        assert!(one.app.autoset.is_none(), "one message: {then}");
        assert_same(&one, &two, then);
    }
    // autoset last: it runs
    let mut last = Unit::boot();
    last.scpi(":CH1:SCAL 1;:AUToseton");
    assert!(last.app.autoset.is_some());
}

#[test]
fn mode_key_and_scpi_set_the_same() {
    let (mut k, mut s) = (Unit::boot(), Unit::boot());
    k.key(Key::Mode);
    s.scpi(":MODe DMM");
    assert_eq!((k.app.mode, k.app.dmm_request), (Mode::Dmm, Some(DmmRequest::Enter)));
    assert_same(&k, &s, "mode DMM");
    // the fw's DMM service takes the request every pass
    assert_eq!(
        (k.app.take_dmm_request(), s.app.take_dmm_request()),
        (Some(DmmRequest::Enter), Some(DmmRequest::Enter))
    );
    k.key(Key::Mode);
    s.scpi(":MODe AG");
    assert_eq!((k.app.mode, k.app.dmm_request), (Mode::Gen, Some(DmmRequest::Leave)));
    assert_same(&k, &s, "mode GEN");
    k.key(Key::Mode);
    s.scpi(":MODe OSC");
    assert_eq!(k.app.mode, Mode::Osc);
    assert_same(&k, &s, "mode OSC");
}

/// The Measure menu key sequence whose last press switches the FFT view on (Event::Fft): searched on the menu model.
fn fft_on_keys() -> Vec<Key> {
    let fs = [Key::F1, Key::F2, Key::F3, Key::F4];
    for a in fs {
        for b in fs {
            for c in fs {
                let mut m = Menu::new();
                let (mut user, mut opts) = (UserSettings::new(), Fft::DEFAULT.menu_options());
                let mut seq = std::vec![Key::Measure];
                m.key(&mut user, opts, Key::Measure, 0);
                for k in [a, b, c] {
                    seq.push(k);
                    if let Event::Fft(item) = m.key(&mut user, opts, k, 0).event {
                        opts = item.put(opts, (item.get(opts) + 1) % item.options());
                        if MenuItem::OnOff.get(opts) == 1 {
                            return seq;
                        }
                        break;
                    }
                }
            }
        }
    }
    panic!("no Measure > FFT On key sequence");
}

#[test]
fn fft_on_key_and_console_write_the_same() {
    let keys = fft_on_keys();
    let (mut k, mut s) = (Unit::boot(), Unit::boot());
    for key in &keys {
        k.key(*key);
    }
    s.console_fft(true);
    assert!(k.engine.view.is_some_and(|v| v.on) && s.engine.view.is_some_and(|v| v.on), "{keys:?}");
    assert_same(&k, &s, "FFT on");
}

/// A remote stop or setup change ends the wait without a note (a tick long after the deadline shows
/// nothing), a resume keeps it.
#[test]
fn a_remote_stop_or_setup_change_ends_a_pending_trigger_centre_and_a_resume_keeps_it() {
    for (before, message, keeps) in [
        (":RUNN RUN", ":RUNN STOP", false),
        (":RUNN RUN", ":TRIG:EDG FALL", false),
        (":RUNN RUN", ":AUToseton", false),
        (":RUNN STOP", ":RUNN RUN", true),
    ] {
        let mut u = Unit::boot();
        u.scpi(before);
        assert!(!u.app.centre().pending(), "{before}");
        let user = *u.app.user;
        u.app.centre.start(&user, true, 1000);
        u.scpi(message);
        assert_eq!(u.app.centre().pending(), keeps, "{message}");
        assert!(!u.app.centre_tick(&mut u.engine, &mut u.note, 60_000));
        assert_eq!(u.note.tag() == "NoSig", keeps, "{message}");
    }
}

/// A remote `:RUNN RUN` with no Trigger Centre wait pending leaves nothing pending, and a tick long
/// after any deadline shows no note (held before 0aac907118 by a test of the chord function).
#[test]
fn a_remote_run_with_no_trigger_centre_wait_pending_leaves_nothing_pending() {
    for before in [":RUNN RUN", ":RUNN STOP"] {
        let mut u = Unit::boot();
        u.scpi(before);
        assert!(!u.app.centre().pending(), "{before}");
        u.scpi(":RUNN RUN");
        assert!(!u.app.centre().pending(), "{before}, then RUN");
        assert!(!u.app.centre_tick(&mut u.engine, &mut u.note, 60_000), "{before}, then RUN");
        assert_ne!(u.note.tag(), "NoSig", "{before}, then RUN");
    }
}

/// The measure results of a CH1 record with these extremes.
fn record_of(min: i8, max: i8) -> [Option<scope_core::measure::Update>; 2] {
    let levels = scope_core::meas_stream::SignalLevels {
        n: 1000,
        min,
        max,
        top: max,
        base: min,
        sum: 0,
        sq: 0,
        tone: None,
    };
    [
        Some(scope_core::measure::Update {
            levels,
            timing: None,
            run_mean: None,
            stats: Default::default(),
        }),
        None,
    ]
}

/// A booted unit stopped on a record whose CH1 extremes are `min`, `max` codes (the shown Setup's screen rows).
fn held_with_record(min: i8, max: i8) -> Unit {
    let mut u = Unit::boot();
    u.app.meas_last = record_of(min, max);
    u.key(Key::RunStop);
    assert!(u.engine.stopped);
    u
}

#[test]
fn trigger_centre_on_a_held_record_gives_the_level_of_the_shown_record() {
    let mut u = held_with_record(-20, 80);
    let shown_pos = u.app.acq_setup().unwrap().ch[0].pos;
    u.app.user.ch[0].pos = shown_pos + 50; // moved in STOP: the held trace stays where it is
    assert!(u.app.changed_in_stop());
    let v = &mut u;
    let _ = v.app.trigger_centre_chord(&mut v.engine, &mut v.note, 1000);
    assert_eq!(
        u.app.user.trig_level_px,
        30 - shown_pos,
        "middle of the shown record above its own GND marker"
    );
}

#[test]
fn trigger_centre_on_a_held_record_rescales_to_the_user_range() {
    let mut u = held_with_record(-20, 80);
    let shown = u.app.acq_setup().unwrap().ch[0];
    u.app.user.ch[0].range = shown.range + 1;
    let (a, b) = (
        i64::from(scope_core::fe::vdiv_uv(shown.range)),
        i64::from(scope_core::fe::vdiv_uv(shown.range + 1)),
    );
    assert_ne!(a, b);
    let v = &mut u;
    let _ = v.app.trigger_centre_chord(&mut v.engine, &mut v.note, 1000);
    let want = i64::from(30 - shown.pos) * a / b;
    assert_eq!(i64::from(u.app.user.trig_level_px), want, "px of the new V/div");
}

// The named sequences the fw runs through App (were fw restart / start_shown / autoset_pass /
// gen_all_off / self-cal restarts at each call site).

/// A booted unit with a running autoset (AUTO key path); the log starts empty.
fn with_autoset() -> Unit {
    let mut u = Unit::boot();
    assert_eq!(u.app.apply(Command::Autoset { ms: 0 }, &mut u.engine), Ok(true));
    assert!(u.app.autoset().is_some());
    u.engine.bus.clear_log();
    u
}

#[test]
fn the_mode_key_ends_a_running_autoset() {
    let mut u = with_autoset();
    u.key(Key::Mode);
    assert!(u.app.autoset().is_none());
}

#[test]
fn the_shot_key_ends_a_running_autoset() {
    let mut u = with_autoset();
    u.key(Key::Shot);
    assert!(u.app.autoset().is_none());
}

#[test]
fn restart_sequence_starts_the_user_setup_and_ends_autoset() {
    let mut u = with_autoset();
    u.app.meas_last = record_of(-20, 80);
    assert!(u.app.start(Start::Restart, &mut u.engine));
    assert!(u.app.autoset().is_none());
    assert_eq!(*u.app.acq_setup(), Some(*u.app.user()));
    assert_eq!(*u.app.meas_last(), [None, None]);
    assert!(!u.engine.bus.writes().is_empty());
}

#[test]
fn acquire_sequence_makes_a_started_setup_the_user_setup() {
    let mut u = with_autoset();
    let s = Setup { tb: u.app.user().tb + 1, ..*u.app.user() };
    assert!(u.app.start(Start::Acquire(s), &mut u.engine));
    assert_eq!((*u.app.user(), *u.app.acq_setup()), (s, Some(s)));
    assert!(u.app.autoset().is_none());
}

#[test]
fn image_loaded_turns_the_generator_off_on_a_fresh_configuration_then_starts() {
    for fresh in [true, false] {
        let mut u = with_autoset();
        u.app.gen.on = true;
        u.app.meas_last = record_of(-20, 80);
        let _ = u.app.start(Start::ImageLoaded { fresh }, &mut u.engine);
        // Engine::set_gen writes one (GEN_ON, 0) row; it comes before the start's writes
        assert_eq!(u.engine.bus.writes().first() == Some(&(GEN_ON, 0)), fresh);
        assert_eq!(u.app.gen.on, !fresh);
        assert!(u.app.autoset().is_none());
        assert_eq!(*u.app.meas_last(), [None, None]);
        assert_eq!(*u.app.acq_setup(), Some(*u.app.user()));
    }
}

#[test]
fn selfcal_sequences_end_autoset_turn_gen_off_and_restart() {
    let mut u = with_autoset();
    u.app.gen.on = true;
    u.app.idle_for_selfcal(&mut u.engine);
    assert!(!u.app.gen.on);
    assert_eq!(
        (u.app.autoset().is_none(), u.app.gen.on, u.engine.bus.writes()),
        (true, false, Vec::from([(GEN_ON, 0)]))
    );
    let step = Setup { tb: u.app.user().tb + 2, ..*u.app.user() };
    assert!(u.app.start(Start::SelfCalStep(step), &mut u.engine));
    assert_eq!(*u.app.acq_setup(), Some(step));
    assert!(u.app.start(Start::SelfCalEnd, &mut u.engine));
    assert_eq!(*u.app.acq_setup(), Some(*u.app.user()));
}

#[test]
fn recall_starts_with_the_recalled_setup_and_reports_a_refused_start() {
    let mut u = with_autoset();
    let s = Setup { tb: u.app.user().tb + 1, ..*u.app.user() };
    assert_eq!(u.app.apply(Command::Recall(s), &mut u.engine), Ok(true));
    assert_eq!((*u.app.user(), *u.app.acq_setup(), u.app.autoset().is_none()), (s, Some(s), true));
    // refused: the user Setup only, no write, an error
    let mut app = App::new(Setup::default(), UserSettings::new());
    let mut fresh = Engine::default_for_fft_test();
    fresh.master = false;
    let refused = Err(scpi::Error::HARDWARE_MISSING);
    assert_eq!(app.apply(Command::Recall(s), &mut fresh), refused);
    let bus = &fresh.bus;
    assert_eq!((*app.user(), *app.acq_setup(), bus.writes().len()), (s, None, 0));
    // the refusal waits as the start note for the fw to show (keys.rs recall_setup)
    assert_eq!(app.take_start_note(), Some(ui::note::Message::CalibrationBad));
}

#[test]
fn autoset_step_waits_for_settle_time_and_updates_and_ends_when_nothing_is_measured() {
    let mut u = with_autoset();
    let due = u.app.autoset().unwrap().due_ms;
    // updates missing: no pass
    assert!(!u.app.autoset_step(&mut u.engine, &mut u.note, due));
    for _ in 0..crate::autoset::AUTOSET_UPDATES {
        u.app.autoset_measured();
    }
    // settle time not over: no pass
    assert!(!u.app.autoset_step(&mut u.engine, &mut u.note, due.wrapping_sub(1)));
    assert!(u.engine.bus.writes().is_empty());
    // no measure result (Unit::boot measures nothing): the run ends with a restart of the unchanged user Setup
    let user = *u.app.user();
    assert!(u.app.autoset_step(&mut u.engine, &mut u.note, due));
    assert_eq!(
        (u.app.autoset().is_none(), *u.app.user(), *u.app.acq_setup()),
        (true, user, Some(user))
    );
    assert!(!u.engine.bus.writes().is_empty());
    // no run: nothing
    assert!(!u.app.autoset_step(&mut u.engine, &mut u.note, due));
}

/// A record saved with the unchanged layout (setup, menu [u8; M], measures) loads into the
/// user's choices (`UserSettings`, App-owned) and into the Setup's menu-derived fields exactly as the boot did before
/// the choices moved out of the menu: values through `load_values` (clamped), measures, and the Setup through
/// `put_choices` + `clamp_ranges` (the old boot's `menu_apply`).
#[test]
fn saved_record_loads_into_user_settings() {
    use settings::{Context, Saved, SlotOp, Slots, State, decode, encode};
    use ui::menu::{LENGTH_64K, SETTINGS, Setting, load_values};

    // a record whose menu differs from the power-on one in several rows, and a Setup far from its menu fields
    let mut menu = UserSettings::new().values();
    menu[Setting::Ch2Switch as usize] = 1;
    menu[Setting::RecordLength as usize] = LENGTH_64K;
    menu[Setting::CursorType as usize] = 1;
    let setup = Setup { tb: 7, h_pos_ps: i64::MAX / 4, trig_level_px: 30_000, ..Setup::default() };
    let saved = Saved::<SETTINGS> {
        current: State { setup, menu, measures: 0b1_0101 },
        selfcal: None,
        selfcal_on: None,
        gen_zero: None,
        half_gain: [0; 2],
        gen: None,
        phase: None,
    };
    let mut sector = [0u8; fat::SECTOR];
    encode(
        &saved,
        &SlotOp::Keep,
        Slots::Empty,
        Context { seq: 5, master: 0, defaults: &menu },
        &mut sector,
    );
    let (seq, back) = decode::<SETTINGS>(&sector, 0, &menu).unwrap();
    assert_eq!(seq, 5);
    assert_eq!(back, saved, "the record round-trips with the unchanged layout");

    // the boot: loaded choices, then App::new, then menu_apply (fw boot.rs init_acq)
    let mut loaded = UserSettings::new();
    load_values(&mut loaded, &back.current.menu);
    loaded.set_measures(back.current.measures);
    let engine_view = Engine {
        cal: plain_cal(),
        stopped: false,
        split: 0,
        seg_count: 0,
        picked: Vec::new(),
        view: None,
        depth: None,
        master: true,
        correction: scope_core::selfcal::ZERO,
        arb: ArbModel::default(),
        bus: RegFile::default(),
    };
    let mut app = App::new(back.current.setup, loaded);
    app.menu_apply(&engine_view, NO_MEANS);

    // the choices: the saved values after the menu's clamp, the saved measures
    let mut want = UserSettings::new();
    load_values(&mut want, &menu);
    assert_eq!(app.settings.values(), want.values());
    assert_eq!(app.settings.values()[Setting::Ch2Switch as usize], 1);
    assert_eq!(app.settings.measures(), 0b1_0101);
    // literal, not through the helpers of both sides: the saved rows reach choices and Setup
    assert_eq!(app.settings.values()[Setting::RecordLength as usize], LENGTH_64K);
    assert_eq!(app.settings.values()[Setting::CursorType as usize], 1);
    assert_eq!(app.user().depth, scope_core::acq::Depth::K64);

    // the Setup's menu fields as the old boot derived them: put_choices + clamp_ranges on the saved Setup
    let mut old = back.current.setup;
    scope_core::user::put_choices(&mut old, &want.acq_choices());
    crate::controls::clamp_ranges(&mut old, NO_MEANS);
    assert_eq!(*app.user(), old);
    assert_ne!(
        *app.user(),
        back.current.setup,
        "the menu fields and the clamp changed the saved Setup"
    );
}

/// The saved state after a restart: the record written and read, then the fw's start
/// (`App::fresh`, `App::load_boot`).
fn restarted(st: crate::command::SavedState) -> App {
    use settings::{Context, Saved, SlotOp, Slots, decode, encode};
    use ui::menu::SETTINGS;
    let saved = Saved::<SETTINGS> {
        current: st,
        selfcal: None,
        selfcal_on: None,
        gen_zero: None,
        half_gain: [0; 2],
        gen: None,
        phase: None,
    };
    let defaults = UserSettings::new().values();
    let mut sector = [0u8; fat::SECTOR];
    encode(
        &saved,
        &SlotOp::Keep,
        Slots::Empty,
        Context { seq: 1, master: 0, defaults: &defaults },
        &mut sector,
    );
    let (_, back) = decode::<SETTINGS>(&sector, 0, &defaults).unwrap();
    // the fw's start (pass::boot new_app)
    let mut app = App::fresh();
    app.load_boot(&back.current, |_| ui::refs::RefMenuWrite { display: 0 });
    app
}

/// A saved serial trigger comes back with its protocol: CAN ID 0x123 stays CAN ID 0x123.
#[test]
fn can_id_trigger_survives_a_restart() {
    use scope_core::decode::menu::{Protocol, protocol, with_protocol};
    use ui::menu::Setting;
    let mut u = UserSettings::new();
    u.set_decode(with_protocol(u.decode(), Protocol::Can));
    u.set(Setting::TriggerType, scope_core::acq::TrigKind::Serial as u8);
    for (s, digit) in
        [(Setting::TriggerDigit2, 1), (Setting::TriggerDigit1, 2), (Setting::TriggerDigit0, 3)]
    {
        u.set(s, digit);
    }
    let before = App::new(Setup::default(), u);
    let after = restarted(before.saved_state());
    let q = after.user().trig_qual;
    assert_eq!(
        (protocol(after.user().trig_decode.get()), q.serial_value().id),
        (Protocol::Can, 0x123)
    );
    assert_eq!(q, before.user().trig_qual);
    assert_eq!(after.user().trig_decode, before.user().trig_decode);
}

/// A record written before the decode options were in it loads as it did: every value, and the decode options in force stay
/// (the power-on ones at the boot, the current ones at the recall of such a slot).
#[test]
fn record_without_decode_options_loads_unchanged() {
    use scope_core::decode::menu::{DEFAULT, Protocol, with_protocol};
    use settings::{Context, Saved, SlotOp, Slots, State, decode, encode};
    use ui::menu::{SETTINGS, Setting, appended_values, saved_form};
    const OLD: usize = Setting::DecodeLo as usize;
    let mut menu: [u8; OLD] = UserSettings::new().values()[..OLD].try_into().unwrap();
    menu[Setting::TriggerType as usize] = scope_core::acq::TrigKind::Serial as u8;
    menu[Setting::TriggerDigit0 as usize] = 5;
    let current = State { setup: Setup::default(), menu, measures: 1 };
    let old = Saved::<OLD> {
        current,
        selfcal: None,
        selfcal_on: None,
        gen_zero: None,
        half_gain: [0; 2],
        gen: None,
        phase: None,
    };
    let mut sector = [0u8; fat::SECTOR];
    encode(
        &old,
        &SlotOp::Keep,
        Slots::Empty,
        Context { seq: 1, master: 0, defaults: &menu },
        &mut sector,
    );
    let (_, back) =
        decode::<SETTINGS>(&sector, 0, &appended_values()).expect("an old record is valid");
    assert_eq!(back.current.menu[..OLD], menu);
    for in_force in [DEFAULT, with_protocol(DEFAULT, Protocol::Can)] {
        let mut u = UserSettings::new();
        u.set_decode(in_force);
        crate::command::load_settings(&mut u, &back.current, |_| ui::refs::RefMenuWrite {
            display: 0,
        });
        assert_eq!((&u.values()[..OLD], u.decode()), (&menu[..], in_force));
    }
    // the running state equals the opened record in saved form: the first pass writes nothing
    let mut booted = UserSettings::new();
    crate::command::load_settings(&mut booted, &back.current, |_| ui::refs::RefMenuWrite {
        display: 0,
    });
    assert_eq!(saved_form(booted.values()), saved_form(back.current.menu));
}

/// The run the fw drives per pass (fw keys.rs Self-cal item -> selfcal_begin, fw measure.rs pass_measure ->
/// selfcal_measured, pass_tasks -> selfcal_step + selfcal_end). Unit::boot measures nothing, so each update is [None; 2].
fn selfcal_running() -> (Unit, u32) {
    let mut u = with_autoset();
    u.app.gen.on = true;
    u.engine.correction[0][0][0] = 7; // a stale correction: the first step puts the model's in force
    assert!(u.app.selfcal_begin(&mut u.engine, 100));
    let model = scope_core::selfcal::SelfCal::new();
    let r = u.app.selfcal().run().expect("running");
    assert_eq!((u.app.autoset().is_none(), u.app.gen.on), (true, false));
    assert_eq!(u.engine.correction, *model.current());
    assert_eq!(*u.app.acq_setup(), Some(model.setup()));
    assert_eq!(r.due_ms(), 100u32.wrapping_add(model.settle_ms()));
    let due = r.due_ms();
    (u, due)
}

#[test]
#[expect(
    clippy::unnecessary_literal_unwrap,
    reason = "the test unwraps the value it built one line above on purpose, to keep the assertion in the form of the production call"
)]
fn selfcal_step_waits_for_settled_updates_then_judges_like_the_model() {
    let (mut u, due) = selfcal_running();
    // updates before the settle time do not count
    for _ in 0..scope_core::selfcal::AVG_UPDATES {
        u.app.selfcal_measured(due.wrapping_sub(1));
    }
    assert_eq!(u.app.selfcal_step(&mut u.engine, due), None);
    for _ in 0..scope_core::selfcal::AVG_UPDATES - 1 {
        u.app.selfcal_measured(due);
    }
    assert_eq!(u.app.selfcal_step(&mut u.engine, due), None, "one update short");
    u.app.selfcal_measured(due);
    // the model on the same master and averaged samples decides the end
    let mut model = scope_core::selfcal::SelfCal::new();
    let want = match model.step(&u.engine.cal, [None; 2]) {
        scope_core::selfcal::Progress::Failed(scope_core::selfcal::Fail::NoData, ch) => {
            (ui::selfcal_note::SelfCalNote::Failed(scope_core::selfcal::Fail::NoData), ch)
        }
        p => panic!("zero master, no samples: {p:?}"),
    };
    assert_eq!(u.app.selfcal_step(&mut u.engine, due), Some((want.0, false)));
    let last = u.app.selfcal().last().expect("ended");
    assert_eq!(
        (last.fail_ch(), last.last_samples(), u.app.selfcal().run().is_none()),
        (Some(want.1), [None; 2], true)
    );
    // the end: the stored correction in force, the user Setup restarted
    let stored = Some(scope_core::selfcal::Correction {
        ends: [[[3; 2]; scope_core::fe::RANGES]; 2],
        bw_on: [[1; scope_core::fe::RANGES]; 2],
        ..scope_core::selfcal::ZERO
    });
    assert!(u.app.selfcal_end(&mut u.engine, &stored));
    assert_eq!((u.engine.correction, *u.app.acq_setup()), (stored.unwrap(), Some(*u.app.user())));
    // no run: no step
    assert_eq!(u.app.selfcal_step(&mut u.engine, due), None);
}

/// APP-147: no measure update ever comes (selfcal_measured is never called): the step ends as
/// NoData after its give-up time, not only at a key.
#[test]
fn a_selfcal_step_without_any_update_ends_as_no_data() {
    use scope_core::selfcal::Fail;
    use ui::selfcal_note::SelfCalNote;
    let (mut u, due) = selfcal_running();
    assert_eq!(u.app.selfcal_step(&mut u.engine, due), None);
    // the wait: 2 x AVG_UPDATES update periods of the step's record (the constants of the give-up)
    let record = u.app.acq_setup().expect("started").acq().record_ms();
    let wait = ((record.max(scope_core::autoset::AUTO_TIMEOUT_MS)
        + scope_core::autoset::SETTLE_UPDATE_MS)
        * 2
        * u64::from(scope_core::selfcal::AVG_UPDATES)) as u32;
    assert_eq!(u.app.selfcal_step(&mut u.engine, due + 5000), None, "still inside the wait");
    assert_eq!(
        u.app.selfcal_step(&mut u.engine, due + wait - 1),
        None,
        "one ms short of the bound"
    );
    assert!(u.app.selfcal().run().is_some());
    assert_eq!(
        u.app.selfcal_step(&mut u.engine, due + wait),
        Some((SelfCalNote::Failed(Fail::NoData), false)),
        "no update: the run never ended"
    );
    assert!(u.app.selfcal().run().is_none());
    assert!(!u.app.selfcal().active());
}

/// APP-146: no master record = no first step: nothing put in force, no run left.
#[test]
fn selfcal_begin_without_master_starts_nothing() {
    let mut u = with_autoset();
    u.engine.master = false;
    u.engine.correction[0][0][0] = 7;
    assert!(!u.app.selfcal_begin(&mut u.engine, 100));
    assert_eq!(u.engine.correction[0][0][0], 7);
    assert!(u.app.selfcal().run().is_none());
}

/// A start without the factory record ends NoCalibration: its note does not ask for a retry.
#[test]
fn selfcal_start_without_master_says_no_calibration() {
    let mut u = with_autoset();
    u.engine.master = false;
    assert_eq!(
        u.app.selfcal_start(&mut u.engine, 100),
        Err(ui::selfcal_note::SelfCalNote::NoCalibration)
    );
    u.engine.master = true;
    assert_eq!(u.app.selfcal_start(&mut u.engine, 100), Ok(()));
}

#[test]
fn selfcal_without_master_ends_no_cal() {
    let (mut u, due) = selfcal_running();
    u.engine.master = false;
    for _ in 0..scope_core::selfcal::AVG_UPDATES {
        u.app.selfcal_measured(due);
    }
    assert_eq!(
        u.app.selfcal_step(&mut u.engine, due),
        Some((ui::selfcal_note::SelfCalNote::NoCalibration, false))
    );
    assert_eq!(u.app.selfcal().last().map(|l| l.fail_ch()), Some(None));
}

#[test]
#[expect(
    clippy::unnecessary_literal_unwrap,
    reason = "the test unwraps the value it built one line above on purpose, to keep the assertion in the form of the production call"
)]
fn selfcal_cancel_restores_the_stored_correction_key_cancel_restarts_the_user_setup() {
    let stored = Some(scope_core::selfcal::Correction {
        ends: [[[5; 2]; scope_core::fe::RANGES]; 2],
        bw_on: [[-2; scope_core::fe::RANGES]; 2],
        ..scope_core::selfcal::ZERO
    });
    // console / recall: no snapshot, no restart (the caller restarts)
    let (mut u, _) = selfcal_running();
    u.engine.bus.clear_log();
    assert!(u.app.selfcal_cancel(&mut u.engine, &stored));
    assert_eq!(
        (u.engine.correction, u.app.selfcal().run().is_none(), u.app.selfcal().last().is_none()),
        (stored.unwrap(), true, true)
    );
    assert!(u.engine.bus.writes().is_empty());
    assert!(!u.app.selfcal_cancel(&mut u.engine, &None), "no run: no change");
    assert_eq!(u.engine.correction, stored.unwrap());
    // a key: the snapshot stays, the user Setup restarts with the stored correction
    let (mut u, _) = selfcal_running();
    assert_ne!(u.engine.correction, stored.unwrap(), "the run's correction is not the stored one");
    assert!(u.app.selfcal_key_cancel(&mut u.engine, &stored));
    assert_eq!((u.engine.correction, *u.app.acq_setup()), (stored.unwrap(), Some(*u.app.user())));
    assert_eq!(u.app.selfcal().last().map(|l| l.fail_ch()), Some(None));
    assert!(!u.app.selfcal_key_cancel(&mut u.engine, &stored));
    assert_eq!(u.engine.correction, stored.unwrap());
}

#[cfg(feature = "debug-cmds")]
/// The halves probe of the console `SCAL HALF?`: `AVG_UPDATES` equal samples as the settled updates of the running step.
fn probe_feed(u: &mut Unit, mean_mc: i32) {
    use scope_core::selfcal::{AVG_UPDATES, Sample};
    let s = Sample { mean_milli_code: mean_mc, p2p: 0, top: 0, base: 0 };
    let crate::selfcal::SelfCalState::Run(r) = &mut u.app.selfcal else { panic!("no run") };
    for _ in 0..AVG_UPDATES {
        r.acc.push([Some(s); 2]);
    }
}

#[cfg(feature = "debug-cmds")]
#[test]
fn half_probe_stores_nothing_and_restores_the_setup() {
    use crate::selfcal::NoStart;
    use scope_core::fe::HalfMatch;
    let mut stored = scope_core::selfcal::ZERO;
    stored.ends = [[[3, -2]; scope_core::fe::RANGES], [[-4, 5]; scope_core::fe::RANGES]];
    stored.bw_on = [[1; scope_core::fe::RANGES]; 2];
    stored.mid = [[2; scope_core::fe::RANGES]; 2];
    stored.halves = [HalfMatch::measured(16000, 3), HalfMatch::measured(16500, -2)];
    for range in [4u8, 9, 10, 13] {
        for ch in 0..2u8 {
            let mut u = with_autoset();
            u.app.autoset = None;
            u.engine.cal.gain = [[963; 16], [951; 16]];
            u.engine.correction = stored;
            let user = *u.app.user();
            let probe = scope_core::selfcal::SelfCal::probe(&stored, ch, range);
            assert_eq!(u.app.half_probe(&mut u.engine, 100, ch, range, &stored), Ok(None));
            assert_eq!(*u.app.acq_setup(), Some(probe.setup()));
            let mut probing = stored;
            probing.halves = [HalfMatch::Probe; 2];
            assert_eq!(
                u.engine.correction, probing,
                "the stored cells in force, the halves as in the run"
            );
            // the same arguments again = still running; others, a Self-cal start key or a restart = refused / cancelled
            assert_eq!(u.app.half_probe(&mut u.engine, 100, ch, range, &stored), Ok(None));
            assert_eq!(
                u.app.half_probe(&mut u.engine, 100, 1 - ch, range, &stored),
                Err(NoStart::Busy)
            );
            for spot in 0..i32::from(scope_core::selfcal::HALF_SPOTS) {
                assert!(u.app.selfcal().run().is_some(), "position {spot} follows");
                let pos = u.app.acq_setup().unwrap().ch[ch as usize].pos;
                assert_eq!(pos, -60 + 5 * spot);
                let due = u.app.selfcal().run().unwrap().due_ms();
                probe_feed(&mut u, -1500 - 5 * pos); // (own - other) / 2: other - own = 3 codes + 1 % of the position
                assert_eq!(u.app.selfcal_step(&mut u.engine, due), None);
            }
            // ended: nothing stored, no Self-cal end, the correction in force and the user's acquisition back
            assert_eq!(
                (
                    u.engine.correction,
                    u.app.selfcal().run().is_none(),
                    u.app.selfcal().last().is_none()
                ),
                (stored, true, true)
            );
            assert_eq!(*u.app.acq_setup(), Some(user));
            assert_eq!(*u.app.user(), user);
            let Ok(Some(h)) = u.app.half_probe(&mut u.engine, 200, ch, range, &stored) else {
                panic!("no result")
            };
            assert_eq!((h.ch, h.range), (ch, range));
            let r = h.out.expect("measured");
            assert_eq!((r.centre_mc, r.trim), (3000, -3));
            assert!(
                (r.gain - HalfMatch::ONE * 990 / 1000).abs() < 20,
                "the other half is 1 % larger: {r:?}"
            );
            assert!(u.app.selfcal().run().is_none(), "a result is answered without a new run");
            // the first answer consumed it: the same query measures again and never repeats the old result
            assert_eq!(u.app.half_probe(&mut u.engine, 300, ch, range, &stored), Ok(None));
            assert!(u.app.selfcal().run().is_some());
        }
    }
}

#[cfg(feature = "debug-cmds")]
/// The console `SCAL TRIM`: the probe at HALF_RANGE is the sweep of the Self-cal; `HalfResult::trim` gives the trim to store (-2
/// from planted halves whose stored trim is -3), a reading beyond the Self-cal's limit or a failed sweep gives none.
#[test]
fn half_trim_is_the_probe_at_the_selfcal_range() {
    use crate::selfcal::HALF_RANGE;
    use scope_core::fe::HalfMatch;
    use scope_core::selfcal::Fail;
    let mut stored = scope_core::selfcal::ZERO;
    stored.halves = [HalfMatch::measured(16000, -3), HalfMatch::measured(16500, -3)];
    for (centre_mc, want) in [(2000, Ok(-2)), (40_000, Err(Fail::Range))] {
        let mut u = with_autoset();
        u.app.autoset = None;
        u.engine.cal.gain = [[963; 16], [951; 16]];
        u.engine.correction = stored;
        assert_eq!(u.app.half_probe(&mut u.engine, 100, 1, HALF_RANGE, &stored), Ok(None));
        for _ in 0..scope_core::selfcal::HALF_SPOTS {
            let due = u.app.selfcal().run().unwrap().due_ms();
            probe_feed(&mut u, -centre_mc / 2); // (own - other) / 2 = -centre / 2
            assert_eq!(u.app.selfcal_step(&mut u.engine, due), None);
        }
        assert_eq!(u.engine.correction, stored, "nothing stored by the probe itself");
        let Ok(Some(h)) = u.app.half_probe(&mut u.engine, 200, 1, HALF_RANGE, &stored) else {
            panic!("no result")
        };
        assert_eq!(h.trim(), want);
    }
}

#[cfg(feature = "debug-cmds")]
#[test]
fn half_sweep_polls_one_position_at_a_time_and_stores_nothing() {
    use crate::selfcal::{NoStart, SweepEvent};
    use scope_core::fe::HalfMatch;
    use scope_core::selfcal::{SWEEP_POINTS, SelfCal};
    let mut stored = scope_core::selfcal::ZERO;
    stored.ends = [[[3, -2]; scope_core::fe::RANGES], [[-4, 5]; scope_core::fe::RANGES]];
    stored.bw_on = [[1; scope_core::fe::RANGES]; 2];
    stored.mid = [[2; scope_core::fe::RANGES]; 2];
    stored.halves = [HalfMatch::measured(16000, 3), HalfMatch::measured(16500, -2)];
    for ch in 0..2u8 {
        let mut u = with_autoset();
        u.app.autoset = None;
        u.engine.cal.gain = [[963; 16], [951; 16]];
        u.engine.correction = stored;
        let user = *u.app.user();
        let sweep = SelfCal::sweep(&stored, ch, 10);
        assert_eq!(u.app.half_sweep(&mut u.engine, 100, ch, 10, &stored), Ok(None));
        assert_eq!(*u.app.acq_setup(), Some(sweep.setup()));
        // the plain probe and other arguments are refused while it runs
        assert_eq!(
            u.app.half_probe(&mut u.engine, 100, ch, 10, &stored),
            Err(crate::selfcal::NoStart::Busy)
        );
        assert_eq!(u.app.half_sweep(&mut u.engine, 100, 1 - ch, 10, &stored), Err(NoStart::Busy));
        for idx in 0..SWEEP_POINTS {
            // probe words first (mean D = -3000), then the sum words (mean S = 1000): own = -2000, other = 4000
            assert_eq!(u.engine.correction.halves, [HalfMatch::Probe; 2], "idx {idx}");
            for mean in [-3000, 1000] {
                assert_eq!(
                    u.app.half_sweep(&mut u.engine, 100, ch, 10, &stored),
                    Ok(None),
                    "no position before its records"
                );
                let due = u.app.selfcal().run().unwrap().due_ms();
                probe_feed(&mut u, mean);
                assert_eq!(u.app.selfcal_step(&mut u.engine, due), None);
            }
            // ready, and the next position waits for the console: more feeding changes nothing
            assert_eq!(
                u.app.acq_setup().map(|s| (s.ch[ch as usize].pos, s.trig_level_px)),
                Some((-70 + 5 * i32::from(idx), 100 - (-70 + 5 * i32::from(idx))))
            );
            probe_feed(&mut u, 5000);
            assert_eq!(u.app.selfcal_step(&mut u.engine, 1000), None);
            let (even, odd) = if ch == 0 { (-2000, 4000) } else { (4000, -2000) };
            let want = SweepEvent::Point(scope_core::selfcal::SweepPoint {
                idx,
                even_mc: even,
                odd_mc: odd,
            });
            assert_eq!(u.app.half_sweep(&mut u.engine, 100, ch, 10, &stored), Ok(Some(want)));
        }
        // ended with the last position: nothing stored, the correction in force and the user's acquisition back
        assert_eq!(
            (
                u.engine.correction,
                u.app.selfcal().run().is_none(),
                u.app.selfcal().last().is_none()
            ),
            (stored, true, true)
        );
        assert_eq!(*u.app.acq_setup(), Some(user));
        assert_eq!(*u.app.user(), user);
    }
    // a key ends it with the correction back
    let mut u = with_autoset();
    u.app.autoset = None;
    u.engine.correction = stored;
    assert_eq!(u.app.half_sweep(&mut u.engine, 100, 0, 10, &stored), Ok(None));
    assert!(u.app.selfcal_key_cancel(&mut u.engine, &None));
    assert_eq!((u.engine.correction, u.app.selfcal().run().is_none()), (stored, true));
}

/// APP-152: the position the console reads is answered even when the next one does not start (the
/// next position then ends as a failure, the sweep goes on to its end).
#[cfg(feature = "debug-cmds")]
#[test]
fn half_sweep_answers_the_position_when_the_next_does_not_start() {
    use crate::selfcal::SweepEvent;
    use scope_core::selfcal::SWEEP_POINTS;
    let mut stored = scope_core::selfcal::ZERO;
    stored.ends = [[[3, -2]; scope_core::fe::RANGES], [[-4, 5]; scope_core::fe::RANGES]];
    stored.halves = [scope_core::fe::HalfMatch::measured(16000, 3); 2];
    let mut u = with_autoset();
    u.app.autoset = None;
    u.engine.cal.gain = [[963; 16], [951; 16]];
    u.engine.correction = stored;
    assert_eq!(u.app.half_sweep(&mut u.engine, 100, 0, 10, &stored), Ok(None));
    for mean in [-3000, 1000] {
        let due = u.app.selfcal().run().unwrap().due_ms();
        probe_feed(&mut u, mean);
        assert_eq!(u.app.selfcal_step(&mut u.engine, due), None);
    }
    probe_feed(&mut u, 5000);
    assert_eq!(u.app.selfcal_step(&mut u.engine, 1000), None);
    u.engine.master = false; // acquire.rs start_gate: the next start is refused
    let first = u.app.half_sweep(&mut u.engine, 100, 0, 10, &stored);
    assert!(matches!(first, Ok(Some(SweepEvent::Point(p))) if p.idx == 0), "{first:?}");
    // the rest of the sweep: each position that cannot be measured is answered, then it ends
    for _ in 1..SWEEP_POINTS {
        let ev = u.app.half_sweep(&mut u.engine, 100, 0, 10, &stored);
        // APP-150: the reason is "the acquisition did not start" (6), not "no data" (0)
        assert!(
            matches!(ev, Ok(Some(SweepEvent::Failed(_, scope_core::selfcal::Fail::NoAcq)))),
            "{ev:?}"
        );
    }
    assert!(u.app.selfcal().run().is_none());
}

/// APP-151: a sweep position the console never reads ends the sweep after SWEEP_READ_MS (the setup
/// and the auto power-off hold end with it).
#[cfg(feature = "debug-cmds")]
#[test]
fn an_unread_sweep_position_ends_the_sweep() {
    let mut stored = scope_core::selfcal::ZERO;
    stored.ends = [[[3, -2]; scope_core::fe::RANGES], [[-4, 5]; scope_core::fe::RANGES]];
    stored.halves = [scope_core::fe::HalfMatch::measured(16000, 3); 2];
    let mut u = with_autoset();
    u.app.autoset = None;
    u.engine.cal.gain = [[963; 16], [951; 16]];
    u.engine.correction = stored;
    let user = *u.app.user();
    assert_eq!(u.app.half_sweep(&mut u.engine, 100, 0, 10, &stored), Ok(None));
    // position 0 is done after two records (the second at `done`) and waits for the console
    let mut done = 0;
    for mean in [-3000, 1000] {
        done = u.app.selfcal().run().unwrap().due_ms();
        probe_feed(&mut u, mean);
        assert_eq!(u.app.selfcal_step(&mut u.engine, done), None);
    }
    assert_eq!(u.app.selfcal().run().map(|r| r.due_ms()), Some(done + 10_000));
    assert_eq!(u.app.selfcal_step(&mut u.engine, done + 9999), None);
    assert!(u.app.selfcal().run().is_some(), "ended too early");
    assert!(u.app.selfcal().active());
    assert_eq!(u.app.selfcal_step(&mut u.engine, done + 10_000), None);
    assert!(u.app.selfcal().run().is_none(), "the host did not come: the sweep still runs");
    assert!(!u.app.selfcal().active());
    assert_eq!((u.engine.correction, *u.app.acq_setup()), (stored, Some(user)));
}

/// APP-150: the master record gone in the middle of a probe is reason 5 (NoMaster), not 0 (NoData).
#[cfg(feature = "debug-cmds")]
#[test]
fn half_probe_without_master_answers_no_master() {
    use scope_core::fe::HalfMatch;
    use scope_core::selfcal::Fail;
    let mut stored = scope_core::selfcal::ZERO;
    stored.halves = [HalfMatch::measured(16000, -3), HalfMatch::measured(16500, -3)];
    let mut u = with_autoset();
    u.app.autoset = None;
    u.engine.cal.gain = [[963; 16], [951; 16]];
    u.engine.correction = stored;
    assert_eq!(u.app.half_probe(&mut u.engine, 100, 1, 10, &stored), Ok(None));
    u.engine.master = false;
    let due = u.app.selfcal().run().unwrap().due_ms();
    probe_feed(&mut u, 1000);
    assert_eq!(u.app.selfcal_step(&mut u.engine, due), None);
    let Ok(Some(h)) = u.app.half_probe(&mut u.engine, 200, 1, 10, &stored) else {
        panic!("no result")
    };
    assert_eq!(h.trim(), Err(Fail::NoMaster));
}

#[cfg(feature = "debug-cmds")]
#[test]
fn half_probe_cancel_and_busy() {
    use crate::selfcal::NoStart;
    let mut stored = scope_core::selfcal::ZERO;
    stored.ends = [[[7, 1]; scope_core::fe::RANGES]; 2];
    stored.halves = [scope_core::fe::HalfMatch::measured(16100, 1); 2];
    // a key: the in-force correction (not the saved one) back, no result, no Self-cal end
    let mut u = with_autoset();
    u.app.autoset = None;
    u.engine.correction = stored;
    assert_eq!(u.app.half_probe(&mut u.engine, 100, 0, 10, &stored), Ok(None));
    assert!(u.app.selfcal_key_cancel(&mut u.engine, &None));
    assert_eq!(
        (u.engine.correction, u.app.selfcal().run().is_none(), u.app.selfcal().last().is_none()),
        (stored, true, true)
    );
    assert_eq!(*u.app.acq_setup(), Some(*u.app.user()));
    assert!(matches!(u.app.selfcal(), crate::selfcal::SelfCalState::Idle));
    // a console restart
    assert_eq!(u.app.half_probe(&mut u.engine, 100, 0, 10, &stored), Ok(None));
    assert!(u.app.selfcal_cancel(&mut u.engine, &None));
    assert_eq!(u.engine.correction, stored);
    // a Self-cal run refuses a probe
    let (mut u, _) = selfcal_running();
    assert_eq!(u.app.half_probe(&mut u.engine, 100, 0, 10, &stored), Err(NoStart::Busy));
    // a running autoset refuses it
    let mut u = with_autoset();
    assert!(u.app.autoset().is_some());
    assert_eq!(u.app.half_probe(&mut u.engine, 100, 0, 10, &stored), Err(NoStart::Busy));
}

#[test]
fn gen_console_take_and_refusal_go_through_the_app() {
    let mut u = Unit::boot();
    let g = u.app.gen_settings().gen();
    assert!(u.app.gen_take(&mut u.engine, Some(g)).is_ok());
    assert!(u.app.gen_settings().on);
    // fw console_gen: the write failed (no generator calibration) -> off with the note
    let refused = Err(GenError::NoCalibration);
    let note = crate::command::generator::gen_result(&mut u.app.gen, &mut u.app.gen_ui, refused);
    assert!(note.is_some());
    assert_eq!((u.app.gen_settings().on, u.app.gen_ui().note()), (false, "No gen cal"));
    assert!(u.app.gen_take(&mut u.engine, None).is_ok());
    assert!(!u.app.gen_settings().on);
    assert!(
        u.engine.bus.writes().is_empty(),
        "GenTake / GenRefused write nothing (the fw writes the generator)"
    );
}

/// A built-in table's render whose finish fails (fw pass `render_step`: no calibration record, id 0; an
/// image without the generator, another id) = the output off in the engine (a `set_gen(None)` write, the live setting
/// dropped), off on the screen and the note the GEN screen shows for a failed generator write; before, the render only
/// ended and the output silently stayed off.
#[test]
fn gen_render_failed_turns_the_output_off_with_the_note() {
    for (id, note) in [
        (GenError::NoCalibration, "No gen cal"),
        (GenError::OtherImage { id: 0xBE }, "Not clean image"),
    ] {
        let mut u = Unit::boot();
        let g = u.app.gen_settings().gen();
        assert!(u.app.gen_take(&mut u.engine, Some(g)).is_ok());
        assert!(u.app.gen_settings().on);
        let writes = u.engine.arb.sets.len();
        u.app.gen_render_failed(id, &mut u.engine);
        assert_eq!(
            (u.app.gen_settings().on, u.app.gen_ui().note()),
            (false, note),
            "screen: off + note"
        );
        assert_eq!(u.engine.arb.sets.len(), writes + 1, "one engine write");
        assert_eq!(u.engine.arb.sets.last(), Some(&None), "engine: output off");
    }
}

/// The Measure > FFT menu sequence On, Zoom x2, Mode Average, Unit Linear, Window Rect must leave a
/// drawable spectrum. Rows are those of the take-run's view trace (scope_core::fft_view:
/// Trace::update + rows) for a tone at code 1600 over a floor at 300 (FPGA units: 0 dBFS is
/// ~1792..1920). The Unit press must move the dB reference off 0: a reference below every code
/// makes linear `e <= 0` = full scale for ALL columns, one flat row-99 line and no trace.
#[test]
fn fft_menu_sequence_draws_a_spectrum_like_the_console_command() {
    use scope_core::fft_view::Trace;
    let rows_of = |view: &Fft| {
        let mut cols = [300i16; scope_core::fft_mcu::COLUMNS];
        cols[100] = 1600;
        let mut t = Trace::new();
        let floor = scope_core::fft::Peak { bin: 0, code: scope_core::fft_mcu::FLOOR_CODE };
        t.update(&cols, view.mode, view.avg_k, floor);
        t.rows(view)
    };
    let mut menu = Engine::default_for_fft_test();
    // the console command: FFT 1
    let mut console = Engine::default_for_fft_test();
    fft_view_store(
        &mut Menu::new(),
        &mut UserSettings::new(),
        &Fft { on: true, ..Default::default() },
        &mut console,
    );
    let console_rows = rows_of(&console.view.unwrap());
    assert!(console_rows.iter().any(|&r| r != console_rows[0]), "console FFT 1 draws a peak");
    // the menu: item presses (each item press steps to its next option; Zoom x1 = one step (zoom 1), Window Hann -> Rect = one)
    for item in [MenuItem::OnOff, MenuItem::Zoom, MenuItem::Mode, MenuItem::Unit, MenuItem::Window]
    {
        fft_item_store(item, false, false, &mut menu);
    }
    let v = menu.view.unwrap();
    assert!(
        v.on && v.zoom == 1
            && v.mode == scope_core::fft::Mode::Average
            && v.unit == scope_core::fft::Unit::Linear
            && v.window == scope_core::fft::Window::Rect,
        "{v:?}"
    );
    let rows = rows_of(&v);
    assert!(
        rows.iter().any(|&r| r != rows[0]),
        "the menu view draws a peak, not a flat line: {:?}",
        &rows[95..105]
    );
    assert!(rows[100] > rows[0], "the tone column is above the floor");
    assert!(rows[0] < 99, "the floor is not clipped to the top row");
    // Unit back to dB restores the dB reference + gain
    for _ in 0..1 {
        fft_item_store(MenuItem::Unit, false, false, &mut menu);
    }
    let v = menu.view.unwrap();
    assert!(
        !v.unit.is_linear() && (v.ref_code, v.gain) == (Fft::DEFAULT.ref_code, Fft::DEFAULT.gain),
        "{v:?}"
    );
}

/// The console FFT view with source 3 (Math) and Math off ends at Source CH1 (the menu's rule,
/// Fft::guard_math); with Math on it keeps Math. Other fields of the view stay.
#[test]
fn console_fft_view_math_follows_the_menu_guard() {
    let math_view =
        Fft { on: true, source: scope_core::fft::Source::Math, zoom: 2, ..Default::default() };
    let mut off = Engine::default_for_fft_test();
    fft_view_store(&mut Menu::new(), &mut UserSettings::new(), &math_view, &mut off);
    let v = off.view.unwrap();
    assert!(
        v.on && v.source == scope_core::fft::Source::Ch1 && v.zoom == 2,
        "Math off: CH1, rest kept: {v:?}"
    );
    // the menu path: Source stepped to Math then Math switched off gives the same view
    let mut menu = Engine::default_for_fft_test();
    menu.view = Some(math_view);
    assert!(crate::controls::fft_math_guard(false, &mut menu));
    assert_eq!(menu.view, off.view, "console result equals the menu's");
    let mut on = Engine::default_for_fft_test();
    let mut math = UserSettings::new();
    math.set_math(1);
    fft_view_store(&mut Menu::new(), &mut math, &math_view, &mut on);
    assert_eq!(on.view, Some(math_view), "Math on keeps the Math source");
}

/// GEN screen keys to the Type row of the Arb kind (F1 x4, F3 x3, then `n` x F2 = Next).
fn gen_type_row(u: &mut Unit) {
    for _ in 0..4 {
        assert_eq!(u.app.apply(Command::GenKey(Key::F1), &mut u.engine), Ok(true));
    }
    for _ in 0..4 {
        assert_eq!(u.app.apply(Command::GenKey(Key::F3), &mut u.engine), Ok(true));
    }
}
fn gen_next(u: &mut Unit, n: usize) {
    for _ in 0..n {
        assert_eq!(u.app.apply(Command::GenKey(Key::F2), &mut u.engine), Ok(true));
    }
}

/// Selecting ARB<n> asks the engine for the file slot (never a built-in table); the Type row holds ARB<n>; with the output
/// off the request is made too (the table loads, the output stays off); the output state stays the settings' own.
#[test]
fn gen_type_file_slot_is_requested_not_rendered() {
    use scope_core::gen::Shape;
    let mut u = Unit::boot();
    gen_type_row(&mut u);
    gen_next(&mut u, 15); // built-in 15: output off, no write
    assert!(u.engine.arb.sets.is_empty());
    gen_next(&mut u, 1); // ARB1
    assert_eq!(
        (u.app.gen_settings().arb(), u.app.gen_settings().file_slot(), u.app.gen_settings().on),
        (16, Some(1), false)
    );
    assert_eq!(u.engine.arb.sets.len(), 1);
    assert_eq!(u.engine.arb.sets[0].map(|g| g.shape), Some(Shape::File(1)));
    // output on: the same slot again after Next x1 = ARB2; a built-in is a plain set_gen
    assert_eq!(u.app.apply(Command::GenKey(Key::RunStop), &mut u.engine), Ok(true));
    assert!(u.app.gen_settings().on);
    assert_eq!(
        u.engine.arb.sets.last().unwrap().map(|g| g.shape),
        Some(Shape::File(1)),
        "on: the file slot again"
    );
    gen_next(&mut u, 1);
    assert_eq!(u.engine.arb.sets.last().unwrap().map(|g| g.shape), Some(Shape::File(2)));
    gen_next(&mut u, 6); // ARB8, then UART (a built-in table render with the pattern's frequency), then wraps to built-in 0
    assert_eq!(u.app.gen_settings().arb(), 23);
    gen_next(&mut u, 1);
    assert_eq!(
        (
            u.app.gen_settings().arb(),
            u.app.gen_settings().file_slot(),
            u.app.gen_settings().f_uhz()
        ),
        (24, None, 100_000_000)
    );
    assert_eq!(
        u.engine.arb.sets.last().unwrap().map(|g| (g.shape, g.f_uhz)),
        Some((Shape::Bits(0), 100_000_000))
    );
    gen_next(&mut u, 3);
    assert_eq!((u.app.gen_settings().arb(), u.app.gen_settings().file_slot()), (0, None));
    assert!(matches!(u.engine.arb.sets.last().unwrap().map(|g| g.shape), Some(Shape::Arb(_))));
}

/// No file / failed load: the fw pass sends GenArbRevert: the Type goes back to the one before the selection; a second
/// failure (the previous one fails too) = built-in 0.
#[test]
fn gen_type_revert_goes_back_then_to_builtin_0() {
    let mut u = Unit::boot();
    gen_type_row(&mut u);
    gen_next(&mut u, 16); // ARB1 (16): the previous Type is 15
    assert_eq!(u.app.gen_settings().arb(), 16);
    assert_eq!(u.app.apply(Command::GenArbRevert, &mut u.engine), Ok(true));
    assert_eq!(
        (u.app.gen_settings().arb(), u.app.gen_settings().file_slot()),
        (15, None),
        "Type value as it was"
    );
    // the previous one fails too (a replay of a file that went missing): no previous left = built-in 0
    assert_eq!(u.app.apply(Command::GenArbRevert, &mut u.engine), Ok(true));
    assert_eq!(
        (u.app.gen_settings().kind, u.app.gen_settings().arb()),
        (scope_core::gen_settings::Kind::Arb, 0),
        "no previous: built-in 0"
    );
    // the kind goes back too: Sine -> Arb with a file Type (the Type value is already a file slot)
    let mut u = Unit::boot();
    gen_type_row(&mut u);
    gen_next(&mut u, 16);
    assert_eq!(u.app.apply(Command::GenKey(Key::F1), &mut u.engine), Ok(true)); // Arb -> DC
    assert_eq!(u.app.apply(Command::GenKey(Key::F1), &mut u.engine), Ok(true)); // DC -> Sine
    assert_eq!(u.app.apply(Command::GenKey(Key::F1), &mut u.engine), Ok(true)); // Sine -> Square
    assert_eq!(u.app.apply(Command::GenArbRevert, &mut u.engine), Ok(true));
    assert_eq!(u.app.gen_settings().kind, scope_core::gen_settings::Kind::Sine);
}

/// Sine at `f_hz`, the output as given, the modulation as `setup` makes it, through `Command::Gen`.
fn gen_sine_with(
    u: &mut Unit,
    f_hz: u64,
    on: bool,
    setup: impl FnOnce(&mut scope_core::gen_settings::GenSettings),
) {
    use scope_core::gen_settings::Field;
    let mut next = *u.app.gen_settings();
    next.set(Field::Freq, (f_hz * 1_000_000) as i64);
    setup(&mut next);
    next.on = on;
    assert_eq!(u.app.apply(Command::Gen(next), &mut u.engine).err(), None);
}

/// Select ARB1 (a file Type) from SCPI: `Command::Gen` with the file Type.
fn gen_select_file(u: &mut Unit) {
    gen_select_file_with(u, |_| {});
}

/// `gen_select_file` with more sets in the same message (one SCPI message = one `Command::Gen`).
fn gen_select_file_with(
    u: &mut Unit,
    more: impl FnOnce(&mut scope_core::gen_settings::GenSettings),
) {
    use scope_core::gen_settings::{Field, Kind};
    let mut next = *u.app.gen_settings();
    next.set_kind(Kind::Arb);
    next.set(Field::Type, 16);
    more(&mut next);
    assert_eq!(u.app.apply(Command::Gen(next), &mut u.engine).err(), None);
    assert_eq!(u.app.gen_settings().file_slot(), Some(1));
}

/// A failed file selection gives the frequency back, the output off or on.
#[test]
fn gen_file_revert_gives_the_frequency_back() {
    for on in [false, true] {
        let mut u = Unit::boot();
        gen_sine_with(&mut u, 20_000_000, on, |_| {});
        gen_select_file(&mut u);
        assert_eq!(u.app.gen_settings().f_uhz(), 5_000_000_000_000, "the file limit");
        assert_eq!(u.app.apply(Command::GenArbRevert, &mut u.engine), Ok(true));
        assert_eq!(u.app.gen_settings().f_uhz(), 20_000_000_000_000, "output on = {on}");
        // the second failure (the previous one fails too) ends in built-in 0, clamped
        gen_select_file(&mut u);
        assert_eq!(u.app.apply(Command::GenArbRevert, &mut u.engine), Ok(true));
        assert_eq!(u.app.apply(Command::GenArbRevert, &mut u.engine), Ok(true));
        let s = u.app.gen_settings();
        assert_eq!((s.arb(), s.file_slot()), (0, None));
        assert_eq!(s.kind, scope_core::gen_settings::Kind::Arb);
        assert_eq!(s.f_uhz(), 5_000_000_000_000, "clamped to the built-in Arb limit, on = {on}");
        assert!(s.f_uhz() <= s.gen().shape.max_uhz());
    }
}

/// A failed file selection gives the FM deviation and the sweep stop back with the frequency.
#[test]
fn gen_file_revert_gives_the_modulation_back() {
    use scope_core::gen_mod::{ModField, ModMode};
    for on in [false, true] {
        let mut u = Unit::boot();
        gen_sine_with(&mut u, 20_000_000, on, |g| {
            g.set_mod_mode(ModMode::Fm);
            g.set_mod(ModField::Dev, 1_000_000);
        });
        assert_eq!(u.app.gen_settings().modulation().dev_hz(), 1_000_000);
        gen_select_file(&mut u);
        assert_eq!(u.app.gen_settings().modulation().dev_hz(), 1, "cut to the file limit");
        assert_eq!(u.app.apply(Command::GenArbRevert, &mut u.engine), Ok(true));
        let s = u.app.gen_settings();
        assert_eq!(
            (s.f_uhz(), s.modulation().dev_hz()),
            (20_000_000_000_000, 1_000_000),
            "FM, on = {on}"
        );

        let mut u = Unit::boot();
        gen_sine_with(&mut u, 1_000_000, on, |g| {
            g.set_mod_mode(ModMode::Sweep);
            g.set_mod(ModField::Stop, 20_000_000);
        });
        gen_select_file(&mut u);
        assert_eq!(u.app.gen_settings().modulation().stop_hz(), 5_000_000);
        assert_eq!(u.app.apply(Command::GenArbRevert, &mut u.engine), Ok(true));
        let s = u.app.gen_settings();
        assert_eq!(
            (s.f_uhz(), s.modulation().stop_hz()),
            (1_000_000_000_000, 20_000_000),
            "Sweep, on = {on}"
        );
    }
}

/// A sweep stop or FM deviation a SCPI message set to exactly the file limit is the user's, not a
/// cut (as the frequency above): the failed selection keeps it, whichever the order in the message.
#[test]
fn gen_file_revert_keeps_an_f2_value_set_at_the_file_limit() {
    use scope_core::gen_mod::{ModField, ModMode};
    // (mode, carrier Hz, f2 field, f2 before, the message part setting the limit, f2 asked)
    let cases = [
        (ModMode::Sweep, 1_000_000, ModField::Stop, 20_000_000, ":FUNC:SWE:STOP 5E6", 5_000_000),
        (ModMode::Fm, 20_000_000, ModField::Dev, 1_000_000, ":FUNC:FM:DEV 1", 1),
    ];
    for (mode, carrier, field, before, set, asked) in cases {
        for msg in [format!("{set};:FUNC FILE1"), format!(":FUNC FILE1;{set}")] {
            let mut u = Unit::boot();
            gen_sine_with(&mut u, carrier, true, |g| {
                g.set_mod_mode(mode);
                g.set_mod(field, before);
            });
            u.scpi(&msg);
            assert_eq!(u.app.gen_settings().file_slot(), Some(1), "{msg}");
            assert_eq!(u.app.apply(Command::GenArbRevert, &mut u.engine), Ok(true));
            let m = *u.app.gen_settings().modulation();
            let got = if mode == ModMode::Fm { m.dev_hz() } else { m.stop_hz() };
            assert_eq!(got, asked, "{msg}: as asked, not {before} from before");
        }
    }
}

/// What the user sets between the selection and its failure stays: the frequency, the f2 value,
/// the modulation mode.
#[test]
fn gen_file_revert_keeps_what_the_user_set_since() {
    use scope_core::gen_mod::{ModField, ModMode};
    use scope_core::gen_settings::Field;
    let fm = |u: &mut Unit| {
        gen_sine_with(u, 20_000_000, false, |g| {
            g.set_mod_mode(ModMode::Fm);
            g.set_mod(ModField::Dev, 1_000_000);
        });
        gen_select_file(u);
    };
    let revert =
        |u: &mut Unit| assert_eq!(u.app.apply(Command::GenArbRevert, &mut u.engine), Ok(true));
    // a frequency set: it stays, the deviation still comes back
    let mut u = Unit::boot();
    fm(&mut u);
    let mut next = *u.app.gen_settings();
    next.set(Field::Freq, 2_000_000_000_000);
    assert_eq!(u.app.apply(Command::Gen(next), &mut u.engine).err(), None);
    revert(&mut u);
    let s = u.app.gen_settings();
    assert_eq!((s.f_uhz(), s.modulation().dev_hz()), (2_000_000_000_000, 1_000_000));
    // a frequency and a deviation set: both stay (at the file limit's carrier the deviation has
    // no room)
    let mut u = Unit::boot();
    fm(&mut u);
    let mut next = *u.app.gen_settings();
    next.set(Field::Freq, 4_000_000_000_000);
    next.set_mod(ModField::Dev, 3000);
    assert_eq!(u.app.apply(Command::Gen(next), &mut u.engine).err(), None);
    revert(&mut u);
    let s = u.app.gen_settings();
    assert_eq!((s.f_uhz(), s.modulation().dev_hz()), (4_000_000_000_000, 3000));
    // a mode set: the f2 stays what the screen shows
    let mut u = Unit::boot();
    fm(&mut u);
    let mut next = *u.app.gen_settings();
    next.set_mod_mode(ModMode::Am);
    assert_eq!(u.app.apply(Command::Gen(next), &mut u.engine).err(), None);
    revert(&mut u);
    let s = u.app.gen_settings();
    assert_eq!((s.modulation().mode(), s.modulation().dev_hz()), (ModMode::Am, 1));
}

/// What a message sets together with the file Type stays after the failure (`:FUNCtion
/// FILE1;:FUNCtion:FREQuency 2000`): the frequency of the user, not the one before.
#[test]
fn gen_file_revert_keeps_what_the_same_message_set() {
    use scope_core::gen_settings::Field;
    let mut u = Unit::boot();
    gen_select_file_with(&mut u, |g| {
        g.set(Field::Freq, 2_000_000_000);
    });
    assert_eq!(u.app.apply(Command::GenArbRevert, &mut u.engine), Ok(true));
    assert_eq!(u.app.gen_settings().f_uhz(), 2_000_000_000, "2000 Hz, not the 1000 Hz before");
    // above the file limit (5 MHz): the message left the limit, that stays
    let mut u = Unit::boot();
    gen_select_file_with(&mut u, |g| {
        g.set(Field::Freq, 20_000_000_000_000);
    });
    assert_eq!(u.app.gen_settings().f_uhz(), 5_000_000_000_000);
    assert_eq!(u.app.apply(Command::GenArbRevert, &mut u.engine), Ok(true));
    assert_eq!(u.app.gen_settings().f_uhz(), 5_000_000_000_000);
}

/// Each field gets only its own value back: the Stop never lands in the Deviation (FM selected
/// with the file) nor the Deviation in the Stop (Sweep); one set in the message stays.
#[test]
fn gen_file_revert_gives_each_f2_field_its_own_value() {
    use scope_core::gen_mod::{ModField, ModMode};
    let two_mhz = |g: &mut scope_core::gen_settings::GenSettings| {
        g.set_mod_mode(ModMode::Sweep);
        g.set_mod(ModField::Stop, 1_000_000);
        g.set_mod(ModField::Dev, 5000);
        g.set_mod_mode(ModMode::Off);
    };
    for (mode, field) in [(ModMode::Fm, ModField::Stop), (ModMode::Sweep, ModField::Dev)] {
        let mut u = Unit::boot();
        gen_sine_with(&mut u, 2_000_000, false, two_mhz);
        let m = *u.app.gen_settings().modulation();
        assert_eq!((m.stop_hz(), m.dev_hz()), (1_000_000, 5000));
        gen_select_file_with(&mut u, |g| g.set_mod_mode(mode));
        assert_eq!(u.app.apply(Command::GenArbRevert, &mut u.engine), Ok(true));
        let s = u.app.gen_settings();
        let m = s.modulation();
        assert_eq!((m.mode(), m.stop_hz(), m.dev_hz()), (mode, 1_000_000, 5000), "{field:?}");
        assert_eq!(s.f_uhz(), 2_000_000_000_000);
    }
    // a Deviation set in the same message stays
    let mut u = Unit::boot();
    gen_sine_with(&mut u, 2_000_000, false, two_mhz);
    gen_select_file_with(&mut u, |g| {
        g.set_mod_mode(ModMode::Fm);
        g.set_mod(ModField::Dev, 7000);
    });
    assert_eq!(u.app.apply(Command::GenArbRevert, &mut u.engine), Ok(true));
    let m = *u.app.gen_settings().modulation();
    assert_eq!((m.stop_hz(), m.dev_hz()), (1_000_000, 7000));
}

/// A selection that cut nothing gives nothing back: an exact period stays exact.
#[test]
fn gen_file_revert_keeps_an_exact_period() {
    use scope_core::gen_settings::Field;
    let mut u = Unit::boot();
    let mut next = *u.app.gen_settings();
    next.set(Field::Period, 3_000_000_000);
    assert_eq!(u.app.apply(Command::Gen(next), &mut u.engine).err(), None);
    assert_eq!(u.app.gen_settings().period_ns(), 3_000_000_000);
    gen_select_file(&mut u);
    assert_eq!(u.app.apply(Command::GenArbRevert, &mut u.engine), Ok(true));
    assert_eq!(u.app.gen_settings().period_ns(), 3_000_000_000, "3 s, not 3.000003 s");
}

/// A frequency a SCPI message set to exactly the file limit (5 MHz) is the user's, not a cut: the
/// failed selection keeps it (the 20 MHz before does not come back), whichever the order in the
/// message.
#[test]
fn gen_file_revert_keeps_a_frequency_set_at_the_file_limit() {
    for msg in [&b":FUNC:FREQ 5E6;:FUNC FILE1"[..], b":FUNC FILE1;:FUNC:FREQ 5E6"] {
        let mut u = Unit::boot();
        gen_sine_with(&mut u, 20_000_000, true, |_| {});
        let facts = u.sync();
        let mut out = Sink::new();
        let run = u
            .scpi
            .execute(Transport::Usbtmc, &mut Remote::new(&mut u.i, &u.app, &facts), msg, &mut out)
            .unwrap();
        assert_eq!(run, Run::Complete);
        let done = crate::scpi_link::apply_ops(
            &mut u.app,
            &mut u.engine,
            &mut u.i,
            |_| ui::refs::RefMenuWrite { display: 1 },
            1000,
        );
        assert_eq!(done.failed, None);
        assert_eq!(u.app.gen_settings().file_slot(), Some(1));
        assert_eq!(u.app.apply(Command::GenArbRevert, &mut u.engine), Ok(true));
        assert_eq!(u.app.gen_settings().f_uhz(), 5_000_000_000_000, "5 MHz as asked, not 20 MHz");
    }
}

/// The failed entry onto the Arb kind (F1 from a shape whose Type value still holds a file slot) leaves that shape with
/// built-in 0: the next F1 reaches Arb again at built-in 0, not at the failing slot.
#[test]
fn gen_f1_reaches_arb_after_a_failed_entry() {
    use scope_core::gen_settings::Kind;
    let mut u = Unit::boot();
    gen_type_row(&mut u);
    gen_next(&mut u, 16); // Arb, ARB1
    for _ in 0..5 {
        // DC, Sine, Square, Ramp, Pulse
        assert_eq!(u.app.apply(Command::GenKey(Key::F1), &mut u.engine), Ok(true));
    }
    assert_eq!(
        (u.app.gen_settings().kind, u.app.gen_settings().arb()),
        (Kind::Pulse, 16),
        "Pulse remembers the file slot"
    );
    // Arb: requests ARB1
    assert_eq!(u.app.apply(Command::GenKey(Key::F1), &mut u.engine), Ok(true));
    assert_eq!(u.app.gen_settings().file_slot(), Some(1));
    assert_eq!(u.app.apply(Command::GenArbRevert, &mut u.engine), Ok(true)); // the fw: no ARB1.CSV
    assert_eq!(
        (u.app.gen_settings().kind, u.app.gen_settings().arb()),
        (Kind::Pulse, 0),
        "back on Pulse, the slot forgotten"
    );
    let sets = u.engine.arb.sets.len();
    assert_eq!(u.app.apply(Command::GenKey(Key::F1), &mut u.engine), Ok(true));
    assert_eq!(
        (u.app.gen_settings().kind, u.app.gen_settings().arb()),
        (Kind::Arb, 0),
        "Arb again, built-in 0"
    );
    assert_eq!(u.app.gen_settings().file_slot(), None);
    assert!(
        u.engine.arb.sets[sets..]
            .iter()
            .all(|g| !matches!(g.map(|g| g.shape), Some(scope_core::gen::Shape::File(_)))),
        "no file requested"
    );
}

/// Two Type keys before one fw files pass (a panel key in `pass_keys` and a
/// console KEY line in the same main-loop pass): ARB1 then ARB2 from built-in 15, both requests reach the engine (the fw
/// link keeps only ARB2, its take is stale: files `Link::take`). No ARB2.CSV: the revert lands on ARB1, which the table
/// never got; the fw replays the settings (stale take), so the engine is asked for ARB1 again; no ARB1.CSV either: the
/// revert of the revert = built-in 0, replayed as a built-in table. The row never names a Type the engine was not asked for.
#[test]
fn gen_two_type_keys_before_one_pass() {
    use scope_core::gen::Shape;
    let mut u = Unit::boot();
    gen_type_row(&mut u);
    gen_next(&mut u, 15); // built-in 15
    assert_eq!((u.app.gen_settings().arb(), u.app.gen_settings().file_slot()), (15, None));
    let sets = u.engine.arb.sets.len();
    gen_next(&mut u, 2); // ARB1, ARB2: no pass between
    let asked: Vec<_> = u.engine.arb.sets[sets..].iter().map(|g| g.map(|g| g.shape)).collect();
    assert_eq!(
        asked,
        [Some(Shape::File(1)), Some(Shape::File(2))],
        "both requests go out before the pass"
    );
    assert_eq!(u.app.apply(Command::GenArbRevert, &mut u.engine), Ok(true)); // the fw: no ARB2.CSV
    assert_eq!(
        (u.app.gen_settings().arb(), u.app.gen_settings().file_slot()),
        (16, Some(1)),
        "back on ARB1"
    );
    assert_eq!(
        u.app.gen_settings().gen().shape,
        Shape::File(1),
        "the fw replay (stale take) asks for ARB1"
    );
    // the fw: no ARB1.CSV (the replay's request)
    assert_eq!(u.app.apply(Command::GenArbRevert, &mut u.engine), Ok(true));
    assert_eq!(
        (u.app.gen_settings().arb(), u.app.gen_settings().file_slot()),
        (0, None),
        "built-in 0"
    );
    assert!(
        !matches!(u.app.gen_settings().gen().shape, Shape::File(_)),
        "the replay renders a built-in table"
    );
}

/// A Type key after a failed slot that lies on the other side of the shown one steps on from the shown one
/// (ARB2 fails from ARB1, Down = built-in 15, not ARB1 again; ARB8 fails from UART (Down), Up = LIN).
#[test]
fn gen_type_key_after_a_failed_slot_on_the_other_side() {
    let mut u = Unit::boot();
    gen_type_row(&mut u);
    gen_next(&mut u, 16); // ARB1
    assert_eq!(u.app.apply(Command::GenKey(Key::F2), &mut u.engine), Ok(true)); // ARB2
    assert_eq!(u.app.gen_settings().arb(), 17);
    // no ARB2.CSV: back on ARB1
    assert_eq!(u.app.apply(Command::GenArbRevert, &mut u.engine), Ok(true));
    assert_eq!(u.app.gen_settings().arb(), 16);
    assert_eq!(u.app.apply(Command::GenKey(Key::Down), &mut u.engine), Ok(true));
    assert_eq!(
        (u.app.gen_settings().arb(), u.app.gen_settings().file_slot()),
        (15, None),
        "built-in 15"
    );

    let mut u = Unit::boot();
    gen_type_row(&mut u);
    gen_next(&mut u, 24); // UART
    assert_eq!(u.app.apply(Command::GenKey(Key::Down), &mut u.engine), Ok(true)); // ARB8
    assert_eq!(u.app.gen_settings().file_slot(), Some(8));
    // no ARB8.CSV: back on UART
    assert_eq!(u.app.apply(Command::GenArbRevert, &mut u.engine), Ok(true));
    assert_eq!(u.app.gen_settings().arb(), 24);
    assert_eq!(u.app.apply(Command::GenKey(Key::Up), &mut u.engine), Ok(true));
    assert_eq!(u.app.gen_settings().arb(), 25, "LIN");

    let mut u = Unit::boot(); // F2 the same way: ARB8 failed from UART (Down), F2 = LIN
    gen_type_row(&mut u);
    gen_next(&mut u, 24);
    assert_eq!(u.app.apply(Command::GenKey(Key::Down), &mut u.engine), Ok(true));
    assert_eq!(u.app.apply(Command::GenArbRevert, &mut u.engine), Ok(true));
    assert_eq!(u.app.apply(Command::GenKey(Key::F2), &mut u.engine), Ok(true));
    assert_eq!(u.app.gen_settings().arb(), 25);
}

/// On the unit (a run of the F2 key from ARB15 gave FILE1, then FILE1 forever): only ARB1.CSV
/// loads; every other file slot fails, and the fw pass reverts it (fw pass/files.rs `arb_requests`: `Start::Missing`
/// -> `arb_revert` -> `Command::GenArbRevert`). F2 Next from built-in 15 must still reach every Type entry: ARB1 loads,
/// ARB2..ARB8 are each tried once (the Type goes back to ARB1, the previous shape keeps playing), then UART LIN CAN and
/// the wrap to built-in 0. Down walks back the same way from UART to ARB1.
#[test]
fn gen_type_next_walks_past_missing_files() {
    use scope_core::gen::Shape;
    fn key_then_load(u: &mut Unit, key: Key) -> u8 {
        assert_eq!(u.app.apply(Command::GenKey(key), &mut u.engine), Ok(true));
        if u.app.gen_settings().file_slot().is_some_and(|n| n != 1) {
            // the fw: no ARB<n>.CSV
            assert_eq!(u.app.apply(Command::GenArbRevert, &mut u.engine), Ok(true));
        }
        u.app.gen_settings().arb()
    }
    let mut u = Unit::boot();
    gen_type_row(&mut u);
    gen_next(&mut u, 15); // built-in 15
    // the unit trace: output on
    assert_eq!(u.app.apply(Command::GenKey(Key::RunStop), &mut u.engine), Ok(true));
    let seen: Vec<u8> = (0..12).map(|_| key_then_load(&mut u, Key::F2)).collect();
    assert_eq!(
        seen,
        [16, 16, 16, 16, 16, 16, 16, 16, 24, 25, 26, 0],
        "ARB1, ARB2..8 fail back to ARB1, UART LIN CAN, wrap"
    );
    let tried: Vec<u8> = u
        .engine
        .arb
        .sets
        .iter()
        .filter_map(|g| match g.map(|g| g.shape) {
            Some(Shape::File(n)) => Some(n),
            _ => None,
        })
        .collect();
    assert_eq!(tried, [1, 2, 3, 4, 5, 6, 7, 8], "each file slot requested once");
    assert!(u.app.gen_settings().on, "a missing file keeps the previous shape playing");
    // Down from UART: ARB8..ARB2 fail (back to UART, then each further down from the failed slot), ARB1 loads
    let mut u2 = Unit::boot();
    gen_type_row(&mut u2);
    gen_next(&mut u2, 24); // UART
    let seen: Vec<u8> = (0..8).map(|_| key_then_load(&mut u2, Key::Down)).collect();
    assert_eq!(seen, [24, 24, 24, 24, 24, 24, 24, 16]);
    // the failed slot steers only the next key: a revert, another key, then F2 = the landing's next
    let mut u3 = Unit::boot();
    gen_type_row(&mut u3);
    gen_next(&mut u3, 16); // ARB1
    assert_eq!(key_then_load(&mut u3, Key::F2), 16); // ARB2 fails
    assert_eq!(u3.app.apply(Command::GenKey(Key::F4), &mut u3.engine), Ok(true)); // row down
    assert_eq!(u3.app.apply(Command::GenKey(Key::F3), &mut u3.engine), Ok(true)); // back on Type
    assert_eq!(key_then_load(&mut u3, Key::F2), 16, "ARB2 again (fails again), not ARB3");
    assert_eq!(
        u3.engine.arb.sets.iter().filter(|g| g.map(|g| g.shape) == Some(Shape::File(2))).count(),
        2
    );
    // no file at all: from built-in 15 each of ARB1..ARB8 is tried once and reverts to 15, then UART
    let mut u4 = Unit::boot();
    gen_type_row(&mut u4);
    gen_next(&mut u4, 15);
    let seen: Vec<u8> = (0..9)
        .map(|_| {
            assert_eq!(u4.app.apply(Command::GenKey(Key::F2), &mut u4.engine), Ok(true));
            if u4.app.gen_settings().file_slot().is_some() {
                assert_eq!(u4.app.apply(Command::GenArbRevert, &mut u4.engine), Ok(true));
            }
            u4.app.gen_settings().arb()
        })
        .collect();
    assert_eq!(seen, [15, 15, 15, 15, 15, 15, 15, 15, 24], "8 reverts to built-in 15, then UART");
    // a revert of a revert (the landing's replay fails too): built-in 0, the next F2 = the failed slot + 1
    let mut u5 = Unit::boot();
    gen_type_row(&mut u5);
    gen_next(&mut u5, 16); // ARB1
    assert_eq!(u5.app.apply(Command::GenKey(Key::F2), &mut u5.engine), Ok(true)); // ARB2 fails
    assert_eq!(u5.app.apply(Command::GenArbRevert, &mut u5.engine), Ok(true)); // back on ARB1
    // ARB1's replay fails: built-in 0
    assert_eq!(u5.app.apply(Command::GenArbRevert, &mut u5.engine), Ok(true));
    assert_eq!(
        (u5.app.gen_settings().kind, u5.app.gen_settings().arb()),
        (scope_core::gen_settings::Kind::Arb, 0)
    );
    assert_eq!(u5.app.apply(Command::GenKey(Key::F2), &mut u5.engine), Ok(true));
    assert_eq!(u5.app.gen_settings().arb(), 18, "ARB3: the failed slot (ARB2) + 1");
}

/// While a load runs: a settings-only edit is refused (note "Busy", nothing written, the settings as before); a Type key
/// goes through (the pass aborts the load); SCPI / console get the busy error, GEN OFF always goes through.
#[test]
fn gen_edits_while_a_file_load_runs() {
    use scope_core::gen_settings::Field;
    let mut u = Unit::boot();
    gen_type_row(&mut u);
    gen_next(&mut u, 16); // ARB1, output off
    let sets = u.engine.arb.sets.len();
    u.engine.arb.loading = true;
    // Up on the Type row changes the Type: allowed (re-render)
    assert_eq!(u.app.apply(Command::GenKey(Key::Up), &mut u.engine), Ok(true));
    assert_eq!(u.app.gen_settings().arb(), 17);
    assert_eq!(
        u.engine.arb.sets.len(),
        sets + 1,
        "the new slot is requested (the pass aborts the load, loads this)"
    );
    // a frequency edit (row 0, Up): refused
    assert_eq!(u.app.apply(Command::GenKey(Key::F3), &mut u.engine), Ok(true));
    assert_eq!(u.app.apply(Command::GenKey(Key::F3), &mut u.engine), Ok(true));
    assert_eq!(u.app.apply(Command::GenKey(Key::F3), &mut u.engine), Ok(true));
    let before = (*u.app.gen_settings(), u.engine.arb.sets.len(), u.engine.arb.retunes);
    let row = u.app.gen_ui().field(u.app.gen_settings());
    assert_eq!(row, Some(Field::Freq), "row 0 is the frequency");
    assert_eq!(u.app.apply(Command::GenKey(Key::Up), &mut u.engine), Ok(true));
    assert_eq!(
        (*u.app.gen_settings(), u.engine.arb.sets.len(), u.engine.arb.retunes),
        before,
        "nothing written, settings as before"
    );
    assert_eq!(u.app.gen_ui().note(), "Busy");
    // SCPI (Command::Gen) with the same shape: the busy error; with another shape: goes
    let mut same = *u.app.gen_settings();
    same.set(Field::Freq, 2_000_000_000);
    let r = u.app.apply(Command::Gen(same), &mut u.engine);
    assert_eq!(r.err(), Some(scpi::Error::SETTINGS_CONFLICT));
    assert_eq!(*u.app.gen_settings(), before.0);
    let mut other = same;
    other.set(Field::Type, 3);
    assert_eq!(u.app.apply(Command::Gen(other), &mut u.engine).err(), None);
    assert_eq!(u.app.gen_settings().arb(), 3);
    // console GenTake: a setting of the same shape is refused (nothing taken); GEN OFF goes through
    u.engine.arb.loading = false;
    gen_next(&mut u, 0);
    let g = u.app.gen_settings().gen();
    assert!(u.app.gen_take(&mut u.engine, Some(g)).is_ok());
    u.engine.arb.loading = true;
    let snap = *u.app.gen_settings();
    let r = u.app.gen_take(&mut u.engine, Some(scope_core::gen::Gen { f_uhz: g.f_uhz * 2, ..g }));
    assert_eq!((r.err(), *u.app.gen_settings()), (Some(scpi::Error::SETTINGS_CONFLICT), snap));
    assert!(u.app.gen_take(&mut u.engine, None).is_ok());
    assert!(!u.app.gen_settings().on);
    // the load ended: the edit goes through again
    u.engine.arb.loading = false;
    assert_eq!(u.app.apply(Command::GenKey(Key::Up), &mut u.engine), Ok(true));
    assert_ne!(u.app.gen_ui().note(), "Busy");
}

/// APP-48: Up on the Mod row while a file load runs is refused with "Busy"; the screen keeps its
/// alternate field (the Mod key would have cleared it) and its row: only the note differs.
#[test]
fn refused_mod_key_keeps_the_screens_alternate_field() {
    use scope_core::gen_settings::ModMode;
    use ui::gen_screen::Row;
    let mut u = Unit::boot();
    u.app.gen.set_mod_mode(ModMode::Am);
    while u.app.gen_ui().row(u.app.gen_settings()) != Row::Depth {
        assert_eq!(u.app.apply(Command::GenKey(Key::F4), &mut u.engine), Ok(true));
    }
    // Depth: the alternate field, then back to the Mod row
    assert_eq!(u.app.apply(Command::GenKey(Key::F2), &mut u.engine), Ok(true));
    assert_eq!(u.app.apply(Command::GenKey(Key::F3), &mut u.engine), Ok(true));
    assert_eq!(u.app.gen_ui().row(u.app.gen_settings()), Row::Mod);
    let (settings, ui) = (*u.app.gen_settings(), u.app.gen_ui().state());
    assert_ne!(ui.alt, 0, "the test needs an alternate field to lose");
    u.engine.arb.loading = true;
    assert_eq!(u.app.apply(Command::GenKey(Key::Up), &mut u.engine), Ok(true));
    assert_eq!(*u.app.gen_settings(), settings, "the mode is as before");
    let after = u.app.gen_ui().state();
    assert_eq!(after.note, ui::gen_screen::GenNote::Busy);
    assert_eq!(
        ui::gen_screen::GenUiState { note: ui.note, ..after },
        ui,
        "nothing of the screen but the note changed"
    );
}

/// The segments choice through SCPI restarts the acquisition with the Segments Setup (the count written),
/// INDex selects through `Command::SelectSegment` and `Ports::select_segment` (SEG_SEL = k), a refusal at the facts
/// writes nothing, and the App refuses a step the engine refuses (-221).
#[test]
fn segments_scpi_end_to_end() {
    let mut u = Unit::boot();
    u.scpi(":ACQ:SEGM 4");
    assert_eq!(u.app.user.seg_lp.segments(), 2);
    assert_eq!(u.app.acq_setup, Some(*u.app.user), "a restart with the choice");
    assert!(
        u.engine.bus.writes_to(fpgamap::regs::addr::SEQUENCE) > 0,
        "the count is written at the start"
    );
    assert_eq!(u.scpi(":ACQ:SEGM?"), "4");
    // running: INDex refused at the facts, nothing written
    u.engine.seg_count = 3;
    u.engine.bus.clear_log();
    u.scpi(":ACQ:SEGM:IND 1");
    assert_eq!(u.scpi(":SYST:ERR?"), "-221,\"Settings conflict\"");
    assert!(u.engine.picked.is_empty() && u.engine.bus.writes().is_empty());
    // held with 3 finished segments
    u.scpi(":RUNNing STOP");
    assert!(u.engine.stopped);
    u.engine.bus.clear_log();
    u.scpi(":ACQ:SEGM:IND 2");
    assert_eq!(u.engine.picked, [2]);
    assert!(
        u.engine.bus.writes().contains(&(fpgamap::regs::addr::SEG_SEL, 2)),
        "{:?}",
        u.engine.bus.writes()
    );
    assert_eq!(u.scpi(":ACQ:SEGM:IND?"), "2");
    assert_eq!(u.scpi(":ACQ:SEGM:COUN?"), "3");
    // out of range: refused at the facts
    u.scpi(":ACQ:SEGM:IND 3");
    assert_eq!(u.scpi(":SYST:ERR?"), "-222,\"Data out of range\"");
    assert_eq!(u.engine.picked, [2]);
    // the facts were stale (the record changed meanwhile): the App refuses the step
    u.engine.seg_count = 1;
    let out = u.app.apply(Command::SelectSegment { k: 2 }, &mut u.engine);
    assert_eq!(out.err(), Some(scpi::Error::SETTINGS_CONFLICT));
    assert_eq!(u.engine.picked, [2]);
    // not segmented: refused (RUN first: in STOP the change waits for RUN and the held segmented record stays shown)
    u.scpi(":ACQ:SEGM OFF");
    assert_eq!(u.app.acq_setup.map(|s| s.seg_lp.segments()), Some(2), "STOP keeps the held record");
    u.scpi(":RUNNing RUN");
    assert_eq!(u.app.acq_setup, Some(*u.app.user), "RUN starts with the change");
    u.engine.stopped = true;
    let out = u.app.apply(Command::SelectSegment { k: 0 }, &mut u.engine);
    assert_eq!(out.err(), Some(scpi::Error::SETTINGS_CONFLICT));
}

/// An FFT view that is on sets the record depth (scope-core user.rs `fft_depth`), so two channels
/// hold 2 segments of the 8 asked for: `:RUNNing?` STOP with `:ACQuire:SEGMents:COUNt?` 2 is a
/// complete sequence, while DEPMem? and SEGMents? still answer the user's choices. The recorder
/// holds after 1 << ring_log2 segments (the slot manager finishes a sequence at
/// `rings_done == (1 << writer.mode.n)`); the counts here come from the rows the start wrote.
#[test]
fn segments_scpi_with_the_fft_view_on() {
    use fpgamap::regs::addr;
    for (fft, count) in [(false, "8"), (true, "2")] {
        let mut u = Unit::boot();
        for m in [":CH1:DISP ON", ":CH2:DISP ON", ":HOR:SCAL 1e-3"] {
            u.scpi(m);
        }
        u.console_fft(fft);
        u.engine.bus.clear_log();
        for m in [":ACQ:DEPM 4K", ":ACQ:SEGM 8", ":TRIG:SWE SING", ":RUNN RUN"] {
            u.scpi(m);
        }
        let last = |row: u8| u.engine.bus.writes().iter().rev().find(|w| w.0 == row).unwrap().1;
        assert_eq!(last(addr::SEQUENCE), 1, "FFT {fft}");
        let rings = 1u8 << last(addr::RING_LOG2);
        (u.engine.seg_count, u.engine.stopped) = (rings, true);
        assert_eq!(
            (u.scpi(":RUNN?"), u.scpi(":ACQ:SEGM:COUN?")),
            ("STOP".into(), count.into()),
            "FFT {fft}"
        );
        assert_eq!(
            (u.scpi(":ACQ:DEPM?"), u.scpi(":ACQ:SEGM?")),
            ("4K".into(), "8".into()),
            "FFT {fft}"
        );
    }
}

/// One Segments choice: `:ACQuire:SEGMents` shows on HOR page 3 (UserSettings::seg_choice, SetUser) and the
/// page 3 Segments press goes on from it into the user Setup (Act::Segments: the menu apply, a restart); a recall (not
/// in the record) shows Off. The Segment press while held selects the next segment through the INDex path
/// (Command::SelectSegment), wrapping at the finished count.
#[test]
fn segments_menu_follows_scpi_and_segment_next_wraps() {
    use ui::menu::{Act, SegShown};
    let mut u = Unit::boot();
    u.scpi(":ACQ:SEGM 8");
    assert_eq!(
        (u.app.user.seg_lp.segments(), u.app.settings.seg_choice()),
        (3, 3),
        "the SCPI choice shows in the menu"
    );
    // HOR page 3, capacity 16 (fw pass::screen::seg_sync)
    u.key(Key::Hor);
    u.key(Key::F4);
    u.key(Key::F4);
    u.menu.set_inputs(u.menu.inputs().with_segments(SegShown {
        count: 8,
        max: 16,
        held: false,
        finished: 0,
        k: 0,
        ts_clocks: 0,
    }));
    u.engine.bus.clear_log();
    assert_eq!(u.key(Key::F1), Event::Do(Act::Segments));
    assert_eq!(
        (u.app.user.seg_lp.segments(), u.app.settings.seg_choice()),
        (4, 4),
        "8 -> 16 from the SCPI choice"
    );
    assert_eq!(u.app.acq_setup, Some(*u.app.user), "a restart with the choice");
    assert!(
        u.engine.bus.writes_to(fpgamap::regs::addr::SEQUENCE) > 0,
        "the count is written at the start"
    );
    assert_eq!(u.scpi(":ACQ:SEGM?"), "16");
    assert_eq!(u.key(Key::F1), Event::Do(Act::Segments));
    assert_eq!(u.app.user.seg_lp.segments(), 0, "16 -> Off");
    // held with 3 finished segments: Segment steps 2 -> 0 -> 1
    u.scpi(":ACQ:SEGM 4");
    u.engine.seg_count = 3;
    u.scpi(":RUNNing STOP");
    assert!(u.engine.stopped);
    for (k, want) in [(2u8, 0u8), (0, 1)] {
        u.menu.set_inputs(u.menu.inputs().with_segments(SegShown {
            count: 4,
            max: 16,
            held: true,
            finished: 3,
            k,
            ts_clocks: 0,
        }));
        assert_eq!(u.key(Key::F2), Event::Do(Act::SegmentNext));
        assert_eq!(u.engine.picked.last(), Some(&want), "{k} -> {want}");
    }
    assert_eq!(u.engine.picked, [0, 1]);
    // a recalled Setup carries no choice: the menu shows Off
    let mut recalled = *u.app.user;
    recalled.seg_lp.set_segments(0);
    let _ = u.app.apply(Command::Recall(recalled), &mut u.engine);
    assert_eq!(u.app.settings.seg_choice(), 0);
}

/// Rule 4: console `GEN` through `App::gen_console` writes what the old fw path wrote
/// (`App::apply(GenTake)`,
/// then `Acquire::set_gen` with the screen's setting, a refusal `GenRefused`): same engine calls, same marker writes,
/// same screen state.
#[test]
fn gen_console_command_equals_the_old_direct_path() {
    use scope_core::gen::{Gen, Load, Shape};
    let g = Gen {
        shape: Shape::Sine,
        f_uhz: 2_000_000_000,
        ampl_mv: 1500,
        offset_mv: 0,
        load: Load::HighZ,
    };
    for next in [Some(g), Some(Gen { shape: Shape::Bits(3), ..g }), None] {
        // new: one command
        let mut n = Unit::boot();
        let written = n.app.gen_console(&mut n.engine, next);
        // old: GenTake, then the engine write with the screen's setting (fw console_gen before this change)
        let mut o = Unit::boot();
        assert!(o.app.gen_take(&mut o.engine, next).is_ok());
        let mut shown = o.app.gen_settings().gen();
        if let Some(Gen { shape: bits @ Shape::Bits(_), .. }) = next {
            shown.shape = bits;
        }
        let old = o.engine.set_gen(next.as_ref().map(|_| &shown));
        assert_eq!(written, Ok(old));
        assert_eq!(n.engine.arb.sets, o.engine.arb.sets);
        assert_eq!(n.engine.bus.writes(), o.engine.bus.writes());
        assert_eq!(*n.app.gen_settings(), *o.app.gen_settings());
        match next {
            Some(Gen { shape: Shape::Bits(_), .. }) => {
                assert_eq!(n.engine.arb.sets[0].map(|g| g.shape), Some(Shape::Bits(3)));
            }
            Some(_) => assert_eq!(n.engine.arb.sets, [Some(n.app.gen_settings().gen())]),
            None => assert_eq!(n.engine.arb.sets, [None]),
        }
    }
    // refused write (no gen cal): the output is off on the screen; the reason is the result
    let mut r = Unit::boot();
    r.engine.arb.refuse = Some(GenError::NoCalibration);
    let written = r.app.gen_console(&mut r.engine, Some(g));
    assert_eq!(
        (written, r.app.gen_settings().on, r.app.gen_ui().note()),
        (Ok(Err(GenError::NoCalibration)), false, "No gen cal")
    );
    // a file load runs and the setting changes the same shape: refused, nothing written
    let mut b = Unit::boot();
    assert!(b.app.gen_console(&mut b.engine, Some(g)).is_ok());
    b.engine.arb.loading = true;
    let (sets, snap) = (b.engine.arb.sets.len(), *b.app.gen_settings());
    let e = b.app.gen_console(&mut b.engine, Some(Gen { f_uhz: g.f_uhz * 2, ..g })).err();
    assert_eq!(
        (e, b.engine.arb.sets.len(), *b.app.gen_settings()),
        (Some(scpi::Error::SETTINGS_CONFLICT), sets, snap)
    );
}

/// `Command::MenuValues` loads the SCPI menu values as `ui::menu::load_values` does (the menu's clamp),
/// acts, writes no register (the follow-ups and the Setup apply are the fw's) and touches no other App state.
#[test]
fn menu_values_command_loads_the_values() {
    use ui::menu::{Setting, load_values};
    let mut u = Unit::boot();
    let (user, acq) = (*u.app.user, u.app.acq_setup);
    let mut values = u.app.settings().values();
    values[Setting::Ch1Probe as usize] = 1;
    values[Setting::MeasureOn as usize] = 1;
    let mut want = *u.app.settings();
    load_values(&mut want, &values);
    let o = u.app.apply(Command::MenuValues(&values), &mut u.engine);
    assert_eq!(o, Ok(true));
    assert_eq!(u.app.settings().values(), want.values());
    assert_eq!(u.app.settings().measures(), want.measures());
    assert!(u.engine.bus.writes().is_empty(), "no register write");
    assert_eq!((*u.app.user, u.app.acq_setup), (user, acq), "the Setups stay");
    // an index past the six probe options ends on the last one, not as sent
    values[Setting::Ch1Probe as usize] = 9;
    assert_eq!(u.app.apply(Command::MenuValues(&values), &mut u.engine), Ok(true));
    assert_eq!(u.app.settings().get(Setting::Ch1Probe), 5);
}

/// The SCPI menu op = `Command::MenuValues`, then the fw's `menu_synced` on the loaded values (fw:
/// RefIo::sync_menu); the sync's write (applied through `App::apply_ref_menu`) stays.
#[test]
fn scpi_menu_op_syncs_after_the_load() {
    use ui::menu::Setting;
    let mut u = Unit::boot();
    let facts = u.sync();
    let mut out = Sink::new();
    // the other probe choice than the boot's (an unchanged value queues no op)
    let (msg, want): (&[u8], u8) = if u.app.settings().get(Setting::Ch1Probe) == 1 {
        (b":CH1:PROB 1X", 0)
    } else {
        (b":CH1:PROB 10X", 1)
    };
    let run = u
        .scpi
        .execute(Transport::Usbtmc, &mut Remote::new(&mut u.i, &u.app, &facts), msg, &mut out)
        .unwrap();
    assert_eq!(run, Run::Complete);
    assert!(u.i.has_pending());
    let mut seen = None;
    let done = crate::scpi_link::apply_ops(
        &mut u.app,
        &mut u.engine,
        &mut u.i,
        |s| {
            seen = Some(s.get(Setting::Ch1Probe));
            ui::refs::RefMenuWrite { display: 1 }
        },
        1000,
    );
    assert_eq!(done.failed, None);
    assert_eq!(seen, Some(want), "the sync sees the loaded value");
    assert_eq!(u.app.settings().get(Setting::Ch1Probe), want);
    assert_eq!(u.app.settings().get(Setting::RefDisplay), 1, "the sync's write stays");
}

/// The named setters write what the fw wrote into the field directly (same UserSettings calls).
#[test]
fn settings_setters_match_the_direct_writes() {
    use ui::menu::Setting;
    let mut app = App::new(Setup::default(), UserSettings::new());
    let mut want = UserSettings::new();
    app.set_log_running(true);
    want.set_log_running(true);
    app.set_hold(scope_core::hold::HoldMode::Mask);
    want.set_hold(scope_core::hold::HoldMode::Mask as u8);
    app.advance_file_number();
    ui::menu::advance_file_number(&mut want);
    app.apply_ref_menu(ui::refs::RefMenuWrite { display: 1 });
    want.set(Setting::RefDisplay, 1);
    assert_eq!(app.settings().values(), want.values());
    assert_eq!(app.settings().log_running(), want.log_running());
    assert_eq!(app.settings().get(Setting::FileNumber), want.get(Setting::FileNumber));
    assert_eq!((app.settings().hold(), want.hold()), (4, 4), "the Hold mode went in");

    // menu keys: App::menu_key / menu_overlay_key = Menu::key / overlay_key on the same choices
    let fft = scope_core::fft::MenuOptions::default();
    let (mut m_app, mut m_want) = (Menu::new(), Menu::new());
    for key in [Key::F1, Key::F2, Key::Down, Key::F3] {
        assert_eq!(app.menu_key(&mut m_app, fft, key, 1000), m_want.key(&mut want, fft, key, 1000));
        assert_eq!(app.settings().values(), want.values());
    }
    assert_eq!(
        app.menu_overlay_key(&mut m_app, fft, Key::F4, 1000, false),
        m_want.overlay_key(&mut want, fft, Key::F4, 1000, false)
    );
    assert_eq!(app.settings().values(), want.values());
}

/// A failed file selection that came from SCPI (`:FUNCtion FILE<n>` = `Command::Gen`) or the
/// console (`App::gen_take`) arms no failed-slot step: the next F2 steps from the shown Type.
#[test]
fn gen_type_failed_select_from_scpi_or_console_does_not_steer_the_key() {
    use scope_core::gen_settings::Field;
    let mut u = Unit::boot();
    gen_type_row(&mut u);
    gen_next(&mut u, 15); // built-in 15
    let mut next = *u.app.gen_settings();
    next.set(Field::Type, 17); // SCPI: ARB2
    assert_eq!(u.app.apply(Command::Gen(next), &mut u.engine).err(), None);
    assert_eq!(u.app.gen_settings().file_slot(), Some(2));
    assert_eq!(u.app.apply(Command::GenArbRevert, &mut u.engine), Ok(true)); // no ARB2.CSV
    assert_eq!(u.app.gen_settings().arb(), 15);
    assert_eq!(u.app.apply(Command::GenKey(Key::F2), &mut u.engine), Ok(true));
    assert_eq!(u.app.gen_settings().arb(), 16, "ARB1 (from the shown 15), not ARB3");
    // the console: the same through GenTake
    let mut u = Unit::boot();
    gen_type_row(&mut u);
    gen_next(&mut u, 15);
    let mut next = *u.app.gen_settings();
    next.set(Field::Type, 17);
    assert!(u.app.gen_take(&mut u.engine, Some(next.gen())).is_ok());
    assert_eq!(u.app.apply(Command::GenArbRevert, &mut u.engine), Ok(true));
    assert_eq!(u.app.apply(Command::GenKey(Key::F2), &mut u.engine), Ok(true));
    assert_eq!(u.app.gen_settings().arb(), 16);
}

/// A key failure followed by a GEN page entry: the next F2 steps from the shown Type (the files may have changed while
/// the user was elsewhere).
#[test]
fn gen_type_failed_slot_ends_on_page_entry() {
    let mut u = Unit::boot();
    gen_type_row(&mut u);
    gen_next(&mut u, 16); // ARB1
    assert_eq!(u.app.apply(Command::GenKey(Key::F2), &mut u.engine), Ok(true)); // ARB2 fails
    assert_eq!(u.app.apply(Command::GenArbRevert, &mut u.engine), Ok(true));
    assert_eq!(u.app.apply(Command::Mode(Mode::Osc), &mut u.engine), Ok(true));
    assert_eq!(u.app.apply(Command::Mode(Mode::Gen), &mut u.engine), Ok(true));
    assert_eq!(u.app.apply(Command::GenKey(Key::F2), &mut u.engine), Ok(true));
    assert_eq!(u.app.gen_settings().arb(), 17, "ARB2 again (the shown ARB1 + 1), not ARB3");
}

/// A key failure followed by a drive change (a copy over USB): the next F2 steps from the shown Type and reaches the new file.
#[test]
fn gen_type_failed_slot_ends_on_a_drive_change() {
    let mut u = Unit::boot();
    gen_type_row(&mut u);
    gen_next(&mut u, 16); // ARB1
    assert_eq!(u.app.apply(Command::GenKey(Key::F2), &mut u.engine), Ok(true)); // ARB2 fails
    assert_eq!(u.app.apply(Command::GenArbRevert, &mut u.engine), Ok(true));
    u.app.drive_changed(); // ARB2.CSV was copied
    assert_eq!(u.app.apply(Command::GenKey(Key::F2), &mut u.engine), Ok(true));
    assert_eq!(u.app.gen_settings().arb(), 17, "ARB2 again, not ARB3");
    // without the change the failed slot steers (the walk past a missing file)
    let mut u = Unit::boot();
    gen_type_row(&mut u);
    gen_next(&mut u, 16);
    assert_eq!(u.app.apply(Command::GenKey(Key::F2), &mut u.engine), Ok(true));
    assert_eq!(u.app.apply(Command::GenArbRevert, &mut u.engine), Ok(true));
    assert_eq!(u.app.apply(Command::GenKey(Key::F2), &mut u.engine), Ok(true));
    assert_eq!(u.app.gen_settings().arb(), 18, "ARB3: past the missing ARB2");
}

#[cfg(feature = "debug-cmds")]
/// The generator as `SCAL GAIN` asks for it, on a unit with a stored correction in force.
fn gain_unit() -> (Unit, scope_core::selfcal::Correction) {
    use scope_core::fe::HalfMatch;
    use scope_core::gen_settings::Field;
    let mut u = Unit::boot();
    let mut stored = scope_core::selfcal::ZERO;
    stored.ends = [[[3, -2]; scope_core::fe::RANGES], [[-4, 5]; scope_core::fe::RANGES]];
    stored.halves = [HalfMatch::measured(16000, 3), HalfMatch::measured(16500, -2)];
    u.engine.correction = stored;
    u.app.gen.on = true;
    u.app.gen.set(Field::Freq, scope_core::half_gain::TONE_UHZ as i64);
    assert_eq!(u.app.gen.f_uhz(), scope_core::half_gain::TONE_UHZ);
    (u, stored)
}

#[cfg(feature = "debug-cmds")]
/// One settled update of channel `ch` whose tone bin has `amp` codes; the levels are those of a sine of 66 codes.
fn gain_feed(u: &mut Unit, ch: u8, amp: f64, ms: u32) {
    use scope_core::meas_stream::SignalLevels;
    let bin = scope_core::tone::Bin {
        re: (amp * 16384.0) as i32,
        im: 0,
        step: core::num::NonZeroU32::new(1).unwrap(),
    };
    let levels = SignalLevels {
        n: 1000,
        min: -66,
        max: 66,
        top: 66,
        base: -66,
        sum: 0,
        sq: 0,
        tone: Some(bin),
    };
    u.app.meas_last = [None; 2];
    u.app.meas_last[ch as usize] = Some(scope_core::measure::Update {
        levels,
        timing: None,
        run_mean: None,
        stats: Default::default(),
    });
    u.app.selfcal_measured(ms);
}

#[cfg(feature = "debug-cmds")]
/// Feeds a running gain measurement with the bins of the ratio `k` = other / own to its end, from `ms` on.
fn gain_run(u: &mut Unit, ch: u8, k: f64, back: &scope_core::selfcal::Correction, mut ms: u32) {
    use scope_core::fe::HalfMatch;
    let s = 66.0;
    let skew = 1.0 - k * f64::from(HalfMatch::SKEW_WORD) / 1024.0;
    let kinds = [
        (HalfMatch::Sum, s, 650),
        (HalfMatch::Probe, s * (k - 1.0).abs() / (1.0 + k), 400),
        (HalfMatch::Skew, s * skew / (1.0 + k), 400),
    ];
    for (words, amp, wait) in kinds {
        assert_eq!(
            u.engine.correction,
            scope_core::selfcal::Correction { halves: [words; 2], ..*back }
        );
        let due = ms + wait;
        for _ in 0..3 {
            gain_feed(u, ch, 1.0, due - 1); // the records before: not counted
        }
        for i in 0..8 {
            assert!(u.app.selfcal().active());
            ms = due + 100 * i;
            gain_feed(u, ch, amp, ms);
            assert_eq!(u.app.selfcal_step(&mut u.engine, ms), None);
        }
    }
    assert!(!u.app.selfcal().active());
}

#[cfg(feature = "debug-cmds")]
#[test]
fn half_gain_measures_the_ratio_and_puts_everything_back() {
    use crate::selfcal::GainAnswer;
    for (ch, k) in [(0u8, 1.018), (1, 1.020), (1, 0.985)] {
        let (mut u, stored) = gain_unit();
        let (user, gen) = (*u.app.user(), *u.app.gen);
        assert_eq!(u.app.tone_uhz(false), None);
        assert_eq!(u.app.half_gain(&mut u.engine, 1000, ch, &stored), GainAnswer::Run);
        assert_eq!(*u.app.acq_setup(), Some(scope_core::half_gain::GainRun::new(ch).setup()));
        assert_eq!(
            u.app.tone_uhz(false),
            Some(scope_core::half_gain::TONE_UHZ),
            "the measure reads bin the tone"
        );
        assert!(u.app.selfcal().run().is_none(), "no Self-cal");
        assert_eq!(
            u.app.half_gain(&mut u.engine, 1001, ch, &stored),
            GainAnswer::Run,
            "still running, not started again"
        );
        assert_eq!(u.app.half_gain(&mut u.engine, 1001, 1 - ch, &stored), GainAnswer::Busy);
        assert_eq!(
            u.app.half_probe(&mut u.engine, 1001, ch, 10, &stored),
            Err(crate::selfcal::NoStart::Busy)
        );
        assert_eq!(
            u.app.half_sweep(&mut u.engine, 1001, ch, 10, &stored),
            Err(crate::selfcal::NoStart::Busy)
        );
        gain_run(&mut u, ch, k, &stored, 1000);
        assert_eq!(
            (u.engine.correction, *u.app.acq_setup(), *u.app.user(), *u.app.gen),
            (stored, Some(user), user, gen)
        );
        assert_eq!(u.app.tone_uhz(false), None);
        let GainAnswer::Done(r) = u.app.half_gain(&mut u.engine, 9000, ch, &stored) else {
            panic!("no result")
        };
        let h = r.expect("measured");
        assert!(
            (f64::from(h.gain) * k / 16384.0 - 1.0).abs() < 2e-4
                && (f64::from(h.ratio_e5) / 1e5 - k).abs() < 2e-4,
            "{h:?} for {k}"
        );
        assert!((h.amp_mc - 66_000).abs() < 10);
        assert_eq!(
            u.app.half_gain(&mut u.engine, 9000, ch, &stored),
            GainAnswer::Run,
            "answered once, then measured again"
        );
    }
}

#[cfg(feature = "debug-cmds")]
#[test]
fn a_gain_run_measures_the_channels_with_measure_source_math() {
    use crate::selfcal::GainAnswer;
    use scope_core::user::{MEASURE_SOURCE_MATH, Setting};
    let (mut u, stored) = gain_unit();
    u.app.settings.set_math(1);
    u.app.settings.set(Setting::MeasureSource, MEASURE_SOURCE_MATH);
    assert!(u.app.runs_measure_math(), "idle: the user's Math source");
    // the end with the result
    assert_eq!(u.app.half_gain(&mut u.engine, 1000, 0, &stored), GainAnswer::Run);
    assert!(!u.app.runs_measure_math(), "the gain run reads the channel measures");
    gain_run(&mut u, 0, 1.018, &stored, 1000);
    assert!(u.app.runs_measure_math(), "after the end, before the answer is read");
    assert!(matches!(u.app.half_gain(&mut u.engine, 9000, 0, &stored), GainAnswer::Done(Ok(_))));
    assert!(u.app.runs_measure_math(), "after the answer");
    // the failure: no update within the time limit
    assert_eq!(u.app.half_gain(&mut u.engine, 20_000, 0, &stored), GainAnswer::Run);
    assert!(!u.app.runs_measure_math());
    assert_eq!(u.app.selfcal_step(&mut u.engine, 200_000), None);
    assert!(!u.app.selfcal().active());
    assert!(u.app.runs_measure_math(), "after the failure");
    assert!(matches!(
        u.app.half_gain(&mut u.engine, 200_001, 0, &stored),
        GainAnswer::Done(Err(_))
    ));
    // the abort
    assert_eq!(u.app.half_gain(&mut u.engine, 300_000, 0, &stored), GainAnswer::Run);
    assert!(!u.app.runs_measure_math());
    assert!(u.app.selfcal_cancel(&mut u.engine, &None));
    assert!(u.app.runs_measure_math(), "after the abort");
}

#[test]
#[expect(
    clippy::type_complexity,
    reason = "the tuple / closure type is the shape of one table row or callback, read once at this place; an alias used once only adds an indirection"
)]
#[cfg(feature = "debug-cmds")]
fn half_gain_refuses_a_wrong_generator_and_changes_nothing() {
    use crate::selfcal::GainAnswer;
    use scope_core::gen_settings::{Field, Kind, ModMode};
    let spoil: [(GainAnswer, fn(&mut Unit)); 8] = [
        (GainAnswer::GenOff, |u| u.app.gen.on = false),
        (GainAnswer::GenNotSine, |u| u.app.gen.set_kind(Kind::Square)),
        (GainAnswer::GenModulated, |u| u.app.gen.set_mod_mode(ModMode::Am)),
        (GainAnswer::GenFreq, |u| {
            u.app.gen.set(Field::Freq, 1_000_000_000_000);
        }),
        (GainAnswer::NoCal, |u| u.engine.master = false),
        (GainAnswer::Busy, |u| {
            let _ = u.app.apply(Command::Autoset { ms: 0 }, &mut u.engine);
        }),
        (GainAnswer::Busy, |u| {
            let c = u.engine.correction;
            let _ = u.app.half_probe(&mut u.engine, 0, 0, 10, &c);
        }),
        (GainAnswer::Busy, |u| assert!(u.app.selfcal_begin(&mut u.engine, 0))),
    ];
    for (want, change) in spoil {
        let (mut u, stored) = gain_unit();
        change(&mut u);
        let state = |u: &Unit| {
            (
                *u.app.acq_setup(),
                *u.app.user(),
                *u.app.gen,
                u.engine.correction,
                u.app.selfcal().active(),
            )
        };
        let before = state(&u);
        assert_eq!(u.app.half_gain(&mut u.engine, 1000, 0, &stored), want);
        assert_eq!(state(&u), before, "{want:?}");
    }
}

#[cfg(feature = "debug-cmds")]
#[test]
fn half_gain_ends_at_a_key_a_restart_a_fault_and_a_generator_change() {
    use crate::selfcal::{GainAnswer, GainStop};
    use scope_core::gen_settings::Field;
    use scope_core::half_gain::GainFail;
    let start = || {
        let (mut u, stored) = gain_unit();
        assert_eq!(u.app.half_gain(&mut u.engine, 0, 0, &stored), GainAnswer::Run);
        assert!(u.engine.correction != stored);
        (u, stored)
    };
    // the correction that was in force comes back, not the stored one (a console SCAL SET override)
    let other = Some(scope_core::selfcal::ZERO);
    let (mut u, stored) = start();
    assert!(u.app.selfcal_key_cancel(&mut u.engine, &other));
    assert_eq!(
        (u.engine.correction, *u.app.acq_setup(), u.app.selfcal().active()),
        (stored, Some(*u.app.user()), false)
    );
    let (mut u, stored) = start();
    assert!(u.app.selfcal_cancel(&mut u.engine, &other));
    assert_eq!((u.engine.correction, u.app.selfcal().active()), (stored, false));
    // the generator changes after good records: no ratio from two different signals
    let changes: [fn(&mut Unit); 3] = [
        |u| u.app.gen.on = false,
        |u| {
            u.app.gen.set(Field::Ampl, 700);
        },
        |u| {
            u.app.gen.set(Field::Freq, 5_000_000);
        },
    ];
    for change in changes {
        let (mut u, stored) = start();
        gain_feed(&mut u, 0, 66.0, 650);
        change(&mut u);
        assert_eq!(u.app.selfcal_step(&mut u.engine, 651), None);
        assert_eq!((u.engine.correction, *u.app.acq_setup()), (stored, Some(*u.app.user())));
        assert_eq!(
            u.app.half_gain(&mut u.engine, 700, 0, &stored),
            GainAnswer::Done(Err(GainStop::GenChanged))
        );
    }
    let faulty = || {
        let (mut u, stored) = start();
        gain_feed(&mut u, 0, 2.0, 650);
        assert_eq!(u.app.selfcal_step(&mut u.engine, 650), None);
        assert_eq!(u.engine.correction, stored);
        (u, stored)
    };
    let (mut u, stored) = faulty();
    assert_eq!(
        u.app.half_gain(&mut u.engine, 700, 1, &stored),
        GainAnswer::Run,
        "a result of the other channel is dropped"
    );
    let (mut u, stored) = faulty();
    assert_eq!(
        u.app.half_gain(&mut u.engine, 700, 0, &stored),
        GainAnswer::Done(Err(GainStop::Signal(GainFail::NoSignal)))
    );
}

/// A gain measurement whose measure updates stop ends like a Self-cal step without data, not
/// never: as no signal, with the correction in force before it and the user's acquisition back.
#[cfg(feature = "debug-cmds")]
#[test]
fn half_gain_without_any_update_ends_as_no_signal() {
    use crate::selfcal::{GainAnswer, GainStop};
    use scope_core::half_gain::GainFail;
    let (mut u, stored) = gain_unit();
    assert_eq!(u.app.half_gain(&mut u.engine, 0, 0, &stored), GainAnswer::Run);
    assert!(u.engine.correction != stored);
    assert_eq!(u.app.selfcal_step(&mut u.engine, 1000), None, "still inside the wait");
    assert_eq!(u.app.half_gain(&mut u.engine, 1000, 0, &stored), GainAnswer::Run);
    // the wait is bounded by the update period of the step: 600 s are far over it
    assert_eq!(u.app.selfcal_step(&mut u.engine, 600_000), None);
    assert_eq!((u.engine.correction, *u.app.acq_setup()), (stored, Some(*u.app.user())));
    assert!(!u.app.selfcal().active());
    assert_eq!(
        u.app.half_gain(&mut u.engine, 600_001, 0, &stored),
        GainAnswer::Done(Err(GainStop::Signal(GainFail::NoSignal)))
    );
}

/// The bound is per kind of record and starts again with the next kind, so a run that gets its
/// updates is not cut: 18 updates 1 s apart (over the bound of the first kind, 8 x 2 x 650 ms)
/// are still a running measurement.
#[cfg(feature = "debug-cmds")]
#[test]
fn half_gain_with_updates_is_not_given_up() {
    use crate::selfcal::GainAnswer;
    let (mut u, stored) = gain_unit();
    assert_eq!(u.app.half_gain(&mut u.engine, 0, 0, &stored), GainAnswer::Run);
    let mut ms = 650;
    for _ in 0..18 {
        gain_feed(&mut u, 0, 66.0, ms);
        assert_eq!(u.app.selfcal_step(&mut u.engine, ms), None);
        ms += 1000;
        assert_eq!(u.app.half_gain(&mut u.engine, ms, 0, &stored), GainAnswer::Run, "at {ms} ms");
    }
}

/// `*RST` with Invert On: the Setup and the menu's Invert choice both end Off, so the next menu apply changes nothing.
#[test]
fn reset_clears_invert_in_the_menu_choices() {
    let mut u = Unit::boot();
    u.app.settings.set_invert(0, true);
    u.app.user.ch[0].invert = true;
    u.scpi("*RST");
    assert!(!u.app.user.ch[0].invert);
    assert_eq!((u.app.settings.invert(0), u.app.settings.invert(1)), (0, 0));
    assert_eq!(
        u.app.settings.acq_choices().runtime.invert,
        [u.app.user.ch[0].invert, u.app.user.ch[1].invert]
    );
}

/// A recall of a stored Setup with Invert Off while Invert is On: the menu choice ends Off with the Setup.
#[test]
fn recall_clears_invert_in_the_menu_choices() {
    let mut u = Unit::boot();
    u.app.settings.set_invert(1, true);
    let mut s = *u.app.user;
    s.ch[1].invert = false;
    let _ = u.app.apply(Command::Recall(s), &mut u.engine);
    assert_eq!(u.app.settings.acq_choices().runtime.invert, [false, false]);
}

/// A record the parser accepts with every calibration word the same in all ranges (the parser refuses a zeroed record):
/// offset DAC 15000 .. 14000, ADC gain 1000, the rest 0.
fn plain_cal() -> Cal {
    let mut r = [0u8; 0x900];
    for cell in 0..32 {
        for (base, v) in [(0x3EA, 15_000u16), (0x42A, 14_000), (0x46A, 1000)] {
            r[base + 2 * cell..base + 2 * cell + 2].copy_from_slice(&v.to_le_bytes());
        }
    }
    Cal::parse(&r).unwrap()
}

mod scope_key;
mod scpi_garbage;

/// Every part of the stored state (user Setup, menu choices, generator) marks its change once.
/// The levels saved with a calibration that reaches beyond the built-in limit come back whole.
#[test]
fn saved_generator_levels_are_restored_within_the_calibration() {
    let band = |lo_mv, lo_gain, hi_mv| scope_core::gen::Band {
        word: 1,
        lo_mv,
        lo_gain,
        hi_mv,
        hi_gain: 40_000,
    };
    let (low, top) = (band(20, 1000, 500), band(501, 3000, 8000));
    let cal = scope_core::gen::GenCal {
        bands: [low, top, low, low, low],
        n_bands: 2,
        flat_mode: 1,
        flat: [0; 7],
        line: [-1000, 8000, 1000, 5000],
    };
    let mut set = scope_core::gen_settings::GenSettings::new();
    set.set_cal(&cal);
    set.set_high_z(true);
    set.set(scope_core::gen_settings::Field::Ampl, 7000);
    let mut app = App::new(Setup::default(), UserSettings::new());
    assert!(app.restore_gen(&set.saved_bytes(), Some(&cal)));
    assert_eq!(app.gen_settings().get(scope_core::gen_settings::Field::Ampl), 7000);
}

#[test]
fn a_changed_part_of_the_stored_state_is_marked_once() {
    let mut app = App::new(Setup::default(), UserSettings::new());
    assert!(app.take_saved_change(), "the start");
    assert_eq!((app.saved_state().setup, app.take_saved_change()), (*app.user(), false));
    app.user.h_pos_ps += 1;
    assert!(app.take_saved_change());
    app.advance_file_number();
    assert!(app.take_saved_change());
    let saved = app.gen_settings().saved_bytes();
    assert!(app.restore_gen(&saved, None) && app.take_saved_change());
    assert!(!app.take_saved_change());
    // an edit of the generator settings marks it once, too
    app.gen.set(scope_core::gen_settings::Field::Ampl, 7000);
    assert!(app.take_saved_change());
    assert!(!app.take_saved_change(), "once");
}

/// The fw start builds the App of the defaults in its slot and loads the saved record into it
/// (`App::fresh`, `App::load_boot`; fw pass::boot new_app). It is the App the old start built:
/// the choices loaded apart (`load_settings`), then `App::new(setup, choices)`.
/// A record that differs from the defaults in the Setup (time base, trigger level), the choices
/// (trigger mode, probe, Ch2 switch) and the measures; the defaults record. It fails when
/// `load_boot` skips the load of the choices, the Setup, the menu-derived Setup fields (`put_choices`) or the armed sweep.
#[test]
fn start_in_place_is_the_app_of_choices_loaded_apart() {
    use scope_core::acq::Sweep;
    use ui::menu::Setting;

    let plain = crate::command::SavedState {
        setup: Setup::default(),
        menu: UserSettings::new().values(),
        measures: UserSettings::new().measures(),
    };
    let mut changed = plain;
    changed.setup.sweep = Sweep::Normal;
    // Single (scope-core user/values.rs MODE_SINGLE)
    changed.menu[Setting::TriggerMode as usize] = 2;
    changed.setup.tb = 9;
    changed.setup.trig_level_px = -17;
    changed.menu[Setting::Ch1Probe as usize] = 1;
    changed.menu[Setting::Ch2Switch as usize] = 1;
    changed.measures = 0b1_0101;
    assert_ne!(changed.setup, plain.setup);
    for st in [plain, changed] {
        let sync = |_: &UserSettings| ui::refs::RefMenuWrite { display: 0 };
        let mut choices = UserSettings::new();
        load_settings(&mut choices, &st, sync);
        // what the old start made of them: the Setup with its menu-derived fields, its sweep armed
        let mut want_user = st.setup;
        scope_core::user::put_choices(&mut want_user, &choices.acq_choices());
        let apart = App::new(st.setup, choices);
        assert_eq!((*apart.user, apart.armed_sweep), (want_user, want_user.sweep));

        let mut app = App::fresh();
        app.load_boot(&st, sync);

        assert_eq!(*app.settings, *apart.settings, "choices");
        assert_eq!(*app.user, *apart.user, "user Setup");
        assert_eq!(app.armed_sweep, apart.armed_sweep, "armed sweep");
        assert_eq!(app.saved_state(), apart.saved_state(), "the record it would save");
        assert_eq!((*app.user, app.armed_sweep), (want_user, want_user.sweep), "from the choices");
        assert_eq!(*app.settings, choices, "the choices loaded apart");
        assert_eq!(*app.gen, *apart.gen, "generator settings");
        assert_eq!(
            (app.acq_setup, app.meas_last, app.mode),
            (apart.acq_setup, apart.meas_last, apart.mode)
        );
        assert_eq!(app.arb_prev, apart.arb_prev);
        assert_eq!(app.centre, apart.centre);
        let (mut app, mut apart) = (app, apart);
        assert_eq!(
            (app.take_saved_change(), apart.take_saved_change()),
            (true, true),
            "both start as a change to save"
        );
    }
}

/// Two mode changes before the fw's DMM service takes the request cancel: the link never moved
/// (a Leave over an Enter would reach a link not entered; an Enter over a Leave one not left).
#[test]
fn two_mode_changes_before_the_dmm_service_cancel_its_request() {
    let mut u = Unit::boot();
    assert_eq!(u.app.apply(Command::Mode(Mode::Dmm), &mut u.engine), Ok(true));
    assert_eq!(u.app.take_dmm_request(), Some(DmmRequest::Enter));
    for (first, second) in [(Mode::Gen, Mode::Dmm), (Mode::Osc, Mode::Dmm)] {
        let _ = u.app.apply(Command::Mode(first), &mut u.engine);
        let _ = u.app.apply(Command::Mode(second), &mut u.engine);
        assert_eq!(u.app.take_dmm_request(), None, "{first:?} then {second:?} from DMM");
    }
    let _ = u.app.apply(Command::Mode(Mode::Osc), &mut u.engine);
    assert_eq!(u.app.take_dmm_request(), Some(DmmRequest::Leave));
    let _ = u.app.apply(Command::Mode(Mode::Dmm), &mut u.engine);
    let _ = u.app.apply(Command::Mode(Mode::Gen), &mut u.engine);
    assert_eq!(u.app.take_dmm_request(), None, "Osc, DMM, Gen: the link never moved");
}

/// Console ACQ with a Setup that carries other Segments / Invert than the choices: the next menu
/// apply keeps them.
#[test]
fn acquire_sequence_makes_its_segments_and_invert_the_menu_choices() {
    let mut u = Unit::boot();
    let mut s = *u.app.user();
    s.ch[0].invert = true;
    assert!(u.app.start(Start::Acquire(s), &mut u.engine));
    u.app.menu_apply(&u.engine, NO_MEANS);
    assert!(u.app.user().ch[0].invert, "the choice followed the Setup");
}

/// One SCPI message the way the fw runs it: parsed, then its ops applied.
fn scpi_applied(u: &mut Unit, msg: &[u8]) -> crate::scpi_link::Applied {
    let facts = u.sync();
    let mut out = Sink::new();
    let run = u
        .scpi
        .execute(Transport::Usbtmc, &mut Remote::new(&mut u.i, &u.app, &facts), msg, &mut out)
        .unwrap();
    assert_eq!(run, Run::Complete);
    crate::scpi_link::apply_ops(
        &mut u.app,
        &mut u.engine,
        &mut u.i,
        |_| ui::refs::RefMenuWrite { display: 1 },
        1000,
    )
}

/// `:Selfcorrec;:MODe DMM` in one message: the tree takes the Self-cal in scope mode, the mode
/// leaves it before the fw starts it; the tree refuses a Self-cal in DMM mode (-221).
#[test]
fn a_selfcal_asked_before_a_mode_change_of_the_message_is_not_started() {
    let mut u = Unit::boot();
    assert!(scpi_applied(&mut u, b":Selfcorrec").selfcal, "scope mode: started");
    assert!(!scpi_applied(&mut u, b":Selfcorrec;:MODe DMM").selfcal);
    assert_eq!(u.app.mode(), Mode::Dmm);
}

/// A running frequency sweep: the halves probe is refused like the gain measurement (it would
/// restart the acquisition with its own Setup and correction under the sweep).
#[cfg(feature = "debug-cmds")]
#[test]
fn a_halves_probe_is_refused_while_a_frequency_sweep_runs() {
    let mut u = Unit::boot();
    u.app.gen.on = true;
    u.app.bode.start((100, 1000), 0, &*u.app.gen);
    assert!(u.app.bode.active());
    let before = (*u.app.acq_setup(), u.engine.correction);
    let c = u.engine.correction;
    assert_eq!(u.app.half_probe(&mut u.engine, 0, 0, 10, &c), Err(crate::selfcal::NoStart::Busy));
    assert_eq!((*u.app.acq_setup(), u.engine.correction), before);
}
