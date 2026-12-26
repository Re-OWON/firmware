//! The shared seeded-garbage helper of the host tests.
//! No dependency, no fuzz crate: a crate's test module includes this file with
//! `#[path = "../../testdata/garbage.rs"] mod garbage;` (path relative to the including file) and
//! calls `garbage::run(name, seed, garbage::ROUNDS, |rng, round| ...)`.
//!
//! One round = one fresh `Lcg` whose seed derives from (seed, round): a failing round prints
//! `garbage <name>: seed .. round .. round-seed ..` on stderr before the panic goes on, and
//! `garbage::replay(name, round_seed, f)` re-runs exactly that round on fresh state. State kept
//! across rounds (a persistent decoder / state machine) is reproduced by running from the base
//! seed. "Bounded step count": every loop a round drives itself takes `Budget::tick`, which panics
//! past its limit.
#![allow(dead_code)]
extern crate std;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::vec::Vec;

/// Rounds of each garbage test.
pub const ROUNDS: u32 = 2000;

/// The LCG of the old usbtmc `garbage_bulk_out` (glibc constants); its low bits repeat early, so
/// the draws use the high ones.
pub struct Lcg(u32);

impl Lcg {
    pub fn new(seed: u32) -> Lcg {
        Lcg(seed)
    }
    pub fn u32(&mut self) -> u32 {
        self.0 = self.0.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        self.0
    }
    pub fn byte(&mut self) -> u8 {
        (self.u32() >> 16) as u8
    }
    pub fn u16(&mut self) -> u16 {
        (self.u32() >> 16) as u16
    }
    /// 0..n (n > 0), from the high bits: bit k of this generator repeats after 2^(k + 1) steps, so
    /// a remainder by a power of two would repeat after a few hundred draws.
    pub fn below(&mut self, n: u32) -> u32 {
        debug_assert!(n > 0, "below(0) has no value");
        ((u64::from(self.u32()) * u64::from(n)) >> 32) as u32
    }
    pub fn chance(&mut self, one_in: u32) -> bool {
        self.below(one_in) == 0
    }
    pub fn bytes(&mut self, len: usize) -> Vec<u8> {
        (0..len).map(|_| self.byte()).collect()
    }
    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len() as u32) as usize]
    }
}

/// A step bound: `tick` panics once `limit` steps were taken.
pub struct Budget {
    limit: u32,
    used: u32,
}

impl Budget {
    pub fn new(limit: u32) -> Budget {
        Budget { limit, used: 0 }
    }
    pub fn tick(&mut self) {
        self.used += 1;
        assert!(self.used <= self.limit, "step bound {} passed (unbounded loop?)", self.limit);
    }
    pub fn used(&self) -> u32 {
        self.used
    }
}

/// The seed of round `round` of a run from `seed` (the multiplier spreads consecutive rounds).
pub fn round_seed(seed: u32, round: u32) -> u32 {
    let mut r = Lcg::new(seed ^ round.wrapping_mul(0x9E37_79B9));
    r.u32();
    r.u32()
}

/// `rounds` rounds of `f(rng, round)`; a panic prints the seeds, then goes on.
pub fn run(name: &str, seed: u32, rounds: u32, mut f: impl FnMut(&mut Lcg, u32)) {
    for round in 0..rounds {
        let rs = round_seed(seed, round);
        let mut rng = Lcg::new(rs);
        if let Err(e) = catch_unwind(AssertUnwindSafe(|| f(&mut rng, round))) {
            std::eprintln!("garbage {name}: seed {seed:#x} round {round} round-seed {rs:#x}");
            resume_unwind(e);
        }
    }
}

/// One round again from its printed round seed.
pub fn replay(round_seed: u32, mut f: impl FnMut(&mut Lcg)) {
    f(&mut Lcg::new(round_seed));
}
