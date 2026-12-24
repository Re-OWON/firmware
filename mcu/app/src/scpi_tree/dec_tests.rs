//! Old f64 parameter path against the decimal one over every numeric setter's
//! accepted grid: exact counts, the half-count midpoints between them (the rounding edges), SI-prefixed forms,
//! geometric midpoints of the nearest-candidate setters, random 1..19 digit inputs and the f64 range ends. The old
//! side is the f64 code as it was (`scpi::params` decimal_value / scaled / integer / boolean and the setter
//! expressions of `scpi_tree::{scope, gen, numfmt}`); the new side is the decimal code the setters now run.
//! Every difference is classified; an unclassified one fails. `--nocapture` prints the table.

use super::*;
use scpi::Params;
use std::collections::BTreeMap;
use std::format;
use std::string::{String, ToString};
use std::vec::Vec;
use std::{println, vec};

// ---- the old f64 path, verbatim apart from names ----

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

/// Old `Params::scaled` (units = None: `number()`, the suffix ignored).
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

// ---- the new path ----

fn new_scaled(text: &str, units: Option<&[&str]>) -> Result<Dec, Error> {
    let mut p = Params::parse(text.as_bytes())?;
    match units {
        Some(u) => p.scaled(u),
        None => p.number(),
    }
}

// ---- setters: (name, units (None = number()), old, new), each returning the stored value or the error ----

type Out = Result<i64, i16>;
type OldFn = fn(f64, u64) -> Out;
type NewFn = fn(Dec, u64) -> Out;

struct Setter {
    name: &'static str,
    units: Option<&'static [&'static str]>,
    /// Setter variants (probe x range, timebase, ...): the u64 passed to old / new.
    variants: Vec<u64>,
    old: OldFn,
    new: NewFn,
    /// Inputs are value x 10^-scale (count grid) or candidates in 10^unit (nearest setters).
    grid: Grid,
}

enum Grid {
    /// Result = round(value x 10^k) over counts -range..=range.
    Counts { k: i32, range: i64 },
    /// Nearest of candidates (variant -> list) in units of 10^unit.
    Nearest { unit: i32, cands: fn(u64) -> Vec<u64> },
}

fn e(err: Error) -> i16 {
    err.code()
}

const PROBES: [u64; 4] = [1, 10, 100, 1000];
fn scale_cands(probe: u64) -> Vec<u64> {
    (RANGE_MIN..=RANGE_MAX).map(|r| u64::from(vdiv_uv(r)) * probe).collect()
}
fn tb_cands(_: u64) -> Vec<u64> {
    (0..TIMEBASES).map(tb_ns).collect()
}

/// `round(v x 10^k)` saturated at +-cap: old f64 then new decimal (gen_set, symmetry, duty, hz/rate/burst/sweep/depth).
macro_rules! counts {
    ($name:expr, $units:expr, $k:expr, $cap:expr, $range:expr) => {
        Setter {
            name: $name,
            units: $units,
            variants: vec![0],
            old: |v, _| Ok(old_round_f((v * POW10[$k as usize]).clamp(-$cap, $cap))),
            new: |d, _| Ok(d.ratio(1, $k, 1, $cap as u64)),
            grid: Grid::Counts { k: $k, range: $range },
        }
    };
}

fn setters() -> Vec<Setter> {
    let tip: Vec<u64> = PROBES
        .iter()
        .flat_map(|&p| (RANGE_MIN..=RANGE_MAX).map(move |r| u64::from(vdiv_uv(r)) * p))
        .collect();
    vec![
        Setter {
            name: ":CHn:SCALe",
            units: Some(&["V"]),
            variants: PROBES.to_vec(),
            old: |v, p| {
                let v = old_positive(v).map_err(e)?;
                Ok(old_nearest(
                    v,
                    (RANGE_MIN as usize..=RANGE_MAX as usize)
                        .map(|r| (r, f64::from(vdiv_uv(r as u8)) * p as f64 * 1e-6)),
                ) as i64)
            },
            new: |d, p| {
                let d = positive(d).map_err(e)?;
                Ok(nearest(
                    d,
                    -6,
                    (RANGE_MIN as usize..=RANGE_MAX as usize)
                        .map(|r| (r, u64::from(vdiv_uv(r as u8)) * p)),
                ) as i64)
            },
            grid: Grid::Nearest { unit: -6, cands: scale_cands },
        },
        Setter {
            name: ":CHn:OFFSet",
            units: None,
            variants: vec![0],
            old: |v, _| {
                Ok(old_round_f(v * f64::from(PX_PER_DIV))
                    .clamp(i64::from(-POS_SPAN), i64::from(POS_SPAN)))
            },
            new: |d, _| Ok(d.ratio(PX_PER_DIV as u64, 0, 1, POS_SPAN as u64)),
            grid: Grid::Counts { k: 2, range: 400 }, // 0.01 div steps: px midpoints are 0.02 div
        },
        Setter {
            name: ":HORizontal:SCALe",
            units: Some(&["S"]),
            variants: vec![0],
            old: |v, _| {
                let v = old_positive(v).map_err(e)?;
                Ok(old_nearest(v, (0..TIMEBASES).map(|t| (t, tb_ns(t) as f64 * 1e-9))) as i64)
            },
            new: |d, _| {
                let d = positive(d).map_err(e)?;
                Ok(nearest(d, -9, (0..TIMEBASES).map(|t| (t, tb_ns(t)))) as i64)
            },
            grid: Grid::Nearest { unit: -9, cands: tb_cands },
        },
        Setter {
            name: ":HORizontal:OFFSet",
            units: None,
            variants: (0..TIMEBASES).map(|t| tb_ns(t) * 1000).collect(),
            old: |v, ps| Ok(old_round_f(v * ps as f64)),
            new: |d, ps| Ok(d.ratio(ps, 0, 1, i64::MAX as u64)),
            grid: Grid::Counts { k: 4, range: 200_000 }, // 1e-4 div: 0.5 ps at 5 ns/div
        },
        Setter {
            name: ":TRIGger:LEVel",
            units: Some(&["V"]),
            variants: tip,
            old: |v, uv| {
                Ok(old_round_f((v * 1e6 * f64::from(PX_PER_DIV) / uv as f64).clamp(-1e6, 1e6)))
            },
            new: |d, uv| Ok(d.ratio(PX_PER_DIV as u64, 6, uv, 1_000_000)),
            grid: Grid::Counts { k: 7, range: 2_000_000 }, // 0.1 uV
        },
        Setter {
            name: ":DISPlay:BRIGhtness",
            units: None,
            variants: vec![0],
            old: |v, _| {
                if !(5.0..105.0).contains(&v) {
                    return Err(e(Error::DATA_OUT_OF_RANGE));
                }
                Ok((old_round_f(v / 10.0) - 1).clamp(0, 9))
            },
            new: |d, _| {
                if d.cmp_value(Dec::int(5)) == Ordering::Less
                    || d.cmp_value(Dec::int(105)) != Ordering::Less
                {
                    return Err(e(Error::DATA_OUT_OF_RANGE));
                }
                Ok((d.ratio(1, -1, 1, 100) - 1).clamp(0, 9))
            },
            grid: Grid::Counts { k: 2, range: 12_000 },
        },
        counts!(
            ":SOURce:FREQuency (gen_set Freq, uHz)",
            Some(&["HZ"]),
            6,
            9e18,
            30_000_000_000_000
        ),
        counts!(":SOURce:VOLTage etc. (gen_set V, mV)", Some(&["V"]), 3, 9e18, 30_000),
        counts!(":SOURce:PERiod etc. (gen_set S, ns)", Some(&["S"]), 9, 9e18, 10_000_000_000_000),
        counts!(":SOURce:FUNCtion:SYMMetry (0.1 %)", None, 1, 1e9, 2_000),
        counts!(":SOURce:FUNCtion:DUTY (permille)", None, 0, 1e9, 2_000),
        counts!("sweep stop / FM deviation (hz_param, Hz)", Some(&["HZ"]), 0, 9e18, 30_000_000),
        counts!("modulating frequency (rate_param, 0.1 Hz)", Some(&["HZ"]), 1, 9e18, 1_000_000),
        counts!("burst period (us)", Some(&["S"]), 6, 9e18, 1_000_000_000),
        counts!("sweep time (ms)", Some(&["S"]), 3, 9e18, 1_000_000),
        counts!("AM depth (0.1 %)", None, 1, 9e18, 2_000),
        Setter {
            name: ":SOURce:LOAD (ohm)",
            units: None,
            variants: vec![0],
            old: |v, _| {
                if v >= 0.5 {
                    Ok(old_round_f(v.min(1e9)))
                } else {
                    Err(e(Error::ILLEGAL_PARAMETER_VALUE))
                }
            },
            new: |d, _| {
                if d.ratio(1, 0, 1, 1) == 1 {
                    Ok(d.ratio(1, 0, 1, 1_000_000_000))
                } else {
                    Err(e(Error::ILLEGAL_PARAMETER_VALUE))
                }
            },
            grid: Grid::Counts { k: 0, range: 20_000 },
        },
        Setter {
            name: "Params::integer (*ESE, *SRE, SEGM:IND, SER:DATA, gen ints)",
            units: None,
            variants: vec![0],
            old: |v, _| old_integer(v).map_err(e),
            new: |d, _| {
                i32::try_from(d.ratio(1, 0, 1, 1 << 32))
                    .map(i64::from)
                    .map_err(|_| e(Error::DATA_OUT_OF_RANGE))
            },
            grid: Grid::Counts { k: 0, range: 3_000_000_000 },
        },
        Setter {
            name: "Params::boolean",
            units: None,
            variants: vec![0],
            old: |v, _| Ok(i64::from(v >= 0.5 || v <= -0.5)),
            new: |d, _| Ok(i64::from(d.ratio(1, 0, 1, 1) != 0)),
            grid: Grid::Counts { k: 0, range: 3 },
        },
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

/// Texts of `m x 10^exp` (base unit): plain forms, and SI-prefixed forms when the setter takes a unit.
fn forms(out: &mut Vec<String>, m: i128, exp: i32, units: Option<&[&str]>) {
    for style in 0..3 {
        out.push(text(m, exp, style));
    }
    if let Some(u) = units {
        let unit = u[0];
        for (p, s) in [("M", -3), ("U", -6), ("N", -9), ("K", 3), ("MA", 6), ("G", 9)] {
            let p = if p == "MA" && unit == "HZ" { "M" } else { p };
            let pre = if p == "M" && unit == "HZ" && s == 6 { "M" } else { p };
            out.push(format!("{}{pre}{unit}", text(m, exp - s, 1)));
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
        Grid::Counts { k, range } => {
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
                forms(&mut out, i128::from(j), -k, s.units);
                // midpoint (j + 1/2) x 10^-k = (2j + 1) x 5 x 10^-(k+1)
                forms(&mut out, (2 * i128::from(j) + 1) * 5, -k - 1, s.units);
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
        Grid::Counts { k, .. } => -k,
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
fn half_count(d: Dec, num: u64, k: i32, den: u64) -> bool {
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

const HALF: &str =
    "exact half-count: decimal rounds it away from zero (488.2), the f64 product fell short of it";

/// Class of an old/new difference (None = unexplained).
fn classify(s: &Setter, d: Dec, variant: u64) -> Option<&'static str> {
    let m = d.magnitude();
    if m > 308 || (m != i32::MIN && m < -306) {
        return Some("f64 range end: old overflowed to inf / underflowed to 0");
    }
    let x: f64 = format!("{}e{}", d.mant, d.exp).parse().unwrap();
    match s.grid {
        Grid::Counts { k, .. } => {
            let (num, k, den) = match s.name {
                ":CHn:OFFSet" => (PX_PER_DIV as u64, 0, 1),
                ":HORizontal:OFFSet" => (variant, 0, 1),
                ":TRIGger:LEVel" => (PX_PER_DIV as u64, 6, variant),
                ":DISPlay:BRIGhtness" => (1, -1, 1),
                _ => (1, k, 1),
            };
            if d.ratio(num, k, den, 1 << 60).unsigned_abs() >= 1 << 52 {
                return Some("count >= 2^52: f64 has no half-unit resolution there");
            }
            if half_count(d, num, k, den) {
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

#[test]
fn f64_vs_decimal_every_setter() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut table: BTreeMap<(&str, &str), (usize, String)> = BTreeMap::new();
    let mut unexplained = Vec::new();
    let mut checked = 0usize;
    for s in setters() {
        let inputs = grid(&s, &mut rng);
        for t in &inputs {
            let old = old_scaled(t, s.units);
            let new = new_scaled(t, s.units);
            for &v in &s.variants {
                checked += 1;
                let o = old.map_err(e).and_then(|x| (s.old)(x, v));
                let n = new.map_err(e).and_then(|x| (s.new)(x, v));
                if o == n {
                    continue;
                }
                let d = new.unwrap();
                let row = format!("{t} (variant {v}): old {o:?} new {n:?}");
                match classify(&s, d, v) {
                    Some(c) => {
                        if c == HALF {
                            let (o, n) = (o.unwrap(), n.unwrap());
                            assert!(
                                n.abs() == o.abs() + 1 && (o == 0 || o.signum() == n.signum()),
                                "{}: {row}",
                                s.name
                            );
                        }
                        let ent = table.entry((s.name, c)).or_insert((0, row));
                        ent.0 += 1;
                    }
                    None => unexplained.push(format!("{}: {row}", s.name)),
                }
            }
        }
    }
    println!("checked {checked} (input, variant) pairs");
    for ((name, class), (n, example)) in &table {
        println!("{name} | {class} | {n} | e.g. {example}");
    }
    assert!(unexplained.is_empty(), "unexplained differences:\n{}", unexplained.join("\n"));
}
