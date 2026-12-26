//! Host tests of the scheduler's step cost estimate (take_loop::StepCosts): start value, how fast
//! it follows a timebase change, one slow outlier, the packing of a run's steps into passes.
use crate::take_loop::{
    FOLLOW_STEPS, PASS_BUDGET_US, PASS_FIT_US, StepCosts, defer_again, step_again,
};
use fpgamap::take_run::StepTag;
use std::vec::Vec;

/// Timing step (LOOP? tag 9).
const TIMING: StepTag = StepTag::Timing;

fn after(steps: &[(u32, usize)]) -> StepCosts {
    let mut c = StepCosts::new();
    for &(us, n) in steps {
        (0..n).for_each(|_| c.ran(TIMING, us));
    }
    c
}

fn chains(c: &StepCosts, pass_us: u32) -> bool {
    step_again(true, TIMING, pass_us, PASS_BUDGET_US, c.est_us(TIMING))
}

#[test]
fn before_its_first_step_a_tag_costs_nothing_and_the_first_step_is_the_estimate() {
    let mut c = StepCosts::new();
    assert!(StepTag::ALL.into_iter().all(|t| c.est_us(t) == 0));
    assert!(chains(&c, PASS_BUDGET_US - 1));
    c.ran(TIMING, 1_350);
    assert_eq!(c.est_us(TIMING), 1_350);
    assert!(StepTag::ALL.into_iter().filter(|&t| t != TIMING).all(|t| c.est_us(t) == 0));
    // a measured 0 us is a measurement: the next step does not count as the first
    let zero = after(&[(0, 1), (800, 1)]);
    assert_eq!(zero.est_us(TIMING), 100);
}

#[test]
fn tags_that_never_chain_have_no_estimate() {
    let mut c = StepCosts::new();
    for tag in [StepTag::SpanUpload, StepTag::Decode] {
        c.ran(tag, 1_000);
    }
    assert_eq!(c, StepCosts::new());
    c.ran(StepTag::Defer, 1_468);
    assert_eq!(c.est_us(StepTag::Defer), 1_468);
}

/// Hours at one timebase, then another: FOLLOW_STEPS steps later at most 1/8 of the change is left.
#[test]
fn the_estimate_follows_a_timebase_change_within_follow_steps() {
    for (old, new) in [(459, 1_350), (1_350, 459), (0, PASS_FIT_US), (PASS_FIT_US, 0), (500, 501)] {
        let c = after(&[(old, 1_000_000), (new, FOLLOW_STEPS)]);
        let left = c.est_us(TIMING).abs_diff(new);
        assert!(left <= new.abs_diff(old).div_ceil(8), "{old} -> {new}: {left} us left");
        let settled = after(&[(old, 1_000_000), (new, 100)]);
        assert_eq!(settled.est_us(TIMING), new, "{old} -> {new}");
    }
    // the decision follows too: at 2.3 ms a 459 us step chains, a 1350 us step waits
    assert!(chains(&after(&[(459, 1_000_000)]), 2_300));
    assert!(!chains(&after(&[(459, 1_000_000), (1_350, FOLLOW_STEPS)]), 2_300));
    assert!(chains(&after(&[(1_350, 1_000_000), (459, FOLLOW_STEPS)]), 2_300));
}

/// However long one step took, the estimate rises by at most 1/8 of the cap and falls back.
#[test]
fn one_slow_outlier_does_not_block_the_steps_after_it() {
    for slow in [PASS_FIT_US + 1, 30_000, u32::MAX] {
        let hit = after(&[(459, 1_000), (slow, 1)]);
        let rise = hit.est_us(TIMING) - 459;
        assert!(rise <= 438, "{slow}: +{rise} us");
        // the next step still chains up to 2.6 ms of pass time (3.0 ms without the outlier)
        assert!(chains(&hit, 2_600));
        let later = after(&[(459, 1_000), (slow, 1), (459, FOLLOW_STEPS)]);
        assert!(later.est_us(TIMING) - 459 <= rise.div_ceil(8));
        assert!(chains(&later, PASS_BUDGET_US - 20));
    }
}

/// A step that never fits stays out of a started pass; also with the cap its estimate is too large.
#[test]
fn a_step_longer_than_the_pass_never_chains() {
    let c = after(&[(20_000, 100)]);
    assert!(c.est_us(TIMING) > PASS_FIT_US);
    assert!(!chains(&c, 0));
}

/// The deferred FFT compute steps of one run (step times of a unit log, tags 10..17) differ by a
/// factor of 60. With the running estimate they pack into the same passes as with their true mean.
#[test]
fn uneven_compute_steps_pack_as_with_their_mean() {
    const STEPS: [u32; 8] = [43, 2_550, 2_560, 1_349, 1_263, 1_263, 1_191, 947];
    let mean = STEPS.iter().sum::<u32>() / 8;
    let pack = |c: &mut StepCosts, fixed: Option<u32>| {
        let (mut passes, mut pass_us, mut n) = (Vec::new(), 0, 0);
        for (i, &us) in STEPS.iter().enumerate() {
            c.ran(StepTag::Defer, us);
            pass_us += us;
            n += 1;
            let est = fixed.unwrap_or(c.est_us(StepTag::Defer));
            if !defer_again(i < 7, StepTag::Defer, n, pass_us, PASS_BUDGET_US, est) {
                passes.push(core::mem::take(&mut pass_us));
                n = 0;
            }
        }
        passes
    };
    let mut c = StepCosts::new();
    let want = pack(&mut c, Some(mean));
    // some steps chain, some start a new pass: a defer_again that never or always chains differs
    assert!(want.len() > 1 && want.len() < STEPS.len(), "{want:?}");
    for run in 0..50 {
        assert_eq!(pack(&mut c, None), want, "run {run}");
    }
}
