//! Signal generator output sequences over the register bus (the FPGA generator contract): the table
//! upload (`apply`, `Upload`), retune, stop and the modulation writes (`modulate`, `mod_hw`,
//! `mod_trigger`). The output model (calibration record, settings, register values, shape tables,
//! built-in waveforms, the file-preview table `TablePreview`, the upload point / clean-jump rule
//! `point`) is `scope_core::gen`, the pure modulation steps (`mod_step` / `burst_regs`) are
//! `scope_core::gen_mod`; both are re-exported here as `fpgamap::gen::*`. Every fn left in this
//! file writes the `Bus`.

use core::num::NonZeroU16;

use crate::{Bus, regs};
pub use scope_core::gen::*;
pub use scope_core::gen_mod::*;

/// Generator on with a setting: off while the table loads, then the settings, then on. One blocking call (Pulse 460 ms,
/// a built-in arbitrary shape 300 ms, Ramp 12 ms); the fw writes built-in tables over passes with
/// `Upload::render` instead and ends in the same table and register state. This stays the reference of that equality.
pub fn apply<B: Bus>(bus: &mut B, cal: &GenCal, g: &Gen, applied: &mut Applied) -> GenRegs {
    debug_assert!(
        g.shape.file_slot().is_none(),
        "a file slot is loaded (files::arb), not rendered"
    );
    let r = regs(cal, g);
    let f = g.f_clamped();
    output_on(bus, false, applied.restart());
    // interface v3 table upload: restart at point 0, then per point its gen_jump just before its
    // gen_data (+1 each)
    bus.strobe(regs::CMD_GEN_RESTART);
    // one Sampler for the whole table: `sample` would rebuild it for every one of the ~9216 `at` calls
    let sampler = Sampler::new(g.shape, f);
    for k in 0..POINTS {
        let (d, j) = point(|i| sampler.at(i), k);
        write_point(bus, d, j);
    }
    write_settings(bus, &r);
    applied.settings(&r);
    bus.set(regs::GEN_OUTPUT, 1); // 1 = output connected
    output_on(bus, true, applied.restart());
    r
}

/// Table samples one table point (gen_jump + gen_data pair) covers: `scope_core::gen::point` reads
/// the 8 samples of its segment and the next segment's first one.
pub const SAMPLES_PER_POINT: usize = 8;
const _: () = assert!(POINTS * SAMPLES_PER_POINT == TABLE_LEN);

/// Table points one `Upload::render` slice writes (one pass of a built-in table's upload).
pub const RENDER_POINTS: usize = 4;
/// Samples of one `Upload::render` slice.
pub const RENDER_SAMPLES: usize = RENDER_POINTS * SAMPLES_PER_POINT;

/// A table upload fed sample by sample (the arbitrary-wave file reader, files::arb), no table in
/// RAM: only the window of `SAMPLES_PER_POINT` + 1 samples `point` needs. Same words as `apply` (per point gen_jump just
/// before gen_data), other order: pointer 0, a placeholder at point 0, points 1..1023 as their
/// segment's last sample arrives, then (the point address wraps at 1024) the real point 0 in
/// `finish`, which needs the last segment (samples 8184..8191, 0).
#[derive(Clone, Copy)]
pub struct Upload {
    /// [0..8) = samples 8(k-1)..8k-1 of the running segment, [SAMPLES_PER_POINT] = sample 0 (the end of the last segment).
    win: [u16; SAMPLES_PER_POINT + 1],
}

impl Default for Upload {
    fn default() -> Self {
        Upload::new()
    }
}

impl Upload {
    pub const fn new() -> Upload {
        Upload { win: [0; SAMPLES_PER_POINT + 1] }
    }

    /// Output stopped (gen_on 0, as `apply`), pointer 0, the placeholder at point 0 (overwritten by `finish`).
    pub fn start<B: Bus>(&mut self, bus: &mut B) {
        output_on(bus, false, true);
        bus.strobe(regs::CMD_GEN_RESTART);
        write_point(bus, 0, 0);
    }

    /// Table sample `i` (callers feed i = 0, 1, .. TABLE_LEN - 1 in order) = `v`; at i = 8k (k >= 1) point k is written.
    pub fn sample<B: Bus>(&mut self, bus: &mut B, i: usize, v: u16) {
        let r = i % SAMPLES_PER_POINT;
        if i == 0 {
            self.win[SAMPLES_PER_POINT] = v;
        } else if r == 0 {
            Self::put(bus, &self.win, i / SAMPLES_PER_POINT, v);
        }
        self.win[r] = v;
    }

    /// The next slice of a built-in table: samples `at..` (at most `RENDER_SAMPLES` = `RENDER_POINTS`
    /// points, so one pass's bus writes and sample evaluations are bounded) of `g`'s shape, fed in order as the file
    /// reader does; returns the next `at` (TABLE_LEN = all fed: `finish` follows). The first slice follows `start`, and
    /// `finish` ends as `apply` does. `g` must be the same table for every slice of one render.
    pub fn render<B: Bus>(&mut self, bus: &mut B, g: &Gen, at: usize) -> usize {
        debug_assert!(
            g.shape.file_slot().is_none(),
            "a file slot is loaded (files::arb), not rendered"
        );
        let sampler = Sampler::new(g.shape, g.f_clamped());
        let end = (at + RENDER_SAMPLES).min(TABLE_LEN);
        for i in at..end {
            self.sample(bus, i, sampler.at(i));
        }
        end
    }

    /// Point `k` of the window (`end` = the segment's last sample, 8k mod TABLE_LEN), gen_jump then gen_data.
    fn put<B: Bus>(bus: &mut B, win: &[u16; SAMPLES_PER_POINT + 1], k: usize, end: u16) {
        let start = (k + POINTS - 1) % POINTS * SAMPLES_PER_POINT;
        let (d, j) = point(
            |x| match (x + TABLE_LEN - start) % TABLE_LEN {
                SAMPLES_PER_POINT => end,
                o => win[o],
            },
            k,
        );
        write_point(bus, d, j);
    }

    /// All TABLE_LEN samples fed: point 0 (the address wrapped to 0), then the settings of `g` and, with `on`, the
    /// output on, as `apply` ends. `on` = false leaves GEN_ON / GEN_OUTPUT untouched: a file load for a generator that
    /// was off stays off (no on / off blink on the output).
    pub fn finish<B: Bus>(
        &mut self,
        bus: &mut B,
        cal: &GenCal,
        g: &Gen,
        on: bool,
        applied: &mut Applied,
    ) -> GenRegs {
        Self::put(bus, &self.win, 0, self.win[SAMPLES_PER_POINT]);
        let r = regs(cal, g);
        write_settings(bus, &r);
        applied.settings(&r);
        if on {
            bus.set(regs::GEN_OUTPUT, 1);
            output_on(bus, true, applied.restart());
        } else {
            apply_rows(bus, applied.restart());
        }
        r
    }
}

/// The values of the generator rows the waveform phase depends on, as of the last apply command (the rows are write-only).
/// An apply restarts the phase and stops a running burst, so a write that changes none of them sends no apply: an edit
/// of the output offset alone (it moves the band reference only, which acts without an apply) leaves the waveform and a
/// running burst alone. Default = the power-up value 0 of every row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Applied {
    phase_lo: u32,
    period: u32,
    gain: u16,
    count: u16,
    phase_hi: u8,
    mode: u8,
    /// Sweep / AM / FM runs: no apply restarts the phase.
    running: bool,
}

/// gen_mode bits other than the noise level: 0 = plain playback.
const MODE_NOT_PLAIN: u16 = GEN_MODE_BURST | GEN_MODE_MANUAL;
/// Bit 0 of the apply command word: the phase restarts.
const APPLY_RESTART: u16 = 1;

impl Applied {
    /// Gain and phase step of a setting whose rows are written; its apply follows (`apply`, `Upload::finish`, `retune`).
    fn settings(&mut self, r: &GenRegs) {
        self.step(Some(r.phase), Some(r.gain));
    }

    /// An apply of a new setting restarts the phase, except while Sweep / AM / FM runs.
    fn restart(&self) -> bool {
        !self.running
    }

    fn step(&mut self, phase_step: Option<u64>, gain: Option<u16>) {
        if let Some(p) = phase_step {
            (self.phase_lo, self.phase_hi) = (p as u32, (p >> 32) as u8);
        }
        if let Some(g) = gain {
            self.gain = g;
        }
    }
}

/// The apply command: the generator rows written before it (GEN_ON, phase step, mode, gain, offset, burst count and
/// period) take effect together; the burst gate goes idle; the phase restarts with `restart`, else it runs on.
/// Every function of this file that changes such a row ends here (`Applied`: an unchanged setting is not applied). GEN_OUTPUT and the band rows act without it.
fn apply_rows<B: Bus>(bus: &mut B, restart: bool) {
    bus.strobe_word(regs::CMD_GEN_APPLY, if restart { APPLY_RESTART } else { 0 });
}

/// GEN_ON and every row written before it, applied.
fn output_on<B: Bus>(bus: &mut B, on: bool, restart: bool) {
    bus.set(regs::GEN_ON, u16::from(on));
    apply_rows(bus, restart);
}

/// The rows of a setting; the caller applies them.
fn write_settings<B: Bus>(bus: &mut B, r: &GenRegs) {
    bus.set(regs::GEN_BAND_WORD, r.band_word);
    bus.set(regs::GEN_BAND_REF, r.band_ref);
    bus.set(regs::GEN_GAIN, r.gain);
    regs::GEN_PHASE.write(bus, r.phase);
}

/// One table point (interface v3): its gen_jump just before its gen_data (the pointer +1 each).
fn write_point<B: Bus>(bus: &mut B, data: u16, jump: u8) {
    bus.set(regs::GEN_JUMP, u16::from(jump));
    bus.push(regs::GEN_DATA, data);
}

/// A running generator to a setting with the same table (`same_table`; e.g. arbitrary-wave digit edits): band, offset, gain
/// and phase step only; the output stays on (no table upload, no off/on gap). The apply follows only when the gain or the
/// phase step changed, so a new offset does not restart the waveform.
pub fn retune<B: Bus>(bus: &mut B, cal: &GenCal, g: &Gen, applied: &mut Applied) -> GenRegs {
    let r = regs(cal, g);
    write_settings(bus, &r);
    let before = *applied;
    applied.settings(&r);
    if *applied != before {
        apply_rows(bus, applied.restart());
    }
    r
}

/// Write the generator band reference code alone (the trimmed gen-off band ref, `GenCal::offset_code`).
pub fn set_band_ref<B: Bus>(bus: &mut B, code: u16) {
    bus.set(regs::GEN_BAND_REF, code);
}

/// Output stopped (no record needed: before any record lookup).
pub fn stop<B: Bus>(bus: &mut B) {
    bus.set(regs::GEN_ON, 0);
    bus.set(regs::GEN_OUTPUT, 0); // 0 = disconnected
    apply_rows(bus, true);
}

/// Generator off (the fw's boot / RELOAD state): output off, band PWMs at the record's gen-off values.
pub fn off<B: Bus>(bus: &mut B, gen_off: &crate::fe::GenOff) {
    stop(bus);
    bus.set(regs::GEN_BAND_WORD, gen_off.band_word);
    bus.set(regs::GEN_BAND_REF, gen_off.band_ref);
}

/// One modulation step on the running generator: GEN_GAIN and / or the phase step, then the apply command. Band, offset,
/// table and output rows stay as `apply` / `retune` left them; the phase runs on.
pub fn modulate<B: Bus>(
    bus: &mut B,
    phase_step: Option<u64>,
    gain: Option<u16>,
    applied: &mut Applied,
) {
    applied.step(phase_step, gain);
    if let Some(g) = gain {
        bus.set(regs::GEN_GAIN, g);
    }
    if let Some(p) = phase_step {
        regs::GEN_PHASE.write(bus, p);
    }
    if phase_step.is_some() || gain.is_some() {
        apply_rows(bus, false);
    }
}

/// The modulation rows for `m` on the generator `g` (None = output off).  Burst: gen_burst_count, period lo, period hi, gen_mode, then the
/// apply command (it starts the gate on the new values); every other mode or output off: gen_mode = 0 (plus the noise level with the output on).
/// No apply when nothing changed. The apply restarts the phase, except for Sweep / AM / FM and for a new noise level in plain
/// playback.
/// Returns the gen_mode word that stays in the row.
pub fn mod_hw<B: Bus>(bus: &mut B, g: Option<&Gen>, m: &GenMod, applied: &mut Applied) -> u16 {
    let before = *applied;
    let mode = match g {
        Some(g) if m.mode() == ModMode::Burst => {
            let r = burst_regs(g, m);
            bus.set(regs::GEN_BURST_COUNT, r.count);
            regs::GEN_BURST_PERIOD.write(bus, r.period);
            applied.count = r.count;
            applied.period = r.period;
            r.mode
        }
        Some(g) => burst_regs(g, m).mode,
        None => 0,
    };
    applied.mode = mode as u8; // 5 bits
    applied.running = g.is_some() && m.mode().stepped();
    let plain = (mode | u16::from(before.mode)) & MODE_NOT_PLAIN == 0 && !before.running;
    let noise_only = plain && applied.mode != before.mode;
    bus.set(regs::GEN_MODE, mode);
    if *applied != before {
        apply_rows(bus, applied.restart() && !noise_only);
    }
    mode
}

/// One manual burst start: the burst command (ignored while a burst runs). Only Burst with the manual start; false = nothing written.
pub fn mod_trigger<B: Bus>(bus: &mut B, m: &GenMod) -> bool {
    if m.mode() != ModMode::Burst || !m.manual() {
        return false;
    }
    bus.strobe_word(regs::CMD_GEN_BURST, 1);
    true
}

/// The modulation run (fw `Acquire` holds it; the modulation's only state besides the settings): the
/// time origin of sweep / AM / FM, the applied generator rows and the dirty / running / armed
/// flags. The settings `m` are the App's (`GenSettings::modulation`), the carrier `live` the live
/// output (fw `gen_live`), `loading` = a file load runs (it owns the generator rows).
#[derive(Default)]
pub struct ModRun {
    /// uptime ms of the last hardware sync (`sync`): position 0 of the sweep / AM / FM period.
    t0_ms: u32,
    /// The rows as of the last apply; every writer of the gain, phase step, mode and burst rows keeps it.
    pub applied: Applied,
    /// A generator write (set_gen / retune_gen / arb_finish) or an image load since the last sync:
    /// the pass syncs.
    dirty: bool,
    /// Sweep / AM / FM with the output on: one step per pass.
    running: bool,
    /// gen_mode is not 0 or Sweep / AM / FM runs (Off then writes 0 once).
    armed: bool,
    /// `mod_amplitude` of the settings since the last sync (every change of the output or the
    /// modulation syncs); None until the first step after it.
    amp_mv: Option<NonZeroU16>,
}

impl ModRun {
    /// A generator write since the last sync: the pass syncs the modulation rows to the new output state.
    pub fn dirty(&mut self) {
        self.dirty = true;
    }

    /// Image load: every row is at its power-up value 0, the pass syncs.
    pub fn image_loaded(&mut self) {
        self.applied = Applied::default();
        *self = ModRun { dirty: true, ..ModRun::default() };
    }

    /// Once per pass: one flag test unless a sync is due or Sweep / AM / FM runs (Off, output off and Burst
    /// leave both bits clear after the sync). `cal` = the generator calibration (read only when a step is due).
    #[inline(always)]
    pub fn pass<B: Bus>(
        &mut self,
        bus: &mut B,
        live: Option<&Gen>,
        cal: impl FnOnce() -> Option<GenCal>,
        loading: bool,
        m: &GenMod,
        ms: u32,
    ) {
        if self.dirty || self.running {
            self.service(bus, live, cal, loading, m, ms);
        }
    }

    /// The pass's modulation work: the sync after a generator write, then the time-based Sweep / AM / FM step (a pure
    /// function of ms - t0, so stalled passes resync). A step equal to the applied rows is not written, except the
    /// first one after a sync. Nothing while a file load runs (it owns the generator rows).
    #[inline(never)]
    fn service<B: Bus>(
        &mut self,
        bus: &mut B,
        live: Option<&Gen>,
        cal: impl FnOnce() -> Option<GenCal>,
        loading: bool,
        m: &GenMod,
        ms: u32,
    ) {
        if loading {
            return;
        }
        if !m.mode().stepped() {
            self.dirty = true; // the mode left the stepped set without a generator write
        }
        if self.dirty {
            self.sync(bus, live, m, ms);
        }
        if !self.running {
            return;
        }
        let (Some(g), Some(cal)) = (live, cal()) else {
            self.running = false;
            return;
        };
        let first = self.amp_mv.is_none();
        let amp_mv = *self.amp_mv.get_or_insert_with(|| mod_amplitude(&cal, g, m));
        let s = mod_step(&cal, g, m, amp_mv, ms, self.t0_ms);
        // AM moves the gain only; Sweep / FM the phase step and the flatness gain
        let (phase, gain) = ((m.mode() != ModMode::Am).then_some(s.phase), Some(s.gain));
        let mut next = self.applied;
        next.step(phase, gain);
        // the rows hold this step already: no write, no apply
        if first || next != self.applied {
            modulate(bus, phase, gain, &mut self.applied);
        }
    }

    /// The modulation rows to the output state (`mod_hw`): not this map's image = no write; Off or
    /// output off = gen_mode 0 once (when armed); Sweep / AM / FM = a new time origin, the phase runs on; Burst = count, period,
    /// gen_mode (a rewrite starts no manual burst).
    #[inline(never)]
    fn sync<B: Bus>(&mut self, bus: &mut B, live: Option<&Gen>, m: &GenMod, ms: u32) {
        self.dirty = false;
        self.running = false;
        self.amp_mv = None;
        // plain mode with noise still writes gen_mode
        let live = live.filter(|_| m.mode() != ModMode::Off || m.noise() != 0);
        if (live.is_none() && !self.armed) || !crate::image::Loaded::read(bus).is_match() {
            return;
        }
        let word = mod_hw(bus, live, m, &mut self.applied);
        self.armed = word != 0 || self.applied.running;
        if live.is_some() && m.mode().stepped() {
            self.running = true;
            self.t0_ms = ms;
        }
    }

    /// One manual burst start (`mod_trigger`): only with the output on and Burst with the manual
    /// start; a pending sync runs first. false = nothing written.
    #[inline(never)]
    pub fn trigger<B: Bus>(
        &mut self,
        bus: &mut B,
        live: Option<&Gen>,
        loading: bool,
        m: &GenMod,
        ms: u32,
    ) -> bool {
        if loading {
            return false;
        }
        if self.dirty {
            self.sync(bus, live, m, ms);
        }
        if !self.armed || live.is_none() || !crate::image::Loaded::read(bus).is_match() {
            return false;
        }
        mod_trigger(bus, m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_record::TABLE;
    use fpga_model::RegFile;

    fn mg(g_f_hz: u64) -> Gen {
        Gen {
            shape: Shape::Sine,
            f_uhz: g_f_hz * 1_000_000,
            ampl_mv: 1000,
            offset_mv: 0,
            load: Load::HighZ,
        }
    }

    fn cal() -> GenCal {
        GenCal::parse(TABLE).unwrap()
    }

    #[recorded::recorded("testdata/TABLE.BIN")]
    #[test]
    fn apply_order() {
        apply_writes(&crate::test_record::device_table(), 0x1A7E);
    }

    /// The made-up record: 10848 at 1000 mV as well (5440 + 499 x 48760 / 4499 = 10848.1), 0 V = 6800 (half way between
    /// 8500 and 5100).
    #[test]
    fn apply_order_made_up_record() {
        apply_writes(TABLE, 6800);
    }

    /// `ref_0` = the record's code for 0 V offset.
    fn apply_writes(table: &[u8], ref_0: u16) {
        let c = GenCal::parse(table).unwrap();
        let mut b = RegFile::default();
        let r = apply(
            &mut b,
            &c,
            &Gen { load: Load::HighZ, ..Gen::default() },
            &mut Applied::default(),
        );
        let w = b.writes();
        let pos = |reg: u8| w.iter().position(|&(x, _)| x == reg).unwrap();
        let data: std::vec::Vec<u16> =
            w.iter().filter(|&&(x, _)| x == regs::addr::GEN_DATA).map(|&(_, v)| v).collect();
        assert_eq!(data.len(), POINTS);
        assert_eq!((data[0], data[256]), (MID, FULL));
        assert_eq!(
            w[..3],
            [
                (regs::addr::GEN_ON, 0),
                (regs::addr::CMD_GEN_APPLY, 1),
                (regs::addr::CMD_GEN_RESTART, 0)
            ]
        );
        // per point: gen_jump then gen_data, values = gen::point of the shape's table
        let s = |i| sample(Shape::Sine, Gen::default().f_uhz, i);
        for k in 0..POINTS {
            let (d, j) = point(s, k);
            assert_eq!(
                w[3 + 2 * k..5 + 2 * k],
                [(regs::addr::GEN_JUMP, u16::from(j)), (regs::addr::GEN_DATA, d)],
                "point {k}"
            );
        }
        assert_eq!(
            w[w.len() - 3..],
            [(regs::addr::GEN_OUTPUT, 1), (regs::addr::GEN_ON, 1), (regs::addr::CMD_GEN_APPLY, 1)]
        );
        let phase = [regs::addr::GEN_PHASE_LO, regs::addr::GEN_PHASE_MID, regs::addr::GEN_PHASE_HI]
            .map(|x| u64::from(w[pos(x)].1));
        assert_eq!(phase[0] | phase[1] << 16 | phase[2] << 32, r.phase);
        assert_eq!(w[pos(regs::addr::GEN_GAIN)].1, 10848);
        // retune: the same settings without the table and without the off/on gap.
        let mut t = RegFile::default();
        assert_eq!(
            retune(
                &mut t,
                &c,
                &Gen { load: Load::HighZ, ..Gen::default() },
                &mut Applied::default()
            ),
            r
        );
        let settings = [
            regs::addr::GEN_BAND_WORD,
            regs::addr::GEN_BAND_REF,
            regs::addr::GEN_GAIN,
            regs::addr::GEN_PHASE_LO,
            regs::addr::GEN_PHASE_MID,
            regs::addr::GEN_PHASE_HI,
            regs::addr::CMD_GEN_APPLY,
        ];
        assert_eq!(t.writes().iter().map(|&(x, _)| x).collect::<std::vec::Vec<_>>(), settings);
        assert_eq!(t.writes(), settings.map(|x| w[pos(x)]));
        let g = Gen::default();
        assert!(same_table(&g, &Gen { f_uhz: 5, ampl_mv: 7, ..g }));
        assert!(!same_table(&g, &Gen { shape: Shape::Ramp { symmetry: 500 }, ..g }));
        let p = Gen { shape: Shape::Pulse { duty: 500, rise_ns: 0, fall_ns: 0 }, ..g };
        assert!(!same_table(&p, &Gen { f_uhz: 2_000_000_000, ..p }));
        let mut b = RegFile::default();
        off(&mut b, &crate::fe::Cal::parse(table).unwrap().gen_off);
        assert_eq!(
            b.writes(),
            [
                (regs::addr::GEN_ON, 0),
                (regs::addr::GEN_OUTPUT, 0),
                (regs::addr::CMD_GEN_APPLY, 1),
                (regs::addr::GEN_BAND_WORD, 0x0A8C),
                (regs::addr::GEN_BAND_REF, ref_0)
            ]
        );
    }

    /// The FPGA table after `writes`: gen_ptr sets the point address to 0, gen_jump is one-shot for
    /// the next gen_data, gen_data stores (data, jump) at the address, then address + 1 mod 1024.
    fn table_of(writes: &[(u8, u16)]) -> std::vec::Vec<Option<(u16, u8)>> {
        let (mut t, mut at, mut jump) = (std::vec![None; POINTS], 0usize, 0u8);
        for &(reg, v) in writes {
            match reg {
                regs::addr::CMD_GEN_RESTART => at = 0,
                regs::addr::GEN_JUMP => jump = v as u8,
                regs::addr::GEN_DATA => {
                    t[at] = Some((v, jump));
                    (at, jump) = ((at + 1) % POINTS, 0);
                }
                _ => {}
            }
        }
        t
    }

    /// Wrap proof (a): the streamed upload (placeholder, points 1..1023, point 0 through the address wrap)
    /// leaves every stored point and jump flag equal to `point` over the same samples, and ends as `apply` does.
    #[test]
    #[expect(
        clippy::needless_range_loop,
        reason = "the index is also a value here (sample number, address, step), so an iterator over the slice would hide the pairing the loop states"
    )]
    fn streamed_upload_wraps_to_point_0() {
        let c = cal();
        let g = Gen { load: Load::HighZ, ..Gen::default() };
        let stair = |i: usize| [0u16, 3000, 16383, 9000][(i * 7 / TABLE_LEN) % 4];
        let sine = |i| sample(Shape::Sine, 1_000_000, i);
        let square = |i| sample(Shape::Square { duty: 500 }, 1_000_000, i);
        for s in [&stair as &dyn Fn(usize) -> u16, &sine, &square] {
            let mut b = RegFile::default();
            let mut u = Upload::new();
            u.start(&mut b);
            for i in 0..TABLE_LEN {
                u.sample(&mut b, i, s(i));
            }
            let r = u.finish(&mut b, &c, &g, true, &mut Applied::default());
            let w = b.writes();
            assert_eq!(
                w[..5],
                [
                    (regs::addr::GEN_ON, 0),
                    (regs::addr::CMD_GEN_APPLY, 1),
                    (regs::addr::CMD_GEN_RESTART, 0),
                    (regs::addr::GEN_JUMP, 0),
                    (regs::addr::GEN_DATA, 0)
                ]
            );
            assert_eq!(w.iter().filter(|&&(x, _)| x == regs::addr::GEN_DATA).count(), POINTS + 1);
            // points 1..1023 in order, then point 0 last
            for k in 1..POINTS {
                let (d, j) = point(s, k);
                assert_eq!(
                    w[3 + 2 * k..5 + 2 * k],
                    [(regs::addr::GEN_JUMP, u16::from(j)), (regs::addr::GEN_DATA, d)],
                    "point {k}"
                );
            }
            let (d0, j0) = point(s, 0);
            assert_eq!(
                w[3 + 2 * POINTS..5 + 2 * POINTS],
                [(regs::addr::GEN_JUMP, u16::from(j0)), (regs::addr::GEN_DATA, d0)]
            );
            let t = table_of(&w);
            for k in 0..POINTS {
                assert_eq!(t[k], Some(point(s, k)), "stored point {k}");
            }
            // the same table and the same settings tail as apply of a shape with these samples
            assert_eq!(
                w[w.len() - 3..],
                [
                    (regs::addr::GEN_OUTPUT, 1),
                    (regs::addr::GEN_ON, 1),
                    (regs::addr::CMD_GEN_APPLY, 1)
                ]
            );
            assert_eq!(r, regs(&c, &g));
        }
        // the shapes' tables equal apply's (same table model)
        let mut a = RegFile::default();
        apply(&mut a, &c, &g, &mut Applied::default());
        let mut b = RegFile::default();
        let mut u = Upload::new();
        u.start(&mut b);
        for i in 0..TABLE_LEN {
            u.sample(&mut b, i, sample(g.shape, g.f_uhz, i));
        }
        u.finish(&mut b, &c, &g, true, &mut Applied::default());
        assert_eq!(table_of(&a.writes()), table_of(&b.writes()));
        assert_eq!(a.writes()[a.writes().len() - 8..], b.writes()[b.writes().len() - 8..]);
    }

    /// Every built-in shape fed over slices (`Upload::render`) ends in the table and the registers
    /// `apply` leaves, and no slice writes more than `RENDER_POINTS` points (one gen_jump + gen_data pair each).
    #[test]
    fn rendered_upload_equals_apply() {
        let c = cal();
        let mut shapes = std::vec![
            Shape::Sine,
            Shape::Square { duty: 300 },
            Shape::Ramp { symmetry: 250 },
            Shape::Pulse { duty: 500, rise_ns: 40, fall_ns: 100 }
        ];
        shapes.extend(Arb::ALL.map(Shape::Arb));
        shapes.extend((0..5).map(Shape::Bits));
        // a state per register: the last write of every register but the table's own (data / jump / pointer)
        let regs_of = |w: &[(u8, u16)]| {
            let mut m = std::collections::BTreeMap::new();
            for &(reg, v) in w {
                if !matches!(
                    reg,
                    regs::addr::GEN_DATA | regs::addr::GEN_JUMP | regs::addr::CMD_GEN_RESTART
                ) {
                    m.insert(reg, v);
                }
            }
            m
        };
        for shape in shapes {
            let g = Gen { shape, f_uhz: 1_000_000, load: Load::HighZ, ..Gen::default() };
            let mut a = RegFile::default();
            let ra = apply(&mut a, &c, &g, &mut Applied::default());
            let mut b = RegFile::default();
            let mut u = Upload::new();
            u.start(&mut b);
            let (mut at, mut slices, mut worst) = (0, 0, 0);
            while at < TABLE_LEN {
                let n = b.writes().len();
                at = u.render(&mut b, &g, at);
                worst = worst.max(b.writes().len() - n);
                slices += 1;
            }
            assert!(worst <= 2 * RENDER_POINTS, "{shape:?}: a slice wrote {worst} words");
            assert_eq!(slices, POINTS / RENDER_POINTS, "{shape:?}");
            assert_eq!(u.finish(&mut b, &c, &g, true, &mut Applied::default()), ra, "{shape:?}");
            assert_eq!(table_of(&a.writes()), table_of(&b.writes()), "{shape:?} table");
            assert_eq!(regs_of(&a.writes()), regs_of(&b.writes()), "{shape:?} registers");
            // the output goes on only at the end, as in apply
            let w = b.writes();
            assert_eq!(
                w[w.len() - 3..],
                [
                    (regs::addr::GEN_OUTPUT, 1),
                    (regs::addr::GEN_ON, 1),
                    (regs::addr::CMD_GEN_APPLY, 1)
                ],
                "{shape:?}"
            );
            assert_eq!(w.iter().filter(|&&(x, v)| x == regs::addr::GEN_ON && v == 1).count(), 1);
        }
    }

    /// The upload's end with the output off writes point 0 and the settings only: no GEN_ON / GEN_OUTPUT write.
    #[test]
    fn streamed_upload_can_end_with_the_output_off() {
        let (c, g) = (cal(), Gen::default());
        let (mut b, mut u) = (RegFile::default(), Upload::new());
        u.start(&mut b);
        for i in 0..TABLE_LEN {
            u.sample(&mut b, i, sample(g.shape, g.f_uhz, i));
        }
        u.finish(&mut b, &c, &g, false, &mut Applied::default());
        assert_eq!(
            b.writes().iter().filter(|&&(reg, _)| reg == regs::addr::GEN_DATA).count(),
            POINTS + 1,
            "points 1..1023, then point 0"
        );
        assert!(!b.writes().iter().any(|&(reg, _)| reg == regs::addr::GEN_OUTPUT));
        assert!(!b.writes().iter().any(|&(reg, v)| reg == regs::addr::GEN_ON && v == 1));
    }

    /// Bus log: burst writes count, period lo, period hi before gen_mode; Off / output off write gen_mode 0;
    /// the apply command last; a manual trigger writes the burst command only; Sweep / AM / FM apply without a restart.
    #[test]
    fn mod_hw_write_order_and_trigger() {
        use regs::addr::{GEN_BURST_COUNT, GEN_BURST_PERIOD_HI, GEN_BURST_PERIOD_LO, GEN_MODE};
        let g = mg(10_000);
        let mut m = GenMod::new();
        m.set_mode(ModMode::Burst);
        m.set_count(3, g.f_uhz);
        m.set_burst_period_us(1000, g.f_uhz);
        let mut b = RegFile::default();
        assert_eq!(mod_hw(&mut b, Some(&g), &m, &mut Applied::default()), GEN_MODE_BURST);
        assert_eq!(
            b.writes(),
            [
                (GEN_BURST_COUNT, 3),
                (GEN_BURST_PERIOD_LO, (124_999u32 & 0xFFFF) as u16),
                (GEN_BURST_PERIOD_HI, (124_999u32 >> 16) as u16),
                (GEN_MODE, GEN_MODE_BURST),
                (regs::addr::CMD_GEN_APPLY, 1)
            ]
        );
        // manual: each trigger is one burst command, nothing else written
        m.set_manual(true);
        let mut b = RegFile::default();
        assert_eq!(
            mod_hw(&mut b, Some(&g), &m, &mut Applied::default()),
            GEN_MODE_BURST | GEN_MODE_MANUAL
        );
        assert_eq!(
            b.writes()[3..],
            [(GEN_MODE, GEN_MODE_BURST | GEN_MODE_MANUAL), (regs::addr::CMD_GEN_APPLY, 1)]
        );
        let mut t = RegFile::default();
        assert!(mod_trigger(&mut t, &m));
        assert!(mod_trigger(&mut t, &m));
        assert_eq!(t.writes(), [(regs::addr::CMD_GEN_BURST, 1); 2]);
        // no trigger outside Burst + manual
        let mut t = RegFile::default();
        m.set_manual(false);
        assert!(!mod_trigger(&mut t, &m));
        m.set_manual(true);
        m.set_mode(ModMode::Sweep);
        assert!(!mod_trigger(&mut t, &m));
        assert!(t.writes().is_empty());
        // Sweep / AM / FM: gen_mode 0, the phase runs on
        for mode in [ModMode::Sweep, ModMode::Am, ModMode::Fm] {
            m.set_mode(mode);
            let mut b = RegFile::default();
            assert_eq!(mod_hw(&mut b, Some(&g), &m, &mut Applied::default()), 0);
            assert_eq!(b.writes(), [(GEN_MODE, 0), (regs::addr::CMD_GEN_APPLY, 0)]);
        }
        // Off, and any mode with the output off: gen_mode = 0 only
        m.set_mode(ModMode::Off);
        let mut b = RegFile::default();
        assert_eq!(mod_hw(&mut b, Some(&g), &m, &mut Applied::default()), 0);
        m.set_mode(ModMode::Burst);
        assert_eq!(mod_hw(&mut b, None, &m, &mut Applied::default()), 0);
        assert_eq!(b.writes(), [(GEN_MODE, 0), (GEN_MODE, 0)], "no row changed: no apply");
        // modulate: gain and / or the phase commit, nothing else
        let mut b = RegFile::default();
        modulate(&mut b, Some(0x12_3456_789A), Some(777), &mut Applied::default());
        modulate(&mut b, None, Some(778), &mut Applied::default());
        modulate(&mut b, Some(5), None, &mut Applied::default());
        modulate(&mut b, None, None, &mut Applied::default());
        assert_eq!(
            b.writes(),
            [
                (regs::addr::GEN_GAIN, 777),
                (regs::addr::GEN_PHASE_LO, 0x789A),
                (regs::addr::GEN_PHASE_MID, 0x3456),
                (regs::addr::GEN_PHASE_HI, 0x12),
                (regs::addr::CMD_GEN_APPLY, 0),
                (regs::addr::GEN_GAIN, 778),
                (regs::addr::CMD_GEN_APPLY, 0),
                (regs::addr::GEN_PHASE_LO, 5),
                (regs::addr::GEN_PHASE_MID, 0),
                (regs::addr::GEN_PHASE_HI, 0),
                (regs::addr::CMD_GEN_APPLY, 0),
            ]
        );
    }

    /// `apply` never renders a file slot (debug_assert).
    #[test]
    #[should_panic(expected = "a file slot is loaded")]
    fn apply_refuses_a_file_slot() {
        let cal = GenCal::parse(TABLE).unwrap();
        let mut bus = RegFile::default();
        apply(
            &mut bus,
            &cal,
            &Gen { shape: Shape::File(1), ..Gen::default() },
            &mut Applied::default(),
        );
    }

    /// The image of this map answers (the sync's and the trigger's image gate, `image::Loaded::read`).
    fn scope() -> RegFile<fpga_model::Answers> {
        RegFile::with(fpga_model::Answers::new(&[
            (regs::addr::FPGA_READY, 1),
            (regs::addr::IMAGE_ID, regs::IMAGE_ID_V3),
            (regs::addr::MAP_REV, regs::MAP_REV_V3),
            (regs::addr::IMAGE_KIND, regs::image_kind::PRODUCT),
        ]))
    }

    /// The writes of one `modulate` step.
    fn step_writes(phase: Option<u64>, gain: Option<u16>) -> std::vec::Vec<(u8, u16)> {
        let mut b = RegFile::default();
        modulate(&mut b, phase, gain, &mut Applied::default());
        b.writes()
    }

    /// One step with the amplitude of its own settings.
    fn one_step(cal: &GenCal, g: &Gen, m: &GenMod, now_ms: u32, t0_ms: u32) -> ModStep {
        mod_step(cal, g, m, mod_amplitude(cal, g, m), now_ms, t0_ms)
    }

    /// The rows of one modulation step.
    const STEP_ROWS: [u8; 4] = [
        regs::addr::GEN_GAIN,
        regs::addr::GEN_PHASE_LO,
        regs::addr::GEN_PHASE_MID,
        regs::addr::GEN_PHASE_HI,
    ];

    /// No bus write in a pass without a settings change unless the time moved the step: a second
    /// pass at the same ms writes nothing, a setting whose step is constant (AM at depth 0, a sweep to its own
    /// carrier) writes it once, and after every pass
    /// the rows are those of a run that writes each step.
    #[test]
    fn no_bus_write_in_a_pass_without_a_settings_change() {
        let (c, g) = (cal(), mg(10_000));
        for (mode, depth, f2_hz, constant) in [
            (ModMode::Sweep, 0, 50_000, false),
            (ModMode::Sweep, 0, 10_000, true),
            (ModMode::Fm, 0, 2_000, false),
            (ModMode::Am, 500, 1, false),
            (ModMode::Am, 0, 1, true),
        ] {
            let mut m = GenMod::new(); // a sweep and an AM / FM wave last 1 s
            m.set_mode(mode);
            m.set_depth(depth);
            m.set_f2_hz(f2_hz);
            let (mut r, mut b) = (ModRun::default(), scope());
            let mut all_steps = RegFile::default();
            r.image_loaded();
            r.pass(&mut b, Some(&g), || Some(cal()), false, &m, 0);
            assert_eq!(b.writes_to(regs::addr::CMD_GEN_APPLY), 2, "{mode:?}: sync, first step");
            let mut passes_with_writes = 0;
            for ms in (0..=1500).step_by(3) {
                b.clear_log();
                r.pass(&mut b, Some(&g), || Some(cal()), false, &m, ms);
                passes_with_writes += usize::from(!b.writes().is_empty());
                let s = one_step(&c, &g, &m, ms, 0);
                let phase = (mode != ModMode::Am).then_some(s.phase);
                modulate(&mut all_steps, phase, Some(s.gain), &mut Applied::default());
                for row in STEP_ROWS {
                    assert_eq!(b.written().get(row), all_steps.written().get(row), "{mode:?} {ms}");
                }
                b.clear_log();
                r.pass(&mut b, Some(&g), || Some(cal()), false, &m, ms);
                assert!(b.log().is_empty(), "{mode:?}: a second pass at {ms} ms");
            }
            assert_eq!(passes_with_writes == 0, constant, "{mode:?}");
        }
    }

    /// ModRun Sweep / AM: no image load yet = no access; the first pass after it syncs (image gate, apply without
    /// a restart, t0 = now) then steps; later passes step only (mod_step of ms - t0, no image read); a generator write
    /// (dirty) syncs again with a new t0 (no apply for an unchanged gen_mode); AM writes the gain only; no calibration ends the run.
    #[test]
    fn modrun_sweep_syncs_then_steps() {
        use regs::addr::{GEN_MODE, IMAGE_ID};
        let (c, g) = (cal(), mg(10_000));
        let mut m = GenMod::new();
        m.set_mode(ModMode::Sweep);
        m.set_f2_hz(50_000); // not the carrier: the step moves with the time
        let (mut r, mut b) = (ModRun::default(), scope());
        r.pass(&mut b, Some(&g), || Some(cal()), false, &m, 5);
        assert!(b.log().is_empty());
        r.image_loaded();
        r.pass(&mut b, Some(&g), || Some(cal()), false, &m, 100);
        let s = one_step(&c, &g, &m, 100, 100);
        assert_eq!(
            b.writes(),
            [
                std::vec![(GEN_MODE, 0), (regs::addr::CMD_GEN_APPLY, 0)],
                step_writes(Some(s.phase), Some(s.gain))
            ]
            .concat()
        );
        assert_eq!(b.reads_of(IMAGE_ID), 1);
        b.clear_log();
        r.pass(&mut b, Some(&g), || Some(cal()), false, &m, 350);
        let s = one_step(&c, &g, &m, 350, 100);
        assert_eq!(b.writes(), step_writes(Some(s.phase), Some(s.gain)));
        assert_eq!(b.reads_of(IMAGE_ID), 0);
        r.dirty();
        b.clear_log();
        r.pass(&mut b, Some(&g), || Some(cal()), false, &m, 400);
        let s = one_step(&c, &g, &m, 400, 400);
        assert_eq!(
            b.writes(),
            [std::vec![(GEN_MODE, 0)], step_writes(Some(s.phase), Some(s.gain))].concat()
        );
        m.set_mode(ModMode::Am);
        r.dirty();
        b.clear_log();
        r.pass(&mut b, Some(&g), || Some(cal()), false, &m, 500);
        let s = one_step(&c, &g, &m, 500, 500);
        assert_eq!(
            b.writes(),
            [std::vec![(GEN_MODE, 0)], step_writes(None, Some(s.gain))].concat()
        );
        // no calibration: no step, the run ends (the next pass does nothing)
        b.clear_log();
        r.pass(&mut b, Some(&g), || None, false, &m, 600);
        r.pass(&mut b, Some(&g), || -> Option<GenCal> { panic!("no step is due") }, false, &m, 700);
        assert!(b.log().is_empty());
    }

    /// ModRun: a file load blocks every pass access; Off (or output off) after an armed run writes gen_mode 0
    /// once, then nothing; a foreign image gets no write and no run until the next generator write.
    #[test]
    fn modrun_loading_off_and_image_gate() {
        use regs::addr::{GEN_MODE, IMAGE_ID};
        let g = mg(10_000);
        let no_step = || -> Option<GenCal> { panic!("no step is due") };
        let mut m = GenMod::new();
        m.set_mode(ModMode::Fm);
        let (mut r, mut b) = (ModRun::default(), scope());
        r.image_loaded();
        r.pass(&mut b, Some(&g), || Some(cal()), false, &m, 0);
        assert_eq!(b.writes()[..2], [(GEN_MODE, 0), (regs::addr::CMD_GEN_APPLY, 0)]);
        b.clear_log();
        r.pass(&mut b, Some(&g), no_step, true, &m, 10);
        assert!(b.log().is_empty());
        r.pass(&mut b, Some(&g), || Some(cal()), false, &m, 20);
        assert!(!b.writes().is_empty() && b.writes_to(GEN_MODE) == 0);
        // Off, then the output off (a generator write, live None): gen_mode 0 once, then no access
        for (mode, live) in [(ModMode::Off, Some(&g)), (ModMode::Sweep, None)] {
            m.set_mode(ModMode::Fm);
            r.dirty();
            r.pass(&mut b, Some(&g), || Some(cal()), false, &m, 30); // armed
            m.set_mode(mode);
            r.dirty();
            b.clear_log();
            r.pass(&mut b, live, no_step, false, &m, 40);
            assert_eq!(b.writes(), [(GEN_MODE, 0), (regs::addr::CMD_GEN_APPLY, 1)]);
            b.clear_log();
            r.pass(&mut b, live, no_step, false, &m, 50);
            assert!(b.log().is_empty());
        }
        // a foreign image: the gate reads, nothing is written, no step until a generator write
        b.rows.answer(IMAGE_ID, 0x1234);
        r.dirty();
        b.clear_log();
        r.pass(&mut b, Some(&g), no_step, false, &m, 60);
        r.pass(&mut b, Some(&g), no_step, false, &m, 70);
        assert!(b.writes().is_empty());
        assert_eq!(b.reads_of(IMAGE_ID), 1);
    }

    /// The noise level rides on every gen_mode write (gen_mode [5:3]): each mode's word carries it, output off writes 0, and plain mode (Off) with the output on writes the level alone (and 0 once when it
    /// returns to 0).
    #[test]
    fn noise_level_rides_on_every_gen_mode_write() {
        use regs::addr::GEN_MODE;
        let g = mg(10_000);
        let nl = |k: u16| regs::gen_mode::pack(0, 0, k);
        let mut m = GenMod::new();
        m.set_noise(5);
        for (mode, base) in [
            (ModMode::Off, 0),
            (ModMode::Sweep, 0),
            (ModMode::Am, 0),
            (ModMode::Fm, 0),
            (ModMode::Burst, GEN_MODE_BURST),
        ] {
            m.set_mode(mode);
            let mut b = RegFile::default();
            assert_eq!(
                mod_hw(&mut b, Some(&g), &m, &mut Applied::default()),
                base | nl(5),
                "{mode:?}"
            );
        }
        assert_eq!(nl(5), 5 << 2);
        // output off: 0
        let mut b = RegFile::default();
        assert_eq!(mod_hw(&mut b, None, &m, &mut Applied::default()), 0);
        // ModRun plain mode: the level alone, a level change writes again, level 0 writes 0 once
        let (mut r, mut b) = (ModRun::default(), scope());
        let mut m = GenMod::new();
        r.image_loaded();
        r.pass(&mut b, Some(&g), || None, false, &m, 0);
        assert_eq!(b.writes_to(GEN_MODE), 0, "no noise, plain: no gen_mode write");
        for k in [3u16, 7] {
            m.set_noise(k.into());
            r.dirty();
            b.clear_log();
            r.pass(&mut b, Some(&g), || None, false, &m, 10);
            assert_eq!(b.writes(), [(GEN_MODE, nl(k)), (regs::addr::CMD_GEN_APPLY, 0)]);
        }
        m.set_noise(0);
        r.dirty();
        b.clear_log();
        r.pass(&mut b, Some(&g), || None, false, &m, 20);
        assert_eq!(b.writes(), [(GEN_MODE, 0), (regs::addr::CMD_GEN_APPLY, 0)]);
    }

    /// ModRun Burst: a trigger syncs a pending write first (count, period, gen_mode), then writes one burst
    /// command per trigger; a resync starts no burst; no trigger while loading, before an image load, with the
    /// output off or without the manual start.
    #[test]
    fn modrun_burst_trigger() {
        use regs::addr::{
            CMD_GEN_APPLY, CMD_GEN_BURST, GEN_BURST_COUNT, GEN_BURST_PERIOD_HI,
            GEN_BURST_PERIOD_LO, GEN_MODE,
        };
        let g = mg(10_000);
        let mut m = GenMod::new();
        m.set_mode(ModMode::Burst);
        m.set_count(3, g.f_uhz);
        m.set_burst_period_us(1000, g.f_uhz);
        m.set_manual(true);
        let (mut r, mut b) = (ModRun::default(), scope());
        assert!(!r.trigger(&mut b, Some(&g), false, &m, 0));
        assert!(b.log().is_empty());
        r.image_loaded();
        assert!(!r.trigger(&mut b, Some(&g), true, &m, 0));
        assert!(b.log().is_empty());
        let (bm, apply, fire) =
            (GEN_MODE_BURST | GEN_MODE_MANUAL, (CMD_GEN_APPLY, 1), (CMD_GEN_BURST, 1));
        let br = burst_regs(&g, &m);
        assert!(r.trigger(&mut b, Some(&g), false, &m, 0));
        assert_eq!(
            b.writes(),
            [
                (GEN_BURST_COUNT, br.count),
                (GEN_BURST_PERIOD_LO, br.period as u16),
                (GEN_BURST_PERIOD_HI, (br.period >> 16) as u16),
                (GEN_MODE, bm),
                apply,
                fire
            ]
        );
        b.clear_log();
        assert!(r.trigger(&mut b, Some(&g), false, &m, 1));
        assert!(r.trigger(&mut b, Some(&g), false, &m, 2));
        assert_eq!(b.writes(), [fire, fire]);
        // a resync (generator write) with the same rows applies nothing and starts no burst; the pass then rests
        r.dirty();
        b.clear_log();
        r.pass(&mut b, Some(&g), || -> Option<GenCal> { panic!("no step in Burst") }, false, &m, 3);
        assert_eq!(b.writes().last(), Some(&(GEN_MODE, bm)));
        assert_eq!(b.writes_to(CMD_GEN_APPLY), 0);
        assert_eq!(b.writes_to(CMD_GEN_BURST), 0);
        b.clear_log();
        assert!(r.trigger(&mut b, Some(&g), false, &m, 4));
        assert_eq!(b.writes(), [fire]);
        // the output off: the sync writes gen_mode 0, no trigger
        r.dirty();
        b.clear_log();
        assert!(!r.trigger(&mut b, None, false, &m, 5));
        assert_eq!(b.writes(), [(GEN_MODE, 0), apply]);
        // no manual start: the sync writes the rows, no trigger write
        m.set_manual(false);
        r.dirty();
        b.clear_log();
        assert!(!r.trigger(&mut b, Some(&g), false, &m, 6));
        assert_eq!(b.writes().last(), Some(&apply));
        assert_eq!((b.writes_to(GEN_MODE), b.writes_to(CMD_GEN_BURST)), (1, 0));
    }

    /// What the FPGA does with a bus log: the phase restarts at an apply command with bit 0 of its
    /// word set (fpga/hds307s/gen `phase_clear`), a burst stops at every apply (`gate_stop`).
    /// Returns (restarts, applies).
    fn restarts(writes: &[(u8, u16)]) -> (usize, usize) {
        let applies = writes.iter().filter(|w| w.0 == regs::addr::CMD_GEN_APPLY);
        (applies.clone().filter(|w| w.1 & APPLY_RESTART != 0).count(), applies.count())
    }

    /// One edit of a running generator as the firmware does it: the retune, then the next pass.
    fn edit(
        run: &mut ModRun,
        b: &mut RegFile<fpga_model::Answers>,
        g: &Gen,
        m: &GenMod,
    ) -> (usize, usize) {
        b.clear_log();
        run.dirty();
        retune(b, &cal(), g, &mut run.applied);
        run.pass(b, Some(g), || Some(cal()), false, m, 1000);
        restarts(&b.writes())
    }

    /// Offset-only edits send the band reference and no apply (the waveform and a running burst go on); an amplitude or
    /// a frequency edit restarts the waveform once, also with noise; a new noise level keeps the phase.
    #[test]
    fn edits_that_keep_the_phase() {
        for noise in [0i64, 3] {
            let (mut run, mut b) = (ModRun::default(), scope());
            let (mut g, mut m) = (mg(10_000), GenMod::new());
            m.set_noise(noise);
            // output on: one restart by the end of the table upload, none by the pass that writes the noise level
            let r = apply(&mut b, &cal(), &g, &mut run.applied);
            run.dirty();
            b.clear_log();
            run.pass(&mut b, Some(&g), || Some(cal()), false, &m, 5);
            assert_eq!(restarts(&b.writes()).0, 0, "noise {noise}: no second restart");
            g.offset_mv = 200;
            assert_eq!(edit(&mut run, &mut b, &g, &m), (0, 0), "noise {noise}: offset");
            let row = |b: &RegFile<fpga_model::Answers>, reg: u8| {
                b.writes().iter().rfind(|w| w.0 == reg).map(|w| w.1)
            };
            assert_eq!(row(&b, regs::addr::GEN_BAND_REF), Some(regs(&cal(), &g).band_ref));
            assert_ne!(regs(&cal(), &g).band_ref, r.band_ref, "the offset moved");
            g.ampl_mv = 900;
            assert_eq!(edit(&mut run, &mut b, &g, &m), (1, 1), "noise {noise}: amplitude");
            g.f_uhz = 20_000_000_000;
            assert_eq!(edit(&mut run, &mut b, &g, &m), (1, 1), "noise {noise}: frequency");
            assert_eq!(edit(&mut run, &mut b, &g, &m), (0, 0), "noise {noise}: nothing changed");
            m.set_noise(5);
            assert_eq!(edit(&mut run, &mut b, &g, &m), (0, 1), "noise {noise} -> 5");
            // waveform: a table upload, output off and on again, each with its apply
            b.clear_log();
            g.shape = Shape::Ramp { symmetry: 500 };
            apply(&mut b, &cal(), &g, &mut run.applied);
            assert_eq!(restarts(&b.writes()), (2, 2), "noise {noise}: waveform");
        }
    }

    /// Burst: an offset edit does not stop a running burst (no apply); a new burst count does. After Sweep the first
    /// retune writes the base frequency again, with an apply (the rows hold the last step).
    #[test]
    fn edits_during_burst_and_after_sweep() {
        let (mut run, mut b) = (ModRun::default(), scope());
        let (mut g, mut m) = (mg(10_000), GenMod::new());
        m.set_mode(ModMode::Burst);
        m.set_count(3, g.f_uhz);
        assert_eq!(edit(&mut run, &mut b, &g, &m).1, 2, "settings, then the burst rows");
        g.offset_mv = 200;
        assert_eq!(edit(&mut run, &mut b, &g, &m), (0, 0), "offset");
        m.set_count(4, g.f_uhz);
        assert_eq!(edit(&mut run, &mut b, &g, &m), (1, 1), "count");
        m.set_mode(ModMode::Sweep);
        m.set_f2_hz(50_000);
        edit(&mut run, &mut b, &g, &m);
        run.pass(&mut b, Some(&g), || Some(cal()), false, &m, 1400);
        // while Sweep runs no edit restarts the phase: a new amplitude, a new noise level, a table upload
        g.ampl_mv = 900;
        assert_eq!(edit(&mut run, &mut b, &g, &m), (0, 2), "sweep: retune, then the step");
        m.set_noise(2);
        assert_eq!(edit(&mut run, &mut b, &g, &m).0, 0, "sweep: noise");
        b.clear_log();
        apply(&mut b, &cal(), &g, &mut run.applied);
        assert_eq!(restarts(&b.writes()), (0, 2), "sweep: table upload");
        run.pass(&mut b, Some(&g), || Some(cal()), false, &m, 1400); // the rows hold a step again, not the base frequency
        m.set_noise(0);
        m.set_mode(ModMode::Off);
        assert_eq!(
            edit(&mut run, &mut b, &g, &m),
            (1, 2),
            "base frequency, the phase runs on, then plain mode"
        );
        // an image load: the rows are 0 again, the same setting is applied
        run.image_loaded();
        assert_eq!(edit(&mut run, &mut b, &g, &m), (1, 1));
    }
}
