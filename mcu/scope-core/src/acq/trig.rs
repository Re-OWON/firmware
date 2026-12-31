//! The trigger of the acquisition: edge, pulse, video and serial kinds, the qualifier, the serial
//! trigger word and the times / levels the trigger registers take.

use super::{PackedOptions, Sweep, one_two_five};
use crate::channel::ChannelId;
use crate::decode::menu::DecodeOptions;
use crate::fe::{RANGE_MIN, vdiv_uv};

/// Edge trigger hysteresis in ADC codes (`edge_hyst`).
pub const TRIG_HYST: i16 = 12;
/// The same at 10 mV/div without the bandwidth limit, where the noise is largest: a slow edge stays
/// near the level for many samples, and with less hysteresis the noise alone passes both
/// thresholds there, so the trigger fires on the edge of the other direction.
const TRIG_HYST_NOISY: i16 = 24;

/// Edge trigger hysteresis of a channel at `range` with its bandwidth limit on or off (`bw_limit`).
pub const fn edge_hyst(range: u8, bw_limit: bool) -> i16 {
    if range == RANGE_MIN && !bw_limit { TRIG_HYST_NOISY } else { TRIG_HYST }
}

/// Above the height of a record of the noise alone, in codes: a lower record shows no signal, and
/// with a smaller hysteresis the noise alone passes both thresholds on a slow edge.
#[inline(never)] // three callers: one copy
const fn noise_height(range: u8, bw_limit: bool) -> u8 {
    const MV_20: u8 = RANGE_MIN + 1;
    const MV_50: u8 = RANGE_MIN + 2;
    const MV_100: u8 = RANGE_MIN + 3;
    match range {
        0..MV_50 if bw_limit => 12,
        0..MV_20 => 29,
        MV_20 => 17,
        MV_50 => 8,
        MV_100 => 6,
        _ => 5,
    }
}

/// The two thresholds of a channel against the set level, in ADC codes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hyst {
    /// From one threshold to the other.
    pub codes: i8,
    /// The part of it that lies past the level (0 = the edge triggers at the level).
    pub past: i8,
}

impl Hyst {
    /// For any signal: `edge_hyst` before the level.
    pub const fn full(range: u8, bw_limit: bool) -> Self {
        Hyst { codes: edge_hyst(range, bw_limit) as i8, past: 0 }
    }

    /// For a signal whose record is `height` codes tall, its noise included. A low one, half of
    /// whose height is less than `edge_hyst` or the noise, gets that half, at least the noise,
    /// around the level, so that it passes both thresholds with the level at its middle: where the
    /// noise is as tall as the signal, with its help. A noisy signal looks taller and gets more.
    pub fn of_height(range: u8, bw_limit: bool, height: u8) -> Self {
        let full = Self::full(range, bw_limit);
        let (half, noise) = (height / 2, noise_height(range, bw_limit)); // at most 127
        if half >= noise.max(full.codes as u8) {
            return full;
        }
        let codes = half.max(noise) as i8;
        Hyst { codes, past: codes / 2 }
    }
}

/// The height of the signal in one record, its noise included.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecordHeight {
    /// The range of the record.
    pub range: u8,
    pub codes: u8,
    /// The record reaches an end of the codes: the signal is at least so tall.
    pub clipped: bool,
}

impl RecordHeight {
    /// None for a record of the noise alone.
    pub fn of(range: u8, bw_limit: bool, codes: u8, clipped: bool) -> Option<Self> {
        (codes >= noise_height(range, bw_limit)).then_some(Self { range, codes, clipped })
    }
}

/// The height that the records of a channel show, for its hysteresis (`Hyst::of_height`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Height {
    /// As the record showed it that set it (`at` converts it for another range).
    seen: RecordHeight,
    /// Records in a row that were lower.
    lower: u8,
}

impl Height {
    /// So many lower records in a row lower the height: a burst that some records miss keeps it.
    const LOWER_RECORDS: u8 = 4;

    /// `last` after a record that shows a signal as tall as `seen`. It stays within
    /// `MEAN_DEAD_BAND`, so that a noisy height does not move the thresholds. After a Trigger
    /// Force (`forced`) a lower one counts at once: without a trigger no other follows it.
    pub fn after(last: Option<Self>, seen: RecordHeight, forced: bool) -> Self {
        let new = Height { seen, lower: 0 };
        let Some(kept) = last.filter(|k| k.seen.range == seen.range) else { return new };
        let by = i16::from(seen.codes) - i16::from(kept.seen.codes);
        if by > MEAN_DEAD_BAND {
            new
        } else if by >= -MEAN_DEAD_BAND {
            Height { seen: RecordHeight { codes: kept.seen.codes, ..seen }, lower: 0 }
        } else if !forced && kept.lower + 1 < Self::LOWER_RECORDS {
            Height { lower: kept.lower + 1, ..kept }
        } else {
            new
        }
    }

    /// Codes of a height that are the noise of the front end: no V/div changes them.
    const OWN_NOISE: u32 = 2;

    /// The height in codes at `range`: at another V/div than the one it was seen at, the same
    /// signal and its own noise in the codes of that one. None where the noise of that range hides
    /// it, and at a larger V/div for a clipped record: the signal can be taller than seen,
    /// and with too small a hysteresis its noise triggers on both edges.
    pub fn at(&self, range: u8, bw_limit: bool) -> Option<u8> {
        let seen = self.seen;
        if range == seen.range {
            return Some(seen.codes);
        }
        if range > seen.range && seen.clipped {
            return None;
        }
        // at most 255 codes x 10 V in uV: fits
        let signal = u32::from(seen.codes).saturating_sub(Self::OWN_NOISE) * vdiv_uv(seen.range)
            / vdiv_uv(range);
        let codes = (signal + Self::OWN_NOISE).min(u32::from(u8::MAX)) as u8;
        (codes >= noise_height(range, bw_limit)).then_some(codes)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slope {
    Rising = 0,
    Falling = 1,
}

impl Slope {
    /// The number of the value in the console records (a new variant gets the next free one).
    pub const fn wire_code(self) -> u8 {
        self as u8
    }

    /// Every value, in declaration order (the host tools' name table).
    pub const ALL: [Slope; 2] = [Slope::Rising, Slope::Falling];

    /// The variant name: the word of the `SETUP?` text and of `rawrec` records.
    pub const fn name(self) -> &'static str {
        match self {
            Slope::Rising => "Rising",
            Slope::Falling => "Falling",
        }
    }

    /// The value named `name` (the inverse of `name`).
    pub fn from_name(name: &str) -> Option<Slope> {
        Slope::ALL.iter().copied().find(|v| v.name() == name)
    }
}

/// Edge trigger settings as the user sets them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trig {
    /// The channel the trigger watches.
    pub source: ChannelId,
    pub slope: Slope,
    pub sweep: Sweep,
    /// Level relative to the running mean (TRIG_LEVEL_MODE 1) instead of absolute.
    pub relative: bool,
    /// Level in signed ADC codes (absolute, or the offset from the running mean when `relative`).
    pub level: i16,
    /// The level of the other channel, in the same codes.
    pub other_level: i16,
    /// Hysteresis of each channel, CH1 first.
    pub hyst: [Hyst; 2],
    /// Trigger type, condition, time, band and holdoff (default: edge).
    pub qual: TrigQual,
    /// The decode options the serial type matches with (`Setup::trig_decode`).
    pub decode: PackedOptions,
}

/// Trigger type (`regs::TRIG_TYPE` bits [2:0]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum TrigKind {
    #[default]
    Edge = 0,
    /// Pulse width: the time between the slope's edge and the next opposite edge, longer / shorter
    /// than the time.
    Pulse = 1,
    /// Idle (rising slope: low, falling: high) for longer than the time; fires once per idle
    /// stretch.
    Timeout = 2,
    /// A pulse that crosses one threshold of the band and returns without crossing the other (time
    /// ignored).
    Runt = 3,
    /// Transition time through the band, longer / shorter than the time.
    Slope = 4,
    /// Rising slope: the signal leaves the band; falling: it enters it (time ignored).
    Window = 5,
    /// Serial pattern trigger (`regs::TRIG_TYPE` value 6; 7 stays edge): rows `regs::SER_PATTERN`,
    /// `regs::SER_MASK` and `regs::SER_CFG`, `TrigQual::serial`.
    Serial = 6,
}

impl TrigKind {
    /// Type from its setting / row value; 7 and above = edge (the FPGA's reading of 7).
    pub const fn from_index(v: u8) -> Self {
        match v {
            1 => Self::Pulse,
            2 => Self::Timeout,
            3 => Self::Runt,
            4 => Self::Slope,
            5 => Self::Window,
            6 => Self::Serial,
            _ => Self::Edge,
        }
    }

    /// Runt, slope and window use the band around the level instead of the edge hysteresis.
    pub const fn banded(self) -> bool {
        matches!(self, Self::Runt | Self::Slope | Self::Window)
    }
}

/// What the edge trigger asks of the other channel at the edge (`regs::TRIG_TYPE` bits 4 and 5):
/// its level against the trigger level (`Trig::other_level`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum OtherLevel {
    /// Nothing: every edge of the source triggers.
    #[default]
    Any = 0,
    High = 1,
    Low = 2,
}

impl OtherLevel {
    /// The level of its setting value; 3 and above = any.
    pub const fn from_index(v: u8) -> Self {
        match v {
            1 => Self::High,
            2 => Self::Low,
            _ => Self::Any,
        }
    }

    /// Bits 4 (qualifier on) and 5 (wanted level low) of the type word.
    const fn type_bits(self) -> u16 {
        match self {
            Self::Any => 0,
            Self::High => 1 << 4,
            Self::Low => 1 << 4 | 1 << 5,
        }
    }
}

/// The trigger qualifier as the user sets it (Setting TriggerType.. TriggerHoldoff; all 0 = edge).
/// Indices are kept as set; the register words clamp them (`time_clocks`,
/// `holdoff_clocks`, `band_codes`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct TrigQual {
    pub kind: TrigKind,
    /// Condition of pulse width / slope: false = longer than the time, true = shorter
    /// (`regs::TRIG_TYPE` bit 3).
    pub shorter: bool,
    /// Index into `TRIG_TIMES` (20 ns .. 20 s).
    pub time: u8,
    /// Band index 0..3 = 0.5 / 1 / 2 / 4 div (runt, slope, window).
    pub band: u8,
    /// Holdoff index: 0 = off, k = `TRIG_TIMES[k - 1]`.
    pub holdoff: u8,
    /// The wanted level of the other channel (edge only).
    pub other: OtherLevel,
    /// The serial trigger value (`SerialWord`); 0 unless `kind` is Serial. Read it with
    /// `serial_value()`, set it with `with_serial_value`.
    pub serial_word: SerialWord,
}

/// The serial trigger value of `TrigQual` at align 1 (AcqState holds seven copies of Setup, so a
/// wider field type would grow it). A change of it in Mode Serial changes the Setup = a restart
/// that rewrites the rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct SerialWord {
    /// u32 little endian: bits 0..29 the ID / first byte (`SerialValue::id`), 29 ext, 30..32 R/W
    /// (`ReadWrite` as a number).
    id_ext_rw: [u8; 4],
    data: Option<u8>,
}

pub use crate::serial_rows::{ReadWrite, SerialValue};

const SW_ID: u32 = 0x1FFF_FFFF;
const SW_EXT: u32 = 29;
const SW_RW: u32 = 30;

impl SerialWord {
    pub const ZERO: Self = Self { id_ext_rw: [0; 4], data: None };

    pub const fn new(v: SerialValue) -> Self {
        let w = v.id & SW_ID | (v.ext as u32) << SW_EXT | (v.rw as u32) << SW_RW;
        Self { id_ext_rw: w.to_le_bytes(), data: v.data }
    }

    pub const fn value(&self) -> SerialValue {
        let w = u32::from_le_bytes(self.id_ext_rw);
        SerialValue {
            id: w & SW_ID,
            ext: w >> SW_EXT & 1 != 0,
            data: self.data,
            rw: match w >> SW_RW {
                0 => ReadWrite::Either,
                1 => ReadWrite::Write,
                _ => ReadWrite::Read,
            },
        }
    }
}

impl TrigQual {
    pub const EDGE: Self = Self {
        kind: TrigKind::Edge,
        shorter: false,
        time: 0,
        band: 0,
        holdoff: 0,
        other: OtherLevel::Any,
        serial_word: SerialWord::ZERO,
    };

    /// The low 12 bits of the ID / first byte (the saved setup bytes 33..35).
    pub const fn serial(&self) -> u16 {
        (self.serial_word.value().id & 0xFFF) as u16
    }

    pub const fn serial_value(&self) -> SerialValue {
        self.serial_word.value()
    }

    /// The trigger compares the other channel too: the clock lane of I2C / SPI (`decode` = the
    /// options of the serial type) and the level qualifier of the edge type.
    pub const fn reads_other(&self, decode: DecodeOptions) -> bool {
        match self.kind {
            TrigKind::Edge => !matches!(self.other, OtherLevel::Any),
            TrigKind::Serial => decode.protocol.two_lanes(),
            _ => false,
        }
    }

    /// The qualifier with the serial value set.
    pub const fn with_serial_value(mut self, v: SerialValue) -> Self {
        self.serial_word = SerialWord::new(v);
        self
    }
}

/// Period of the core clock (= the 125 MHz capture clock): the trigger timer and SEG_TIME count it.
pub const TRIG_CLOCK_NS: u64 = 8;
/// Entries of the 1-2-5 time table (20 ns .. 20 s).
pub const TRIG_TIMES: usize = 28;
/// Holdoff options: off + every time.
pub const TRIG_HOLDOFFS: usize = TRIG_TIMES + 1;
/// Band options (0.5 / 1 / 2 / 4 div).
pub const TRIG_BANDS: usize = 4;
/// Trigger band per division in ADC codes (one code per pixel, 25 px per division: `trig_level`).
const CODES_PER_DIV: i16 = 25;
/// The band's thresholds stay within +- this code: `TRIG_HYST` past the edge of the screen (4 div).
/// A sample is limited to +-127 before the channel gain, which is below 1.0 on a calibrated
/// instrument: a threshold at the end of the code range is never met. With one channel on, the trim
/// of the ADC halves can end the samples earlier (`Fe::top_code`).
pub const BAND_END: i16 = 4 * CODES_PER_DIV + TRIG_HYST;
const _: () = assert!(2 * BAND_END >= band_codes(TRIG_BANDS as u8 - 1));
/// The inner band of runt and window starts this many codes inside the thresholds (`RUNT_DEPTH`
/// in docs/developer/33-trigger.md): a falling Window trigger fires at its edge.
pub const INNER_BAND: i16 = 4;
/// The running mean may move by this many codes before thresholds placed for it are written again
/// (the first beat judged by a write gives no event). A relative band or arming threshold keeps
/// this distance from the end of the codes, so it is still reached at the end of the dead band.
pub const MEAN_DEAD_BAND: i16 = 4;

/// Time of table index `i` in ns: 1-2-5 from 20 ns (i = 0) to 20 s (i = 27).
pub const fn trig_time_ns(i: usize) -> u64 {
    one_two_five(i + 1, 10)
}

/// ns -> 8 ns timer clocks, rounded half up, at least 2 (the FPGA's minimum time: runt mid-zone).
pub const fn ns_to_clocks(ns: u64) -> u32 {
    let c = (ns + TRIG_CLOCK_NS / 2) / TRIG_CLOCK_NS;
    if c < 2 { 2 } else { c as u32 }
}

const fn time_table() -> [u32; TRIG_TIMES] {
    let mut t = [0u32; TRIG_TIMES];
    let mut i = 0;
    while i < TRIG_TIMES {
        t[i] = ns_to_clocks(trig_time_ns(i));
        i += 1;
    }
    t
}

/// The time table in 8 ns clocks (flash .rodata, 112 B).
pub static TRIG_TIME_CLOCKS: [u32; TRIG_TIMES] = time_table();

/// Timer clocks of time index `i` (clamped to the table).
pub fn time_clocks(i: u8) -> u32 {
    TRIG_TIME_CLOCKS[(i as usize).min(TRIG_TIMES - 1)]
}

/// Holdoff clocks of holdoff index `i`: 0 = off, else the table's entry i - 1 (clamped).
pub fn holdoff_clocks(i: u8) -> u32 {
    if i == 0 { 0 } else { time_clocks(i - 1) }
}

/// Band width in ADC codes of band index `b` (0.5 / 1 / 2 / 4 div, rounded half up: 13 / 25 / 50 /
/// 100; clamped).
pub const fn band_codes(b: u8) -> i16 {
    let b = if b as usize >= TRIG_BANDS { TRIG_BANDS as u8 - 1 } else { b };
    ((CODES_PER_DIV << b) + 1) / 2
}

/// The lowest and the highest level (codes) whose band of index `b` lies within +- `end`.
pub const fn band_levels(b: u8, end: i16) -> [i16; 2] {
    let w = band_codes(b);
    [w / 2 - end, end - (w - w / 2)]
}

impl Trig {
    /// The trigger words for a source / slope / sweep / level (thresholds saturated to ADC codes),
    /// for a source whose samples reach every code a level needs.
    pub fn regs(&self) -> TrigRegs {
        self.regs_within(i16::MAX, [0; 2])
    }

    /// The upper and lower threshold of channel `ch`, whose samples end at +- `top_code`
    /// (`Fe::top_code`) and whose running mean is `mean`, which the FPGA adds to a relative level:
    /// the thresholds stay inside the codes with the mean added, whatever the type: a band moves
    /// inwards (one wider than the codes is centred on 0 and never met), and the threshold that
    /// arms the other types is clamped to the codes, with less hysteresis. The set level is not
    /// changed by the mean (the clamp is on the placed words only).
    #[cfg_attr(target_os = "none", optimize(size))] // at a start and at a new mean
    pub fn levels_within(&self, ch: ChannelId, top_code: i16, mean: i16) -> [i16; 2] {
        // a calibration record with a wrong gain can end the samples below the dead band
        let (mean, top) =
            if self.relative { (mean, (top_code - MEAN_DEAD_BAND).max(0)) } else { (0, top_code) };
        let level = if ch == self.source { self.level } else { self.other_level };
        let l = level + mean;
        let q = self.qual;
        let (hi, lo) = if q.kind.banded() {
            // band types: hi - lo = the band always (the slope trigger measures over it), around
            // the level. The set level leaves room for the band (app::controls::clamp_level); the
            // whole band moves inwards where a later mean or the trim of the ADC halves takes it
            // past the codes a sample reaches
            let w = band_codes(q.band);
            let end = top.min(BAND_END).max((w + 1) / 2);
            let [low, high] = band_levels(q.band, end);
            let lo = l.clamp(low, high) - w / 2 - mean;
            let lo = lo.clamp(-128, 127 - w); // both words fit the 8-bit rows
            (lo + w, lo)
        } else {
            // a relative level the mean carries past the codes is never met: hold it at the edge
            let l = if self.relative { l.clamp(-top, top) } else { l };
            let Hyst { codes, past } = self.hyst[ch.index()];
            let (codes, past) = (i16::from(codes), i16::from(past));
            let (above, below) = match self.slope {
                Slope::Rising => (past, codes - past),
                Slope::Falling => (codes - past, past),
            };
            ((l + above).min(l.max(top)) - mean, (l - below).max(l.min(-top)) - mean)
        };
        [hi.clamp(-128, 127), lo.clamp(-128, 127)]
    }

    /// `regs` with the thresholds of `levels_within`: the source channel's with its own mean
    /// (`means`: the running mean of each channel, CH1 first), the other lane's (`clock_hi`,
    /// `clock_lo`) with the mean of the other channel, which the FPGA adds to that lane's words.
    #[cfg_attr(target_os = "none", optimize(size))] // at a start and at a new mean
    pub fn regs_within(&self, top_code: i16, means: [i16; 2]) -> TrigRegs {
        let levels = |ch: ChannelId| self.levels_within(ch, top_code, means[ch.index()]);
        let [hi, lo] = levels(self.source);
        let [clock_hi, clock_lo] = levels(self.source.other());
        let q = self.qual;
        let ch2 = self.source == ChannelId::Ch2;
        let other = if q.kind == TrigKind::Edge { q.other } else { OtherLevel::Any };
        TrigRegs {
            source: u16::from(ch2),
            slope: u16::from(self.slope == Slope::Falling),
            sweep: self.sweep as u16,
            level_mode: u16::from(self.relative),
            hi: hi as u16,
            lo: lo as u16,
            clock_hi: clock_hi as u16,
            clock_lo: clock_lo as u16,
            time: time_clocks(q.time),
            holdoff: holdoff_clocks(q.holdoff),
            kind: q.kind as u16
                | u16::from(q.shorter && matches!(q.kind, TrigKind::Pulse | TrigKind::Slope)) << 3
                | other.type_bits(),
            serial: q.serial_word,
            decode: self.decode,
            uses_other: q.reads_other(self.decode.get()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrigRegs {
    pub source: u16,
    pub slope: u16,
    pub sweep: u16,
    pub level_mode: u16,
    /// Upper and lower threshold (ADC codes) of the source channel (`source`: 0 = CH1, 1 = CH2).
    pub hi: u16,
    pub lo: u16,
    /// The words of the other channel (the clock lane of I2C / SPI, the qualifier's): its level
    /// (`Trig::other_level`) placed for that channel's own mean and hysteresis.
    pub clock_hi: u16,
    pub clock_lo: u16,
    /// Trigger time (`regs::TRIG_TIME`) and holdoff (`regs::TRIG_HOLDOFF`) in 8 ns clocks; type
    /// word (`regs::TRIG_TYPE`:
    /// [2:0] type, [3] condition shorter, set for pulse width / slope only, [4] and [5] the level
    /// of the other channel, set for edge only).
    pub time: u32,
    pub holdoff: u32,
    pub kind: u16,
    /// Serial value (`TrigQual::serial_word`) and decode options (`Setup::trig_decode`); the bus
    /// write derives the rows (`scope_core::serial_rows::trigger_rows`).
    pub serial: SerialWord,
    pub decode: PackedOptions,
    /// The trigger reads the other channel (`TrigQual::reads_other`): its words are written.
    pub uses_other: bool,
}

/// Trigger level in ADC codes from the screen level `level` (pixels above the source channel's GND
/// marker) and that channel's position `pos` (pixels). The offset DAC moves the channel by `pos` in
/// the analog path at one ADC code per pixel, so the result is their sum, clamped to the signed
/// 8-bit range.
pub fn trig_level(pos: i32, level: i32) -> i16 {
    (pos + level).clamp(-128, 127) as i16
}
