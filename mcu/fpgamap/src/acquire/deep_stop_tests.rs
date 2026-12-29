//! RUN/STOP on a running deep record, on a model of the recorder's one ring
//! (docs/developer/47-record-contract.md: slot manager, stop rule of a deep record).
extern crate std;
use super::*;
use fpga_model::{Behaviour, RegFile, Written};
use scope_core::acq::{Depth, Sweep};
use scope_core::timebase::Tb;

const RECORD: u32 = 32768;
const TRIGGER: u32 = RECORD / 2;

/// One ring: no record starts while the host owns it or a stop is requested; a stop request ends
/// the record in flight with what was written and leaves a finished one alone.
#[derive(Default)]
struct DeepRing {
    /// Elements of the record in flight.
    flight: Option<u32>,
    /// Elements of the finished record in the ring.
    finished: Option<u32>,
    single: bool,
    hold: bool,
    stop: bool,
    want: bool,
}

impl DeepRing {
    fn owned(&self) -> bool {
        self.want && self.finished.is_some()
    }

    /// `n` elements arrive; at the end of a record the host's waiting take gets it.
    fn run(&mut self, n: u32) {
        if self.stop || self.hold || self.owned() {
            return;
        }
        let written = self.flight.unwrap_or(0) + n;
        self.finished = None;
        self.flight = (written < RECORD).then_some(written);
        if self.flight.is_none() {
            self.finished = Some(RECORD);
            self.hold = self.single;
        }
    }

    /// The whole record with its trigger is held.
    fn holds_whole(&self) -> bool {
        self.stop && self.flight.is_none() && self.finished == Some(RECORD)
    }
}

impl Behaviour for DeepRing {
    fn write(&mut self, reg: u8, value: u16, _: &Written) {
        use regs::addr;
        if reg == addr::STOP_REQ {
            self.stop = value != 0;
            if self.stop {
                self.finished = self.flight.take().or(self.finished);
            }
        } else if reg == addr::CMD_TAKE {
            self.want = true;
        } else if [addr::CMD_RELEASE, addr::CMD_RUN_HOLD, addr::CMD_ARM].contains(&reg) {
            self.want = false;
            if reg == addr::CMD_ARM {
                (self.flight, self.hold) = (None, false);
            }
        }
    }

    fn read(&mut self, reg: u8, _: &Written) -> Option<u16> {
        let bit = |on: bool, mask: u16| if on { mask } else { 0 };
        (reg == regs::addr::STATUS).then(|| {
            bit((self.stop || self.hold) && self.flight.is_none(), regs::status::STOPPED)
                | bit(self.owned(), regs::status::TAKE_READY)
        })
    }
}

fn deep() -> Setup {
    let mut s = Setup { depth: Depth::K32, tb: Tb::Ms2, ..Setup::default() };
    (s.ch[0].on, s.ch[1].on) = (true, true);
    assert!(scope_core::setup::stop_waits(&s));
    s
}

/// A record is `written` elements long at the key; the take loop's take waits for it.
fn pressed(s: &Setup, written: u32) -> (Acquire, RegFile<DeepRing>) {
    let mut bus =
        RegFile::with(DeepRing { single: s.sweep == Sweep::Single, ..DeepRing::default() });
    bus.strobe(regs::CMD_TAKE);
    bus.rows.run(written);
    let mut a = Acquire::new();
    a.run_stop(&mut bus, s);
    (a, bus)
}

/// The passes after the key: the record grows by `n` in each ms, until the stop is written.
fn pass_until_stopped(a: &mut Acquire, bus: &mut RegFile<DeepRing>, s: &Setup, n: u32) -> u16 {
    for ms in 0..2 * u32::from(STOP_WAIT_MS) {
        a.finish_stop(bus, s, false, 1000 + ms);
        let ready = bus.read_row(regs::STATUS) & regs::status::TAKE_READY != 0;
        a.finish_stop(bus, s, ready, 1000 + ms);
        if a.is_stopped() {
            return ms as u16;
        }
        bus.rows.run(n);
    }
    panic!("RUN/STOP never stopped the record");
}

/// The held record of a long depth lost its trigger or its end: part of the picture was empty.
#[test]
fn run_stop_holds_the_whole_deep_record() {
    let s = deep();
    for written in [1, TRIGGER - 1, TRIGGER + 1, RECORD - 1] {
        let (mut a, mut bus) = pressed(&s, written);
        pass_until_stopped(&mut a, &mut bus, &s, 1000);
        assert!(bus.rows.holds_whole(), "cut at {:?} of {RECORD}", bus.rows.finished);
        assert!(a.held(&mut bus, &s));
    }
}

/// No record finishes (Normal without a trigger): the key stops the scope all the same.
#[test]
fn run_stop_without_a_finished_record_stops_after_the_limit() {
    let s = deep();
    let (mut a, mut bus) = pressed(&s, 100);
    assert_eq!(pass_until_stopped(&mut a, &mut bus, &s, 0), STOP_WAIT_MS);
    assert!(a.held(&mut bus, &s) && bus.rows.finished == Some(100));
}

/// The key again in the wait: the scope runs on, and no later pass stops it.
#[test]
fn a_second_run_stop_takes_the_waiting_stop_back() {
    let s = deep();
    let (mut a, mut bus) = pressed(&s, 100);
    assert!(a.held_or_stopping(&mut bus, &s) && !a.is_stopped());
    a.run_stop(&mut bus, &s);
    a.finish_stop(&mut bus, &s, true, 9000);
    assert_eq!(a.run_state(), RunState::Running);
    assert!(!a.held_or_stopping(&mut bus, &s) && bus.writes_to(regs::addr::STOP_REQ) == 0);
}

/// A Single that finished in the wait is held: the key arms the next one.
#[test]
fn run_stop_re_arms_a_single_that_finished_in_the_wait() {
    let s = Setup { sweep: Sweep::Single, ..deep() };
    let (mut a, mut bus) = pressed(&s, 100);
    bus.rows.run(RECORD);
    a.run_stop(&mut bus, &s);
    assert_eq!((a.run_state(), bus.writes_to(regs::addr::CMD_ARM)), (RunState::Running, 1));
}
