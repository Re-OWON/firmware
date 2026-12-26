//! Scope nodes: channels, horizontal, acquire, segments, trigger, measurement, system and display.

use super::{
    ACQ_LPASS, ACQ_TYPE, AUTO_DIM, BACKLIGHT, CH_SRC, COUPLING, DEPMEM, Instrument, MENU_TIME,
    MODEL, MODES, Mode, Need, OFF_ON, ON_OFF, Op, PROBE, Remote, SHUTDOWN, SWEEP, Status,
    Suspended, TRIG_COUPLING, TreeItem, eng3, fixed, nearest, positive, sci,
};
use crate::controls::put_h_pos;
use crate::readout_view::source_update;
use core::fmt::{self, Write};
use scope_core::acq::{Sweep, TIMEBASES, tb_ns};
use scope_core::decode::job::window_part_of;
use scope_core::fe::{POS_SPAN, PX_PER_DIV, RANGE_MAX, RANGE_MIN, vdiv_uv};
use scope_core::measure::{self, Kind, Source, Value};
use scope_core::setup::Setup;
use scope_core::user;
use scpi::{Call, Dec, Error, Node, Response, Scale, Stop, system_error_next};
use ui::menu::{SETTINGS, Setting};

// ---- channels ----

/// V or A: what the channel's probe measures.
#[inline(never)]
pub(super) fn probe_unit_query(
    c: usize,
    i: &mut Remote,
    call: &mut Call,
    out: &mut Response,
) -> Result<(), Error> {
    call.params.done()?;
    out.write_str(if probe_is_amp(i, c) { "A" } else { "V" })?;
    Ok(())
}

fn probe_is_amp(i: &Remote, c: usize) -> bool {
    i.menu()[[Setting::Ch1Probe, Setting::Ch2Probe][c & 1] as usize] >= user::PROBE_AMP_FIRST
}

/// The unit suffix of a value at the probe tip of channel `c`: A on a current probe, else V.
fn tip_unit(i: &Remote, c: usize) -> &'static str {
    if probe_is_amp(i, c) { "A" } else { "V" }
}

/// V = a voltage probe (1X when the channel had a current probe), A = a current probe (1 V/A when
/// it had a voltage probe); the scale is the PROBe option.
#[inline(never)]
pub(super) fn probe_unit_set(c: usize, i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let amp = call.params.choice(&["V", "A"])? == 1;
    call.params.done()?;
    if amp != probe_is_amp(i, c) {
        i.set_menu(
            [Setting::Ch1Probe, Setting::Ch2Probe][c & 1],
            if amp { user::PROBE_FACTOR.len() as u8 - 1 } else { 0 },
        )?;
    }
    Ok(())
}

#[inline(never)]
pub(super) fn scale_query(
    c: usize,
    i: &mut Remote,
    call: &mut Call,
    out: &mut Response,
) -> Result<(), Error> {
    call.params.done()?;
    sci(out, i.tip_vdiv_uv(c) as i64, -6, 0)?;
    Ok(())
}

#[inline(never)]
pub(super) fn scale_set(c: usize, i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let volts = positive(call.params.scaled(&[tip_unit(i, c)])?)?;
    call.params.done()?;
    let probe = u64::from(i.probe(c).factor());
    let r = nearest(
        volts,
        -6,
        (RANGE_MIN as usize..=RANGE_MAX as usize).map(|r| (r, u64::from(vdiv_uv(r as u8)) * probe)),
    );
    i.edit_user(|u| u.ch[c].range = r as u8)
}

#[inline(never)]
pub(super) fn offset_query(
    c: usize,
    i: &mut Remote,
    call: &mut Call,
    out: &mut Response,
) -> Result<(), Error> {
    call.params.done()?;
    fixed(out, i64::from(i.user().ch[c].pos), i64::from(PX_PER_DIV), 2)?;
    Ok(())
}

/// Divisions; clamped to the position span as the arrows are.
#[inline(never)]
pub(super) fn offset_set(c: usize, i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let div = call.params.number_unit("DIV")?;
    call.params.done()?;
    let px = Scale { num: PX_PER_DIV as u64, ..Scale::ONE };
    i.edit_user(|u| u.ch[c].pos = div.ratio(px, POS_SPAN as u64) as i32)
}

static PROBE_CHILDREN: [[Node<Instrument>; 1]; 2] =
    [[item!("UNIT", TreeItem::ProbeUnit(0))], [item!("UNIT", TreeItem::ProbeUnit(1))]];

pub(super) static CH1: [Node<Instrument>; 6] = [
    menu_flag!("DISPlay", Ch1Switch, ON_OFF),
    menu_node!("COUPling", Ch1Coupling, COUPLING),
    menu_flag!("BANDwidth", Ch1Bandwidth, OFF_ON),
    menu_node!("PROBe", Ch1Probe, PROBE, &PROBE_CHILDREN[0]),
    item!("SCALe", TreeItem::Scale(0)),
    item!("OFFSet", TreeItem::Offset(0)),
];
pub(super) static CH2: [Node<Instrument>; 6] = [
    menu_flag!("DISPlay", Ch2Switch, ON_OFF),
    menu_node!("COUPling", Ch2Coupling, COUPLING),
    menu_flag!("BANDwidth", Ch2Bandwidth, OFF_ON),
    menu_node!("PROBe", Ch2Probe, PROBE, &PROBE_CHILDREN[1]),
    item!("SCALe", TreeItem::Scale(1)),
    item!("OFFSet", TreeItem::Offset(1)),
];

// ---- horizontal / acquire ----

fn hor_scale_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    sci(out, tb_ns(i.user().tb as usize) as i64, -9, 0)?;
    Ok(())
}

fn hor_scale_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let s = positive(call.params.scaled(&["S"])?)?;
    call.params.done()?;
    i.edit_user(|u| u.tb = nearest(s, -9, (0..TIMEBASES).map(|t| (t, tb_ns(t)))) as u8)
}

fn tb_ps(i: &Remote) -> i64 {
    tb_ns(i.user().tb as usize) as i64 * 1000
}

fn hor_offset_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    fixed(out, i.user().h_pos_ps, tb_ps(i), 2)?;
    Ok(())
}

/// Divisions; on a whole sample and clamped to the record as the arrows are.
fn hor_offset_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let div = call.params.number_unit("DIV")?;
    call.params.done()?;
    let ps = div.ratio(Scale { num: tb_ps(i) as u64, ..Scale::ONE }, i64::MAX as u64);
    i.edit_user(|u| put_h_pos(u, ps, 0))
}

pub(super) static HORIZONTAL: [Node<Instrument>; 5] = [
    node!("SCALe", Some(hor_scale_s), Some(hor_scale_q)),
    node!("OFFSet", Some(hor_offset_s), Some(hor_offset_q)),
    menu_flag!("COUNter", Counter, OFF_ON),
    menu_node!("REFResh", Refresh, &["HIGH", "LOW"]),
    menu_flag!("XY", XyMode, OFF_ON),
];

// ---- segmented memory ----

/// The user choices of `:ACQuire:SEGMents`, index = `SegLp::segments` (log2 of the count).
const SEGMENTS: &[&str] = &["OFF", "2", "4", "8", "16"];

/// `:ACQuire:SEGMents` = the user's choice (runtime only, not in the saved settings); the record's count follows the
/// rule (`AcqDerived::segments`: the depth and format cap it, deep and roll records ignore it).
fn seg_choice_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    out.write_str(SEGMENTS[(i.user().seg_lp.segments() as usize).min(SEGMENTS.len() - 1)])?;
    Ok(())
}

fn seg_choice_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let choice = call.params.choice(SEGMENTS)?;
    call.params.done()?;
    i.edit_user(|u| u.seg_lp.set_segments(choice as u8))
}

/// `:ACQuire:SEGMents:COUNt?` = the finished segments of the sequence (0 when the record is not segmented).
fn seg_count_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    write!(out, "{}", u32::from(i.facts().seg.count))?;
    Ok(())
}

/// `:ACQuire:SEGMents:INDex?` = the shown segment (0-based): the one this message selected, else the selected one
/// while held, else the newest finished.
fn seg_index_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    let index = match i.pending.last(Op::Segment(0)) {
        Some(Op::Segment(k)) => k,
        _ => i.facts().seg.index,
    };
    write!(out, "{}", u32::from(index))?;
    Ok(())
}

/// `:ACQuire:SEGMents:INDex k` (0-based) shows segment k of the held sequence (spans, measure, FFT, decode, CSV and
/// CHn? follow it). -221 unless the segmented record is held (stopped or finished) with a finished segment, -222 for
/// k outside 0..COUNt-1 (nothing is written either way).
fn seg_index_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let k = call.params.integer()?;
    call.params.done()?;
    if !i.stopped() || i.facts().seg.count == 0 {
        return Err(Error::SETTINGS_CONFLICT);
    }
    if k < 0 || k >= i32::from(i.facts().seg.count) {
        return Err(Error::DATA_OUT_OF_RANGE);
    }
    i.push(Op::Segment(k as u8))
}

/// `:ACQuire:SEGMents:TIME?` = the shown segment's trigger time after segment 0's, in seconds (8 ns steps, segment 0 =
/// 0). -221 while the sequence is not held or has no finished segment, and while this message's `INDex` set is
/// pending (the time of the new segment is known only after the fw applied it).
fn seg_time_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    if !i.stopped() || i.facts().seg.count == 0 || i.pending.last(Op::Segment(0)).is_some() {
        return Err(Error::SETTINGS_CONFLICT);
    }
    sci(
        out,
        (i.facts().seg.time_clocks as i64)
            .saturating_mul(scope_core::acq::TRIG_CLOCK_NS as i64 * 1000),
        -12,
        9,
    )?;
    Ok(())
}

static SEGMENT_CHILDREN: [Node<Instrument>; 3] = [
    node!("COUNt", None, Some(seg_count_q)),
    node!("INDex", Some(seg_index_s), Some(seg_index_q)),
    node!("TIME", None, Some(seg_time_q)),
];

pub(super) static ACQUIRE: [Node<Instrument>; 4] = [
    menu_node!("MODe", Acquisition, ACQ_TYPE),
    menu_node!("LPASs", AcqLowPass, ACQ_LPASS),
    menu_node!("DEPMem", RecordLength, DEPMEM),
    node!("SEGMents", Some(seg_choice_s), Some(seg_choice_q), &SEGMENT_CHILDREN),
];

// ---- trigger ----

pub(super) fn status_word(s: Status) -> &'static str {
    match s {
        Status::Auto => "AUTO",
        Status::Ready => "READy",
        Status::Trig => "TRIG",
        Status::Scan => "SCAN",
        Status::Stop => "STOP",
    }
}

fn trig_status_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    out.write_str(status_word(i.facts().status))?;
    Ok(())
}

/// The level of `setup` above its source's GND marker (DC) or running mean (AC) at the probe tip.
pub(super) fn level_text(i: &Remote, setup: &Setup, out: &mut dyn Write) -> fmt::Result {
    let c = setup.trig_channel().index();
    let uv = i.tip_vdiv_uv_of(setup, c) as i64;
    // px x uV/div / PX_PER_DIV = px x uV x (100 / PX_PER_DIV) x 10^-2 (PX_PER_DIV divides 100).
    const PER_PX: i64 = 100 / PX_PER_DIV as i64;
    const _: () = assert!(100 % PX_PER_DIV as i64 == 0);
    eng3(out, i64::from(setup.trig_level_px) * uv * PER_PX, -8, tip_unit(i, c))
}

fn level_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    level_text(i, i.user(), out)?;
    Ok(())
}

/// Volts at the probe tip -> pixels (nearest); clamped to the level span as the arrows are.
fn level_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let volts = call.params.scaled(&[tip_unit(i, i.user().trig_channel().index())])?;
    call.params.done()?;
    let uv = i.tip_vdiv_uv(i.user().trig_channel().index());
    let px = Scale { num: PX_PER_DIV as u64, pow10: 6, den: uv };
    i.edit_user(|u| u.trig_level_px = volts.ratio(px, 1_000_000) as i32)
}

fn sweep_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    i.menu_query(Setting::TriggerMode, SWEEP, call, out)
}

/// The sweep of the Trigger menu, the arm command: another sweep than the one before it starts a
/// held record anew, SINGle always.
fn sweep_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let (held, was) = (i.stopped(), i.user().sweep);
    i.menu_set(Setting::TriggerMode, SWEEP, None, call)?;
    // The new Setup starts it. Where it does not (one Setup is applied for all sweeps of the
    // message: back to the held one, or behind a STOP), a RUN does.
    let now = i.user().sweep;
    if i.stopped() && (!held || now != was || now == Sweep::Single) {
        i.push(Op::RunStop(false))?;
    }
    Ok(())
}

/// `TrigKind` order.
pub(super) const TRIG_TYPE: &[&str] =
    &["EDGE", "PULSe", "TIMeout", "RUNT", "SLOPe", "WINDow", "SERial"];

/// The top of `:TRIGger:SERial:DATA` of the decode protocol (`serial_data_top`).
#[cfg_attr(target_os = "none", optimize(size))] // cold: runs per key press, SCPI message or settings load, never per pass
fn serial_data_top(i: &Remote) -> i32 {
    let ext = i.menu()[Setting::TriggerIdExt as usize] == 1;
    user::serial_data_top(i.decode_opts(), ext) as i32
}

/// The nibbles of the ID / value, lowest first: Digit 0 .. 2, then Digit 3 .. 7 (bit 28).
const SERIAL_NIBBLES: [Setting; 8] = {
    use Setting::*;
    [
        TriggerDigit0,
        TriggerDigit1,
        TriggerDigit2,
        TriggerDigit3,
        TriggerDigit4,
        TriggerDigit5,
        TriggerDigit6,
        TriggerDigit7,
    ]
};

/// The ID / value of the menu, up to Digit 7 (bit 28).
fn serial_data(values: &[u8; SETTINGS]) -> u32 {
    SERIAL_NIBBLES.iter().rev().fold(0, |acc, s| acc << 4 | u32::from(values[*s as usize] & 15))
}

#[cfg_attr(target_os = "none", optimize(size))] // cold: runs per key press, SCPI message or settings load, never per pass
fn serial_data_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    write!(out, "{}", serial_data(i.menu()) as i32 & serial_data_top(i))?;
    Ok(())
}

/// `:TRIGger:SERial:DATA <n>`: the value the serial trigger matches (UART byte / SPI word 0..255, I2C 7-bit address
/// 0..127, LIN ID 0..63, CAN ID 0..2047, or 0..0x1FFFFFFF with `:EXTended ON`); set whatever the Mode is, used in
/// Mode Serial. Digits 3..7 take the bits above the three nibbles (zero outside CAN Ext).
#[cfg_attr(target_os = "none", optimize(size))] // cold: runs per key press, SCPI message or settings load, never per pass
fn serial_data_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let n = call.params.integer()?;
    call.params.done()?;
    if !(0..=serial_data_top(i)).contains(&n) {
        return Err(Error::DATA_OUT_OF_RANGE);
    }
    let mut items = SERIAL_NIBBLES.map(|s| (s, 0));
    for (k, item) in items.iter_mut().enumerate() {
        item.1 = (n >> (4 * k) & 15) as u8;
    }
    i.set_menu_many(items)
}

#[cfg_attr(target_os = "none", optimize(size))] // cold: runs per key press, SCPI message or settings load, never per pass
fn serial_data2_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    let v = i.menu();
    write!(
        out,
        "{}",
        (v[Setting::TriggerByteHi as usize] & 15) << 4 | (v[Setting::TriggerByteLo as usize] & 15)
    )?;
    Ok(())
}

/// `:TRIGger:SERial:DATA2 <0..255>`: the second value (the data byte of CAN / UART / I2C; used with `DATA2:STATe ON`).
#[cfg_attr(target_os = "none", optimize(size))] // cold: runs per key press, SCPI message or settings load, never per pass
fn serial_data2_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let n = call.params.integer()?;
    call.params.done()?;
    if !(0..=255).contains(&n) {
        return Err(Error::DATA_OUT_OF_RANGE);
    }
    i.set_menu(Setting::TriggerByteHi, (n >> 4) as u8)?;
    i.set_menu(Setting::TriggerByteLo, (n & 15) as u8)
}
static DATA2_CHILDREN: [Node<Instrument>; 1] = [menu_flag!("STATe", TriggerDataOn, OFF_ON)];
static SERIAL_CHILDREN: [Node<Instrument>; 4] = [
    node!("DATA", Some(serial_data_s), Some(serial_data_q)),
    menu_flag!("EXTended", TriggerIdExt, OFF_ON),
    node!("DATA2", Some(serial_data2_s), Some(serial_data2_q), &DATA2_CHILDREN),
    menu_node!("RW", TriggerRw, SERIAL_RW),
];
const SERIAL_RW: &[&str] = &["EITHer", "WRITe", "READ"];

pub(super) const SLOPE: &[&str] = &["RISe", "FALL"];
static EDGE_CHILDREN: [Node<Instrument>; 2] =
    [node!("LEVel", Some(level_s), Some(level_q)), menu_node!("SOURce", TriggerSource, CH_SRC)];
static SINGLE: [Node<Instrument>; 1] = [menu_node!("EDGe", TriggerSlope, SLOPE, &EDGE_CHILDREN)];
pub(super) static TRIGGER: [Node<Instrument>; 8] = [
    node!("STATus", None, Some(trig_status_q)),
    menu_node!("EDGe", TriggerSlope, SLOPE, &EDGE_CHILDREN),
    branch!("SINGle", &SINGLE),
    menu_node!("COUPling", TriggerCoupling, TRIG_COUPLING),
    node!("SWEep", Some(sweep_s), Some(sweep_q)),
    menu_node!("SOURce", TriggerSource, CH_SRC),
    menu_node!("TYPE", TriggerType, TRIG_TYPE),
    branch!("SERial", &SERIAL_CHILDREN),
];

// ---- measurement ----

/// `:MEASurement:CHn:<item>?` and `:MEASurement:MATH:<level item>?` (the applied Math choice in its
/// unit; no value unless the Measure Source is Math).
#[inline(never)]
pub(super) fn meas_query(
    source: Source,
    kind: Kind,
    i: &mut Remote,
    call: &mut Call,
    out: &mut Response,
) -> Result<(), Error> {
    call.params.done()?;
    // Gain / Phase / Delay: CH2 against CH1 whatever the channel node (readout_view: the same pair_value)
    let setup = i.meas_setup();
    i.pair_asked |= kind.is_pair();
    let v = i.meas().and_then(|m| match source {
        _ if kind.is_pair() => measure::pair_value(m, &setup, [0, 1].map(|c| i.probe(c)), kind),
        Source::Channel(ch) => measure::value(m[ch.index()].as_ref()?, &setup, ch, kind),
        Source::Math => {
            let s = i.app().settings();
            let u = source_update(source, s, &setup, m, i.facts().math)?;
            measure::math_value(&u, &setup, s.math_unit(&setup)?, kind)
        }
    });
    let factor = match source {
        Source::Channel(ch) => i.probe(ch.index()).factor(),
        Source::Math => 1, // at the probe tip already
    };
    match v {
        Some(Value::Uv(uv)) => sci(out, uv.saturating_mul(factor.into()), -6, 4)?,
        Some(Value::Ps(ps)) => sci(out, ps.min(i64::MAX as u64) as i64, -12, 4)?,
        Some(Value::MilliHz(mhz)) => sci(out, mhz.min(i64::MAX as u64) as i64, -3, 4)?,
        Some(Value::Product(n)) => sci(out, n, -9, 4)?,
        Some(Value::MilliDb(m) | Value::MilliDeg(m)) => sci(out, m, -3, 4)?,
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
static MEAS_MATH: [Node<Instrument>; 6] = [
    item!("MAX", TreeItem::Measure(Source::Math, Kind::Max)),
    item!("MIN", TreeItem::Measure(Source::Math, Kind::Min)),
    item!("PKPK", TreeItem::Measure(Source::Math, Kind::PkPk)),
    item!("VAMP", TreeItem::Measure(Source::Math, Kind::Amp)),
    item!("AVERage", TreeItem::Measure(Source::Math, Kind::Mean)),
    item!("RMS", TreeItem::Measure(Source::Math, Kind::Rms)),
];
pub(super) static MEASUREMENT: [Node<Instrument>; 4] = [
    menu_flag!("DISPlay", MeasureOn, OFF_ON),
    branch!("CH1", &MEAS_CH1),
    branch!("CH2", &MEAS_CH2),
    branch!("MATH", &MEAS_MATH),
];

// ---- system ----

pub(super) fn mode_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    out.write_str(MODES[i.mode() as usize])?;
    Ok(())
}

pub(super) fn mode_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let m = [Mode::Osc, Mode::Dmm, Mode::Gen][call.params.choice(MODES)?];
    call.params.done()?;
    if m != i.mode() {
        i.push(Op::Mode(m))?;
    }
    Ok(())
}

pub(super) fn model_q(_: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    out.write_str(MODEL)?;
    Ok(())
}

pub(super) fn running_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    out.write_str(if i.stopped() { "STOP" } else { "RUN" })?;
    Ok(())
}

/// Selfcorrec needs a running acquisition (-241) and scope mode (-221; the self-cal menu exists only there);
/// AUToseton (`autoset_s`) needs scope mode only: with no acquisition it tries the start again like RUN. A running
/// self-cal ends like on a key (fw apply_ops).
fn scope_action_allowed(i: &Remote, scope_mode_only: bool) -> Result<(), Error> {
    if !i.acquisition() {
        return Err(Error::HARDWARE_MISSING);
    }
    if scope_mode_only && i.mode() != Mode::Osc {
        return Err(Error::SETTINGS_CONFLICT);
    }
    Ok(())
}

pub(super) fn running_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let stop = call.params.choice(&["RUN", "STOP"])? == 1;
    call.params.done()?;
    if stop {
        scope_action_allowed(i, false)?;
    }
    // RUN after a refused start tries it again: the apply answers -241 when it is refused again.
    if stop != i.stopped() || !i.acquisition() {
        i.push(Op::RunStop(stop))?;
    }
    Ok(())
}

pub(super) fn autoset_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    call.params.done()?;
    if i.mode() != Mode::Osc {
        return Err(Error::SETTINGS_CONFLICT);
    }
    i.push(Op::Autoset)?;
    Ok(())
}

pub(super) fn selfcal_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    call.params.done()?;
    scope_action_allowed(i, true)?;
    i.push(Op::SelfCal)?;
    Ok(())
}

/// Percent in steps of 10 ('60%').
fn brightness_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    write!(out, "{}%", (u32::from(i.menu()[Setting::Brightness as usize]) + 1) * 10)?;
    Ok(())
}

fn brightness_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let pct = call.params.number_unit("%")?;
    call.params.done()?;
    if pct < Dec::int(5) || pct >= Dec::int(105) {
        return Err(Error::DATA_OUT_OF_RANGE);
    }
    i.set_menu(Setting::Brightness, (pct.ratio(Scale::pow10(-1), 100) - 1).clamp(0, 9) as u8)?;
    Ok(())
}

/// `:SYSTem:VERSion?`: the SCPI standard version the tree follows (SCPI-99 21.21).
fn system_version(_: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    write!(out, "1999.0")?;
    Ok(())
}

pub(super) static SHUTDOWN_CHILDREN: [Node<Instrument>; 1] =
    [menu_node!("TIMe", ShutdownTime, SHUTDOWN)];
pub(super) static DISPLAY: [Node<Instrument>; 4] = [
    node!("BRIGhtness", Some(brightness_s), Some(brightness_q)),
    menu_node!("BACKlighttime", BacklightTime, BACKLIGHT),
    menu_node!("MENutime", MenuTime, MENU_TIME),
    menu_node!("AUTOdim", AutoDim, AUTO_DIM),
];
static SYSTEM_ERROR: [Node<Instrument>; 1] =
    [node!("NEXT", None, Some(system_error_next::<Instrument>))];
pub(super) static SYSTEM: [Node<Instrument>; 2] = [
    node!("ERRor", None, Some(system_error_next::<Instrument>), &SYSTEM_ERROR),
    node!("VERSion", None, Some(system_version)),
];

// ---- decode list ----

/// The decode state a list query needs, with this message's sets: stopped and the decode on, else
/// -221 (RUN decodes
/// only the last live window).
fn decode_held(i: &Remote) -> Result<(), Error> {
    if !i.stopped() || !scope_core::decode::menu::is_on(i.decode_opts()) {
        return Err(Error::SETTINGS_CONFLICT);
    }
    Ok(())
}

/// A set of this message makes the held list old: other decode options, another segment, or (list
/// off: the key holds the display window and the rate) a window of the staged setup that is not
/// the shown one.
fn list_outdated(i: &Remote) -> bool {
    let segment = i.pending.last(Op::Segment(0));
    i.decode_opts() != i.app().settings.decode()
        || segment.is_some_and(|s| s != Op::Segment(i.facts().seg.index))
        || (!i.app().settings.decode_list()
            && i.pending_user().zip(i.app().acq_setup().as_ref()).is_some_and(|(staged, shown)| {
                let rec = i.shown_record();
                window_part_of(staged, &rec) != window_part_of(shown, &rec)
            }))
}

/// The held list is of the options, the list key, the record and (list off) the window of now: a
/// set of an earlier message is applied before the job took it, and the job's list is of the
/// options and the window before it until then.
fn list_of_now(i: &Remote) -> bool {
    let rec = i.shown_record();
    let now = i.app().acq_setup().as_ref().map(|s| (s, &rec));
    let set = &i.app().settings;
    i.facts().decode.lists_of(rec.gen, set.decode(), set.decode_list(), now)
}

/// `:DECode:DATA? page` (0..255) = the decode list of the stopped record, entries 64 x page + 1 ..:
/// one export row per entry, `decode::table::csv_entry` (Index, Time(s) from the trigger, Type,
/// Data in the menu's Format, Error; CRLF ended, a row <= 57 B (5 + 21 + 5 + 10 + 10 digits and 6
/// separators), a page <= 3.7 KB: a text reply, never a `#` block). The page the table shows
/// (decode list on: the table's page) or the window's decode (list off: page 0, later pages empty)
/// is answered at once; another list page moves the table to it and suspends the message like a
/// CHn? (`Need::Page`: the fw resumes it once the held record re-decoded; -230 when the fw's
/// deadline passes first). -221 while running or with the decode off, -222 past page 255. -221 also
/// for a held page
/// that a set of this message makes old: the job holds it until its next take run, so the fw's wait
/// for the page would
/// end at once with the old rows.
/// A page larger than the transport's reply buffer (fw USBTMC OUTPUT_SIZE / CDC TxQueue, 1024 B)
/// streams: a row that does not fit (the message's final LF kept free) suspends the query at that
/// row (`Need::Room`), the fw sends the partial reply (USBTMC: transfers without
/// EOM) and resumes the query once it left; -230 when its deadline passes first or the held record
/// has gone.
#[inline(never)]
pub(super) fn decode_data_query(
    i: &mut Remote,
    call: &mut Call,
    out: &mut Response,
) -> Result<(), Stop> {
    let n = call.params.integer()?;
    call.params.done()?;
    let page = u8::try_from(n).map_err(|_| Error::DATA_OUT_OF_RANGE)?;
    let reply = core::mem::take(&mut i.suspended);
    decode_held(i)?;
    if reply == Suspended::Late {
        return Err(Error::DATA_STALE.into());
    }
    let held = i.facts().decode.remote_page(Some(page));
    let Some(p) = held.filter(|_| list_outdated(i) || list_of_now(i)) else {
        if matches!(reply, Suspended::Continue(_)) {
            return Err(Error::DATA_STALE.into());
        }
        let list = i.app().settings.decode_list();
        i.suspended = Suspended::Asked(Need::Page { page, list });
        return Err(Stop::Suspended);
    };
    if list_outdated(i) {
        return Err(Error::SETTINGS_CONFLICT.into());
    }
    let next = match reply {
        Suspended::Continue(Need::Room { row }) => Some(usize::from(row)),
        _ => None,
    };
    let split = i.facts().record_split;
    let trig = i.app().acq_setup().map_or(0, |s| s.record_acq(split).derive().trig_sample);
    let format = scope_core::decode::menu::format(i.app().settings.decode());
    let first = next.unwrap_or(0);
    for (k, e) in p.entries.iter().enumerate().skip(first) {
        let before = out.mark();
        let written = scope_core::decode::table::csv_entry(
            out,
            p.first + k as u16,
            e,
            p.offset,
            format,
            trig,
            p.rate_milli_sps,
        )
        .and_then(|()| out.write_str("\r\n"));
        // the last byte stays free for the final LF; a resumed run writes at least one row (the
        // drained buffer takes it), so every run makes progress
        if (k > first || next.is_none()) && (written.is_err() || out.room() == 0) {
            out.rollback(before);
            i.suspended = Suspended::Asked(Need::Room { row: k as u8 });
            return Err(Stop::Suspended);
        }
        written.map_err(|_| Error::QUERY)?;
    }
    Ok(())
}

/// `:DECode:COUNt?` = the entries of the whole stopped record (the list's count, whichever page shows); with the list
/// off only the shown window is decoded: its entries, at most `MAX_ENTRIES` (64). -230 while the
/// held record is decoding, -221 after a set of this message that makes the list old.
fn decode_count_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    decode_held(i)?;
    if list_outdated(i) {
        return Err(Error::SETTINGS_CONFLICT);
    }
    let held = i.facts().decode.remote_page(None).filter(|_| list_of_now(i));
    let p = held.ok_or(Error::DATA_STALE)?;
    write!(out, "{}", u32::from(p.total))?;
    Ok(())
}

use scope_core::decode::menu::DecodeItem;

/// `:DECode:TYPE` words = the menu's Decode item options (`DecodeItem::Decode`: Off, then `Protocol::DECODE`).
const DECODE_TYPE: &[&str] =
    &["OFF", "UART", "I2C", "SPI", "CAN", "LIN", "DMX", "ONEWire", "NEC", "MODBus"];
/// `:DECode:INPut` words = the menu's Input item options (`DecodeItem::Input`): the channel of a one-lane protocol; I2C / SPI
/// lane order CH1+CH2 (CH1) or CH2+CH1 (CH2).
const DECODE_INPUT: &[&str] = &["CH1", "CH2"];
// `DecodeItem::Decode.get` is 0 (Off) or 1 + the protocol's place in `Protocol::DECODE`,
// `Input.get` one bit: both tables hold every value, so the two index reads below stay in range
// (APP-126).
const _: () = assert!(DECODE_TYPE.len() == 1 + scope_core::decode::menu::Protocol::DECODE.len());

/// The rate list of the protocol's Baud item: the first `DecodeItem::Baud.options_in` of `BAUDS` for UART / LIN / Modbus (16 for
/// UART / Modbus, 8 for LIN: `DecodeItem::put` would clamp a LIN rate beyond them silently), CAN `CAN_RATES`, none for the rest.
fn decode_rates(o: scope_core::decode::menu::DecodeOptions) -> &'static [u32] {
    use scope_core::decode::menu::{BAUDS, CAN_RATES, Protocol as P, protocol};
    match protocol(o) {
        P::Uart | P::Lin | P::Modbus => &BAUDS[..DecodeItem::Baud.options_in(o) as usize],
        P::Can => &CAN_RATES,
        _ => &[],
    }
}

/// `:DECode:TYPE OFF|UART|I2C|SPI|CAN|LIN|DMX|ONEWire|NEC|MODBus`: `DecodeItem::Decode.put` on the options word the menu edits
/// (a protocol switches the decode on, OFF off; the fw reads the word when it draws / decodes).
fn decode_type_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let v = call.params.choice(DECODE_TYPE)?;
    call.params.done()?;
    i.decode_put(DecodeItem::Decode, v)
}
fn decode_type_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    out.write_str(DECODE_TYPE[DecodeItem::Decode.get(i.decode_opts()) as usize])?;
    Ok(())
}

/// `:DECode:INPut CH1|CH2`: `DecodeItem::Input.put`.
fn decode_input_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let v = call.params.choice(DECODE_INPUT)?;
    call.params.done()?;
    i.decode_put(DecodeItem::Input, v)
}
fn decode_input_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    out.write_str(DECODE_INPUT[DecodeItem::Input.get(i.decode_opts()) as usize])?;
    Ok(())
}

/// `:DECode:BAUD <n>`: the rate of the protocol's menu list by value, a `DecodeItem::Baud.put` of its index; -222 for a rate
/// not in the list (also a protocol without a rate item).
fn decode_baud_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let n = call.params.integer()?;
    call.params.done()?;
    let k = decode_rates(i.decode_opts())
        .iter()
        .position(|&b| b as i32 == n)
        .ok_or(Error::DATA_OUT_OF_RANGE)?;
    i.decode_put(DecodeItem::Baud, k)
}
/// `:DECode:BAUD?` = the rate the protocol's Baud item shows (0: the protocol has none).
fn decode_baud_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    let o = i.decode_opts();
    write!(out, "{}", decode_rates(o).get(DecodeItem::Baud.get(o) as usize).copied().unwrap_or(0))?;
    Ok(())
}

pub(super) static DECODE: [Node<Instrument>; 5] = [
    item!("DATA", TreeItem::DecodeData),
    node!("COUNt", None, Some(decode_count_q)),
    node!("TYPE", Some(decode_type_s), Some(decode_type_q)),
    node!("BAUD", Some(decode_baud_s), Some(decode_baud_q)),
    node!("INPut", Some(decode_input_s), Some(decode_input_q)),
];
