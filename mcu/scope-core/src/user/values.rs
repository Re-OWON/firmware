//! The pure functions of the stored value bytes: the acquisition choices, the serial and length
//! coercions, the saved form and the choices into a `Setup`.

use super::{
    ACQ_LP_MAX, MEASURE_SOURCE_MATH, SETTINGS, Setting, UserSettings, decode_of, put_decode,
};
use crate::acq::AcqChoice;
use crate::channel::ChannelId;
use crate::decode::{
    self,
    menu::{DecodeOptions, PackedOptions},
    uart::Bits,
};
use crate::focus::{AcqChoices, coerce_depth, fft_depth};
use crate::setup::Setup;

// The option indices of the items `choices` reads, in the order of each item's option list (the 0 /
// 1 of a two-state item says which option is the one named here).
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

/// The part of `UserSettings::choices` that the menu values alone give.
// cold: runs per key press, SCPI message or settings load, never per pass
#[cfg_attr(target_os = "none", optimize(size))]
pub(super) fn choices(values: &[u8; SETTINGS]) -> crate::focus::MenuChoices {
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
        depth: match get(S::RecordLength) {
            LENGTH_8K => Depth::K8,
            LENGTH_32K => Depth::K32, // deep record
            LENGTH_64K => Depth::K64, // one channel only (`coerce_length`)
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
        trig_qual: crate::acq::TrigQual {
            kind: crate::acq::TrigKind::from_index(get(S::TriggerType)),
            shorter: get(S::TriggerCondition) == CONDITION_SHORTER,
            time: get(S::TriggerTime),
            band: get(S::TriggerBand),
            holdoff: get(S::TriggerHoldoff),
            other: crate::acq::OtherLevel::from_index(get(S::TriggerQualifier)),
            serial_word: crate::acq::SerialWord::ZERO, // UserSettings::choices sets it
        },
        trig_decode: PackedOptions::ZERO, // UserSettings::choices sets it
        probes: [S::Ch1Probe, S::Ch2Probe].map(|s| super::Probe::of_option(get(s))),
        xy: get(S::XyMode) == XY_ON,
        lp: get(S::AcqLowPass).min(ACQ_LP_MAX), // Off, k 1..4
        mode: AcqChoice::of(get(S::Acquisition)).mode(),
    }
}

/// The serial trigger value of the menu values (`UserSettings::choices` gives it its protocol
/// meaning): digits 0..2, with ID Ext also digits 3..7 (29 bits); 0 unless the Mode is Serial (the
/// Setup keeps one Edge-identical trigger for every other mode, so a changed nibble restarts
/// nothing there).
// cold: runs per key press, SCPI message or settings load, never per pass
#[cfg_attr(target_os = "none", optimize(size))]
pub(super) fn serial_value(values: &[u8; SETTINGS]) -> u32 {
    use Setting as S;
    if values[S::TriggerType as usize] != crate::acq::TrigKind::Serial as u8 {
        return 0;
    }
    let digits = &SERIAL_DIGITS[..if values[S::TriggerIdExt as usize] == 1 { 8 } else { 3 }];
    digits.iter().rev().fold(0, |n, &s| n << 4 | u32::from(values[s as usize] & 15)) & 0x1FFF_FFFF
}

/// The Digit items of the serial trigger value, lowest nibble first.
const SERIAL_DIGITS: [Setting; 8] = {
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

/// The top of the serial trigger ID / value of the decode protocol: CAN ID 0x7FF (Std) / 0x1FFFFFFF
/// (`ext`: ID Ext on), LIN ID 63, I2C 7-bit address 127, SPI 255, UART 255 with Bits 8 and 127 with
/// Bits 7 (`decode::menu::config`: a Modbus byte has 8 bits whatever Bits says). The trigger
/// matches these bits; `UserSettings::normalize` keeps the Digit items inside them and
/// `:TRIGger:SERial:DATA` refuses a value above.
pub fn serial_data_top(decode: DecodeOptions, ext: bool) -> u32 {
    use decode::menu::TriggerProtocol as P;
    match decode.protocol.trigger() {
        P::Can if ext => 0x1FFF_FFFF,
        P::Can => 0x7FF,
        P::Lin => 63,
        P::I2c => 127,
        P::Uart if decode::menu::config(decode, 0).bits == Bits::Seven => 127,
        _ => 255,
    }
}

/// The Digit items cleared above `serial_data_top`: what the menu shows is what the trigger
/// matches, after every change of the protocol, Bits, ID Ext or a digit.
pub(super) fn coerce_serial_digits(u: &mut UserSettings) {
    let top = serial_data_top(u.decode(), u.values[Setting::TriggerIdExt as usize] == OPTION_ON);
    for (k, s) in SERIAL_DIGITS.into_iter().enumerate() {
        u.values[s as usize] &= (top >> (4 * k) & 15) as u8;
    }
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
            AcqChoice::of(values[Setting::Acquisition as usize]) == AcqChoice::Peak,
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

/// The serial trigger can run for `decode`: a protocol without a trigger byte (1-Wire, NEC, ..) not
/// while it is decoded (with decode off the trigger's Protocol item shows UART for it, and UART it
/// is). The channel the engine reads (`serial_rows::source_ch2`) has to be acquired, else it
/// compares with the levels of a channel that is off; I2C / SPI take the other channel as the
/// clock, so they need both (`acq_on`: Math acquires a channel whose Switch is Off).
pub(super) fn serial_trigger_ok(acq_on: [bool; 2], decode: DecodeOptions) -> bool {
    if decode.on && !decode.protocol.has_trigger_byte() {
        return false;
    }
    let source = usize::from(crate::serial_rows::source_ch2(decode));
    acq_on[source] && (acq_on[1 - source] || !decode.protocol.two_lanes())
}

/// Mode Serial that cannot run (`serial_trigger_ok`) is stored as Edge: refused, as 64K is
/// (`coerce_length`). true = changed.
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
/// Save -> Reference and the boot after a Display-On session queue an NSETUP.BIN write. The index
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

/// The choices into the acquisition Setup: the one place the Setup's menu fields come from (the
/// record depth is the FFT size while the FFT view is on; the menu's depth comes back when the view
/// is off). Positions, levels and the timebase are untouched (app::controls::apply_menu clamps them
/// after this).
pub fn put_choices(s: &mut Setup, c: &AcqChoices) {
    let AcqChoices { menu: m, runtime } = c;
    for ch in 0..2 {
        s.ch[ch].on = m.on[ch];
        s.ch[ch].coupling = m.coupling[ch];
        s.bw_limit[ch] = m.bw_limit[ch];
        s.ch[ch].invert = runtime.invert[ch];
    }
    s.depth = match runtime.fft {
        Some(size) => fft_depth(size),
        // the menu layers coerce their value first; a guard for any other path
        None => coerce_depth(m.on, m.depth, m.mode.is_peak()),
    };
    s.trig_source = m.trig_source;
    s.slope = m.slope;
    s.sweep = m.sweep;
    s.trig_ac = m.trig_ac;
    s.trig_qual = m.trig_qual;
    s.trig_decode = m.trig_decode;
    s.trig_other_probe = s.other_probe(m.probes);
    s.xy = m.xy;
    // XY plots the whole record and the FFT view transforms it, both as samples: Sample acquisition
    // Peak and HiRes are Sample for those views too
    s.mode = if m.xy || runtime.fft.is_some() { crate::acq::AcqMode::Sample } else { m.mode };
    s.seg_lp.set_segments(runtime.segments);
    s.seg_lp.set_lp(m.lp); // the low-pass sits before every view: XY and FFT keep it
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::menu::{DecodeItem, Protocol};

    /// A protocol without a trigger byte stays chosen when the decode is turned off, and the serial
    /// trigger is UART: the top of its value and the Digit items follow Bits.
    #[test]
    fn the_serial_value_follows_bits_after_a_protocol_without_a_trigger_byte() {
        let kept = |p: &Protocol| !p.has_trigger_byte();
        assert_eq!(
            Protocol::ALL.iter().copied().filter(kept).collect::<Vec<_>>(),
            [Protocol::OneWire, Protocol::Nec, Protocol::Ws2812, Protocol::Dali]
        );
        for (n, &p) in Protocol::ALL.iter().enumerate().filter(|(_, p)| kept(p)) {
            let mut u = UserSettings::new();
            for v in [n as u8 + 1, 0] {
                u.set_decode(DecodeItem::Decode.put(u.decode(), v));
            }
            assert_eq!((u.decode().on, u.decode().protocol), (false, p));
            u.set(Setting::TriggerDigit0, 15);
            u.set(Setting::TriggerDigit1, 15);
            for (bits, top) in [(0, 255), (1, 127)] {
                u.set_decode(DecodeItem::Bits.put(u.decode(), bits));
                assert_eq!(serial_data_top(u.decode(), false), top, "{p:?}");
                let digits = [Setting::TriggerDigit1, Setting::TriggerDigit0];
                let value = digits.iter().fold(0, |n, &s| n << 4 | u32::from(u.get(s)));
                assert_eq!(value, top, "{p:?}: the Digit items");
            }
        }
    }
}
