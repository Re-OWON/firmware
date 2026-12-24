//! The answers of `Plan` along whole runs, as one number per family of plans: every step, what an
//! abort at that step leaves, the READY deadline question and the answers past the end. The numbers
//! do not depend on how the plan keeps its position.
use super::tests::{every_plan, ready_setters};
use super::*;
use crate::acq::Sweep;

/// FNV-1a over 32-bit words, with the plans and steps that went into it.
#[derive(Debug, PartialEq, Eq)]
struct Digest {
    plans: u32,
    steps: u32,
    hash: u64,
}

impl Digest {
    const fn new() -> Digest {
        Digest { plans: 0, steps: 0, hash: 0xcbf2_9ce4_8422_2325 }
    }

    fn word(&mut self, w: u32) {
        for b in w.to_le_bytes() {
            self.hash = (self.hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
    }

    fn step(&mut self, step: Step) {
        let purpose = |p| match p {
            Purpose::Display => 0,
            Purpose::Measure => 1,
            Purpose::Fft => 2,
            Purpose::Decode => 3,
        };
        let lane = |l: Lane| match l {
            Lane::Ch1 => 1,
            Lane::Ch2 => 2,
            Lane::Math => 3,
            Lane::DecodePairs => 4,
        };
        let words = match step {
            Step::Take { purpose: p, window: w, read, rewindow } => {
                let mode = match w.mode {
                    Mode::Pass => 0,
                    Mode::Zip(n) => 0x1_0000 + u32::from(n),
                    Mode::Interp(n) => 0x2_0000 + u32::from(n),
                };
                let flags = u32::from(read) << 1 | u32::from(rewindow);
                [1, purpose(p), flags, mode, w.win_start as u32, u32::from(w.win_len)]
            }
            Step::WaitReady => [2, 0, 0, 0, 0, 0],
            Step::Pop { purpose: p, lanes, first, count, read } => {
                let [a, b] = lanes.map(|l| l.map_or(0, lane));
                [3, purpose(p), a << 8 | b, first, u32::from(count), u32::from(read)]
            }
            Step::Replay { lane: l, first, count } => {
                [4, lane(l), u32::from(first), u32::from(count), 0, 0]
            }
            Step::Compute { read, step } => [5, u32::from(read), u32::from(step), 0, 0, 0],
            Step::Release => [6, 0, 0, 0, 0, 0],
            Step::Done => [7, 0, 0, 0, 0, 0],
        };
        words.into_iter().for_each(|w| self.word(w));
    }

    /// The answers of `p` at its present step, and those of a copy that is aborted here.
    fn answers(&mut self, p: &Plan) {
        self.step(p.current());
        self.word(u32::from(p.ready_timeout_waits(Sweep::Normal)));
        self.word(u32::from(p.ready_timeout_waits(Sweep::Auto)));
        let mut aborted = *p;
        aborted.abort();
        for _ in 0..3 {
            self.step(aborted.current());
            self.word(u32::from(aborted.ready_timeout_waits(Sweep::Normal)));
            aborted.done();
        }
    }

    /// One run from the first step to two calls past its end; `at_ready` runs at every WaitReady
    /// (the plan takes the first call only), `first_take` is asked after it.
    fn run(&mut self, mut p: Plan, at_ready: impl Fn(&mut Plan)) {
        self.plans += 1;
        self.step(p.first_take());
        while p.current() != Step::Done {
            if p.current() == Step::WaitReady {
                at_ready(&mut p);
                self.step(p.first_take());
            }
            self.answers(&p);
            p.done();
            self.steps += 1;
            assert!(self.steps < 10_000_000, "no Done");
        }
        for _ in 0..2 {
            self.answers(&p);
            p.done();
        }
        self.step(p.first_take());
    }

    /// Every plan of `every_plan` changed by `change`, with each written part a run can have.
    fn family(change: impl Fn(Config) -> Config, display: Option<Window>) -> Digest {
        let mut d = Digest::new();
        for c in every_plan().into_iter().map(change) {
            let Ok(mut p) = Plan::new(c) else { continue };
            if let Some(read) = display {
                p.set_display_read(read);
            }
            for (_, set) in ready_setters() {
                d.run(p, set);
            }
            // a full ring: only the last sample is missing (`Plan::one_short`)
            d.run(p, |p| p.set_valid(0, c.depth - 1));
        }
        d
    }
}

/// A plan with the count of its `done` steps, for the reference walk over the fresh list.
pub(super) struct Walked {
    plan: Plan,
    pub(super) pos: u32,
}

impl core::ops::Deref for Walked {
    type Target = Plan;
    fn deref(&self) -> &Plan {
        &self.plan
    }
}

impl core::ops::DerefMut for Walked {
    fn deref_mut(&mut self) -> &mut Plan {
        &mut self.plan
    }
}

impl Walked {
    pub(super) fn new(plan: Plan) -> Walked {
        Walked { plan, pos: 0 }
    }

    pub(super) fn done(&mut self) {
        self.pos += u32::from(!self.aborted && self.current() != Step::Done);
        self.plan.done();
    }

    /// Step `pos` of the list `takes`, found from its first entry on.
    pub(super) fn step_in(&self, takes: &[(Purpose, Read)], mut pos: u32) -> Step {
        let mut p = self.plan;
        p.list[..takes.len()].copy_from_slice(takes);
        p.list_len = takes.len() as u8;
        for entry in 0..takes.len() as u8 {
            p.enter(entry);
            let steps = u32::from(p.cursor.steps);
            if pos < steps {
                p.cursor.at = pos as u16;
                return p.step();
            }
            pos -= steps;
        }
        Step::Done
    }
}

fn check(name: &str, got: Digest, plans: u32, steps: u32, hash: u64) {
    assert_eq!(got, Digest { plans, steps, hash }, "{name}: {got:x?}");
}

#[test]
fn runs_of_plain_plans_are_unchanged() {
    check("plain", Digest::family(|c| c, None), 1536, 53592, 0xe265_86c4_d01b_e701);
}

#[test]
fn runs_with_a_decode_read_are_unchanged() {
    let with = |decode| Digest::family(move |c| Config { decode: Some(decode), ..c }, None);
    let held = DecodeTake { first: 0, len: 65536, lane: Lane::Ch1, live: false };
    let live = DecodeTake { first: 10, len: 9000, lane: Lane::DecodePairs, live: true };
    check("held", with(held), 1536, 86208, 0x9163_20b9_e471_03f9);
    check("live", with(live), 1536, 59016, 0x6559_a9da_aa35_1c71);
}

#[test]
fn runs_that_measure_one_due_lane_are_unchanged() {
    let aged = |age| Digest::family(move |c| Config { meas_age: Some(age), ..c }, None);
    check("lane 2 due", aged([100, 600]), 1536, 43128, 0xb925_fcd2_f29e_6cfd);
    check("none due", aged([100, 100]), 1536, 32392, 0xbebf_c848_d8ed_0dbd);
}

/// Math measured and transformed, its display read longer than the window and in pieces, with a
/// decode read.
#[test]
fn runs_with_math_are_unchanged() {
    let math = |c: Config| {
        let both = c.ch_on == [true, true];
        Config {
            measure_math: both,
            fft: c.fft.map(|f| if both { FftTake { source: FftSource::Math, ..f } } else { f }),
            decode: Some(DecodeTake { first: 3000, len: 2000, lane: Lane::Ch2, live: true }),
            ..c
        }
    };
    let read = Window { mode: Mode::Pass, win_start: 3500 - 256, win_len: 4800 + 256 };
    check("math", Digest::family(math, Some(read)), 1536, 59264, 0xd18e_1c9d_d001_47d9);
}

/// The written part may also come before the first take; a run copied at any step goes on by
/// itself.
#[test]
fn an_early_written_part_and_a_copied_run_give_the_same_steps() {
    for c in every_plan() {
        for (name, set) in ready_setters() {
            let mut early = Plan::new(c).unwrap();
            set(&mut early);
            let mut late = Plan::new(c).unwrap();
            late.done();
            set(&mut late);
            early.done();
            while late.current() != Step::Done {
                assert_eq!(early.current(), late.current(), "{name} {c:?}");
                let mut ahead = late;
                ahead.done();
                ahead.done();
                early.done();
                late.done();
            }
            assert_eq!(early.current(), Step::Done, "{name} {c:?}");
        }
    }
}

/// Without a channel the plan is at its end from the start.
#[test]
fn a_plan_without_a_channel_is_done_at_once() {
    let mut p = Plan::new(Config { ch_on: [false; 2], fft: None, ..every_plan()[0] }).unwrap();
    for _ in 0..3 {
        assert_eq!((p.first_take(), p.current()), (Step::Done, Step::Done));
        assert!(!p.ready_timeout_waits(Sweep::Normal));
        p.done();
    }
    p.abort();
    assert_eq!(p.current(), Step::Done);
}

/// The display read is chosen before the first step: a call in the run leaves the run as it is.
#[test]
fn a_late_display_read_is_ignored() {
    let read = Window { mode: Mode::Pass, win_start: 3500 - 256, win_len: 4800 + 256 };
    for c in every_plan() {
        let (mut plain, mut late) = (Plan::new(c).unwrap(), Plan::new(c).unwrap());
        while plain.current() != Step::Done {
            plain.done();
            late.done();
            late.set_display_read(read);
            assert_eq!((late.first_take(), late.current()), (plain.first_take(), plain.current()));
        }
    }
}
