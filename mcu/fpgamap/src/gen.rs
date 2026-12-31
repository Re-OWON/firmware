//! Signal generator output sequences over the register bus: the table upload (`Upload`), retune,
//! stop and the modulation writes (`mod_hw`, `mod_trigger`, the slope table of `ModRun`). The
//! output model (calibration record, settings, register values, shape tables, built-in waveforms,
//! `TablePreview`, the upload point rule `point`) is `scope_core::gen`; the modulation maths
//! (`RampTable`, `burst_regs`) is `scope_core::gen_mod`. Every fn in this file writes the `Bus`.

use crate::{Bus, regs};
use scope_core::gen::*;
use scope_core::gen_mod::*;

/// Table samples one table point (gen_jump + gen_data pair) covers: `scope_core::gen::point` reads
/// the 8 samples of its segment and the next segment's first one.
pub const SAMPLES_PER_POINT: usize = 8;
const _: () = assert!(POINTS * SAMPLES_PER_POINT == TABLE_LEN);

/// Time of one `Upload::render` slice (us): the caller's `late` turns true after it. The pass gets
/// longer by this, one more sample and, at the end of the table, `Upload::finish`; a larger value
/// makes keys and screen wait visibly longer while a table goes up.
pub const RENDER_SLICE_US: u32 = 1_200;

/// A table upload fed sample by sample (the arbitrary-wave file reader, files::arb), no table in
/// RAM: only the window of `SAMPLES_PER_POINT` + 1 samples `point` needs. Per point gen_jump just
/// before gen_data; the order: pointer 0, a placeholder at point 0, points 1..1023 as their
/// segment's last sample arrives, then (the point address wraps at 1024) the real point 0 in
/// `finish`, which needs the last segment (samples 8184..8191, 0).
#[derive(Clone, Copy)]
pub struct Upload {
    /// [0..8) = samples 8(k-1)..8k-1 of the running segment, [SAMPLES_PER_POINT] = sample 0 (the
    /// end of the last segment).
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

    /// Output stopped (gen_on 0), pointer 0, the placeholder at point 0 (overwritten by `finish`).
    pub fn start<B: Bus>(&mut self, bus: &mut B) {
        output_on(bus, false, true);
        bus.strobe(regs::CMD_GEN_RESTART);
        write_point(bus, 0, 0);
    }

    /// Table sample `i` (callers feed i = 0, 1, .. TABLE_LEN - 1 in order) = `v`; at i = 8k
    /// (k >= 1) point k is written.
    pub fn sample<B: Bus>(&mut self, bus: &mut B, i: usize, v: u16) {
        let r = i % SAMPLES_PER_POINT;
        if i == 0 {
            self.win[SAMPLES_PER_POINT] = v;
        } else if r == 0 {
            Self::put(bus, &self.win, i / SAMPLES_PER_POINT, v);
        }
        self.win[r] = v;
    }

    /// The next slice of a built-in table: samples `at..` of `g`'s shape in order until `late`
    /// (asked after each sample) is true; returns the next `at` (TABLE_LEN = all fed: `finish`
    /// follows). Of a segment without a clean jump (`Sampler::straight_to`) only the sample that is its
    /// point is computed; the last segment is fed whole, for point 0. The first slice follows
    /// `start`. `g` must be the same table for every slice of one render.
    pub fn render<B: Bus>(
        &mut self,
        bus: &mut B,
        g: &Gen,
        mut at: usize,
        mut late: impl FnMut() -> bool,
    ) -> usize {
        debug_assert!(
            g.shape.file_slot().is_none(),
            "a file slot is loaded (files::arb), not rendered"
        );
        let sampler = Sampler::new(g.shape, g.f_clamped());
        // the points up to this sample are their own samples; a slice may start on one of them
        let mut straight_to = match at.checked_sub(SAMPLES_PER_POINT) {
            Some(start) if start.is_multiple_of(SAMPLES_PER_POINT) => sampler.straight_to(start),
            _ => 0,
        };
        while at < TABLE_LEN {
            let v = sampler.at(at);
            if at != 0 && at <= straight_to {
                write_point(bus, v, 0);
                self.win[0] = v;
            } else {
                self.sample(bus, at, v);
            }
            if at >= straight_to && at.is_multiple_of(SAMPLES_PER_POINT) {
                straight_to = sampler.straight_to(at);
            }
            at += if at < straight_to { SAMPLES_PER_POINT } else { 1 };
            if late() {
                break;
            }
        }
        at
    }

    /// Point `k` of the window (`end` = the segment's last sample, 8k mod TABLE_LEN), gen_jump then
    /// gen_data.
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

    /// All TABLE_LEN samples fed: point 0 (the address wrapped to 0), then the settings of `g` and,
    /// with `on`, the output on (gen_output, gen_on, then the apply command). `on` = false leaves
    /// GEN_ON / GEN_OUTPUT untouched: a file load for a generator that is off stays off (no on /
    /// off blink on the output).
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
        write_settings(bus, &r, applied);
        if on {
            bus.set(regs::GEN_OUTPUT, 1);
            output_on(bus, true, applied.restart());
        } else {
            apply_rows(bus, applied.restart());
        }
        r
    }
}

/// The values of the generator rows the waveform phase depends on, as of the last apply command
/// (the rows are write-only). An apply restarts the phase and stops a running burst, so a write
/// that changes none of them sends no apply: an edit of the output offset alone (it moves the band
/// reference only, which acts without an apply) leaves the waveform and a running burst alone.
/// Default = the power-up value 0 of every row.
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
    /// Gain and phase step of a setting whose rows are written; its apply follows
    /// (`Upload::finish`, `retune`).
    fn settings(&mut self, r: &GenRegs) {
        self.step(r.phase, r.gain);
    }

    /// An apply of a new setting restarts the phase, except while Sweep / AM / FM runs.
    fn restart(&self) -> bool {
        !self.running
    }

    /// The generator plays the slope table.
    fn ramp(&self) -> bool {
        u16::from(self.mode) & GEN_MODE_RAMP != 0
    }

    fn step(&mut self, phase_step: u64, gain: u16) {
        (self.phase_lo, self.phase_hi) = (phase_step as u32, (phase_step >> 32) as u8);
        self.gain = gain;
    }
}

/// The apply command: the generator rows written before it (GEN_ON, phase step, mode, gain, offset,
/// burst count and period) take effect together; the burst gate goes idle; the phase restarts with
/// `restart`, else it runs on. Every function of this file that changes such a row ends here
/// (`Applied`: an unchanged setting is not applied). GEN_OUTPUT and the band rows act without it.
fn apply_rows<B: Bus>(bus: &mut B, restart: bool) {
    bus.strobe_word(regs::CMD_GEN_APPLY, if restart { APPLY_RESTART } else { 0 });
}

/// GEN_ON and every row written before it, applied.
fn output_on<B: Bus>(bus: &mut B, on: bool, restart: bool) {
    bus.set(regs::GEN_ON, u16::from(on));
    apply_rows(bus, restart);
}

/// The rows of a setting; the caller applies them. The gain is the carrier's: the slopes of a
/// running ramp belong to another start gain (AM starts below the carrier) and its sums do not
/// saturate, so the same apply ends the ramp.
fn write_settings<B: Bus>(bus: &mut B, r: &GenRegs, applied: &mut Applied) {
    if applied.ramp() {
        applied.mode &= !(GEN_MODE_RAMP as u8); // 6 bits
        bus.set(regs::GEN_MODE, applied.mode.into());
    }
    applied.settings(r);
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

/// A running generator to a setting with the same table (`same_table`; e.g. arbitrary-wave digit
/// edits): band, offset, gain and phase step only; the output stays on (no table upload, no off/on
/// gap). The apply follows only when the gain or the phase step changed (a new offset does not
/// restart the waveform) or a ramp ran (`ModRun` starts it over).
pub fn retune<B: Bus>(bus: &mut B, cal: &GenCal, g: &Gen, applied: &mut Applied) -> GenRegs {
    let r = regs(cal, g);
    let before = *applied;
    write_settings(bus, &r, applied);
    if *applied != before {
        apply_rows(bus, applied.restart());
    }
    r
}

/// Write the generator band reference code alone (the trimmed gen-off band ref,
/// `GenCal::offset_code`).
pub fn set_band_ref<B: Bus>(bus: &mut B, code: u16) {
    bus.set(regs::GEN_BAND_REF, code);
}

/// Output stopped (no record needed: before any record lookup).
pub fn stop<B: Bus>(bus: &mut B) {
    bus.set(regs::GEN_ON, 0);
    bus.set(regs::GEN_OUTPUT, 0); // 0 = disconnected
    apply_rows(bus, true);
}

/// Generator off (the fw's boot / RELOAD state): output off, band PWMs at the record's gen-off
/// values.
pub fn off<B: Bus>(bus: &mut B, gen_off: &scope_core::fe::GenOff) {
    stop(bus);
    bus.set(regs::GEN_BAND_WORD, gen_off.band_word);
    bus.set(regs::GEN_BAND_REF, gen_off.band_ref);
}

/// Begins the slope table: its start values and time rows applied with the ramp bit 0, the write
/// address at segment 0.
fn start_ramp_table<B: Bus>(bus: &mut B, table: &RampTable, applied: &mut Applied) {
    let (start, t) = (table.reached(), table.timing);
    applied.step(start.phase, start.gain);
    bus.set(regs::GEN_GAIN, start.gain);
    regs::GEN_PHASE.write(bus, start.phase);
    // count - 1 each; `RampTiming` holds 1 ..= 65536
    bus.set(regs::GEN_RAMP_CLOCKS, (t.clocks - 1) as u16);
    bus.set(regs::GEN_RAMP_TICKS, (t.ticks - 1) as u16);
    bus.set(regs::GEN_RAMP_LAST, (t.segments - 1) as u16);
    apply_rows(bus, false);
    bus.strobe(regs::CMD_GEN_RESTART);
}

/// The modulation rows for `m` on the generator `g` (None = output off). Burst: gen_burst_count,
/// period lo, period hi, gen_mode, then the apply command (it starts the gate on the new values);
/// every other mode or output off: gen_mode = 0 (plus the noise level with the output on): the ramp
/// of Sweep / AM / FM is off until `ModRun` has written its slope table. No apply when nothing
/// changed. The apply restarts the phase, except for Sweep / AM / FM and for a new noise level in
/// plain playback. Returns the gen_mode word that stays in the row.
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
    applied.mode = mode as u8; // 6 bits
    applied.running = g.is_some() && m.mode().stepped();
    let plain = (mode | u16::from(before.mode)) & MODE_NOT_PLAIN == 0 && !before.running;
    let noise_only = plain && applied.mode != before.mode;
    bus.set(regs::GEN_MODE, mode);
    if *applied != before {
        apply_rows(bus, applied.restart() && !noise_only);
    }
    mode
}

/// One manual burst start: the burst command (ignored while a burst runs). Only Burst with the
/// manual start; false = nothing written.
pub fn mod_trigger<B: Bus>(bus: &mut B, m: &GenMod) -> bool {
    if m.mode() != ModMode::Burst || !m.manual() {
        return false;
    }
    bus.strobe_word(regs::CMD_GEN_BURST, 1);
    true
}

/// What `files::arb::ArbLoad` writes to the waveform table.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TableFeed {
    #[default]
    Idle,
    /// A file: the load owns the generator rows.
    File,
    /// A built-in table; edits of the settings do not wait for its end.
    BuiltIn,
}

/// Segments of the slope table one pass writes: 16 bus words and 4 `mod_step`.
const SEGMENTS_PER_PASS: usize = 4;

/// The slope table of Sweep / AM / FM.
#[derive(Default)]
enum Ramp {
    /// Another mode, or the output off.
    #[default]
    Off,
    /// The next pass starts the table.
    Due,
    /// The table is written slice by slice, the ramp bit is 0: the output plays the start values.
    Upload(RampTable),
    /// The generator plays the table, the firmware has nothing to do.
    On,
}

/// The modulation run (fw `Acquire` holds it; the modulation's only state besides the settings):
/// the slope table's upload, the applied generator rows and the dirty / armed flags. The settings
/// `m` are the App's (`GenSettings::modulation`), the carrier `live` the live output (fw
/// `gen_live`), `feed` = the running upload of the waveform table.
#[derive(Default)]
pub struct ModRun {
    ramp: Ramp,
    /// The rows as of the last apply; every writer of the gain, phase step, mode and burst rows
    /// keeps it.
    pub applied: Applied,
    /// A generator write (set_gen / retune_gen / arb_finish) or an image load since the last sync:
    /// the pass syncs.
    dirty: bool,
    /// The settings of the last sync, which the rows and the slope table are made of; None = no
    /// sync since the image load.
    synced: Option<GenMod>,
    /// gen_mode is not 0 or Sweep / AM / FM runs (Off then writes 0 once).
    armed: bool,
}

impl ModRun {
    /// A generator write since the last sync: the pass syncs the modulation rows to the new output
    /// state.
    pub fn dirty(&mut self) {
        self.dirty = true;
    }

    /// Image load: every row is at its power-up value 0, the pass syncs.
    pub fn image_loaded(&mut self) {
        *self = ModRun { dirty: true, ..ModRun::default() };
    }

    /// The rows wait for a sync: after `dirty`, or `m` is not what the last one wrote. A `match`,
    /// no closure: fw/memory.x puts the functions of this module into the slow flash, and `pass`
    /// compares in every main-loop pass.
    #[inline(always)]
    fn sync_due(&self, m: &GenMod) -> bool {
        match &self.synced {
            Some(synced) => self.dirty || synced != m,
            None => self.dirty,
        }
    }

    /// Once per pass: a test of the state unless a sync is due or the slope table is being written.
    /// `cal` = the generator calibration (read only for the slope table).
    #[inline(always)]
    pub fn pass<B: Bus>(
        &mut self,
        bus: &mut B,
        live: Option<&Gen>,
        cal: impl FnOnce() -> Option<GenCal>,
        feed: TableFeed,
        m: &GenMod,
    ) {
        if matches!(self.ramp, Ramp::Due | Ramp::Upload(_)) || self.sync_due(m) {
            self.service(bus, live, cal, feed, m);
        }
    }

    /// The pass's modulation work, one part per pass: the sync when it is due, then the slope
    /// table: start values and time rows, its segments in slices, the ramp bit. `CMD_GEN_RESTART`
    /// clears the write address of the waveform table as well as of the slope table, so an upload
    /// of the waveform table and one of the slope table exclude each other: the slope table waits
    /// and starts over.
    #[inline(never)]
    fn service<B: Bus>(
        &mut self,
        bus: &mut B,
        live: Option<&Gen>,
        cal: impl FnOnce() -> Option<GenCal>,
        feed: TableFeed,
        m: &GenMod,
    ) {
        if feed != TableFeed::Idle && matches!(self.ramp, Ramp::Upload(_)) {
            self.ramp = Ramp::Due;
        }
        if feed == TableFeed::File {
            return;
        }
        if self.sync_due(m) {
            return self.sync(bus, live, m);
        }
        if feed == TableFeed::BuiltIn {
            return;
        }
        let (Some(g), Some(cal)) = (live, cal()) else {
            self.ramp = Ramp::Off;
            return;
        };
        match &mut self.ramp {
            Ramp::Off | Ramp::On => {}
            Ramp::Due => {
                let table = RampTable::new(&cal, g, m);
                start_ramp_table(bus, &table, &mut self.applied);
                self.ramp = Ramp::Upload(table);
            }
            Ramp::Upload(table) => {
                for _ in 0..SEGMENTS_PER_PASS {
                    let Some(words) = table.segment(&cal, g, m) else {
                        self.applied.mode |= GEN_MODE_RAMP as u8; // 6 bits
                        bus.set(regs::GEN_MODE, self.applied.mode.into());
                        apply_rows(bus, false);
                        self.ramp = Ramp::On;
                        return;
                    };
                    for w in words {
                        bus.push(regs::GEN_SLOPE, w);
                    }
                }
            }
        }
    }

    /// The modulation rows to the output state (`mod_hw`): not this map's image = no write; Off or
    /// output off = gen_mode 0 once (when armed); Sweep / AM / FM = the ramp off and its table due,
    /// the phase runs on; Burst = count, period, gen_mode (a rewrite starts no manual burst).
    #[inline(never)]
    fn sync<B: Bus>(&mut self, bus: &mut B, live: Option<&Gen>, m: &GenMod) {
        self.dirty = false;
        self.synced = Some(*m);
        self.ramp = Ramp::Off;
        // plain mode with noise still writes gen_mode
        let live = live.filter(|_| m.mode() != ModMode::Off || m.noise() != 0);
        if (live.is_none() && !self.armed) || !crate::image::Loaded::read(bus).is_match() {
            return;
        }
        let word = mod_hw(bus, live, m, &mut self.applied);
        self.armed = word != 0 || self.applied.running;
        if self.applied.running {
            self.ramp = Ramp::Due;
        }
    }

    /// One manual burst start (`mod_trigger`): only with the output on and Burst with the manual
    /// start; a pending sync runs first. false = nothing written, also while a table is fed (a file
    /// or a built-in one: the output is off, no burst comes out, and the end of the upload would
    /// end a burst gate that runs).
    #[inline(never)]
    pub fn trigger<B: Bus>(
        &mut self,
        bus: &mut B,
        live: Option<&Gen>,
        feed: TableFeed,
        m: &GenMod,
    ) -> bool {
        if feed != TableFeed::Idle {
            return false;
        }
        if self.sync_due(m) {
            self.sync(bus, live, m);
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

    /// The table of `g` written in one call: output off, every point in address order, the
    /// settings, output on. The reference the sliced upload (`Upload::render`) has to equal.
    fn apply<B: Bus>(bus: &mut B, cal: &GenCal, g: &Gen, applied: &mut Applied) -> GenRegs {
        let r = regs(cal, g);
        let f = g.f_clamped();
        output_on(bus, false, applied.restart());
        // interface v3 table upload: restart at point 0, then per point its gen_jump just before
        // its gen_data (+1 each)
        bus.strobe(regs::CMD_GEN_RESTART);
        // one Sampler for the whole table: `sample` would rebuild it for every one of the ~9216
        // `at` calls
        let sampler = Sampler::new(g.shape, f);
        for k in 0..POINTS {
            let (d, j) = point(|i| sampler.at(i), k);
            write_point(bus, d, j);
        }
        write_settings(bus, &r, applied);
        bus.set(regs::GEN_OUTPUT, 1); // 1 = output connected
        output_on(bus, true, applied.restart());
        r
    }

    #[recorded::recorded("testdata/TABLE.BIN")]
    #[test]
    fn apply_order() {
        apply_writes(&crate::test_record::device_table(), 0x1A7E);
    }

    /// The made-up record: 10848 at 1000 mV as well (5440 + 499 x 48760 / 4499 = 10848.1), 0 V =
    /// 6800 (half way between 8500 and 5100).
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
        // per point: gen_jump then gen_data, values = scope_core::gen::point of the shape's table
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
        off(&mut b, &scope_core::fe::Cal::parse(table).unwrap().gen_off);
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

    /// Wrap proof (a): the streamed upload (placeholder, points 1..1023, point 0 through the
    /// address wrap) leaves every stored point and jump flag equal to `point` over the same
    /// samples, and ends as `apply` does.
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
    /// `apply` leaves, wherever the slices end and wherever a duty, symmetry, width or edge time puts
    /// the corners; a slice ends with the sample after which its time is up. Beside the points only
    /// the segments with a corner are computed whole: a shape that needs all TABLE_LEN samples comes
    /// on about 1 s after the On key.
    #[test]
    fn rendered_upload_equals_apply() {
        let c = cal();
        const PERMILLE: [u16; 8] = [0, 1, 2, 250, 333, 500, 999, 1000];
        // samples of 122 ns at 1 kHz: no edge, one sample, a few, many, half the period
        const EDGES_NS: [u32; 6] = [0, 130, 1_000, 1_234, 100_000, 700_000];
        let mut shapes = std::vec![Shape::Sine];
        for share in PERMILLE {
            shapes.push(Shape::Square { duty: share });
            shapes.push(Shape::Ramp { symmetry: share });
            for rise_ns in EDGES_NS {
                shapes.extend(EDGES_NS.map(|fall_ns| Shape::Pulse {
                    duty: share,
                    rise_ns,
                    fall_ns,
                }));
            }
        }
        shapes.extend(Arb::ALL.map(Shape::Arb));
        shapes.extend((0..5).map(Shape::Bits));
        shapes.push(Shape::Dc);
        // a state per register: the last write of every register but the table's own (data / jump /
        // pointer)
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
            let g = Gen { shape, f_uhz: 1_000_000_000, load: Load::HighZ, ..Gen::default() };
            let mut a = RegFile::default();
            let ra = apply(&mut a, &c, &g, &mut Applied::default());
            let mut b = RegFile::default();
            let mut u = Upload::new();
            u.start(&mut b);
            let (mut at, mut samples) = (0, 0);
            while at < TABLE_LEN {
                let mut slice = 0;
                at = u.render(&mut b, &g, at, || {
                    slice += 1;
                    slice >= 13
                });
                assert!(slice == 13 || at == TABLE_LEN && slice < 13, "{shape:?}: {slice}");
                samples += slice;
            }
            let corners = match shape {
                Shape::Square { .. } | Shape::Ramp { .. } => 1,
                Shape::Pulse { .. } => 4,
                Shape::Arb(Arb::StairDn | Arb::StairUp) => 7,
                Shape::Arb(Arb::StairUd) => 15,
                Shape::Bits(_) => 124, // CAN, the longest pattern: 125 bits
                _ => 0,
            };
            // the last segment is fed whole, a corner adds the 7 samples between two points
            let most = POINTS + (corners + 1) * (SAMPLES_PER_POINT - 1);
            assert!(samples <= most, "{shape:?}: {samples} > {most}");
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

    /// The upload's end with the output off writes point 0 and the settings only: no GEN_ON /
    /// GEN_OUTPUT write.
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
        let w = b.writes();
        assert!(
            w.iter().any(|&(reg, _)| reg == regs::addr::GEN_BAND_REF),
            "the settings are written"
        );
        assert_eq!(w.last(), Some(&(regs::addr::CMD_GEN_APPLY, 1)), "the apply ends the upload");
    }

    /// Bus log: burst writes count, period lo, period hi before gen_mode; Off / output off write
    /// gen_mode 0; the apply command last; a manual trigger writes the burst command only; Sweep /
    /// AM / FM apply without a restart.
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
    }

    /// `Upload::render` never renders a file slot (debug_assert).
    #[test]
    #[should_panic(expected = "a file slot is loaded")]
    fn render_refuses_a_file_slot() {
        let g = Gen { shape: Shape::File(1), ..Gen::default() };
        Upload::new().render(&mut RegFile::default(), &g, 0, || false);
    }

    /// The image of this map answers (the sync's and the trigger's image gate,
    /// `image::Loaded::read`).
    fn scope() -> RegFile<fpga_model::Answers> {
        RegFile::with(fpga_model::Answers::new(&[
            (regs::addr::FPGA_READY, 1),
            (regs::addr::IMAGE_ID, regs::IMAGE_ID_V3),
            (regs::addr::MAP_REV, regs::MAP_REV_V3),
            (regs::addr::IMAGE_KIND, regs::image_kind::PRODUCT_WORD),
        ]))
    }

    /// What a bus log leaves in the generator: the rows, and the two tables behind the write
    /// address that `CMD_GEN_RESTART` clears for both.
    #[derive(Default)]
    struct Played {
        points: std::collections::BTreeMap<usize, u16>,
        slopes: std::vec::Vec<u16>,
        point: usize,
        mode: u16,
        gain: u16,
        /// Gain of each apply with the ramp bit 1: the base the slopes are added to.
        ramp_bases: std::vec::Vec<u16>,
    }

    fn played(writes: &[(u8, u16)]) -> Played {
        use regs::addr::*;
        let mut p = Played::default();
        for &(reg, v) in writes {
            match reg {
                CMD_GEN_RESTART => {
                    p.point = 0;
                    p.slopes.clear();
                }
                GEN_DATA => {
                    p.points.insert(p.point, v);
                    p.point = (p.point + 1) % POINTS;
                }
                GEN_SLOPE => p.slopes.push(v),
                GEN_MODE => p.mode = v,
                GEN_GAIN => p.gain = v,
                CMD_GEN_APPLY if p.mode & GEN_MODE_RAMP != 0 => p.ramp_bases.push(p.gain),
                _ => {}
            }
        }
        p
    }

    /// The table of `m` in one piece and its start values.
    fn slopes_of(g: &Gen, m: &GenMod) -> (RampTable, std::vec::Vec<u16>) {
        let (c, mut t) = (cal(), RampTable::new(&cal(), g, m));
        let start = t;
        let words = core::iter::from_fn(|| t.segment(&c, g, m)).flatten().collect();
        (start, words)
    }

    /// Settings of the three kinds of ramp; AM starts below the carrier gain.
    fn ramps() -> [GenMod; 3] {
        [ModMode::Sweep, ModMode::Am, ModMode::Fm].map(|mode| {
            let mut m = GenMod::new();
            m.set_mode(mode);
            m.set_stop_hz(5_000);
            m.set_dev_hz(5_000);
            m
        })
    }

    /// Passes until the ramp runs (at most 50).
    fn passes_until_on(r: &mut ModRun, b: &mut RegFile<fpga_model::Answers>, g: &Gen, m: &GenMod) {
        for _ in 0..50 {
            r.pass(b, Some(g), || Some(cal()), TableFeed::Idle, m);
        }
        assert!(r.applied.ramp(), "{:?}: the ramp runs", m.mode());
    }

    /// Sweep / AM / FM: after the sync the start values and time rows with the ramp bit 0, the
    /// slope table in slices, then the ramp bit; no apply restarts the phase, no pass writes more
    /// than a slice, and a running ramp costs no bus access.
    #[test]
    fn a_ramp_starts_with_its_whole_table_written_in_slices() {
        use regs::addr::*;
        let g = mg(10_000);
        for m in ramps() {
            let (mut r, mut b) = (ModRun::default(), scope());
            r.pass(&mut b, Some(&g), || Some(cal()), TableFeed::Idle, &m);
            assert!(b.log().is_empty(), "no access before an image load");
            r.image_loaded();
            let (mut log, mut passes) = (std::vec![], 0);
            while !r.applied.ramp() {
                b.clear_log();
                r.pass(&mut b, Some(&g), || Some(cal()), TableFeed::Idle, &m);
                let w = b.writes();
                assert!(w.len() <= SEGMENTS_PER_PASS * 4, "{:?}: {} writes", m.mode(), w.len());
                log.extend(w);
                passes += 1;
                assert!(passes <= 35, "sync, start, 128 segments in slices of 4, the ramp bit");
            }
            let (t, slopes) = slopes_of(&g, &m);
            let (start, time) = (t.reached(), t.timing);
            let head = [
                (GEN_MODE, 0),
                (CMD_GEN_APPLY, 0),
                (GEN_GAIN, start.gain),
                (GEN_PHASE_LO, start.phase as u16),
                (GEN_PHASE_MID, (start.phase >> 16) as u16),
                (GEN_PHASE_HI, (start.phase >> 32) as u16),
                (GEN_RAMP_CLOCKS, (time.clocks - 1) as u16),
                (GEN_RAMP_TICKS, (time.ticks - 1) as u16),
                (GEN_RAMP_LAST, (time.segments - 1) as u16),
                (CMD_GEN_APPLY, 0),
            ];
            assert_eq!(log[..head.len()], head, "{:?}", m.mode());
            assert_eq!(log[head.len()].0, CMD_GEN_RESTART);
            let words = &log[head.len() + 1..log.len() - 2];
            assert!(words.iter().all(|w| w.0 == GEN_SLOPE));
            assert_eq!(words.iter().map(|w| w.1).collect::<std::vec::Vec<_>>(), slopes);
            assert_eq!(log[log.len() - 2..], [(GEN_MODE, GEN_MODE_RAMP), (CMD_GEN_APPLY, 0)]);
            b.clear_log();
            let no_cal = || -> Option<GenCal> { panic!("the ramp runs by itself") };
            r.pass(&mut b, Some(&g), no_cal, TableFeed::Idle, &m);
            assert!(b.log().is_empty());
        }
    }

    /// Worst case of the bus writes of one pass over Sweep (linear, log, both ways), AM and FM at
    /// the shortest and the longest modulation periods, the lowest and the highest carriers: the
    /// pass that starts the table writes 10 words and a slice 16, at most 35 passes in all.
    #[test]
    fn no_ramp_pass_writes_more_than_a_slice_for_any_setting() {
        const WORDS_MAX: usize = SEGMENTS_PER_PASS * 4;
        const PASSES_MAX: usize = 35;
        let (mut words_worst, mut passes_worst) = (0, 0);
        for f_hz in [1, 1000, 10_000_000, 30_000_000] {
            for (mode, log, time_ms, rate_dhz) in [
                (ModMode::Sweep, false, 1, 0),
                (ModMode::Sweep, true, 1, 0),
                (ModMode::Sweep, false, 100_000, 0),
                (ModMode::Sweep, true, 100_000, 0),
                (ModMode::Am, false, 0, 1),
                (ModMode::Am, false, 0, 200_000),
                (ModMode::Fm, false, 0, 1),
                (ModMode::Fm, false, 0, 200_000),
            ] {
                let mut m = GenMod::new();
                m.set_mode(mode);
                m.set_log(log);
                m.set_stop_hz(30_000_000);
                m.set_dev_hz(30_000_000);
                if time_ms != 0 {
                    m.set_sweep_time_ms(time_ms);
                } else {
                    m.set_rate_dhz(rate_dhz);
                }
                let (mut r, mut b, g) = (ModRun::default(), scope(), mg(f_hz));
                r.image_loaded();
                let mut passes = 0;
                while !r.applied.ramp() {
                    b.clear_log();
                    r.pass(&mut b, Some(&g), || Some(cal()), TableFeed::Idle, &m);
                    words_worst = words_worst.max(b.writes().len());
                    passes += 1;
                    assert!(passes <= PASSES_MAX, "{mode:?} {f_hz} Hz: {passes} passes");
                }
                passes_worst = passes_worst.max(passes);
            }
        }
        std::println!("ramp passes: {words_worst} words, {passes_worst} passes at most");
        assert!(words_worst <= WORDS_MAX && words_worst > 10 && passes_worst > 30);
    }

    /// The restart command clears the write address of both tables: a built-in waveform fed over
    /// the passes while a slope table is due or half written arrives whole, and the slope table
    /// follows whole.
    #[test]
    fn the_slope_table_waits_for_a_waveform_table_and_starts_over() {
        let g = mg(10_000);
        for m in ramps() {
            for passes_before in [0, 1, 2, 10] {
                let (mut r, mut b, mut u) = (ModRun::default(), scope(), Upload::new());
                r.image_loaded();
                for _ in 0..passes_before {
                    r.pass(&mut b, Some(&g), || Some(cal()), TableFeed::Idle, &m);
                }
                u.start(&mut b);
                let mut at = 0;
                while at < TABLE_LEN {
                    let mut samples = 0;
                    at = u.render(&mut b, &g, at, || {
                        samples += 1;
                        samples == 32
                    });
                    r.pass(&mut b, Some(&g), || Some(cal()), TableFeed::BuiltIn, &m);
                }
                u.finish(&mut b, &cal(), &g, true, &mut r.applied);
                r.dirty();
                passes_until_on(&mut r, &mut b, &g, &m);
                let p = played(&b.writes());
                let sampler = Sampler::new(g.shape, g.f_clamped());
                for k in 0..POINTS {
                    let want = point(|i| sampler.at(i), k).0;
                    assert_eq!(p.points.get(&k), Some(&want), "{:?} point {k}", m.mode());
                }
                assert_eq!(p.slopes, slopes_of(&g, &m).1, "{:?} {passes_before}", m.mode());
            }
        }
    }

    /// The slopes fit the start gain of their table only: an edit and the end of a table upload,
    /// which write the carrier gain, end the running ramp with the same apply (AM would leave the
    /// 16 bits of the gain).
    #[test]
    fn no_apply_puts_the_carrier_gain_under_a_running_ramp() {
        let g = mg(10_000);
        let louder = Gen { ampl_mv: 1100, ..g };
        for m in ramps() {
            for upload in [false, true] {
                let (mut r, mut b, mut u) = (ModRun::default(), scope(), Upload::new());
                r.image_loaded();
                passes_until_on(&mut r, &mut b, &g, &m);
                if upload {
                    u.start(&mut b);
                    let mut at = 0;
                    while at < TABLE_LEN {
                        at = u.render(&mut b, &louder, at, || false);
                    }
                    b.clear_log();
                    u.finish(&mut b, &cal(), &louder, true, &mut r.applied);
                } else {
                    b.clear_log();
                    retune(&mut b, &cal(), &louder, &mut r.applied);
                }
                let w = b.writes();
                let first = |reg| w.iter().position(|x| x.0 == reg);
                assert_eq!(w[first(regs::addr::GEN_MODE).unwrap()].1, 0, "{:?}", m.mode());
                assert!(first(regs::addr::GEN_MODE) < first(regs::addr::CMD_GEN_APPLY));
                r.dirty();
                passes_until_on(&mut r, &mut b, &louder, &m);
                let start = slopes_of(&louder, &m).0.reached().gain;
                assert_eq!(played(&b.writes()).ramp_bases, [start], "{:?} {upload}", m.mode());
            }
        }
    }

    /// Settings that change without `dirty` reach the output whole: a running ramp starts over with
    /// the new mode or value, a table half written is not continued with other values, and a mode
    /// that starts or ends writes its rows.
    #[test]
    fn a_change_of_the_settings_alone_is_synced() {
        let g = mg(10_000);
        let [sweep, am, _] = ramps();
        let mut wider = sweep;
        wider.set_stop_hz(9_000);
        // 40 passes = the ramp runs, 10 = in the middle of its table
        for (from, to, passes) in
            [(sweep, am, 40), (sweep, wider, 40), (sweep, wider, 10), (GenMod::new(), am, 1)]
        {
            let what = std::format!("{:?} to {:?} after {passes}", from.mode(), to.mode());
            let (mut r, mut b) = (ModRun::default(), scope());
            r.image_loaded();
            for _ in 0..passes {
                r.pass(&mut b, Some(&g), || Some(cal()), TableFeed::Idle, &from);
            }
            b.clear_log();
            for _ in 0..40 {
                r.pass(&mut b, Some(&g), || Some(cal()), TableFeed::Idle, &to);
            }
            let p = played(&b.writes());
            assert_eq!((p.mode, p.slopes), (GEN_MODE_RAMP, slopes_of(&g, &to).1), "{what}");
        }
        // Burst ends
        let mut burst = GenMod::new();
        burst.set_mode(ModMode::Burst);
        let (mut r, mut b) = (ModRun::default(), scope());
        r.image_loaded();
        r.pass(&mut b, Some(&g), || None, TableFeed::Idle, &burst);
        assert_eq!(played(&b.writes()).mode, GEN_MODE_BURST);
        b.clear_log();
        r.pass(&mut b, Some(&g), || None, TableFeed::Idle, &GenMod::new());
        assert_eq!(b.writes()[..1], [(regs::addr::GEN_MODE, 0)]);
    }

    /// Without a calibration record no ramp starts; the pass then rests.
    #[test]
    fn no_ramp_without_a_calibration() {
        let (g, [m, ..]) = (mg(10_000), ramps());
        let (mut r, mut b) = (ModRun::default(), scope());
        r.image_loaded();
        r.pass(&mut b, Some(&g), || None, TableFeed::Idle, &m);
        r.pass(&mut b, Some(&g), || None, TableFeed::Idle, &m);
        b.clear_log();
        let no_cal = || -> Option<GenCal> { panic!("nothing is due") };
        r.pass(&mut b, Some(&g), no_cal, TableFeed::Idle, &m);
        assert!(b.log().is_empty() && !r.applied.ramp());
    }

    /// ModRun: a file load blocks every pass access; Off (or output off) after an armed run writes
    /// gen_mode 0 once, then nothing; a foreign image gets no write and no run until the next
    /// generator write.
    #[test]
    fn modrun_loading_off_and_image_gate() {
        use regs::addr::{GEN_MODE, IMAGE_ID};
        let g = mg(10_000);
        let no_step = || -> Option<GenCal> { panic!("no step is due") };
        let mut m = GenMod::new();
        m.set_mode(ModMode::Fm);
        let (mut r, mut b) = (ModRun::default(), scope());
        r.image_loaded();
        r.pass(&mut b, Some(&g), || Some(cal()), TableFeed::Idle, &m);
        assert_eq!(b.writes()[..2], [(GEN_MODE, 0), (regs::addr::CMD_GEN_APPLY, 0)]);
        b.clear_log();
        r.pass(&mut b, Some(&g), no_step, TableFeed::File, &m);
        assert!(b.log().is_empty());
        r.pass(&mut b, Some(&g), || Some(cal()), TableFeed::Idle, &m);
        assert!(!b.writes().is_empty() && b.writes_to(GEN_MODE) == 0);
        // Off, then the output off (a generator write, live None): gen_mode 0 once, then no access
        for (mode, live) in [(ModMode::Off, Some(&g)), (ModMode::Sweep, None)] {
            m.set_mode(ModMode::Fm);
            r.dirty();
            r.pass(&mut b, Some(&g), || Some(cal()), TableFeed::Idle, &m); // armed
            m.set_mode(mode);
            r.dirty();
            b.clear_log();
            r.pass(&mut b, live, no_step, TableFeed::Idle, &m);
            assert_eq!(b.writes(), [(GEN_MODE, 0), (regs::addr::CMD_GEN_APPLY, 1)]);
            b.clear_log();
            r.pass(&mut b, live, no_step, TableFeed::Idle, &m);
            assert!(b.log().is_empty());
        }
        // a foreign image: the gate reads, nothing is written, no step until a generator write
        b.rows.answer(IMAGE_ID, 0x1234);
        r.dirty();
        b.clear_log();
        r.pass(&mut b, Some(&g), no_step, TableFeed::Idle, &m);
        r.pass(&mut b, Some(&g), no_step, TableFeed::Idle, &m);
        assert!(b.writes().is_empty());
        assert_eq!(b.reads_of(IMAGE_ID), 1);
    }

    /// The noise level rides on every gen_mode write (gen_mode [5:3]): each mode's word carries it,
    /// output off writes 0, and plain mode (Off) with the output on writes the level alone (and 0
    /// once when it returns to 0).
    #[test]
    fn noise_level_rides_on_every_gen_mode_write() {
        use regs::addr::GEN_MODE;
        let g = mg(10_000);
        let nl = |k: u16| regs::gen_mode::pack(0, 0, k, 0);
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
        r.pass(&mut b, Some(&g), || None, TableFeed::Idle, &m);
        assert_eq!(b.writes_to(GEN_MODE), 0, "no noise, plain: no gen_mode write");
        for k in [3u16, 7] {
            m.set_noise(k.into());
            r.dirty();
            b.clear_log();
            r.pass(&mut b, Some(&g), || None, TableFeed::Idle, &m);
            assert_eq!(b.writes(), [(GEN_MODE, nl(k)), (regs::addr::CMD_GEN_APPLY, 0)]);
        }
        m.set_noise(0);
        r.dirty();
        b.clear_log();
        r.pass(&mut b, Some(&g), || None, TableFeed::Idle, &m);
        assert_eq!(b.writes(), [(GEN_MODE, 0), (regs::addr::CMD_GEN_APPLY, 0)]);
    }

    /// ModRun Burst: a trigger syncs a pending write first (count, period, gen_mode), then writes
    /// one burst command per trigger; a resync starts no burst; no trigger while loading, before an
    /// image load, with the output off or without the manual start.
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
        assert!(!r.trigger(&mut b, Some(&g), TableFeed::Idle, &m));
        assert!(b.log().is_empty());
        r.image_loaded();
        assert!(!r.trigger(&mut b, Some(&g), TableFeed::File, &m));
        assert!(b.log().is_empty());
        // a built-in table is being fed (GEN_ON = 0): no burst comes out, so no start is reported
        // and nothing is written (the end of the upload would end a burst gate that runs)
        assert!(!r.trigger(&mut b, Some(&g), TableFeed::BuiltIn, &m));
        assert!(b.log().is_empty());
        let (bm, apply, fire) =
            (GEN_MODE_BURST | GEN_MODE_MANUAL, (CMD_GEN_APPLY, 1), (CMD_GEN_BURST, 1));
        let br = burst_regs(&g, &m);
        assert!(r.trigger(&mut b, Some(&g), TableFeed::Idle, &m));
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
        assert!(r.trigger(&mut b, Some(&g), TableFeed::Idle, &m));
        assert!(r.trigger(&mut b, Some(&g), TableFeed::Idle, &m));
        assert_eq!(b.writes(), [fire, fire]);
        // a resync (generator write) with the same rows applies nothing and starts no burst; the
        // pass then rests
        r.dirty();
        b.clear_log();
        r.pass(
            &mut b,
            Some(&g),
            || -> Option<GenCal> { panic!("no step in Burst") },
            TableFeed::Idle,
            &m,
        );
        assert_eq!(b.writes().last(), Some(&(GEN_MODE, bm)));
        assert_eq!(b.writes_to(CMD_GEN_APPLY), 0);
        assert_eq!(b.writes_to(CMD_GEN_BURST), 0);
        b.clear_log();
        assert!(r.trigger(&mut b, Some(&g), TableFeed::Idle, &m));
        assert_eq!(b.writes(), [fire]);
        // the output off: the sync writes gen_mode 0, no trigger
        r.dirty();
        b.clear_log();
        assert!(!r.trigger(&mut b, None, TableFeed::Idle, &m));
        assert_eq!(b.writes(), [(GEN_MODE, 0), apply]);
        // no manual start: the sync writes the rows, no trigger write
        m.set_manual(false);
        r.dirty();
        b.clear_log();
        assert!(!r.trigger(&mut b, Some(&g), TableFeed::Idle, &m));
        assert_eq!(b.writes().last(), Some(&apply));
        assert_eq!((b.writes_to(GEN_MODE), b.writes_to(CMD_GEN_BURST)), (1, 0));
    }

    /// What the FPGA does with a bus log: the phase restarts at an apply command with bit 0 of its
    /// word set (fpga/scope/gen `phase_clear`), a burst stops at every apply (`gate_stop`).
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
        run.pass(b, Some(g), || Some(cal()), TableFeed::Idle, m);
        restarts(&b.writes())
    }

    /// Offset-only edits send the band reference and no apply (the waveform and a running burst go
    /// on); an amplitude or a frequency edit restarts the waveform once, also with noise; a new
    /// noise level keeps the phase.
    #[test]
    fn edits_that_keep_the_phase() {
        for noise in [0, 3] {
            let (mut run, mut b) = (ModRun::default(), scope());
            let (mut g, mut m) = (mg(10_000), GenMod::new());
            m.set_noise(noise);
            // output on: one restart by the end of the table upload, none by the pass that writes
            // the noise level
            let r = apply(&mut b, &cal(), &g, &mut run.applied);
            run.dirty();
            b.clear_log();
            run.pass(&mut b, Some(&g), || Some(cal()), TableFeed::Idle, &m);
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

    /// Burst: an offset edit does not stop a running burst (no apply); a new burst count does.
    /// After Sweep the first retune ends the ramp, with an apply.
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
        m.set_stop_hz(50_000);
        edit(&mut run, &mut b, &g, &m);
        passes_until_on(&mut run, &mut b, &g, &m);
        // while Sweep runs no edit restarts the phase: a new amplitude, a new noise level, a table
        // upload
        g.ampl_mv = 900;
        assert_eq!(edit(&mut run, &mut b, &g, &m), (0, 1), "sweep: the retune");
        m.set_noise(2);
        assert_eq!(edit(&mut run, &mut b, &g, &m).0, 0, "sweep: noise");
        b.clear_log();
        apply(&mut b, &cal(), &g, &mut run.applied);
        assert_eq!(restarts(&b.writes()), (0, 2), "sweep: table upload");
        run.dirty();
        passes_until_on(&mut run, &mut b, &g, &m);
        m.set_noise(0);
        m.set_mode(ModMode::Off);
        assert_eq!(
            edit(&mut run, &mut b, &g, &m),
            (1, 2),
            "the ramp ends, the phase runs on, then plain mode"
        );
        // an image load: the rows are 0 again, the same setting is applied
        run.image_loaded();
        assert_eq!(edit(&mut run, &mut b, &g, &m), (1, 1));
    }
}
