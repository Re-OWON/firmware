//! Main-loop diagnostics read by the console: the take-run step times of `LOOP ..?`, the stack
//! high-water mark (the free stack above the MPU guard while a save, USB and SCPI run) and the
//! painted-stack scan. Pure logic (host tests in loop_gate_tests.rs, loop_runner_tests.rs); the fw
//! main loop records and scans the painted stack. The crash record is crash_record.rs.

use fpgamap::take_run::StepTag;

/// cortex-m-rt `paint-stack` value (STACK_PAINT_VALUE): the reset handler fills
/// `_stack_end`..`_stack_start` with it.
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
    // u64: a u32 sum of microseconds wraps after 2^32 us (~71 min of one step kind), the mean would
    // drift low
    #[cfg(any(test, feature = "debug-cmds"))]
    pub step_sum_us: [u64; STEP_TAGS],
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
        #[cfg(any(test, feature = "debug-cmds"))]
        if self.step_n[t] != u32::MAX {
            self.step_sum_us[t] = self.step_sum_us[t].saturating_add(u64::from(us));
        }
        self.step_n[t] = self.step_n[t].saturating_add(1);
        self.step_max_us[t] = self.step_max_us[t].max(us);
    }
}

impl Default for StepStats {
    fn default() -> Self {
        Self::new()
    }
}

/// Words never written since the reset = the painted run from the lowest stack word upward (the
/// stack grows down, so the deepest use ends the run). `words` = the stack from its lowest scanned
/// address up.
pub fn painted_words(words: impl IntoIterator<Item = u32>) -> usize {
    words.into_iter().take_while(|&w| w == PAINT).count()
}
