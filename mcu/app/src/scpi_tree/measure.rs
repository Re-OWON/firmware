//! Measurement nodes: `:MEASurement:CHn` and `:MEASurement:MATH` items and their queries.

use super::{Instrument, OFF_ON, Remote, TreeItem, sci};
use crate::readout_view::{math_value, source_update};
use core::fmt::Write;
use scope_core::channel::ChannelId;
use scope_core::measure::{self, Kind, Source, Value};
use scpi::{Call, Error, Node, Response};
use ui::menu::Setting;

/// `:MEASurement:CHn:<item>?` and `:MEASurement:MATH:<level or power item>?` (the applied Math
/// choice in its unit; no value unless the Measure Source is Math).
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
    match v {
        Some(Value::Uv(uv)) => sci(out, uv.saturating_mul(factor.into()), -6, 4)?,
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

macro_rules! meas_nodes {
    ($c:expr) => {
        [
            item!("MAX", TreeItem::Measure($c, Kind::Max)),
            item!("MIN", TreeItem::Measure($c, Kind::Min)),
            item!("PKPK", TreeItem::Measure($c, Kind::PkPk)),
            item!("VAMP", TreeItem::Measure($c, Kind::Amp)),
            item!("AVERage", TreeItem::Measure($c, Kind::Mean)),
            item!("PERiod", TreeItem::Measure($c, Kind::Period)),
            item!("FREQuency", TreeItem::Measure($c, Kind::Freq)),
            item!("RTime", TreeItem::Measure($c, Kind::Rise)),
            item!("FTime", TreeItem::Measure($c, Kind::Fall)),
            item!("PWIDth", TreeItem::Measure($c, Kind::PosWidth)),
            item!("NWIDth", TreeItem::Measure($c, Kind::NegWidth)),
            item!("RMS", TreeItem::Measure($c, Kind::Rms)),
            item!("GAIN", TreeItem::Measure($c, Kind::Gain)),
            item!("PHASe", TreeItem::Measure($c, Kind::Phase)),
            item!("DELay", TreeItem::Measure($c, Kind::Delay)),
            item!("PDUTy", TreeItem::Measure($c, Kind::Duty)),
        ]
    };
}
static MEAS_CH1: [Node<Instrument>; 16] = meas_nodes!(Source::CH1);
static MEAS_CH2: [Node<Instrument>; 16] = meas_nodes!(Source::CH2);
static MEAS_MATH: [Node<Instrument>; 8] = [
    item!("MAX", TreeItem::Measure(Source::Math, Kind::Max)),
    item!("MIN", TreeItem::Measure(Source::Math, Kind::Min)),
    item!("PKPK", TreeItem::Measure(Source::Math, Kind::PkPk)),
    item!("VAMP", TreeItem::Measure(Source::Math, Kind::Amp)),
    item!("AVERage", TreeItem::Measure(Source::Math, Kind::Mean)),
    item!("RMS", TreeItem::Measure(Source::Math, Kind::Rms)),
    item!("APParent", TreeItem::Measure(Source::Math, Kind::Apparent)),
    item!("PFACtor", TreeItem::Measure(Source::Math, Kind::PowerFactor)),
];
pub(super) static MEASUREMENT: [Node<Instrument>; 4] = [
    menu_flag!("DISPlay", MeasureOn, OFF_ON),
    branch!("CH1", &MEAS_CH1),
    branch!("CH2", &MEAS_CH2),
    branch!("MATH", &MEAS_MATH),
];
