//! DMM nodes (DMM mode with a running link).

use super::*;

// ---- DMM ----

/// The chip takes keys (sets and queries): a frame since the DMM entry (`Session::chip_up`).
fn dmm_ready(i: &Remote) -> Result<(), Error> {
    if i.mode() != Mode::Dmm {
        return Err(Error::SETTINGS_CONFLICT);
    }
    if !i.dmm.chip_up() {
        return Err(Error::HARDWARE_MISSING);
    }
    Ok(())
}

/// The last frame (queries): DMM mode with a frame, else -221 / -241.
fn dmm_reading(i: &Remote) -> Result<Reading, Error> {
    dmm_ready(i)?;
    i.dmm.last.ok_or(Error::HARDWARE_MISSING)
}

/// Chip steps for the fw (an empty plan = nothing to press); an SCPI set ends a range goal like a key does.
fn dmm_run(i: &mut Remote, p: Plan) {
    i.dmm.range_goal = None;
    i.dmm.note = "";
    if !p.steps().is_empty() {
        i.dmm.queue(p);
    }
    i.dmm_changed = true;
}

fn dmm_to(i: &mut Remote, t: Target) {
    i.dmm_ask = DmmAsk::default(); // a function or input switch resets the chip's REL and AUTO flags
    let p = ::dmm::plan_to(i.dmm.state(), t);
    dmm_run(i, p);
}

const CONF_SET: [(&str, Func); 4] = [
    ("RESistance", Func::Ohm),
    ("DIODe", Func::Diode),
    ("CONTinuity", Func::Cont),
    ("CAPacitance", Func::Cap),
];

pub(super) fn dmm_conf_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let k = call.params.choice(&CONF_SET.map(|(n, _)| n))?;
    call.params.done()?;
    dmm_ready(i)?;
    dmm_to(i, Target { func: CONF_SET[k].1, low: false });
    Ok(())
}

pub(super) fn dmm_conf_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    let f = dmm_reading(i)?.func.ok_or(Error::HARDWARE_MISSING)?;
    out.write_str(match f {
        Func::Dcv | Func::Acv => "VOLT",
        Func::Dca | Func::Aca => "CURR",
        Func::Ohm => "RES",
        Func::Diode => "DIOD",
        Func::Cont => "CONT",
        Func::Cap => "CAP",
    })?;
    Ok(())
}

/// `CONFigure:VOLTage|CURRent DC|AC`: the group's DC / AC function; the low input (mV / mA) stays when already there.
/// The VOLTage / CURRent nodes are thin stubs over one body each (shared body in flash, the instances only pass CURR).
fn dmm_conf_group_s<const CURR: bool>(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    dmm_conf_group_set(CURR, i, call)
}

#[inline(never)]
fn dmm_conf_group_set(curr: bool, i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let ac = call.params.choice(&["DC", "AC"])? == 1;
    call.params.done()?;
    dmm_ready(i)?;
    let group = if curr { Group::Curr } else { Group::Volt };
    let low = i.dmm.state().is_some_and(|c| c.func.group() == group && c.input.is_low());
    let func = match (curr, ac) {
        (false, false) => Func::Dcv,
        (false, true) => Func::Acv,
        (true, false) => Func::Dca,
        (true, true) => Func::Aca,
    };
    dmm_to(i, Target { func, low });
    Ok(())
}

fn dmm_conf_group_q<const CURR: bool>(
    i: &mut Remote,
    call: &mut Call,
    out: &mut Response,
) -> Result<(), Error> {
    dmm_conf_group_query(CURR, i, call, out)
}

#[inline(never)]
fn dmm_conf_group_query(
    curr: bool,
    i: &mut Remote,
    call: &mut Call,
    out: &mut Response,
) -> Result<(), Error> {
    call.params.done()?;
    let f = dmm_reading(i)?.func.ok_or(Error::HARDWARE_MISSING)?;
    if f.group() != if curr { Group::Curr } else { Group::Volt } {
        return Err(Error::SETTINGS_CONFLICT);
    }
    out.write_str(if f.is_ac() { "AC" } else { "DC" })?;
    Ok(())
}

pub(super) fn on_off(out: &mut Response, on: bool) -> Result<(), Error> {
    out.write_str(if on { "ON" } else { "OFF" })?;
    Ok(())
}

/// REL as the chip will show it: the asked state until a frame shows it (`DmmAsk::state`).
fn rel_state(i: &mut Remote) -> bool {
    let (frames, shown) = (i.dmm.frames, i.dmm.rel_active());
    DmmAsk::state(&mut i.dmm_ask.rel, frames, shown)
}

/// AUTO range as the chip will show it (see `rel_state`).
fn auto_state(i: &mut Remote, r: &Reading) -> bool {
    let frames = i.dmm.frames;
    DmmAsk::state(&mut i.dmm_ask.auto, frames, r.auto)
}

fn dmm_rel_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let on = call.params.boolean()?;
    call.params.done()?;
    let r = dmm_reading(i)?;
    // a REL key press toggles: pressed only when the state the chip will show differs from the asked one
    if rel_state(i) != on {
        let p = ::dmm::rel_plan(r.state(), i.dmm.hold).ok_or(Error::SETTINGS_CONFLICT)?;
        dmm_run(i, p);
        i.dmm_ask.rel = Some((on, i.dmm.frames));
    }
    Ok(())
}

fn dmm_rel_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    dmm_reading(i)?;
    let on = rel_state(i);
    on_off(out, on)
}

fn dmm_auto_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let on = call.params.boolean()?;
    call.params.done()?;
    let r = dmm_reading(i)?;
    if on {
        dmm_run(i, ::dmm::auto_plan());
        i.dmm_ask.auto = Some((true, i.dmm.frames));
    } else if auto_state(i, &r) {
        // one RANGE press leaves auto range: pressed only while the chip will still show auto
        let p = ::dmm::range_plan(r.state()).ok_or(Error::SETTINGS_CONFLICT)?;
        dmm_run(i, p);
        i.dmm_ask.auto = Some((false, i.dmm.frames));
    }
    Ok(())
}

fn dmm_auto_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    let r = dmm_reading(i)?;
    let on = auto_state(i, &r);
    on_off(out, on)
}

/// What a `RANGe` word asks: an input of the voltage / current group (`low` = mV / mA), optionally a manual range
/// index on it; the Ohm function at a range index; or auto range.
#[derive(Clone, Copy)]
enum RangeAsk {
    Input { group: Group, low: bool, index: Option<u8> },
    Ohm(u8),
    Auto,
}

/// Exact (case-insensitive) matches only, `choice_exact` (no SCPI short form: '200' must not pick '200MV', '2' not
/// '2.4V').
const RANGE_SET: [(&str, RangeAsk); 31] = {
    use RangeAsk::*;
    const fn v(index: Option<u8>) -> RangeAsk {
        Input { group: Group::Volt, low: false, index }
    }
    [
        ("ON", Auto),
        ("MV", Input { group: Group::Volt, low: true, index: None }),
        ("V", v(None)),
        ("MA", Input { group: Group::Curr, low: true, index: None }),
        ("A", Input { group: Group::Curr, low: false, index: None }),
        ("200MV", Input { group: Group::Volt, low: true, index: None }),
        ("240MV", Input { group: Group::Volt, low: true, index: None }),
        ("2V", v(Some(1))),
        ("2.4V", v(Some(1))),
        ("20V", v(Some(2))),
        ("24V", v(Some(2))),
        ("200V", v(Some(3))),
        ("240V", v(Some(3))),
        ("750V", v(Some(4))),
        ("1000V", v(Some(4))),
        ("200MA", Input { group: Group::Curr, low: true, index: None }),
        ("240MA", Input { group: Group::Curr, low: true, index: None }),
        ("10A", Input { group: Group::Curr, low: false, index: None }),
        ("200OHM", Ohm(0)),
        ("240OHM", Ohm(0)),
        ("2KOHM", Ohm(1)),
        ("2.4KOHM", Ohm(1)),
        ("20KOHM", Ohm(2)),
        ("24KOHM", Ohm(2)),
        ("200KOHM", Ohm(3)),
        ("240KOHM", Ohm(3)),
        ("2MOHM", Ohm(4)),
        ("2.4MOHM", Ohm(4)),
        ("20MOHM", Ohm(5)),
        ("24MOHM", Ohm(5)),
        ("100MOHM", Ohm(6)),
    ]
};

fn dmm_range_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let k = call.params.choice_exact(&RANGE_SET.map(|(n, _)| n))?; // '2' is not '2.4V'
    call.params.done()?;
    let r = dmm_reading(i)?;
    let cur = r.state();
    i.dmm_ask = DmmAsk::default(); // a range set ends the flags asked before
    let (target, index) = match RANGE_SET[k].1 {
        RangeAsk::Auto => {
            dmm_run(i, ::dmm::auto_plan());
            i.dmm_ask.auto = Some((true, i.dmm.frames));
            return Ok(());
        }
        RangeAsk::Input { group, low, index } => {
            // the group's function kept (DC / AC), else its DC function
            let func = match cur {
                Some(State { func, .. }) if func.group() == group => func,
                _ if group == Group::Volt => Func::Dcv,
                _ => Func::Dca,
            };
            (Target { func, low }, index)
        }
        RangeAsk::Ohm(n) => (Target { func: Func::Ohm, low: false }, Some(n)),
    };
    let p = ::dmm::plan_to(cur, target);
    let switched = !p.steps().is_empty();
    // an input switch alone: the chip comes up in auto range (a pattern resets the group); V / A ask for that
    if index.is_none() && !switched && !target.low {
        dmm_run(i, ::dmm::auto_plan());
        return Ok(());
    }
    dmm_run(i, p);
    i.dmm.range_goal = index.map(|index| RangeGoal {
        index,
        presses: GOAL_PRESSES,
        wait: if switched { 2 * GOAL_SETTLE_FRAMES } else { 0 },
    });
    Ok(())
}

/// `:DMM:RANGe?` = the range word of the shown function, ASCII (the screen's ohm sign is written OHM, as `RANGe`
/// takes it); -241 without a frame function, -221 for diode and continuity (no range).
fn dmm_range_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    let r = dmm_reading(i)?;
    let f = r.func.ok_or(Error::HARDWARE_MISSING)?;
    let name = ::dmm::range_name(f, r.range_index(i.dmm.variant), i.dmm.variant);
    if name.is_empty() {
        return Err(Error::SETTINGS_CONFLICT);
    }
    range_word(out, name)?;
    Ok(())
}

/// A range name of the screen as a SCPI word: the ohm sign (U+03A9) as OHM.
fn range_word(out: &mut dyn Write, name: &str) -> fmt::Result {
    for c in name.chars() {
        if c == '\u{3a9}' {
            out.write_str("OHM")?;
        } else {
            out.write_char(c)?;
        }
    }
    Ok(())
}

fn dmm_hold_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let on = call.params.boolean()?;
    call.params.done()?;
    dmm_ready(i)?;
    i.dmm.set_hold(on);
    i.dmm_changed = true;
    Ok(())
}

fn dmm_hold_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    dmm_ready(i)?;
    on_off(out, i.dmm.hold)
}

/// `:DMM:MEAS?` the shown reading (held = the frozen one) in V / A / ohm / F, '%.4e'; 9.9e37 without one (overload,
/// no unit, or a frame that measures nothing).
fn dmm_meas_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    dmm_ready(i)?;
    let unit_exp10 = |u: Unit| match u {
        Unit::None => None,
        Unit::Ohm | Unit::A | Unit::V => Some(0),
        Unit::KOhm => Some(3),
        Unit::MOhm => Some(6),
        Unit::MicroA | Unit::MicroF | Unit::MicroV => Some(-6),
        Unit::MilliA | Unit::MilliF | Unit::MilliV => Some(-3),
        Unit::PicoF => Some(-12),
        Unit::NanoF => Some(-9),
    };
    let shown = i.dmm.shown().filter(|r| !r.overload(i.dmm.variant));
    match shown.and_then(|r| Some((r, unit_exp10(r.unit)?))) {
        Some((r, e)) => {
            let count = if r.negative { -i64::from(r.count) } else { i64::from(r.count) };
            sci(out, count, e - i32::from(r.exp), 4)?;
        }
        None => out.write_str("9.9e37")?,
    }
    Ok(())
}

static DMM_CONF: [Node<Instrument>; 2] = [
    node!("VOLTage", Some(dmm_conf_group_s::<false>), Some(dmm_conf_group_q::<false>)),
    node!("CURRent", Some(dmm_conf_group_s::<true>), Some(dmm_conf_group_q::<true>)),
];
pub(super) static DMM_NODES: [Node<Instrument>; 6] = [
    node!("CONFigure", Some(dmm_conf_s), Some(dmm_conf_q), &DMM_CONF),
    node!("REL", Some(dmm_rel_s), Some(dmm_rel_q)),
    node!("RANGe", Some(dmm_range_s), Some(dmm_range_q)),
    node!("AUTo", Some(dmm_auto_s), Some(dmm_auto_q)),
    node!("MEAS", None, Some(dmm_meas_q)),
    node!("HOLD", Some(dmm_hold_s), Some(dmm_hold_q)),
];
