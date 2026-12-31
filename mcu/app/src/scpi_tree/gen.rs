//! Generator nodes: :FUNCtion and its modulation (sweep, AM, FM, burst).

use super::{FUNCTIONS, Instrument, Op, Remote, SHAPES, TreeItem, fixed, on_off, sci, word, words};
use core::fmt::{self, Write};
use scope_core::gen_settings::{
    BITS_FIRST, BITS_PATTERN, Field, GenSettings, Kind, ModField, ModMode,
};
use scope_core::text::rounded;
use scpi::{Call, Error, Node, Param, Response, Scale};

// ---- generator ----

// `function_q` / `function_s` index FUNCTIONS by Kind (the SHAPES kinds before Arb), SHAPES + the
// Type value (the frames past the Type list's end included) and the last entry (Dc): the table has
// exactly those, so no fallback below is reached.
const _: () = assert!(
    Kind::ALL.len() == SHAPES + 2
        && words::count(FUNCTIONS) == SHAPES + BITS_FIRST as usize + BITS_PATTERN.len() + 1
);

pub(super) fn function_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    let k = match i.gen().kind {
        Kind::Arb => SHAPES + i.gen().get(Field::Type) as usize,
        Kind::Dc => words::count(FUNCTIONS) - 1,
        k => Kind::ALL.iter().position(|&x| x == k).unwrap_or(0),
    };
    out.write_str(word(FUNCTIONS, k))?;
    Ok(())
}

/// OUT: the setting is above the top frequency of the model, as the GEN page warns.
fn specification_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    out.write_str(if i.gen().out_of_spec(i.app().generator()) { "OUT" } else { "IN" })?;
    Ok(())
}

pub(super) fn function_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let k = call.params.choice(FUNCTIONS)?;
    call.params.done()?;
    i.edit_gen(|g| {
        if k < SHAPES {
            g.set_kind(Kind::ALL[k]);
        } else if k == words::count(FUNCTIONS) - 1 {
            g.set_kind(Kind::Dc);
        } else {
            g.set_arb((k - SHAPES) as u8);
        }
    })
}

/// SCPI unit and exponent of a `TreeItem::Gen` field: 10^exp SI units per GenSettings count.
fn gen_scale(field: Field) -> (&'static str, i32) {
    match field {
        Field::Freq => ("HZ", -6),
        Field::Ampl | Field::Offset | Field::High | Field::Low => ("V", -3),
        _ => ("S", -9), // Period, Width, Rise, Fall
    }
}

/// Saturation of a generator count from a parameter (GenSettings clamps further).
const GEN_CAP: u64 = 9_000_000_000_000_000_000;

/// The next number with a unit from `units`, as the ratio of `Dec::ratio` (one copy of the `?` and
/// the call).
#[inline(never)]
fn scaled_ratio(call: &mut Call, units: &[&str], scale: Scale, cap: u64) -> Result<i64, Error> {
    Ok(call.params.scaled(units)?.ratio(scale, cap))
}

/// A generator value (unit and scale: `gen_scale`). -221 for a value the shape does not have: DC
/// takes its level from OFFSet alone.
#[inline(never)]
pub(super) fn gen_set(field: Field, i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let (unit, exp) = gen_scale(field);
    let v = scaled_ratio(call, &[unit], Scale::pow10(-exp), GEN_CAP)?;
    call.params.done()?;
    let mut g = i.gen();
    if !g.set(field, v) {
        return Err(Error::SETTINGS_CONFLICT);
    }
    i.set_gen(g)?;
    i.inst.pending.set_by.freq |= matches!(field, Field::Freq | Field::Period);
    Ok(())
}

/// The count of a generator value is printed '%.6e' (7 significant digits, the format of the
/// original firmware's FUNCtion replies): a micro-unit count with more digits is rounded to those
/// 7.
#[inline(never)]
pub(super) fn gen_query(
    field: Field,
    i: &mut Remote,
    call: &mut Call,
    out: &mut Response,
) -> Result<(), Error> {
    let (_, exp) = gen_scale(field);
    call.params.done()?;
    sci(out, i.gen().get(field), exp, 6)?;
    Ok(())
}

/// Percent ('0.0'); GenSettings keeps permille.
fn symmetry_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    fixed(out, i.gen().get(Field::Symmetry), 10, 1)?;
    Ok(())
}

fn symmetry_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let pct = call.params.number_unit("%")?;
    call.params.done()?;
    i.edit_gen(|g| {
        g.set(Field::Symmetry, pct.ratio(Scale::pow10(1), 1_000_000_000));
    })
}

/// Permille ('500.000').
fn duty_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    fixed(out, i.gen().get(Field::Duty), 1, 3)?;
    Ok(())
}

fn duty_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let pm = call.params.number()?;
    call.params.done()?;
    i.edit_gen(|g| {
        g.set(Field::Duty, pm.ratio(Scale::ONE, 1_000_000_000));
    })
}

fn load_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    if i.gen().high_z() {
        out.write_str("INF")?;
    } else {
        rounded(out, i.gen().get(Field::Ohm), 0, 0)?;
    }
    Ok(())
}

/// INF = High Z, a number = ohm (clamped by GenSettings).
fn load_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    // INF / a number in ohm with the 488.2 multipliers (`1k`, `1kOHM` = 1000; a bare `1M` would be
    // milli); other mnemonics -224, another unit -131 (`scaled`).
    let mut peek = call.params;
    let ohm = match peek.required()? {
        Param::Mnemonic(m) if m.eq_ignore_ascii_case("INF") => {
            call.params.required()?;
            None
        }
        Param::Mnemonic(_) => return Err(Error::ILLEGAL_PARAMETER_VALUE),
        Param::Number { .. } => {
            let v = call.params.scaled(&["OHM"])?;
            // >= 0.5 ohm
            if v.ratio(Scale::ONE, 1) != 1 {
                return Err(Error::ILLEGAL_PARAMETER_VALUE);
            }
            Some(v.ratio(Scale::ONE, 1_000_000_000))
        }
        _ => return Err(Error::DATA_TYPE),
    };
    call.params.done()?;
    i.edit_gen(|g| match ohm {
        None => g.set_high_z(true),
        Some(v) => {
            g.set(Field::Ohm, v);
            g.set_high_z(false);
        }
    })
}

pub(super) fn channel_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    on_off(out, i.gen().on)
}

pub(super) fn channel_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let on = call.params.boolean()?;
    call.params.done()?;
    i.edit_gen(|g| g.on = on)
}

// ---- generator modulation ----
// A set edits the staged settings, a query reads them. A value clamps as the GenSettings setters
// do; only `:FUNCtion:MODulation` switches the mode.

const MOD_MODES: &str = "OFF SWEep AM FM BURSt";
const SPACINGS: &str = "LINear LOGarithmic";
// One word table per vocabulary: the set takes the words, the query answers their short forms.
const _: () = assert!(words::count(MOD_MODES) == ModMode::ALL.len());

/// The short form of a keyword word: its leading upper-case run ("SWEep" -> "SWE").
fn short_form(word: &str) -> &str {
    let n = word.bytes().take_while(u8::is_ascii_uppercase).count();
    scope_core::text::split(word, n).0
}

fn modulation_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    out.write_str(short_form(word(MOD_MODES, i.gen().modulation().mode() as usize)))?;
    Ok(())
}

fn modulation_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let k = call.params.choice(MOD_MODES)?;
    call.params.done()?;
    i.edit_gen(|g| g.set_mod_mode(ModMode::ALL[k]))
}

/// A modulation value: `set` edits the generator settings from the parameter list, `query` prints
/// it.
pub struct ModValue {
    set: fn(&mut GenSettings, &mut Call) -> Result<(), Error>,
    query: fn(&GenSettings, &mut Response) -> fmt::Result,
}

pub(super) fn modulation_value_set(
    value: &ModValue,
    i: &mut Remote,
    call: &mut Call,
) -> Result<(), Error> {
    let mut g = i.gen();
    (value.set)(&mut g, call)?;
    call.params.done()?;
    i.set_gen(g)
}

#[inline(never)]
pub(super) fn modulation_f2_set(
    value: &ModValue,
    i: &mut Remote,
    call: &mut Call,
) -> Result<(), Error> {
    modulation_value_set(value, i, call)?;
    i.inst.pending.set_by.f2 = true;
    Ok(())
}

#[inline(never)]
pub(super) fn modulation_value_query(
    value: &ModValue,
    i: &mut Remote,
    call: &mut Call,
    out: &mut Response,
) -> Result<(), Error> {
    call.params.done()?;
    (value.query)(&i.gen(), out)?;
    Ok(())
}

macro_rules! mod_node {
    ($kw:expr, $set:expr, $query:expr) => {
        item!($kw, TreeItem::Modulation(ModValue { set: $set, query: $query }))
    };
}

/// The sweep stop and the FM deviation: `modulation_f2_set` tells `TypeCut` the message set it.
macro_rules! f2_node {
    ($kw:expr, $set:expr, $query:expr) => {
        item!($kw, TreeItem::ModulationF2(ModValue { set: $set, query: $query }))
    };
}

/// Whole Hz (sweep stop, FM deviation).
fn hz_param(call: &mut Call) -> Result<i64, Error> {
    scaled_ratio(call, &["HZ"], Scale::ONE, GEN_CAP)
}

/// A modulating frequency in Hz -> 0.1 Hz steps.
fn rate_param(call: &mut Call) -> Result<i64, Error> {
    scaled_ratio(call, &["HZ"], Scale::pow10(1), GEN_CAP)
}

/// Seconds, or MANual / 0 = manual (`*TRG`) burst start.
fn burst_period_set(g: &mut GenSettings, call: &mut Call) -> Result<(), Error> {
    let mut peek = call.params;
    if matches!(peek.required(), Ok(Param::Mnemonic(_))) {
        call.params.choice("MANual")?;
        g.set_mod_manual(true);
        return Ok(());
    }
    let d = call.params.scaled(&["S"])?;
    let us = d.ratio(Scale::pow10(6), GEN_CAP);
    if us <= 0 {
        // Only a literal 0 is manual; a period that rounds to 0 us or is negative is out of range.
        if d.mant != 0 {
            return Err(Error::DATA_OUT_OF_RANGE);
        }
        g.set_mod_manual(true);
    } else {
        g.set_mod_manual(false);
        // Clamped against the carrier in every mode: the burst period is its own field (the sweep
        // time is another), kept >= its carrier minimum in every mode, so a period read back right
        // after the set is already valid.
        g.set_mod(ModField::Period, us);
    }
    Ok(())
}

fn burst_period_get(g: &GenSettings, out: &mut Response) -> fmt::Result {
    if g.modulation().manual() {
        out.write_str("MAN")
    } else {
        sci(out, i64::from(g.modulation().burst_period_us()), -6, 6)
    }
}

/// One manual burst trigger: Burst mode in manual start only (else -221), after the message's
/// generator op.
pub(super) fn gen_trigger(i: &mut Remote) -> Result<(), Error> {
    if i.app().generator.is_none() {
        return Err(Error::HARDWARE_MISSING);
    }
    let g = i.gen();
    let m = g.modulation();
    if m.mode() != ModMode::Burst || !m.manual() {
        return Err(Error::SETTINGS_CONFLICT);
    }
    i.push(Op::GenTrig)
}

fn burst_trigger_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    call.params.done()?;
    gen_trigger(i)
}

static GEN_SWEEP: [Node<Instrument>; 3] = [
    f2_node!(
        "STOP",
        |g, call| {
            g.set_mod(ModField::Stop, hz_param(call)?);
            Ok(())
        },
        |g, out| sci(out, i64::from(g.modulation().stop_hz()), 0, 6)
    ),
    mod_node!(
        "TIME",
        |g, call| {
            let ms = scaled_ratio(call, &["S"], Scale::pow10(3), GEN_CAP)?;
            g.set_mod(ModField::Time, ms);
            Ok(())
        },
        |g, out| sci(out, i64::from(g.modulation().sweep_time_ms()), -3, 6)
    ),
    node!(
        "SPACing",
        Some(|i: &mut Remote, call: &mut Call| {
            let k = call.params.choice(SPACINGS)?;
            call.params.done()?;
            i.edit_gen(|g| g.set_mod_log(k == 1))
        }),
        Some(|i: &mut Remote, call: &mut Call, out: &mut Response| {
            call.params.done()?;
            out.write_str(short_form(word(SPACINGS, i.gen().modulation().log().into())))?;
            Ok(())
        })
    ),
];

static GEN_AM: [Node<Instrument>; 2] = [
    mod_node!(
        "DEPTh",
        |g, call| {
            let pct = call.params.number_unit("%")?;
            g.set_mod(ModField::Depth, pct.ratio(Scale::pow10(1), GEN_CAP));
            Ok(())
        },
        |g, out| fixed(out, i64::from(g.modulation().depth()), 10, 1)
    ),
    mod_node!(
        "FREQuency",
        |g, call| {
            g.set_mod(ModField::Rate, rate_param(call)?);
            Ok(())
        },
        |g, out| sci(out, i64::from(g.modulation().rate_dhz()), -1, 6)
    ),
];

static GEN_FM: [Node<Instrument>; 2] = [
    f2_node!(
        "DEViation",
        |g, call| {
            g.set_mod(ModField::Dev, hz_param(call)?);
            Ok(())
        },
        |g, out| sci(out, i64::from(g.modulation().dev_hz()), 0, 6)
    ),
    mod_node!(
        "FREQuency",
        |g, call| {
            g.set_mod(ModField::Rate, rate_param(call)?);
            Ok(())
        },
        |g, out| sci(out, i64::from(g.modulation().rate_dhz()), -1, 6)
    ),
];

static GEN_BURST: [Node<Instrument>; 3] = [
    mod_node!(
        "NCYCles",
        |g, call| {
            let n = call.params.integer()?;
            g.set_mod(ModField::Cycles, i64::from(n));
            Ok(())
        },
        |g, out| write!(out, "{}", u32::from(g.modulation().count()))
    ),
    mod_node!("PERiod", burst_period_set, burst_period_get),
    node!("TRIGger", Some(burst_trigger_s), None),
];

pub(super) static FUNCTION: [Node<Instrument>; 19] = [
    item!("FREQuency", TreeItem::Gen(Field::Freq)),
    item!("PERiod", TreeItem::Gen(Field::Period)),
    node!("SPECification", None, Some(specification_q)),
    item!("AMPLitude", TreeItem::Gen(Field::Ampl)),
    item!("OFFSet", TreeItem::Gen(Field::Offset)),
    item!("HIGHt", TreeItem::Gen(Field::High)),
    item!("LOW", TreeItem::Gen(Field::Low)),
    node!("SYMMetry", Some(symmetry_s), Some(symmetry_q)),
    item!("WIDTh", TreeItem::Gen(Field::Width)),
    node!("DTYCycle", Some(duty_s), Some(duty_q)),
    item!("RISing", TreeItem::Gen(Field::Rise)),
    item!("FALing", TreeItem::Gen(Field::Fall)),
    node!("LOAD", Some(load_s), Some(load_q)),
    node!("MODulation", Some(modulation_s), Some(modulation_q)),
    branch!("SWEep", &GEN_SWEEP),
    branch!("AM", &GEN_AM),
    branch!("FM", &GEN_FM),
    branch!("BURSt", &GEN_BURST),
    // Noise level 0..=7 (0 = off), any mode; clamps like the other setters; needs the modulation
    // image like they do.
    mod_node!(
        "NOISe",
        |g, call| {
            let n = call.params.integer()?;
            g.set_noise(n);
            Ok(())
        },
        |g, out| write!(out, "{}", u32::from(g.noise()))
    ),
    // Not carried: BUZZer (module note).
];
