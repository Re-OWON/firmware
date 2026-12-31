//! DMM nodes (DMM mode with a running link).

use super::{Instrument, Mode, Remote, TreeItem, on_off, sci};
use ::dmm::{
    Func, GOAL_PRESSES, Group, Plan, RangeGoal, Reading, SWITCH_SETTLE_FRAMES, State, Target,
};
use core::fmt::{self, Write};
use scpi::{Call, Error, Node, Response};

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
    i.dmm.last().ok_or(Error::HARDWARE_MISSING)
}

/// The keys `p` of a set for the fw, behind those of the sets before it (`to` = the state a switch
/// leads to); they end a range goal like a key does. -223 when the queue has no room: nothing
/// changed.
fn queue_keys(i: &mut Remote, p: Plan, to: Option<State>) -> Result<(), Error> {
    if !i.dmm.queue_set(p, to) {
        return Err(Error::TOO_MUCH_DATA);
    }
    i.dmm.key_pressed();
    i.dmm_changed = true;
    Ok(())
}

/// Switches to `t` from the state the sets before it lead to; false = already there, nothing is
/// pressed.
fn switch_to(i: &mut Remote, t: Target) -> Result<bool, Error> {
    let from = i.dmm.state_after_sets();
    let p = ::dmm::plan_to(from, t);
    if p.steps().is_empty() {
        return Ok(false);
    }
    queue_keys(i, p, Some(t.reached_from(from)))?;
    Ok(true)
}

/// One column of a word table, built at compile time.
macro_rules! column {
    ($set:expr, $field:tt) => {{
        let mut out = [$set[0].$field; $set.len()];
        let mut k = 0;
        while k < out.len() {
            out[k] = $set[k].$field;
            k += 1;
        }
        out
    }};
}

const CONF_SET: [(&str, Func); 4] = [
    ("RESistance", Func::Ohm),
    ("DIODe", Func::Diode),
    ("CONTinuity", Func::Cont),
    ("CAPacitance", Func::Cap),
];

const CONF_WORDS: &str = word_list!(&column!(CONF_SET, 0));
const CONF_FUNCS: [Func; CONF_SET.len()] = column!(CONF_SET, 1);

pub(super) fn dmm_conf_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let k = call.params.choice(CONF_WORDS)?;
    call.params.done()?;
    dmm_ready(i)?;
    switch_to(i, Target { func: CONF_FUNCS[k], low: false }).map(|_| ())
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

/// `CONFigure:VOLTage|CURRent DC|AC`: the group's DC / AC function; the low input (mV / mA) stays
/// when already there.
#[inline(never)]
pub(super) fn dmm_conf_group_set(
    group: Group,
    i: &mut Remote,
    call: &mut Call,
) -> Result<(), Error> {
    let ac = call.params.choice("DC AC")? == 1;
    call.params.done()?;
    dmm_ready(i)?;
    let low = i.dmm.state_after_sets().is_some_and(|c| c.func.group() == group && c.input.is_low());
    let func = match (group == Group::Curr, ac) {
        (false, false) => Func::Dcv,
        (false, true) => Func::Acv,
        (true, false) => Func::Dca,
        (true, true) => Func::Aca,
    };
    switch_to(i, Target { func, low }).map(|_| ())
}

#[inline(never)]
pub(super) fn dmm_conf_group_query(
    group: Group,
    i: &mut Remote,
    call: &mut Call,
    out: &mut Response,
) -> Result<(), Error> {
    call.params.done()?;
    let f = dmm_reading(i)?.func.ok_or(Error::HARDWARE_MISSING)?;
    if f.group() != group {
        return Err(Error::SETTINGS_CONFLICT);
    }
    out.write_str(if f.is_ac() { "AC" } else { "DC" })?;
    Ok(())
}

fn dmm_rel_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let on = call.params.boolean()?;
    call.params.done()?;
    dmm_reading(i)?;
    // a REL key press toggles: pressed only when the state the chip will show differs from the
    // asked one
    if i.dmm.rel_after_sets() != on {
        // the press would end a manual range that is still being reached
        if i.dmm.range_goal().is_some() {
            return Err(Error::SETTINGS_CONFLICT);
        }
        let state = i.dmm.state_after_sets();
        let p = ::dmm::rel_plan(state, i.dmm.hold()).ok_or(Error::SETTINGS_CONFLICT)?;
        queue_keys(i, p, None)?;
        i.dmm.ask_rel(on);
    }
    Ok(())
}

fn dmm_rel_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    dmm_reading(i)?;
    on_off(out, i.dmm.rel_after_sets())
}

/// Auto range: one AUTO press, none when the last waiting key is that press; a manual range that is
/// still being reached ends in both cases.
fn press_auto(i: &mut Remote) -> Result<(), Error> {
    if i.dmm.auto_waits() {
        i.dmm.key_pressed();
        i.dmm_changed = true;
    } else {
        queue_keys(i, ::dmm::auto_plan(), None)?;
    }
    i.dmm.ask_auto(true);
    Ok(())
}

fn dmm_auto_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let on = call.params.boolean()?;
    call.params.done()?;
    dmm_reading(i)?;
    if on {
        press_auto(i)?;
    } else if i.dmm.auto_after_sets() {
        // one RANGE press leaves auto range: pressed only while the chip will still show auto
        let state = i.dmm.state_after_sets();
        let p = ::dmm::range_plan(state).ok_or(Error::SETTINGS_CONFLICT)?;
        queue_keys(i, p, None)?;
        i.dmm.ask_auto(false);
    }
    Ok(())
}

fn dmm_auto_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    dmm_reading(i)?;
    on_off(out, i.dmm.auto_after_sets())
}

/// What a `RANGe` word asks: an input of the voltage / current group (`low` = mV / mA), optionally
/// a manual range index on it; the Ohm function at a range index; or auto range.
#[derive(Clone, Copy)]
enum RangeAsk {
    Input { group: Group, low: bool, index: Option<u8> },
    Ohm(u8),
    Auto,
}

/// Exact (case-insensitive) matches only, `choice_exact` (no SCPI short form: '200' must not pick
/// '200MV', '2' not '2.4V').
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

const RANGE_WORDS: &str = word_list!(&column!(RANGE_SET, 0));
const RANGE_ASKS: [RangeAsk; RANGE_SET.len()] = column!(RANGE_SET, 1);

fn dmm_range_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let k = call.params.choice_exact(RANGE_WORDS)?; // '2' is not '2.4V'
    call.params.done()?;
    dmm_reading(i)?;
    let cur = i.dmm.state_after_sets();
    let (target, index) = match RANGE_ASKS[k] {
        RangeAsk::Auto => return press_auto(i),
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
    let switched = switch_to(i, target)?;
    // an input switch alone: the chip comes up in auto range (a pattern resets the group); V / A
    // ask for that
    if index.is_none() && !switched && !target.low {
        return press_auto(i);
    }
    // the switch, REL or auto range press of an earlier set settles first, too
    let settling = switched || i.dmm.sets_settling();
    if !switched {
        i.dmm.key_pressed();
    }
    i.dmm.set_range_goal(index.map(|index| RangeGoal {
        index,
        presses: GOAL_PRESSES,
        wait: if settling { SWITCH_SETTLE_FRAMES } else { 0 },
    }));
    i.dmm_changed = true;
    Ok(())
}

/// `:DMM:RANGe?` = the range word of the shown function, ASCII (`range_word`: the ohm sign as OHM,
/// as `RANGe` takes it, the micro sign as u); -241 without a frame function, -221 for diode and
/// continuity (no range).
fn dmm_range_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    let r = dmm_reading(i)?;
    let f = r.func.ok_or(Error::HARDWARE_MISSING)?;
    let name = ::dmm::range_name(f, r.range_index());
    if name.is_empty() {
        return Err(Error::SETTINGS_CONFLICT);
    }
    range_word(out, name)?;
    Ok(())
}

/// A range name of the screen as a SCPI word: the ohm sign (U+03A9) as OHM, the micro sign (U+03BC)
/// as u.
fn range_word(out: &mut dyn Write, name: &str) -> fmt::Result {
    for c in name.chars() {
        match c {
            '\u{3a9}' => out.write_str("OHM")?,
            '\u{3bc}' => out.write_char('u')?,
            _ => out.write_char(c)?,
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
    on_off(out, i.dmm.hold())
}

/// `:DMM:MEAS?` the shown reading (held = the frozen one) in V / A / ohm / F, '%.4e'; 9.91e37
/// without one (overload, no unit, a frame that measures nothing, a chip that sends no frames, or a
/// reading from before the chip measures in the function, input or REL a set asked for).
fn dmm_meas_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    dmm_ready(i)?;
    let shown = i.dmm.shown().filter(|r| !r.overload() && !i.dmm.reading_outdated());
    match shown.and_then(|r| Some((r, r.unit.exp10()?))) {
        Some((r, e)) => {
            let count = if r.negative { -i64::from(r.count) } else { i64::from(r.count) };
            sci(out, count, e - i32::from(r.exp), 4)?;
        }
        None => out.write_str("9.91e37")?,
    }
    Ok(())
}

static DMM_CONF: [Node<Instrument>; 2] = [
    item!("VOLTage", TreeItem::DmmGroup(Group::Volt)),
    item!("CURRent", TreeItem::DmmGroup(Group::Curr)),
];
pub(super) static DMM_NODES: [Node<Instrument>; 6] = [
    node!("CONFigure", Some(dmm_conf_s), Some(dmm_conf_q), &DMM_CONF),
    node!("REL", Some(dmm_rel_s), Some(dmm_rel_q)),
    node!("RANGe", Some(dmm_range_s), Some(dmm_range_q)),
    node!("AUTo", Some(dmm_auto_s), Some(dmm_auto_q)),
    node!("MEAS", None, Some(dmm_meas_q)),
    node!("HOLD", Some(dmm_hold_s), Some(dmm_hold_q)),
];
