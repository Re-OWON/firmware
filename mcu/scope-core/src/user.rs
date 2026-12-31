//! The user's saved choices: the menu option values (`Setting` index -> option index), the chosen
//! automatic measurement types and the Measure > Decode options, in one `UserSettings` the
//! instrument owns; the menu (ui::menu) borrows it for a key or a draw. The saved-settings record
//! holds the values and the measures mask (settings::State), the acquisition `Setup`'s menu fields
//! are derived from it (`put_choices`). The FFT view options are not here: the FFT view config has
//! one owner, the take-run (`fpgamap::take_run`).

use crate::acq::{Slope, Sweep};
use crate::channel::ChannelId;
use crate::decode::{
    self,
    menu::{DecodeOptions, PackedOptions},
};
use crate::fft::{MenuItem, MenuOptions, Source};
use crate::focus::{AcqChoices, MenuChoices, RuntimeChoices};
use crate::hold::HoldMode;
use crate::measure;
use crate::serial_rows::ReadWrite;
use crate::setup::Setup;
use crate::spans::LaneOwner;

mod cold;

/// Menu PROBE options -> factor: 1X, 10X, then the current probes 1 / 10 / 100 / 1000 mV per ampere
/// (A per BNC volt 1000 / 100 / 10 / 1; the same micro-unit counts as the volts).
pub const PROBE_FACTOR: [u16; 6] = [1, 10, 1000, 100, 10, 1];
/// The first PROBE option of a current probe.
pub const PROBE_AMP_FIRST: u8 = 2;

/// The unit the levels of a channel read in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ProbeUnit {
    V,
    /// A current probe.
    A,
}

impl ProbeUnit {
    pub fn text(self) -> &'static str {
        match self {
            ProbeUnit::V => "V",
            ProbeUnit::A => "A",
        }
    }
}

/// The probe of a channel, one of the menu PROBE options: BNC micro-volts x `factor` = micro-`unit`
/// at the probe tip.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Probe(u8); // < PROBE_FACTOR.len(): `of_option` is the only way in

impl Probe {
    pub const X1: Probe = Probe::of_option(0);
    pub const X10: Probe = Probe::of_option(1);
    /// The current probe of factor 1 (1 V/A).
    pub const A1: Probe = Probe::of_option(5);

    /// The probe of menu PROBE option `opt` (`PROBE_FACTOR` order); past the end = the last one.
    pub const fn of_option(opt: u8) -> Probe {
        let last = PROBE_FACTOR.len() as u8 - 1;
        Probe(if opt < last { opt } else { last })
    }

    /// BNC volts (current probe: BNC volts of the probe's mV/A scale) x this = probe-tip volts
    /// (amperes); the readouts' micro-unit counts follow the same product.
    pub fn factor(self) -> u16 {
        PROBE_FACTOR[usize::from(self.0)]
    }

    pub fn unit(self) -> ProbeUnit {
        if self.0 >= PROBE_AMP_FIRST { ProbeUnit::A } else { ProbeUnit::V }
    }

    /// A current probe: the levels read in amperes.
    pub fn amp(self) -> bool {
        self.unit() == ProbeUnit::A
    }
}

/// The probe factor of one channel over that of another, as its power of ten.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ProbeRatio(i8);

impl ProbeRatio {
    pub const ONE: Self = Self(0);

    pub fn of(a: Probe, b: Probe) -> Self {
        Self(a.factor().ilog10() as i8 - b.factor().ilog10() as i8)
    }

    /// The ratio as a fraction.
    pub fn fraction(self) -> (u32, u32) {
        let power = 10u32.pow(self.0.unsigned_abs().into());
        if self.0 < 0 { (1, power) } else { (power, 1) }
    }
}

const _: () = assert!(PROBE_FACTOR[Probe::A1.0 as usize] == 1 && Probe::A1.0 >= PROBE_AMP_FIRST);

listed_enum! {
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
        /// Save > File > Interval (1 s / 10 s / 60 s) of Type Log csv. Its slot is 0 in a record
        /// written without this setting, which reads as 1 s.
        LogInterval,
        ShutdownTime,
        /// Utility > Display > Auto dim (Off / 15 s / 30 s / 60 s without a key, on battery only).
        /// Its slot is 0 in a record written without this setting, which reads as Off.
        AutoDim,
        /// (appended: the record keeps the indices above): trigger type 0 edge, 1 pulse width, 2
        /// timeout, 3 runt, 4 slope, 5 window (acq::TrigKind).
        TriggerType,
        /// 0 = longer than the time, 1 = shorter (pulse width, slope).
        TriggerCondition,
        /// Index into the acq::TRIG_TIME_CLOCKS table (1-2-5, 20 ns .. 20 s; 28 options).
        TriggerTime,
        /// Band around the level: 0.5 / 1 / 2 / 4 div (runt, slope, window).
        TriggerBand,
        /// 0 = off, k = time table entry k - 1 (29 options).
        TriggerHoldoff,
        /// (Appended) the serial trigger's value digits 2 / 1 / 0 (hex nibbles; TRIG > Serial
        /// "Digit 2/1/0"): the CAN ID [11:0] (masked to 11 bits standard), the I2C 7-bit address
        /// (low 7 bits of digits 1 / 0), LIN ID / byte / word in digits 1 / 0. The setup bytes
        /// 33..35 keep these 12 bits.
        TriggerDigit2,
        TriggerDigit1,
        TriggerDigit0,
        /// (Appended) HOR page 3 Low-pass: the acquisition low-pass k 0..=4 (0 = Off; field
        /// `acq_lp` of the row `regs::PEAK`).
        AcqLowPass,
        /// (Appended: a record without them loads them as 0) TRIG > Serial "ID": 0 = Std (11 bit),
        /// 1 = Ext (29 bit, CAN only).
        TriggerIdExt,
        /// The extended CAN ID's digits 3..7 (hex nibbles, digit 7 = 0 / 1: ID [28]); CAN Ext only.
        TriggerDigit3,
        TriggerDigit4,
        TriggerDigit5,
        TriggerDigit6,
        TriggerDigit7,
        /// TRIG > Serial "Data": 0 = Off, 1 = On: CAN data byte 1, UART byte 2, I2C data byte.
        TriggerDataOn,
        /// That data byte, high / low hex nibble.
        TriggerByteHi,
        TriggerByteLo,
        /// TRIG > Serial "R/W" (I2C): 0 = Either, 1 = Write, 2 = Read.
        TriggerRw,
        /// The Measure > Decode options word (`UserSettings::decode`), low / high byte: no menu
        /// item shows them, they are in the values for the saved record. `UserSettings::set_values`
        /// leaves them, `load_decode` takes them.
        DecodeLo,
        DecodeHi,
        /// (Appended: a record without it loads it as 0) bits 16.. of the measures mask, which has
        /// 16 bits in the record's own field (`UserSettings::load_measures`). No menu item shows it
        /// and `UserSettings::set_values` leaves it.
        MeasuresHigh,
        /// (Appended: a record without it loads it as 0) TRIG page 4 "Qualifier": the level of the
        /// other channel the edge trigger asks for, 0 = Off, 1 = High, 2 = Low (acq::OtherLevel).
        TriggerQualifier,
    }
}

pub const SETTINGS: usize = Setting::ALL.len();

/// The options word of a record written without one: Parity index 3 does not exist, so no menu
/// state has this word.
const DECODE_NOT_STORED: u16 = 0xFFFF;

/// The decode options in `values`; None = not stored.
fn decode_of(values: &[u8; SETTINGS]) -> Option<PackedOptions> {
    let w = u16::from_le_bytes([
        values[Setting::DecodeLo as usize],
        values[Setting::DecodeHi as usize],
    ]);
    (w != DECODE_NOT_STORED).then_some(PackedOptions(w))
}

const fn put_decode(values: &mut [u8; SETTINGS], d: Option<PackedOptions>) {
    let w = match d {
        Some(d) => d.0,
        None => DECODE_NOT_STORED,
    };
    [values[Setting::DecodeLo as usize], values[Setting::DecodeHi as usize]] = w.to_le_bytes();
}

/// The menu values a record stored with fewer values gets for the rest: the power-on ones in saved
/// form, the decode options marked as not stored (`UserSettings::load_decode` keeps the ones in
/// force then).
pub fn appended_values() -> [u8; SETTINGS] {
    let mut values = saved_form(UserSettings::default().values());
    put_decode(&mut values, None);
    values
}

/// Number of automatic measurement types (bit k of the measures mask = type k,
/// ui::menu::MEASURE_TYPES): the 12 of one Source and the three CH2-against-CH1 types Gain, Phase,
/// Delay (entries 12-14); tied to `Kind::COUNT`.
pub const MEASURE_KINDS: usize = crate::measure::Kind::COUNT;
const _: () = assert!(MEASURE_KINDS <= 24, "the mask is stored in 16 + 8 bits");
/// The types of one Source (entries 0-11, before the pair types): what the Show = All panel lists.
/// Manual v3-additions / Measure chapter (Stats): "All shows the 12 kinds of the Source in one
/// panel"; Gain, Phase and Delay need the generator and read CH2 against CH1 whatever the Source
/// is, so they join the readout only when chosen.
pub const SINGLE_KINDS: usize = crate::measure::Kind::Gain.index();
const _: () = assert!(
    !crate::measure::Kind::ALL[SINGLE_KINDS - 1].is_pair()
        && crate::measure::Kind::ALL[SINGLE_KINDS].is_pair()
);
/// Most measurement types shown at once (the measure strip's rows, ui::measure_view).
pub const SHOWN_MAX: u32 = 6;

/// The option values read by name (see `options.rs`).
mod options;
/// The pure functions of the stored value bytes (see `values.rs`).
mod values;
pub use options::{AUTO_DIM_OFF, BACKLIGHT_UNLIMITED, CURSOR_NONE, FileKind, SHUTDOWN_UNLIMITED};
pub use values::{
    LENGTH_32K, LENGTH_64K, coerce_length, length_64k_allowed, put_choices, saved_form,
    serial_data_top,
};
use values::{
    OPTION_ON, SWITCH_ON, choices, coerce_serial, coerce_serial_digits, serial_trigger_ok,
    serial_value,
};

/// The Measure Source option index of the Math stream (menu options CH1, CH2, Math).
pub const MEASURE_SOURCE_MATH: u8 = 2;

/// The Measure > Auto > Show panel while Measure is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Panel {
    /// The chosen types.
    Chosen,
    Stats,
    All,
}

/// The user's choices (see the module doc). A record holds `values`, `measures` and (in its Setup)
/// `invert`; the other fields are runtime only and start at the power-on state of `new`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UserSettings {
    /// Option index per `Setting`.
    values: [u8; SETTINGS],
    /// Bits 0..16 of the chosen automatic measurement types (`measures`), the record's field; the
    /// bits above are in `Setting::MeasuresHigh`.
    measures_low: u16,
    /// The Show panel, kept while Measure is off.
    panel: Panel,
    /// The Math option (`chan_math::MATH_OPTIONS` index, 0 = Off).
    math: u8,
    /// The Math LPF cutoff option (`chan_math::CUTOFF_OPTIONS` index).
    math_cutoff: u8,
    /// The Decode menu's event list is shown (`decode::table`).
    decode_list: bool,
    /// Invert per channel.
    invert: [bool; 2],
    /// Measure Trend On.
    trend: bool,
    /// The HOR "Segments" choice (0 = Off, n = 2^n segments, at most `SEG_CHOICE_MAX`);
    /// `SegLp::segments` takes it at a record start.
    segments: u8,
    /// The HOR Hold option.
    hold: HoldMode,
    /// HOR "On fail" while Hold = Mask: true = Stop, false = Count.
    on_fail_stop: bool,
    /// Bode Start, Stop, Points: option indices, below `bode::OPTION_COUNTS`.
    bode: [u8; 3],
    /// The Bode sweep runs.
    bode_running: bool,
    /// A data log runs (the Save > File page shows Stop instead of Start).
    log_running: bool,
    /// SYSTEM/TABLE.BIN differs or is missing (the System page shows Restore).
    table_restore: bool,
    /// The loaded FPGA image has the level qualifier of the edge trigger.
    image_qualifier: bool,
}

/// Why the edge trigger cannot ask for a level of the other channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QualifierRefused {
    /// The FPGA image has no level qualifier.
    Image,
    /// One channel is acquired: the FPGA has no sample of the other one.
    OneChannel,
}

/// System settings `*RST` leaves as they are (SCPI 1999 `*RST`: no communication / display
/// preferences).
const KEPT_ON_RESET: [Setting; 6] = [
    Setting::Brightness,
    Setting::BacklightTime,
    Setting::MenuTime,
    Setting::LogInterval,
    Setting::ShutdownTime,
    Setting::AutoDim,
];

/// Largest Low-pass option index = k of the field `acq_lp` of the row `regs::PEAK` (0 = Off).
pub const ACQ_LP_MAX: u8 = 4;
/// The largest "Segments" choice: 16 segments.
pub const SEG_CHOICE_MAX: u8 = 4;
/// Power-on Bode choices: Start 100 Hz, Stop 100 kHz, Points 100.
const BODE_DEFAULT: [u8; 3] = [1, 2, 1];

/// What `UserSettings::take_lane1` ended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LaneTaken {
    /// The owner that left lane 1, None = it was free. `Fft`: the view is on and its config is not
    /// part of `UserSettings`, so the caller switches it off.
    pub off: Option<LaneOwner>,
    /// A Hold mode went to Normal.
    pub hold_off: bool,
}

impl Default for UserSettings {
    /// `new` out of line, for the callers that run at start or on a menu action only: one copy
    /// instead of one per caller. `reset` keeps the inline `new`.
    #[inline(never)]
    fn default() -> Self {
        Self::new()
    }
}

impl UserSettings {
    /// Power-on state: every value index 0 except the defaults below.
    pub const fn new() -> Self {
        let mut values = [0u8; SETTINGS];
        values[Setting::Brightness as usize] = 9; // 100 %
        values[Setting::BacklightTime as usize] = BACKLIGHT_UNLIMITED;
        values[Setting::MenuTime as usize] = 1; // 10 s
        values[Setting::ShutdownTime as usize] = SHUTDOWN_UNLIMITED;
        values[Setting::Ch1Probe as usize] = 1; // 10X (manual p11: default probe attenuation 10X)
        values[Setting::Ch2Probe as usize] = 1;
        put_decode(&mut values, Some(PackedOptions::DEFAULT));
        UserSettings {
            values,
            measures_low: 0,
            panel: Panel::Chosen,
            math: 0,
            math_cutoff: 0,
            decode_list: false,
            invert: [false; 2],
            trend: false,
            segments: 0,
            hold: HoldMode::Normal,
            on_fail_stop: false,
            bode: BODE_DEFAULT,
            bode_running: false,
            log_running: false,
            table_restore: false,
            image_qualifier: true, // until the image is read: a stored choice stays
        }
    }

    pub fn get(&self, s: Setting) -> u8 {
        self.values[s as usize]
    }

    /// The Measure Source; Math also while the Math item is Off (nothing is measured then: the
    /// readout shows '-').
    pub fn measure_source(&self) -> measure::Source {
        ChannelId::from_index(self.get(Setting::MeasureSource) as usize)
            .map_or(measure::Source::Math, measure::Source::Channel)
    }

    /// The unit of the Math item (1 div, at the probe tip) over `setup`; None = Math Off.
    pub fn math_unit(&self, setup: &crate::setup::Setup) -> Option<crate::chan_math::Unit> {
        crate::chan_math::of_setup(
            self.math_packed(),
            setup,
            ChannelId::each(|c| self.probe(c).factor()),
        )
        .map(|m| m.unit())
    }

    /// The measurement source is the Math stream (Measure Source Math with a Math option on).
    pub fn measure_math(&self) -> bool {
        self.get(Setting::MeasureSource) == MEASURE_SOURCE_MATH && self.math() != 0
    }

    /// Set one value (a menu key, SCPI, loaded settings); the draw clamps an index past the options
    /// to the last option. The callers stay inside the options: the keys step by the item's option
    /// count, loaded settings go through `set_values`, every SCPI word is held by
    /// `every_menu_node_vocabulary_is_within_the_menu_options` (app). A 64K record length that the
    /// channels / acquisition do not allow becomes 32K (`coerce_length`).
    pub fn set(&mut self, s: Setting, v: u8) {
        self.values[s as usize] = v;
        self.normalize();
    }

    /// The rules between the values, applied after every change of them: Acquisition ETS uses the
    /// Hold buffer, so it sets Hold to Normal (`set_hold` is the other direction); Trend beside
    /// channel 2 ends Mask (`mask_needs_lane1`); a refused 64K becomes 32K, a refused Mode Serial
    /// Edge, a refused trigger qualifier Off, a refused trigger source the other channel.
    #[inline(never)] // three callers (size: one copy)
    fn normalize(&mut self) {
        if self.ets() || (self.trend && self.mask_needs_lane1()) {
            self.hold = HoldMode::Normal;
        }
        let math = self.math() != 0;
        coerce_length(&mut self.values, math);
        coerce_serial(self);
        if self.qualifier_refused().is_some() {
            self.values[Setting::TriggerQualifier as usize] = 0;
        }
        if let Some(off) = self.source_refused() {
            self.values[Setting::TriggerSource as usize] = off.other() as u8;
        }
        coerce_serial_digits(self);
    }

    /// All values (index = Setting as usize): the saved-settings record.
    pub fn values(&self) -> [u8; SETTINGS] {
        self.values
    }

    /// `values` by reference.
    pub fn values_ref(&self) -> &[u8; SETTINGS] {
        &self.values
    }

    /// Equal menu values; the values no menu item shows (the Decode options word, `MeasuresHigh`)
    /// are not compared.
    pub fn same_menu(&self, other: &Self) -> bool {
        const MENU: usize = Setting::DecodeLo as usize;
        self.values[..MENU] == other.values[..MENU]
            && self.get(Setting::TriggerQualifier) == other.get(Setting::TriggerQualifier)
    }

    /// The choices of a loaded or recalled state that its menu values do not hold: Invert is in the
    /// stored Setup `s`, Segments are in no record (Off).
    #[cfg_attr(target_os = "none", optimize(size))] // cold: runs per settings load or recall
    pub fn load_setup_choices(&mut self, s: &Setup) {
        self.follow_setup(s);
        self.set_seg_choice(0);
    }

    /// Replace all values (loaded or recalled settings), each clamped to `max` (a record from
    /// another build never leaves an index past the options; ui::menu::value_max). The decode
    /// options and the measurement types stay (`load_decode`, `load_measures`): a remote message
    /// stages them apart from the values.
    pub fn set_values(&mut self, values: &[u8; SETTINGS], max: &[u8; SETTINGS]) {
        let (decode, types) = (decode_of(&self.values), self.get(Setting::MeasuresHigh));
        for (v, (&new, &m)) in self.values.iter_mut().zip(values.iter().zip(max)) {
            *v = new.min(m);
        }
        put_decode(&mut self.values, decode);
        self.values[Setting::MeasuresHigh as usize] = types;
        self.normalize();
    }

    /// The chosen measurement types (bit k = type k), at most `SHOWN_MAX`; one bit per `Kind`.
    pub fn measures(&self) -> u32 {
        u32::from(self.measures_low) | u32::from(self.get(Setting::MeasuresHigh)) << u16::BITS
    }

    /// The types a record holds in its own field; the rest is in `values`.
    pub fn measures_low(&self) -> u16 {
        self.measures_low
    }

    /// The chosen types of a loaded or recalled record: its own field `low` and its `values`.
    #[cfg_attr(target_os = "none", optimize(size))] // cold: runs per settings load or recall
    pub fn load_measures(&mut self, low: u16, values: &[u8; SETTINGS]) {
        let high = values[Setting::MeasuresHigh as usize];
        self.set_measures(u32::from(low) | u32::from(high) << u16::BITS);
    }

    /// The types whose values the readout fetches: the chosen ones (On, Stats), the 12
    /// `SINGLE_KINDS` (All), 0 while Show is Off.
    pub fn measures_shown(&self) -> u32 {
        if self.get(Setting::MeasureOn) == 0 {
            0
        } else if self.panel == Panel::All {
            (1 << SINGLE_KINDS) - 1
        } else {
            self.measures()
        }
    }

    /// Show = Off / On / Stats / All as the menu item reads it (0..=3).
    pub fn show(&self) -> u8 {
        if self.get(Setting::MeasureOn) == 0 { 0 } else { 1 + self.panel as u8 }
    }

    /// Set Show (0..=3; Off keeps the panel choice for the next On).
    pub fn set_show(&mut self, v: u8) {
        self.set(Setting::MeasureOn, u8::from(v != 0));
        self.panel = match v {
            0 => self.panel,
            1 => Panel::Chosen,
            2 => Panel::Stats,
            _ => Panel::All,
        };
    }

    /// Replace the chosen measurement types (a Type list check, loaded or recalled settings): bits
    /// past `MEASURE_KINDS` are dropped and at most `SHOWN_MAX` types stay (lowest bits first), as
    /// Add/Delete would allow.
    #[inline(never)] // one copy for the menu, a command and a load
    #[cfg_attr(target_os = "none", optimize(size))] // off the hot path: size
    pub fn set_measures(&mut self, mask: u32) {
        let mut m = mask & ((1 << MEASURE_KINDS) - 1);
        while m.count_ones() > SHOWN_MAX {
            m &= !(1 << m.ilog2());
        }
        self.measures_low = m as u16;
        self.values[Setting::MeasuresHigh as usize] = (m >> u16::BITS) as u8;
    }

    /// Equal chosen types and Show panel.
    pub fn same_measures(&self, other: &Self) -> bool {
        self.measures() == other.measures() && self.panel == other.panel
    }

    /// The Math option (chan_math::MATH_OPTIONS index, 0 = Off).
    pub fn math(&self) -> u8 {
        self.math
    }

    pub fn set_math(&mut self, v: u8) {
        self.math = if (v as usize) < crate::chan_math::MATH_OPTIONS.count() { v } else { 0 };
        self.normalize();
    }

    /// The Math LPF cutoff option (chan_math::CUTOFF_OPTIONS index); runtime only (not saved); used
    /// while Math is an LPF.
    pub fn math_cutoff(&self) -> u8 {
        self.math_cutoff
    }

    pub fn set_math_cutoff(&mut self, v: u8) {
        self.math_cutoff =
            if (v as usize) < crate::chan_math::CUTOFF_OPTIONS.count() { v } else { 0 };
    }

    /// The Math choice as the take-run keeps it (`chan_math::pack`: option + cutoff; 0 = Off).
    pub fn math_packed(&self) -> u8 {
        crate::chan_math::pack(self.math(), self.math_cutoff())
    }

    /// Measure > Decode page 2 List: the decode event list table is shown (the fw decodes the whole
    /// held record, decode::job::Key::listing). Runtime only (not saved).
    pub fn decode_list(&self) -> bool {
        self.decode_list
    }

    pub fn set_decode_list(&mut self, on: bool) {
        self.decode_list = on;
    }

    /// Channel `c`'s Invert option (0 = Off, 1 = On).
    pub fn invert(&self, c: ChannelId) -> u8 {
        u8::from(self.invert[c.index()])
    }

    pub fn set_invert(&mut self, c: ChannelId, on: bool) {
        self.invert[c.index()] = on;
    }

    /// Measure > Auto > Trend On (the first chosen type's trend owns span lane 1); runtime only.
    pub fn trend(&self) -> bool {
        self.trend
    }

    pub fn set_trend(&mut self, on: bool) {
        self.trend = on;
        self.normalize();
    }

    /// Mask tests channel 2 against its band in lane 1's half of the hold buffer, which is the
    /// Trend ring while Trend is on: the two exclude each other.
    fn mask_needs_lane1(&self) -> bool {
        self.hold == HoldMode::Mask && self.get(Setting::Ch2Switch) == SWITCH_ON
    }

    /// Trend is on with channel 2 on: no Mask test runs.
    pub fn trend_excludes_mask(&self) -> bool {
        self.trend && self.get(Setting::Ch2Switch) == SWITCH_ON
    }

    /// The HOR page 3 "Segments" choice, 0 = Off, n = 2^n segments (0..=`SEG_CHOICE_MAX`); the
    /// effective count is `acq::seg_log2_of` (the menu shows the choice clamped to it). Runtime
    /// only.
    pub fn seg_choice(&self) -> u8 {
        self.segments
    }

    pub fn set_seg_choice(&mut self, n: u8) {
        self.segments = n.min(SEG_CHOICE_MAX);
    }

    /// `set` would store `v` for `s` as it is (a refused 64K, Mode Serial, trigger qualifier or
    /// trigger source becomes another value).
    #[cfg_attr(target_os = "none", optimize(size))] // off the hot path: size
    pub fn allowed(&self, s: Setting, v: u8) -> bool {
        match s {
            Setting::RecordLength => {
                v != LENGTH_64K || length_64k_allowed(&self.values, self.math() != 0)
            }
            Setting::TriggerType => {
                v != crate::acq::TrigKind::Serial as u8 || self.serial_allowed()
            }
            Setting::TriggerQualifier => v == 0 || self.qualifier_refused().is_none(),
            Setting::TriggerSource => self.source_refused().is_none_or(|off| v != off as u8),
            _ => true,
        }
    }

    /// Bode item `item` (0 = Start, 1 = Stop, 2 = Points): its option index.
    pub fn bode(&self, item: usize) -> u8 {
        self.bode[item.min(2)]
    }

    /// Start and Stop (Hz) of the Bode sweep; None = Stop not above Start: Go is refused.
    #[inline(never)] // a menu press, a sweep's tick
    #[cfg_attr(target_os = "none", optimize(size))]
    pub fn bode_range(&self) -> Option<(u32, u32)> {
        crate::bode::range(self.bode[0], self.bode[1])
    }

    /// Sets Bode item `item` to option `v` (clamped to the item's option count).
    pub fn set_bode(&mut self, item: usize, v: u8) {
        let i = item.min(2);
        self.bode[i] = v.min(crate::bode::OPTION_COUNTS[i] - 1);
    }

    /// The Bode sweep runs (the F4 item of Measure > Bode reads Stop); runtime only. The app ends
    /// it (app::bode): last point, Trend off.
    pub fn bode_running(&self) -> bool {
        self.bode_running
    }

    pub fn set_bode_running(&mut self, on: bool) {
        self.bode_running = on;
    }

    /// A data log runs (the F4 item of Save > File with a log Type reads Stop); runtime only.
    pub fn log_running(&self) -> bool {
        self.log_running
    }

    pub fn set_log_running(&mut self, on: bool) {
        self.log_running = on;
    }

    /// SYSTEM/TABLE.BIN holds another calibration or is missing: System page 2 offers Restore;
    /// runtime only (the fw sets it at the boot and after a restore, `*RST` keeps it).
    pub fn table_restore(&self) -> bool {
        self.table_restore
    }

    pub fn set_table_restore(&mut self, on: bool) {
        self.table_restore = on;
    }

    /// HOR page 2 "On fail" while Hold = Mask: false = Count, true = Stop.
    pub fn on_fail_stop(&self) -> bool {
        self.on_fail_stop
    }

    pub fn set_on_fail_stop(&mut self, stop: bool) {
        self.on_fail_stop = stop;
    }

    /// The Hold option (hold::HOLD_OPTIONS index, 0 = Normal).
    pub fn hold(&self) -> u8 {
        self.hold as u8
    }

    pub fn set_hold(&mut self, v: u8) {
        self.hold = HoldMode::of(v);
        // A Hold mode sets Acquisition ETS to Sample (one Hold buffer)
        if self.hold != HoldMode::Normal && self.ets() {
            self.values[Setting::Acquisition as usize] = 0;
        }
        self.trend &= !self.mask_needs_lane1();
    }

    /// Acquisition ETS chosen (hold_ets.rs; the bus runs as Sample: `choices` maps it to
    /// AcqMode::Sample).
    pub fn ets(&self) -> bool {
        crate::acq::AcqChoice::of(self.values[Setting::Acquisition as usize])
            == crate::acq::AcqChoice::Ets
    }

    /// The Measure > Decode options.
    pub fn decode(&self) -> DecodeOptions {
        self.stored_decode().get()
    }

    /// `decode` as its stored word.
    pub fn stored_decode(&self) -> PackedOptions {
        decode_of(&self.values).unwrap_or(PackedOptions::DEFAULT)
    }

    /// The decode options of loaded or recalled `values`, before `set_values` (Mode Serial is
    /// checked against them); a record written without them keeps the ones in force.
    #[cfg_attr(target_os = "none", optimize(size))] // cold: runs per settings load or recall
    pub fn load_decode(&mut self, values: &[u8; SETTINGS]) {
        if let Some(d) = decode_of(values) {
            self.set_decode(d.get());
        }
    }

    /// The menu PROBE of channel `ch`: its factor and the unit of its levels.
    #[inline(never)] // called from many screen sites (size: one copy)
    pub fn probe(&self, ch: ChannelId) -> Probe {
        Probe::of_option(self.get([Setting::Ch1Probe, Setting::Ch2Probe][ch.index()]))
    }

    /// The acquired channels of `choices` (`MenuChoices::on`: the Switch values, both with Math on)
    /// without building the whole choice set: the menu draw path reads it every pass (Low-pass
    /// corner labels), `choices` is cold.
    pub fn acq_on(&self) -> [bool; 2] {
        let on =
            [self.get(Setting::Ch1Switch) == SWITCH_ON, self.get(Setting::Ch2Switch) == SWITCH_ON];
        crate::chan_math::ch_on_with_math(on, self.math() != 0)
    }

    /// The menu's acquisition choices with the choices only this session holds; no FFT view.
    #[cfg_attr(target_os = "none", optimize(size))] // cold as `choices`
    pub fn acq_choices(&self) -> AcqChoices {
        let runtime =
            RuntimeChoices { invert: self.invert, segments: self.seg_choice(), fft: None };
        AcqChoices { menu: self.choices(), runtime }
    }

    /// The menu values of what AUTO chose in its last Setup `s` (the inverse of `choices` for the
    /// trigger rows and the channel coupling): the user Setup is derived from these values again
    /// (`put_choices`). Of the qualifier the type, the holdoff and the level of the other channel
    /// are written.
    pub fn follow_autoset(&mut self, s: &Setup) {
        for (row, ch) in [Setting::Ch1Coupling, Setting::Ch2Coupling].into_iter().zip(s.ch) {
            self.set(row, ch.coupling as u8);
        }
        self.set(Setting::TriggerType, s.trig_qual.kind as u8);
        self.set(Setting::TriggerHoldoff, s.trig_qual.holdoff);
        self.set(Setting::TriggerQualifier, s.trig_qual.other as u8);
        self.set(Setting::TriggerSource, s.trig_source as u8);
        self.set(Setting::TriggerSlope, u8::from(s.slope == Slope::Falling));
        self.set(
            Setting::TriggerMode,
            match s.sweep {
                Sweep::Auto => 0,
                Sweep::Normal => 1,
                Sweep::Single => 2,
            },
        );
        self.set(Setting::TriggerCoupling, u8::from(s.trig_ac));
    }
}

#[cfg(test)]
mod probe_tests {
    use super::*;

    #[test]
    fn probe_options_map_to_factor_and_unit() {
        let mut u = UserSettings::new();
        assert_eq!(u.probe(ChannelId::Ch1), Probe::X10);
        let want = [(1, false), (10, false), (1000, true), (100, true), (10, true), (1, true)];
        for (opt, (f, amp)) in want.into_iter().enumerate() {
            u.values[Setting::Ch2Probe as usize] = opt as u8;
            assert_eq!(
                (u.probe(ChannelId::Ch2).factor(), u.probe(ChannelId::Ch2).amp()),
                (f, amp),
                "option {opt}"
            );
            assert_eq!(u.probe(ChannelId::Ch2).factor(), f);
            assert_eq!(u.probe(ChannelId::Ch2).unit().text(), if amp { "A" } else { "V" });
        }
        // a corrupt record value reads as the last option
        u.values[Setting::Ch2Probe as usize] = 200;
        assert_eq!(u.probe(ChannelId::Ch2).factor(), 1);
    }
}

#[cfg(test)]
mod measure_mask_tests {
    use super::*;

    /// The mask spans every `Kind` (Gain, Phase, Delay are bits 12-14, Duty bit 15, the power kinds
    /// bits 16 and 17); All lists only the 12 single kinds.
    #[test]
    fn set_measures_keeps_the_pair_type_bits() {
        assert_eq!((MEASURE_KINDS, SINGLE_KINDS), (18, 12));
        let mut u = UserSettings::new();
        for bit in [12u32, 13, 14, 15, 16, 17] {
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
        assert_eq!(
            (u.measures(), u.measures_shown()),
            (0x4001, 0x4001),
            "On fail is no measurement type"
        );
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acq::TrigKind;
    use crate::decode::menu::{DecodeItem, Protocol, TriggerProtocol};

    /// The unit of the Math levels per op and probe pair (option 0 = 1X, 5 = 1 V/A).
    #[test]
    fn math_level_unit_follows_the_op_and_both_probes() {
        let unit = |op, probes: [u8; 2]| {
            let mut u = UserSettings::new();
            u.set(Setting::Ch1Probe, probes[0]);
            u.set(Setting::Ch2Probe, probes[1]);
            u.set(Setting::MeasureSource, MEASURE_SOURCE_MATH);
            u.set_math(op);
            assert_eq!(u.level_unit(), u.math_level_unit());
            u.level_unit().text()
        };
        for (op, want) in [
            (1, ["V", "V", "V", "A"]),
            (2, ["V", "V", "V", "A"]),
            (3, ["V^2", "W", "W", "A^2"]),
            (4, ["V", "V", "A", "A"]),
            (5, ["V", "A", "V", "A"]),
        ] {
            assert_eq!([[0, 0], [0, 5], [5, 0], [5, 5]].map(|p| unit(op, p)), want, "op {op}");
        }
    }

    /// No options word a menu or a record sets is the "not stored" word: every u16 through `unpack`
    /// and `set_decode` is stored (Parity index 3 reads as the last option, so `pack` never gives
    /// 0xFFFF).
    #[test]
    fn every_options_word_set_by_the_menu_is_stored() {
        let mut u = UserSettings::new();
        for w in 0..=u16::MAX {
            u.set_decode(DecodeOptions::unpack(w));
            assert!(decode_of(&u.values).is_some(), "word {w:#06x}");
        }
    }

    /// Decode on 1-Wire, NEC, WS2812 or DALI ends Mode Serial and refuses it: they have no byte the
    /// serial trigger could match.
    #[test]
    fn decode_only_protocols_have_no_serial_trigger() {
        let kind = |u: &UserSettings| u.choices().trig_qual.kind;
        for (n, &p) in Protocol::ALL.iter().enumerate() {
            let runs =
                !matches!(p, Protocol::OneWire | Protocol::Nec | Protocol::Ws2812 | Protocol::Dali);
            let want = if runs { TrigKind::Serial } else { TrigKind::Edge };
            let mut u = UserSettings::new();
            u.set(Setting::TriggerType, TrigKind::Serial as u8);
            u.set_decode(DecodeItem::Decode.put(u.decode(), n as u8 + 1));
            assert_eq!(kind(&u), want, "{p:?} chosen in Mode Serial");
            u.set(Setting::TriggerType, TrigKind::Serial as u8);
            assert_eq!(
                (kind(&u), u.serial_allowed()),
                (want, runs),
                "Mode Serial chosen with {p:?}"
            );
            // decode off: the trigger's Protocol item shows UART for them, and that is what runs
            u.set_decode(DecodeItem::Decode.put(u.decode(), 0));
            u.set(Setting::TriggerType, TrigKind::Serial as u8);
            assert_eq!(kind(&u), TrigKind::Serial, "decode off, last {p:?}");
        }
    }

    /// Decode off, Mode Serial, Data On: every protocol the trigger page shows as UART gives the
    /// rows of UART, first byte and data byte, with the Bits it has; Modbus has 8 whatever Bits
    /// says. The top of the value is the top of those bits.
    #[test]
    fn every_protocol_triggered_as_uart_matches_the_uart_byte_pair() {
        let rows = |p: Protocol, bits: u8| {
            let mut u = UserSettings::new();
            u.set_decode(crate::decode::menu::with_protocol(u.decode(), p));
            u.set_decode(DecodeItem::Bits.put(u.decode(), bits));
            for (s, v) in [
                (Setting::TriggerType, TrigKind::Serial as u8),
                (Setting::TriggerDataOn, OPTION_ON),
                (Setting::TriggerDigit0, 5),
                (Setting::TriggerDigit1, 0xA),
                (Setting::TriggerByteHi, 4),
                (Setting::TriggerByteLo, 1),
            ] {
                u.set(s, v);
            }
            let c = u.choices();
            let rows =
                crate::serial_rows::trigger_rows(c.trig_decode.get(), c.trig_qual.serial_value());
            (rows, serial_data_top(u.decode(), false))
        };
        let (uart, uart7) = (rows(Protocol::Uart, 0), rows(Protocol::Uart, 1));
        assert_eq!((uart.1, uart7.1), (255, 127));
        assert_ne!(uart.0, uart7.0);
        for p in Protocol::ALL.iter().copied().filter(|p| p.trigger() == TriggerProtocol::Uart) {
            assert_eq!(rows(p, 0), uart, "{p:?}, 8 bits");
            let want = if p == Protocol::Modbus { uart } else { uart7 };
            assert_eq!(rows(p, 1), want, "{p:?}, 7 bits");
        }
    }
}

#[cfg(test)]
mod exclusion_tests {
    use super::*;
    use crate::acq::Depth;
    use crate::hold::{ACQ_ETS, HOLD_OPTIONS};

    /// `steps` random changes through every writer of the choices; `check` sees the record and the
    /// FFT view's options after each one.
    fn random_changes(steps: u32, mut check: impl FnMut(&UserSettings, MenuOptions, &str)) {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut rnd = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as u8
        };
        // the settings the rules read, with their option counts
        let ruled = [
            (Setting::Ch1Switch, 2),
            (Setting::Ch2Switch, 2),
            (Setting::Acquisition, ACQ_ETS as usize + 1),
            (Setting::RecordLength, LENGTH_64K as usize + 1),
            (Setting::TriggerType, crate::acq::TrigKind::Serial as usize + 1),
            (Setting::TriggerQualifier, crate::acq::OtherLevel::Low as usize + 1),
        ];
        let mut u = UserSettings::new();
        let mut fft: MenuOptions = 0;
        // as the menu and the console do it: a choice that shows on lane 1 takes it, a view that
        // must end goes off
        let take = |u: &mut UserSettings, owner, fft: &mut MenuOptions| {
            if u.take_lane1(owner, *fft).off == Some(LaneOwner::Fft) {
                *fft = MenuItem::OnOff.put(*fft, 0);
            }
        };
        for step in 0..steps {
            let what = match rnd(8) {
                0 => {
                    let mut v = u.values();
                    for (s, n) in ruled {
                        v[s as usize] = rnd(n);
                    }
                    u.set_values(&v, &[u8::MAX; SETTINGS]);
                    "set_values"
                }
                1 => {
                    // refused while the FFT view shows CH1+CH2
                    if MenuItem::OnOff.get(fft) == 0 || MenuItem::Source.get(fft) != 3 {
                        u.set_hold(rnd(HOLD_OPTIONS.count()));
                    }
                    "set_hold"
                }
                5 => {
                    u.set_trend(!u.trend());
                    if u.trend() {
                        take(&mut u, LaneOwner::Trend, &mut fft);
                    }
                    "set_trend"
                }
                6 => {
                    let source = if u.math() != 0 { rnd(4) } else { [0, 1, 3][rnd(3) as usize] };
                    fft = MenuItem::Source.put(MenuItem::OnOff.put(fft, rnd(2)), source);
                    if MenuItem::OnOff.get(fft) == 1 {
                        take(&mut u, LaneOwner::Fft, &mut fft);
                    }
                    "FFT view"
                }
                2 => {
                    u.set_math(rnd(crate::chan_math::MATH_OPTIONS.count()));
                    if u.math() != 0 {
                        take(&mut u, LaneOwner::Math, &mut fft);
                    } else if MenuItem::Source.get(fft) == 2 {
                        fft = MenuItem::Source.put(fft, 0);
                    }
                    "set_math"
                }
                3 => {
                    let word = u16::from_le_bytes([rnd(256), rnd(256)]);
                    u.set_decode(DecodeOptions::unpack(word));
                    "set_decode"
                }
                7 => {
                    u.set_image_qualifier(rnd(4) != 0);
                    "set_image_qualifier"
                }
                _ => {
                    let (s, n) = ruled[rnd(ruled.len()) as usize];
                    u.set(s, rnd(n));
                    "set"
                }
            };
            check(&u, fft, &std::format!("step {step} ({what})"));
        }
    }

    /// ETS and a Hold mode share one buffer: whatever is changed, never both.
    #[test]
    fn ets_never_stays_with_a_hold_mode() {
        random_changes(20_000, |u, _, at| {
            assert!(!u.ets() || u.hold() == 0, "{at}: ETS with Hold {}", u.hold());
        });
    }

    /// Trend takes channel 2 out of a Mask test: with channel 2 on never both, whatever is changed.
    #[test]
    fn mask_never_leaves_out_channel_2() {
        let mut both = 0;
        random_changes(20_000, |u, _, at| {
            let mask = u.hold() == HoldMode::Mask as u8;
            assert!(!(mask && u.trend_excludes_mask()), "{at}: Mask beside Trend, channel 2 on");
            both += u32::from(mask && u.trend());
        });
        assert!(both > 0, "with channel 2 off they stay together");
    }

    /// Values that choose ETS (a remote menu write, a recalled setup) win over the Hold mode in
    /// force; any other values keep it.
    #[test]
    fn loaded_ets_sets_hold_to_normal() {
        let max = [u8::MAX; SETTINGS];
        let mut u = UserSettings::new();
        u.set_hold(1);
        let mut v = u.values();
        v[Setting::Acquisition as usize] = 1;
        u.set_values(&v, &max);
        assert_eq!(u.hold(), 1, "Peak keeps Hold");
        v[Setting::Acquisition as usize] = ACQ_ETS;
        u.set_values(&v, &max);
        assert_eq!((u.ets(), u.hold()), (true, 0));
    }
    /// The stored record length is the one that runs: 64K only with one acquired channel (Math
    /// acquires both) and no Peak.
    #[test]
    fn stored_length_is_the_acquired_length() {
        random_changes(20_000, |u, _, at| {
            let on = u.acq_on();
            let k64 = u.get(Setting::RecordLength) == LENGTH_64K;
            assert!(!k64 || u.math() == 0, "{at}: 64K with Math on");
            assert!(!k64 || on[0] != on[1], "{at}: 64K with channels {on:?}");
            assert_eq!(choices(&u.values()).depth, u.choices().depth, "{at}");
            assert!(!k64 || !u.choices().mode.is_peak(), "{at}: 64K with Peak");
            // the Setup that runs gets the stored length: 64K exactly when it is stored
            let mut run = crate::setup::Setup::default();
            values::put_choices(&mut run, &u.acq_choices());
            assert_eq!(run.depth == crate::acq::Depth::K64, k64, "{at}: depth {:?}", run.depth);
        });
    }

    /// Mode Serial is stored only while it can run.
    #[test]
    fn stored_mode_serial_can_run() {
        random_changes(20_000, |u, _, at| {
            let serial = u.get(Setting::TriggerType) == crate::acq::TrigKind::Serial as u8;
            assert!(
                !serial || u.serial_allowed(),
                "{at}: channels {:?}, decode {:#x}",
                u.acq_on(),
                u.decode().pack()
            );
        });
    }

    /// The trigger qualifier is stored only while both channels are acquired on an image that has
    /// it; what `allowed` promises is what `set` stores.
    #[test]
    fn stored_qualifier_can_run() {
        let mut set = 0;
        random_changes(20_000, |u, _, at| {
            let value = u.get(Setting::TriggerQualifier);
            let can_run = u.image_qualifier && u.acq_on() == [true; 2];
            assert!(
                value == 0 || can_run,
                "{at}: channels {:?}, image {}",
                u.acq_on(),
                u.image_qualifier
            );
            set += u32::from(value != 0);
            for v in 0..3 {
                let mut next = *u;
                next.set(Setting::TriggerQualifier, v);
                let stored = next.get(Setting::TriggerQualifier) == v;
                assert_eq!(stored, u.allowed(Setting::TriggerQualifier, v), "{at}: {v}");
            }
        });
        assert!(set > 100, "the walk sets the qualifier: {set}");
    }

    /// Math acquires a channel whose Switch is Off, so an I2C serial trigger runs then; it ends
    /// with Math.
    #[test]
    fn math_lends_the_serial_trigger_its_clock_channel() {
        let serial = crate::acq::TrigKind::Serial as u8;
        let i2c = decode::menu::Protocol::ALL
            .iter()
            .position(|&p| p == decode::menu::Protocol::I2c)
            .unwrap();
        let mut u = UserSettings::new();
        u.set_decode(decode::menu::DecodeItem::Decode.put(u.decode(), i2c as u8 + 1));
        u.set(Setting::Ch2Switch, 1);
        u.set(Setting::TriggerType, serial);
        assert_eq!(u.get(Setting::TriggerType), 0, "CH2 is not acquired");
        u.set_math(1);
        u.set(Setting::TriggerType, serial);
        assert_eq!((u.get(Setting::TriggerType), u.choices().on), (serial, [true; 2]));
        u.set_math(0);
        assert_eq!(u.get(Setting::TriggerType), 0);
    }

    /// Lane 1 has at most one owner (the FFT view of the Math stream is one with Math), and the FFT
    /// view of CH1+CH2 runs without a Hold mode.
    #[test]
    fn lane_1_has_one_owner() {
        random_changes(20_000, |u, fft, at| {
            let (on, source) = (MenuItem::OnOff.get(fft) == 1, MenuItem::Source.get(fft));
            let math = u.math() != 0 && !(on && source == 2);
            let owners = u8::from(u.trend()) + u8::from(math) + u8::from(on);
            assert!(
                owners <= 1,
                "{at}: Trend {}, Math {}, FFT {on} source {source}",
                u.trend(),
                u.math()
            );
            assert!(
                !(on && source == 3 && u.hold() != 0),
                "{at}: FFT of CH1+CH2 with Hold {}",
                u.hold()
            );
        });
    }

    /// Math on at 64K stores 32K; Math off again keeps it, as a channel switched off again does.
    #[test]
    fn math_on_stores_32k() {
        let mut u = UserSettings::new();
        u.set(Setting::Ch2Switch, 1);
        u.set(Setting::RecordLength, LENGTH_64K);
        // the HDS2202 has no 64K: the choice is 32K at once
        let chosen = if crate::is_hds2202() { Depth::K32 } else { Depth::K64 };
        assert_eq!(u.choices().depth, chosen);
        u.set_math(1);
        assert_eq!((u.get(Setting::RecordLength), u.choices().depth), (LENGTH_32K, Depth::K32));
        u.set(Setting::RecordLength, LENGTH_64K);
        assert_eq!(u.get(Setting::RecordLength), LENGTH_32K, "refused while Math is on");
        u.set_math(0);
        assert_eq!(u.get(Setting::RecordLength), LENGTH_32K);
    }
}
