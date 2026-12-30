//! The bench of the SCPI tree tests: an engine, an `Instrument` and the App the handlers read; the
//! ops of a message fold into the App after it (`scpi_link::apply_ops`), their kinds as `change`
//! bits.
extern crate std;
use std::string::String;
use std::vec::Vec;

use crate::command::{App, Command};
use crate::command_tests::Engine;
use crate::scpi_tree::{Facts, Instrument, Need, Op, Remote, ScreenRead, TREE};
use scope_core::setup::Setup;
use scpi::test_support::Sink;
use scpi::{Run, Scpi, Transport};
use ui::menu::Setting;

/// Kinds of pending `Op`s as bits (`change_bit`; `Bench::take_changes`, a digest of a message).
pub(super) mod change {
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
    /// `dmm` changed (hold, range goal, note, its queued chip plan) (fw:
    /// `dmm::Session::remote_apply`).
    pub const DMM: u16 = 1 << 7;
    /// A manual burst trigger (fw: one gen_mode[3] toggle; scpi_link `Applied::gen_trigs`).
    pub const GEN_TRIG: u16 = 1 << 8;
    /// A segment of the held segmented record is selected (`:ACQuire:SEGMents:INDex`; fw:
    /// playback).
    pub const SEGMENT: u16 = 1 << 9;
    /// The Measure > Decode options change (`:DECode:TYPE` / `:BAUD` / `:INPut`; fw:
    /// `Command::SetDecode`).
    pub const DECODE: u16 = 1 << 10;
    /// The measurement types change (`:MEASurement:ITEMs`; fw: `Command::ChooseMeasures`).
    pub const MEASURES: u16 = 1 << 11;
    /// The FFT view changes (`*RST`; fw: `App::apply_fft_view`).
    pub const FFT: u16 = 1 << 12;
}

/// The `change` bit of an op.
fn change_bit(op: &Op) -> u16 {
    match op {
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
        Op::Measures => change::MEASURES,
        Op::Fft => change::FFT,
    }
}

pub(super) struct Bench {
    pub(super) engine: Scpi<Instrument>,
    pub(super) i: Instrument,
    /// The App the handlers read (the fw's model; a message's ops fold into it after the message,
    /// `fold`).
    pub(super) app: App,
    /// The engine ports (with their bus) `Command::MenuValues` runs on (it writes no register).
    pub(super) ports: Engine,
    /// The fw facts of the next message (fw remote_facts).
    pub(super) facts: Facts<'static>,
    /// The change bits of the ops folded since the last `take_changes`.
    pub(super) changes: u16,
    /// What the fake fw read-out ends with when a CHn? query suspends.
    pub(super) fake: ScreenRead<'static>,
    /// The codes the fake fw pops for channel `ch` (0/1) when `fake` is `Ready` (the fw pops them
    /// at poll time).
    pub(super) fake_codes: fn(usize) -> Vec<i8>,
    pub(super) suspensions: u32,
    /// The job the fake fw holds once the table moved for a suspended `:DECode:DATA?` (fw:
    /// the job re-decoded the page).
    pub(super) fake_decode: Option<&'static scope_core::decode::job::DecodeJob>,
    /// The page a suspended `:DECode:DATA?` moved the event list's table to.
    pub(super) table_page: Option<u8>,
    /// Manual burst triggers folded (fw: gen_mode[3] toggles).
    pub(super) trigs: u32,
    /// The segments the message selected (`Op::Segment`; fw: Command::SelectSegment).
    pub(super) segs: Vec<u8>,
}

impl Bench {
    pub(super) fn new() -> Self {
        let mut app = App::new(Setup::default(), ui::menu::UserSettings::new());
        *app.user = Setup::default();
        app.acq_setup = Some(Setup::default()); // an acquisition runs (fw: FPGA up)
        Bench {
            engine: Scpi::new(&TREE),
            i: Instrument::new("v1", scope_core::model::Model::of_tag("HDS272SE_1"), "0001"),
            app,
            ports: Engine::default_for_fft_test(),
            facts: Facts::new(),
            changes: 0,
            fake: ScreenRead::NoRecord,
            fake_codes: |_| Vec::new(),
            suspensions: 0,
            fake_decode: None,
            table_page: None,
            trigs: 0,
            segs: Vec::new(),
        }
    }

    /// The message's ops into the App as plain state (no bus: menu values, user Setup, generator,
    /// mode; Run/Stop into the fw fact `stopped`), their bits kept for `take_changes`.
    pub(super) fn fold(&mut self) {
        self.changes |= if core::mem::take(&mut self.i.dmm_changed) { change::DMM } else { 0 };
        let p = self.i.pending().clone();
        for &op in p.ops() {
            self.changes |= change_bit(&op);
            match op {
                Op::Menu => {
                    let _ = self.app.apply(Command::MenuValues(p.menu()), &mut self.ports);
                }
                // a SetUser restarts a running acquisition: the next message's shown Setup
                Op::User => {
                    *self.app.user = *p.user();
                    if self.app.acq_setup.is_some() {
                        self.app.acq_setup = Some(*p.user());
                    }
                }
                Op::Fft => self.facts.fft = *p.fft(),
                Op::Gen => *self.app.gen = *p.gen(),
                Op::Mode(m) => self.app.mode = m,
                Op::RunStop(stop) => self.facts.stopped = stop,
                Op::GenTrig => self.trigs += 1,
                Op::Segment(k) => self.segs.push(k),
                Op::Decode => {
                    let _ = self.app.apply(Command::SetDecode(p.decode()), &mut self.ports);
                }
                _ => {}
            }
        }
        self.i.clear_pending();
    }

    pub(super) fn take_changes(&mut self) -> u16 {
        core::mem::take(&mut self.changes)
    }

    /// A menu value of the App (the fw's model) set directly.
    pub(super) fn set_menu(&mut self, s: Setting, v: u8) {
        let mut values = self.app.settings.values();
        values[s as usize] = v;
        let _ = self.app.apply(Command::MenuValues(&values), &mut self.ports);
    }

    /// One program message; the reply without the final '\n'.
    pub(super) fn run(&mut self, msg: &str) -> String {
        let mut out = Sink::new();
        self.exec(msg, &mut out);
        let s = String::from_utf8(out.0).unwrap();
        s.strip_suffix('\n').unwrap_or(&s).into()
    }

    /// Next error queue entry ("0,..." = none).
    pub(super) fn err(&mut self) -> String {
        self.run(":SYST:ERR?")
    }

    pub(super) fn no_error(&mut self) {
        let e = self.err();
        assert!(e.starts_with("0,"), "{}", e);
    }
}

impl Bench {
    pub(super) fn bytes(&mut self, msg: &str) -> Vec<u8> {
        let mut out = Sink::new();
        self.exec(msg, &mut out);
        out.0
    }
    /// One message the way the fw runs it: each suspension ends (the page decoded, the part of the
    /// reply left, a CHn? record = `fake`), then the message resumes. Returns the parts that left;
    /// `out` keeps the rest.
    pub(super) fn exec(&mut self, msg: &str, out: &mut Sink) -> Vec<Vec<u8>> {
        let mut parts = Vec::new();
        let mut r = self
            .engine
            .execute(
                Transport::Usbtmc,
                &mut Remote::new(&mut self.i, &self.app, &self.facts),
                msg.as_bytes(),
                &mut *out,
            )
            .unwrap();
        // a row of 32 B or more in a small buffer: at most one row per round, 64 rows per page
        for _ in 0..200 {
            // the fw applies the ops after every execute and resume (scpi_after)
            self.fold();
            if r == Run::Complete {
                return parts;
            }
            let need = self.i.suspended.start(0).expect("a suspension names what it waits for");
            let Need::Record { ch } = need else {
                match need {
                    Need::Record { .. } => unreachable!(),
                    // fw pass_wait_start: the table moves; the job re-decodes
                    Need::Page { page, list } => {
                        self.suspensions += 1;
                        self.table_page = list.then_some(page);
                        if let Some(j) = self.fake_decode.take() {
                            self.facts.decode = j;
                        }
                    }
                    // the pass that writes the stop (fw take_run.rs `finish_stop`)
                    Need::Stop => {
                        self.suspensions += 1;
                        self.facts.stopping = false;
                    }
                    // the partial reply leaves (USBTMC transfer without EOM / CDC queue drained)
                    Need::Room { .. } => {
                        assert!(!out.0.is_empty() && out.0.len() <= out.1);
                        parts.push(core::mem::take(&mut out.0));
                    }
                }
                let held = match need {
                    Need::Page { page, .. } => self.facts.decode.remote_page(Some(page)).is_some(),
                    _ => true,
                };
                assert!(self.i.suspended.poll(scope_core::acq::READY_MAX_MS, held));
                r = self
                    .engine
                    .resume(
                        &mut Remote::resumed(&mut self.i, &self.app, &self.facts, ScreenRead::Idle),
                        msg.as_bytes(),
                        &mut *out,
                    )
                    .unwrap();
                continue;
            };
            self.suspensions += 1;
            let codes = (self.fake_codes)(ch.index());
            let read = if matches!(self.fake, ScreenRead::Ready(_)) {
                ScreenRead::Ready(&codes)
            } else {
                self.fake
            };
            r = self
                .engine
                .resume(
                    &mut Remote::resumed(&mut self.i, &self.app, &self.facts, read),
                    msg.as_bytes(),
                    &mut *out,
                )
                .unwrap();
        }
        panic!("{msg}: still suspended");
    }
    pub(super) fn head(&mut self) -> String {
        let r = self.bytes(":DATa:WAVe:SCReen:HEAD?");
        assert_eq!(
            u32::from_le_bytes(r[..4].try_into().unwrap()) as usize,
            r.len() - 4,
            "length prefix"
        );
        String::from_utf8(r[4..].to_vec()).unwrap()
    }
}

impl Bench {
    /// The ops one message queues (not folded), as change bits in message order.
    pub(super) fn ops(&mut self, msg: &str) -> Vec<u16> {
        let mut out = Sink::new();
        let r = self
            .engine
            .execute(
                Transport::Usbtmc,
                &mut Remote::new(&mut self.i, &self.app, &self.facts),
                msg.as_bytes(),
                &mut out,
            )
            .unwrap();
        assert_eq!(r, Run::Complete);
        let ops = self.i.pending().ops().iter().map(change_bit).collect();
        self.i.clear_pending();
        ops
    }
}
