//! Main-loop time histogram + stack high-water mark, read by `LOOP?`.
//! Targets they check: pass p99 <= 10 ms, max <= 30 ms outside the exception set (save, self-cal, slot write);
//! stack free >= 8192 B above the MPU guard under save + USB + SCPI (end-of-run b7_mcu `LOOP?`).
//! Pure logic (host tests in loop_gate_tests.rs and the inline fault_record_tests); the fw main loop feeds `record` once per pass and scans the painted stack.

use core::ops::Range;

/// Upper bin edges in us: bin i counts passes with time < EDGES_US[i] (and >= the previous edge); the last bin = the rest.
pub const EDGES_US: [u32; 11] =
    [100, 250, 500, 1_000, 2_000, 5_000, 10_000, 20_000, 30_000, 50_000, 100_000];
pub const BINS: usize = EDGES_US.len() + 1;

/// cortex-m-rt `paint-stack` value (STACK_PAINT_VALUE): the reset handler fills `_stack_end`..`_stack_start` with it.
pub const PAINT: u32 = 0xCCCC_CCCC;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LoopStat {
    pub bins: [u32; BINS],
    /// passes in the bins (exempt passes excluded)
    pub count: u32,
    pub max_us: u32,
    /// passes that contained an exception-set action (not in the bins)
    pub exempt: u32,
    pub exempt_max_us: u32,
}

pub fn bin_of(us: u32) -> usize {
    EDGES_US.iter().position(|&e| us < e).unwrap_or(BINS - 1)
}

impl LoopStat {
    pub const fn new() -> Self {
        LoopStat { bins: [0; BINS], count: 0, max_us: 0, exempt: 0, exempt_max_us: 0 }
    }

    pub fn record(&mut self, us: u32, exempt: bool) {
        if exempt {
            self.exempt = self.exempt.saturating_add(1);
            self.exempt_max_us = self.exempt_max_us.max(us);
        } else {
            let b = &mut self.bins[bin_of(us)];
            *b = b.saturating_add(1);
            self.count = self.count.saturating_add(1);
            self.max_us = self.max_us.max(us);
        }
    }

    /// Passes (exempt ones excluded) that took 5000 us or more since the start / LOOP CLEAR: the bins from the one holding 5000 us on
    /// (LOOP? `over5ms`; DONE-4 judges over5ms / n <= 1 %, the same quantity as p99 <= 5000 without the bin-edge rounding).
    pub fn over5ms(&self) -> u32 {
        self.bins[bin_of(5_000)..].iter().fold(0u32, |a, &n| a.saturating_add(n))
    }

    /// Conservative p-th percentile (per mille, 990 = p99): the upper edge of the bin holding it, so the true value is
    /// below the result; the last (open) bin and an empty histogram give None (no bound).
    pub fn percentile_bound_us(&self, per_mille: u32) -> Option<u32> {
        if self.count == 0 {
            return None;
        }
        // rank = ceil(count * p / 1000): the pass that must lie at or below the bound
        let rank = (u64::from(self.count) * u64::from(per_mille)).div_ceil(1000).max(1);
        let mut seen = 0u64;
        for (i, &n) in self.bins.iter().enumerate() {
            seen += u64::from(n);
            if seen >= rank {
                return EDGES_US.get(i).copied();
            }
        }
        None
    }
}

/// Shadow step tags with own statistics (LOOP STEPS / NS / SUMS); a higher tag counts in the last slot.
pub const STEP_TAGS: usize = 21;

/// Shadow step time statistics per step tag (fw: plan steps, the deferred FFT compute, the span upload), read by
/// `LOOP?` (slowest step + its tag), `LOOP STEPS` (max per tag), `LOOP NS` (count), `LOOP SUMS` (sum).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StepStats {
    pub max_us: u32,
    pub max_tag: u8,
    pub step_us: [u32; STEP_TAGS],
    pub step_n: [u32; STEP_TAGS],
    pub step_sum_us: [u64; STEP_TAGS], // u64: a u32 sum of tag 9 tops out after ~71 min (loop-rate hand-back), the mean would drift low
}

impl StepStats {
    pub const fn new() -> Self {
        StepStats {
            max_us: 0,
            max_tag: 0,
            step_us: [0; STEP_TAGS],
            step_n: [0; STEP_TAGS],
            step_sum_us: [0; STEP_TAGS],
        }
    }

    /// One step of `tag` took `us`.
    #[inline]
    pub fn record(&mut self, tag: u8, us: u32) {
        if us > self.max_us {
            (self.max_us, self.max_tag) = (us, tag);
        }
        let t = (tag as usize).min(STEP_TAGS - 1);
        self.step_n[t] = self.step_n[t].wrapping_add(1);
        self.step_sum_us[t] = self.step_sum_us[t].saturating_add(u64::from(us));
        self.step_us[t] = self.step_us[t].max(us);
    }

    /// Mean step time of `tag` since LOOP CLEAR (0 before its first step): the expected cost of its next step
    /// (shadow_loop::step_again, the pass fit).
    #[inline]
    pub fn mean_us(&self, tag: u8) -> u32 {
        let t = (tag as usize).min(STEP_TAGS - 1);
        self.step_sum_us[t]
            .checked_div(u64::from(self.step_n[t]))
            .map_or(0, |m| m.min(u64::from(u32::MAX)) as u32)
    }
}

impl Default for StepStats {
    fn default() -> Self {
        Self::new()
    }
}

/// The stages of one main-loop pass (fw main.rs `main_pass`, in call order), each with own cycle sums (`LOOP STAGES?`).
/// The stage tells which part holds the non-shadow pass time. The host text names (a unit script's
/// `STAGE_NAMES`) follow this order: power keys timed meas events tasks upoll cons usvc shadow ures menu files draw.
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
    Shadow,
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
        assert_eq!((s.sum_cyc[Stage::Shadow as usize], s.n[Stage::Shadow as usize]), (0, 0));
        let us = s.us_n(120);
        assert_eq!((us[0], us[1], us[STAGES - 1]), ((3, 2), (2, 1), (100, 1)));
    }

    #[test]
    fn lap_across_the_counter_wrap_and_u32_overflow() {
        let mut s = StageStats::new();
        let mut prev = u32::MAX - 59;
        s.lap(Stage::Shadow, &mut prev, 60); // 120 cycles across the wrap
        assert_eq!(s.sum_cyc[Stage::Shadow as usize], 120);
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

/// Words never written since the reset = the painted run from the lowest stack word upward (the stack grows down, so
/// the deepest use ends the run). `words` = the stack from its lowest scanned address up.
pub fn painted_words(words: impl IntoIterator<Item = u32>) -> usize {
    words.into_iter().take_while(|&w| w == PAINT).count()
}

/// Words of the crash record (fw `FAULT_RECORD`): kind, pc, lr, xpsr, CFSR, HFSR, ICSR, MMFAR, frame SP.
pub const FAULT_RECORD_WORDS: usize = 9;
/// CFSR MMFSR bit MSTKERR: the exception entry could not stack the frame (MPU, e.g. into the stack guard).
pub const CFSR_MSTKERR: u32 = 1 << 4;
/// CFSR BFSR bit STKERR: the exception entry could not stack the frame (bus fault).
pub const CFSR_STKERR: u32 = 1 << 12;

/// System control registers read at crash time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FaultStatus {
    pub cfsr: u32,
    pub hfsr: u32,
    /// ICSR (active vector).
    pub icsr: u32,
    /// MMFAR: the faulting data address; valid only with CFSR MMARVALID (bit 7).
    pub mmfar: u32,
}

/// True when the exception entry failed to stack the frame: the frame words at the frame address are then not the
/// faulting context but whatever the RAM held before.
pub fn frame_unstacked(cfsr: u32) -> bool {
    cfsr & (CFSR_MSTKERR | CFSR_STKERR) != 0
}

/// Record of a fault with a stacked exception frame (HardFault). Layout: [kind, pc, lr, xpsr, CFSR, HFSR, ICSR, MMFAR,
/// frame SP]. When stacking failed (`frame_unstacked`) pc, lr and xpsr are written 0 (unreliable, not the faulting
/// context); the frame SP (= SP at exception entry minus the frame) and MMFAR still locate the fault.
pub fn frame_record(
    kind: u32,
    frame_pc_lr_xpsr: [u32; 3],
    frame_sp: u32,
    st: FaultStatus,
) -> [u32; FAULT_RECORD_WORDS] {
    let [pc, lr, xpsr] = if frame_unstacked(st.cfsr) { [0; 3] } else { frame_pc_lr_xpsr };
    [kind, pc, lr, xpsr, st.cfsr, st.hfsr, st.icsr, st.mmfar, frame_sp]
}

/// Record of an unhandled interrupt (no frame): the interrupt number in the xpsr word, pc and lr 0; `sp` = the stack
/// pointer at the crash.
pub fn plain_record(kind: u32, detail: u32, sp: u32, st: FaultStatus) -> [u32; FAULT_RECORD_WORDS] {
    [kind, 0, 0, detail, st.cfsr, st.hfsr, st.icsr, st.mmfar, sp]
}

/// Calls a panic record keeps. Up to 2 innermost ones lie in the panic functions of `core`
/// (`Option::unwrap` goes through `unwrap_failed` and `panic`), the rest name the panicking
/// function and its callers.
pub const PANIC_CALLS: usize = 5;

/// The calls that led to a panic, innermost first; 0 after the end of the chain.
///
/// Walks the frame pointers: a function that makes calls stores its caller's frame pointer and, one
/// word above, its return address. `frame` = the frame pointer of the panic handler, whose own
/// return address (always in `core::panicking::panic_fmt`) is left out. `stack` = the RAM from the
/// stack pointer to the stack top; `read` gives the word at an address and is asked only for
/// aligned words inside `stack`.
///
/// A call is kept as its return address - 3 (the Thumb bit off, back into the call instruction):
/// the return address itself may already belong to the next line or function.
pub fn panic_calls(frame: u32, stack: Range<u32>, read: impl Fn(u32) -> u32) -> [u32; PANIC_CALLS] {
    let mut chain = [0; PANIC_CALLS + 1];
    let (mut frame, mut low) = (frame, stack.start);
    for call in &mut chain {
        // The frames lie one above the other, so the walk ends in any case.
        if frame % 4 != 0 || frame < low || stack.end.saturating_sub(frame) < 8 {
            break;
        }
        *call = read(frame + 4).wrapping_sub(3);
        low = frame + 8;
        frame = read(frame);
    }
    let [_, calls @ ..] = chain;
    calls
}

/// Record of a panic: `calls` (`panic_calls`) in the words pc, lr, xpsr, CFSR and HFSR; `sp` as
/// `plain_record`.
pub fn panic_record(
    calls: [u32; PANIC_CALLS],
    sp: u32,
    st: FaultStatus,
) -> [u32; FAULT_RECORD_WORDS] {
    let [a, b, c, d, e] = calls;
    [KIND_PANIC, a, b, c, d, e, st.icsr, st.mmfar, sp]
}

/// Record kinds (word 0): ASCII tags readable in a memory dump.
pub const KIND_HARDFAULT: u32 = u32::from_le_bytes(*b"HFLT");
pub const KIND_UNHANDLED_IRQ: u32 = u32::from_le_bytes(*b"IRQ?");
pub const KIND_PANIC: u32 = u32::from_le_bytes(*b"PANC");

/// The last crash as the console `CRASH?` reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Crash {
    /// Word 0 is no kind tag: nothing was recorded since the power-on.
    None,
    /// The calls that led to the panic (`panic_calls`).
    Panic { calls: [u32; PANIC_CALLS] },
    /// `kind` = `HFLT` or `IRQ?`; `irq` = the interrupt number of an `IRQ?` record.
    Fault { kind: &'static str, pc: u32, lr: u32, cfsr: u32, irq: Option<i32> },
}

/// Reads the crash record.
pub fn crash_of(words: &[u32; FAULT_RECORD_WORDS]) -> Crash {
    match *words {
        [KIND_HARDFAULT, pc, lr, _, cfsr, ..] => {
            Crash::Fault { kind: "HFLT", pc, lr, cfsr, irq: None }
        }
        [KIND_UNHANDLED_IRQ, pc, lr, irq, cfsr, ..] => {
            Crash::Fault { kind: "IRQ?", pc, lr, cfsr, irq: Some(irq as i32) }
        }
        [KIND_PANIC, a, b, c, d, e, ..] => Crash::Panic { calls: [a, b, c, d, e] },
        _ => Crash::None,
    }
}

#[cfg(test)]
mod fault_record_tests {
    use super::*;

    const ST: FaultStatus =
        FaultStatus { cfsr: 0x82, hfsr: 0x4000_0000, icsr: 3, mmfar: 0x2000_0100 };

    #[test]
    fn frame_record_keeps_the_frame_when_stacked() {
        // CFSR 0x82 = DACCVIOL + MMARVALID: the frame was stacked, pc/lr/xpsr are the faulting context.
        let r = frame_record(1, [0x0800_1234, 0x0800_2001, 0x6100_0000], 0x2000_05a0, ST);
        assert_eq!(
            r,
            [
                1,
                0x0800_1234,
                0x0800_2001,
                0x6100_0000,
                0x82,
                0x4000_0000,
                3,
                0x2000_0100,
                0x2000_05a0
            ]
        );
    }

    #[test]
    fn frame_record_zeroes_the_frame_on_mstkerr_and_stkerr() {
        // CFSR 0x92 = MMARVALID + MSTKERR + DACCVIOL.
        for cfsr in [0x92, 0x1000, 0x1092] {
            let st = FaultStatus { cfsr, ..ST };
            let r = frame_record(1, [0xdead_beef, 0xdead_beef, 0xdead_beef], 0x2000_05a8, st);
            assert_eq!(r[1..4], [0, 0, 0], "cfsr {cfsr:#x}");
            assert_eq!((r[4], r[7], r[8]), (cfsr, 0x2000_0100, 0x2000_05a8));
        }
    }

    #[test]
    fn frame_unstacked_bits() {
        assert!(!frame_unstacked(0x82));
        assert!(frame_unstacked(CFSR_MSTKERR));
        assert!(frame_unstacked(CFSR_STKERR));
    }

    #[test]
    fn plain_record_keeps_the_detail_even_with_a_stacking_error() {
        let st = FaultStatus { cfsr: 0x92, ..ST };
        let r = plain_record(2, 0xffff_ffff, 0x2000_1000, st);
        assert_eq!(r, [2, 0, 0, 0xffff_ffff, 0x92, 0x4000_0000, 3, 0x2000_0100, 0x2000_1000]);
    }

    /// Words from address 0x2000_1000 up; `read` panics outside them.
    fn calls(words: &[u32], frame: u32) -> [u32; PANIC_CALLS] {
        const LOW: u32 = 0x2000_1000;
        panic_calls(frame, LOW..LOW + 4 * words.len() as u32, |addr| {
            assert_eq!(addr % 4, 0);
            words[(addr.checked_sub(LOW).expect("below the stack") / 4) as usize]
        })
    }

    #[test]
    fn panic_calls_follow_the_frame_pointers() {
        // Handler frame at +4, then +0x10 and +0x18; the last saved pointer lies outside the stack.
        let stack =
            [9, 0x2000_1010, 0x0801_0001, 9, 0x2000_1018, 0x0802_0005, 0x4000_0000, 0x0803_0009];
        assert_eq!(calls(&stack, 0x2000_1004), [0x0802_0002, 0x0803_0006, 0, 0, 0]);
    }

    #[test]
    fn panic_calls_keep_the_innermost_ones_of_a_long_chain() {
        let stack: [u32; 40] = core::array::from_fn(|i| {
            if i % 2 == 0 {
                0x2000_1008 + 4 * i as u32
            } else {
                0x0800_0003 + 0x80 * (i as u32 - 1)
            }
        });
        assert_eq!(
            calls(&stack, 0x2000_1000),
            [0x0800_0100, 0x0800_0200, 0x0800_0300, 0x0800_0400, 0x0800_0500]
        );
    }

    #[test]
    fn panic_calls_read_only_the_stack() {
        // No frame at all: below, above, across the top, not aligned.
        for frame in [
            0,
            0x2000_0FFC,
            0x2000_1010,
            0x2000_100C,
            0x2000_1001,
            0x2000_1006,
            u32::MAX,
            0xFFFF_FFFC,
        ] {
            assert_eq!(calls(&[7; 4], frame), [0; PANIC_CALLS], "frame {frame:#x}");
        }
        // The last full frame at the top is read.
        assert_eq!(
            calls(&[0x2000_1008, 7, 0, 0x0800_0003], 0x2000_1000),
            [0x0800_0000, 0, 0, 0, 0]
        );
        // A frame that points at itself or downwards ends the walk.
        for next in [0x2000_1008, 0x2000_1000, 0x2000_100C] {
            assert_eq!(
                calls(&[0x2000_1008, 7, next, 0x0800_0003, 0, 0], 0x2000_1000),
                [0x0800_0000, 0, 0, 0, 0]
            );
        }
        // Any stack content and any frame: `calls` fails on a read outside.
        let mut x = 0x1234_5678u32;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x
        };
        for _ in 0..10_000 {
            let stack: [u32; 16] = core::array::from_fn(|_| 0x2000_0FF8 + next() % 0x50);
            calls(&stack, 0x2000_0FF8 + next() % 0x50);
        }
        assert_eq!(panic_calls(0, 0..0, |_| unreachable!()), [0; PANIC_CALLS]);
    }

    const CALLS: [u32; PANIC_CALLS] = [0x0801_0000, 0x0802_0000, 0x0803_0000, 0x0804_0000, 0];

    #[test]
    fn panic_record_holds_the_calls() {
        let r = panic_record(CALLS, 0x2000_1000, ST);
        assert_eq!(
            r,
            [
                KIND_PANIC,
                0x0801_0000,
                0x0802_0000,
                0x0803_0000,
                0x0804_0000,
                0,
                3,
                0x2000_0100,
                0x2000_1000
            ]
        );
    }

    #[test]
    fn crash_of_each_kind() {
        assert_eq!(crash_of(&panic_record(CALLS, 0, ST)), Crash::Panic { calls: CALLS });
        let h =
            frame_record(KIND_HARDFAULT, [0x0800_1234, 0x0800_2001, 0x6100_0000], 0x2000_05a0, ST);
        assert_eq!(
            crash_of(&h),
            Crash::Fault { kind: "HFLT", pc: 0x0800_1234, lr: 0x0800_2001, cfsr: 0x82, irq: None }
        );
        let i = plain_record(KIND_UNHANDLED_IRQ, -1i32 as u32, 0x2000_1000, ST);
        assert_eq!(
            crash_of(&i),
            Crash::Fault { kind: "IRQ?", pc: 0, lr: 0, cfsr: 0x82, irq: Some(-1) }
        );
    }

    #[test]
    fn crash_of_random_ram_is_none() {
        let mut x = 0x1234_5678u32;
        for _ in 0..1000 {
            let mut w = [0u32; FAULT_RECORD_WORDS];
            for v in &mut w {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                *v = x;
            }
            assert_eq!(crash_of(&w), Crash::None);
        }
        assert_eq!(crash_of(&[0; FAULT_RECORD_WORDS]), Crash::None);
    }
}
