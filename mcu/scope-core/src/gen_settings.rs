//! The generator settings model: shape, frequency / period, levels at the load, symmetry,
//! duty, edges, built-in waveform, load and the open-circuit amplitude limit, with the limits that tie them together.
//! The screen (`ui::gen_screen::GenUi`: row selection, alternate-field bits, digit cursors, the key notes), the SCPI tree and
//! the console read / write this one struct (`App::gen`); none of them owns a copy. Saved form (`GenSettings::saved_bytes` /
//! `restore`, the settings record's optional generator block `settings::Saved::gen`): shape, Type, frequency / period,
//! levels, symmetry, duty, edges and load; never the output state (power-up = off), the modulation (power-up = Off) or a
//! file / serial test frame Type (power-up shape). The generator zero trim is `settings::Saved::gen_zero`.
//!
//! Levels are AT THE LOAD (gen.rs): amplitude >= 10 mVpp, every level within +-peak, peak = half the record's largest
//! open-circuit amplitude seen at the load (spec: amplitude 2.5 Vpp at 50 ohm, offset (High Z) +-(2.5 V - A/2), i.e.
//! 5 Vpp open circuit).

use crate::decode_patterns;
use crate::gen::{self, Arb, FlatLimit, Gen, GenCal, Load, Shape};
pub use crate::gen_mod::{
    BURST_US_MAX, DEPTH_MAX, F2_HZ_MAX, GenMod, ModField, ModMode, NOISE_MAX, RATE_DHZ_MAX,
    RATE_DHZ_MIN, SWEEP_MS_MAX, SWEEP_MS_MIN,
};
use crate::num::div_round_u;

/// The Type list: the 16 built-in waveforms (`Arb::ALL`), then ARB1..ARB8 (the files ARB1.CSV.. ARB8.CSV) = `arb`
/// 16..=23, then the serial test frames UART, LIN, CAN = `arb` 24..=26 (the saved number keeps its meaning; no
/// settings-format change).
pub const TYPE_COUNT: usize = 27;
/// The Type value of file slot 1.
pub const FILE_FIRST: u8 = 16;
/// The Type value of the first serial test frame (UART).
pub const BITS_FIRST: u8 = 24;
/// The `decode_patterns::PATTERNS` index each serial test frame Type plays (UART = uart_4b, LIN good, CAN good; the
/// bad-checksum patterns 2 and 4 stay console-only `GEN BITS<p>`).
pub const BITS_PATTERN: [u8; 3] = [0, 1, 3];

/// The Type value of the serial test frame that plays pattern `p`, if it has one.
fn bits_type(p: u8) -> Option<u8> {
    BITS_PATTERN.iter().position(|&q| q == p).map(|i| BITS_FIRST + i as u8)
}

/// One entry of the Type list (`arb` value 0..TYPE_COUNT).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TypeEntry {
    /// A built-in waveform.
    Builtin(Arb),
    /// The file slot ARB<n>, n in 1..=8.
    File(u8),
    /// A serial test frame: index into `BITS_PATTERN` (UART, LIN, CAN).
    Frame(usize),
}

impl TypeEntry {
    /// The entry of a Type value; None at TYPE_COUNT and above.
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
}

/// The Type list entry `v` (0..TYPE_COUNT): the built-in waveform name, ARB<n> or the frame name;
/// a value past the list reads as built-in 0.
pub fn type_name(v: u8) -> &'static str {
    const FILES: [&str; 8] = ["ARB1", "ARB2", "ARB3", "ARB4", "ARB5", "ARB6", "ARB7", "ARB8"];
    const FRAMES: [&str; 3] = ["UART", "LIN", "CAN"];
    match TypeEntry::from_u8(v) {
        Some(TypeEntry::File(n)) => FILES[usize::from(n - 1)],
        Some(TypeEntry::Frame(i)) => FRAMES[i],
        Some(TypeEntry::Builtin(a)) => a.name(),
        None => Arb::ALL[0].name(),
    }
}

/// The shape kind and the Type value (`GenSettings::type_pair`): what a refused / failed file
/// selection can be taken
/// back to (`type_fallback`).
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

/// The pair (`GenSettings::type_pair`) a refused / failed file selection falls back to: the pair before the selection (its
/// shape keeps playing), or built-in 0 when there is none (it equals the current pair: a re-render, or the previous pair
/// itself failed: the caller sets `prev` to the result, so a second failure lands here).
pub fn type_fallback(prev: TypePair, cur: TypePair) -> TypePair {
    if prev != cur { prev } else { TYPE_PAIR_ARB0 }
}

/// What a GEN change means while an arbitrary-wave file load runs: a change that re-renders the table or switches the
/// output on / off aborts the load first (`Rerender`), a write of settings only is `Refuse`d (note "Busy").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadGate {
    Go,
    Rerender,
    Refuse,
}

/// `loading`: a file load runs; `before` / `after`: the settings around the change.
pub fn load_gate(loading: bool, before: &GenSettings, after: &GenSettings) -> LoadGate {
    if !loading {
        LoadGate::Go
    } else if after.on != before.on || !gen::same_table(&before.gen(), &after.gen()) {
        LoadGate::Rerender
    } else {
        LoadGate::Refuse
    }
}

/// Smallest amplitude at the load (spec 0.01 Vpp).
pub const AMPL_MIN_MV: i64 = 10;
/// Open-circuit amplitude limit until the fw sets the record's (`GenCal::max_mv`): 5 Vpp (spec, see top).
pub const DEFAULT_MAX_OC_MV: u32 = 5000;
const PERIOD_MAX_NS: u64 = gen::NS_X_UHZ / gen::MIN_UHZ;
const OHM_MAX: i64 = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Sine,
    Square,
    Ramp,
    Pulse,
    Arb,
    /// A steady level set by the Offset (the table is constant, `Shape::Dc`). Appended: a saved form holds the
    /// `Kind::ALL` index, so the earlier kinds keep their numbers.
    Dc,
}

impl Kind {
    /// Position in `ALL` (the declaration order; the saved form holds it).
    pub fn index(self) -> u8 {
        self as u8
    }

    /// The kind at `ALL` position `i`.
    pub fn from_index(i: u8) -> Option<Kind> {
        Kind::ALL.get(usize::from(i)).copied()
    }

    pub const ALL: [Kind; 6] =
        [Kind::Sine, Kind::Square, Kind::Ramp, Kind::Pulse, Kind::Arb, Kind::Dc];
    pub fn name(self) -> &'static str {
        match self {
            Kind::Sine => "Sine",
            Kind::Square => "Square",
            Kind::Ramp => "Ramp",
            Kind::Pulse => "Pulse",
            Kind::Arb => "Arb",
            Kind::Dc => "DC",
        }
    }
}

/// One generator parameter (what a screen row edits, what SCPI addresses).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Freq,
    Period,
    Ampl,
    High,
    Offset,
    Low,
    Symmetry,
    Width,
    Duty,
    Rise,
    Fall,
    Type,
    Ohm,
    HighZ,
}
/// Number of `Field`s.
pub const FIELDS: usize = Field::HighZ as usize + 1;

impl Field {
    pub fn label(self) -> &'static str {
        match self {
            Field::Freq => "Frequency",
            Field::Period => "Period",
            Field::Ampl => "Amplitude",
            Field::High => "High level",
            Field::Offset => "Offset",
            Field::Low => "Low level",
            Field::Symmetry => "Symmetry",
            Field::Width => "Pulse width",
            Field::Duty => "Duty cycle",
            Field::Rise => "Rise time",
            Field::Fall => "Fall time",
            Field::Type => "Type",
            Field::Ohm | Field::HighZ => "Load",
        }
    }
    /// The F2 label: what F2 switches to (None: F2 does nothing on this row).
    pub fn alternate(self) -> Option<&'static str> {
        Some(match self {
            Field::Freq => "Period",
            Field::Period => "Frequency",
            Field::Ampl => "High",
            Field::High => "Amplitude",
            Field::Offset => "Low",
            Field::Low => "Offset",
            Field::Width => "Duty",
            Field::Duty => "Width",
            Field::Rise => "Fall",
            Field::Fall => "Rise",
            Field::Type => "Next",
            Field::Ohm => "High Z",
            Field::HighZ => "Ohm",
            Field::Symmetry => return None,
        })
    }
}

/// Length of `GenSettings::saved_bytes` (a change of this layout = a new block magic in crate settings): kind index,
/// Type, f_uhz (u64), period_ns (u64), hi_mv, lo_mv (i32), symmetry, duty (u16), rise_ns, fall_ns (u32), ohm (u16), High Z;
/// little endian.
pub const GEN_SAVED_LEN: usize = 41;
/// The saved form of a `GenSettings` (`saved_bytes` / `restore`).
pub type GenSaved = [u8; GEN_SAVED_LEN];
/// Largest level magnitude a saved form may hold (mV): a larger one is not a record this code wrote.
const SAVED_LEVEL_MAX: i32 = 100_000;

/// Generator settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GenSettings {
    pub kind: Kind,
    /// Frequency and period are both kept: each is exact while it is the edited one, the other is derived.
    f_uhz: u64,
    period_ns: u64,
    /// High / low level at the load (mV): amplitude = hi - lo, offset = (hi + lo) / 2.
    hi_mv: i32,
    lo_mv: i32,
    symmetry: u16,
    duty: u16,
    /// The amplitude (mV) held while the kind is DC (0 = none): `set_kind` gives it back on leaving DC. RAM only: the
    /// saved form (41 B) has no room, so a DC record restored at boot and then left keeps the minimum amplitude.
    pre_dc_ampl: u16,
    rise_ns: u32,
    fall_ns: u32,
    arb: u8,
    ohm: u16,
    high_z: bool,
    /// The largest open-circuit amplitude (mV), far below 65 V.
    max_oc_mv: u16,
    /// The record the limit comes from (`set_cal`): its flatness lowers the limit at high frequencies (`GenCal::max_mv_at`).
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

impl GenSettings {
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
            max_oc_mv: DEFAULT_MAX_OC_MV as u16,
            cal: None,
            on: false,
            modulation: GenMod::new(),
        }
    }

    /// The output setting for gen::apply.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn gen(&self) -> Gen {
        Gen {
            shape: self.shape(),
            f_uhz: self.f_uhz,
            ampl_mv: self.ampl() as u32,
            offset_mv: self.get(Field::Offset) as i32,
            load: if self.high_z { Load::HighZ } else { Load::Ohm(self.ohm) },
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
    /// The file slot (1..=8) the Type row holds, if the shape is an Arb whose Type is ARB<n> (`arb` 16..=23).
    /// A Gen of a file slot is loaded from its file (files::arb), never rendered by `gen::apply`.
    pub fn file_slot(&self) -> Option<u8> {
        (self.kind == Kind::Arb && (FILE_FIRST..BITS_FIRST).contains(&self.arb))
            .then(|| self.arb - FILE_FIRST + 1)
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
    /// The Type value: the built-in waveform (`Arb::ALL`) 0..=15, the file slot ARB<n> = 15 + n, or a serial test frame
    /// (`BITS_FIRST`..; `TYPE_COUNT`).
    pub fn arb(&self) -> u8 {
        self.arb
    }

    /// Select a shape (F1 / SCPI :FUNCtion): `put_kind`, and Arb with a serial test frame Type takes the frame's bit rate.
    pub fn set_kind(&mut self, k: Kind) {
        self.put_kind(k);
        self.sync_serial_rate();
    }

    /// The shape without the serial bit rate (`take` / `set_type_pair` put a state back): the frequency follows its limit.
    /// DC: the amplitude collapses to its minimum around the offset (so the offset has its full range, peak - 5 mV; the
    /// amplitude / High / Low sets are refused while DC) and the modulation goes Off with its noise.
    /// Leaving DC gives back the amplitude held before it (centred on the current offset, clamped by the limits).
    fn put_kind(&mut self, k: Kind) {
        let was_dc = self.kind == Kind::Dc;
        let held =
            if was_dc { self.pre_dc_ampl } else { self.ampl().min(i64::from(u16::MAX)) as u16 };
        self.kind = k;
        if self.f_uhz > self.shape().max_uhz() {
            self.set(Field::Freq, self.f_uhz as i64); // the new shape's limit cuts the frequency; else the exact period stays
        }
        self.reclamp_levels(); // the amplitude limit depends on the shape
        if was_dc && k != Kind::Dc && held != 0 {
            self.set(Field::Ampl, i64::from(held));
            self.pre_dc_ampl = 0;
        }
        if k == Kind::Dc {
            if !was_dc {
                self.pre_dc_ampl = held;
            }
            let o = self.get(Field::Offset);
            self.modulation.set_mode(ModMode::Off);
            self.modulation.set_noise(0);
            self.put_levels(AMPL_MIN_MV / 2, -AMPL_MIN_MV / 2);
            self.set(Field::Offset, o);
        }
    }

    /// Take a setting made elsewhere (console `GEN`): shape, frequency, levels and load, clamped to the limits of the
    /// loaded calibration (`set_cal`) like a key; `gen()` is what then goes to the generator.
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
            Shape::Arb(_) | Shape::File(_) => Kind::Arb,
            // the serial test frames are Types of the Arb kind; the other patterns (bad checksum / CRC) are console-only:
            // the screen keeps a sine, the console sets the table itself
            Shape::Bits(p) => {
                if bits_type(p).is_some() {
                    Kind::Arb
                } else {
                    Kind::Sine
                }
            }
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
                self.set(Field::Type, i64::from(a.index()));
            }
            Shape::File(n) => {
                self.set(Field::Type, i64::from(FILE_FIRST) + i64::from(n.clamp(1, 8)) - 1);
            }
            // the frequency is the caller's (the Type row's selection sets table_hz, a console GEN keeps its own)
            Shape::Bits(p) => {
                if let Some(t) = bits_type(p) {
                    self.arb = t;
                }
            }
            Shape::Sine | Shape::Square { .. } | Shape::Dc => {}
        }
        // centred first, so the amplitude has its full range; then the offset moves within the limits
        self.put_levels(AMPL_MIN_MV / 2, -AMPL_MIN_MV / 2);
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

    /// The open-circuit amplitude limit (the record's, lowered where its flatness correction would overflow the gain
    /// word): the minimum of `GenCal::max_mv_at` over the frequencies the mode reaches (`gen_mod::mod_reach`: the carrier;
    /// Sweep fc..f2; FM fc +/- deviation), because the output amplitude is one constant for the whole mode. Evaluated at
    /// the ends and the flatness knots inside the range (`FlatLimit::max_mv_in`).
    pub fn max_oc_mv(&self) -> u32 {
        let own = u32::from(self.max_oc_mv);
        let mv = self.cal.map_or(own, |c| {
            let (lo, hi) =
                crate::gen_mod::mod_reach(self.f_uhz, self.shape().max_uhz(), &self.modulation);
            own.min(c.max_mv_in(lo, hi))
        });
        mv.max(2 * AMPL_MIN_MV as u32)
    }

    /// The generator record the limits come from: `GenCal::max_mv`, and `GenCal::max_mv_at` at the frequency; levels
    /// re-clamped (also on every later frequency change).
    pub fn set_cal(&mut self, cal: &GenCal) {
        self.set_limit(cal.flat_limit());
    }

    /// `set_cal` from the small value (copying the limit between settings).
    pub fn set_limit(&mut self, cal: FlatLimit) {
        self.cal = Some(cal);
        self.max_oc_mv = cal.max_mv().clamp(2 * AMPL_MIN_MV as u32, u32::from(u16::MAX)) as u16;
        self.reclamp_levels();
    }

    /// The record `set_cal` took.
    pub fn cal(&self) -> Option<FlatLimit> {
        self.cal
    }

    /// Half the largest amplitude at the load (mV).
    pub fn peak_mv(&self) -> i64 {
        let oc = i64::from(self.max_oc_mv());
        let at_load = if self.high_z {
            oc
        } else {
            oc * i64::from(self.ohm) / (i64::from(self.ohm) + i64::from(gen::SOURCE_OHM))
        };
        at_load / 2
    }
    /// Clamp the levels to +-`peak_mv` (it moves with the modulation's reach too: `set_mod`).
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn reclamp_levels(&mut self) {
        let p = self.peak_mv();
        let (hi, lo) = self.levels();
        let (mut hi, mut lo) = (hi.min(p), lo.max(-p));
        if hi - lo < AMPL_MIN_MV {
            lo = hi - AMPL_MIN_MV;
            if lo < -p {
                lo = -p;
                hi = -p + AMPL_MIN_MV;
            }
        }
        self.put_levels(hi, lo);
    }

    /// (high, low) in mV, as the arithmetic with the `i64` field values takes them.
    fn levels(&self) -> (i64, i64) {
        (i64::from(self.hi_mv), i64::from(self.lo_mv))
    }

    /// Every caller has clamped the levels to `peak_mv` (below 33 V) or `SAVED_LEVEL_MAX`.
    fn put_levels(&mut self, hi: i64, lo: i64) {
        (self.hi_mv, self.lo_mv) = (hi as i32, lo as i32);
    }

    /// High - low (mV).
    fn ampl(&self) -> i64 {
        i64::from(self.hi_mv - self.lo_mv)
    }

    /// High + low: twice the offset (mV).
    fn centre(&self) -> i64 {
        i64::from(self.hi_mv + self.lo_mv)
    }

    /// The largest amplitude (mV) the load and the offset leave (Field::Ampl's clamp).
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn ampl_max(&self) -> i64 {
        // An odd centre moves one half mV to the even one (see `centre_for`), toward zero: one mV more room.
        let c = self.centre();
        (2 * self.peak_mv() - c.abs() + (c & 1)).max(AMPL_MIN_MV)
    }
    /// The centre (hi + lo, half mV units) for amplitude `a`: hi and lo are whole mV, so c + a must be even. An odd c + a moves the
    /// centre by one half mV inside the shown Offset's bucket (`get`: half a mV rounds toward zero, so the bucket holds both parities):
    /// an even centre away from zero, an odd one toward zero. The shown Offset never changes and a later step undoes the move.
    fn centre_for(c: i64, a: i64) -> i64 {
        if (c + a) & 1 == 0 {
            c
        } else if c & 1 == 0 {
            c + if c < 0 { -1 } else { 1 }
        } else {
            c - c.signum()
        }
    }
    /// The largest offset magnitude (mV) the amplitude leaves (peak - amplitude / 2, half a mV rounded down as `get` shows it).
    pub fn offset_room(&self) -> i64 {
        (self.peak_mv() - (self.ampl() + 1) / 2).max(0)
    }
    /// The load in Ohm (None = High Z).
    pub fn load_ohm(&self) -> Option<u16> {
        (!self.high_z).then_some(self.ohm)
    }

    /// Field value in its 10^base units.
    pub fn get(&self, f: Field) -> i64 {
        match f {
            Field::Freq => self.f_uhz as i64,
            Field::Period => self.period_ns as i64,
            Field::Ampl => self.ampl(),
            Field::High => self.levels().0,
            Field::Low => self.levels().1,
            // Half a mV rounds toward zero: with whole mV levels an odd amplitude puts the centre on a half mV, and both parities of the
            // centre must show the same Offset (a 1 mV amplitude step never moves it; away from zero, 0 and an odd amplitude showed 1).
            Field::Offset => self.centre() / 2,
            Field::Symmetry => i64::from(self.symmetry),
            Field::Duty => i64::from(self.duty),
            Field::Width => (u64::from(self.duty) * self.period_ns / 1000) as i64,
            Field::Rise => i64::from(self.rise_ns),
            Field::Fall => i64::from(self.fall_ns),
            Field::Type => i64::from(self.arb),
            Field::Ohm => i64::from(self.ohm),
            Field::HighZ => 0,
        }
    }

    /// An Arb kind holding a serial test frame Type plays it at its bit rate when the table repeats at `table_hz`; the Freq row
    /// stays editable afterwards. Applied when the Type is set and when the kind becomes Arb.
    fn sync_serial_rate(&mut self) {
        if let (Kind::Arb, Some(TypeEntry::Frame(i))) = (self.kind, TypeEntry::from_u8(self.arb)) {
            let pat = &decode_patterns::PATTERNS[usize::from(BITS_PATTERN[i])];
            self.set(Field::Freq, i64::from(pat.table_hz()) * 1_000_000);
        }
    }

    /// The edges are at most half a period (`Sampler::new` cuts them there); a shorter period takes them along.
    fn reclamp_edges(&mut self) {
        let half = (self.period_ns / 2).min(u64::from(u32::MAX)) as u32;
        self.rise_ns = self.rise_ns.min(half);
        self.fall_ns = self.fall_ns.min(half);
    }

    /// Invariant: the burst count fits the carrier (`burst_max_count`) and the burst period is >= its carrier-derived
    /// minimum (`GenMod::burst_min_us`), in every mode
    /// (it is its own field, so entering Burst finds it valid). A carrier change (the one place: `set` Freq / Period, so console
    /// `GEN`, SCPI, the keys, `set_kind` and `take` all pass here) clamps the period UP, like a Cycles step does on the screen
    /// (N cycles of a longer carrier period need a longer burst period). A Manual burst keeps its (hidden) period valid too.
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
    pub fn set_noise(&mut self, k: i64) {
        if self.kind != Kind::Dc {
            self.modulation.set_noise(k);
        }
    }
    /// The noise of level `k` in uV peak-to-peak at the load (`gen::noise_uvpp`): the level's DAC codes x the
    /// open-circuit uV per code of the band the current amplitude uses, at the set load. The noise is added after the
    /// gain, so it does not follow the amplitude except by the band (band 0 below the top band's first amplitude, else
    /// the top band).
    #[inline(always)]
    pub fn noise_uvpp(&self, k: u8) -> u32 {
        let load = if self.high_z { Load::HighZ } else { Load::Ohm(self.ohm) };
        gen::noise_uvpp(self.cal.as_ref(), load, self.ampl(), k)
    }

    /// Set the modulation mode (Mod row keys, SCPI `:MODulation:TYPE`, console `GEN MOD`): the mode only (the sweep time and
    /// the burst period are kept); the levels are re-clamped to the mode's amplitude limit.
    pub fn set_mod_mode(&mut self, mode: ModMode) {
        if self.kind == Kind::Dc {
            return; // DC has no modulation (the constant table carries nothing to modulate)
        }
        self.modulation.set_mode(mode);
        self.reclamp_levels(); // the limit depends on the frequencies the mode reaches
    }

    /// Sweep / AM / FM / burst (default Off).
    #[inline(always)]
    pub fn modulation(&self) -> &GenMod {
        &self.modulation
    }

    /// Take a whole modulation (console `GEN MOD`); the levels as in `set_mod`.
    pub fn set_modulation(&mut self, m: GenMod) {
        self.modulation = m;
    }

    /// Set a modulation field, clamped at the carrier. A new sweep stop / FM deviation moves the
    /// amplitude limit: the
    /// levels follow with `reclamp_levels` when the edit is complete (`step_mod`, app
    /// `gen_change`), so a SCPI message
    /// of several sets is limited once, at its end.
    pub fn set_mod(&mut self, f: ModField, v: i64) {
        self.modulation.set(f, v, self.f_uhz);
    }

    pub fn set_mod_log(&mut self, on: bool) {
        self.modulation.set_log(on);
    }

    /// The burst starts by hand; its (hidden) period is kept.
    pub fn set_mod_manual(&mut self, on: bool) {
        self.modulation.set_manual(on);
    }

    /// A key step of `step` units on a modulation field, the levels re-clamped; true = the
    /// setting changed. FM keeps
    /// the deviation inside the shape's range. The burst period has Manual below its shortest
    /// value: a step down past
    /// it turns Manual on; from Manual, Up goes back to the kept period and Down stays.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn step_mod(&mut self, f: ModField, step: i64) -> bool {
        let before = self.modulation;
        let mut want = self.modulation.get(f) + step;
        match f {
            ModField::Dev => {
                let lim = GenMod::dev_limit_hz(self.f_uhz, self.shape().max_uhz());
                want = want.min(i64::from(lim));
            }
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

    /// The saved form (layout: `GEN_SAVED_LEN`). The shape is the `Kind::ALL` index, so a later kind (an index this
    /// build does not know) restores as the power-up shape instead of rejecting the block.
    #[cfg_attr(target_os = "none", optimize(size))] // cold: per pass in the saver's note, never per sample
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

    /// Take a saved form (`saved_bytes`) at power-up: every value through the limits a key edit has (the record's
    /// limit comes later with `set_cal`, which re-clamps the levels). Not restored: the output state and the modulation
    /// (as they are), a file or serial test frame Type and an unknown kind index (the shape and Type stay as they are).
    /// false = a field no build writes (High Z flag not 0/1, levels inverted or out of range): nothing changed.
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
            || hi.abs() > SAVED_LEVEL_MAX
            || lo.abs() > SAVED_LEVEL_MAX
            || i64::from(hi) - i64::from(lo) < AMPL_MIN_MV
        {
            return false;
        }
        self.high_z = b[40] == 1;
        self.pre_dc_ampl = 0; // a DC record leaves DC at the minimum amplitude (see the field)
        self.set(Field::Ohm, u16_at(38));
        // a file / serial test frame Type needs its file or bit rate: an Arb with one keeps the power-up shape and Type.
        // Another kind never plays its Type (it stays from the last Arb, e.g. console `GEN BITS0` then `GEN SIN`): the
        // shape restores and the Type stays the power-up one (on the unit Square came back as the power-up Sine)
        if let Some(k) = Kind::from_index(b[0]) {
            let built_in_type = b[1] < FILE_FIRST;
            if built_in_type || k != Kind::Arb {
                self.kind = k;
            }
            if built_in_type {
                self.arb = b[1];
            }
        }
        // the frequency first (its period follows), then the period: equal to the derived one when the frequency was
        // the edited value, else it sets the period exactly and derives the same frequency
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

    /// Set a field (clamped to the shape's / load's limits; dependent values follow). False when
    /// the shape has no such field: DC takes its level only from Offset, so Ampl / High / Low are
    /// refused.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn set(&mut self, f: Field, v: i64) -> bool {
        let max_uhz = self.shape().max_uhz();
        match f {
            Field::Freq => {
                self.f_uhz = (v.max(0) as u64).clamp(gen::MIN_UHZ, max_uhz);
                self.period_ns = div_round_u(gen::NS_X_UHZ, self.f_uhz);
                self.reclamp_edges();
                self.reclamp_burst_period();
                self.reclamp_levels(); // the amplitude limit depends on the frequency
            }
            Field::Period => {
                let min_ns = gen::NS_X_UHZ.div_ceil(max_uhz);
                self.period_ns = (v.max(0) as u64).clamp(min_ns, PERIOD_MAX_NS);
                self.f_uhz =
                    div_round_u(gen::NS_X_UHZ, self.period_ns).clamp(gen::MIN_UHZ, max_uhz);
                self.reclamp_edges();
                self.reclamp_burst_period();
                self.reclamp_levels();
            }
            Field::Ampl | Field::High | Field::Low if self.kind == Kind::Dc => return false,
            Field::Ampl => {
                let c = self.centre();
                let a = v.clamp(AMPL_MIN_MV, self.ampl_max());
                let hi = (Self::centre_for(c, a) + a) / 2;
                self.put_levels(hi, hi - a);
            }
            Field::High => {
                let (_, lo) = self.levels();
                self.put_levels(v.min(self.peak_mv()).max(lo + AMPL_MIN_MV), lo);
            }
            Field::Low => {
                let (hi, _) = self.levels();
                self.put_levels(hi, v.max(-self.peak_mv()).min(hi - AMPL_MIN_MV));
            }
            Field::Offset => {
                let p = self.peak_mv();
                let (hi, lo) = self.levels();
                let c = hi + lo;
                // Past 3 * peak + 1 mV the shift already sits on its limit (the centre is within +-2 * peak): the cut keeps
                // `2 * v` far from i64 overflow and gives the same result.
                let v = v.clamp(-(4 * p + 4), 4 * p + 4);
                // The centre that shows v: with an odd amplitude it is odd, half a mV beyond v (v = 0 keeps its side).
                let side = if v != 0 {
                    v.signum()
                } else if c < 0 {
                    -1
                } else {
                    1
                };
                let d = ((2 * v + (c & 1) * side - c) / 2).min(p - hi).max(-p - lo);
                self.put_levels(hi + d, lo + d);
            }
            Field::Symmetry => self.symmetry = v.clamp(0, 1000) as u16,
            Field::Duty => self.duty = v.clamp(1, 999) as u16,
            Field::Width => {
                // A width of one period or more is the largest duty; the cut keeps `* 1000` inside u64.
                let width_ns = (v.max(0) as u64).min(self.period_ns);
                let duty = div_round_u(width_ns * 1000, self.period_ns);
                self.duty = duty.clamp(1, 999) as u16;
            }
            Field::Rise => {
                self.rise_ns =
                    v.clamp(0, (self.period_ns / 2).min(u64::from(u32::MAX)) as i64) as u32;
            }
            Field::Fall => {
                self.fall_ns =
                    v.clamp(0, (self.period_ns / 2).min(u64::from(u32::MAX)) as i64) as u32;
            }
            Field::Type => {
                self.arb = v.rem_euclid(TYPE_COUNT as i64) as u8;
                self.sync_serial_rate();
            }
            Field::Ohm => {
                self.ohm = v.clamp(1, OHM_MAX) as u16;
                self.reclamp_levels();
            }
            Field::HighZ => {}
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_record::{TABLE, device_table};
    use recorded::recorded;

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

    /// The Type list = the 16 built-in names, then ARB1..ARB8 = 16..=23, then UART / LIN / CAN = 24..=26 in the existing `arb: u8`.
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

    /// A Gen for a file slot is a `Shape::File`, never a built-in shape (it is not rendered by `gen::apply`).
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
        // the table model has no samples of a file (the table comes from the file), the top frequency is the arb's
        assert_eq!(gen::sample(Shape::File(1), 1_000_000, 100), 0);
        assert_eq!(Shape::File(1).max_uhz(), Shape::Arb(Arb::ALL[0]).max_uhz());
        // two file slots are two tables; a slot to itself is the same table (retune)
        let g = |n| Gen { shape: Shape::File(n), ..Gen::default() };
        assert!(gen::same_table(&g(2), &g(2)) && !gen::same_table(&g(2), &g(3)));
    }

    /// The serial test frame Types: selecting one sets the pattern's table_hz (100 Hz / 100 Hz / 1 kHz), the frequency stays
    /// editable; `take` maps the listed `Shape::Bits` patterns to the Type (the bad-checksum ones stay a sine) and keeps
    /// the console's frequency.
    #[test]
    fn serial_frame_types_and_take() {
        for (v, hz) in [(24, 100u64), (25, 100), (26, 1000)] {
            let mut s = arb_with(v);
            assert_eq!((s.f_uhz(), s.arb()), (hz * 1_000_000, v as u8), "Type {v}");
            assert_eq!(
                decode_patterns::PATTERNS[usize::from(BITS_PATTERN[(v - 24) as usize])].table_hz(),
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
                    (s.kind, s.shape()),
                    (Kind::Sine, Shape::Sine),
                    "pattern {p} stays console-only"
                ),
            }
        }
        // a Type on another kind is that kind's shape and sets no frequency
        let mut s = GenSettings::new();
        s.set(Field::Type, 25);
        assert_eq!((s.shape(), s.f_uhz()), (Shape::Sine, 1_000_000_000));
    }

    /// The (kind, Type) pair a failed selection goes back to: one byte, round trip; a second failure = built-in 0.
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

    /// While a file load runs: a re-render or an output change aborts it first, a settings-only write is refused.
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
        assert_eq!(core::mem::size_of::<GenMod>(), 20);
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

    /// The burst count is cut to what the period register holds at the carrier, when set and on a carrier change.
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

    /// Every carrier change (console `GEN` = `take`, SCPI / key Freq and Period, a shape change) keeps the
    /// burst period >= its carrier-derived minimum, in every mode; the sweep time is untouched.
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
        s.modulation.set_burst_period_us(i64::MAX, f);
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
        s.modulation.set_sweep_time_ms(1);
        assert_eq!((s.modulation.sweep_time_ms(), s.modulation.burst_period_us()), (100, 7000));
    }

    #[recorded("testdata/TABLE.BIN")]
    #[test]
    fn amplitude_limit_follows_frequency() {
        limit_follows_frequency(&device_table(), 4948);
    }

    /// The same with the made-up record (limit: test `made_up_record` of gen.rs): the levels are +-whole mV, so the odd
    /// limit 4955 is held as 4954.
    #[test]
    fn amplitude_limit_follows_frequency_made_up_record() {
        limit_follows_frequency(TABLE, 4955);
    }

    /// `m` = the largest amplitude (mVpp) of the record at 30 MHz.
    fn limit_follows_frequency(table: &[u8], m: u32) {
        let held = m / 2 * 2;
        // the record's flatness overflows the gain word at 30 MHz above max_mv_at: the setter refuses more, a frequency
        // change re-clamps, GEN? (gen()) reads the applied value (High Z: the amplitude at the load = open circuit).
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
        assert_eq!(s.ampl_max(), i64::from(held)); // the refusal note shows this limit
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
        // the mode switch to a sweep ending at 40 MHz (clamped to 30 MHz) re-clamps the level, GEN? reads it back
        s.modulation.set_f2_hz(40_000_000);
        s.set_mod_mode(ModMode::Sweep);
        assert_eq!((s.max_oc_mv(), s.gen().ampl_mv), (m30, held));
        assert_eq!(s.ampl_max(), i64::from(held));
        // back to Off: the limit is the carrier's again (the level is not raised by itself, as with the frequency)
        s.set_mod_mode(ModMode::Off);
        assert_eq!((s.max_oc_mv(), s.gen().ampl_mv), (5000, held));
        s.set(Field::Ampl, 5000);
        assert_eq!(s.gen().ampl_mv, 5000);
        // a stop below the flat knots keeps 5000; raising it through the settings call re-clamps
        s.modulation.set_f2_hz(10_000_000);
        s.set_mod_mode(ModMode::Sweep);
        assert_eq!(s.gen().ampl_mv, 5000);
        s.modulation.set_f2_hz(30_000_000);
        s.reclamp_levels();
        assert_eq!(s.gen().ampl_mv, held);
        // FM at 29 MHz, deviation 2 MHz (cut to the 1 MHz room): 28..30 MHz
        s.set_mod_mode(ModMode::Off);
        s.set(Field::Freq, 29_000_000_000_000);
        s.set(Field::Ampl, 5000);
        s.modulation.set_f2_hz(2_000_000);
        s.set_mod_mode(ModMode::Fm);
        assert_eq!((s.max_oc_mv(), s.gen().ampl_mv), (m30, held));
        // FM at 10 MHz keeps 5000
        s.set_mod_mode(ModMode::Off);
        s.set(Field::Freq, 10_000_000_000_000);
        s.set(Field::Ampl, 5000);
        s.modulation.set_f2_hz(1_000_000);
        s.set_mod_mode(ModMode::Fm);
        assert_eq!(s.gen().ampl_mv, 5000);
    }

    /// The saved form restores shape, frequency, levels and load into a power-up state; output and
    /// modulation stay as they are; a file / serial test frame Type and an unknown kind keep the power-up shape.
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
            (1000, AMPL_MIN_MV, Shape::Dc)
        );
        assert_eq!(d.saved_bytes()[0], 5, "DC is appended at the end of Kind::ALL");
        let mut r = GenSettings::new();
        assert!(r.restore(&d.saved_bytes()));
        assert_eq!(
            (r.kind, r.get(Field::Offset), r.get(Field::Ampl), r.high_z(), r.saved_bytes()),
            (Kind::Dc, 1000, AMPL_MIN_MV, true, d.saved_bytes())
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
        // out-of-limit levels are clamped like a key edit (default 5 Vpp open circuit, 50 ohm: +-1.25 V at the load)
        let mut b = g.saved_bytes();
        b[18..22].copy_from_slice(&9000i32.to_le_bytes());
        b[40] = 0;
        let mut r = GenSettings::new();
        assert!(r.restore(&b));
        assert_eq!(r.get(Field::High), r.peak_mv());
    }

    /// A non-Arb shape restores over a file / serial test frame
    /// Type the last Arb left (console `GEN BITS0`, then `GEN SIN` / F1 / `:FUNCtion SQUare`); the Type stays power-up.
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

    /// DC: the level is the Offset (+-(peak - 5 mV)); amplitude / High / Low / modulation / noise are refused; a
    /// console `take` of a DC Gen and the Kind round trip.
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
        assert_eq!((s.get(Field::Ampl), s.get(Field::Offset)), (AMPL_MIN_MV, -1000));
        s.set(Field::Offset, 9000);
        assert_eq!(
            s.get(Field::Offset),
            s.peak_mv() - AMPL_MIN_MV / 2,
            "the full range minus half the minimum amplitude"
        );
        s.set_mod_mode(ModMode::Fm);
        s.set_noise(5);
        assert_eq!((s.modulation.mode(), s.noise()), (ModMode::Off, 0));
        // modulation / noise set before DC go Off with the kind; they can be set again after leaving it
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
        assert_eq!(
            (t.kind, t.get(Field::Offset), t.get(Field::Ampl)),
            (Kind::Dc, 700, AMPL_MIN_MV)
        );
    }

    /// An Offset step of 1 mV lands on the value asked for, whatever the parity of the amplitude (a miss reads as a limit note).
    #[test]
    fn offset_step_of_one_mv_lands_on_the_value() {
        let mut s = GenSettings::new();
        s.set_high_z(true);
        for a in [AMPL_MIN_MV, AMPL_MIN_MV + 1, 2000, 2001] {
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

    /// Arb with a serial test frame: the bit rate follows whenever the kind becomes Arb, not only when the Type is set.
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

    /// `take` and `set_type_pair` put a state back: the held serial Type's bit rate does not pass through the frequency
    /// (it would cut the burst count) nor replace it.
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

    /// A shape change keeps the exact period of the frequency field while the shape's limit leaves it alone.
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
            (AMPL_MIN_MV, s.peak_mv() - AMPL_MIN_MV / 2),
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
        assert_eq!(r.get(Field::Ampl), AMPL_MIN_MV);
    }

    /// 1 mV / 10 mV amplitude steps leave the shown Offset where it was, the shown amplitude is the
    /// asked one, no level passes the peak.
    #[test]
    fn ampl_steps_keep_offset() {
        for high_z in [true, false] {
            let mut p = GenSettings::new();
            p.set_high_z(high_z);
            let peak = p.peak_mv();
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
                        if want < AMPL_MIN_MV || want > s.ampl_max() {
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
                    sign * s.offset_room(),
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

    /// A value far past a field's limit gives the limit, i64::MIN and i64::MAX included (Type wraps instead of clamping).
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
                        sign * s.offset_room(),
                        "ampl {ampl} v {sign}*{v}"
                    );
                }
            }
        }
    }
}
