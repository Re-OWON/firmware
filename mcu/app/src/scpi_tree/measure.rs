//! Measurement nodes: the values of `:MEASurement:CHn` and `:MEASurement:MATH`, and the types the
//! screen shows.

use super::{Instrument, OFF_ON, Remote, TreeItem, sci, word};
use crate::readout_view::{math_value, source_update};
use core::fmt::Write;
use scope_core::channel::ChannelId;
use scope_core::measure::{self, Kind, Source, Value};
use scope_core::user::SHOWN_MAX;
use scpi::{Call, Error, Node, Response};
use ui::menu::Setting;

/// `:MEASurement:CHn:<item>?` and `:MEASurement:MATH:<item>?` (the applied Math choice, levels in
/// its unit; no value unless the Measure Source is Math). A Rise or Fall `below_edge_limit` answers
/// the limit.
#[inline(never)]
pub(super) fn meas_query(
    source: Source,
    kind: Kind,
    i: &mut Remote,
    call: &mut Call,
    out: &mut Response,
) -> Result<(), Error> {
    call.params.done()?;
    // Gain / Phase / Delay: CH2 against CH1 whatever the channel node (readout_view: the same
    // pair_value)
    let setup = i.meas_setup();
    i.pair_asked |= kind.is_pair();
    let v = i.meas().and_then(|m| match source {
        _ if kind.is_pair() => {
            measure::pair_value(m, &setup, ChannelId::each(|c| i.probe(c)), kind)
        }
        Source::Channel(ch) => measure::value(m[ch.index()].as_ref()?, &setup, ch, kind),
        Source::Math => {
            let s = i.app().settings();
            let math = i.facts().math;
            let u = source_update(source, s, &setup, m, math)?;
            math_value(kind, s, &setup, math?.power.as_ref(), &u)
        }
    });
    let factor = match source {
        Source::Channel(ch) => i.probe(ch).factor(),
        Source::Math => 1, // at the probe tip already
    };
    let limit_ps = measure::edge_limit_ps(&setup);
    match v {
        Some(v) if measure::below_edge_limit(kind, v, limit_ps) => {
            sci(out, limit_ps as i64, -12, 4)?;
        }
        Some(Value::Uv(uv)) => sci(out, scope_core::num::cold::mul_sat(uv, factor.into()), -6, 4)?,
        Some(Value::Ps(ps)) => sci(out, ps.min(i64::MAX as u64) as i64, -12, 4)?,
        Some(Value::MilliHz(mhz)) => sci(out, mhz.min(i64::MAX as u64) as i64, -3, 4)?,
        Some(Value::Product(n) | Value::NanoVa(n)) => sci(out, n, -9, 4)?,
        Some(Value::MilliDb(m) | Value::MilliDeg(m) | Value::PowerFactor(m)) => sci(out, m, -3, 4)?,
        Some(Value::SignedPs(ps)) => sci(out, ps, -12, 4)?,
        Some(Value::Permille(p)) => sci(out, p, -1, 4)?, // percent
        None => out.write_str("9.91e37")?,
    }
    Ok(())
}

/// The words of the measurement types, in `Kind::ALL` order.
const TYPE_WORDS: [&str; Kind::COUNT] = [
    "FREQuency",
    "PERiod",
    "VAMP",
    "MIN",
    "MAX",
    "PKPK",
    "AVERage",
    "RMS",
    "RTime",
    "FTime",
    "PWIDth",
    "NWIDth",
    "GAIN",
    "PHASe",
    "DELay",
    "PDUTy",
    "APParent",
    "PFACtor",
];
const TYPE_LIST: &str = word_list!(&TYPE_WORDS);
/// The `:MEASurement:ITEMs` word of an empty list.
const NO_TYPE: &str = "NONE";
/// `:MEASurement:SOURce` (menu Source options).
const MEASURE_SOURCE: &str = "CH1 CH2 MATH";

/// `:MEASurement:ITEMs <type>{,<type>}|NONE`: the types on the screen, at most `SHOWN_MAX`
/// different ones (-108).
pub(super) fn items_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let first = call.params;
    if call.params.choice(NO_TYPE).is_ok() {
        call.params.done()?;
        return i.choose_measures(0);
    }
    call.params = first;
    let mut types = 0u32;
    loop {
        types |= 1 << call.params.choice(TYPE_LIST)?;
        if types.count_ones() > SHOWN_MAX {
            return Err(Error::PARAMETER_NOT_ALLOWED);
        }
        if call.params.done().is_ok() {
            return i.choose_measures(types);
        }
    }
}

pub(super) fn items_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    let types = i.settings().measures();
    if types == 0 {
        out.write_str(NO_TYPE)?;
    }
    for (n, (k, _)) in measure::chosen(types).enumerate() {
        if n > 0 {
            out.write_str(",")?;
        }
        out.write_str(word(TYPE_LIST, k))?;
    }
    Ok(())
}

/// The nodes of one source: the kinds of every source and the ones named in the call.
macro_rules! meas_nodes {
    (@ $source:expr, $($kind:ident)*) => {
        [$(item!(TYPE_WORDS[Kind::$kind.index()], TreeItem::Measure($source, Kind::$kind))),*]
    };
    ($source:expr, $($own:ident)*) => {
        meas_nodes!(
            @ $source,
            Max Min PkPk Amp Mean Period Freq Rise Fall PosWidth NegWidth Rms Duty $($own)*
        )
    };
}
static MEAS_CH1: [Node<Instrument>; 16] = meas_nodes!(Source::CH1, Gain Phase Delay);
static MEAS_CH2: [Node<Instrument>; 16] = meas_nodes!(Source::CH2, Gain Phase Delay);
static MEAS_MATH: [Node<Instrument>; 15] = meas_nodes!(Source::Math, Apparent PowerFactor);
pub(super) static MEASUREMENT: [Node<Instrument>; 6] = [
    menu_flag!("DISPlay", MeasureOn, OFF_ON),
    menu_node!("SOURce", MeasureSource, MEASURE_SOURCE),
    node!("ITEMs", Some(items_s), Some(items_q)),
    branch!("CH1", &MEAS_CH1),
    branch!("CH2", &MEAS_CH2),
    branch!("MATH", &MEAS_MATH),
];
