//! The user's saved choices (R3): the menu option values (`Setting` index -> option index), the chosen automatic
//! measurement types and the Measure > Decode options, in one `UserSettings` the instrument owns; the menu (ui::menu)
//! borrows it for a key or a draw. The saved-settings record holds the values and the measures mask (settings::State),
//! the acquisition `Setup`'s menu fields are derived from it (`put_choices`). The FFT view options are not here: the FFT
//! view config has one owner, the shadow (fpgamap::shadow, R3).

use crate::acq::{Slope, Sweep};
use crate::decode_menu::{self, DecodeOptions};
use crate::focus::{coerce_depth, fft_depth, MenuChoices};
use crate::start::Setup;

/// Menu PROBE options -> factor: 1X, 10X, then the current probes 1 / 10 / 100 / 1000 mV per ampere (A per BNC volt
/// 1000 / 100 / 10 / 1; the same micro-unit counts as the volts).
pub const PROBE_FACTOR: [u16; 6] = [1, 10, 1000, 100, 10, 1];
/// The first PROBE option of a current probe.
pub const PROBE_AMP_FIRST: u8 = 2;
/// Bit 15 of a tagged probe factor (`UserSettings::probe_tag`): the readout unit is A, not V.
pub const AMP: u16 = 0x8000;

/// The factor of a tagged probe (`AMP` removed, at least 1).
pub fn tag_factor(tag: u16) -> u16 {
    (tag & !AMP).max(1)
}

/// The unit letter of a tagged probe.
pub fn tag_unit(tag: u16) -> &'static str {
    if tag & AMP != 0 { "A" } else { "V" }
}

/// Menu-visible settings; the value is the option index of the item that shows it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Setting {
    Ch1Switch,
    Ch1Coupling,
    Ch1Probe,
    Ch1Bandwidth,
    Ch2Switch,
    Ch2Coupling,
    Ch2Probe,
    Ch2Bandwidth,
    Acquisition,
    RecordLength,
    XyMode,
    Refresh,
    Counter,
    MeasureOn,
    MeasureSource,
    MeasureType,
    CursorType,
    CursorActive,
    TriggerSource,
    TriggerCoupling,
    TriggerMode,
    TriggerSlope,
    SaveSlot,
    RefSource,
    RefSlot,
    RefDisplay,
    FileKind,
    FileNumber,
    FileSource,
    Brightness,
    BacklightTime,
    MenuTime,
    /// Save > File > Interval (1 s / 10 s / 60 s) of Type Log csv. Took the record slot of the retired
    /// Language setting (always 0 = English there): old records read as 1 s, the record layout is unchanged.
    LogInterval,
    ShutdownTime,
    /// Utility > Display > Auto dim (Off / 15 s / 30 s / 60 s without a key, on battery only). Took the record slot of the
    /// retired USB mode (never settable: always 0 = Off in old records), so the record layout is unchanged.
    AutoDim,
    ///  (appended: the record keeps the indices above): trigger type 0 edge, 1 pulse width, 2 timeout, 3 runt,
    /// 4 slope, 5 window (acq::TrigKind).
    TriggerType,
    /// 0 = longer than the time, 1 = shorter (pulse width, slope).
    TriggerCondition,
    /// Index into the acq::TRIG_TIME_CLOCKS table (1-2-5, 20 ns .. 20 s; 28 options).
    TriggerTime,
    /// Band around the level: 0.5 / 1 / 2 / 4 div (runt, slope, window).
    TriggerBand,
    /// 0 = off, k = time table entry k - 1 (29 options).
    TriggerHoldoff,
    /// (Appended) the serial trigger's value digits 2 / 1 / 0 (hex nibbles; TRIG > Serial "Digit 2/1/0"): the CAN ID
    /// [11:0] (masked to 11 bits standard), the I2C 7-bit address (low 7 bits of digits 1 / 0), LIN ID / byte / word
    /// in digits 1 / 0. The setup bytes 33..35 keep these 12 bits.
    TriggerDataHi,
    TriggerDataMid,
    TriggerDataLo,
    /// (Appended) HOR page 3 Low-pass: the acquisition low-pass k 0..=4 (0 = Off; FPGA row 0x23 acq_lp); refused
    /// (stored 0) on an image without caps bit acq_lp.
    AcqLowPass,
    /// (Appended, f4-mcu-b D4: a record without them loads them as 0) TRIG > Serial "ID": 0 = Std (11 bit),
    /// 1 = Ext (29 bit, CAN on a caps [3] image only; coerced to Std without it).
    TriggerIdExt,
    /// The extended CAN ID's digits 3..7 (hex nibbles, digit 7 = 0 / 1: ID [28]); CAN Ext only.
    TriggerDigit3,
    TriggerDigit4,
    TriggerDigit5,
    TriggerDigit6,
    TriggerDigit7,
    /// TRIG > Serial "Data": 0 = Off, 1 = On: CAN data byte 1, UART byte 2, I2C data byte (caps [3] only; coerced to
    /// Off without it).
    TriggerDataOn,
    /// That data byte, high / low hex nibble.
    TriggerByteHi,
    TriggerByteLo,
    /// TRIG > Serial "R/W" (I2C): 0 = Either, 1 = Write, 2 = Read.
    TriggerRw,
}

pub const SETTINGS: usize = Setting::TriggerRw as usize + 1;

/// Number of automatic measurement types (bit k of the measures mask = type k, ui::menu::MEASURE_TYPES): the 12 of one
/// Source and the three CH2-against-CH1 types Gain, Phase, Delay (entries 12-14); tied to `Kind::COUNT`.
pub const MEASURE_KINDS: usize = crate::measure::Kind::COUNT;
/// The types of one Source (entries 0-11, before the pair types): what the Show = All panel lists.
/// Manual v3-additions / Measure chapter (Stats): "All shows the 12 kinds of the Source in one panel"; Gain, Phase and
/// Delay need the generator and read CH2 against CH1 whatever the Source is, so they join the readout only when chosen.
pub const SINGLE_KINDS: usize = crate::measure::Kind::Gain.index();
const _: () = assert!(!crate::measure::Kind::ALL[SINGLE_KINDS - 1].is_pair() && crate::measure::Kind::ALL[SINGLE_KINDS].is_pair());
/// Most measurement types shown at once (the measure strip's rows, ui::measure_view).
pub const SHOWN_MAX: u32 = 6;

/// The acquisition choices of the menu values (shared by the key path and the SCPI tree).
#[cfg_attr(target_os = "none", optimize(size))] // cold: runs per key press, SCPI message or settings load, never per pass
pub fn choices(values: &[u8; SETTINGS]) -> crate::focus::MenuChoices {
    let get = |s: Setting| values[s as usize];
    use crate::acq::{Depth, Slope};
    use Setting as S;
    let coupling = |s| crate::fe::Coupling::from_setting(get(s)).unwrap_or(crate::fe::Coupling::Dc);
    crate::focus::MenuChoices {
        on: [get(S::Ch1Switch) == 0, get(S::Ch2Switch) == 0], // On, Off
        coupling: [coupling(S::Ch1Coupling), coupling(S::Ch2Coupling)], // DC, AC, Ground
        bw_limit: [get(S::Ch1Bandwidth) == 1, get(S::Ch2Bandwidth) == 1], // Full, 20MHz
        invert: [false; 2], // runtime only: UserSettings::choices sets it
        depth: match get(S::RecordLength) {
            1 => Depth::K8,
            2 => Depth::K32, // deep record (deep-depth review)
            LENGTH_64K => Depth::K64, // one channel only (deep-depth review; coerce_length)
            _ => Depth::K4,
        },
        trig_source: get(S::TriggerSource) & 1,
        slope: if get(S::TriggerSlope) == 1 { Slope::Falling } else { Slope::Rising },
        sweep: match get(S::TriggerMode) {
            1 => crate::acq::Sweep::Normal,
            2 => crate::acq::Sweep::Single,
            _ => crate::acq::Sweep::Auto,
        },
        trig_ac: get(S::TriggerCoupling) == 1, // DC, AC
        trig_qual: crate::acq::TrigQual {
            kind: crate::acq::TrigKind::from_index(get(S::TriggerType)),
            shorter: get(S::TriggerCondition) == 1, // longer, shorter
            time: get(S::TriggerTime),
            band: get(S::TriggerBand),
            holdoff: get(S::TriggerHoldoff),
            serial_word: crate::acq::SerialWord::ZERO,
        }.with_serial(crate::acq::SerialValue { id: serial_value(values), ..crate::acq::SerialValue::default() }, 0, false), // the decode options, the image's engine v2 and the protocol's value meaning come with `choices_of`
        xy: get(S::XyMode) == 1,                // Off, On
        lp: get(S::AcqLowPass).min(ACQ_LP_MAX), // Off, k 1..4
        mode: match get(S::Acquisition) {       // Sample, Peak, HiRes, ETS (= Sample on the bus, hold_ets.rs)
            1 => crate::acq::AcqMode::Peak,
            ACQ_HIRES => crate::acq::AcqMode::HiRes,
            _ => crate::acq::AcqMode::Sample,
        },
        fft_on: false,                          // the fw sets it from the FFT view (main.rs menu_choices); the menu holds only its option bits
        fft_size: crate::take::FftSize::K8,   // the fw sets it with fft_on
        segments: 0,                            // runtime only: UserSettings::choices sets it
    }
}

/// The serial trigger value of the menu values (`UserSettings::choices_of` gives it its protocol meaning): digits 0..2,
/// with ID Ext also digits 3..7 (29 bits); 0 unless the Mode is Serial (the Setup keeps one
/// Edge-identical trigger for every other mode, so a changed nibble restarts nothing there).
#[cfg_attr(target_os = "none", optimize(size))] // cold: runs per key press, SCPI message or settings load, never per pass
pub fn serial_value(values: &[u8; SETTINGS]) -> u32 {
    use Setting as S;
    if values[S::TriggerType as usize] != crate::acq::TrigKind::Serial as u8 {
        return 0;
    }
    let digits: &[Setting] = if values[S::TriggerIdExt as usize] == 1 {
        &[S::TriggerDigit7, S::TriggerDigit6, S::TriggerDigit5, S::TriggerDigit4, S::TriggerDigit3, S::TriggerDataHi, S::TriggerDataMid, S::TriggerDataLo]
    } else {
        &[S::TriggerDataHi, S::TriggerDataMid, S::TriggerDataLo]
    };
    digits.iter().fold(0, |n, &s| n << 4 | (values[s as usize] & 15) as u32) & 0x1FFF_FFFF
}

/// HOR "Length" option of 32K / 64K (the options below).
pub const LENGTH_32K: u8 = 2;
pub const LENGTH_64K: u8 = 3;

/// 64K is offered: exactly one channel on and Acquisition Sample (a PEAK record holds at most 32768
/// samples; crate::focus::depth_allowed).
pub fn length_64k_allowed(values: &[u8; SETTINGS]) -> bool {
    let on = [values[Setting::Ch1Switch as usize] == 0, values[Setting::Ch2Switch as usize] == 0];
    crate::focus::depth_allowed(on, crate::acq::Depth::K64, values[Setting::Acquisition as usize] == 1)
}

/// Deep-depth a stored 64K with another channel count than one, or with Acquisition Peak, becomes
/// 32K (the stored value: menu, SCPI DEPMem? and HEAD show 32K; turning the channel or Peak off again does not bring
/// 64K back). true = changed.
pub fn coerce_length(values: &mut [u8; SETTINGS]) -> bool {
    let coerce = values[Setting::RecordLength as usize] == LENGTH_64K && !length_64k_allowed(values);
    if coerce {
        values[Setting::RecordLength as usize] = LENGTH_32K;
    }
    coerce
}

/// The one-lane protocols need no second channel; I2C / SPI take the other channel as the clock, so both
/// channels have to be on (Switch option 0 = On).
pub fn serial_lanes_ok(values: &[u8; SETTINGS], decode: DecodeOptions) -> bool {
    !decode_menu::protocol(decode).two_lanes() || (values[Setting::Ch1Switch as usize] == 0 && values[Setting::Ch2Switch as usize] == 0)
}

fn serial_is_can(decode: DecodeOptions) -> bool {
    decode_menu::protocol(decode) == decode_menu::Protocol::Can
}

/// Acquisition HiRes on an image without it is stored as Sample (as `coerce_serial`). true = changed.
#[cfg_attr(target_os = "none", optimize(size))] // cold: runs per key press, SCPI message or settings load, never per pass
fn coerce_hires(u: &mut UserSettings) -> bool {
    let bad = u.values[Setting::Acquisition as usize] == ACQ_HIRES && !u.hires();
    if bad {
        u.values[Setting::Acquisition as usize] = 0;
    }
    // Serial ID Ext / Data On on an image without engine v2 (caps [3]) are stored as Std / Off (D3)
    if !u.trig_serial2() {
        u.values[Setting::TriggerIdExt as usize] = 0;
        u.values[Setting::TriggerDataOn as usize] = 0;
    }
    // Low-pass on an image without caps acq_lp is stored as Off (the same refusal; the FPGA row field stays 0)
    let lp = u.values[Setting::AcqLowPass as usize] != 0 && !u.acq_lp();
    if lp {
        u.values[Setting::AcqLowPass as usize] = 0;
    }
    bad || lp
}

/// Mode Serial that cannot run (no caps bit, or I2C / SPI without both channels) is stored as Edge: refused, as 64K
/// is (`coerce_length`). true = changed.
fn coerce_serial(u: &mut UserSettings) -> bool {
    let bad = u.values[Setting::TriggerType as usize] == crate::acq::TrigKind::Serial as u8 && !u.serial_allowed();
    if bad {
        u.values[Setting::TriggerType as usize] = 0;
    }
    bad
}

/// The setting values as the saved-settings record holds them (current state and S1..S8): the runtime-only settings
/// at 0. Reference > Display mirrors what the FPGA REF layer shows now (refs::RefShown, every slot Off at boot), so a
/// stored 1 would only make every Display toggle / Save -> Reference and the boot after a Display-On session queue an
/// NSETUP.BIN write (8.x-REF block review N1). The index stays in the record (menu value count M and the format version
/// unchanged), so records written with Display On still load; the loader replaces the value anyway (sync_menu).
/// Measure Source Math (`MEASURE_SOURCE_MATH`) is saved as CH1, like the Math item it needs (runtime only):
/// the record layout and the format version stay.
pub fn saved_form(mut values: [u8; SETTINGS]) -> [u8; SETTINGS] {
    values[Setting::RefDisplay as usize] = 0;
    if values[Setting::MeasureSource as usize] == MEASURE_SOURCE_MATH {
        values[Setting::MeasureSource as usize] = 0;
    }
    values
}

/// The menu choices into the acquisition Setup: the one place the Setup's menu fields come from (the record depth is
/// the FFT size while the FFT view is on; the menu's depth comes back when the view is off). Positions, levels and the
/// timebase are untouched (app::controls::apply_menu clamps them after this).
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
        coerce_depth(m.on, m.depth, m.mode.is_peak()) // the menu layers coerce their value first; a guard for any other path
    };
    s.trig_source = m.trig_source & 1;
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

/// The Measure Source option index of the Math stream (menu options CH1, CH2, Math).
pub const MEASURE_SOURCE_MATH: u8 = 2;

/// The user's saved choices (see the module doc). `panel_bits`, `math_bits` and `run_bits` pack several runtime flags
/// each into one byte: one more byte grows AcqState past its budget (fw pass/state.rs, alignment).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UserSettings {
    /// Option index per `Setting`.
    values: [u8; SETTINGS],
    /// Chosen automatic measurement types (bit k = type k), at most `SHOWN_MAX`; one bit per `Kind`.
    measures: u16,
    /// The Measure > Decode options (decode_menu, packed); runtime only (not in the saved record).
    decode: DecodeOptions,
    /// The Measure > Auto > Show panel while Measure is on: 0 = chosen types, 1 = Stats, 2 = All; runtime only.
    /// Bit 7 (`NO_TRIG_TYPES`) = the loaded image lacks caps bit trig_types (the TRIG menu pages 3 / 4 show
    /// nothing).
    panel_bits: u8,
    /// The CH menu page 2 Math option (chan_math::MATH_OPTIONS, 0 = Off); runtime only (not saved).
    math_bits: u8,
    /// The CH menu page 2 Invert option, bit c = channel c On; runtime only (not saved).
    /// Bit 2 = Measure Trend. bits HOLD_SHIFT.. = the HOR menu page 2 Hold option (hold::HOLD_OPTIONS index, 0 = Normal); runtime
    /// only (not saved).
    run_bits: u8,
    /// Measure > Bode (frequency response): Start (bits 0..2, `bode::START_HZ` index), Stop (bits 3..5,
    /// `bode::STOP_HZ`), Points (bits 6..7, `bode::POINTS`); runtime only (not saved).
    bode: u8,
    /// Image caps flags and the On fail choice (`ON_FAIL_BIT`), runtime only (not saved): bit 0 `NO_ACQ_LP`, bit 1 `NO_TRIG_SERIAL2`, bit 3 `NO_SERIAL_REV12`.
    image_bits: u8,
}

/// Bits 0..=2 of `UserSettings::math_bits` = the Math option; bits 3..=5 = the LPF cutoff option.
const MATH_MASK: u8 = 0x7;
const CUTOFF_SHIFT: u32 = 3;
const CUTOFF_MASK: u8 = 0x7 << CUTOFF_SHIFT;
/// Bit 7 of `UserSettings::math_bits` (the option itself is 0..=5) = the image has caps span3 (span lane 2).
const SPAN3_BIT: u8 = 1 << 7;
/// Bit 6 of `UserSettings::math_bits` = the Decode menu's event list is shown (List On, decode_table); runtime only.
const LIST_BIT: u8 = 1 << 6;

/// Bit 7 of `UserSettings::panel_bits` (the panel choice itself is 0..=2): no trigger types on this image.
const NO_TRIG_TYPES: u8 = 1 << 7;
/// Bit 2 of `UserSettings::panel_bits` = the loaded image lacks caps bit 13 `hires` (Acquisition HiRes is refused).
/// Clear until the fw reads the caps word.
const NO_HIRES: u8 = 1 << 2;
/// The Acquisition option index of HiRes (options Sample, Peak, HiRes).
pub const ACQ_HIRES: u8 = 2;
/// Largest Low-pass option index = k of the FPGA 0x23 row's `acq_lp` field (0 = Off).
pub const ACQ_LP_MAX: u8 = 4;
/// Bit 0 of `UserSettings::image_bits` = the loaded image lacks caps bit 2 `acq_lp` (Low-pass is refused). Clear until
/// the fw reads the caps word.
const NO_ACQ_LP: u8 = 1;
/// Bit 1 of `UserSettings::image_bits` = the loaded image lacks caps bit 3 `trig_serial2` (serial engine v2: CAN
/// extended ID / data byte, UART byte 2, I2C data byte; the CAN rows use the destuffed layout). Clear until the fw
/// reads the caps word.
const NO_TRIG_SERIAL2: u8 = 1 << 1;
/// Bit 3 of `UserSettings::image_bits` = the loaded image's map_rev is below 12 (row 0x90 has no [9] resync / [10] slide:
/// the serial rows keep the destuff-only CAN layout and the K = F UART pair). Clear until the fw reads map_rev.
const NO_SERIAL_REV12: u8 = 1 << 3;
/// Bit 6 of `UserSettings::panel_bits` = the loaded image lacks caps bit 14 `trig_serial` (Mode Serial is
/// refused). Clear until the fw reads the caps word.
const NO_TRIG_SERIAL: u8 = 1 << 6;
/// The Show panel choice (0..=2) in `UserSettings::panel_bits`.
const PANEL_MASK: u8 = 0x3;
/// Bits 3..=5 of `UserSettings::panel_bits` = the HOR page 3 "Segments" choice (0 = Off, n = 2^n segments, at
/// most `SEG_CHOICE_MAX`); runtime only (not in the saved record), `Setup::segments` takes it at a record start.
const SEG_SHIFT: u32 = 3;
const SEG_MASK: u8 = 0x7 << SEG_SHIFT;
/// The largest "Segments" choice: 16 segments.
pub const SEG_CHOICE_MAX: u8 = 4;
/// The Trend switch's bit in `UserSettings::run_bits` (bits 0..1 = Invert per channel, 4..6 = Hold).
const TREND_BIT: u8 = 1 << 2;
/// The Bode sweep's run bit in `UserSettings::run_bits`.
const BODE_RUN_BIT: u8 = 1 << 7;
/// (shift, mask) of the Bode items Start, Stop, Points in `UserSettings::bode`.
const BODE_FIELDS: [(u32, u8); 3] = [(0, 0x7), (3, 0x7), (6, 0x3)];
/// Power-up Bode choices: Start 100 Hz, Stop 100 kHz, Points 100.
const BODE_DEFAULT: u8 = 1 | 2 << 3 | 1 << 6;
/// The Hold option's bits in `UserSettings::run_bits`.
const HOLD_SHIFT: u32 = 4;
const HOLD_MASK: u8 = 0x7 << HOLD_SHIFT; // 3 bits (Mask = 4)
/// Bit 7 of `UserSettings::image_bits` = HOR page 2 "On fail" Stop (0 = Count); runtime only (the 16 measurement types
/// own every bit of `measures`; the other flag bytes are full).
const ON_FAIL_BIT: u8 = 1 << 7;
/// Bit 3 = a data log runs (the Save > File page shows Stop instead of Start); runtime only.
const LOG_BIT: u8 = 1 << 3;

impl Default for UserSettings {
    fn default() -> Self {
        Self::new()
    }
}

impl UserSettings {
    /// Stock power-on state: every value index 0 except the defaults below (../docs/28 reference shot).
    pub const fn new() -> Self {
        let mut values = [0u8; SETTINGS];
        values[Setting::Brightness as usize] = 9; // 100 %
        values[Setting::BacklightTime as usize] = 3; // Unlimited
        values[Setting::MenuTime as usize] = 1; // 10 s
        values[Setting::ShutdownTime as usize] = 3; // Unlimited (memory auto-power-off)
        values[Setting::Ch1Probe as usize] = 1; // 10X (manual p11: default probe attenuation 10X)
        values[Setting::Ch2Probe as usize] = 1;
        UserSettings { values, measures: 0, decode: decode_menu::DEFAULT, panel_bits: 0, math_bits: 0, run_bits: 0, bode: BODE_DEFAULT, image_bits: 0 }
    }

    pub fn get(&self, s: Setting) -> u8 {
        self.values[s as usize]
    }

    /// The Measure Source as the readout indexes it: 0 / 1 = CH1 / CH2, 2 (`measure::SOURCE_MATH`) = Math, also
    /// while the Math item is Off (nothing is measured then: the readout shows '-').
    pub fn measure_source(&self) -> usize {
        (self.get(Setting::MeasureSource) as usize).min(crate::measure::SOURCE_MATH)
    }

    /// The probe factor the readout applies to the Source's levels (tagged, `probe_tag`): the channel's menu factor; 1 for Math
    /// (its unit is at the probe tip already, `math_unit`).
    pub fn measure_probe(&self) -> u16 {
        match self.measure_source() {
            crate::measure::SOURCE_MATH => 1,
            c => self.probe_tag(c),
        }
    }

    /// The unit of the Math item (1 div, at the probe tip) over `setup`; None = Math Off.
    pub fn math_unit(&self, setup: &crate::start::Setup) -> Option<crate::chan_math::Unit> {
        crate::chan_math::of_setup(self.math_packed(), setup, [self.probe_factor(0), self.probe_factor(1)]).map(|m| m.unit())
    }

    /// The measurement source is the Math stream (Measure Source Math with a Math option on).
    pub fn measure_math(&self) -> bool {
        self.get(Setting::MeasureSource) == MEASURE_SOURCE_MATH && self.math() != 0
    }

    /// Set one value (a menu key, SCPI, loaded settings); the draw clamps an index past the options to the last option.
    /// A 64K record length the channels / acquisition no longer allow becomes 32K (`coerce_length`).
    pub fn set(&mut self, s: Setting, v: u8) {
        self.values[s as usize] = v;
        // Acquisition ETS uses the Hold buffer (hold_ets.rs, F5-ETS review D8): choosing ETS sets Hold to Normal
        if s == Setting::Acquisition && v == crate::hold::ACQ_ETS {
            self.set_hold(0);
        }
        coerce_length(&mut self.values);
        coerce_serial(self);
        coerce_hires(self);
    }

    /// All values (index = Setting as usize): the saved-settings record.
    pub fn values(&self) -> [u8; SETTINGS] {
        self.values
    }

    /// Replace all values (loaded or recalled settings), each clamped to `max` (a record from another build never
    /// leaves an index past the options; ui::menu::value_max).
    pub fn set_values(&mut self, values: &[u8; SETTINGS], max: &[u8; SETTINGS]) {
        for (v, (&new, &m)) in self.values.iter_mut().zip(values.iter().zip(max)) {
            *v = new.min(m);
        }
        coerce_length(&mut self.values);
        coerce_serial(self);
        coerce_hires(self);
    }

    /// The chosen measurement types (bit k = type k).
    pub fn measures(&self) -> u16 {
        self.measures
    }

    /// The types whose values the readout fetches: the chosen ones (On, Stats), the 12 `SINGLE_KINDS` (All), 0 while Show is Off.
    pub fn measures_shown(&self) -> u16 {
        if self.get(Setting::MeasureOn) == 0 {
            0
        } else if self.panel_bits & PANEL_MASK == 2 {
            (1u16 << SINGLE_KINDS) - 1
        } else {
            self.measures()
        }
    }

    /// Show = Off / On / Stats / All as the menu item reads it (0..=3).
    pub fn show(&self) -> u8 {
        if self.get(Setting::MeasureOn) == 0 { 0 } else { 1 + (self.panel_bits & PANEL_MASK).min(2) }
    }

    /// Set Show (0..=3; Off keeps the panel choice for the next On).
    pub fn set_show(&mut self, v: u8) {
        let v = v.min(3);
        self.set(Setting::MeasureOn, (v != 0) as u8);
        if v != 0 {
            self.panel_bits = (self.panel_bits & !PANEL_MASK) | (v - 1);
        }
    }

    /// Replace the chosen measurement types (a Type list check, loaded or recalled settings): bits past
    /// `MEASURE_KINDS` are dropped and at most `SHOWN_MAX` types stay (lowest bits first), as Add/Delete would allow.
    pub fn set_measures(&mut self, mask: u16) {
        let mut m = mask & ((1u32 << MEASURE_KINDS) - 1) as u16;
        while m.count_ones() > SHOWN_MAX {
            m &= !(1 << (15 - m.leading_zeros()));
        }
        self.measures = m;
    }

    /// The Math option (chan_math::MATH_OPTIONS index, 0 = Off).
    pub fn math(&self) -> u8 {
        self.math_bits & MATH_MASK
    }

    pub fn set_math(&mut self, v: u8) {
        let v = if (v as usize) < crate::chan_math::MATH_OPTIONS.len() { v } else { 0 };
        self.math_bits = (self.math_bits & !MATH_MASK) | v;
    }

    /// The Math LPF cutoff option (chan_math::CUTOFF_OPTIONS index); runtime only (not saved); used while Math is an LPF.
    pub fn math_cutoff(&self) -> u8 {
        (self.math_bits & CUTOFF_MASK) >> CUTOFF_SHIFT
    }

    pub fn set_math_cutoff(&mut self, v: u8) {
        let v = if (v as usize) < crate::chan_math::CUTOFF_OPTIONS.len() { v } else { 0 };
        self.math_bits = (self.math_bits & !CUTOFF_MASK) | v << CUTOFF_SHIFT;
    }

    /// The Math choice as the shadow keeps it (`chan_math::pack`: option + cutoff; 0 = Off).
    pub fn math_packed(&self) -> u8 {
        crate::chan_math::pack(self.math(), self.math_cutoff())
    }

    /// The loaded image has caps span3 (span lane 2): Math and Trend draw on lane 2, the CH2 box keeps
    /// CH2 and the Math label shows the math scale. False until the fw reads a caps word with it. Runtime only.
    pub fn span3(&self) -> bool {
        self.math_bits & SPAN3_BIT != 0
    }

    /// Measure > Decode page 2 List: the decode event list table is shown (the fw decodes the whole held record,
    /// decode_job::Key::listing). Runtime only (not saved).
    pub fn decode_list(&self) -> bool {
        self.math_bits & LIST_BIT != 0
    }

    pub fn set_decode_list(&mut self, on: bool) {
        self.math_bits = if on { self.math_bits | LIST_BIT } else { self.math_bits & !LIST_BIT };
    }

    pub fn set_span3(&mut self, on: bool) {
        self.math_bits = if on { self.math_bits | SPAN3_BIT } else { self.math_bits & !SPAN3_BIT };
    }

    /// Channel `c`'s Invert option (0 = Off, 1 = On).
    pub fn invert(&self, c: usize) -> u8 {
        (self.run_bits >> (c & 1)) & 1
    }

    pub fn set_invert(&mut self, c: usize, on: bool) {
        let bit = 1 << (c & 1);
        self.run_bits = if on { self.run_bits | bit } else { self.run_bits & !bit };
    }

    /// Measure > Auto > Trend On (the first chosen type's trend owns span lane 1); runtime only.
    pub fn trend(&self) -> bool {
        self.run_bits & TREND_BIT != 0
    }

    pub fn set_trend(&mut self, on: bool) {
        self.run_bits = if on { self.run_bits | TREND_BIT } else { self.run_bits & !TREND_BIT };
    }

    /// The loaded image carries the trigger types (caps bit `trig_types`, regs::caps::TRIG_TYPES); true until
    /// the fw reads the caps word of an image without it. Runtime only.
    pub fn trig_types(&self) -> bool {
        self.panel_bits & NO_TRIG_TYPES == 0
    }

    /// The HOR page 3 "Segments" choice, 0 = Off, n = 2^n segments (0..=`SEG_CHOICE_MAX`); the effective count
    /// is `acq::seg_log2_of` (the menu shows the choice clamped to it). Runtime only.
    pub fn seg_choice(&self) -> u8 {
        ((self.panel_bits & SEG_MASK) >> SEG_SHIFT).min(SEG_CHOICE_MAX)
    }

    pub fn set_seg_choice(&mut self, n: u8) {
        self.panel_bits = (self.panel_bits & !SEG_MASK) | (n.min(SEG_CHOICE_MAX) << SEG_SHIFT);
    }

    /// The loaded image has the serial trigger (caps bit 14); true until the fw reads a caps word without it.
    pub fn trig_serial(&self) -> bool {
        self.panel_bits & NO_TRIG_SERIAL == 0
    }

    pub fn set_trig_serial(&mut self, on: bool) {
        self.panel_bits = if on { self.panel_bits & !NO_TRIG_SERIAL } else { self.panel_bits | NO_TRIG_SERIAL };
        coerce_serial(self);
    }

    /// The loaded image has HiRes (caps bit 13); true until the fw reads a caps word without it.
    pub fn hires(&self) -> bool {
        self.panel_bits & NO_HIRES == 0
    }

    /// The loaded image has the acquisition low-pass (caps bit 2); true until the fw reads a caps word without it.
    pub fn acq_lp(&self) -> bool {
        self.image_bits & NO_ACQ_LP == 0
    }

    pub fn set_acq_lp(&mut self, on: bool) {
        self.image_bits = if on { self.image_bits & !NO_ACQ_LP } else { self.image_bits | NO_ACQ_LP };
        coerce_hires(self);
    }

    /// The loaded image has serial engine v2 (caps bit 3); true until the fw reads a caps word without it.
    pub fn trig_serial2(&self) -> bool {
        self.image_bits & NO_TRIG_SERIAL2 == 0
    }

    /// The loaded image's map_rev is >= 12 (ser_cfg2 [9] resync, [10] slide); true until the fw reads map_rev.
    pub fn serial_rev12(&self) -> bool {
        self.image_bits & NO_SERIAL_REV12 == 0
    }

    pub fn set_serial_rev12(&mut self, on: bool) {
        self.image_bits = if on { self.image_bits & !NO_SERIAL_REV12 } else { self.image_bits | NO_SERIAL_REV12 };
    }

    pub fn set_trig_serial2(&mut self, on: bool) {
        self.image_bits = if on { self.image_bits & !NO_TRIG_SERIAL2 } else { self.image_bits | NO_TRIG_SERIAL2 };
        coerce_hires(self);
    }

    pub fn set_hires(&mut self, on: bool) {
        self.panel_bits = if on { self.panel_bits & !NO_HIRES } else { self.panel_bits | NO_HIRES };
        coerce_hires(self);
    }

    /// Mode Serial can run now: the image has it, for I2C / SPI (two lanes) both channels are on and CAN has the
    /// image's engine v2 (CAN triggers only destuffed, F4-MCU-CAN).
    pub fn serial_allowed(&self) -> bool {
        self.trig_serial() && serial_lanes_ok(&self.values, self.decode) && (self.trig_serial2() || !serial_is_can(self.decode))
    }

    pub fn set_trig_types(&mut self, on: bool) {
        self.panel_bits = if on { self.panel_bits & !NO_TRIG_TYPES } else { self.panel_bits | NO_TRIG_TYPES };
    }

    /// Bode item `item` (0 = Start, 1 = Stop, 2 = Points): its option index.
    pub fn bode(&self, item: usize) -> u8 {
        let (shift, mask) = BODE_FIELDS[item.min(2)];
        (self.bode >> shift) & mask
    }

    /// Sets Bode item `item` to option `v` (clamped to the item's option count).
    pub fn set_bode(&mut self, item: usize, v: u8) {
        let i = item.min(2);
        let (shift, mask) = BODE_FIELDS[i];
        let v = v.min(crate::bode::OPTION_COUNTS[i] - 1);
        self.bode = (self.bode & !(mask << shift)) | (v << shift);
    }

    /// The Bode sweep runs (the F4 item of Measure > Bode reads Stop); runtime only. The app ends it
    /// (app::bode): last point, Trend off.
    pub fn bode_running(&self) -> bool {
        self.run_bits & BODE_RUN_BIT != 0
    }

    pub fn set_bode_running(&mut self, on: bool) {
        self.run_bits = if on { self.run_bits | BODE_RUN_BIT } else { self.run_bits & !BODE_RUN_BIT };
    }

    /// A data log runs (the F4 item of Save > File with Type Log csv reads Stop); runtime only.
    pub fn log_running(&self) -> bool {
        self.run_bits & LOG_BIT != 0
    }

    pub fn set_log_running(&mut self, on: bool) {
        self.run_bits = if on { self.run_bits | LOG_BIT } else { self.run_bits & !LOG_BIT };
    }

    /// HOR page 2 "On fail" while Hold = Mask: false = Count, true = Stop.
    pub fn on_fail_stop(&self) -> bool {
        self.image_bits & ON_FAIL_BIT != 0
    }

    pub fn set_on_fail_stop(&mut self, stop: bool) {
        self.image_bits = if stop { self.image_bits | ON_FAIL_BIT } else { self.image_bits & !ON_FAIL_BIT };
    }

    /// The Hold option (hold::HOLD_OPTIONS index, 0 = Normal).
    pub fn hold(&self) -> u8 {
        (self.run_bits & HOLD_MASK) >> HOLD_SHIFT
    }

    pub fn set_hold(&mut self, v: u8) {
        const { assert!(crate::hold::HOLD_OPTIONS.len() <= (HOLD_MASK >> HOLD_SHIFT) as usize + 1) };
        let v = if (v as usize) < crate::hold::HOLD_OPTIONS.len() { v } else { 0 };
        self.run_bits = (self.run_bits & !HOLD_MASK) | (v << HOLD_SHIFT);
        // a Hold mode sets Acquisition ETS to Sample (F5-ETS review D8: one Hold buffer)
        if v != 0 && self.ets() {
            self.values[Setting::Acquisition as usize] = 0;
        }
    }

    /// Acquisition ETS chosen (hold_ets.rs; the bus runs as Sample: `choices` maps it to AcqMode::Sample).
    pub fn ets(&self) -> bool {
        self.values[Setting::Acquisition as usize] == crate::hold::ACQ_ETS
    }

    /// The Measure > Decode options (decode_menu::DecodeOptions).
    pub fn decode(&self) -> DecodeOptions {
        self.decode
    }

    pub fn set_decode(&mut self, d: DecodeOptions) {
        self.decode = d;
        coerce_serial(self);
    }

    /// Menu PROBE factor of channel `ch` (`PROBE_FACTOR`): BNC volts (current probe: BNC volts of the probe's mV/A
    /// scale) x this = probe-tip volts (amperes); the readouts' micro-unit counts follow the same product.
    #[inline(never)] // called from many screen sites (size: one copy)
    pub fn probe_factor(&self, ch: usize) -> u16 {
        PROBE_FACTOR[(self.get([Setting::Ch1Probe, Setting::Ch2Probe][ch & 1]) as usize).min(PROBE_FACTOR.len() - 1)]
    }

    /// Channel `ch` has a current probe (menu PROBE options 1 mV/A .. 1 V/A): its levels read in amperes.
    #[inline(never)] // called from many screen sites (size: one copy)
    pub fn probe_amp(&self, ch: usize) -> bool {
        self.get([Setting::Ch1Probe, Setting::Ch2Probe][ch & 1]) >= PROBE_AMP_FIRST
    }

    /// The probe factor of `ch` tagged with its unit (`AMP` set for a current probe): the readout paths' form.
    #[inline(never)] // called from many screen sites (size: one copy)
    pub fn probe_tag(&self, ch: usize) -> u16 {
        let opt = self.get([Setting::Ch1Probe, Setting::Ch2Probe][ch & 1]).min(PROBE_FACTOR.len() as u8 - 1);
        PROBE_FACTOR[opt as usize] | if opt >= PROBE_AMP_FIRST { AMP } else { 0 }
    }

    /// The acquisition choices of the values (`choices`).
    /// Math on forces both channels on (chan_math::ch_on_with_math: the stream reads both lanes), the depth
    /// coerced again for two channels.
    pub fn choices(&self) -> MenuChoices {
        self.choices_of(&self.values)
    }

    /// The acquired channels of `choices` (`MenuChoices::on`: the Switch values, both with Math on) without building
    /// the whole choice set: the menu draw path reads it every pass (Low-pass corner labels), `choices_of` is cold.
    pub fn acq_on(&self) -> [bool; 2] {
        let on = [self.get(Setting::Ch1Switch) == 0, self.get(Setting::Ch2Switch) == 0]; // On, Off
        crate::chan_math::ch_on_with_math(on, self.math() != 0)
    }

    /// `choices` of other menu values under this record's runtime options (decode, invert, segments, Math): the one
    /// builder of the acquisition choices, the key path (`choices`) and the SCPI menu write (values staged in the
    /// message, not yet in the record) both use it, so the Math coercion applies on both.
    #[cfg_attr(target_os = "none", optimize(size))] // cold: runs per key press, SCPI message or settings load, never per pass
    pub fn choices_of(&self, values: &[u8; SETTINGS]) -> MenuChoices {
        let mut c = choices(values);
        if c.trig_qual.kind == crate::acq::TrigKind::Serial {
            // the serial rows follow the decode options (0 for every mode but Serial)
            // and the value's meaning: CAN std = 11 bits, ext (caps [3]) 29; I2C = 7-bit address + R/W; Data
            // (CAN / UART / I2C, caps [3]) the data byte
            use decode_menu::Protocol as P;
            let p = decode_menu::protocol(self.decode);
            let get = |s: Setting| values[s as usize];
            let n = c.trig_qual.serial_value().id;
            let ext = p == P::Can && get(Setting::TriggerIdExt) == 1;
            let data = (get(Setting::TriggerDataOn) == 1 && matches!(p, P::Can | P::Uart | P::I2c))
                .then(|| (get(Setting::TriggerByteHi) & 15) << 4 | get(Setting::TriggerByteLo) & 15);
            let v = crate::acq::SerialValue {
                id: match p {
                    P::Can if !ext => n & 0x7FF,
                    P::Can => n,
                    P::I2c => n & 0x7F,
                    _ => n & 0xFF,
                },
                ext,
                data,
                rw: match get(Setting::TriggerRw) {
                    _ if p != P::I2c => None,
                    1 => Some(false),
                    2 => Some(true),
                    _ => None,
                },
            };
            c.trig_qual = c.trig_qual.with_serial(v, self.decode, self.trig_serial2()).with_serial_rev12(self.serial_rev12());
        }
        c.invert = [self.invert(0) == 1, self.invert(1) == 1];
        c.segments = self.seg_choice();
        if self.math() != 0 {
            c.on = crate::chan_math::ch_on_with_math(c.on, true);
            c.depth = coerce_depth(c.on, c.depth, c.mode.is_peak());
        }
        c
    }

    /// The Trigger menu values of a Setup's trigger fields (the inverse of `choices` for the trigger rows): an autoset
    /// chose them; the Setup is then derived from these values again (`put_choices`).
    pub fn set_trigger(&mut self, trig_source: u8, slope: Slope, sweep: Sweep, trig_ac: bool) {
        self.set(Setting::TriggerSource, trig_source & 1);
        self.set(Setting::TriggerSlope, (slope == Slope::Falling) as u8);
        self.set(Setting::TriggerMode, match sweep {
            Sweep::Auto => 0,
            Sweep::Normal => 1,
            Sweep::Single => 2,
        });
        self.set(Setting::TriggerCoupling, trig_ac as u8);
    }
}

#[cfg(test)]
mod probe_tests {
    use super::*;

    #[test]
    fn probe_options_map_to_factor_and_unit() {
        let mut u = UserSettings::new();
        assert_eq!((u.probe_factor(0), u.probe_amp(0), u.probe_tag(0)), (10, false, 10));
        let want = [(1, false), (10, false), (1000, true), (100, true), (10, true), (1, true)];
        for (opt, (f, amp)) in want.into_iter().enumerate() {
            u.values[Setting::Ch2Probe as usize] = opt as u8;
            assert_eq!((u.probe_factor(1), u.probe_amp(1)), (f, amp), "option {opt}");
            assert_eq!(tag_factor(u.probe_tag(1)), f);
            assert_eq!(tag_unit(u.probe_tag(1)), if amp { "A" } else { "V" });
        }
        u.values[Setting::Ch2Probe as usize] = 200; // a corrupt record value reads as the last option
        assert_eq!(u.probe_factor(1), 1);
    }
}

#[cfg(test)]
mod measure_mask_tests {
    use super::*;

    /// M1-PAIR-MASK: the mask spans every `Kind` (Gain, Phase, Delay are bits 12-14, Duty bit 15); All lists only the 12 single kinds.
    #[test]
    fn set_measures_keeps_the_pair_type_bits() {
        assert_eq!((MEASURE_KINDS, SINGLE_KINDS), (16, 12));
        let mut u = UserSettings::new();
        for bit in [12u16, 13, 14, 15] {
            u.set_measures(1 << bit);
            assert_eq!(u.measures(), 1 << bit, "bit {bit}");
        }
        u.set_measures(0xFFFF);
        assert_eq!(u.measures(), 0b11_1111, "at most 6, lowest first");
        u.set_measures(0x7000 | 0x0003);
        assert_eq!(u.measures(), 0x7003, "5 types incl. all three pair types");
        u.set_measures(0x8000);
        assert_eq!(u.measures(), 0x8000, "bit 15 is Duty");
    }

    #[test]
    fn show_all_lists_the_twelve_single_kinds() {
        let mut u = UserSettings::new();
        u.set_measures(0x4001);
        u.set_show(3);
        assert_eq!(u.measures_shown(), 0x0FFF);
        u.set_show(1);
        assert_eq!(u.measures_shown(), 0x4001, "On: the chosen, pair type included");
    }
    #[test]
    fn bode_run_and_on_fail_stop_are_separate_bits() {
        let mut u = UserSettings::new();
        u.set_measures(0x4001);
        u.set_show(1);
        u.set_on_fail_stop(true);
        assert!(u.on_fail_stop() && !u.bode_running(), "On fail Stop does not start a Bode sweep");
        assert_eq!((u.measures(), u.measures_shown()), (0x4001, 0x4001), "On fail is no measurement type");
        u.set_measures(0x8001);
        assert!(u.on_fail_stop(), "Duty (bit 15) and On fail do not share a bit");
        u.set_on_fail_stop(false);
        assert_eq!(u.measures(), 0x8001);
        u.set_on_fail_stop(true);
        u.set_measures(0x0002);
        assert!(u.on_fail_stop(), "a Type check keeps On fail");
        u.set_bode_running(true);
        u.set_on_fail_stop(false);
        assert!(u.bode_running() && !u.on_fail_stop(), "Count does not stop the Bode sweep");
        u.set_on_fail_stop(true);
        u.set_bode_running(false);
        assert!(u.on_fail_stop() && !u.bode_running());
        assert_eq!(u.measures(), 0x0002);
    }
}
