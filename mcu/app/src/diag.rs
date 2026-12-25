//! Main-loop diagnostics read by the console: the take-run step times and pass stages of
//! `LOOP ..?`, the stack high-water mark (target: free >= 8192 B above the MPU guard under save +
//! USB + SCPI) and the painted-stack scan. Pure logic (host tests in loop_gate_tests.rs,
//! loop_runner_tests.rs and the inline stage_tests); the fw main loop records and scans the painted
//! stack. The crash record is crash_record.rs.

use fpgamap::take_run::StepTag;

/// cortex-m-rt `paint-stack` value (STACK_PAINT_VALUE): the reset handler fills `_stack_end`..`_stack_start` with it.
pub const PAINT: u32 = 0xCCCC_CCCC;

/// Entries of the statistics per step tag (LOOP STEPS / NS / SUMS).
pub const STEP_TAGS: usize = StepTag::COUNT;

/// TakeRunner step time statistics per step tag (fw: plan steps, the deferred FFT compute, the span
/// upload), read by `LOOP?` (slowest step + its tag), `LOOP STEPS` (max per tag), `LOOP NS`
/// (count), `LOOP SUMS` (sum). Display only: the scheduler decides with its own estimate
/// (take_loop::StepCosts).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StepStats {
    pub max_us: u32,
    pub max_tag: StepTag,
    pub step_max_us: [u32; STEP_TAGS],
    pub step_n: [u32; STEP_TAGS],
    #[cfg(any(test, feature = "debug-cmds"))]
    pub step_sum_us: [u64; STEP_TAGS], // u64: a u32 sum of tag 9 tops out after ~71 min, the mean would drift low
}

impl StepStats {
    pub const fn new() -> Self {
        StepStats {
            max_us: 0,
            max_tag: StepTag::Idle,
            step_max_us: [0; STEP_TAGS],
            step_n: [0; STEP_TAGS],
            #[cfg(any(test, feature = "debug-cmds"))]
            step_sum_us: [0; STEP_TAGS],
        }
    }

    /// One step of `tag` took `us`.
    #[inline]
    pub fn record(&mut self, tag: StepTag, us: u32) {
        if us > self.max_us {
            (self.max_us, self.max_tag) = (us, tag);
        }
        let t = tag as usize;
        // after 2^32 steps of one kind the count stops and its sum with it: the mean stays right
        if self.step_n[t] != u32::MAX {
            self.step_n[t] += 1;
            #[cfg(any(test, feature = "debug-cmds"))]
            {
                self.step_sum_us[t] = self.step_sum_us[t].saturating_add(u64::from(us));
            }
        }
        self.step_max_us[t] = self.step_max_us[t].max(us);
    }
}

impl Default for StepStats {
    fn default() -> Self {
        Self::new()
    }
}

/// The stages of one main-loop pass (fw main.rs `main_pass`, in call order), each with own cycle sums (`LOOP STAGES?`).
/// The stage tells which part holds the non-take-run pass time. The host text names (a unit
/// script's `STAGE_NAMES`) follow this order: power keys timed meas events tasks upoll cons usvc
/// take-run ures menu files draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Stage {
    Power,
    Keys,
    Timed,
    Measure,
    Events,
    Tasks,
    UsbPoll,
    Console,
    UsbService,
    TakeRun,
    UsbResume,
    MenuAct,
    Files,
    Draw,
}

pub const STAGES: usize = Stage::Draw as usize + 1;

/// Cycle-counter sums + call counts per pass stage since LOOP CLEAR. The fw reads the cycle counter once per stage
/// boundary and calls `lap`; one lap = one stage call (a stage built out of a test build keeps 0).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StageStats {
    /// u64: a u32 cycle sum wraps after 35.8 s of one stage at 120 MHz
    pub sum_cyc: [u64; STAGES],
    pub n: [u32; STAGES],
}

impl StageStats {
    pub const fn new() -> Self {
        StageStats { sum_cyc: [0; STAGES], n: [0; STAGES] }
    }

    /// `stage` ran from `*prev` to `now` (cycle counter values, compared with `wrapping_sub`: a stage is far below
    /// one counter wrap); `now` becomes the start of the next stage.
    #[inline(always)]
    pub fn lap(&mut self, stage: Stage, prev: &mut u32, now: u32) {
        let i = stage as usize;
        self.sum_cyc[i] = self.sum_cyc[i].wrapping_add(u64::from(now.wrapping_sub(*prev)));
        self.n[i] = self.n[i].wrapping_add(1);
        *prev = now;
    }

    /// `(sum us, calls)` per stage in `Stage` order, the sum capped at u32::MAX us (71 min of one stage).
    pub fn us_n(&self, cycles_per_us: u32) -> [(u32, u32); STAGES] {
        let mut out = [(0, 0); STAGES];
        for (o, (&c, &n)) in out.iter_mut().zip(self.sum_cyc.iter().zip(self.n.iter())) {
            *o = ((c / u64::from(cycles_per_us.max(1))).min(u64::from(u32::MAX)) as u32, n);
        }
        out
    }
}

impl Default for StageStats {
    fn default() -> Self {
        Self::new()
    }
}

/// Words never written since the reset = the painted run from the lowest stack word upward (the stack grows down, so
/// the deepest use ends the run). `words` = the stack from its lowest scanned address up.
pub fn painted_words(words: impl IntoIterator<Item = u32>) -> usize {
    words.into_iter().take_while(|&w| w == PAINT).count()
}

#[cfg(test)]
mod stage_tests {
    use super::*;

    #[test]
    fn lap_sums_each_stage_and_chains_the_start() {
        let mut s = StageStats::new();
        let mut prev = 1_000u32;
        s.lap(Stage::Power, &mut prev, 1_120);
        assert_eq!(prev, 1_120);
        s.lap(Stage::Keys, &mut prev, 1_360);
        s.lap(Stage::Draw, &mut prev, 13_360);
        // next pass: the start chains on from the last lap
        s.lap(Stage::Power, &mut prev, 13_600);
        assert_eq!(s.sum_cyc[Stage::Power as usize], 120 + 240);
        assert_eq!(s.n[Stage::Power as usize], 2);
        assert_eq!((s.sum_cyc[Stage::Keys as usize], s.n[Stage::Keys as usize]), (240, 1));
        assert_eq!((s.sum_cyc[Stage::Draw as usize], s.n[Stage::Draw as usize]), (12_000, 1));
        assert_eq!((s.sum_cyc[Stage::TakeRun as usize], s.n[Stage::TakeRun as usize]), (0, 0));
        let us = s.us_n(120);
        assert_eq!((us[0], us[1], us[STAGES - 1]), ((3, 2), (2, 1), (100, 1)));
    }

    #[test]
    fn lap_across_the_counter_wrap_and_u32_overflow() {
        let mut s = StageStats::new();
        let mut prev = u32::MAX - 59;
        s.lap(Stage::TakeRun, &mut prev, 60); // 120 cycles across the wrap
        assert_eq!(s.sum_cyc[Stage::TakeRun as usize], 120);
        // sums past u32: 3 x 0xF000_0000 cycles stay exact in u64; the us value caps at u32::MAX
        for _ in 0..3 {
            let mut p = 0u32;
            s.lap(Stage::Console, &mut p, 0xF000_0000);
        }
        assert_eq!(s.sum_cyc[Stage::Console as usize], 3 * 0xF000_0000u64);
        assert_eq!(s.us_n(1)[Stage::Console as usize], (u32::MAX, 3));
        assert_eq!(s.us_n(120)[Stage::Console as usize], ((3 * 0xF000_0000u64 / 120) as u32, 3));
        assert_eq!(STAGES, 14);
    }
}
