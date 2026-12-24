//! The pure functions of the stored value bytes: the acquisition choices, the serial and length
//! coercions, the saved form and the choices into a `Setup`.

use super::{
    ACQ_HIRES, ACQ_LP_MAX, MEASURE_SOURCE_MATH, SETTINGS, Setting, UserSettings, decode_of,
    put_decode,
};
use crate::channel::ChannelId;
use crate::decode_menu::{self, DecodeOptions, PackedOptions};
use crate::focus::{MenuChoices, coerce_depth, fft_depth};
use crate::start::Setup;

// The option indices of the items `choices` reads, in the order of each item's option list (the
// 0 / 1 of a two-state item says which option is the one named here).
/// Switch (On, Off): On.
pub(super) const SWITCH_ON: u8 = 0;
/// Bandwidth (Full, 20MHz): 20MHz.
const BANDWIDTH_20MHZ: u8 = 1;
/// Slope (Rising, Falling): Falling.
const SLOPE_FALLING: u8 = 1;
/// Trigger coupling (DC, AC): AC.
pub(super) const COUPLING_AC: u8 = 1;
/// Pulse condition (longer, shorter): shorter.
const CONDITION_SHORTER: u8 = 1;
/// XY mode (Off, On): On.
const XY_ON: u8 = 1;
/// Counter, serial trigger ID Ext and Data (Off, On): On.
pub(super) const OPTION_ON: u8 = 1;
/// HOR "Length" option of 8K.
const LENGTH_8K: u8 = 1;
/// Trigger Mode options (Auto, Normal, Single): the last two.
const MODE_NORMAL: u8 = 1;
const MODE_SINGLE: u8 = 2;
/// Acquisition (Sample, Peak, HiRes, ETS): Peak.
const ACQ_PEAK: u8 = 1;

/// The acquisition choices of the menu values (shared by the key path and the SCPI tree).
// cold: runs per key press, SCPI message or settings load, never per pass
#[cfg_attr(target_os = "none", optimize(size))]
pub fn choices(values: &[u8; SETTINGS]) -> crate::focus::MenuChoices {
    let get = |s: Setting| values[s as usize];
    use crate::acq::{Depth, Slope};
    use Setting as S;
    let coupling = |s| crate::fe::Coupling::from_setting(get(s)).unwrap_or(crate::fe::Coupling::Dc);
    crate::focus::MenuChoices {
        on: [get(S::Ch1Switch) == SWITCH_ON, get(S::Ch2Switch) == SWITCH_ON],
        coupling: [coupling(S::Ch1Coupling), coupling(S::Ch2Coupling)], // Coupling::from_setting
        bw_limit: [
            get(S::Ch1Bandwidth) == BANDWIDTH_20MHZ,
            get(S::Ch2Bandwidth) == BANDWIDTH_20MHZ,
        ],
        // runtime only: UserSettings::choices sets it
        invert: [false; 2],
        depth: match get(S::RecordLength) {
            LENGTH_8K => Depth::K8,
            LENGTH_32K => Depth::K32, // deep record (deep-depth review)
            LENGTH_64K => Depth::K64, // one channel only (deep-depth review; coerce_length)
            _ => Depth::K4,
        },
        trig_source: ChannelId::of(get(S::TriggerSource) & 1 == 1),
        slope: if get(S::TriggerSlope) == SLOPE_FALLING { Slope::Falling } else { Slope::Rising },
        sweep: match get(S::TriggerMode) {
            MODE_NORMAL => crate::acq::Sweep::Normal,
            MODE_SINGLE => crate::acq::Sweep::Single,
            _ => crate::acq::Sweep::Auto,
        },
        trig_ac: get(S::TriggerCoupling) == COUPLING_AC,
        // the decode options and the protocol's value meaning come with `UserSettings::choices`
        trig_qual: crate::acq::TrigQual {
            kind: crate::acq::TrigKind::from_index(get(S::TriggerType)),
            shorter: get(S::TriggerCondition) == CONDITION_SHORTER,
            time: get(S::TriggerTime),
            band: get(S::TriggerBand),
            holdoff: get(S::TriggerHoldoff),
            serial_word: crate::acq::SerialWord::ZERO,
        }
        .with_serial_value(crate::acq::SerialValue {
            id: serial_value(values),
            ..crate::acq::SerialValue::default()
        }),
        xy: get(S::XyMode) == XY_ON,
        lp: get(S::AcqLowPass).min(ACQ_LP_MAX), // Off, k 1..4
        mode: match get(S::Acquisition) {
            // Sample, Peak, HiRes, ETS (= Sample on the bus, hold_ets.rs)
            ACQ_PEAK => crate::acq::AcqMode::Peak,
            ACQ_HIRES => crate::acq::AcqMode::HiRes,
            _ => crate::acq::AcqMode::Sample,
        },
        // the fw sets it from the FFT view (main.rs menu_choices); the menu holds only its option
        // bits
        fft_on: false,
        fft_size: crate::take::FftSize::K8, // the fw sets it with fft_on
        segments: 0,                        // runtime only: UserSettings::choices sets it
    }
}

/// The serial trigger value of the menu values (`UserSettings::choices` gives it its protocol
/// meaning): digits 0..2,
/// with ID Ext also digits 3..7 (29 bits); 0 unless the Mode is Serial (the Setup keeps one
/// Edge-identical trigger for every other mode, so a changed nibble restarts nothing there).
// cold: runs per key press, SCPI message or settings load, never per pass
#[cfg_attr(target_os = "none", optimize(size))]
pub fn serial_value(values: &[u8; SETTINGS]) -> u32 {
    use Setting as S;
    if values[S::TriggerType as usize] != crate::acq::TrigKind::Serial as u8 {
        return 0;
    }
    let digits: &[Setting] = if values[S::TriggerIdExt as usize] == 1 {
        &[
            S::TriggerDigit7,
            S::TriggerDigit6,
            S::TriggerDigit5,
            S::TriggerDigit4,
            S::TriggerDigit3,
            S::TriggerDataHi,
            S::TriggerDataMid,
            S::TriggerDataLo,
        ]
    } else {
        &[S::TriggerDataHi, S::TriggerDataMid, S::TriggerDataLo]
    };
    digits.iter().fold(0, |n, &s| n << 4 | u32::from(values[s as usize] & 15)) & 0x1FFF_FFFF
}

/// HOR "Length" option of 32K / 64K (the options below).
pub const LENGTH_32K: u8 = 2;
pub const LENGTH_64K: u8 = 3;

/// 64K is offered: exactly one channel acquired (`math` = a Math option is on, it acquires both)
/// and Acquisition not Peak (a PEAK record holds at most 32768 samples;
/// crate::focus::depth_allowed).
pub fn length_64k_allowed(values: &[u8; SETTINGS], math: bool) -> bool {
    let on = [values[Setting::Ch1Switch as usize] == 0, values[Setting::Ch2Switch as usize] == 0];
    !math
        && crate::focus::depth_allowed(
            on,
            crate::acq::Depth::K64,
            values[Setting::Acquisition as usize] == 1,
        )
}

/// A stored 64K that is not allowed (`length_64k_allowed`) becomes 32K (the stored value: menu,
/// SCPI DEPMem? and HEAD show 32K; turning the channel, Math or Peak off again does not bring 64K
/// back). true = changed.
pub fn coerce_length(values: &mut [u8; SETTINGS], math: bool) -> bool {
    let coerce =
        values[Setting::RecordLength as usize] == LENGTH_64K && !length_64k_allowed(values, math);
    if coerce {
        values[Setting::RecordLength as usize] = LENGTH_32K;
    }
    coerce
}

/// The serial trigger can run for `decode`: 1-Wire and NEC have no byte it could match, so not
/// while they are decoded (with decode off the trigger's Protocol item shows UART for them, and
/// UART it is). The one-lane protocols need no second channel; I2C / SPI take the other channel as
/// the clock, so both have to be acquired (`acq_on`: Math acquires a channel whose Switch is Off).
pub(super) fn serial_trigger_ok(acq_on: [bool; 2], decode: DecodeOptions) -> bool {
    use decode_menu::Protocol;
    if decode_menu::is_on(decode)
        && matches!(decode_menu::protocol(decode), Protocol::OneWire | Protocol::Nec)
    {
        return false;
    }
    !decode_menu::protocol(decode).two_lanes() || acq_on == [true; 2]
}

/// Mode Serial that cannot run (`serial_trigger_ok`) is stored as Edge: refused, as 64K
/// is (`coerce_length`). true = changed.
pub(super) fn coerce_serial(u: &mut UserSettings) -> bool {
    let bad = u.values[Setting::TriggerType as usize] == crate::acq::TrigKind::Serial as u8
        && !u.serial_allowed();
    if bad {
        u.values[Setting::TriggerType as usize] = 0;
    }
    bad
}

/// The setting values as the saved-settings record holds them (current state and S1..S8): the
/// runtime-only settings at 0. Reference > Display mirrors what the FPGA REF layer shows now
/// (refs::RefShown, every slot Off at boot), so a stored 1 would only make every Display toggle /
/// Save -> Reference and the boot after a Display-On session queue an NSETUP.BIN write . The index
/// stays in the record (menu value count M and the format version unchanged), so records written
/// with Display On still load; the loader replaces the value anyway (sync_menu). Measure Source
/// Math (`MEASURE_SOURCE_MATH`) is saved as CH1, like the Math item it needs (runtime only):
/// the record layout and the format version stay. Decode options that were not stored are the
/// power-on ones.
pub fn saved_form(mut values: [u8; SETTINGS]) -> [u8; SETTINGS] {
    values[Setting::RefDisplay as usize] = 0;
    if values[Setting::MeasureSource as usize] == MEASURE_SOURCE_MATH {
        values[Setting::MeasureSource as usize] = 0;
    }
    if decode_of(&values).is_none() {
        put_decode(&mut values, Some(PackedOptions::DEFAULT));
    }
    values
}

/// The menu choices into the acquisition Setup: the one place the Setup's menu fields come from
/// (the record depth is the FFT size while the FFT view is on; the menu's depth comes back when the
/// view is off). Positions, levels and the timebase are untouched (app::controls::apply_menu clamps
/// them after this).
pub fn put_choices(s: &mut Setup, m: &MenuChoices) {
    for c in 0..2 {
        s.ch[c].on = m.on[c];
        s.ch[c].coupling = m.coupling[c];
        s.bw_limit[c] = m.bw_limit[c];
        s.ch[c].invert = m.invert[c];
    }
    s.depth = if m.fft_on {
        fft_depth(m.fft_size)
    } else {
        // the menu layers coerce their value first; a guard for any other path
        coerce_depth(m.on, m.depth, m.mode.is_peak())
    };
    s.trig_source = m.trig_source;
    s.slope = m.slope;
    s.sweep = m.sweep;
    s.trig_ac = m.trig_ac;
    s.trig_qual = m.trig_qual;
    s.xy = m.xy;
    // XY plots the whole record and the FFT view transforms it, both as samples: Sample acquisition
    // Peak and HiRes are Sample for those views too
    s.mode = if m.xy || m.fft_on { crate::acq::AcqMode::Sample } else { m.mode };
    s.set_segments(m.segments);
    s.set_lp(m.lp); // the low-pass sits before every view: XY and FFT keep it
}
