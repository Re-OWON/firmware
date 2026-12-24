//! The trigger of the acquisition: edge, pulse, video and serial kinds, the qualifier, the serial
//! trigger word and the times / levels the trigger registers take.

use super::{DecodeOptions, Sweep, TRIG_HYST, one_two_five};
use crate::channel::ChannelId;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Slope {
    Rising,
    Falling,
}

impl Slope {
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
    /// 0 = CH1, 1 = CH2.
    pub source: ChannelId,
    pub slope: Slope,
    pub sweep: Sweep,
    /// Level relative to the running mean (TRIG_LEVEL_MODE 1) instead of absolute.
    pub relative: bool,
    /// Level in signed ADC codes (absolute, or the offset from the running mean when `relative`).
    pub level: i16,
    /// Trigger type, condition, time, band and holdoff (default: edge, as before).
    pub qual: TrigQual,
}

/// Trigger type (FPGA row 0x3F bits [2:0]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum TrigKind {
    #[default]
    Edge = 0,
    /// Pulse width: the time between the slope's edge and the next opposite edge, longer / shorter
    /// than the time.
    Pulse = 1,
    /// No edge of the slope for the time (fires once per idle stretch).
    Timeout = 2,
    /// A pulse that crosses one threshold of the band and returns without crossing the other (time
    /// ignored).
    Runt = 3,
    /// Transition time through the band, longer / shorter than the time.
    Slope = 4,
    /// Rising slope: the signal leaves the band; falling: it enters it (time ignored).
    Window = 5,
    /// Serial pattern trigger (row 0x3F value 6; 7 stays edge): rows 0x40 / 0x44 / 0x48,
    /// `TrigQual::serial`.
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

/// The trigger qualifier as the user sets it (Setting TriggerType.. TriggerHoldoff; all 0 = edge,
/// today's trigger). Indices are kept as set; the register words clamp them (`time_clocks`,
/// `holdoff_clocks`, `band_codes`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct TrigQual {
    pub kind: TrigKind,
    /// Condition of pulse width / slope: false = longer than the time, true = shorter (row 0x3F
    /// bit 3).
    pub shorter: bool,
    /// Index into `TRIG_TIMES` (20 ns .. 20 s).
    pub time: u8,
    /// Band index 0..3 = 0.5 / 1 / 2 / 4 div (runt, slope, window).
    pub band: u8,
    /// Holdoff index: 0 = off, k = `TRIG_TIMES[k - 1]`.
    pub holdoff: u8,
    /// The serial trigger value, the decode options (`SerialWord`); 0 unless `kind`
    /// is Serial. Read it with `serial_value()` / `serial_opts()`, set it with `with_serial`.
    pub serial_word: SerialWord,
}

/// The serial trigger carriage of `TrigQual` (u64 little endian, align 1: AcqState holds seven
/// copies of Setup, so a wider field type would grow it): bits 0..29 the ID / first byte
/// (`SerialValue::id`), 29 ext, 30 data on, 31..39 the data byte, 39..41 R/W (0 either, 1 write, 2
/// read), 41..57 the Measure > Decode options (`DecodeOptions::pack`). A change of any of them in
/// Mode Serial changes the Setup = a restart that rewrites the rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct SerialWord(pub [u8; 8]);

pub use crate::serial_rows::{ReadWrite, SerialValue};

const SW_EXT: u32 = 29;
const SW_DATA_ON: u32 = 30;
const SW_DATA: u32 = 31;
const SW_RW: u32 = 39;
const SW_OPTS: u32 = 41;

impl SerialWord {
    pub const ZERO: Self = Self([0; 8]);

    const fn bits(&self) -> u64 {
        u64::from_le_bytes(self.0)
    }

    /// The word of value `v`, decode options `opts`.
    pub const fn new(v: SerialValue, opts: DecodeOptions) -> Self {
        let w = Self::of_value(v).bits() | (opts.pack() as u64) << SW_OPTS;
        Self(w.to_le_bytes())
    }

    /// The word of value `v` alone, the option bits 0.
    const fn of_value(v: SerialValue) -> Self {
        let data = match v.data {
            Some(b) => 1 << SW_DATA_ON | (b as u64) << SW_DATA,
            None => 0,
        };
        Self(
            ((v.id as u64 & 0x1FFF_FFFF)
                | (v.ext as u64) << SW_EXT
                | data
                | (v.rw as u64) << SW_RW)
                .to_le_bytes(),
        )
    }

    pub const fn value(&self) -> SerialValue {
        let w = self.bits();
        SerialValue {
            id: (w & 0x1FFF_FFFF) as u32,
            ext: w >> SW_EXT & 1 != 0,
            data: if w >> SW_DATA_ON & 1 != 0 { Some((w >> SW_DATA) as u8) } else { None },
            rw: match w >> SW_RW & 3 {
                0 => ReadWrite::Either,
                1 => ReadWrite::Write,
                _ => ReadWrite::Read,
            },
        }
    }

    pub const fn opts(&self) -> DecodeOptions {
        DecodeOptions::unpack((self.bits() >> SW_OPTS) as u16)
    }
}

impl TrigQual {
    pub const EDGE: Self = Self {
        kind: TrigKind::Edge,
        shorter: false,
        time: 0,
        band: 0,
        holdoff: 0,
        serial_word: SerialWord::ZERO,
    };

    /// The low 12 bits of the ID / first byte (the saved setup bytes 33..35).
    pub const fn serial(&self) -> u16 {
        (self.serial_word.value().id & 0xFFF) as u16
    }

    pub const fn serial_value(&self) -> SerialValue {
        self.serial_word.value()
    }

    pub const fn serial_opts(&self) -> DecodeOptions {
        self.serial_word.opts()
    }

    /// The qualifier with the serial value set and no decode options yet
    /// (`UserSettings::choices` adds them).
    pub const fn with_serial_value(mut self, v: SerialValue) -> Self {
        self.serial_word = SerialWord::of_value(v);
        self
    }

    /// The qualifier with the serial value and decode options set.
    pub const fn with_serial(mut self, v: SerialValue, opts: DecodeOptions) -> Self {
        self.serial_word = SerialWord::new(v, opts);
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

impl Trig {
    /// The trigger words for a source / slope / sweep / level (hysteresis `TRIG_HYST`, thresholds
    /// saturated to ADC codes).
    pub fn regs(&self) -> TrigRegs {
        let l = self.level;
        let q = self.qual;
        let (hi, lo) = if q.kind.banded() {
            // band types: hi = level + half band, lo = level - half band (hi - lo = the band)
            let w = band_codes(q.band);
            (l + (w - w / 2), l - w / 2)
        } else {
            match self.slope {
                Slope::Rising => (l, l - TRIG_HYST),
                Slope::Falling => (l + TRIG_HYST, l),
            }
        };
        let ch2 = self.source == ChannelId::Ch2;
        TrigRegs {
            source: u16::from(ch2),
            slope: u16::from(self.slope == Slope::Falling),
            sweep: self.sweep as u16,
            level_mode: u16::from(self.relative),
            hi: hi.clamp(-128, 127) as u16,
            lo: lo.clamp(-128, 127) as u16,
            time: time_clocks(q.time),
            holdoff: holdoff_clocks(q.holdoff),
            kind: q.kind as u16
                | u16::from(q.shorter && matches!(q.kind, TrigKind::Pulse | TrigKind::Slope)) << 3,
            serial: q.serial_word,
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
    /// Trigger time (rows 0x39 / 0x3A) and holdoff (0x3B / 0x3C) in 8 ns clocks; type word (0x3F:
    /// [2:0] type, [3] condition shorter, set for pulse width / slope only).
    pub time: u32,
    pub holdoff: u32,
    pub kind: u16,
    /// Serial value and decode options (`TrigQual::serial_word`); the bus write derives the rows
    /// (`fpgamap::serial_rows::trigger_rows`).
    pub serial: SerialWord,
}

/// Trigger level in ADC codes from the screen level `level` (pixels above the source channel's GND
/// marker) and that channel's position `pos` (pixels). The offset DAC moves the channel by `pos` in
/// the analog path at one ADC code per pixel, so the result is their sum, clamped to the signed
/// 8-bit range.
pub fn trig_level(pos: i32, level: i32) -> i16 {
    (pos + level).clamp(-128, 127) as i16
}
