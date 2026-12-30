//! The answers of `Plan` along whole runs, as one number per family of plans: every step, what an
//! abort at that step leaves, the READY deadline question and the answers past the end. The numbers
//! do not depend on how the plan keeps its position.
use super::*;
use crate::acq::Sweep;

/// FNV-1a over 32-bit words, with the plans and steps that went into it.
#[derive(Debug, PartialEq, Eq)]
struct Digest {
    plans: u32,
    steps: u32,
    hash: u64,
    /// The Pops of no points that end a decode without a written sample. They are only counted: the
    /// other steps of such a run are those of the run without a decode.
    empty_decodes: u32,
}

impl Digest {
    const fn new() -> Digest {
        Digest { plans: 0, steps: 0, hash: 0xcbf2_9ce4_8422_2325, empty_decodes: 0 }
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
                [1, purpose(p), flags, mode, w.first() as u32, u32::from(w.win_len)]
            }
            Step::WaitReady => [2, 0, 0, 0, 0, 0],
            Step::Pop { purpose: p, lanes, first, count, read } => {
                let [a, b] = lanes.map(|l| l.map_or(0, lane));
                [3, purpose(p), a << 8 | b, first, u32::from(count), u32::from(read)]
            }
            Step::Replay { lane: l, first, count } => {
                [4, lane(l), u32::from(first), u32::from(count), 0, 0]
            }
            Step::Compute { read, step } => [5, u32::from(read), step as u32, 0, 0, 0],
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
        let before = self.empty_decodes;
        while p.current() != Step::Done {
            if matches!(p.current(), Step::Pop { purpose: Purpose::Decode, count: 0, .. }) {
                // right behind the display read, for a decode whose lane is on and whose window
                // has no valid sample
                assert_eq!(p.cursor.entry, 1, "{:?}", p.current());
                assert!(p.decode_lane().is_some() && !p.decodes());
                self.empty_decodes += 1;
                p.done();
                continue;
            }
            if p.current() == Step::WaitReady {
                at_ready(&mut p);
                self.step(p.first_take());
            }
            self.answers(&p);
            p.done();
            self.steps += 1;
            assert!(self.steps < 10_000_000, "no Done");
        }
        let any_on = p.cfg.ch_on.iter().any(|&on| on);
        let empty = any_on && p.decode_lane().is_some() && !p.decodes();
        assert_eq!(self.empty_decodes - before, u32::from(empty), "{:?}", p.cfg);
        for _ in 0..2 {
            self.answers(&p);
            p.done();
        }
        self.step(p.first_take());
    }

    /// The plans of `every_plan` that `of` picks, changed by `change`, with each written part a run
    /// can have.
    fn family(of: Plans, change: impl Fn(Config) -> Config, display: Option<Window>) -> Digest {
        let mut d = Digest::new();
        for c in every_plan().into_iter().filter(|c| of.has(c)).map(change) {
            let Ok(mut p) = Plan::new(c) else { continue };
            if let Some(read) = display {
                p.set_display_read(read);
            }
            for (_, set) in ready_setters() {
                d.run(p, set);
            }
            // a full ring: only the last sample is missing (`Plan::one_short`)
            d.run(p, |p| p.set_valid(Samples::whole(c.depth - 1)));
        }
        d
    }
}

/// The plans that go into a digest.
#[derive(Clone, Copy, Debug)]
enum Plans {
    /// Without an FFT, or with one that takes its N samples.
    FullTake,
    /// With an FFT over all samples of a record shorter than N (`FftSize::samples_of`).
    ShortRecord,
}

impl Plans {
    fn has(self, c: &Config) -> bool {
        let short = c.fft.is_some_and(|f| c.depth < u32::from(f.size.n()));
        short == matches!(self, Plans::ShortRecord)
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
    pub(super) fn step_in(&self, takes: &[(ReadFor, Read)], mut pos: u32) -> Step {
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

/// (steps, hash, empty decodes) of a digest.
type Walks = (u32, u64, u32);

/// The digest of each family. The plans of a full take have a number of their own, so a change of
/// the short-record plans alone leaves it as it is.
fn check(
    name: &str,
    change: impl Fn(Config) -> Config,
    display: Option<Window>,
    [full, short]: [Walks; 2],
) {
    for (of, plans, (steps, hash, empty_decodes)) in
        [(Plans::FullTake, 1536, full), (Plans::ShortRecord, 192, short)]
    {
        let got = Digest::family(of, &change, display);
        let want = Digest { plans, steps, hash, empty_decodes };
        assert_eq!(got, want, "{name}, {of:?}: {got:x?}");
    }
}

#[test]
fn runs_of_plain_plans_are_unchanged() {
    check(
        "plain",
        |c| c,
        None,
        [(53592, 0x809f_d9f1_4f2c_5f69, 0), (3192, 0x3a79_7d8a_9d1e_748d, 0)],
    );
}

#[test]
fn runs_with_a_decode_read_are_unchanged() {
    let with = |decode| move |c| Config { decode: Some(decode), ..c };
    let held = DecodeTake { first: 0, len: 65536, lane: Lane::Ch1, live: false };
    let live = DecodeTake { first: 10, len: 9000, lane: Lane::DecodePairs, live: true };
    check(
        "held",
        with(held),
        None,
        [(86208, 0x7117_df85_2296_de79, 0), (4488, 0x30f1_4300_5234_4815, 0)],
    );
    check(
        "live",
        with(live),
        None,
        [(59016, 0x1ae6_d252_2401_8af9, 312), (3864, 0xd382_2da3_65d2_c365, 48)],
    );
}

#[test]
fn runs_that_measure_one_due_lane_are_unchanged() {
    let aged = |age| move |c| Config { meas_age: Some(age), ..c };
    let (due, none) = ([100, 600, u32::MAX], [100, 100, u32::MAX]);
    check(
        "lane 2 due",
        aged(due),
        None,
        [(43128, 0xf4cc_e0b0_89f5_7845, 0), (2676, 0x1407_45a6_09fb_fb75, 0)],
    );
    check(
        "none due",
        aged(none),
        None,
        [(32392, 0x9eb3_1146_5240_361d, 0), (2144, 0xd418_4684_3928_cbf5, 0)],
    );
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
    let read = Window::new(Mode::Pass, 3500 - 256, 4800 + 256);
    check(
        "math",
        math,
        Some(read),
        [(59264, 0x5e3f_5664_3959_8fa1, 540), (4792, 0xdc93_6649_a241_6065, 72)],
    );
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
            walk_plan(&mut late, |late, _| {
                assert_eq!(early.current(), late.current(), "{name} {c:?}");
                let mut ahead = *late;
                ahead.done();
                ahead.done();
                let mut same = early;
                same.done();
                same.done();
                assert_eq!(
                    ahead.current(),
                    same.current(),
                    "{name} {c:?}: the copy goes on by itself"
                );
                early.done();
            });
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
    let read = Window::new(Mode::Pass, 3500 - 256, 4800 + 256);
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
