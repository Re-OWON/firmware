//! The state every numeric set message leaves, against an independent f64 count of its parameter:
//! exact counts, the half-count midpoints between them (the rounding edges), SI-prefixed forms,
//! geometric midpoints of the nearest-candidate setters, random 1..19 digit inputs and the f64
//! range ends. The messages run through the engine and the tree; the reference side parses and
//! scales in f64 and stores its count by the setter of the state. Every difference is classified;
//! an unclassified one fails. `--nocapture` prints the table.

use super::*;
use crate::command::App;
use crate::controls;
use scope_core::fe::{POS_SPAN, PX_PER_DIV, RANGE_MAX, RANGE_MIN, vdiv_uv};
use scope_core::gen_settings::{Field, GenSettings, ModField};
use scope_core::setup::Setup;
use scope_core::timebase::TIMEBASES;
use scope_core::timebase::Tb;
use scope_core::user;
use scpi::test_support::Sink;
use scpi::{Dec, Params, Run, Scale, Scpi, Transport};
use std::collections::BTreeMap;
use std::format;
use std::string::{String, ToString};
use std::vec::Vec;
use std::{println, vec};

// ---- the f64 reference ----

const POW10: [f64; 23] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16,
    1e17, 1e18, 1e19, 1e20, 1e21, 1e22,
];

fn old_decimal_value(s: &[u8]) -> (f64, usize) {
    let (neg, mut i) = match s.first() {
        Some(b'-') => (true, 1),
        Some(b'+') => (false, 1),
        _ => (false, 0),
    };
    let (mut mant, mut digits, mut exp10) = (0u64, 0u32, 0i32);
    let mut frac = false;
    while let Some(&b) = s.get(i) {
        match b {
            b'0'..=b'9' => {
                if mant == 0 && b == b'0' {
                    if frac {
                        exp10 -= 1;
                    }
                } else if digits < 19 {
                    mant = mant * 10 + u64::from(b - b'0');
                    digits += 1;
                    if frac {
                        exp10 -= 1;
                    }
                } else if !frac {
                    exp10 += 1;
                }
            }
            b'.' if !frac => frac = true,
            _ => break,
        }
        i += 1;
    }
    if matches!(s.get(i), Some(b'E' | b'e')) {
        let mut j = i + 1;
        let eneg = matches!(s.get(j), Some(b'-'));
        if matches!(s.get(j), Some(b'+' | b'-')) {
            j += 1;
        }
        let mut e = 0i32;
        let exp_start = j;
        while let Some(&b @ b'0'..=b'9') = s.get(j) {
            e = (e * 10 + i32::from(b - b'0')).min(100_000);
            j += 1;
        }
        if j > exp_start {
            i = j;
            exp10 = exp10.saturating_add(if eneg { -e } else { e });
        }
    }
    let v = if mant == 0 {
        0.0
    } else if mant < (1 << 53) && (-22..=22).contains(&exp10) {
        let m = mant as f64;
        if exp10 >= 0 { m * POW10[exp10 as usize] } else { m / POW10[(-exp10) as usize] }
    } else if exp10 > 330 {
        f64::INFINITY
    } else if exp10 < -360 {
        0.0
    } else {
        let mut v = mant as f64;
        let mut e = exp10;
        while e > 22 {
            v *= 1e22;
            e -= 22;
        }
        while e < -22 {
            v /= 1e22;
            e += 22;
        }
        if e >= 0 { v * POW10[e as usize] } else { v / POW10[(-e) as usize] }
    };
    (if neg { -v } else { v }, i)
}

/// The value of `text` in the base unit (units = None: the suffix ignored).
fn old_scaled(text: &str, units: Option<&[&str]>) -> Result<f64, Error> {
    let (value, i) = old_decimal_value(text.as_bytes());
    let suffix = text[i..].trim_start();
    let Some(units) = units else { return Ok(value) };
    if suffix.is_empty() {
        return Ok(value);
    }
    let s = suffix.as_bytes();
    let ends =
        |u: &str| s.len() >= u.len() && s[s.len() - u.len()..].eq_ignore_ascii_case(u.as_bytes());
    let unit_len = units.iter().filter(|u| ends(u)).map(|u| u.len()).max().unwrap_or(0);
    let prefix = &suffix[..s.len() - unit_len];
    let mega_exception = unit_len > 0
        && prefix.eq_ignore_ascii_case("M")
        && (suffix.eq_ignore_ascii_case("MHZ") || suffix.eq_ignore_ascii_case("MOHM"));
    const MULT: [(&str, f64); 12] = [
        ("EX", 1e18),
        ("PE", 1e15),
        ("T", 1e12),
        ("G", 1e9),
        ("MA", 1e6),
        ("K", 1e3),
        ("M", 1e-3),
        ("U", 1e-6),
        ("N", 1e-9),
        ("P", 1e-12),
        ("F", 1e-15),
        ("A", 1e-18),
    ];
    let mult = if prefix.is_empty() {
        1.0
    } else if mega_exception {
        1e6
    } else {
        MULT.iter()
            .find(|(p, _)| prefix.eq_ignore_ascii_case(p))
            .map(|m| m.1)
            .ok_or(Error::ILLEGAL_PARAMETER_VALUE)?
    };
    Ok(value * mult)
}

fn old_round_f(v: f64) -> i64 {
    if v >= 0.0 { (v + 0.5) as i64 } else { (v - 0.5) as i64 }
}

fn old_nearest(target: f64, candidates: impl Iterator<Item = (usize, f64)>) -> usize {
    let mut best = (0, f64::INFINITY);
    for (i, c) in candidates {
        let r = if c > target { c / target } else { target / c };
        if r < best.1 {
            best = (i, r);
        }
    }
    best.0
}

fn old_positive(v: f64) -> Result<f64, Error> {
    if v > 0.0 && v < f64::INFINITY { Ok(v) } else { Err(Error::DATA_OUT_OF_RANGE) }
}

fn old_integer(v: f64) -> Result<i64, Error> {
    let r = if v < 0.0 { v - 0.5 } else { v + 0.5 };
    if !(r > f64::from(i32::MIN) - 1.0 && r < f64::from(i32::MAX) + 1.0) {
        return Err(Error::DATA_OUT_OF_RANGE);
    }
    Ok(i64::from(r as i32))
}

// ---- the setters under test ----

/// What the setters of this file change.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Stored {
    user: Setup,
    gen: GenSettings,
    brightness: u8,
    /// False once a store is given a count that names no state (a time base number past either
    /// end): no state the instrument reaches equals it.
    reachable: bool,
}

impl Stored {
    fn of(run: &Remote) -> Stored {
        let brightness = run.menu()[Setting::Brightness as usize];
        Stored { user: *run.user(), gen: run.gen(), brightness, reachable: true }
    }

    /// `change` as the arrows and every remote set apply it: positions and level clamped.
    fn edit_user(&mut self, change: impl FnOnce(&mut Setup)) {
        change(&mut self.user);
        controls::clamp_ranges(&mut self.user, controls::NO_MEANS, None);
    }
}

/// An instrument that takes `<node> <text>` messages from one start state.
struct Rig {
    engine: Scpi<Instrument>,
    inst: Instrument,
    app: App,
}

impl Rig {
    fn new(s: &Setter, variant: u64) -> Rig {
        let mut app = App::new(Setup::default(), user::UserSettings::new());
        *app.user = Setup::default();
        (s.start)(&mut app, variant as usize);
        Rig {
            engine: Scpi::new(&TREE),
            inst: Instrument::new("v1", scope_core::model::Model::of_tag("HDS272SE_1"), "0001"),
            app,
        }
    }

    fn message(&mut self, msg: &str) -> (Stored, Vec<u8>) {
        let facts = Facts::new();
        let mut out = Sink::new();
        let mut run = Remote::new(&mut self.inst, &self.app, &facts);
        let end = self.engine.execute(Transport::Usbtmc, &mut run, msg.as_bytes(), &mut out);
        assert_eq!(end, Ok(Run::Complete), "{msg}");
        let stored = Stored::of(&run);
        self.inst.clear_pending();
        (stored, out.0)
    }

    /// The state after `<node> <text>` and the error code it left (0 = none).
    fn set_state(&mut self, node: &str, text: &str) -> (Stored, i16) {
        let (stored, _) = self.message(&format!("{node} {text}"));
        let reply = String::from_utf8(self.message(":SYST:ERR?").1).unwrap();
        (stored, reply.split(',').next().unwrap().parse().unwrap())
    }

    /// The state after `<node> <text>`, or the error it left.
    fn set(&mut self, node: &str, text: &str) -> Result<Stored, i16> {
        match self.set_state(node, text) {
            (stored, 0) => Ok(stored),
            (_, code) => Err(code),
        }
    }
}

struct Setter {
    /// The set node its messages go to.
    node: &'static str,
    /// The units it takes with an SI prefix (None = a plain number).
    units: Option<&'static [&'static str]>,
    /// Start states (probe, range, timebase ..): the number passed to `start`, `old` and `grid`.
    variants: Vec<u64>,
    start: fn(&mut App, usize),
    /// The f64 count (an index for a nearest setter) of a parameter in the base unit.
    old: fn(f64, u64) -> Result<i64, Error>,
    /// That count into the state, by the store the setter ends in.
    store: fn(&mut Stored, i64),
    grid: Grid,
}

enum Grid {
    /// count = round(value x `scale(variant)`); inputs are value = j x 10^-step for j in
    /// -range..=range.
    Counts { step: i32, range: i64, scale: fn(u64) -> Scale },
    /// Nearest of candidates (variant -> list) in units of 10^unit.
    Nearest { unit: i32, cands: fn(u64) -> Vec<u64> },
}

fn e(err: Error) -> i16 {
    err.code()
}

/// Tip V/div in uV of a level variant (probe option x 16 + range) or a scale variant's range.
fn tip_uv(probe: u64, range: u8) -> u64 {
    u64::from(vdiv_uv(range)) * u64::from(user::PROBE_FACTOR[probe as usize])
}

fn level_uv(variant: u64) -> u64 {
    tip_uv(variant / 16, (variant % 16) as u8)
}

fn level_variants(probes: core::ops::Range<u64>) -> Vec<u64> {
    probes.flat_map(|p| (RANGE_MIN..=RANGE_MAX).map(move |r| p * 16 + u64::from(r))).collect()
}

fn scale_cands(probe: u64) -> Vec<u64> {
    (RANGE_MIN..=RANGE_MAX).map(|r| tip_uv(probe, r)).collect()
}

/// The time base of the table number `n`.
fn tb_at(n: usize) -> Tb {
    Tb::from_index(n).unwrap()
}

fn tb_cands(_: u64) -> Vec<u64> {
    Tb::ALL.into_iter().map(Tb::ns).collect()
}

fn old_scale(v: f64, probe: u64) -> Result<i64, Error> {
    let v = old_positive(v)?;
    let cands = (RANGE_MIN..=RANGE_MAX).map(|r| (usize::from(r), tip_uv(probe, r) as f64 * 1e-6));
    Ok(old_nearest(v, cands) as i64)
}

fn old_level(v: f64, variant: u64) -> Result<i64, Error> {
    let px = v * 1e6 * f64::from(PX_PER_DIV) / level_uv(variant) as f64;
    Ok(old_round_f(px.clamp(-1e6, 1e6)))
}

/// The first probe option of a current probe: its channel takes amperes.
const AMP: u64 = user::PROBE_AMP_FIRST as u64;
const PROBES: u64 = user::PROBE_FACTOR.len() as u64;

fn channel_setters() -> Vec<Setter> {
    let scale = |ch: usize| {
        let (node, unit, variants): (_, &[&str], _) = match ch {
            0 => (":CH1:SCALe", &["V"], 0..AMP),
            _ => (":CH2:SCALe", &["A"], AMP..PROBES),
        };
        Setter {
            node,
            units: Some(unit),
            variants: variants.collect(),
            start: match ch {
                0 => |app, p| app.settings.set(Setting::Ch1Probe, p as u8),
                _ => |app, p| app.settings.set(Setting::Ch2Probe, p as u8),
            },
            old: old_scale,
            store: match ch {
                0 => |s, r| s.edit_user(|u| u.ch[0].range = r as u8),
                _ => |s, r| s.edit_user(|u| u.ch[1].range = r as u8),
            },
            grid: Grid::Nearest { unit: -6, cands: scale_cands },
        }
    };
    let level = |unit, probes| Setter {
        node: ":TRIGger:SINGle:EDGe:LEVel",
        units: Some(unit),
        variants: level_variants(probes),
        start: |app, v| {
            app.settings.set(Setting::Ch1Probe, (v / 16) as u8);
            app.user.ch[0].range = (v % 16) as u8;
        },
        old: old_level,
        store: |s, px| s.edit_user(|u| u.trig_level_px = px as i32),
        grid: Grid::Counts {
            step: 7, // 0.1 uV
            range: 2_000_000,
            scale: |v| Scale { num: PX_PER_DIV as u64, pow10: 6, den: level_uv(v) },
        },
    };
    vec![
        scale(0),
        scale(1),
        level(&["V"], 0..AMP),
        level(&["A"], AMP..PROBES),
        Setter {
            node: ":CH1:OFFSet",
            units: None,
            variants: vec![0],
            start: |_, _| (),
            old: |v, _| {
                let px = old_round_f(v * f64::from(PX_PER_DIV));
                Ok(px.clamp(i64::from(-POS_SPAN), i64::from(POS_SPAN)))
            },
            store: |s, px| s.edit_user(|u| u.ch[0].pos = px as i32),
            // 0.01 div steps: px midpoints are 0.02 div
            grid: Grid::Counts {
                step: 2,
                range: 400,
                scale: |_| Scale { num: PX_PER_DIV as u64, ..Scale::ONE },
            },
        },
    ]
}

fn screen_setters() -> Vec<Setter> {
    vec![
        Setter {
            node: ":HORizontal:SCALe",
            units: Some(&["S"]),
            variants: vec![0],
            start: |_, _| (),
            old: |v, _| {
                let v = old_positive(v)?;
                Ok(old_nearest(v, Tb::ALL.into_iter().map(|t| (t.index(), t.ns() as f64 * 1e-9)))
                    as i64)
            },
            store: |s, t| match Tb::from_index(t as usize).filter(|_| t >= 0) {
                Some(tb) => s.edit_user(|u| u.tb = tb),
                None => s.reachable = false,
            },
            grid: Grid::Nearest { unit: -9, cands: tb_cands },
        },
        Setter {
            node: ":HORizontal:OFFSet",
            units: None,
            variants: (0..TIMEBASES as u64).collect(),
            start: |app, t| app.user.tb = tb_at(t),
            old: |v, t| Ok(old_round_f(v * (tb_at(t as usize).ns() * 1000) as f64)),
            store: |s, ps| s.edit_user(|u| crate::controls::put_h_pos(u, ps, 0, None)),
            grid: Grid::Counts {
                step: 4, // 1e-4 div: 0.5 ps at 5 ns/div
                range: 200_000,
                scale: |t| Scale { num: tb_at(t as usize).ns() * 1000, ..Scale::ONE },
            },
        },
        Setter {
            node: ":DISPlay:BRIGhtness",
            units: None,
            variants: vec![0],
            start: |_, _| (),
            old: |v, _| {
                if !(5.0..105.0).contains(&v) {
                    return Err(Error::DATA_OUT_OF_RANGE);
                }
                Ok(old_round_f(v / 10.0))
            },
            store: |s, tens| s.brightness = (tens - 1).clamp(0, 9) as u8,
            grid: Grid::Counts { step: 2, range: 12_000, scale: |_| Scale::pow10(-1) },
        },
    ]
}

/// A generator setter: count = round(value x 10^$k), saturated at $cap, then `$store`.
macro_rules! gen_setter {
    ($node:expr, $units:expr, $k:expr, $cap:expr, $range:expr, $store:expr) => {
        Setter {
            node: $node,
            units: $units,
            variants: vec![0],
            start: |_, _| (),
            old: |v, _| Ok(old_round_f((v * POW10[$k as usize]).clamp(-$cap, $cap))),
            store: |s, count| {
                let store: fn(&mut GenSettings, i64) = $store;
                store(&mut s.gen, count);
            },
            grid: Grid::Counts { step: $k, range: $range, scale: |_| Scale::pow10($k) },
        }
    };
}

const HZ: Option<&[&str]> = Some(&["HZ"]);
const VOLT: Option<&[&str]> = Some(&["V"]);
const SECOND: Option<&[&str]> = Some(&["S"]);

fn generator_setters() -> Vec<Setter> {
    vec![
        gen_setter!(":FUNCtion:FREQuency", HZ, 6, 9e18, 30_000_000_000_000, |g, uhz| {
            g.set(Field::Freq, uhz);
        }),
        gen_setter!(":FUNCtion:AMPLitude", VOLT, 3, 9e18, 30_000, |g, mv| {
            g.set(Field::Ampl, mv);
        }),
        gen_setter!(":FUNCtion:OFFSet", VOLT, 3, 9e18, 30_000, |g, mv| {
            g.set(Field::Offset, mv);
        }),
        gen_setter!(":FUNCtion:PERiod", SECOND, 9, 9e18, 10_000_000_000_000, |g, ns| {
            g.set(Field::Period, ns);
        }),
        gen_setter!(":FUNCtion:WIDTh", SECOND, 9, 9e18, 10_000_000_000_000, |g, ns| {
            g.set(Field::Width, ns);
        }),
        gen_setter!(":FUNCtion:SYMMetry", None, 1, 1e9, 2_000, |g, pm| {
            g.set(Field::Symmetry, pm);
        }),
        gen_setter!(":FUNCtion:DTYCycle", None, 0, 1e9, 2_000, |g, pm| {
            g.set(Field::Duty, pm);
        }),
        gen_setter!(":FUNCtion:SWEep:STOP", HZ, 0, 9e18, 30_000_000, |g, hz| {
            g.set_mod(ModField::Stop, hz);
        }),
        gen_setter!(":FUNCtion:SWEep:TIME", SECOND, 3, 9e18, 1_000_000, |g, ms| {
            g.set_mod(ModField::Time, ms);
        }),
        gen_setter!(":FUNCtion:AM:DEPTh", None, 1, 9e18, 2_000, |g, pm| g
            .set_mod(ModField::Depth, pm)),
        gen_setter!(":FUNCtion:AM:FREQuency", HZ, 1, 9e18, 1_000_000, |g, dhz| {
            g.set_mod(ModField::Rate, dhz);
        }),
        gen_setter!(":FUNCtion:FM:DEViation", HZ, 0, 9e18, 30_000_000, |g, hz| {
            g.set_mod(ModField::Dev, hz);
        }),
        gen_setter!(":FUNCtion:FM:FREQuency", HZ, 1, 9e18, 1_000_000, |g, dhz| {
            g.set_mod(ModField::Rate, dhz);
        }),
        Setter {
            // a period that rounds to 0 us or is negative is out of range; a literal 0 is manual
            old: |v, _| match old_round_f((v * 1e6).clamp(-9e18, 9e18)) {
                us if us <= 0 && v != 0.0 => Err(Error::DATA_OUT_OF_RANGE),
                us => Ok(us),
            },
            ..gen_setter!(":FUNCtion:BURSt:PERiod", SECOND, 6, 9e18, 1_000_000_000, |g, us| {
                g.set_mod_manual(us <= 0);
                if us > 0 {
                    g.set_mod(ModField::Period, us);
                }
            })
        },
        Setter {
            old: |v, _| {
                if v >= 0.5 {
                    Ok(old_round_f(v.min(1e9)))
                } else {
                    Err(Error::ILLEGAL_PARAMETER_VALUE)
                }
            },
            ..gen_setter!(":FUNCtion:LOAD", None, 0, 1e9, 20_000, |g, ohm| {
                g.set(Field::Ohm, ohm);
                g.set_high_z(false);
            })
        },
        // `Params::integer`: rounds, then -222 outside i32
        Setter {
            old: |v, _| old_integer(v),
            ..gen_setter!(":FUNCtion:BURSt:NCYCles", None, 0, 9e18, 3_000_000_000, |g, n| {
                g.set_mod(ModField::Cycles, n);
            })
        },
        // `Params::boolean`: on = rounds to other than 0
        gen_setter!(":CHANnel", None, 0, 9e18, 3, |g, n| g.on = n != 0),
    ]
}

// ---- input grid ----

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// `m x 10^exp` as text: style 0 scientific, 1 plain decimal, 2 plain with trailing zeros.
fn text(m: i128, exp: i32, style: u32) -> String {
    let sign = if m < 0 { "-" } else { "" };
    let digits = m.unsigned_abs().to_string();
    match style {
        0 => format!("{sign}{digits}E{exp}"),
        _ if exp >= 0 => format!("{sign}{digits}{}", "0".repeat(exp as usize)),
        _ => {
            let f = (-exp) as usize;
            let padded = if digits.len() <= f {
                format!("{}{digits}", "0".repeat(f + 1 - digits.len()))
            } else {
                digits
            };
            let (a, b) = padded.split_at(padded.len() - f);
            format!("{sign}{a}.{b}{}", if style == 2 { "000" } else { "" })
        }
    }
}

/// Texts of `m x 10^exp` (base unit): plain forms, and SI-prefixed forms when the setter takes a
/// unit.
fn forms(out: &mut Vec<String>, m: i128, exp: i32, units: Option<&[&str]>) {
    for style in 0..3 {
        out.push(text(m, exp, style));
    }
    if let Some(u) = units {
        let unit = u[0];
        for (p, s) in [("M", -3), ("U", -6), ("N", -9), ("K", 3), ("MA", 6), ("G", 9)] {
            // `M` before HZ is mega (the unit parse ignores case: no milli-hertz spelling), so the
            // milli form is skipped and mega is spelled `M`
            let p = match (p, unit) {
                ("M", "HZ") => continue,
                ("MA", "HZ") => "M",
                _ => p,
            };
            out.push(format!("{}{p}{unit}", text(m, exp - s, 1)));
        }
        if unit == "HZ" {
            // the case of the spelling changes nothing: mHz is mega, as the reference reads it
            out.push(format!("{}mHz", text(m, exp - 6, 1)));
        }
    }
}

const RANGE_TEXTS: [&str; 12] = [
    "1E309",
    "1E400",
    "1.7976931348623157E308",
    "1.7976931348623158E308",
    "1.79769313486231581E308",
    "2E-324",
    "3E-324",
    "1E-324",
    "1E-400",
    "4.9E-324",
    "-1E400",
    "0",
];

fn grid(s: &Setter, rng: &mut Rng) -> Vec<String> {
    let mut out: Vec<String> = RANGE_TEXTS.iter().map(|t| t.to_string()).collect();
    match s.grid {
        Grid::Counts { step, range, .. } => {
            // every count and midpoint near 0, sampled further out (log-spread), the range end
            let mut counts: Vec<i64> = (-2000i64..=2000).filter(|j| j.abs() <= range).collect();
            for _ in 0..3000 {
                let r = rng.next();
                let mag = 10f64
                    .powf((r >> 11) as f64 / (1u64 << 53) as f64 * (range as f64).log10())
                    as i64;
                counts.push(if r & 1 == 0 { mag } else { -mag });
            }
            counts.extend([range, -range, range + 1]);
            for j in counts {
                forms(&mut out, i128::from(j), -step, s.units);
                // midpoint (j + 1/2) x 10^-step = (2j + 1) x 5 x 10^-(step + 1)
                forms(&mut out, (2 * i128::from(j) + 1) * 5, -step - 1, s.units);
            }
        }
        Grid::Nearest { unit, cands } => {
            for &v in &s.variants {
                let c = cands(v);
                for w in c.windows(2) {
                    // the geometric midpoint sqrt(c0 c1) to ~19 digits, below and above
                    let mut sq = u128::from(w[0]) * u128::from(w[1]);
                    let mut shift = 0;
                    while sq < 10u128.pow(36) {
                        sq *= 100;
                        shift += 1;
                    }
                    let r = sq.isqrt();
                    for m in [r, r + 1] {
                        forms(&mut out, m as i128, unit - shift, s.units);
                    }
                    forms(&mut out, i128::from(w[0]), unit, s.units);
                }
            }
        }
    }
    // random 1..19 significant digits around the setter's scale
    let k = match s.grid {
        Grid::Counts { step, .. } => -step,
        Grid::Nearest { unit, .. } => unit,
    };
    for _ in 0..3000 {
        let r = rng.next();
        let digits = 1 + (r % 19) as u32;
        let m = i128::from(rng.next() % 10u64.pow(digits));
        let exp = k - digits as i32 + 1 + ((r >> 20) % 12) as i32;
        out.push(text(if r >> 40 & 1 == 1 { -m } else { m }, exp, (r >> 32) as u32 % 2));
    }
    out
}

// ---- classification ----

/// `2 x |d| x num x 10^k / den` is an odd integer: `d` scales to an exact half-count.
fn half_count(d: Dec, Scale { num, pow10: k, den }: Scale) -> bool {
    let n = 2 * u128::from(d.mant) * u128::from(num);
    let e = d.exp + k;
    let p = |x: u32| 10u128.checked_pow(x);
    let (n, dd) = if e >= 0 {
        match p(e as u32).and_then(|q| n.checked_mul(q)) {
            Some(n) => (n, u128::from(den)),
            None => return false,
        }
    } else {
        match p((-e) as u32).and_then(|q| q.checked_mul(u128::from(den))) {
            Some(dd) => (n, dd),
            None => return false,
        }
    };
    n % dd == 0 && (n / dd) % 2 == 1
}

const RANGE_END: &str = "f64 range end: old overflowed to inf / underflowed to 0";

const HALF: &str =
    "exact half-count: decimal rounds it away from zero (488.2), the f64 product fell short of it";

/// Class of a difference (None = unexplained).
fn classify(s: &Setter, d: Dec, variant: u64) -> Option<&'static str> {
    let m = d.magnitude();
    if m > 308 || (m != i32::MIN && m < -306) {
        return Some(RANGE_END);
    }
    let x: f64 = format!("{}e{}", d.mant, d.exp).parse().unwrap();
    match s.grid {
        Grid::Counts { scale, .. } => {
            let scale @ Scale { num, pow10: k, den } = scale(variant);
            if d.ratio(scale, 1 << 60).unsigned_abs() >= 1 << 52 {
                return Some("count >= 2^52: f64 has no half-unit resolution there");
            }
            if half_count(d, scale) {
                return Some(HALF);
            }
            // within the f64 conversion error (a few ulp) of a half-count: 17+ significant digits
            let y = 2.0 * x.abs() * num as f64 * 10f64.powi(k) / den as f64;
            let odd = (y / 2.0).floor() * 2.0 + 1.0;
            ((y - odd).abs() <= y * 1e-14).then_some(
                "within the f64 product error of a half-count (count >= 2^51 or 17+ digits)",
            )
        }
        Grid::Nearest { unit, cands } => {
            let c: Vec<f64> = cands(variant).iter().map(|&c| c as f64 * 10f64.powi(unit)).collect();
            let near_mid = c.windows(2).any(|w| ((x * x) / (w[0] * w[1])).ln().abs() < 1e-14);
            near_mid.then_some("within f64 error of the geometric midpoint of two candidates")
        }
    }
}

/// Differences of one setter's messages: (node, class) -> how many and an example, and the ones no
/// class explains.
#[derive(Default)]
struct Differences {
    checked: usize,
    table: BTreeMap<(&'static str, &'static str), (usize, String)>,
    unexplained: Vec<String>,
}

impl Differences {
    fn of(s: &Setter, inputs: &[String]) -> Differences {
        let mut all = Differences::default();
        for &v in &s.variants {
            let mut rig = Rig::new(s, v);
            let start = Stored::of(&Remote::new(&mut rig.inst, &rig.app, &Facts::new()));
            let after = |count: i64| {
                let mut state = start;
                (s.store)(&mut state, count);
                state
            };
            for t in inputs {
                all.checked += 1;
                let count = old_scaled(t, s.units).and_then(|x| (s.old)(x, v)).map_err(e);
                let (state, code) = rig.set_state(s.node, t);
                let new = if code == 0 { Ok(state) } else { Err(code) };
                if code != 0 {
                    // a refused set stores nothing, whatever the f64 side says
                    assert_eq!(
                        state, start,
                        "{} {t} (variant {v}): error {code} with a store",
                        s.node
                    );
                }
                if count.map(after) == new {
                    continue;
                }
                let row = format!("{} {t} (variant {v}): f64 count {count:?}", s.node);
                let mut params = Params::parse(t.as_bytes()).unwrap();
                let d = params.scaled(s.units.unwrap_or(&[])).unwrap();
                let Some(class) = classify(s, d, v) else {
                    all.unexplained.push(format!("{row}, stored {new:?}"));
                    continue;
                };
                if class == HALF {
                    // one count further from zero than the f64 one
                    let next = count.unwrap() + if d.neg { -1 } else { 1 };
                    assert_eq!(new, Ok(after(next)), "{row}");
                } else if class == RANGE_END {
                    // the engine ends where a magnitude well inside the f64 range ends: a value
                    // past the top lands where 1E300 does, one under the bottom where 1E-300 does
                    let inside = if d.magnitude() > 308 { "1E300" } else { "1E-300" };
                    let inside = format!("{}{inside}", if d.neg { "-" } else { "" });
                    assert_eq!(new, rig.set(s.node, &inside), "{row}: not where {inside} ends");
                } else if let Ok(c) = count {
                    // every other class: the stored count is a neighbour of the f64 one (a count or
                    // an index one step away), never a wild value
                    let near = [c - 1, c + 1].into_iter().any(|n| new == Ok(after(n)));
                    assert!(near, "{class} | {row}: stored {new:?} is not a neighbour");
                }
                all.table.entry((s.node, class)).or_insert((0, row)).0 += 1;
            }
        }
        all
    }
}

#[test]
fn every_numeric_setter_stores_the_f64_count_or_a_classified_neighbour() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let setters = [channel_setters(), screen_setters(), generator_setters()].into_iter().flatten();
    let jobs: Vec<_> = setters.map(|s| (grid(&s, &mut rng), s)).collect();
    let results: Vec<Differences> = std::thread::scope(|scope| {
        let runs: Vec<_> = jobs
            .iter()
            .map(|(inputs, s)| scope.spawn(move || Differences::of(s, inputs)))
            .collect();
        runs.into_iter().map(|r| r.join().unwrap()).collect()
    });
    println!("checked {} (input, variant) pairs", results.iter().map(|r| r.checked).sum::<usize>());
    for ((node, class), (n, example)) in results.iter().flat_map(|r| &r.table) {
        println!("{node} | {class} | {n} | e.g. {example}");
    }
    let unexplained: Vec<String> = results.into_iter().flat_map(|r| r.unexplained).collect();
    assert!(unexplained.is_empty(), "unexplained differences:\n{}", unexplained.join("\n"));
}
