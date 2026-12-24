//! Main-loop time histogram + stack high-water mark, read by `LOOP?`.
//! Targets they check: pass p99 <= 10 ms, max <= 30 ms outside the exception set (save, self-cal, slot write);
//! stack free >= 8192 B above the MPU guard under save + USB + SCPI (end-of-run b7_mcu `LOOP?`).
//! Pure logic (host tests in loop_gate_tests.rs and the inline fault_record_tests); the fw main loop feeds `record` once per pass and scans the painted stack.

/// Upper bin edges in us: bin i counts passes with time < EDGES_US[i] (and >= the previous edge); the last bin = the rest.
pub const EDGES_US: [u32; 11] = [100, 250, 500, 1_000, 2_000, 5_000, 10_000, 20_000, 30_000, 50_000, 100_000];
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
        let rank = ((self.count as u64 * per_mille as u64 + 999) / 1000).max(1);
        let mut seen = 0u64;
        for (i, &n) in self.bins.iter().enumerate() {
            seen += n as u64;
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
        StepStats { max_us: 0, max_tag: 0, step_us: [0; STEP_TAGS], step_n: [0; STEP_TAGS], step_sum_us: [0; STEP_TAGS] }
    }

    /// One step of `tag` took `us`.
    #[inline]
    pub fn record(&mut self, tag: u8, us: u32) {
        if us > self.max_us {
            (self.max_us, self.max_tag) = (us, tag);
        }
        let t = (tag as usize).min(STEP_TAGS - 1);
        self.step_n[t] = self.step_n[t].wrapping_add(1);
        self.step_sum_us[t] = self.step_sum_us[t].saturating_add(us as u64);
        self.step_us[t] = self.step_us[t].max(us);
    }

    /// Mean step time of `tag` since LOOP CLEAR (0 before its first step): the expected cost of its next step
    /// (shadow_loop::step_again, the pass fit).
    #[inline]
    pub fn mean_us(&self, tag: u8) -> u32 {
        let t = (tag as usize).min(STEP_TAGS - 1);
        self.step_sum_us[t].checked_div(self.step_n[t] as u64).map_or(0, |m| m.min(u32::MAX as u64) as u32)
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
pub fn frame_record(kind: u32, frame_pc_lr_xpsr: [u32; 3], frame_sp: u32, st: FaultStatus) -> [u32; FAULT_RECORD_WORDS] {
    let [pc, lr, xpsr] = if frame_unstacked(st.cfsr) { [0; 3] } else { frame_pc_lr_xpsr };
    [kind, pc, lr, xpsr, st.cfsr, st.hfsr, st.icsr, st.mmfar, frame_sp]
}

/// Record of an unhandled interrupt (no frame): the interrupt number in the xpsr word, pc and lr 0; `sp` = the stack
/// pointer at the crash.
pub fn plain_record(kind: u32, detail: u32, sp: u32, st: FaultStatus) -> [u32; FAULT_RECORD_WORDS] {
    [kind, 0, 0, detail, st.cfsr, st.hfsr, st.icsr, st.mmfar, sp]
}

/// Record of a panic: the pc word holds the address of the file path, the lr word the line (low 16 bits, saturated) and
/// the path length in bytes (high 16 bits, 0 when longer than `u16::MAX`); the xpsr word is 0. `sp` as `plain_record`.
pub fn panic_record(file_addr: u32, file_len: usize, line: u32, sp: u32, st: FaultStatus) -> [u32; FAULT_RECORD_WORDS] {
    let len = u16::try_from(file_len).unwrap_or(0);
    let line = u16::try_from(line).unwrap_or(u16::MAX);
    [KIND_PANIC, file_addr, u32::from(len) << 16 | u32::from(line), 0, st.cfsr, st.hfsr, st.icsr, st.mmfar, sp]
}

/// Record kinds (word 0): ASCII tags readable in a memory dump.
pub const KIND_HARDFAULT: u32 = u32::from_le_bytes(*b"HFLT");
pub const KIND_UNHANDLED_IRQ: u32 = u32::from_le_bytes(*b"IRQ?");
pub const KIND_PANIC: u32 = u32::from_le_bytes(*b"PANC");

/// The last crash as the console `CRASH?` reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Crash<'a> {
    /// Word 0 is no kind tag: nothing was recorded since the power-on, or the RAM holds something else.
    None,
    /// `file` = the panic path when it lies inside the app image and is printable ASCII, else `None`.
    Panic { file: Option<&'a str>, line: u32 },
    /// `kind` = `HFLT` or `IRQ?`; `irq` = the interrupt number of an `IRQ?` record.
    Fault { kind: &'static str, pc: u32, lr: u32, cfsr: u32, irq: Option<i32> },
}

/// Reads the crash record. `image` = the bytes of the app image, `image_base` = the address of its first byte: a panic
/// path is read only from there, never from another address, and only when every byte is printable ASCII.
pub fn crash_of<'a>(words: &[u32; FAULT_RECORD_WORDS], image_base: u32, image: &'a [u8]) -> Crash<'a> {
    match words[0] {
        KIND_HARDFAULT => Crash::Fault { kind: "HFLT", pc: words[1], lr: words[2], cfsr: words[4], irq: None },
        KIND_UNHANDLED_IRQ => Crash::Fault { kind: "IRQ?", pc: words[1], lr: words[2], cfsr: words[4], irq: Some(words[3] as i32) },
        KIND_PANIC => {
            let (len, line) = ((words[2] >> 16) as usize, words[2] & 0xFFFF);
            Crash::Panic { file: panic_file(words[1], len, image_base, image), line }
        }
        _ => Crash::None,
    }
}

fn panic_file(addr: u32, len: usize, image_base: u32, image: &[u8]) -> Option<&str> {
    let start = usize::try_from(addr.checked_sub(image_base)?).ok()?;
    let bytes = image.get(start..start.checked_add(len)?)?;
    if bytes.is_empty() || !bytes.iter().all(|b| (0x20..0x7F).contains(b)) {
        return None;
    }
    core::str::from_utf8(bytes).ok()
}

#[cfg(test)]
mod fault_record_tests {
    use super::*;

    const ST: FaultStatus = FaultStatus { cfsr: 0x82, hfsr: 0x4000_0000, icsr: 3, mmfar: 0x2000_0100 };

    #[test]
    fn frame_record_keeps_the_frame_when_stacked() {
        // CFSR 0x82 = DACCVIOL + MMARVALID: the frame was stacked, pc/lr/xpsr are the faulting context.
        let r = frame_record(1, [0x0800_1234, 0x0800_2001, 0x6100_0000], 0x2000_05a0, ST);
        assert_eq!(r, [1, 0x0800_1234, 0x0800_2001, 0x6100_0000, 0x82, 0x4000_0000, 3, 0x2000_0100, 0x2000_05a0]);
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

    const BASE: u32 = 0x0800_6000;
    const IMAGE: &[u8] = b"\0\0src/main.rs\0\x01bad\xffpath";

    #[test]
    fn panic_record_packs_the_path_and_the_line() {
        let r = panic_record(BASE + 2, 11, 1234, 0x2000_1000, ST);
        assert_eq!(r, [KIND_PANIC, BASE + 2, 11 << 16 | 1234, 0, 0x82, 0x4000_0000, 3, 0x2000_0100, 0x2000_1000]);
        // A line past 16 bits saturates, a path past 16 bits is dropped.
        assert_eq!(panic_record(BASE, 3, 70_000, 0, ST)[2], 3 << 16 | 0xFFFF);
        assert_eq!(panic_record(BASE, 70_000, 5, 0, ST)[2], 5);
    }

    #[test]
    fn crash_of_each_kind() {
        let p = panic_record(BASE + 2, 11, 1234, 0, ST);
        assert_eq!(crash_of(&p, BASE, IMAGE), Crash::Panic { file: Some("src/main.rs"), line: 1234 });
        let h = frame_record(KIND_HARDFAULT, [0x0800_1234, 0x0800_2001, 0x6100_0000], 0x2000_05a0, ST);
        assert_eq!(crash_of(&h, BASE, IMAGE), Crash::Fault { kind: "HFLT", pc: 0x0800_1234, lr: 0x0800_2001, cfsr: 0x82, irq: None });
        let i = plain_record(KIND_UNHANDLED_IRQ, -1i32 as u32, 0x2000_1000, ST);
        assert_eq!(crash_of(&i, BASE, IMAGE), Crash::Fault { kind: "IRQ?", pc: 0, lr: 0, cfsr: 0x82, irq: Some(-1) });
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
            assert_eq!(crash_of(&w, BASE, IMAGE), Crash::None);
        }
        assert_eq!(crash_of(&[0; FAULT_RECORD_WORDS], BASE, IMAGE), Crash::None);
    }

    #[test]
    fn panic_path_outside_the_image_is_not_read() {
        for addr in [0, BASE - 1, BASE + IMAGE.len() as u32, 0x2000_0000, u32::MAX] {
            let r = panic_record(addr, 4, 9, 0, ST);
            assert_eq!(crash_of(&r, BASE, IMAGE), Crash::Panic { file: None, line: 9 }, "addr {addr:#x}");
        }
        // Starts inside, ends past the image end; length 0.
        assert_eq!(crash_of(&panic_record(BASE + 20, 10, 9, 0, ST), BASE, IMAGE), Crash::Panic { file: None, line: 9 });
        assert_eq!(crash_of(&panic_record(BASE + 2, 0, 9, 0, ST), BASE, IMAGE), Crash::Panic { file: None, line: 9 });
    }

    #[test]
    fn unprintable_panic_path_is_not_printed() {
        // The bytes after `src/main.rs\0`: a control byte at the start, then a non-ASCII byte inside.
        for (off, len) in [(13, 4), (14, 7), (2, 12), (15, 4)] {
            let r = panic_record(BASE + off, len, 7, 0, ST);
            assert_eq!(crash_of(&r, BASE, IMAGE), Crash::Panic { file: None, line: 7 }, "off {off} len {len}");
        }
    }
}
