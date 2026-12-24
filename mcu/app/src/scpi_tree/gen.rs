//! Generator nodes: :FUNCtion and its modulation (sweep, AM, FM, burst).

use super::*;

// ---- generator ----

pub(super) fn function_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    let k = match i.gen().kind {
        Kind::Arb => SHAPES + i.gen().get(Field::Type) as usize,
        Kind::Dc => FUNCTIONS.len() - 1,
        k => Kind::ALL.iter().position(|&x| x == k).unwrap_or(0),
    };
    out.write_str(FUNCTIONS[k.min(FUNCTIONS.len() - 1)])?;
    Ok(())
}

pub(super) fn function_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let k = call.params.choice(FUNCTIONS)?;
    call.params.done()?;
    i.edit_gen(|g| {
        if k < SHAPES {
            g.set_kind(Kind::ALL[k]);
        } else if k == FUNCTIONS.len() - 1 {
            g.set_kind(Kind::Dc);
        } else {
            // the Type first: a held serial Type would put its bit rate in the frequency
            g.set(Field::Type, (k - SHAPES) as i64);
            g.set_kind(Kind::Arb);
        }
    })
}

/// SCPI unit and exponent of a `gen_node!` field: 10^exp SI units per GenSettings count.
fn gen_scale(field: Field) -> (&'static str, i32) {
    match field {
        Field::Freq => ("HZ", -6),
        Field::Ampl | Field::Offset | Field::High | Field::Low => ("V", -3),
        _ => ("S", -9), // Period, Width, Rise, Fall
    }
}

/// Saturation of a generator count from a parameter (GenSettings clamps further).
const GEN_CAP: u64 = 9_000_000_000_000_000_000;

/// Shared set body of every `gen_node!` instance (9 tree nodes: one body in flash, the stubs only pass the field).
#[inline(never)]
fn gen_set(i: &mut Remote, call: &mut Call, field: Field) -> Result<(), Error> {
    let (unit, exp) = gen_scale(field);
    let v = call.params.scaled(&[unit])?;
    call.params.done()?;
    i.edit_gen(|g| g.set(field, v.ratio(1, -exp, 1, GEN_CAP)))
}

/// Shared query body of every `gen_node!` instance (the stub passes the field). The count is
/// printed '%.6e' (7 significant digits, the format of the original firmware's FUNCtion replies):
/// a micro-unit count with more digits is rounded to those 7.
#[inline(never)]
fn gen_query(
    i: &mut Remote,
    call: &mut Call,
    out: &mut Response,
    field: Field,
) -> Result<(), Error> {
    let (_, exp) = gen_scale(field);
    call.params.done()?;
    sci(out, i.gen().get(field), exp, 6)?;
    Ok(())
}

/// A generator value node of a GenSettings field (unit and scale: `gen_scale`).
macro_rules! gen_node {
    ($kw:expr, $field:ident) => {
        node!(
            $kw,
            // Cold (SCPI messages only): placed by fw/memory.x in the slow region, out of the fast-flash hot patterns (see fw/memory.x;
            // the hot margin after the PEAK code)
            Some({
                fn set(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
                    gen_set(i, call, Field::$field)
                }
                set
            }),
            Some({
                fn query(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
                    gen_query(i, call, out, Field::$field)
                }
                query
            })
        )
    };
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
    i.edit_gen(|g| g.set(Field::Symmetry, pct.ratio(1, 1, 1, 1_000_000_000)))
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
    i.edit_gen(|g| g.set(Field::Duty, pm.ratio(1, 0, 1, 1_000_000_000)))
}

fn load_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    if i.gen().high_z() {
        out.write_str("INF")?;
    } else {
        write!(out, "{}", i.gen().get(Field::Ohm))?;
    }
    Ok(())
}

/// INF = High Z, a number = ohm (clamped by GenSettings).
fn load_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    // INF / a number in ohm with the 488.2 multipliers (`1k`, `1kOHM` = 1000; a bare `1M` would be milli); other
    // mnemonics -224. `scaled` rejects another unit with -224 too.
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
            if v.ratio(1, 0, 1, 1) != 1 {
                return Err(Error::ILLEGAL_PARAMETER_VALUE);
            }
            Some(v.ratio(1, 0, 1, 1_000_000_000))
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
// A set edits the staged settings, a query reads them. A value clamps as the GenSettings setters do; only `:FUNCtion:MODulation`
// switches the mode.

const MOD_MODES: &[&str] = &["OFF", "SWEep", "AM", "FM", "BURSt"];
const SPACINGS: &[&str] = &["LINear", "LOGarithmic"];

fn modulation_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    // the reply is the short form of the word: its leading capitals (`ModMode::ALL` order)
    let word = MOD_MODES[i.gen().modulation.mode as usize];
    let short = word.find(|c: char| c.is_ascii_lowercase()).unwrap_or(word.len());
    out.write_str(&word[..short])?;
    Ok(())
}

fn modulation_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let k = call.params.choice(MOD_MODES)?;
    call.params.done()?;
    i.edit_gen(|g| g.set_mod_mode(ModMode::ALL[k]))
}

/// Shared set body of every `mod_node!` instance (one body in flash, the stubs only pass the setter).
#[inline(never)]
fn mod_set(
    i: &mut Remote,
    call: &mut Call,
    f: fn(&mut GenSettings, &mut Call) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut g = i.gen();
    f(&mut g, call)?;
    call.params.done()?;
    i.set_gen(g)
}

/// Shared query body of every `mod_node!` instance (the stubs only pass the printer).
#[inline(never)]
fn mod_query(
    i: &mut Remote,
    call: &mut Call,
    out: &mut Response,
    f: fn(&GenSettings, &mut Response) -> fmt::Result,
) -> Result<(), Error> {
    call.params.done()?;
    f(&i.gen(), out)?;
    Ok(())
}

/// A modulation value node: `$set` edits the staged settings from the parameter list, `$query` prints them.
macro_rules! mod_node {
    ($kw:expr, $set:expr, $query:expr) => {
        node!(
            $kw,
            Some({
                fn set(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
                    mod_set(i, call, $set)
                }
                set
            }),
            Some({
                fn query(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
                    mod_query(i, call, out, $query)
                }
                query
            })
        )
    };
}

/// Whole Hz (sweep stop, FM deviation).
fn hz_param(call: &mut Call) -> Result<i64, Error> {
    Ok(call.params.scaled(&["HZ"])?.ratio(1, 0, 1, GEN_CAP))
}

/// A modulating frequency in Hz -> 0.1 Hz steps.
fn rate_param(call: &mut Call) -> Result<i64, Error> {
    Ok(call.params.scaled(&["HZ"])?.ratio(1, 1, 1, GEN_CAP))
}

/// Seconds, or MANual / 0 = manual (`*TRG`) burst start.
fn burst_period_set(g: &mut GenSettings, call: &mut Call) -> Result<(), Error> {
    let mut peek = call.params;
    if matches!(peek.required(), Ok(Param::Mnemonic(_))) {
        call.params.choice(&["MANual"])?;
        g.modulation.set_manual(true);
        return Ok(());
    }
    let us = call.params.scaled(&["S"])?.ratio(1, 6, 1, GEN_CAP);
    if us <= 0 {
        g.modulation.set_manual(true);
    } else {
        g.modulation.set_manual(false);
        // Clamped against the carrier in every mode: the burst period is its own field (the sweep time is
        // another), kept >= its carrier minimum in every mode, so a period read back right after the set is already valid.
        let f = g.f_uhz();
        g.modulation.set_burst_period_us(us, f);
    }
    Ok(())
}

fn burst_period_get(g: &GenSettings, out: &mut Response) -> fmt::Result {
    if g.modulation.manual() {
        out.write_str("MAN")
    } else {
        sci(out, i64::from(g.modulation.burst_period_us()), -6, 6)
    }
}

/// One manual burst trigger: Burst mode in manual start only (else -221), after the message's generator op.
pub(super) fn gen_trigger(i: &mut Remote) -> Result<(), Error> {
    let m = i.gen().modulation;
    if m.mode != ModMode::Burst || !m.manual() {
        return Err(Error::SETTINGS_CONFLICT);
    }
    i.push(Op::GenTrig)
}

fn burst_trigger_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    call.params.done()?;
    gen_trigger(i)
}

static GEN_SWEEP: [Node<Instrument>; 3] = [
    mod_node!(
        "STOP",
        |g, call| {
            g.modulation.set_f2_hz(hz_param(call)?);
            Ok(())
        },
        |g, out| sci(out, i64::from(g.modulation.f2_hz), 0, 6)
    ),
    mod_node!(
        "TIME",
        |g, call| {
            let ms = call.params.scaled(&["S"])?.ratio(1, 3, 1, GEN_CAP);
            g.modulation.set_sweep_time_ms(ms);
            Ok(())
        },
        |g, out| sci(out, i64::from(g.modulation.sweep_time_ms()), -3, 6)
    ),
    node!(
        "SPACing",
        Some(|i: &mut Remote, call: &mut Call| {
            let k = call.params.choice(SPACINGS)?;
            call.params.done()?;
            i.edit_gen(|g| g.modulation.set_log(k == 1))
        }),
        Some(|i: &mut Remote, call: &mut Call, out: &mut Response| {
            call.params.done()?;
            out.write_str(if i.gen().modulation.log() { "LOG" } else { "LIN" })?;
            Ok(())
        })
    ),
];

static GEN_AM: [Node<Instrument>; 2] = [
    mod_node!(
        "DEPTh",
        |g, call| {
            let pct = call.params.number_unit("%")?;
            g.modulation.set_depth(pct.ratio(1, 1, 1, GEN_CAP));
            Ok(())
        },
        |g, out| fixed(out, i64::from(g.modulation.depth), 10, 1)
    ),
    mod_node!(
        "FREQuency",
        |g, call| {
            g.modulation.set_rate_dhz(rate_param(call)?);
            Ok(())
        },
        |g, out| sci(out, i64::from(g.modulation.rate_dhz()), -1, 6)
    ),
];

static GEN_FM: [Node<Instrument>; 2] = [
    mod_node!(
        "DEViation",
        |g, call| {
            g.modulation.set_f2_hz(hz_param(call)?);
            Ok(())
        },
        |g, out| sci(out, i64::from(g.modulation.f2_hz), 0, 6)
    ),
    mod_node!(
        "FREQuency",
        |g, call| {
            g.modulation.set_rate_dhz(rate_param(call)?);
            Ok(())
        },
        |g, out| sci(out, i64::from(g.modulation.rate_dhz()), -1, 6)
    ),
];

static GEN_BURST: [Node<Instrument>; 3] = [
    mod_node!(
        "NCYCles",
        |g, call| {
            let n = call.params.integer()?;
            let f = g.f_uhz();
            g.modulation.set_count(i64::from(n), f);
            Ok(())
        },
        |g, out| write!(out, "{}", u32::from(g.modulation.count))
    ),
    mod_node!("PERiod", burst_period_set, burst_period_get),
    node!("TRIGger", Some(burst_trigger_s), None),
];

pub(super) static FUNCTION: [Node<Instrument>; 18] = [
    gen_node!("FREQuency", Freq),
    gen_node!("PERiod", Period),
    gen_node!("AMPLitude", Ampl),
    gen_node!("OFFSet", Offset),
    gen_node!("HIGHt", High),
    gen_node!("LOW", Low),
    node!("SYMMetry", Some(symmetry_s), Some(symmetry_q)),
    gen_node!("WIDTh", Width),
    node!("DTYCycle", Some(duty_s), Some(duty_q)),
    gen_node!("RISing", Rise),
    gen_node!("FALing", Fall),
    node!("LOAD", Some(load_s), Some(load_q)),
    node!("MODulation", Some(modulation_s), Some(modulation_q)),
    branch!("SWEep", &GEN_SWEEP),
    branch!("AM", &GEN_AM),
    branch!("FM", &GEN_FM),
    branch!("BURSt", &GEN_BURST),
    // Noise level 0..=7 (0 = off), any mode; clamps like the other setters; needs the modulation image like they do.
    mod_node!(
        "NOISe",
        |g, call| {
            let n = call.params.integer()?;
            g.set_noise(i64::from(n));
            Ok(())
        },
        |g, out| write!(out, "{}", g.noise())
    ),
    // Not carried: BUZZer (module note).
];
