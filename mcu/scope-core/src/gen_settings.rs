//! The generator settings model: shape, frequency / period, levels at the load, symmetry, duty,
//! edges, built-in waveform, load and the open-circuit amplitude limit, with the limits that tie
//! them together. The screen (`ui::gen_screen::GenUi`), the SCPI tree and the console read and
//! write this one struct (`App::gen`); none of them owns a copy. Saved form
//! (`GenSettings::saved_bytes` / `restore`): shape, Type, frequency / period, levels, symmetry,
//! duty, edges and load; never the output state or the modulation (both power up off); a file or
//! serial test frame Type is not restored. Level limits: `mcu/scope-core/README.md`, section
//! "gen_settings".

use crate::decode;
use crate::gen::{self, Arb, FlatLimit, Gen, GenCal, Load, Shape};
pub use crate::gen_field::{FIELDS, Field, Kind};
pub use crate::gen_mod::{
    BURST_US_MAX, DEPTH_MAX, F2_HZ_MAX, GenMod, ModField, ModMode, NOISE_MAX, RATE_DHZ_MAX,
    RATE_DHZ_MIN, SWEEP_MS_MAX, SWEEP_MS_MIN,
};
use crate::num::{div_round_u, div_u128};

mod cold;
pub use cold::{load_gate, type_name};

/// The Type list: the 16 built-in waveforms (`Arb::ALL`), then ARB1..ARB8 (the files ARB1.CSV..
/// ARB8.CSV) = `arb` 16..=23, then the serial test frames UART, LIN, CAN = `arb` 24..=26 (the saved
/// number keeps its meaning; no settings-format change).
pub const TYPE_COUNT: usize = 27;
/// The Type value of file slot 1.
pub const FILE_FIRST: u8 = 16;
/// The Type value of the first serial test frame (UART).
pub const BITS_FIRST: u8 = 24;
/// The `decode::patterns::PATTERNS` index each serial test frame Type plays: UART, LIN, CAN, then
/// past the list's end (`TYPE_COUNT`; only the console's `GEN BITS<p>` sets them, a step leaves
/// them) LIN with a bad checksum and CAN with a bad CRC.
pub const BITS_PATTERN: [u8; 5] = [0, 1, 3, 2, 4];
const _: () = assert!(BITS_PATTERN.len() == decode::patterns::PATTERNS.len());

/// The Type value of the serial test frame that plays pattern `p`, if it has one.
fn bits_type(p: u8) -> Option<u8> {
    BITS_PATTERN.iter().position(|&q| q == p).map(|i| TypeEntry::Frame(i).to_u8())
}

/// One entry of the Type list (`arb` value 0..TYPE_COUNT).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TypeEntry {
    /// A built-in waveform.
    Builtin(Arb),
    /// The file slot ARB<n>, n in 1..=8.
    File(u8),
    /// A serial test frame: index into `BITS_PATTERN`.
    Frame(usize),
}

impl TypeEntry {
    /// The number of file slots.
    const FILE_SLOTS: u8 = BITS_FIRST - FILE_FIRST;

    /// The entry of a Type value; None past the frames.
    fn from_u8(v: u8) -> Option<TypeEntry> {
        match v {
            0..FILE_FIRST => Arb::ALL.get(usize::from(v)).map(|&a| TypeEntry::Builtin(a)),
            FILE_FIRST..BITS_FIRST => Some(TypeEntry::File(v - FILE_FIRST + 1)),
            _ => {
                let i = usize::from(v - BITS_FIRST);
                (i < BITS_PATTERN.len()).then_some(TypeEntry::Frame(i))
            }
        }
    }

    /// The Type value of the entry (the inverse of `from_u8`).
    fn to_u8(self) -> u8 {
        match self {
            TypeEntry::Builtin(a) => a.index(),
            TypeEntry::File(n) => FILE_FIRST + n - 1,
            TypeEntry::Frame(i) => BITS_FIRST + i as u8,
        }
    }
}

/// The shape kind and the Type value (`GenSettings::type_pair`): what a refused / failed file
/// selection can be taken back to (`type_fallback`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TypePair {
    kind: Kind,
    arb: u8,
}

impl TypePair {
    /// The pair without a remembered Type value for a shape that has no Type row (DC keeps its
    /// own).
    pub fn forget_hidden_type(self) -> TypePair {
        match self.kind {
            Kind::Sine | Kind::Square | Kind::Ramp | Kind::Pulse => TypePair { arb: 0, ..self },
            Kind::Arb | Kind::Dc => self,
        }
    }
}

/// `type_pair` of the Arb kind with built-in 0.
pub const TYPE_PAIR_ARB0: TypePair = TypePair { kind: Kind::Arb, arb: 0 };

/// The pair (`GenSettings::type_pair`) a refused / failed file selection falls back to: the pair
/// before the selection (its shape keeps playing), or built-in 0 when there is none (it equals the
/// current pair: a re-render, or the previous pair itself failed: the caller sets `prev` to the
/// result, so a second failure lands here).
pub fn type_fallback(prev: TypePair, cur: TypePair) -> TypePair {
    if prev != cur { prev } else { TYPE_PAIR_ARB0 }
}

/// What a GEN change means while an arbitrary-wave file load runs: a change that re-renders the
/// table or switches the output on / off aborts the load first (`Rerender`), a write of settings
/// only is `Refuse`d (note "Busy").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadGate {
    Go,
    Rerender,
    Refuse,
}

/// Smallest amplitude at the load (spec 0.01 Vpp).
pub const AMPL_MIN_MV: i32 = 10;
/// The (high, low) levels of the smallest amplitude at offset 0.
const MIN_LEVELS_MV: (i32, i32) = (AMPL_MIN_MV / 2, -AMPL_MIN_MV / 2);
/// Open-circuit amplitude limit until the fw sets the record's (`GenCal::max_mv`): 5 Vpp (spec, see
/// top).
pub const DEFAULT_MAX_OC_MV: u32 = 5000;
const PERIOD_MAX_NS: u64 = gen::NS_X_UHZ / gen::MIN_UHZ;
const OHM_MAX: i64 = 10_000;

/// Length of `GenSettings::saved_bytes` (a change of this layout = a new block magic in crate
/// settings): kind index, Type, f_uhz (u64), period_ns (u64), hi_mv, lo_mv (i32), symmetry, duty
/// (u16), rise_ns, fall_ns (u32), ohm (u16), High Z; little endian.
pub const GEN_SAVED_LEN: usize = 41;
/// The saved form of a `GenSettings` (`saved_bytes` / `restore`).
pub type GenSaved = [u8; GEN_SAVED_LEN];
/// Largest level magnitude a saved form may hold (mV): a larger one is not a record this code
/// wrote.
const SAVED_LEVEL_MAX: u32 = 100_000;

/// The generator values a frequency change clamps (`GenSettings::set` Freq): the frequency with its
/// period, the levels, Rise, Fall, the burst count and period and the FM Deviation (the sweep Stop
/// follows the shape alone). A sweep that steps the frequency keeps them from before Go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FreqDependent {
    pub f_uhz: u64,
    period_ns: u64,
    hi_mv: i32,
    lo_mv: i32,
    rise_ns: u32,
    fall_ns: u32,
    count: u16,
    burst_us: u32,
    dev_hz: u32,
    /// The amplitude (mV) held before DC while the shape is DC (`pre_dc_ampl`; the levels are the
    /// collapsed ones), else 0.
    dc_ampl: u16,
    /// The edge the user set last while the sweep ran: the other one gives way to it.
    edge_set: Option<Edge>,
}

/// An edge of the pulse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edge {
    Rise,
    Fall,
}

impl FreqDependent {
    pub const fn new() -> FreqDependent {
        FreqDependent {
            f_uhz: 0,
            period_ns: 0,
            hi_mv: 0,
            lo_mv: 0,
            rise_ns: 0,
            fall_ns: 0,
            count: 0,
            burst_us: 0,
            dev_hz: 0,
            dc_ampl: 0,
            edge_set: None,
        }
    }
}

impl From<u64> for FreqDependent {
    /// The frequency alone (uHz), the rest empty.
    fn from(f_uhz: u64) -> Self {
        FreqDependent { f_uhz, ..FreqDependent::new() }
    }
}

impl From<&GenSettings> for FreqDependent {
    fn from(g: &GenSettings) -> Self {
        g.freq_dependent()
    }
}

impl Default for FreqDependent {
    fn default() -> Self {
        FreqDependent::new()
    }
}

/// Generator settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GenSettings {
    pub kind: Kind,
    /// Frequency and period are both kept: each is exact while it is the edited one, the other is
    /// derived.
    f_uhz: u64,
    period_ns: u64,
    /// High / low level at the load (mV): amplitude = hi - lo, offset = (hi + lo) / 2.
    hi_mv: i32,
    lo_mv: i32,
    symmetry: u16,
    duty: u16,
    /// The amplitude (mV) held while the kind is DC (0 = none): `set_kind` gives it back on leaving
    /// DC. RAM only: the saved form (41 B) has no room, so a DC record restored at boot and then
    /// left keeps the minimum amplitude.
    pre_dc_ampl: u16,
    rise_ns: u32,
    fall_ns: u32,
    arb: u8,
    ohm: u16,
    high_z: bool,
    /// The record the limit comes from (`set_cal`): its flatness lowers the limit at high
    /// frequencies (`GenCal::max_mv_at`).
    cal: Option<FlatLimit>,
    /// The output is on (Run/Stop, SCPI :OUTPut).
    pub on: bool,
    /// Sweep / AM / FM / burst (default Off).
    modulation: GenMod,
}

impl Default for GenSettings {
    fn default() -> Self {
        GenSettings::new()
    }
}

/// A level field value (mV) in 32 bits; one past them is far outside every level limit.
fn level_mv(v: i64) -> i32 {
    v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

impl GenSettings {
    /// Power-on state. Out of line: run at start and on a recall only, one copy instead of one per
    /// caller.
    #[inline(never)]
    pub const fn new() -> GenSettings {
        GenSettings {
            kind: Kind::Sine,
            f_uhz: 1_000_000_000,
            period_ns: 1_000_000,
            hi_mv: 500,
            lo_mv: -500,
            pre_dc_ampl: 0,
            symmetry: 500,
            duty: 500,
            rise_ns: 0,
            fall_ns: 0,
            arb: 0,
            ohm: 50,
            high_z: false,
            cal: None,
            on: false,
            modulation: GenMod::new(),
        }
    }

    pub fn shape(&self) -> Shape {
        match self.kind {
            Kind::Sine => Shape::Sine,
            // Manual p26: the square menu has no duty (the pulse has).
            Kind::Square => Shape::Square { duty: 500 },
            Kind::Ramp => Shape::Ramp { symmetry: self.symmetry },
            Kind::Pulse => {
                Shape::Pulse { duty: self.duty, rise_ns: self.rise_ns, fall_ns: self.fall_ns }
            }
            Kind::Dc => Shape::Dc,
            Kind::Arb => match TypeEntry::from_u8(self.arb) {
                Some(TypeEntry::File(n)) => Shape::File(n),
                Some(TypeEntry::Frame(i)) => Shape::Bits(BITS_PATTERN[i]),
                Some(TypeEntry::Builtin(a)) => Shape::Arb(a),
                None => Shape::Arb(Arb::ALL[0]),
            },
        }
    }
    /// The file slot (1..=8) the Type row holds, if the shape is an Arb whose Type is ARB<n> (`arb`
    /// 16..=23). A Gen of a file slot is loaded from its file (files::arb), never rendered by
    /// `gen::apply`.
    pub fn file_slot(&self) -> Option<u8> {
        match TypeEntry::from_u8(self.arb) {
            Some(TypeEntry::File(n)) if self.kind == Kind::Arb => Some(n),
            _ => None,
        }
    }
    /// The (shape kind, Type value) pair.
    pub const fn type_pair(&self) -> TypePair {
        TypePair { kind: self.kind, arb: self.arb }
    }
    /// Put the pair back (`type_fallback`); the frequency follows the shape's limit.
    pub fn set_type_pair(&mut self, p: TypePair) {
        self.arb = p.arb;
        self.put_kind(p.kind);
    }

    pub fn f_uhz(&self) -> u64 {
        self.f_uhz
    }
    pub fn period_ns(&self) -> u64 {
        self.period_ns
    }
    /// The Type value: the built-in waveform (`Arb::ALL`) 0..=15, the file slot ARB<n> = 15 + n, or
    /// a serial test frame (`BITS_FIRST`..; `TYPE_COUNT`).
    pub fn arb(&self) -> u8 {
        self.arb
    }

    /// Select a shape (F1 / SCPI :FUNCtion): `put_kind`, and Arb with a serial test frame Type
    /// takes the frame's bit rate.
    pub fn set_kind(&mut self, k: Kind) {
        self.put_kind(k);
        self.sync_serial_rate();
    }

    /// The shape without the serial bit rate (`take` / `set_type_pair` put a state back): the
    /// frequency follows its limit. DC: the amplitude collapses to its minimum around the offset
    /// (so the offset has its full range, peak - 5 mV; the amplitude / High / Low sets are refused
    /// while DC) and the modulation goes Off with its noise. Leaving DC gives back the amplitude
    /// held before it (centred on the current offset, clamped by the limits).
    #[cfg_attr(target_os = "none", optimize(size))] // cold: runs per shape select or load
    fn put_kind(&mut self, k: Kind) {
        let was_dc = self.kind == Kind::Dc;
        let held =
            if was_dc { self.pre_dc_ampl } else { self.ampl().min(i32::from(u16::MAX)) as u16 };
        self.kind = k;
        if self.f_uhz > self.shape().max_uhz() {
            // the new shape's limit cuts the frequency; else the exact period stays
            self.set(Field::Freq, self.f_uhz as i64);
        }
        self.reclamp_f2();
        self.reclamp_levels(); // the amplitude limit depends on the shape
        if was_dc && k != Kind::Dc && held != 0 {
            self.set(Field::Ampl, i64::from(held));
            self.pre_dc_ampl = 0;
        }
        if k == Kind::Dc {
            if !was_dc {
                self.pre_dc_ampl = held;
            }
            self.modulation.set_mode(ModMode::Off);
            self.modulation.set_noise(0);
            self.collapse_to_dc_levels();
        }
    }

    /// The levels DC has: the minimum amplitude around the offset.
    pub(crate) fn collapse_to_dc_levels(&mut self) {
        let o = self.get(Field::Offset);
        (self.hi_mv, self.lo_mv) = MIN_LEVELS_MV;
        self.set(Field::Offset, o);
    }

    /// Take a setting made elsewhere (console `GEN`): shape, frequency, levels and load, clamped to
    /// the limits of the loaded calibration (`set_cal`) like a key; `gen()` is what then goes to
    /// the generator.
    pub fn take(&mut self, g: &Gen) {
        match g.load {
            Load::HighZ => self.high_z = true,
            Load::Ohm(r) => {
                self.high_z = false;
                self.set(Field::Ohm, i64::from(r));
            }
        }
        self.put_kind(match g.shape {
            Shape::Sine => Kind::Sine,
            Shape::Square { .. } => Kind::Square,
            Shape::Ramp { .. } => Kind::Ramp,
            Shape::Pulse { .. } => Kind::Pulse,
            Shape::Arb(_) | Shape::File(_) | Shape::Bits(_) => Kind::Arb,
            Shape::Dc => Kind::Dc,
        });
        self.set(Field::Freq, g.f_uhz as i64);
        match g.shape {
            Shape::Ramp { symmetry } => {
                self.set(Field::Symmetry, i64::from(symmetry));
            }
            Shape::Pulse { duty, rise_ns, fall_ns } => {
                self.set(Field::Duty, i64::from(duty));
                self.set(Field::Rise, i64::from(rise_ns));
                self.set(Field::Fall, i64::from(fall_ns));
            }
            Shape::Arb(a) => {
                self.set(Field::Type, i64::from(TypeEntry::Builtin(a).to_u8()));
            }
            Shape::File(n) => {
                let slot = TypeEntry::File(n.clamp(1, TypeEntry::FILE_SLOTS));
                self.set(Field::Type, i64::from(slot.to_u8()));
            }
            // the frequency is the caller's (the Type row's selection sets table_hz, a console GEN
            // keeps its own)
            Shape::Bits(p) => {
                if let Some(t) = bits_type(p) {
                    self.arb = t;
                }
            }
            Shape::Sine | Shape::Square { .. } | Shape::Dc => {}
        }
        // centred first, so the amplitude has its full range; then the offset moves within the
        // limits
        (self.hi_mv, self.lo_mv) = MIN_LEVELS_MV;
        self.reclamp_levels();
        self.set(Field::Ampl, i64::from(g.ampl_mv));
        self.set(Field::Offset, i64::from(g.offset_mv));
    }

    /// Load High Z (true) or the Ohm value (F2 on the Load row / SCPI :FUNCtion:LOAD).
    pub fn set_high_z(&mut self, on: bool) {
        self.high_z = on;
        self.reclamp_levels();
    }

    pub fn high_z(&self) -> bool {
        self.high_z
    }

    /// The open-circuit amplitude limit (the record's, lowered where its flatness correction would
    /// overflow the gain word): the minimum of `GenCal::max_mv_at` over the frequencies the mode
    /// reaches (`gen_mod::mod_reach`: the carrier; Sweep fc..f2; FM fc +/- deviation), because the
    /// output amplitude is one constant for the whole mode. Evaluated at the ends and the flatness
    /// knots inside the range (`FlatLimit::max_mv_in`).
    pub fn max_oc_mv(&self) -> u32 {
        let mv = self.cal.map_or(DEFAULT_MAX_OC_MV, |c| {
            let (lo, hi) =
                crate::gen_mod::mod_reach(self.f_uhz, self.shape().max_uhz(), &self.modulation);
            c.max_mv_in(lo, hi)
        });
        mv.max(2 * AMPL_MIN_MV as u32)
    }

    /// The generator record the limits come from: `GenCal::max_mv`, and `GenCal::max_mv_at` at the
    /// frequency; levels re-clamped (also on every later frequency change).
    pub fn set_cal(&mut self, cal: &GenCal) {
        self.set_limit(cal.flat_limit());
    }

    /// `set_cal` from the small value (copying the limit between settings).
    pub fn set_limit(&mut self, cal: FlatLimit) {
        self.cal = Some(cal);
        self.reclamp_levels();
    }

    /// The record `set_cal` took.
    pub fn cal(&self) -> Option<FlatLimit> {
        self.cal
    }

    /// Half the largest amplitude at the load (mV).
    #[cfg_attr(target_os = "none", optimize(size))] // off the hot path: size
    pub fn peak_mv(&self) -> i32 {
        // max_oc_mv is at most a u16
        (self.load().at_load_max(self.max_oc_mv()) / 2) as i32
    }

    /// High - low (mV).
    fn ampl(&self) -> i32 {
        self.hi_mv - self.lo_mv
    }

    /// High + low: twice the offset (mV).
    fn centre(&self) -> i32 {
        self.hi_mv + self.lo_mv
    }

    /// The centre (hi + lo, half mV units) for amplitude `a`: hi and lo are whole mV, so c + a must
    /// be even. An odd c + a moves the centre by one half mV inside the shown Offset's bucket
    /// (`get`: half a mV rounds toward zero, so the bucket holds both parities): an even centre
    /// away from zero, an odd one toward zero. The shown Offset never changes and a later step
    /// undoes the move.
    fn centre_for(c: i32, a: i32) -> i32 {
        if (c + a) & 1 == 0 {
            c
        } else if c & 1 == 0 {
            c + if c < 0 { -1 } else { 1 }
        } else {
            c - c.signum()
        }
    }
    /// The largest offset magnitude (mV) the amplitude leaves (peak - amplitude / 2, half a mV
    /// rounded down as `get` shows it).
    pub fn offset_room(&self) -> u32 {
        (self.peak_mv() - (self.ampl() + 1) / 2).max(0) as u32
    }
    /// The load the levels are set for.
    fn load(&self) -> Load {
        if self.high_z { Load::HighZ } else { Load::Ohm(self.ohm) }
    }
    /// The load in Ohm (None = High Z).
    pub fn load_ohm(&self) -> Option<u16> {
        (!self.high_z).then_some(self.ohm)
    }

    /// An Arb kind holding a serial test frame Type plays it at its bit rate when the table repeats
    /// at `table_hz`; the Freq row stays editable afterwards. Applied when the Type is set and when
    /// the kind becomes Arb.
    fn sync_serial_rate(&mut self) {
        if let (Kind::Arb, Some(TypeEntry::Frame(i))) = (self.kind, TypeEntry::from_u8(self.arb)) {
            let pat = &decode::patterns::PATTERNS[usize::from(BITS_PATTERN[i])];
            self.set(Field::Freq, i64::from(pat.table_hz()) * 1_000_000);
        }
    }

    /// The room the two edges share (ns): the 50 % points are `width` apart, so Rise + Fall is at
    /// most twice the shorter of the high and the low part of the period (what `Sampler::new` needs
    /// not to move the falling edge).
    fn edge_room_ns(&self) -> u64 {
        let width = u64::from(self.duty) * self.period_ns / 1000;
        2 * width.min(self.period_ns - width)
    }

    /// An edge alone is at most half a period and the room of both edges.
    fn edge_max_ns(&self) -> i64 {
        (self.period_ns / 2).min(self.edge_room_ns()).min(u64::from(u32::MAX)) as i64
    }

    /// The Duty (Width) and the period lead, the edges follow: both edges are cut to half a period
    /// and, when together they are wider than `edge_room_ns`, to their share of it. Called by every
    /// set that moves the period or the Duty, so the edges shown are the edges on the output.
    fn reclamp_edges(&mut self) {
        let half = (self.period_ns / 2).min(u64::from(u32::MAX)) as u32;
        let (rise, fall) = (self.rise_ns.min(half), self.fall_ns.min(half));
        let (room, sum) = (self.edge_room_ns(), u64::from(rise) + u64::from(fall));
        let share = |e: u32| -> u32 {
            if sum <= room {
                e
            } else {
                div_u128(u128::from(e) * u128::from(room), u128::from(sum)) as u32
            }
        };
        (self.rise_ns, self.fall_ns) = (share(rise), share(fall));
    }

    /// What an edge of `edge_ns` leaves of the other one, `other_ns` (the edge set last is the one
    /// the caller meant, so a SCPI message or a recall that sets Duty, Rise, Fall in any order ends
    /// on its values when they fit).
    fn beside_edge(&self, edge_ns: u32, other_ns: u32) -> u32 {
        let left = self.edge_room_ns().saturating_sub(u64::from(edge_ns));
        u64::from(other_ns).min(left) as u32
    }

    /// Invariant: the burst count fits the carrier (`burst_max_count`) and the burst period is >=
    /// its carrier-derived minimum (`GenMod::burst_min_us`), in every mode (it is its own field, so
    /// entering Burst finds it valid). A carrier change (the one place: `set` Freq / Period, so
    /// console `GEN`, SCPI, the keys, `set_kind` and `take` all pass here) clamps the period UP,
    /// like a Cycles step does on the screen (N cycles of a longer carrier period need a longer
    /// burst period). A Manual burst keeps its (hidden) period valid too.
    fn reclamp_burst_period(&mut self) {
        let f = self.f_uhz;
        self.modulation.fit_to_carrier(f);
    }

    /// The noise level 0..=`NOISE_MAX` (0 = off).
    #[inline(always)]
    pub fn noise(&self) -> u8 {
        self.modulation.noise()
    }
    #[inline(always)]
    pub fn set_noise(&mut self, k: i32) {
        if self.kind != Kind::Dc {
            self.modulation.set_noise(k);
        }
    }
    /// The noise of level `k` in uV peak-to-peak at the load (`gen::noise_uvpp`): the level's DAC
    /// codes x the open-circuit uV per code of the band the current amplitude uses, at the set
    /// load. The noise is added after the gain, so it does not follow the amplitude except by the
    /// band (band 0 below the top band's first amplitude, else the top band).
    #[inline(always)]
    pub fn noise_uvpp(&self, k: u8) -> u32 {
        gen::noise_uvpp(self.cal.as_ref(), self.load(), i64::from(self.ampl()), k)
    }

    /// Set the modulation mode (Mod row keys, SCPI `:MODulation:TYPE`, console `GEN MOD`): the mode
    /// only (the sweep time and the burst period are kept); the levels are re-clamped to the mode's
    /// amplitude limit.
    pub fn set_mod_mode(&mut self, mode: ModMode) {
        if self.kind == Kind::Dc {
            return; // DC has no modulation (the constant table carries nothing to modulate)
        }
        self.modulation.set_mode(mode);
        self.reclamp_f2();
        self.reclamp_levels(); // the limit depends on the frequencies the mode reaches
    }

    /// Sweep / AM / FM / burst (default Off).
    #[inline(always)]
    pub fn modulation(&self) -> &GenMod {
        &self.modulation
    }

    /// Take a whole modulation (console `GEN MOD`); the levels as in `set_mod`.
    pub fn set_modulation(&mut self, m: GenMod) {
        if self.kind == Kind::Dc {
            return; // as set_mod_mode: DC has no modulation
        }
        self.modulation = m;
        self.reclamp_f2();
    }

    pub fn set_mod_log(&mut self, on: bool) {
        self.modulation.set_log(on);
    }

    /// The burst starts by hand; its (hidden) period is kept.
    pub fn set_mod_manual(&mut self, on: bool) {
        self.modulation.set_manual(on);
    }

    /// A key step of `step` units on a modulation field, the levels re-clamped; true = the setting
    /// changed. FM keeps the deviation inside the shape's range. The burst period has Manual below
    /// its shortest value: a step down past it turns Manual on; from Manual, Up goes back to the
    /// kept period and Down stays.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn step_mod(&mut self, f: ModField, step: i64) -> bool {
        let before = self.modulation;
        let mut want = self.modulation.get(f) + step;
        match f {
            ModField::Dev | ModField::Stop => want = want.min(i64::from(self.f2_limit_hz(f))),
            ModField::Period if self.modulation.manual() => {
                if step < 0 {
                    return false;
                }
                self.modulation.set_manual(false);
                want -= step;
            }
            ModField::Period if want < i64::from(self.modulation.burst_min_us(self.f_uhz)) => {
                self.modulation.set_manual(true);
                return true;
            }
            _ => {}
        }
        self.set_mod(f, want);
        let changed = self.modulation != before;
        if changed {
            self.reclamp_levels(); // a new sweep stop / FM deviation moves the amplitude limit
        }
        changed
    }

    /// The values a frequency change clamps (`set` Freq).
    pub fn freq_dependent(&self) -> FreqDependent {
        FreqDependent {
            f_uhz: self.f_uhz,
            period_ns: self.period_ns,
            hi_mv: self.hi_mv,
            lo_mv: self.lo_mv,
            rise_ns: self.rise_ns,
            fall_ns: self.fall_ns,
            count: self.modulation.count(),
            burst_us: self.modulation.burst_period_us(),
            dev_hz: self.modulation.dev_hz(),
            dc_ampl: if self.kind == Kind::Dc { self.pre_dc_ampl } else { 0 },
            edge_set: None,
        }
    }

    /// The saved form (layout: `GEN_SAVED_LEN`). The shape is the `Kind::ALL` index, so a later
    /// kind (an index this build does not know) restores as the power-up shape instead of rejecting
    /// the block.
    // cold: per pass in the saver's note, never per sample
    #[cfg_attr(target_os = "none", optimize(size))]
    pub fn saved_bytes(&self) -> GenSaved {
        let mut b = [0u8; GEN_SAVED_LEN];
        b[0] = self.kind.index();
        b[1] = self.arb;
        b[2..10].copy_from_slice(&self.f_uhz.to_le_bytes());
        b[10..18].copy_from_slice(&self.period_ns.to_le_bytes());
        b[18..22].copy_from_slice(&self.hi_mv.to_le_bytes());
        b[22..26].copy_from_slice(&self.lo_mv.to_le_bytes());
        b[26..28].copy_from_slice(&self.symmetry.to_le_bytes());
        b[28..30].copy_from_slice(&self.duty.to_le_bytes());
        b[30..34].copy_from_slice(&self.rise_ns.to_le_bytes());
        b[34..38].copy_from_slice(&self.fall_ns.to_le_bytes());
        b[38..40].copy_from_slice(&self.ohm.to_le_bytes());
        b[40] = u8::from(self.high_z);
        b
    }

    /// Take a saved form (`saved_bytes`) at power-up: every value through the limits a key edit has
    /// (the record's limit comes later with `set_cal`, which re-clamps the levels). Not restored:
    /// the output state and the modulation (as they are), a file or serial test frame Type and an
    /// unknown kind index (the shape and Type stay as they are). false = a field no build writes
    /// (High Z flag not 0/1, levels inverted or out of range): nothing changed.
    #[cfg_attr(target_os = "none", optimize(size))] // cold: once at boot
    pub fn restore(&mut self, b: &GenSaved) -> bool {
        let u16_at = |i: usize| i64::from(u16::from_le_bytes([b[i], b[i + 1]]));
        let u32_at = |i: usize| i64::from(u32::from_le_bytes(b[i..i + 4].try_into().unwrap()));
        let i32_at = |i: usize| i32::from_le_bytes(b[i..i + 4].try_into().unwrap());
        let u64_at = |i: usize| {
            u64::from_le_bytes(b[i..i + 8].try_into().unwrap()).min(i64::MAX as u64) as i64
        };
        let (hi, lo) = (i32_at(18), i32_at(22));
        if b[40] > 1
            || hi.unsigned_abs() > SAVED_LEVEL_MAX
            || lo.unsigned_abs() > SAVED_LEVEL_MAX
            || hi - lo < AMPL_MIN_MV
        {
            return false;
        }
        self.high_z = b[40] == 1;
        self.pre_dc_ampl = 0; // a DC record leaves DC at the minimum amplitude (see the field)
        self.set(Field::Ohm, u16_at(38));
        // a file / serial test frame Type needs its file or bit rate: an Arb with one keeps the
        // power-up shape and Type. Another kind never plays its Type (it stays from the last Arb,
        // e.g. console `GEN BITS0` then `GEN SIN`): the shape restores and the Type stays the
        // power-up one
        if let Some(k) = Kind::from_index(b[0]) {
            let built_in_type = b[1] < FILE_FIRST;
            if built_in_type || k != Kind::Arb {
                self.kind = k;
            }
            if built_in_type {
                self.arb = b[1];
            }
        }
        // the frequency first (its period follows), then the period: equal to the derived one when
        // the frequency was the edited value, else it sets the period exactly and derives the same
        // frequency
        self.set(Field::Freq, u64_at(2));
        let period = u64_at(10);
        if self.period_ns as i64 != period {
            self.set(Field::Period, period);
        }
        self.set(Field::Symmetry, u16_at(26));
        self.set(Field::Duty, u16_at(28));
        self.set(Field::Rise, u32_at(30));
        self.set(Field::Fall, u32_at(34));
        (self.hi_mv, self.lo_mv) = (hi, lo);
        self.reclamp_levels();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_record::{TABLE, device_table};
    use recorded::recorded;

    /// `AMPL_MIN_MV` as a field value.
    const AMPL_MIN: i64 = AMPL_MIN_MV as i64;

    fn arb_with(v: i64) -> GenSettings {
        let mut s = GenSettings::new();
        s.set_kind(Kind::Arb);
        s.set(Field::Type, v);
        s
    }

    /// `Kind::index` is the saved position in `Kind::ALL`, and `from_index` reads it back.
    #[test]
    fn kind_index_round_trips() {
        for (i, k) in Kind::ALL.iter().enumerate() {
            assert_eq!((usize::from(k.index()), Kind::from_index(i as u8)), (i, Some(*k)));
        }
        assert_eq!(Kind::from_index(Kind::ALL.len() as u8), None);
    }

    /// DC takes its level from Offset only: `set` of Ampl / High / Low says it refused.
    #[test]
    fn dc_refuses_the_pulse_levels_and_says_so() {
        let mut s = GenSettings::new();
        assert!(s.set(Field::Ampl, 2000));
        s.set_kind(Kind::Dc);
        let before = s;
        for f in [Field::Ampl, Field::High, Field::Low] {
            assert!(!s.set(f, 1234), "{f:?}");
        }
        assert_eq!(s, before);
        assert!(s.set(Field::Offset, 100));
    }

    /// The Type list = the 16 built-in names, then ARB1..ARB8 = 16..=23, then UART / LIN / CAN =
    /// 24..=26 in the existing `arb: u8`.
    #[test]
    fn type_list_has_27_entries_in_order() {
        assert_eq!(TYPE_COUNT, 27);
        assert_eq!([type_name(24), type_name(25), type_name(26)], ["UART", "LIN", "CAN"]);
        for v in 0..16u8 {
            assert_eq!(type_name(v), Arb::ALL[usize::from(v)].name());
        }
        for n in 1..=8u8 {
            let want = ["ARB1", "ARB2", "ARB3", "ARB4", "ARB5", "ARB6", "ARB7", "ARB8"]
                [usize::from(n - 1)];
            assert_eq!(type_name(FILE_FIRST + n - 1), want);
        }
        // the set wraps around the 27 entries
        assert_eq!(arb_with(27).arb(), 0);
        assert_eq!(arb_with(-1).arb(), 26);
        assert_eq!(arb_with(16).arb(), 16);
        // the saved number is the Type value itself (no format change): get = set
        for v in 0..27i64 {
            let s = arb_with(v);
            assert_eq!((s.get(Field::Type), i64::from(s.arb())), (v, v));
        }
    }

    /// A Gen for a file slot is a `Shape::File`, never a built-in shape (it is not rendered by
    /// `gen::apply`).
    #[test]
    fn file_slot_shapes() {
        for v in 0..27i64 {
            let s = arb_with(v);
            if v < 16 {
                assert_eq!((s.file_slot(), s.shape()), (None, Shape::Arb(Arb::ALL[v as usize])));
            } else if v >= 24 {
                let p = BITS_PATTERN[(v - 24) as usize];
                assert_eq!(
                    (s.file_slot(), s.shape(), s.gen().shape),
                    (None, Shape::Bits(p), Shape::Bits(p))
                );
            } else {
                let n = (v - 15) as u8;
                assert_eq!(
                    (s.file_slot(), s.shape(), s.gen().shape),
                    (Some(n), Shape::File(n), Shape::File(n))
                );
                // the same Type on another kind is that kind's shape
                let mut t = s;
                t.set_kind(Kind::Square);
                assert_eq!((t.file_slot(), t.shape().file_slot()), (None, None));
            }
        }
        // take: a console Gen of a file slot lands on the Type row; a built-in Arb is unchanged
        let mut s = GenSettings::new();
        s.take(&Gen { shape: Shape::File(5), ..Gen::default() });
        assert_eq!((s.kind, s.arb(), s.file_slot()), (Kind::Arb, 20, Some(5)));
        s.take(&Gen { shape: Shape::Arb(Arb::ALL[9]), ..Gen::default() });
        assert_eq!((s.arb(), s.file_slot()), (9, None));
        // the table model has no samples of a file (the table comes from the file), the top
        // frequency is the arb's
        assert_eq!(gen::sample(Shape::File(1), 1_000_000, 100), 0);
        assert_eq!(Shape::File(1).max_uhz(), Shape::Arb(Arb::ALL[0]).max_uhz());
        // two file slots are two tables; a slot to itself is the same table (retune)
        let g = |n| Gen { shape: Shape::File(n), ..Gen::default() };
        assert!(gen::same_table(&g(2), &g(2)) && !gen::same_table(&g(2), &g(3)));
    }

    /// The serial test frame Types: selecting one sets the pattern's table_hz (100 Hz / 100 Hz / 1
    /// kHz), the frequency stays editable; `take` maps every `Shape::Bits` pattern to its Type (the
    /// bad-checksum ones past the list) and keeps the console's frequency.
    #[test]
    fn serial_frame_types_and_take() {
        for (v, hz) in [(24, 100u64), (25, 100), (26, 1000)] {
            let mut s = arb_with(v);
            assert_eq!((s.f_uhz(), s.arb()), (hz * 1_000_000, v as u8), "Type {v}");
            assert_eq!(
                decode::patterns::PATTERNS[usize::from(BITS_PATTERN[(v - 24) as usize])].table_hz(),
                hz as u32
            );
            s.set(Field::Freq, 250_000_000);
            assert_eq!((s.f_uhz(), s.arb()), (250_000_000, v as u8), "editable");
        }
        for (p, want) in [(0u8, Some(24u8)), (1, Some(25)), (2, None), (3, Some(26)), (4, None)] {
            let mut s = GenSettings::new();
            s.take(&Gen { shape: Shape::Bits(p), f_uhz: 5_000_000, ..Gen::default() });
            match want {
                Some(t) => assert_eq!(
                    (s.kind, s.arb(), s.shape(), s.f_uhz()),
                    (Kind::Arb, t, Shape::Bits(p), 5_000_000),
                    "pattern {p}"
                ),
                None => assert_eq!(
                    (s.kind, s.shape(), type_name(s.arb())),
                    (Kind::Arb, Shape::Bits(p), if p == 2 { "LIN bad" } else { "CAN bad" }),
                    "pattern {p} plays and shows, outside the Type list"
                ),
            }
        }
        // a Type on another kind is that kind's shape and sets no frequency
        let mut s = GenSettings::new();
        s.set(Field::Type, 25);
        assert_eq!((s.shape(), s.f_uhz()), (Shape::Sine, 1_000_000_000));
    }

    /// The (kind, Type) pair a failed selection goes back to: one byte, round trip; a second
    /// failure = built-in 0.
    #[test]
    fn type_pair_and_fallback() {
        for k in Kind::ALL {
            for v in [0u8, 15, 16, 23, 26] {
                let mut s = GenSettings::new();
                s.set_kind(k);
                s.set(Field::Type, i64::from(v));
                let p = s.type_pair();
                let mut t = GenSettings::new();
                t.set_type_pair(p);
                assert_eq!((t.kind, t.arb(), t.type_pair()), (k, v, p));
            }
        }
        let (a, b) = (arb_with(3).type_pair(), arb_with(17).type_pair());
        assert_eq!(type_fallback(a, b), a, "the previous pair keeps playing");
        assert_eq!(type_fallback(b, b), TYPE_PAIR_ARB0, "no previous pair: built-in 0");
        let mut s = GenSettings::new();
        s.set_type_pair(TYPE_PAIR_ARB0);
        assert_eq!((s.kind, s.arb()), (Kind::Arb, 0));
    }

    /// While a file load runs: a re-render or an output change aborts it first, a settings-only
    /// write is refused.
    #[test]
    fn load_gate_decisions() {
        let mut on = arb_with(17);
        on.on = true;
        let freq = {
            let mut s = on;
            s.set(Field::Freq, 2_000_000_000);
            s
        };
        let other_file = {
            let mut s = on;
            s.set(Field::Type, 18);
            s
        };
        let builtin = {
            let mut s = on;
            s.set(Field::Type, 4);
            s
        };
        let off = GenSettings { on: false, ..on };
        // no load: everything goes
        for a in [&freq, &other_file, &builtin, &off] {
            assert_eq!(load_gate(false, &on, a), LoadGate::Go);
        }
        // load: settings only = refused; other table / output change = abort and proceed
        assert_eq!(load_gate(true, &on, &freq), LoadGate::Refuse);
        assert_eq!(load_gate(true, &on, &on), LoadGate::Refuse);
        assert_eq!(load_gate(true, &on, &other_file), LoadGate::Rerender);
        assert_eq!(load_gate(true, &on, &builtin), LoadGate::Rerender);
        assert_eq!(load_gate(true, &on, &off), LoadGate::Rerender);
        assert_eq!(load_gate(true, &off, &on), LoadGate::Rerender);
        let mut off_edit = off;
        off_edit.set(Field::Ampl, 1500);
        assert_eq!(load_gate(true, &off, &off_edit), LoadGate::Refuse);
    }

    #[test]
    fn gen_mod_size_and_default() {
        assert_eq!(core::mem::size_of::<GenMod>(), 24);
        assert_eq!(GenSettings::new().modulation.mode(), ModMode::Off);
        assert_eq!(GenSettings::new().modulation, GenMod::default());
        // modulation settings do not change what the load gate sees
        let a = GenSettings::new();
        let mut b = a;
        b.modulation.set_mode(ModMode::Fm);
        assert_eq!(load_gate(true, &a, &b), LoadGate::Refuse);
        assert_eq!(load_gate(false, &a, &b), LoadGate::Go);
        eprintln!("size_of GenSettings = {}", core::mem::size_of::<GenSettings>());
    }

    /// The burst count is cut to what the period register holds at the carrier, when set and on a
    /// carrier change.
    #[test]
    fn burst_count_never_needs_more_than_the_period_register() {
        let mut s = GenSettings::new();
        s.set_mod_mode(ModMode::Burst);
        s.set(Field::Freq, 1_000_000); // 1 Hz
        let f = s.f_uhz();
        s.modulation.set_count(100, f);
        let n = s.modulation.count();
        assert!((30..100).contains(&n), "count {n}");
        assert!(s.modulation.burst_min_us(f) <= BURST_US_MAX);
        let (bm, g) = (s.modulation, s.gen());
        let r = crate::gen_mod::burst_regs(&g, &bm);
        assert!(
            u64::from(r.period) + 1 >= crate::gen_mod::burst_min_clocks(r.count, f),
            "period cut below the burst"
        );
        assert_eq!(r.count, n);
        // a carrier change cuts a held count the same way
        s.set(Field::Freq, 10_000_000_000);
        s.modulation.set_count(65535, s.f_uhz());
        assert_eq!(s.modulation.count(), 65535);
        s.set(Field::Freq, 1_000_000);
        assert_eq!(s.modulation.count(), n);
        assert!(s.modulation.burst_min_us(s.f_uhz()) <= BURST_US_MAX);
    }

    /// Every carrier change (console `GEN` = `take`, SCPI / key Freq and Period, a shape change)
    /// keeps the burst period >= its carrier-derived minimum, in every mode; the sweep time is
    /// untouched.
    #[test]
    fn carrier_change_reclamps_the_burst_period() {
        let mut s = GenSettings::new();
        s.set_mod_mode(ModMode::Burst);
        s.set(Field::Freq, 10_000_000_000);
        let f = s.f_uhz();
        s.modulation.set_count(3, f);
        s.modulation.set_burst_period_us(1, f);
        assert_eq!(s.modulation.burst_period_us(), 301);
        // console path: take() of a 1 kHz carrier (3 ms + 1 clock -> 3001 us)
        let mut g = s.gen();
        g.f_uhz = 1_000_000_000;
        s.take(&g);
        assert_eq!(s.modulation.burst_period_us(), 3001);
        assert!(s.modulation.burst_period_us() >= s.modulation.burst_min_us(s.f_uhz()));
        // Period field (SCPI :PERiod / key) and an even longer carrier period
        s.set(Field::Period, 100_000_000);
        assert_eq!(s.modulation.burst_period_us(), 300_001);
        // a shorter carrier period leaves a longer burst period alone
        s.set(Field::Freq, 10_000_000_000);
        assert_eq!(s.modulation.burst_period_us(), 300_001);
        // the lowest carrier (0.1 Hz, 10 s per cycle): 3 cycles + 1 clock
        s.set(Field::Freq, gen::MIN_UHZ as i64);
        assert_eq!(s.modulation.burst_period_us(), 30_000_001);
        // more cycles than the longest burst period holds: the count is cut to what fits
        s.modulation.set_count(4, s.f_uhz());
        assert_eq!(s.modulation.count(), 3);
        assert_eq!(s.modulation.burst_period_us(), 30_000_001);
        // not in Burst mode: the burst period still follows the carrier, the sweep time stays
        s.set_mod_mode(ModMode::Sweep);
        s.modulation.set_sweep_time_ms(100);
        s.set(Field::Freq, 10_000_000_000);
        s.modulation.set_count(4, s.f_uhz());
        s.modulation.set_burst_period_us(1, s.f_uhz());
        assert_eq!(s.modulation.burst_period_us(), 401);
        s.set(Field::Freq, 1_000_000_000);
        assert_eq!((s.modulation.sweep_time_ms(), s.modulation.burst_period_us()), (100, 4001));
    }

    /// A mode switch touches neither the sweep time nor the burst period; each keeps its own range.
    #[test]
    fn mode_switch_keeps_both_times() {
        let mut s = GenSettings::new();
        s.set(Field::Freq, 1_000_000_000); // 1 kHz
        let f = s.f_uhz();
        s.modulation.set_count(5, f);
        let min = s.modulation.burst_min_us(f);
        assert_eq!(min, 5001);
        s.set_mod_mode(ModMode::Burst);
        s.modulation.set_burst_period_us(1, f);
        assert_eq!(s.modulation.burst_period_us(), min);
        // Burst -> Sweep with a sub-ms burst period does not show the burst period as a sweep time
        s.modulation.set_count(1, f);
        s.modulation.set_burst_period_us(1, f); // 1 cycle at 1 kHz: 1001 us
        assert_eq!(s.modulation.burst_period_us(), 1001);
        s.set_mod_mode(ModMode::Sweep);
        assert_eq!(s.modulation.sweep_time_ms(), 1000); // the default 1 s, not 1001 us
        // ... nor an over-max (sweep range) one
        s.set_mod_mode(ModMode::Burst);
        s.modulation.set_burst_period_us(u32::MAX, f);
        s.set_mod_mode(ModMode::Sweep);
        assert_eq!(s.modulation.sweep_time_ms(), 1000);
        assert_eq!(s.modulation.burst_period_us(), BURST_US_MAX);
        // the sweep time survives a round trip through every mode, and the burst period too
        s.modulation.set_sweep_time_ms(2500);
        for m in ModMode::ALL {
            s.set_mod_mode(m);
        }
        s.set_mod_mode(ModMode::Sweep);
        assert_eq!(
            (s.modulation.sweep_time_ms(), s.modulation.burst_period_us()),
            (2500, BURST_US_MAX)
        );
        // defect 1 (model level): a burst period set while in Sweep does not touch the sweep time
        s.modulation.set_burst_period_us(7000, f);
        assert_eq!((s.modulation.sweep_time_ms(), s.modulation.burst_period_us()), (2500, 7000));
        s.modulation.set_sweep_time_ms(0);
        assert_eq!((s.modulation.sweep_time_ms(), s.modulation.burst_period_us()), (1, 7000));
    }

    #[recorded("testdata/TABLE.BIN")]
    #[test]
    fn amplitude_limit_follows_frequency() {
        limit_follows_frequency(&device_table(), 4948);
    }

    /// The same with the made-up record (limit: test `made_up_record` of gen.rs): the levels are
    /// +-whole mV, so the odd limit 4955 is held as 4954.
    #[test]
    fn amplitude_limit_follows_frequency_made_up_record() {
        limit_follows_frequency(TABLE, 4955);
    }

    /// `m` = the largest amplitude (mVpp) of the record at 30 MHz.
    fn limit_follows_frequency(table: &[u8], m: u32) {
        let held = m / 2 * 2;
        // the record's flatness overflows the gain word at 30 MHz above max_mv_at: the setter
        // refuses more, a frequency change re-clamps, GEN? (gen()) reads the applied value (High Z:
        // the amplitude at the load = open circuit).
        let c = GenCal::parse(table).unwrap();
        let mut s = GenSettings::new();
        s.set_cal(&c);
        s.set_high_z(true);
        s.set(Field::Ampl, 5000);
        assert_eq!(s.gen().ampl_mv, 5000);
        assert_eq!(c.max_mv_at(30_000_000_000_000), m);
        assert!(m < 5000);
        s.set(Field::Freq, 30_000_000_000_000);
        assert_eq!((s.max_oc_mv(), s.gen().ampl_mv), (m, held)); // the frequency change re-clamped
        assert_eq!(i64::from(s.ampl_max()), i64::from(held)); // the refusal note shows this limit
        s.set(Field::Ampl, 5000);
        assert_eq!(s.gen().ampl_mv, held);
        s.set(Field::Freq, 1_000_000_000);
        assert_eq!(s.max_oc_mv(), 5000);
        s.set(Field::Ampl, 5000);
        assert_eq!(s.gen().ampl_mv, 5000);
    }

    #[recorded("testdata/TABLE.BIN")]
    #[test]
    fn amplitude_limit_covers_sweep_and_fm() {
        limit_covers_sweep_and_fm(&device_table(), 4948);
    }

    #[test]
    fn amplitude_limit_covers_sweep_and_fm_made_up_record() {
        limit_covers_sweep_and_fm(TABLE, 4955);
    }

    /// `m30` = the largest amplitude (mVpp) of the record at 30 MHz.
    fn limit_covers_sweep_and_fm(table: &[u8], m30: u32) {
        let c = GenCal::parse(table).unwrap();
        assert_eq!(c.max_mv_at(30_000_000_000_000), m30);
        let held = m30 / 2 * 2;
        let mut s = GenSettings::new();
        s.set_cal(&c);
        s.set_high_z(true);
        s.set(Field::Ampl, 5000);
        assert_eq!(s.gen().ampl_mv, 5000);
        // the mode switch to a sweep ending at 40 MHz (clamped to 30 MHz) re-clamps the level, GEN?
        // reads it back
        s.modulation.set_stop_hz(40_000_000);
        s.set_mod_mode(ModMode::Sweep);
        assert_eq!((s.max_oc_mv(), s.gen().ampl_mv), (m30, held));
        assert_eq!(i64::from(s.ampl_max()), i64::from(held));
        // back to Off: the limit is the carrier's again (the level is not raised by itself, as with
        // the frequency)
        s.set_mod_mode(ModMode::Off);
        assert_eq!((s.max_oc_mv(), s.gen().ampl_mv), (5000, held));
        s.set(Field::Ampl, 5000);
        assert_eq!(s.gen().ampl_mv, 5000);
        // a stop below the flat knots keeps 5000; raising it through the settings call re-clamps
        s.modulation.set_stop_hz(10_000_000);
        s.set_mod_mode(ModMode::Sweep);
        assert_eq!(s.gen().ampl_mv, 5000);
        s.modulation.set_stop_hz(30_000_000);
        s.reclamp_levels();
        assert_eq!(s.gen().ampl_mv, held);
        // FM at 29 MHz, deviation 2 MHz (cut to the 1 MHz room): 28..30 MHz
        s.set_mod_mode(ModMode::Off);
        s.set(Field::Freq, 29_000_000_000_000);
        s.set(Field::Ampl, 5000);
        s.modulation.set_dev_hz(2_000_000);
        s.set_mod_mode(ModMode::Fm);
        assert_eq!((s.max_oc_mv(), s.gen().ampl_mv), (m30, held));
        // FM at 10 MHz keeps 5000
        s.set_mod_mode(ModMode::Off);
        s.set(Field::Freq, 10_000_000_000_000);
        s.set(Field::Ampl, 5000);
        s.modulation.set_dev_hz(1_000_000);
        s.set_mod_mode(ModMode::Fm);
        assert_eq!(s.gen().ampl_mv, 5000);
    }

    /// The saved form restores shape, frequency, levels and load into a power-up state; output and
    /// modulation stay as they are; a file / serial test frame Type and an unknown kind keep the
    /// power-up shape.
    #[test]
    fn saved_form_round_trip_and_limits() {
        let mut g = GenSettings::new();
        g.set_kind(Kind::Square);
        g.set(Field::Freq, 12_345_000_000);
        g.set(Field::Ampl, 1500);
        g.set(Field::Offset, -200);
        g.set_high_z(true);
        g.on = true;
        g.modulation.set_mode(ModMode::Fm);
        let mut r = GenSettings::new();
        assert!(r.restore(&g.saved_bytes()));
        assert_eq!(
            (r.gen(), r.saved_bytes(), r.on, r.modulation.mode()),
            (g.gen(), g.saved_bytes(), false, ModMode::Off)
        );
        // a period edit restores exactly (frequency derived from it as on the screen)
        let mut p = GenSettings::new();
        p.set_kind(Kind::Pulse);
        p.set(Field::Period, 333_333);
        (p.duty, p.rise_ns, p.fall_ns, p.ohm) = (250, 1000, 2000, 600);
        let mut r = GenSettings::new();
        assert!(r.restore(&p.saved_bytes()));
        assert_eq!(
            (r.period_ns(), r.f_uhz(), r.saved_bytes()),
            (333_333, p.f_uhz(), p.saved_bytes())
        );
        // ramp symmetry, built-in Arb Type
        let mut a = arb_with(5);
        a.set(Field::Symmetry, 300);
        let mut r = GenSettings::new();
        assert!(r.restore(&a.saved_bytes()));
        assert_eq!((r.kind, r.arb(), r.get(Field::Symmetry)), (Kind::Arb, 5, 300));
        // file ARB3 and the UART frame: the shape and Type are not restored, the levels are
        for t in [FILE_FIRST + 2, BITS_FIRST] {
            let mut f = arb_with(i64::from(t));
            f.set(Field::Ampl, 700);
            let mut r = GenSettings::new();
            assert!(r.restore(&f.saved_bytes()));
            assert_eq!((r.kind, r.arb(), r.get(Field::Ampl)), (Kind::Sine, 0, 700), "Type {t}");
        }
        // DC: kind and levels (the offset) round-trip; the collapsed amplitude is the minimum
        let mut d = GenSettings::new();
        d.set_high_z(true);
        d.set(Field::Offset, 1000);
        d.set_kind(Kind::Dc);
        assert_eq!(
            (d.get(Field::Offset), d.get(Field::Ampl), d.shape()),
            (1000, AMPL_MIN, Shape::Dc)
        );
        assert_eq!(d.saved_bytes()[0], 5, "DC is appended at the end of Kind::ALL");
        let mut r = GenSettings::new();
        assert!(r.restore(&d.saved_bytes()));
        assert_eq!(
            (r.kind, r.get(Field::Offset), r.get(Field::Ampl), r.high_z(), r.saved_bytes()),
            (Kind::Dc, 1000, AMPL_MIN, true, d.saved_bytes())
        );
        // a later kind (an index this build does not know): shape kept, the rest restored
        let mut b = g.saved_bytes();
        b[0] = Kind::ALL.len() as u8;
        let mut r = GenSettings::new();
        assert!(r.restore(&b));
        assert_eq!((r.kind, r.get(Field::Ampl), r.high_z()), (Kind::Sine, 1500, true));
        // not a saved form: unchanged
        for (i, v) in [(40usize, 2u8), (21, 0x7F)] {
            let mut b = g.saved_bytes();
            b[i] = v;
            let mut r = GenSettings::new();
            assert!(!r.restore(&b));
            assert_eq!(r, GenSettings::new());
        }
        let mut b = g.saved_bytes();
        b[22..26].copy_from_slice(&i32::MIN.to_le_bytes());
        assert!(!GenSettings::new().restore(&b), "a low level without a magnitude in i32");
        // out-of-limit levels are clamped like a key edit (default 5 Vpp open circuit, 50 ohm:
        // +-1.25 V at the load)
        let mut b = g.saved_bytes();
        b[18..22].copy_from_slice(&9000i32.to_le_bytes());
        b[40] = 0;
        let mut r = GenSettings::new();
        assert!(r.restore(&b));
        assert_eq!(r.get(Field::High), i64::from(r.peak_mv()));
    }

    /// A non-Arb shape restores over a file / serial test frame Type the last Arb left (console
    /// `GEN BITS0`, then `GEN SIN` / F1 / `:FUNCtion SQUare`); the Type stays power-up.
    #[test]
    fn saved_shape_over_left_file_type() {
        for t in [FILE_FIRST, FILE_FIRST + 7, BITS_FIRST, TYPE_COUNT as u8 - 1] {
            for &k in Kind::ALL.iter().filter(|&&k| k != Kind::Arb) {
                let mut g = arb_with(i64::from(t));
                g.set_kind(k);
                g.set(Field::Freq, 12_345_000_000);
                let mut r = GenSettings::new();
                assert!(r.restore(&g.saved_bytes()));
                assert_eq!(
                    (r.kind, r.shape(), r.arb(), r.f_uhz()),
                    (k, g.shape(), 0, g.f_uhz()),
                    "Type {t} {k:?}"
                );
            }
        }
    }

    /// DC: the level is the Offset (+-(peak - 5 mV)); amplitude / High / Low / modulation / noise
    /// are refused; a console `take` of a DC Gen and the Kind round trip.
    #[test]
    fn dc_kind() {
        let mut s = GenSettings::new();
        s.set_high_z(true);
        s.set_kind(Kind::Dc);
        assert_eq!(s.gen().shape, Shape::Dc);
        s.set(Field::Offset, -1000);
        assert_eq!((s.get(Field::Offset), s.gen().offset_mv), (-1000, -1000));
        s.set(Field::Ampl, 2000);
        s.set(Field::High, 2000);
        s.set(Field::Low, -2000);
        assert_eq!((s.get(Field::Ampl), s.get(Field::Offset)), (AMPL_MIN, -1000));
        s.set(Field::Offset, 9000);
        assert_eq!(
            s.get(Field::Offset),
            i64::from(s.peak_mv()) - AMPL_MIN / 2,
            "the full range minus half the minimum amplitude"
        );
        s.set_mod_mode(ModMode::Fm);
        s.set_noise(5);
        assert_eq!((s.modulation.mode(), s.noise()), (ModMode::Off, 0));
        // the console's whole-modulation take refuses it too
        let mut m = *s.modulation();
        m.set_mode(ModMode::Fm);
        s.set_modulation(m);
        assert_eq!(s.modulation.mode(), ModMode::Off);
        // modulation / noise set before DC go Off with the kind; they can be set again after
        // leaving it
        let mut m = GenSettings::new();
        m.set_mod_mode(ModMode::Fm);
        m.set_noise(5);
        m.set_kind(Kind::Dc);
        assert_eq!((m.modulation.mode(), m.noise()), (ModMode::Off, 0));
        m.set_kind(Kind::Sine);
        m.set_mod_mode(ModMode::Fm);
        assert_eq!(m.modulation.mode(), ModMode::Fm);
        let mut t = GenSettings::new();
        t.take(&Gen {
            shape: Shape::Dc,
            f_uhz: 1_000_000_000,
            ampl_mv: 3000,
            offset_mv: 700,
            load: Load::HighZ,
        });
        assert_eq!((t.kind, t.get(Field::Offset), t.get(Field::Ampl)), (Kind::Dc, 700, AMPL_MIN));
    }

    /// An Offset step of 1 mV lands on the value asked for, whatever the parity of the amplitude (a
    /// miss reads as a limit note).
    #[test]
    fn offset_step_of_one_mv_lands_on_the_value() {
        let mut s = GenSettings::new();
        s.set_high_z(true);
        for a in [AMPL_MIN, AMPL_MIN + 1, 2000, 2001] {
            for start in -5..=5 {
                s.set(Field::Ampl, a);
                s.set(Field::Offset, start);
                for sign in [-1, 1] {
                    let want = s.get(Field::Offset) + sign;
                    s.set(Field::Offset, want);
                    assert_eq!(s.get(Field::Offset), want, "ampl {a} start {start} step {sign}");
                }
            }
        }
        // an odd amplitude: 0 is reached from 1 and from -1
        s.set(Field::Ampl, 2001);
        s.set(Field::Offset, 1);
        for want in [0, -1, 0, 1] {
            s.set(Field::Offset, want);
            assert_eq!((s.get(Field::Offset), s.get(Field::Ampl)), (want, 2001));
        }
    }

    /// A frequency or period change takes the edges along: they never exceed half the new period.
    #[test]
    fn frequency_change_clamps_the_edges() {
        let mut s = GenSettings::new();
        s.set(Field::Freq, 1_000_000_000);
        s.set(Field::Rise, 500_000);
        s.set(Field::Fall, 400_000);
        s.set(Field::Freq, 5_000_000_000_000); // period 200 ns
        assert_eq!((s.get(Field::Rise), s.get(Field::Fall)), (100, 100));
        s.set(Field::Freq, 1_000_000_000);
        s.set(Field::Rise, 500_000);
        s.set(Field::Period, 1_000);
        assert_eq!(s.get(Field::Rise), 500);
    }

    /// The deviation of an FM (or the stop of a sweep) the screen and SCPI show is the one the
    /// output has: FM on at the power-up settings (Sine 1 kHz) shows 999 Hz, not the 10 kHz that
    /// the carrier cannot hold.
    #[test]
    fn fm_deviation_is_cut_to_the_carrier_when_the_mode_starts() {
        let mut s = GenSettings::new();
        s.set_mod_mode(ModMode::Fm);
        let lim = GenMod::dev_limit_hz(s.f_uhz(), s.shape().max_uhz());
        assert_eq!((s.modulation().dev_hz(), lim), (999, 999));
        // a set above the limit and a lower carrier cut it as well
        s.set(Field::Freq, 10_000_000_000_000);
        s.set_mod(ModField::Dev, 30_000_000);
        let lim = GenMod::dev_limit_hz(s.f_uhz(), s.shape().max_uhz());
        assert_eq!(s.modulation().dev_hz(), lim);
        s.set(Field::Freq, 2_000_000_000);
        assert_eq!(s.modulation().dev_hz(), 1999);
        s.set(Field::Period, 10_000); // 100 kHz carrier: the deviation 1999 fits and stays
        assert_eq!(s.modulation().dev_hz(), 1999);
        s.set(Field::Period, 1_000_000); // 1 kHz
        assert_eq!(s.modulation().dev_hz(), 999);
    }

    /// A carrier at either end of the shape's range leaves no room for a deviation: the setting
    /// shows the 0 Hz the output plays, whether the carrier moved there, a key steps the field or a
    /// value is set.
    #[test]
    fn fm_deviation_is_0_at_the_ends_of_the_carrier_range() {
        let top_uhz = GenSettings::new().shape().max_uhz();
        for end_uhz in [gen::MIN_UHZ, top_uhz] {
            let mut s = GenSettings::new();
            s.set_mod_mode(ModMode::Fm);
            s.set(Field::Freq, end_uhz as i64);
            assert_eq!((s.f_uhz(), s.modulation().dev_hz()), (end_uhz, 0));
            assert!(
                !s.step_mod(ModField::Dev, 1000),
                "{end_uhz}: a key step up stays at the limit"
            );
            assert!(!s.step_mod(ModField::Dev, -1000), "{end_uhz}: a key step down stays at 0");
            s.set_mod(ModField::Dev, 5000);
            assert_eq!(s.modulation().dev_hz(), 0, "{end_uhz}: a set above the limit");
        }
        // inside the range 0 can be chosen too, and a key step leaves it again
        let mut s = GenSettings::new();
        s.set_mod_mode(ModMode::Fm);
        s.set_mod(ModField::Dev, 0);
        assert_eq!(s.modulation().dev_hz(), 0);
        assert!(s.step_mod(ModField::Dev, 100));
        assert_eq!(s.modulation().dev_hz(), 100);
        assert!(s.step_mod(ModField::Dev, -100));
        assert_eq!(s.modulation().dev_hz(), 0);
    }

    /// `Field::HighZ` reads and sets the load kind the F2 key switches.
    #[test]
    fn high_z_field_is_the_load_kind() {
        let mut s = GenSettings::new();
        for on in [true, false] {
            assert!(s.set(Field::HighZ, i64::from(on)));
            assert_eq!((s.high_z(), s.get(Field::HighZ)), (on, i64::from(on)));
        }
    }

    /// A sweep stops at the shape's top frequency: a Stop above it is cut at the set, at the step
    /// and when the shape changes with the Stop kept.
    #[test]
    fn sweep_stop_is_cut_to_the_shape() {
        let mut s = GenSettings::new();
        s.set_kind(Kind::Ramp);
        s.set_mod_mode(ModMode::Sweep);
        assert!(s.step_mod(ModField::Stop, 30_000_000));
        assert_eq!(s.modulation().stop_hz(), 1_000_000);
        assert!(!s.step_mod(ModField::Stop, 1), "at the limit the step reports not changed");
        s.set_mod(ModField::Stop, 30_000_000);
        assert_eq!(s.modulation().stop_hz(), 1_000_000);
        let mut s = GenSettings::new();
        s.set_mod_mode(ModMode::Sweep);
        s.set_mod(ModField::Stop, 30_000_000);
        let stop = s.modulation().stop_hz();
        assert_eq!(u64::from(stop), s.shape().max_uhz().min(30_000_000_000_000) / 1_000_000);
        s.set_kind(Kind::Ramp);
        assert_eq!(s.modulation().stop_hz(), 1_000_000);
    }

    /// In a mode without the value (Off, AM, Burst) nothing is cut; the mode that has it cuts.
    #[test]
    fn a_mode_without_a_stop_or_deviation_keeps_the_value() {
        let mut s = GenSettings::new();
        s.set_mod(ModField::Dev, 30_000_000);
        assert_eq!(s.modulation().dev_hz(), 30_000_000);
        s.set_mod_mode(ModMode::Am);
        assert_eq!(s.modulation().dev_hz(), 30_000_000);
        s.set_mod_mode(ModMode::Fm);
        assert_eq!(s.modulation().dev_hz(), 999);
    }

    /// The Mod row stepped from Sweep through every other mode back to Sweep: FM cuts its own
    /// Deviation, the Stop is the one set.
    #[test]
    fn the_stop_survives_a_pass_through_fm() {
        let mut s = GenSettings::new();
        s.set_mod_mode(ModMode::Sweep);
        s.set_mod(ModField::Stop, 1_000_000);
        for (mode, dev) in [
            (ModMode::Am, 10_000),
            (ModMode::Fm, 999),
            (ModMode::Burst, 999),
            (ModMode::Off, 999),
            (ModMode::Sweep, 999),
        ] {
            s.set_mod_mode(mode);
            let m = s.modulation();
            assert_eq!((m.get(ModField::Stop), m.get(ModField::Dev)), (1_000_000, dev), "{mode:?}");
        }
        let (lo, hi) = crate::gen_mod::mod_reach(s.f_uhz(), s.shape().max_uhz(), s.modulation());
        assert_eq!((lo, hi), (1_000_000_000, 1_000_000_000_000), "the output sweeps to the Stop");
        // the Deviation is as safe from the Sweep mode's limit
        s.set(Field::Freq, 10_000_000_000_000);
        s.set_mod(ModField::Dev, 2_000_000);
        s.set_kind(Kind::Ramp); // 1 MHz at most
        assert_eq!(s.modulation().get(ModField::Dev), 2_000_000);
    }

    /// The carrier before the deviation: the deviation set is the deviation kept. A deviation set
    /// before a higher carrier is cut by the carrier it met (the order of the message decides).
    #[test]
    fn deviation_set_after_the_carrier_is_kept() {
        let mut s = GenSettings::new();
        s.set_mod_mode(ModMode::Fm);
        s.set(Field::Freq, 1_000_000_000_000); // 1 MHz
        s.set_mod(ModField::Dev, 50_000);
        assert_eq!(s.modulation().dev_hz(), 50_000);
        // a whole modulation taken (console `GEN MOD`) is cut as well
        let mut m = *s.modulation();
        m.set_mode(ModMode::Fm);
        m.set_dev_hz(30_000_000);
        s.set(Field::Freq, 1_000_000_000);
        s.set_modulation(m);
        assert_eq!(s.modulation().dev_hz(), 999);
    }

    /// Samples of the output table at or above the middle: the pulse width the output has.
    fn pulse_samples_high(s: &GenSettings) -> i64 {
        let sampler = gen::Sampler::new(s.shape(), s.f_uhz());
        (0..gen::TABLE_LEN).filter(|&i| sampler.at(i) >= gen::MID).count() as i64
    }

    /// Pulse 1 kHz, Duty 10 %: the table has 819 (+-1) samples at or above the middle.
    fn pulse_1khz(duty: i64) -> GenSettings {
        let mut s = GenSettings::new();
        s.set_kind(Kind::Pulse);
        s.set(Field::Freq, 1_000_000_000);
        s.set(Field::Duty, duty);
        s
    }

    /// The output keeps the Duty the screen shows: a Rise that does not fit beside the width is cut
    /// at the setting (it gave 25 % for a Duty of 10 %).
    #[test]
    fn pulse_rise_wider_than_the_duty_allows_is_cut() {
        let mut s = pulse_1khz(100);
        s.set(Field::Rise, 500_000);
        assert_eq!(s.get(Field::Rise), 200_000, "2 x width");
        assert!((pulse_samples_high(&s) - 819).abs() <= 1, "{}", pulse_samples_high(&s));
    }

    /// The mirror case: Duty 90 %, the Fall is limited by the low part of the period.
    #[test]
    fn pulse_fall_wider_than_the_low_part_allows_is_cut() {
        let mut s = pulse_1khz(900);
        s.set(Field::Fall, 500_000);
        assert_eq!(s.get(Field::Fall), 200_000, "2 x (period - width)");
        assert!((pulse_samples_high(&s) - 7372).abs() <= 1, "{}", pulse_samples_high(&s));
    }

    /// The edge set last keeps its value, the other one gives way (a SCPI message or a recall sets
    /// Duty, Rise and Fall in a row; with the final values fitting, the last edge set must not be
    /// held back by the value the other one had before).
    #[test]
    fn pulse_edge_set_last_keeps_its_value() {
        let mut s = pulse_1khz(100);
        s.set(Field::Rise, 150_000);
        s.set(Field::Fall, 150_000);
        assert_eq!((s.get(Field::Rise), s.get(Field::Fall)), (50_000, 150_000));
        // Duty 90 -> 10 %, then the edges: the result is the values set
        let mut s = pulse_1khz(900);
        s.set(Field::Fall, 200_000);
        s.set(Field::Duty, 100);
        s.set(Field::Rise, 150_000);
        s.set(Field::Fall, 50_000);
        assert_eq!((s.get(Field::Rise), s.get(Field::Fall)), (150_000, 50_000));
    }

    /// A recall sets the Duty and then the edges of the record: the edges of the state before do
    /// not hold them back.
    #[test]
    fn pulse_restore_keeps_the_recorded_edges() {
        let mut rec = pulse_1khz(100);
        rec.set(Field::Rise, 150_000);
        rec.set(Field::Fall, 50_000);
        let mut s = pulse_1khz(900);
        s.set(Field::Fall, 200_000);
        assert!(s.restore(&rec.saved_bytes()));
        assert_eq!((s.get(Field::Rise), s.get(Field::Fall)), (150_000, 50_000));
        assert_eq!(s.get(Field::Duty), 100);
    }

    /// A Duty change that leaves no room for the edges cuts both, in their proportion; the width on
    /// the output stays the Duty.
    #[test]
    fn pulse_duty_change_cuts_the_edges_to_the_new_room() {
        let mut s = pulse_1khz(500);
        s.set(Field::Rise, 300_000);
        s.set(Field::Fall, 100_000);
        s.set(Field::Duty, 100);
        assert_eq!((s.get(Field::Rise), s.get(Field::Fall)), (150_000, 50_000));
        assert!((pulse_samples_high(&s) - 819).abs() <= 1, "{}", pulse_samples_high(&s));
        let mut s = pulse_1khz(500);
        s.set(Field::Rise, 300_000);
        s.set(Field::Width, 100_000);
        assert_eq!(s.get(Field::Rise), 200_000, "Width cuts like Duty");
        // Duty 30 -> 90 %: the low part is 100 us, room 200 us for 400 us of edges
        let mut s = pulse_1khz(300);
        s.set(Field::Rise, 200_000);
        s.set(Field::Fall, 200_000);
        s.set(Field::Duty, 900);
        assert_eq!((s.get(Field::Rise), s.get(Field::Fall)), (100_000, 100_000));
    }

    /// Edges that fit at the new Duty stay as they are.
    #[test]
    fn pulse_duty_change_keeps_edges_that_fit() {
        let mut s = pulse_1khz(500);
        s.set(Field::Rise, 200_000);
        s.set(Field::Fall, 200_000);
        s.set(Field::Duty, 300);
        assert_eq!((s.get(Field::Rise), s.get(Field::Fall)), (200_000, 200_000));
        assert!((pulse_samples_high(&s) - 2457).abs() <= 1, "{}", pulse_samples_high(&s));
    }

    /// Arb with a serial test frame: the bit rate follows whenever the kind becomes Arb, not only
    /// when the Type is set.
    #[test]
    fn serial_type_bit_rate_returns_with_the_arb_kind() {
        let mut s = GenSettings::new();
        s.set_kind(Kind::Arb);
        s.set(Field::Type, i64::from(BITS_FIRST));
        let rate = s.f_uhz();
        s.set_kind(Kind::Sine);
        s.set(Field::Freq, 123_000_000);
        s.set_kind(Kind::Arb);
        assert_eq!(s.f_uhz(), rate);
    }

    /// `take` and `set_type_pair` put a state back: the held serial Type's bit rate does not pass
    /// through the frequency (it would cut the burst count) nor replace it.
    #[test]
    fn putting_a_state_back_does_not_apply_the_serial_bit_rate() {
        let mut s = GenSettings::new();
        s.set_kind(Kind::Arb);
        s.set(Field::Type, i64::from(BITS_FIRST));
        s.set(Field::Freq, 123_000_000);
        let pair = s.type_pair();
        s.set_type_pair(pair);
        assert_eq!(s.f_uhz(), 123_000_000);

        s.set_kind(Kind::Sine);
        s.set(Field::Freq, 10_000_000_000);
        s.modulation.set_count(65535, s.f_uhz());
        let g = Gen { shape: Shape::Arb(Arb::ALL[0]), ..s.gen() };
        s.take(&g);
        assert_eq!((s.f_uhz(), s.modulation.count()), (10_000_000_000, 65535));
    }

    /// A shape change keeps the exact period of the frequency field while the shape's limit leaves
    /// it alone.
    #[test]
    fn shape_change_keeps_an_exact_period() {
        let mut s = GenSettings::new();
        s.set(Field::Period, 7_777_777_777);
        s.set_kind(Kind::Square);
        s.set_kind(Kind::Ramp);
        assert_eq!(s.get(Field::Period), 7_777_777_777);
        // a limit below the frequency still cuts it
        s.set_kind(Kind::Sine);
        s.set(Field::Freq, 20_000_000_000_000);
        s.set_kind(Kind::Square);
        assert_eq!(s.f_uhz(), 6_000_000_000_000);
        assert_eq!(s.get(Field::Period), 167); // 1 / 6 MHz, rounded
    }

    /// Leaving DC gives back the amplitude held before it, around the (possibly changed) offset.
    #[test]
    fn dc_keeps_ampl() {
        let mut s = GenSettings::new();
        s.set_high_z(true);
        s.set(Field::Ampl, 2000);
        s.set_kind(Kind::Dc);
        s.set_kind(Kind::Dc); // reselecting DC keeps the held amplitude
        s.set_kind(Kind::Sine);
        assert_eq!((s.get(Field::Ampl), s.get(Field::Offset)), (2000, 0));
        // offset changed in DC: the amplitude is around it, clamped by the limits
        s.set_kind(Kind::Dc);
        s.set(Field::Offset, 500);
        s.set_kind(Kind::Square);
        assert_eq!((s.get(Field::Ampl), s.get(Field::Offset)), (2000, 500));
        s.set_kind(Kind::Dc);
        s.set(Field::Offset, 9000);
        s.set_kind(Kind::Sine);
        assert_eq!(
            (s.get(Field::Ampl), s.get(Field::Offset)),
            (AMPL_MIN, i64::from(s.peak_mv()) - AMPL_MIN / 2),
            "clamped: the offset leaves no room"
        );
        s.set(Field::Offset, 0);
        s.set(Field::Ampl, 2000);
        // a DC record restored at boot and left: the minimum (RAM only state)
        let mut d = GenSettings::new();
        d.set_kind(Kind::Dc);
        let mut r = GenSettings::new();
        assert!(r.restore(&d.saved_bytes()));
        r.set_kind(Kind::Sine);
        assert_eq!(r.get(Field::Ampl), AMPL_MIN);
    }

    /// 1 mV / 10 mV amplitude steps leave the shown Offset where it was, the shown amplitude is the
    /// asked one, no level passes the peak.
    #[test]
    fn ampl_steps_keep_offset() {
        for high_z in [true, false] {
            let mut p = GenSettings::new();
            p.set_high_z(high_z);
            let peak = i64::from(p.peak_mv());
            for start in [-100, -1, 0, 1, 50, 100, peak - 600, peak - 503, -peak + 600, -peak + 503]
            {
                for (step, up) in [(1i64, true), (1, false), (10, true), (10, false), (7, true)] {
                    let mut s = GenSettings::new();
                    s.set_high_z(high_z);
                    s.set(Field::Ampl, 1000);
                    s.set(Field::Offset, start);
                    let off = s.get(Field::Offset);
                    assert_eq!(off, start, "start {start}");
                    let mut dir = if up { step } else { -step };
                    for n in 0..200 {
                        let want = s.get(Field::Ampl) + dir;
                        if want < AMPL_MIN || want > i64::from(s.ampl_max()) {
                            dir = -dir;
                            continue;
                        }
                        s.set(Field::Ampl, want);
                        let ctx = format!("hz {high_z} start {start} step {dir} n {n} want {want}");
                        assert_eq!(s.get(Field::Ampl), want, "{ctx}");
                        assert_eq!(s.get(Field::Offset), off, "{ctx}");
                        assert!(s.get(Field::High) <= peak && s.get(Field::Low) >= -peak, "{ctx}");
                    }
                }
            }
        }
    }

    /// At an odd amplitude too the Offset shows what was asked (both signs, across zero), and
    /// `offset_room` is the largest one that can be reached.
    #[test]
    fn offset_set_at_odd_ampl() {
        for ampl in [1000, 1001] {
            for from in [-7, -1, 0, 1, 7] {
                for to in [-100, -5, -1, 0, 1, 5, 100] {
                    let mut s = GenSettings::new();
                    s.set(Field::Ampl, ampl);
                    s.set(Field::Offset, from);
                    s.set(Field::Offset, to);
                    assert_eq!(
                        (s.get(Field::Offset), s.get(Field::Ampl)),
                        (to, ampl),
                        "ampl {ampl} from {from} to {to}"
                    );
                }
            }
            for sign in [-1, 1] {
                let mut s = GenSettings::new();
                s.set(Field::Ampl, ampl);
                s.set(Field::Offset, sign * 1_000_000);
                assert_eq!(
                    s.get(Field::Offset),
                    sign * i64::from(s.offset_room()),
                    "ampl {ampl} limit {sign}"
                );
            }
        }
    }

    const ALL_FIELDS: [Field; FIELDS] = [
        Field::Freq,
        Field::Period,
        Field::Ampl,
        Field::High,
        Field::Offset,
        Field::Low,
        Field::Symmetry,
        Field::Width,
        Field::Duty,
        Field::Rise,
        Field::Fall,
        Field::Type,
        Field::Ohm,
        Field::HighZ,
    ];

    fn snapshot(s: &GenSettings) -> [i64; FIELDS] {
        ALL_FIELDS.map(|f| s.get(f))
    }

    /// A value far past a field's limit gives the limit, i64::MIN and i64::MAX included (Type wraps
    /// instead of clamping).
    #[test]
    fn huge_values_clamp_to_the_limit_in_every_field() {
        let past = 1i64 << 50; // far past every limit, far from i64 overflow
        for kind in [Kind::Sine, Kind::Pulse, Kind::Dc] {
            for f in ALL_FIELDS.into_iter().filter(|&f| f != Field::Type) {
                for (huge, reference) in [
                    (i64::MAX, past),
                    (i64::MIN, -past),
                    (i64::MAX - 1, past),
                    (i64::MIN + 1, -past),
                ] {
                    let mut base = GenSettings::new();
                    base.set_kind(kind);
                    base.set(Field::Ampl, 1001); // odd: the centre carries a half mV
                    let (mut a, mut b) = (base, base);
                    a.set(f, huge);
                    b.set(f, reference);
                    assert_eq!(snapshot(&a), snapshot(&b), "{kind:?} {f:?} {huge}");
                }
            }
        }
    }

    /// The limits themselves, as numbers (the test above shows only that a huge value is cut to the
    /// same value for every size of it).
    #[test]
    fn huge_values_clamp_to_these_limits() {
        let mut s = GenSettings::new();
        s.set(Field::Ohm, i64::MAX);
        assert_eq!(s.get(Field::Ohm), 10_000);
        s.set(Field::Ohm, i64::MIN);
        assert_eq!(s.get(Field::Ohm), 1);
        s.set(Field::Freq, i64::MAX);
        assert_eq!(s.get(Field::Freq), s.shape().max_uhz() as i64);
        s.set(Field::Freq, i64::MIN);
        assert_eq!(s.get(Field::Freq), gen::MIN_UHZ as i64);
        s.set(Field::Symmetry, i64::MAX);
        assert_eq!(s.get(Field::Symmetry), 1000);
        s.set(Field::Symmetry, i64::MIN);
        assert_eq!(s.get(Field::Symmetry), 0);
        s.set_kind(Kind::Pulse);
        s.set(Field::Duty, i64::MAX);
        assert_eq!(s.get(Field::Duty), 999);
        s.set(Field::Duty, i64::MIN);
        assert_eq!(s.get(Field::Duty), 1);
        s.set(Field::Rise, i64::MAX);
        assert_eq!(s.get(Field::Rise), s.edge_max_ns());
        s.set(Field::Rise, i64::MIN);
        assert_eq!(s.get(Field::Rise), 0);
    }

    #[test]
    fn width_past_the_period_is_the_largest_duty() {
        let mut s = GenSettings::new();
        s.set_kind(Kind::Pulse);
        for w in [i64::MAX, 273_848_469_157_800, s.get(Field::Period) * 2, s.get(Field::Period)] {
            s.set(Field::Width, w);
            assert_eq!(s.get(Field::Duty), 999, "width {w}");
        }
        s.set(Field::Width, i64::MIN);
        assert_eq!(s.get(Field::Duty), 1);
    }

    #[test]
    fn offset_past_the_room_is_the_room() {
        for ampl in [1000, 1001] {
            for v in [i64::MAX, 1e100 as i64, i64::MAX / 2, i64::MAX / 4 + 1] {
                for sign in [-1, 1] {
                    let mut s = GenSettings::new();
                    s.set(Field::Ampl, ampl);
                    s.set(Field::Offset, sign * v);
                    assert_eq!(
                        s.get(Field::Offset),
                        sign * i64::from(s.offset_room()),
                        "ampl {ampl} v {sign}*{v}"
                    );
                }
            }
        }
    }

    /// The end of a sweep as the bode sweep runs it: `g` at Go, one write of `point_uhz`, then
    /// `user` changes (after the last write), then the give-back.
    fn sweep_then_user(g: &mut GenSettings, point_uhz: i64, user: impl FnOnce(&mut GenSettings)) {
        let mut kept = g.freq_dependent();
        g.set(Field::Freq, point_uhz);
        let point = g.freq_dependent();
        user(g);
        g.keep_edit(&mut kept, &point);
        g.give_back(&kept);
    }

    /// A record whose flatness lowers the limit at 30 MHz (3022 mV open circuit; 5000 mV at 1 Hz).
    fn low_at_30_mhz() -> GenCal {
        let c = GenCal::parse(TABLE).unwrap();
        let c = GenCal { flat: [0, 0, 0, 0, 0, 0, 10_000], ..c };
        assert_eq!((c.max_mv_at(30_000_000_000_000), c.max_mv_at(1_000_000_000)), (3022, 5000));
        c
    }

    /// One user edit while a sweep runs: `kept` takes what it set (`Sweep::edited`).
    fn user_edit(
        g: &mut GenSettings,
        kept: &mut FreqDependent,
        edit: impl FnOnce(&mut GenSettings),
    ) {
        let before = *g;
        edit(g);
        g.keep_edit(kept, &before.freq_dependent());
    }

    /// An amplitude and an offset set together at a point whose limit is lower than the one at Go:
    /// both come back as set (not the amplitude of the point's limit with the new High).
    #[test]
    fn give_back_keeps_an_amplitude_and_an_offset_set_at_a_lower_limit() {
        let mut g = GenSettings::new();
        g.set_cal(&low_at_30_mhz());
        g.set_high_z(true);
        g.set(Field::Ampl, 5000);
        let mut kept = g.freq_dependent();
        g.set(Field::Freq, 30_000_000_000_000);
        assert_eq!(g.get(Field::Ampl), 3022, "the point's limit cut the amplitude");
        user_edit(&mut g, &mut kept, |g| {
            g.set(Field::Ampl, 2000);
            g.set(Field::Offset, -500);
        });
        g.give_back(&kept);
        assert_eq!((g.get(Field::Ampl), g.get(Field::Offset)), (2000, -500));
        // the other order: the Offset has no room at the point's amplitude (3022 mV of 3022), the
        // set changes nothing, the amplitude set after it is the whole edit
        let mut g = GenSettings::new();
        g.set_cal(&low_at_30_mhz());
        g.set_high_z(true);
        g.set(Field::Ampl, 5000);
        let mut kept = g.freq_dependent();
        g.set(Field::Freq, 30_000_000_000_000);
        user_edit(&mut g, &mut kept, |g| {
            g.set(Field::Offset, -500);
            g.set(Field::Ampl, 2000);
        });
        g.give_back(&kept);
        assert_eq!((g.get(Field::Ampl), g.get(Field::Offset)), (2000, 0));
    }

    /// The shape stepped through DC and back during a sweep whose point cut the amplitude: the
    /// amplitude from before Go comes back (DC holds the cut one, `pre_dc_ampl`).
    #[test]
    fn give_back_keeps_the_amplitude_of_go_after_dc_and_back() {
        let mut g = GenSettings::new();
        g.set_cal(&low_at_30_mhz());
        g.set_high_z(true);
        g.set(Field::Ampl, 5000);
        let mut kept = g.freq_dependent();
        g.set(Field::Freq, 30_000_000_000_000);
        user_edit(&mut g, &mut kept, |g| g.set_kind(Kind::Dc));
        user_edit(&mut g, &mut kept, |g| g.set_kind(Kind::Sine));
        g.give_back(&kept);
        assert_eq!(g.get(Field::Ampl), 5000);
        // an Offset set in DC stays, with the amplitude of Go
        let mut g = GenSettings::new();
        g.set_cal(&low_at_30_mhz());
        g.set_high_z(true);
        g.set(Field::Ampl, 4000);
        let mut kept = g.freq_dependent();
        g.set(Field::Freq, 30_000_000_000_000);
        user_edit(&mut g, &mut kept, |g| g.set_kind(Kind::Dc));
        user_edit(&mut g, &mut kept, |g| {
            g.set(Field::Offset, 300);
        });
        user_edit(&mut g, &mut kept, |g| g.set_kind(Kind::Sine));
        g.give_back(&kept);
        assert_eq!((g.get(Field::Ampl), g.get(Field::Offset)), (4000, 300));
    }

    /// Go in Sine 4000 mV at High Z (peak 2500 mV), the sweep steps once; `Some(offset)` = the user
    /// sets the Offset after selecting DC.
    fn dc_in_the_sweep(offset: Option<i64>) -> (GenSettings, FreqDependent) {
        let mut g = GenSettings::new();
        g.set_high_z(true);
        g.set(Field::Ampl, 4000);
        assert_eq!(g.peak_mv(), 2500);
        let mut kept = g.freq_dependent();
        g.set(Field::Freq, 30_000_000);
        user_edit(&mut g, &mut kept, |g| g.set_kind(Kind::Dc));
        if let Some(o) = offset {
            user_edit(&mut g, &mut kept, |g| {
                g.set(Field::Offset, o);
            });
        }
        (g, kept)
    }

    /// DC selected during the sweep and the sweep ends in DC: DC shows the Offset the user set (or
    /// that of Go), at its minimum amplitude; leaving DC after the end gives the amplitude of Go.
    #[test]
    fn give_back_in_dc_keeps_the_offset_of_the_user() {
        for (offset, want, back) in [(Some(2000), 2000, 1000), (None, 0, 4000)] {
            let (mut g, kept) = dc_in_the_sweep(offset);
            g.give_back(&kept);
            assert_eq!(
                (g.kind, g.get(Field::Offset), g.ampl()),
                (Kind::Dc, want, AMPL_MIN_MV),
                "offset {offset:?}"
            );
            let saved = g.saved_bytes();
            let mut h = GenSettings::new();
            h.set_high_z(true);
            assert!(h.restore(&saved));
            assert_eq!((h.get(Field::Offset), h.ampl()), (want, AMPL_MIN_MV), "saved");
            g.set_kind(Kind::Sine);
            assert_eq!(g.get(Field::Ampl), back, "left DC, {offset:?}");
        }
    }

    /// Go in DC with an amplitude held before it, the user selects Sine during the sweep: the
    /// amplitude held comes back, with the Offset the user sets after it.
    #[test]
    fn give_back_after_go_in_dc_keeps_the_amplitude_held() {
        for offset in [None, Some(300)] {
            let mut g = GenSettings::new();
            g.set(Field::Ampl, 1000);
            g.set_kind(Kind::Dc);
            let mut kept = g.freq_dependent();
            g.set(Field::Freq, 30_000_000);
            user_edit(&mut g, &mut kept, |g| g.set_kind(Kind::Sine));
            if let Some(o) = offset {
                user_edit(&mut g, &mut kept, |g| {
                    g.set(Field::Offset, o);
                });
            }
            g.give_back(&kept);
            assert_eq!(
                (g.kind, g.get(Field::Ampl), g.get(Field::Offset)),
                (Kind::Sine, 1000, offset.unwrap_or(0)),
                "{offset:?}"
            );
            let mut h = GenSettings::new();
            assert!(h.restore(&g.saved_bytes()));
            assert_eq!(h.get(Field::Ampl), 1000);
        }
    }

    /// The peak at the end of the sweep is lower than the amplitude of Go around the Offset the
    /// user set in DC (High Z, peak 2500 mV; Go in Sine 4000 mV, or in DC with 4000 mV held):
    /// the Offset stays, the amplitude takes what the peak leaves (as the generator showed it).
    #[test]
    fn give_back_keeps_an_offset_of_the_user_the_peak_cuts_the_amplitude_around() {
        for go_in_dc in [false, true] {
            let mut g = GenSettings::new();
            g.set_high_z(true);
            g.set(Field::Ampl, 4000);
            if go_in_dc {
                g.set_kind(Kind::Dc);
            }
            let mut kept = g.freq_dependent();
            g.set(Field::Freq, 30_000_000);
            if !go_in_dc {
                user_edit(&mut g, &mut kept, |g| g.set_kind(Kind::Dc));
            }
            user_edit(&mut g, &mut kept, |g| {
                g.set(Field::Offset, 2000);
            });
            user_edit(&mut g, &mut kept, |g| g.set_kind(Kind::Sine));
            assert_eq!((g.get(Field::Ampl), g.get(Field::Offset)), (1000, 2000), "shown");
            let mut h = g;
            h.give_back(&kept);
            let want = (Kind::Sine, 1000, 2000);
            assert_eq!((h.kind, h.get(Field::Ampl), h.get(Field::Offset)), want, "dc {go_in_dc}");
            // the record written during the sweep (`App::saved_gen_bytes`) holds the same levels
            let mut r = GenSettings::new();
            r.set_high_z(true);
            assert!(r.restore(&h.saved_bytes()));
            assert_eq!((r.get(Field::Ampl), r.get(Field::Offset)), (1000, 2000), "saved");
        }
    }

    /// A frequency the user set (the sweep ends there) lowers the peak: it cuts the levels as it
    /// does without a sweep.
    #[test]
    fn give_back_cuts_the_levels_of_go_to_the_peak_as_a_new_frequency_does() {
        let mut g = GenSettings::new();
        g.set_cal(&low_at_30_mhz());
        g.set_high_z(true);
        g.set(Field::Ampl, 4000);
        g.set(Field::Offset, 500);
        let (mut kept, mut without) = (g.freq_dependent(), g);
        user_edit(&mut g, &mut kept, |g| {
            g.set(Field::Freq, 30_000_000_000_000);
        });
        g.give_back(&kept);
        assert_eq!((g.get(Field::Ampl), g.get(Field::Offset)), (3011, 5));
        without.set(Field::Freq, 30_000_000_000_000);
        assert_eq!(g, without);
    }

    /// One edit of the comparison below.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Edit {
        Set(Field, i64),
        Type(Kind),
        /// The load in Ohm, None = High Z.
        Load(Option<u16>),
    }

    /// Why the settings at a sweep point do not hold what an edit asked for.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
    enum Hidden {
        /// The settings showed the asked value already.
        AlreadyShown,
        /// The limits at the point's frequency cut the value.
        CutAtThePoint,
        /// High or Low moved by 1 mV, which is what an amplitude of 1 mV more or less does.
        OneMillivolt,
    }

    impl Edit {
        fn apply(self, g: &mut GenSettings) {
            match self {
                Edit::Set(field, v) => {
                    g.set(field, v);
                }
                Edit::Type(kind) => g.set_kind(kind),
                Edit::Load(ohm) => {
                    g.set_high_z(ohm.is_none());
                    if let Some(r) = ohm {
                        g.set(Field::Ohm, i64::from(r));
                    }
                }
            }
        }

        /// What `now` does not show of this edit made on `before`.
        fn hidden(self, before: &GenSettings, now: &GenSettings) -> Option<Hidden> {
            let Edit::Set(field, v) = self else { return None };
            if field != Field::Freq && before.kind == Kind::Dc && field != Field::Offset {
                return None; // refused, at every frequency
            }
            let step = (now.get(field) - before.get(field)).abs();
            if matches!(field, Field::High | Field::Low) && step == 1 {
                Some(Hidden::OneMillivolt)
            } else if now.get(field) != v {
                Some(Hidden::CutAtThePoint)
            } else {
                (step == 0).then_some(Hidden::AlreadyShown)
            }
        }
    }

    /// The settings after `edits` made one by one at the frequencies of a sweep (`points`, in uHz,
    /// in turn) that started from `go`; those after the same edits without a sweep, with the values
    /// asked for and with the values the points showed (an edit that changed nothing there left
    /// out); what the points hid. A frequency the user sets ends the steps.
    fn edits_in_a_sweep(
        go: &GenSettings,
        points: [i64; 2],
        edits: &[Edit],
    ) -> ([GenSettings; 3], Option<Hidden>) {
        let (mut g, mut asked, mut shown, mut hidden) = (*go, *go, *go, None);
        let mut kept = go.freq_dependent();
        for (i, &edit) in edits.iter().enumerate() {
            if kept.f_uhz == go.f_uhz {
                g.set(Field::Freq, points[i % 2]);
            }
            let before = g;
            user_edit(&mut g, &mut kept, |g| edit.apply(g));
            hidden = hidden.max(edit.hidden(&before, &g));
            edit.apply(&mut asked);
            match edit {
                Edit::Set(field, _) if g.get(field) == before.get(field) => {}
                Edit::Set(field, _) => Edit::Set(field, g.get(field)).apply(&mut shown),
                _ => edit.apply(&mut shown),
            }
        }
        g.give_back(&kept);
        ([g, asked, shown], hidden)
    }

    /// Every order of up to three edits of the levels, the load, Type DC and the frequency: after
    /// the sweep the generator is as the same edits leave it without one. Where a point could not
    /// show the value asked for, the value it showed counts.
    #[test]
    fn edits_in_a_sweep_end_on_what_they_give_without_one() {
        const LOW: i64 = 1_000_000_000; // uHz
        const HIGH: i64 = 30_000_000_000_000;
        let mut edits = std::vec![
            Edit::Type(Kind::Dc),
            Edit::Type(Kind::Sine),
            Edit::Load(None),
            Edit::Load(Some(50)),
            Edit::Set(Field::Freq, 5_000_000_000),
            Edit::Set(Field::Freq, HIGH),
        ];
        for (field, values) in [
            (Field::High, [1000, 2400, -301]),
            (Field::Low, [-1000, 300, -2001]),
            (Field::Ampl, [1000, 2001, 3500]),
            (Field::Offset, [0, 500, -1201]),
        ] {
            edits.extend(values.map(|v| Edit::Set(field, v)));
        }
        let mut orders: std::vec::Vec<std::vec::Vec<Edit>> = std::vec![std::vec![]];
        for (n, len) in [(0, 1), (1, 2), (2, 3)] {
            let longer: std::vec::Vec<_> = orders
                .iter()
                .filter(|o| o.len() == n)
                .flat_map(|o| edits.iter().map(move |&e| [o.as_slice(), &[e]].concat()))
                .collect();
            assert_eq!(longer.len(), edits.len().pow(len));
            orders.extend(longer);
        }
        let default_cal = GenCal::parse(TABLE).unwrap();
        let (mut cases, mut wrong) = (0u32, std::vec![]);
        let mut hidden_cases = std::collections::BTreeMap::new();
        for cal in [default_cal, low_at_30_mhz()] {
            for (ohm, kind, freq, points) in [
                (None, Kind::Sine, LOW, [HIGH, 2 * LOW]),
                (None, Kind::Sine, HIGH, [LOW, HIGH / 2]),
                (Some(50), Kind::Sine, LOW, [HIGH, 2 * LOW]),
                (Some(50), Kind::Sine, HIGH, [LOW, HIGH / 2]),
                (None, Kind::Dc, LOW, [HIGH, 2 * LOW]),
                (None, Kind::Dc, HIGH, [LOW, HIGH / 2]),
                (Some(50), Kind::Dc, LOW, [HIGH, 2 * LOW]),
            ] {
                for (ampl, offset) in [(1000, 0), (3000, 0), (4000, 500), (1501, -700)] {
                    let mut go = GenSettings::new();
                    go.set_cal(&cal);
                    Edit::Load(ohm).apply(&mut go);
                    go.set(Field::Freq, freq);
                    go.set(Field::Ampl, ampl);
                    go.set(Field::Offset, offset);
                    go.set_kind(kind);
                    for order in &orders {
                        let (ends, hidden) = edits_in_a_sweep(&go, points, order);
                        let [end, asked, shown] = ends.map(|g| {
                            // the amplitude DC holds shows when it is left
                            let mut left = g;
                            left.set_kind(Kind::Sine);
                            (g.saved_bytes(), left.saved_bytes())
                        });
                        cases += 1;
                        if end != asked && hidden.is_some() {
                            *hidden_cases.entry(hidden).or_insert(0u32) += 1;
                        }
                        let one_mv = hidden == Some(Hidden::OneMillivolt);
                        if (end != asked && hidden.is_none()) || (end != shown && !one_mv) {
                            wrong.push((ohm, kind, freq, ampl, offset, order.clone()));
                        }
                    }
                }
            }
        }
        eprintln!("{cases} cases, {} wrong, not as asked: {hidden_cases:?}", wrong.len());
        assert!(wrong.is_empty(), "{} of {cases}, first {:?}", wrong.len(), wrong[0]);
    }

    /// An edge the user set at the sweep's low frequency is cut to the period given back.
    #[test]
    fn give_back_cuts_an_edge_of_the_user_to_the_period_given_back() {
        let mut g = GenSettings::new();
        g.set_kind(Kind::Pulse);
        g.set(Field::Freq, 1_000_000_000_000); // 1 MHz
        sweep_then_user(&mut g, 10_000_000, |g| {
            g.set(Field::Rise, 1_000_000); // 1 ms at 10 Hz
            assert_eq!(g.get(Field::Rise), 1_000_000);
        });
        assert_eq!(g.f_uhz(), 1_000_000_000_000);
        assert!(u64::from(g.rise_ns) <= g.period_ns / 2, "Rise {} ns", g.rise_ns);
    }

    /// A shape the user selects during the sweep cuts the frequency given back to its limit.
    #[test]
    fn give_back_cuts_the_frequency_to_the_shape_the_user_selected() {
        let mut g = GenSettings::new();
        g.set(Field::Freq, 20_000_000_000_000); // Sine 20 MHz
        sweep_then_user(&mut g, 10_000_000, |g| g.set_kind(Kind::Ramp));
        assert_eq!(g.kind, Kind::Ramp);
        assert!(g.f_uhz() <= g.shape().max_uhz(), "{} uHz on a Ramp", g.f_uhz());
        assert_eq!(g.period_ns, div_round_u(gen::NS_X_UHZ, g.f_uhz()));
    }

    /// A shape selected at a point above its limit cuts the point, not the frequency given back.
    #[test]
    fn a_shape_selected_above_its_limit_keeps_the_frequency_from_before_go() {
        let mut g = GenSettings::new(); // Sine 1 kHz
        sweep_then_user(&mut g, 20_000_000_000_000, |g| g.set_kind(Kind::Ramp));
        assert_eq!((g.kind, g.f_uhz(), g.period_ns()), (Kind::Ramp, 1_000_000_000, 1_000_000));
    }

    /// The point cut High from 1200 to 1000 mV (Low -800 mV): an edit of one level value keeps the
    /// others from before Go.
    #[test]
    fn an_edit_of_one_level_gives_back_the_others() {
        for (field, v, want) in [
            (Field::Ampl, 500, (450, -50)),    // Offset 200
            (Field::Ampl, 1799, (1100, -699)), // one mV less: only Low moves at the point
            (Field::Offset, 0, (1000, -1000)), // Ampl 2000
            (Field::High, 900, (900, -800)),
            (Field::Low, -700, (1200, -700)),
        ] {
            let mut g = GenSettings::new();
            (g.hi_mv, g.lo_mv) = (1200, -800);
            let mut kept = g.freq_dependent();
            g.hi_mv = 1000;
            let point = g.freq_dependent();
            assert!(g.set(field, v));
            g.keep_edit(&mut kept, &point);
            g.give_back(&kept);
            assert_eq!((g.hi_mv, g.lo_mv), want, "{field:?}");
        }
    }

    /// More Cycles set at a low point lift the burst period there: after the sweep the count is the
    /// user's and the period the one from before Go.
    #[test]
    fn a_burst_period_lifted_by_the_cycles_comes_back() {
        let mut g = GenSettings::new(); // 1 kHz
        g.set_mod_mode(ModMode::Burst);
        g.set_mod(ModField::Period, 50_000);
        sweep_then_user(&mut g, 10_000_000, |g| g.set_mod(ModField::Cycles, 5));
        assert_eq!((g.modulation.count(), g.modulation.burst_period_us()), (5, 50_000));
    }

    /// A burst count the user set at a sweep point stays, cut to the carrier given back.
    #[test]
    fn give_back_cuts_a_burst_count_of_the_user_to_the_carrier_given_back() {
        let mut g = GenSettings::new();
        g.set(Field::Freq, 1_000_000); // 1 Hz
        g.set_mod_mode(ModMode::Burst);
        let mut user_count = 0;
        sweep_then_user(&mut g, 10_000_000_000, |g| {
            g.set_mod(ModField::Cycles, 65_535);
            user_count = g.modulation.count();
        });
        let mut fitted = g.modulation;
        fitted.fit_to_carrier(g.f_uhz());
        assert!(user_count > fitted.count(), "the user's count does not fit 1 Hz");
        assert_eq!(g.modulation.count(), fitted.count());
        assert_eq!(g.modulation.burst_period_us(), fitted.burst_period_us());
    }
}
