//! Scope nodes: channels, horizontal, acquire, segments, trigger, measurement, system and display.

use super::{
    ACQ_LPASS, ACQ_TYPE, AUTO_DIM, BACKLIGHT, CH_SRC, COUPLING, DEPMEM, DecodeReply, Instrument,
    MENU_TIME, MODEL, MODES, Mode, Need, OFF_ON, ON_OFF, Op, PROBE, Remote, SHUTDOWN, SWEEP,
    Status, TRIG_COUPLING, eng3, fixed, nearest, positive, sci,
};
use core::cmp::Ordering;
use core::fmt::{self, Write};
use fpgamap::acq::{TIMEBASES, tb_ns};
use fpgamap::fe::{POS_SPAN, PX_PER_DIV, RANGE_MAX, RANGE_MIN, vdiv_uv};
use fpgamap::measure::{self, Value};
use fpgamap::user;
use scpi::{Call, Dec, Error, Node, Response, system_error_next};
use ui::menu::{SETTINGS, Setting};

// ---- channels ----

/// The PROBe:UNIT nodes are thin stubs over one body each (shared body in flash, the instances only pass C).
fn probe_unit_q<const C: usize>(
    i: &mut Remote,
    call: &mut Call,
    out: &mut Response,
) -> Result<(), Error> {
    probe_unit_query(C, i, call, out)
}

#[inline(never)]
fn probe_unit_query(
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

/// V = a voltage probe (1X when the channel had a current probe), A = a current probe (1 V/A when it had a voltage probe);
/// the scale is the PROBe option.
fn probe_unit_s<const C: usize>(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    probe_unit_set(C, i, call)
}

#[inline(never)]
fn probe_unit_set(c: usize, i: &mut Remote, call: &mut Call) -> Result<(), Error> {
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

/// The four channel nodes below are thin stubs over one body each (shared body in flash, the instances only pass C).
fn scale_q<const C: usize>(
    i: &mut Remote,
    call: &mut Call,
    out: &mut Response,
) -> Result<(), Error> {
    scale_query(C, i, call, out)
}

#[inline(never)]
fn scale_query(c: usize, i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    sci(out, i.tip_vdiv_uv(c) as i64, -6, 0)?;
    Ok(())
}

fn scale_s<const C: usize>(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    scale_set(C, i, call)
}

#[inline(never)]
fn scale_set(c: usize, i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let volts = positive(call.params.scaled(&[tip_unit(i, c)])?)?;
    call.params.done()?;
    let probe = i.probe(c);
    let r = nearest(
        volts,
        -6,
        (RANGE_MIN as usize..=RANGE_MAX as usize).map(|r| (r, u64::from(vdiv_uv(r as u8)) * probe)),
    );
    i.edit_user(|u| u.ch[c].range = r as u8)
}

fn offset_q<const C: usize>(
    i: &mut Remote,
    call: &mut Call,
    out: &mut Response,
) -> Result<(), Error> {
    offset_query(C, i, call, out)
}

#[inline(never)]
fn offset_query(
    c: usize,
    i: &mut Remote,
    call: &mut Call,
    out: &mut Response,
) -> Result<(), Error> {
    call.params.done()?;
    fixed(out, i64::from(i.user().ch[c].pos), i64::from(PX_PER_DIV), 2)?;
    Ok(())
}

fn offset_s<const C: usize>(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    offset_set(C, i, call)
}

/// Divisions; clamped to the position span as the arrows are.
#[inline(never)]
fn offset_set(c: usize, i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let div = call.params.number_unit("DIV")?;
    call.params.done()?;
    i.edit_user(|u| u.ch[c].pos = div.ratio(PX_PER_DIV as u64, 0, 1, POS_SPAN as u64) as i32)
}

static PROBE_CHILDREN: [[Node<Instrument>; 1]; 2] = [
    [node!("UNIT", Some(probe_unit_s::<0>), Some(probe_unit_q::<0>))],
    [node!("UNIT", Some(probe_unit_s::<1>), Some(probe_unit_q::<1>))],
];

pub(super) static CH1: [Node<Instrument>; 6] = [
    menu_flag!("DISPlay", Ch1Switch, ON_OFF),
    menu_node!("COUPling", Ch1Coupling, COUPLING),
    menu_flag!("BANDwidth", Ch1Bandwidth, OFF_ON),
    menu_node!("PROBe", Ch1Probe, PROBE, &PROBE_CHILDREN[0]),
    node!("SCALe", Some(scale_s::<0>), Some(scale_q::<0>)),
    node!("OFFSet", Some(offset_s::<0>), Some(offset_q::<0>)),
];
pub(super) static CH2: [Node<Instrument>; 6] = [
    menu_flag!("DISPlay", Ch2Switch, ON_OFF),
    menu_node!("COUPling", Ch2Coupling, COUPLING),
    menu_flag!("BANDwidth", Ch2Bandwidth, OFF_ON),
    menu_node!("PROBe", Ch2Probe, PROBE, &PROBE_CHILDREN[1]),
    node!("SCALe", Some(scale_s::<1>), Some(scale_q::<1>)),
    node!("OFFSet", Some(offset_s::<1>), Some(offset_q::<1>)),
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

/// Divisions; clamped to the record as the arrows are.
fn hor_offset_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let div = call.params.number_unit("DIV")?;
    call.params.done()?;
    let ps = div.ratio(tb_ps(i) as u64, 0, 1, i64::MAX as u64);
    i.edit_user(|u| u.h_pos_ps = ps)
}

pub(super) static HORIZONTAL: [Node<Instrument>; 5] = [
    node!("SCALe", Some(hor_scale_s), Some(hor_scale_q)),
    node!("OFFSet", Some(hor_offset_s), Some(hor_offset_q)),
    menu_flag!("COUNter", Counter, OFF_ON),
    menu_node!("REFResh", Refresh, &["HIGH", "LOW"]),
    menu_flag!("XY", XyMode, OFF_ON),
];

// ---- segmented memory ----

/// The user choices of `:ACQuire:SEGMents`, index = `Setup::segments` (log2 of the count).
const SEGMENTS: &[&str] = &["OFF", "2", "4", "8", "16"];

/// `:ACQuire:SEGMents` = the user's choice (runtime only, not in the saved settings); the record's count follows the
/// rule (`Acq::segments`: the depth and format cap it, deep and roll records ignore it).
fn seg_choice_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    out.write_str(SEGMENTS[(i.user().segments() as usize).min(SEGMENTS.len() - 1)])?;
    Ok(())
}

fn seg_choice_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let choice = call.params.choice(SEGMENTS)?;
    call.params.done()?;
    i.edit_user(|u| u.set_segments(choice as u8))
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
            .saturating_mul(fpgamap::acq::TRIG_CLOCK_NS as i64 * 1000),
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

/// Level above the source's GND marker (DC) or running mean (AC) at the probe tip.
pub(super) fn level_text(i: &Remote, out: &mut dyn Write) -> fmt::Result {
    let c = i.user().trig_channel();
    let uv = i.tip_vdiv_uv(c) as i64;
    // px x uV/div / PX_PER_DIV = px x uV x (100 / PX_PER_DIV) x 10^-2 (PX_PER_DIV divides 100).
    const PER_PX: i64 = 100 / PX_PER_DIV as i64;
    const _: () = assert!(100 % PX_PER_DIV as i64 == 0);
    eng3(out, i64::from(i.user().trig_level_px) * uv * PER_PX, -8, tip_unit(i, c))
}

fn level_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    level_text(i, out)?;
    Ok(())
}

/// Volts at the probe tip -> pixels (nearest); clamped to the level span as the arrows are.
fn level_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    let volts = call.params.scaled(&[tip_unit(i, i.user().trig_channel())])?;
    call.params.done()?;
    let uv = i.tip_vdiv_uv(i.user().trig_channel());
    i.edit_user(|u| u.trig_level_px = volts.ratio(PX_PER_DIV as u64, 6, uv, 1_000_000) as i32)
}

const TRIG_TYPE: &[&str] = &["EDGE", "PULSe", "TIMeout", "RUNT", "SLOPe", "WINDow", "SERial"];

/// The top of `:TRIGger:SERial:DATA` of the decode protocol: CAN ID 0x7FF (Std) / 0x1FFFFFFF (Ext), LIN ID 63,
/// I2C 7-bit address 127, UART / SPI 255.
#[cfg_attr(target_os = "none", optimize(size))] // cold: runs per key press, SCPI message or settings load, never per pass
fn serial_data_top(i: &Remote) -> i32 {
    use fpgamap::decode_menu::Protocol as P;
    match fpgamap::decode_menu::protocol(i.decode_opts()) {
        P::Can if i.menu()[Setting::TriggerIdExt as usize] == 1 => 0x1FFF_FFFF,
        P::Can => 0x7FF,
        P::Lin => 63,
        P::I2c => 127,
        _ => 255,
    }
}

/// The ID / value of the menu, up to Digit 7 (bit 28): Digit 7 .. 3, then the three nibbles Digit 2 .. 0.
fn serial_data(values: &[u8; SETTINGS]) -> u32 {
    use Setting::*;
    [
        TriggerDigit7,
        TriggerDigit6,
        TriggerDigit5,
        TriggerDigit4,
        TriggerDigit3,
        TriggerDataHi,
        TriggerDataMid,
        TriggerDataLo,
    ]
    .iter()
    .fold(0, |acc, s| acc << 4 | u32::from(values[*s as usize] & 15))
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
    use Setting::*;
    let n = call.params.integer()?;
    call.params.done()?;
    if !(0..=serial_data_top(i)).contains(&n) {
        return Err(Error::DATA_OUT_OF_RANGE);
    }
    for (k, s) in [
        TriggerDataLo,
        TriggerDataMid,
        TriggerDataHi,
        TriggerDigit3,
        TriggerDigit4,
        TriggerDigit5,
        TriggerDigit6,
        TriggerDigit7,
    ]
    .into_iter()
    .enumerate()
    {
        i.set_menu(s, (n >> (4 * k) & 15) as u8)?;
    }
    Ok(())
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
    menu_node!("SWEep", TriggerMode, SWEEP),
    menu_node!("SOURce", TriggerSource, CH_SRC),
    menu_node!("TYPE", TriggerType, TRIG_TYPE),
    branch!("SERial", &SERIAL_CHILDREN),
];

// ---- measurement ----

/// `MEASurement:CH<C+1>:<item>?`, K = `measure::Kind::index` (the table below names the kind).
fn meas_q<const C: usize, const K: usize>(
    i: &mut Remote,
    call: &mut Call,
    out: &mut Response,
) -> Result<(), Error> {
    meas_query(K << 1 | C, i, call, out)
}

/// Shared body of every `meas_q` instance (24 tree nodes: one body in flash, the instances only pass C and K).
#[inline(never)]
fn meas_query(ck: usize, i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    // `ck` = kind index << 1 | channel (one constant per instance)
    let (c, k) = (ck & 1, ck >> 1);
    call.params.done()?;
    let kind = measure::Kind::ALL[k];
    // Gain / Phase / Delay: CH2 against CH1 whatever the channel node (readout_view: the same pair_value)
    let setup = i.meas_setup();
    i.pair_asked |= kind.is_pair();
    let v = match kind.is_pair() {
        true => {
            i.meas().and_then(|m| measure::pair_value(m, &setup, [0, 1].map(|c| i.probe(c)), kind))
        }
        false => {
            i.meas().and_then(|m| m[c].as_ref()).and_then(|u| measure::value(u, &setup, c, kind))
        }
    };
    match v {
        Some(Value::Uv(uv)) => sci(out, uv.saturating_mul(i.probe(c) as i64), -6, 4)?,
        Some(Value::Ps(ps)) => sci(out, ps.min(i64::MAX as u64) as i64, -12, 4)?,
        Some(Value::MilliHz(mhz)) => sci(out, mhz.min(i64::MAX as u64) as i64, -3, 4)?,
        Some(Value::MilliDb(m) | Value::MilliDeg(m)) => sci(out, m, -3, 4)?,
        Some(Value::SignedPs(ps)) => sci(out, ps, -12, 4)?,
        Some(Value::Permille(p)) => sci(out, p, -1, 4)?, // percent
        None => out.write_str("9.9e37")?,
    }
    Ok(())
}

/// The keyword "GAIN" is cut from a 5-byte static: LLVM puts a 4-byte literal into the merged .rodata.cst4, which the linker
/// script places in the fast-flash hot zone (+8 B hot end); a named static of app::scpi_tree goes to the cold block.
static GAIN_KW: [u8; 5] = *b"GAIN\0";
const GAIN: &str = match core::str::from_utf8(GAIN_KW.split_at(4).0) {
    Ok(k) => k,
    Err(_) => "",
};

// GAIN / PHASe / DELay are CH2 against CH1 under either channel node: both tables point at the C = 0 instance.
macro_rules! meas_nodes {
    ($c:expr) => {
        [
            node!("MAX", None, Some(meas_q::<$c, { measure::Kind::Max.index() }>)),
            node!("MIN", None, Some(meas_q::<$c, { measure::Kind::Min.index() }>)),
            node!("PKPK", None, Some(meas_q::<$c, { measure::Kind::PkPk.index() }>)),
            node!("VAMP", None, Some(meas_q::<$c, { measure::Kind::Amp.index() }>)),
            node!("AVERage", None, Some(meas_q::<$c, { measure::Kind::Mean.index() }>)),
            node!("PERiod", None, Some(meas_q::<$c, { measure::Kind::Period.index() }>)),
            node!("FREQuency", None, Some(meas_q::<$c, { measure::Kind::Freq.index() }>)),
            node!("RTime", None, Some(meas_q::<$c, { measure::Kind::Rise.index() }>)),
            node!("FTime", None, Some(meas_q::<$c, { measure::Kind::Fall.index() }>)),
            node!("PWIDth", None, Some(meas_q::<$c, { measure::Kind::PosWidth.index() }>)),
            node!("NWIDth", None, Some(meas_q::<$c, { measure::Kind::NegWidth.index() }>)),
            node!("RMS", None, Some(meas_q::<$c, { measure::Kind::Rms.index() }>)),
            node!(GAIN, None, Some(meas_q::<0, { measure::Kind::Gain.index() }>)),
            node!("PHASe", None, Some(meas_q::<0, { measure::Kind::Phase.index() }>)),
            node!("DELay", None, Some(meas_q::<0, { measure::Kind::Delay.index() }>)),
            node!("PDUTy", None, Some(meas_q::<$c, { measure::Kind::Duty.index() }>)),
        ]
    };
}
static MEAS_CH1: [Node<Instrument>; 16] = meas_nodes!(0);
static MEAS_CH2: [Node<Instrument>; 16] = meas_nodes!(1);
pub(super) static MEASUREMENT: [Node<Instrument>; 3] = [
    menu_flag!("DISPlay", MeasureOn, OFF_ON),
    branch!("CH1", &MEAS_CH1),
    branch!("CH2", &MEAS_CH2),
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

/// The scope-only actions need a running acquisition (-241) and, for AUToseton / Selfcorrec, scope mode (-221;
/// the AUTO key and the self-cal menu exist only there). A running self-cal ends like on a key (fw scpi_apply).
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
    scope_action_allowed(i, false)?;
    if stop != i.stopped() {
        i.push(Op::RunStop(stop))?;
    }
    Ok(())
}

pub(super) fn autoset_s(i: &mut Remote, call: &mut Call) -> Result<(), Error> {
    call.params.done()?;
    scope_action_allowed(i, true)?;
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
    if pct.cmp_value(Dec::int(5)) == Ordering::Less
        || pct.cmp_value(Dec::int(105)) != Ordering::Less
    {
        return Err(Error::DATA_OUT_OF_RANGE);
    }
    i.set_menu(Setting::Brightness, (pct.ratio(1, -1, 1, 100) - 1).clamp(0, 9) as u8)?;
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

/// The decode state a list query needs: stopped and the decode on, else -221 (RUN decodes only the last live window).
fn decode_held(i: &Remote) -> Result<(), Error> {
    if !i.stopped() || !fpgamap::decode_menu::is_on(i.app().settings.decode()) {
        return Err(Error::SETTINGS_CONFLICT);
    }
    Ok(())
}

/// `:DECode:DATA? page` (0..255) = the decode list of the stopped record, entries 64 x page + 1 ..:
/// one export row per entry, `decode_table::csv_row` (Index, Time(s) from the trigger, Type, Data
/// in the menu's Format, Error; CRLF ended, a row <= 57 B (5 + 21 + 5 + 10 + 10 digits and 6
/// separators), a page <= 3.7 KB: a text reply, never a `#` block). The page the table shows
/// (decode list on: the table's page) or the window's decode (list off: page 0, later pages empty)
/// is answered at once; another list page moves the table to it and suspends the message like a
/// CHn? (`Need::Page`: the fw resumes it once the held record re-decoded; -230 when the fw's
/// deadline passes first). -221 while running or with the decode off, -222 past page 255.
/// A page larger than the transport's reply buffer (fw USBTMC OUTPUT_SIZE / CDC TxQueue, 1024 B)
/// streams: a row that does not fit (the message's final LF kept free) suspends the query at that
/// row (`Need::Room`), the fw sends the partial reply (USBTMC: transfers without
/// EOM) and resumes the query once it left; -230 when its deadline passes first or the held record
/// has gone.
fn decode_data_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    let n = call.params.integer()?;
    call.params.done()?;
    let page = u8::try_from(n).map_err(|_| Error::DATA_OUT_OF_RANGE)?;
    let reply = core::mem::take(&mut i.decode_reply);
    decode_held(i)?;
    if reply == DecodeReply::Late {
        return Err(Error::DATA_STALE);
    }
    let Some(p) = i.facts().decode.remote_page(Some(page)) else {
        if matches!(reply, DecodeReply::Continue(_)) {
            return Err(Error::DATA_STALE);
        }
        let list = i.app().settings.decode_list();
        i.decode_reply = DecodeReply::Suspended(Need::Page { page, list });
        return Err(Error::SUSPEND);
    };
    let next = match reply {
        DecodeReply::Continue(Need::Room { row }) => Some(usize::from(row)),
        _ => None,
    };
    let trig = i.app().acq_setup().map_or(0, |s| s.acq().trig_sample());
    let format = fpgamap::decode_menu::format(i.app().settings.decode());
    let first = next.unwrap_or(0);
    for (k, e) in p.entries.iter().enumerate().skip(first) {
        let before = out.mark();
        let written = fpgamap::decode_table::csv_entry(
            out,
            p.first + k as u16,
            e,
            p.offset,
            format,
            trig,
            p.sample_rate,
        );
        // the last byte stays free for the final LF; a resumed run writes at least one row (the
        // drained buffer takes it), so every run makes progress
        if (k > first || next.is_none()) && (written.is_err() || out.room() == 0) {
            out.rollback(before);
            i.decode_reply = DecodeReply::Suspended(Need::Room { row: k as u8 });
            return Err(Error::SUSPEND);
        }
        written.map_err(|_| Error::QUERY)?;
    }
    Ok(())
}

/// `:DECode:COUNt?` = the entries of the whole stopped record (the list's count, whichever page shows); -230 while the
/// held record is decoding.
fn decode_count_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    decode_held(i)?;
    let p = i.facts().decode.remote_page(None).ok_or(Error::DATA_STALE)?;
    write!(out, "{}", u32::from(p.total))?;
    Ok(())
}

use fpgamap::decode_menu::DecodeItem;

/// `:DECode:TYPE` words = the menu's Decode item options (`DecodeItem::Decode`: Off, then `Protocol::DECODE`).
const DECODE_TYPE: &[&str] =
    &["OFF", "UART", "I2C", "SPI", "CAN", "LIN", "DMX", "ONEWire", "NEC", "MODBus"];
/// `:DECode:INPut` words = the menu's Input item options (`DecodeItem::Input`): the channel of a one-lane protocol; I2C / SPI
/// lane order CH1+CH2 (CH1) or CH2+CH1 (CH2).
const DECODE_INPUT: &[&str] = &["CH1", "CH2"];

/// The rate list of the protocol's Baud item: the first `DecodeItem::Baud.options_in` of `BAUDS` for UART / LIN / Modbus (16 for
/// UART / Modbus, 8 for LIN: `DecodeItem::put` would clamp a LIN rate beyond them silently), CAN `CAN_RATES`, none for the rest.
fn decode_rates(o: fpgamap::decode_menu::DecodeOptions) -> &'static [u32] {
    use fpgamap::decode_menu::{BAUDS, CAN_RATES, Protocol as P, protocol};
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
    node!("DATA", None, Some(decode_data_q)),
    node!("COUNt", None, Some(decode_count_q)),
    node!("TYPE", Some(decode_type_s), Some(decode_type_q)),
    node!("BAUD", Some(decode_baud_s), Some(decode_baud_q)),
    node!("INPut", Some(decode_input_s), Some(decode_input_q)),
];
