//! Measure > Decode menu fields: the options (`DecodeOptions`), their stored word (`pack` /
//! `unpack`) and the pure helpers on them: the UART `Config` and the `DECODE?` words `input` and
//! `baud`; the texts made from them are `decode::text`.
//! `DecodeItem::Decode` is the menu's Decode item: Off, then `Protocol::ALL` = `on` and the
//! protocol; `DecodeItem::Input` selects the lane order for a two-lane protocol, the channel
//! otherwise.
use crate::decode::uart::{Bits, Config, Parity};
use crate::words::Words;

mod cold;

/// The Measure > Decode options.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodeOptions {
    pub on: bool,
    /// The input channel of a one-lane protocol is CH2.
    pub input_ch2: bool,
    /// I2C / SPI: SCL / CLK = CH2, SDA / DATA = CH1 (else the other way round).
    pub lanes_swapped: bool,
    pub protocol: Protocol,
    /// Index of `BAUDS` (UART, Modbus), of its first 8 (LIN) or of `CAN_RATES` (CAN).
    pub baud: u8,
    pub bits: Bits,
    pub parity: Parity,
    pub format: Format,
    /// Read by SPI only, like `spi_order`: a change of the protocol returns both to their first
    /// value.
    pub spi_edge: SpiEdge,
    pub spi_order: SpiOrder,
    /// Read by WS2812 only; a change of the protocol returns it to RGB.
    pub led: LedType,
}

impl DecodeOptions {
    /// The stored word: bit 0 on, 1 Input, 2..4 Baud, 5 Bits, 6..7 Parity, 8..9 Format, 10..12
    /// protocol, 15 lane swap. Bits 13 and 14 depend on the protocol: SPI has its clock edge and
    /// bit order there; UART and Modbus share protocol field 0, where bit 13 = Modbus and bit 14 =
    /// the high bit of the Baud index; NEC, WS2812 and DALI share the NEC field, where bit 13 =
    /// WS2812, bit 14 = DALI and both = WS2812 with RGBW LEDs; 0 for every other one.
    #[cfg_attr(target_os = "none", optimize(size))]
    pub const fn pack(self) -> u16 {
        let (field, bit_13, bit_14) = match self.protocol {
            Protocol::Uart => (0, 0, self.baud as u16 >> 3),
            Protocol::Modbus => (0, 1, self.baud as u16 >> 3),
            Protocol::Ws2812 => (Protocol::Nec as u16, 1, self.led as u16),
            Protocol::Dali => (Protocol::Nec as u16, 0, 1),
            Protocol::Spi => (Protocol::Spi as u16, self.spi_edge as u16, self.spi_order as u16),
            p => (p as u16, 0, 0),
        };
        self.on as u16
            | (self.input_ch2 as u16) << DecodeItem::Input.shift()
            | (self.baud as u16 & DecodeItem::Baud.mask()) << DecodeItem::Baud.shift()
            | (matches!(self.bits, Bits::Seven) as u16) << DecodeItem::Bits.shift()
            | (self.parity as u16) << DecodeItem::Parity.shift()
            | (self.format as u16) << DecodeItem::Format.shift()
            | field << DecodeItem::Protocol.shift()
            | bit_13 << DecodeItem::SpiEdge.shift()
            | bit_14 << DecodeItem::SpiOrder.shift()
            | (self.lanes_swapped as u16) << SWAP_BIT
    }

    /// The options of stored word `w`; a field value no menu makes reads as the last option of the
    /// item.
    #[cfg_attr(target_os = "none", optimize(size))]
    pub const fn unpack(w: u16) -> DecodeOptions {
        const fn field(w: u16, item: DecodeItem) -> u8 {
            ((w >> item.shift()) & item.mask()) as u8
        }
        let (bit_13, bit_14) = (field(w, DecodeItem::SpiEdge), field(w, DecodeItem::SpiOrder));
        let mut o = DecodeOptions {
            on: w & 1 == 1,
            input_ch2: field(w, DecodeItem::Input) == 1,
            lanes_swapped: w >> SWAP_BIT == 1,
            protocol: Protocol::ALL[field(w, DecodeItem::Protocol) as usize],
            baud: field(w, DecodeItem::Baud),
            bits: Bits::of(field(w, DecodeItem::Bits)),
            parity: Parity::of(field(w, DecodeItem::Parity)),
            format: Format::of(field(w, DecodeItem::Format)),
            spi_edge: SpiEdge::Rising,
            spi_order: SpiOrder::MsbFirst,
            led: LedType::Rgb,
        };
        match o.protocol {
            Protocol::Uart => {
                o.baud |= bit_14 << 3;
                if bit_13 == 1 {
                    o.protocol = Protocol::Modbus;
                }
            }
            Protocol::Nec if bit_13 == 1 => {
                o.protocol = Protocol::Ws2812;
                o.led = LedType::of(bit_14);
            }
            Protocol::Nec if bit_14 == 1 => o.protocol = Protocol::Dali,
            Protocol::Spi => {
                o.spi_edge = SpiEdge::of(bit_13);
                o.spi_order = SpiOrder::of(bit_14);
            }
            _ => {}
        }
        o
    }
}

/// Decode options held as their stored word, where the size counts (`decode::job::Key`) and in the
/// menu values (`UserSettings::decode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PackedOptions(pub u16);

impl PackedOptions {
    /// No option set: `Setup::trig_decode` of every trigger type but Serial.
    pub const ZERO: Self = Self(0);
    pub const DEFAULT: Self = Self::new(DEFAULT);

    pub const fn new(o: DecodeOptions) -> Self {
        Self(o.pack())
    }

    pub const fn get(self) -> DecodeOptions {
        DecodeOptions::unpack(self.0)
    }
}

/// The Baud list in units of 50 baud (the Baud list; a u16 table is half the flash of `BAUDS`); the
/// default is index 3 = 9600. Indexes 0..7 are the list of LIN, 8..15 are UART / Modbus only.
pub(crate) const BAUD_UNITS: [u16; 16] = [
    24, 48, 96, 192, 384, 768, 1152, 2304, 4608, 5000, 9216, 10_000, 18_432, 20_000, 30_000, 40_000,
];
pub(crate) const BAUD_UNIT: u32 = 50;
/// The Baud list in baud (the SCPI Baud list; the menu text reads `BAUD_UNITS` through `baud`).
pub const BAUDS: [u32; 16] = {
    let mut b = [0; 16];
    let mut i = 0;
    while i < 16 {
        b[i] = BAUD_UNITS[i] as u32 * BAUD_UNIT;
        i += 1;
    }
    b
};
/// Default options: Off, UART, CH1, 9600, 8 bits, no parity, Hex.
pub const DEFAULT: DecodeOptions = DecodeOptions {
    on: false,
    input_ch2: false,
    lanes_swapped: false,
    protocol: Protocol::Uart,
    baud: 3,
    bits: Bits::Eight,
    parity: Parity::None,
    format: Format::Hex,
    spi_edge: SpiEdge::Rising,
    spi_order: SpiOrder::MsbFirst,
    led: LedType::Rgb,
};

/// One menu item = one field of the options.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeItem {
    /// Off, then every protocol of `Protocol::ALL` (the on bit and the protocol).
    Decode,
    /// CH1, CH2 (one lane); lane order CH1+CH2, CH2+CH1 (I2C / SPI).
    Input,
    /// `BAUDS`.
    Baud,
    /// 8, 7.
    Bits,
    /// None, Even, Odd.
    Parity,
    /// Hex, ASCII, Dec.
    Format,
    /// SPI clock edge: Rising, Falling.
    SpiEdge,
    /// SPI bit order: MSB, LSB first.
    SpiOrder,
    /// WS2812 LED type: RGB, RGBW.
    Led,
    /// The protocol field alone (UART, I2C, SPI, CAN, LIN), the on bit untouched: the TRIG page's
    /// Protocol item (Mode Serial) sets the protocol with decode Off or On; `Decode` sets the same
    /// bits plus the on bit.
    Protocol,
}

/// How a decoded byte is shown inside its box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Hex,
    Ascii,
    Dec,
}

/// The value of an option index; an index past the last option is the last one.
impl Format {
    const fn of(v: u8) -> Self {
        match v {
            0 => Format::Hex,
            1 => Format::Ascii,
            _ => Format::Dec,
        }
    }
}

impl Bits {
    const fn of(v: u8) -> Self {
        if v == 0 { Bits::Eight } else { Bits::Seven }
    }
}

impl Parity {
    /// The letter in the labels (8N1).
    pub(super) const fn letter(self) -> char {
        match self {
            Parity::None => 'N',
            Parity::Even => 'E',
            Parity::Odd => 'O',
        }
    }

    const fn of(v: u8) -> Self {
        match v {
            0 => Parity::None,
            1 => Parity::Even,
            _ => Parity::Odd,
        }
    }
}

impl DecodeItem {
    pub const ALL: [DecodeItem; 10] = [
        DecodeItem::Decode,
        DecodeItem::Input,
        DecodeItem::Baud,
        DecodeItem::Bits,
        DecodeItem::Parity,
        DecodeItem::Format,
        DecodeItem::SpiEdge,
        DecodeItem::SpiOrder,
        DecodeItem::Led,
        DecodeItem::Protocol,
    ];

    /// The lowest bit of the item's field in the stored word, and its mask there
    /// (`DecodeOptions::pack`).
    const fn shift(self) -> u32 {
        match self {
            DecodeItem::Decode => 0,
            DecodeItem::Input => 1,
            DecodeItem::Baud => 2,
            DecodeItem::Bits => 5,
            DecodeItem::Parity => 6,
            DecodeItem::Format => 8,
            DecodeItem::SpiEdge => 13,
            DecodeItem::SpiOrder | DecodeItem::Led => 14,
            DecodeItem::Protocol => 10,
        }
    }

    const fn mask(self) -> u16 {
        match self {
            DecodeItem::Decode
            | DecodeItem::Input
            | DecodeItem::Bits
            | DecodeItem::SpiEdge
            | DecodeItem::SpiOrder
            | DecodeItem::Led => 1,
            DecodeItem::Baud | DecodeItem::Protocol => 7,
            DecodeItem::Parity | DecodeItem::Format => 3,
        }
    }

    /// Number of options of the item.
    pub const fn options(self) -> u8 {
        match self {
            DecodeItem::Decode => Protocol::ALL.len() as u8 + 1,
            DecodeItem::Protocol => Protocol::TRIGGER.len() as u8,
            DecodeItem::Input
            | DecodeItem::Bits
            | DecodeItem::SpiEdge
            | DecodeItem::SpiOrder
            | DecodeItem::Led => 2,
            DecodeItem::Baud => 8,
            DecodeItem::Parity | DecodeItem::Format => 3,
        }
    }

    /// Number of options of the item in `o`: `options`, but the Baud list of UART / Modbus has 16.
    pub const fn options_in(self, o: DecodeOptions) -> u8 {
        match self {
            DecodeItem::Baud if matches!(o.protocol.rates(), Rates::Bauds) => BAUDS.len() as u8,
            _ => self.options(),
        }
    }

    /// Option index of this item in `o`.
    pub const fn get(self, o: DecodeOptions) -> u8 {
        match self {
            DecodeItem::Decode => {
                if o.on {
                    1 + o.protocol as u8
                } else {
                    0
                }
            }
            DecodeItem::Input if o.protocol.two_lanes() => o.lanes_swapped as u8,
            DecodeItem::Input => o.input_ch2 as u8,
            DecodeItem::Baud => o.baud,
            DecodeItem::Bits => matches!(o.bits, Bits::Seven) as u8,
            DecodeItem::Parity => o.parity as u8,
            DecodeItem::Format => o.format as u8,
            DecodeItem::SpiEdge => o.spi_edge as u8,
            DecodeItem::SpiOrder => o.spi_order as u8,
            DecodeItem::Led => o.led as u8,
            DecodeItem::Protocol => o.protocol.trigger() as u8,
        }
    }
}

listed_enum! {
    /// The protocol decoded, in the order of the Decode item (after Off; the option index and the
    /// protocol field of the stored word are the place here). Set through `DecodeItem::Decode`.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Protocol {
        Uart,
        I2c,
        Spi,
        /// CAN_H only (one lane).
        Can,
        Lin,
        /// DMX512 (250 kbit/s, one lane).
        Dmx,
        /// 1-Wire (one lane).
        OneWire,
        /// NEC infrared remote (one lane).
        Nec,
        /// Modbus RTU on the UART bytes (one lane).
        Modbus,
        /// WS2812 / SK6812 LED strip (one lane).
        Ws2812,
        /// DALI lighting bus (one lane).
        Dali,
    }
}

/// A protocol the serial trigger engine knows; its place in `Protocol::TRIGGER`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriggerProtocol {
    Uart,
    I2c,
    Spi,
    Can,
    Lin,
    Dmx,
}

/// The bit rates of a protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rates {
    /// The Baud item chooses from all of `BAUDS`.
    Bauds,
    /// The Baud item chooses from the first 8 of `BAUDS`.
    LowBauds,
    /// The Baud item chooses from `CAN_RATES`.
    Can,
    /// One rate, in bit/s; no Baud item.
    Fixed(u32),
    /// The signal carries its clock, or the pulse lengths are fixed; no Baud item.
    None,
}

impl Rates {
    /// The rates the Baud item chooses from, by option index.
    pub const fn list(self) -> &'static [u32] {
        match self {
            Rates::Bauds => &BAUDS,
            Rates::LowBauds => BAUDS.split_at(8).0,
            Rates::Can => &CAN_RATES,
            Rates::Fixed(_) | Rates::None => &[],
        }
    }
}

/// What the menus, the remote commands and the serial trigger know of a protocol.
#[derive(Clone, Copy)]
struct Info {
    /// The name in the Decode item, the `DECODE?` reply and the labels.
    name: &'static str,
    /// The `:DECode:TYPE` word.
    scpi: &'static str,
    /// Both channels are read: lane A = CH1, lane B = CH2; else the `Input` channel only.
    two_lanes: bool,
    /// The protocol of the serial trigger; None = the protocol has no byte it could match.
    trigger: Option<TriggerProtocol>,
    rates: Rates,
}

impl Info {
    const fn new(
        name: &'static str,
        scpi: &'static str,
        trigger: Option<TriggerProtocol>,
        rates: Rates,
    ) -> Info {
        Info { name, scpi, two_lanes: false, trigger, rates }
    }

    const fn two_lanes(self) -> Info {
        Info { two_lanes: true, ..self }
    }
}

const DECODE_OPTIONS: usize = Protocol::ALL.len() + 1;

impl Protocol {
    /// The one row of each protocol.
    #[inline(always)] // a caller keeps only the field it reads
    const fn info(self) -> Info {
        use TriggerProtocol as T;
        match self {
            Protocol::Uart => Info::new("UART", "UART", Some(T::Uart), Rates::Bauds),
            Protocol::I2c => Info::new("I2C", "I2C", Some(T::I2c), Rates::None).two_lanes(),
            Protocol::Spi => Info::new("SPI", "SPI", Some(T::Spi), Rates::None).two_lanes(),
            Protocol::Can => Info::new("CAN", "CAN", Some(T::Can), Rates::Can),
            Protocol::Lin => Info::new("LIN", "LIN", Some(T::Lin), Rates::LowBauds),
            Protocol::Dmx => {
                Info::new("DMX", "DMX", Some(T::Dmx), Rates::Fixed(crate::decode::dmx::BAUD))
            }
            Protocol::OneWire => Info::new("1-Wire", "ONEWire", None, Rates::None),
            Protocol::Nec => Info::new("NEC", "NEC", None, Rates::None),
            Protocol::Modbus => Info::new("Modbus", "MODBus", Some(T::Uart), Rates::Bauds),
            Protocol::Ws2812 => Info::new("WS2812", "WS2812", None, Rates::None),
            Protocol::Dali => Info::new("DALI", "DALI", None, Rates::None),
        }
    }

    /// The protocols of the TRIG page's Protocol item, in the order of `TriggerProtocol`.
    pub const TRIGGER: [Protocol; 6] =
        [Protocol::Uart, Protocol::I2c, Protocol::Spi, Protocol::Can, Protocol::Lin, Protocol::Dmx];

    const WORDS: ([&'static str; DECODE_OPTIONS], [&'static str; DECODE_OPTIONS]) = {
        let (mut names, mut scpi) = (["Off"; DECODE_OPTIONS], ["OFF"; DECODE_OPTIONS]);
        let mut i = 1;
        while i < DECODE_OPTIONS {
            let info = Protocol::ALL[i - 1].info();
            (names[i], scpi[i]) = (info.name, info.scpi);
            i += 1;
        }
        (names, scpi)
    };
    /// The options of the Decode item.
    pub const DECODE_NAMES: Words = crate::words!(&Protocol::WORDS.0);
    /// The words of `:DECode:TYPE`, by the option index of the Decode item.
    pub const DECODE_SCPI: &'static [&'static str] = &Protocol::WORDS.1;
    /// The options of the TRIG page's Protocol item.
    pub const TRIGGER_NAMES: Words = crate::words!(&{
        let mut names = [""; Protocol::TRIGGER.len()];
        let mut i = 0;
        while i < names.len() {
            assert!(Protocol::TRIGGER[i].trigger() as usize == i);
            names[i] = Protocol::TRIGGER[i].name();
            i += 1;
        }
        names
    });

    /// The protocol the serial trigger runs: UART for a protocol without a trigger byte
    /// (`has_trigger_byte`), which it can meet with the decode off only.
    pub const fn trigger(self) -> TriggerProtocol {
        match self.info().trigger {
            Some(t) => t,
            None => TriggerProtocol::Uart,
        }
    }

    /// The protocol has a byte or word the serial trigger can match.
    pub const fn has_trigger_byte(self) -> bool {
        self.info().trigger.is_some()
    }

    /// Both channels are read (I2C: SDA + SCL, SPI: clock + data), lane A = CH1, lane B = CH2;
    /// else the `Input` channel only.
    pub const fn two_lanes(self) -> bool {
        self.info().two_lanes
    }

    /// The name in the Decode item, the `DECODE?` reply and the labels.
    pub const fn name(self) -> &'static str {
        self.info().name
    }

    /// The bit rates the protocol runs at.
    pub const fn rates(self) -> Rates {
        self.info().rates
    }
}

/// `o` with protocol `p`.
/// A change of protocol returns the SPI edge to Rising, the SPI order to MSB and the LED type to
/// RGB, and the Baud index to one of the first 8, except between UART and Modbus, which share the
/// Baud list; the same protocol leaves `o` as is.
pub const fn with_protocol(mut o: DecodeOptions, p: Protocol) -> DecodeOptions {
    if o.protocol as u8 == p as u8 {
        return o;
    }
    if !matches!((o.protocol.rates(), p.rates()), (Rates::Bauds, Rates::Bauds)) {
        o.baud &= 7;
    }
    o.spi_edge = SpiEdge::Rising;
    o.spi_order = SpiOrder::MsbFirst;
    o.led = LedType::Rgb;
    o.protocol = p;
    o
}

/// SPI clock edge the data is taken at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpiEdge {
    Rising,
    Falling,
}

/// SPI bit order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpiOrder {
    MsbFirst,
    LsbFirst,
}

/// The LEDs of a WS2812 strip: the colours each one takes from the data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LedType {
    Rgb,
    /// With a white LED (SK6812 RGBW).
    Rgbw,
}

impl LedType {
    const fn of(v: u8) -> Self {
        if v == 0 { LedType::Rgb } else { LedType::Rgbw }
    }
}

impl SpiEdge {
    const fn of(v: u8) -> Self {
        if v == 0 { SpiEdge::Rising } else { SpiEdge::Falling }
    }
}

impl SpiOrder {
    const fn of(v: u8) -> Self {
        if v == 0 { SpiOrder::MsbFirst } else { SpiOrder::LsbFirst }
    }
}

const SWAP_BIT: u32 = 15;

/// `o` with the lane swap `s`.
pub const fn with_lanes_swapped(o: DecodeOptions, s: bool) -> DecodeOptions {
    DecodeOptions { lanes_swapped: s, ..o }
}

/// `o` with SPI clock edge `e`; host tests only (the menu sets the field itself).
#[cfg(test)]
pub const fn with_spi_edge(o: DecodeOptions, e: SpiEdge) -> DecodeOptions {
    DecodeOptions { spi_edge: e, ..o }
}

/// `o` with SPI bit order `b`; host tests only (the menu sets the field itself).
#[cfg(test)]
pub const fn with_spi_order(o: DecodeOptions, b: SpiOrder) -> DecodeOptions {
    DecodeOptions { spi_order: b, ..o }
}

// One copy (size: inlined, the index logic costs more than a call in each of its two callers).
#[inline(never)]
pub const fn baud(o: DecodeOptions) -> u32 {
    BAUD_UNITS[o.baud as usize & 15] as u32 * BAUD_UNIT
}

/// The CAN bit rates the Baud item selects for protocol CAN (the UART list `BAUDS` is not used
/// there).
pub const CAN_RATES: [u32; 8] =
    [10_000, 20_000, 50_000, 100_000, 125_000, 250_000, 500_000, 1_000_000];

/// The CAN bit rate of `o` (bit/s): the Baud item indexes `CAN_RATES`.
pub const fn can_bit_rate(o: DecodeOptions) -> u32 {
    CAN_RATES[o.baud as usize & 7]
}

/// The decoder config of `o` for a record at `sample_rate` samples/s (what the main-loop feeding
/// builds the `Uart` from).
pub fn config(o: DecodeOptions, sample_rate: u32) -> Config {
    Config {
        baud: baud(o),
        // a Modbus RTU byte always has 8 data bits; the options may still hold the UART's 7
        bits: if o.protocol == Protocol::Modbus { Bits::Eight } else { o.bits },
        parity: o.parity,
        sample_rate,
    }
}

/// The `input` word of `DECODE?`: CH1 / CH2 (one lane), CH1+CH2 / CH2+CH1 (I2C / SPI: SCL / CLK
/// first).
pub const fn input_name(o: DecodeOptions) -> &'static str {
    if o.protocol.two_lanes() {
        ["CH1+CH2", "CH2+CH1"][o.lanes_swapped as usize]
    } else {
        ["CH1", "CH2"][o.input_ch2 as usize]
    }
}

/// The `baud` number of `DECODE?`: the bit rate of the protocol, 0 for one without.
pub const fn bus_rate(o: DecodeOptions) -> u32 {
    match o.protocol.rates() {
        Rates::Bauds | Rates::LowBauds => baud(o),
        Rates::Can => can_bit_rate(o),
        Rates::Fixed(rate) => rate,
        Rates::None => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::list::{Entry, Fault, Kind};
    use crate::decode::text::{byte_text, entry_text, entry_token, label};
    extern crate std;
    use std::string::String;

    #[test]
    fn default_is_off_ch1_9600_8n1_hex() {
        let o = DEFAULT;
        assert!(!o.on && !o.input_ch2);
        assert_eq!(baud(o), 9600);
        assert_eq!(o.format, Format::Hex);
        let c = config(o, 1_000_000);
        assert_eq!(
            (c.baud, c.bits, c.parity, c.sample_rate),
            (9600, Bits::Eight, Parity::None, 1_000_000)
        );
    }

    #[test]
    fn every_item_writes_its_own_bits_only() {
        for item in DecodeItem::ALL {
            for v in 0..item.options_in(DEFAULT) {
                let o = item.put(DEFAULT, v);
                assert_eq!(item.get(o), v, "{item:?} {v}");
                // Decode and Protocol share the protocol bits by design
                // (`protocol_item_leaves_the_on_bit`)
                let shared = |a: DecodeItem, b: DecodeItem| {
                    matches!((a, b), (DecodeItem::Decode, DecodeItem::Protocol) | (DecodeItem::Protocol, DecodeItem::Decode))
                    // Modbus = the UART field + the SPI edge bit (`protocol`): a protocol change
                    // resets that bit
                    || matches!((a, b), (DecodeItem::Decode | DecodeItem::Protocol, DecodeItem::SpiEdge))
                    // the UART / Modbus Baud index 8..15 sets bit 14, which SPI reads as its bit
                    // order (`hi_baud`)
                    || matches!((a, b), (DecodeItem::Baud, DecodeItem::SpiOrder) | (DecodeItem::SpiOrder, DecodeItem::Baud))
                };
                for other in DecodeItem::ALL.into_iter().filter(|&i| i != item && !shared(item, i))
                {
                    assert_eq!(other.get(o), other.get(DEFAULT), "{item:?} {v} touched {other:?}");
                }
            }
            assert_eq!(
                item.get(item.put(DEFAULT, 99)),
                item.options_in(DEFAULT) - 1,
                "{item:?} clamps"
            );
        }
        assert!(
            DecodeItem::ALL.iter().all(|i| i.mask() << i.shift() < 1 << 15),
            "below the lane swap bit"
        );
    }

    /// The Protocol item writes the protocol bits of `Decode` and never the on bit.
    #[test]
    fn protocol_item_leaves_the_on_bit() {
        for (i, p) in Protocol::TRIGGER.into_iter().enumerate() {
            for on in [0u16, 1] {
                let from = DecodeOptions { on: on == 1, ..DEFAULT };
                let o = DecodeItem::Protocol.put(from, i as u8);
                assert_eq!(o.protocol, p);
                assert_eq!(o.pack() & 1, on, "on bit of {p:?}");
                assert_eq!(DecodeItem::Protocol.get(o), i as u8);
                assert_eq!(DecodeItem::Decode.get(o), if on == 1 { 1 + i as u8 } else { 0 });
                assert_eq!(o, with_protocol(from, p), "same bits as Decode");
            }
        }
        assert_eq!(
            DecodeItem::Protocol.get(DecodeOptions::unpack(6 << 10)),
            0,
            "a decode-only protocol reads as UART"
        );
    }

    #[test]
    fn labels() {
        let mut s = String::new();
        label(&mut s, DEFAULT).unwrap();
        assert_eq!(s, "UART 9600 8N1");
        let o =
            DecodeItem::Parity.put(DecodeItem::Bits.put(DecodeItem::Baud.put(DEFAULT, 7), 1), 1);
        s.clear();
        label(&mut s, o).unwrap();
        assert_eq!(s, "UART 115200 7E1");
        s.clear();
        label(&mut s, DecodeItem::Parity.put(DEFAULT, 2)).unwrap();
        assert_eq!(s, "UART 9600 8O1");
        let o = DecodeItem::Baud.put(DEFAULT, 0);
        s.clear();
        label(&mut s, o).unwrap();
        assert_eq!(s, "UART 1200 8N1");
    }

    #[test]
    fn byte_formats() {
        let t = |b, f| {
            let mut s = String::new();
            byte_text(&mut s, b, f).unwrap();
            s
        };
        assert_eq!((t(0x41, Format::Hex).as_str(), t(0x0A, Format::Hex).as_str()), ("41", "0A"));
        assert_eq!(
            (
                t(0x41, Format::Ascii).as_str(),
                t(0x0A, Format::Ascii).as_str(),
                t(0x7F, Format::Ascii).as_str()
            ),
            ("A", ".", ".")
        );
        assert_eq!(
            (
                t(0x41, Format::Dec).as_str(),
                t(0, Format::Dec).as_str(),
                t(255, Format::Dec).as_str()
            ),
            ("65", "0", "255")
        );
    }

    #[test]
    fn protocol_field_free_bits() {
        assert_eq!(DEFAULT.protocol, Protocol::Uart);
        for &p in Protocol::ALL {
            let o = with_protocol(DecodeItem::Format.put(DEFAULT, 2), p);
            assert_eq!((o.protocol, o.format, baud(o)), (p, Format::Dec, 9600));
            let items = DecodeItem::Format.put(DEFAULT, 2).pack();
            assert_eq!(o.pack() & 0x3FF, items, "the 10 item bits unchanged");
        }
        assert!(Protocol::I2c.two_lanes() && Protocol::Spi.two_lanes());
        assert!(
            !Protocol::Uart.two_lanes() && !Protocol::Can.two_lanes() && !Protocol::Lin.two_lanes()
        );
    }

    #[test]
    fn spi_fields_free_bits() {
        assert_eq!((DEFAULT.spi_edge, DEFAULT.spi_order), (SpiEdge::Rising, SpiOrder::MsbFirst));
        let base = with_protocol(DecodeItem::Format.put(DEFAULT, 2), Protocol::Spi);
        for e in [SpiEdge::Rising, SpiEdge::Falling] {
            for b in [SpiOrder::MsbFirst, SpiOrder::LsbFirst] {
                let o = with_spi_order(with_spi_edge(base, e), b);
                assert_eq!((o.spi_edge, o.spi_order), (e, b));
                assert_eq!((o.protocol, o.format, baud(o)), (Protocol::Spi, Format::Dec, 9600));
                assert_eq!(o.pack() & 0x1FFF, base.pack(), "the item and protocol bits unchanged");
            }
        }
    }

    #[test]
    fn can_rate_from_baud_field() {
        let want = [10_000, 20_000, 50_000, 100_000, 125_000, 250_000, 500_000, 1_000_000];
        for (code, rate) in want.into_iter().enumerate() {
            let o = with_protocol(DecodeItem::Baud.put(DEFAULT, code as u8), Protocol::Can);
            assert_eq!(can_bit_rate(o), rate, "code {code}");
        }
    }

    fn text_of(f: impl Fn(&mut String) -> core::fmt::Result) -> String {
        let mut s = String::new();
        f(&mut s).unwrap();
        s
    }

    #[test]
    fn decode_item_lists_protocols_and_lane_swap() {
        // Off, then Protocol::ALL = the on bit + the protocol field
        assert_eq!(DecodeItem::Decode.options() as usize, Protocol::ALL.len() + 1);
        let mut seen = std::vec::Vec::new();
        for v in 0..DecodeItem::Decode.options() {
            let o = DecodeItem::Decode.put(DEFAULT, v);
            assert_eq!(DecodeItem::Decode.get(o), v);
            seen.push((o.on, o.protocol));
        }
        assert!(!seen[0].0);
        assert_eq!(seen[1..].iter().map(|s| s.1).collect::<std::vec::Vec<_>>(), Protocol::ALL);
        assert!(seen[1..].iter().all(|s| s.0));
        // Off keeps the protocol field; On after Off restarts the list at UART
        let i2c = DecodeItem::Decode.put(DEFAULT, 2);
        assert_eq!(DecodeItem::Decode.put(i2c, 0).protocol, Protocol::I2c);
        // Input: CH1 / CH2 one lane; lane order for I2C / SPI (bit 15), the one-lane bit untouched
        let ch2 = DecodeItem::Input.put(DEFAULT, 1);
        assert!(ch2.input_ch2 && !ch2.lanes_swapped);
        let o = DecodeItem::Input.put(i2c, 1);
        assert!(o.lanes_swapped && DecodeItem::Input.get(o) == 1 && !o.input_ch2);
        assert_eq!(
            (input_name(o), input_name(i2c), input_name(ch2), input_name(DEFAULT)),
            ("CH2+CH1", "CH1+CH2", "CH2", "CH1")
        );
        assert_eq!(
            DecodeItem::Input.get(with_protocol(o, Protocol::Can)),
            0,
            "one lane again: bit 1"
        );
        // SPI items = bits 13 / 14
        let spi = DecodeItem::Decode.put(DEFAULT, 3);
        let o = DecodeItem::SpiOrder.put(DecodeItem::SpiEdge.put(spi, 1), 1);
        assert_eq!((o.spi_edge, o.spi_order), (SpiEdge::Falling, SpiOrder::LsbFirst));
    }

    /// UART / Modbus read the 16 entry Baud list (bit 14 = high index bit); LIN and CAN keep 8; a
    /// word of SPI use (bit 14 = LSB first) reads as its old baud after a protocol change, and a
    /// UART word keeps its baud into Modbus.
    #[test]
    fn baud_list_reaches_2m_for_uart_and_modbus_only() {
        let on = |p: Protocol| with_protocol(DecodeItem::Decode.put(DEFAULT, 1), p);
        assert_eq!(
            BAUDS[8..],
            [230_400, 250_000, 460_800, 500_000, 921_600, 1_000_000, 1_500_000, 2_000_000]
        );
        for p in [Protocol::Uart, Protocol::Modbus] {
            assert_eq!(DecodeItem::Baud.options_in(on(p)), 16);
            for (i, &b) in BAUDS.iter().enumerate() {
                let o = DecodeItem::Baud.put(on(p), i as u8);
                assert_eq!((DecodeItem::Baud.get(o), baud(o), o.protocol), (i as u8, b, p));
                assert_eq!(DecodeItem::Parity.get(o), 0, "other fields untouched");
            }
            assert_eq!(
                baud(DecodeItem::Baud.put(on(p), 99)),
                2_000_000,
                "clamps to the last entry"
            );
        }
        for p in [Protocol::Lin, Protocol::Can, Protocol::Spi, Protocol::I2c] {
            assert_eq!(DecodeItem::Baud.options_in(on(p)), 8, "{p:?}");
        }
        // LIN: 3 bit field, a put past 7 clamps and never sets bit 14
        let lin = DecodeItem::Baud.put(on(Protocol::Lin), 12);
        assert_eq!((baud(lin), lin.pack() >> 14 & 1), (115_200, 0));
        // a saved word of SPI use (LSB first = bit 14, baud field 3 = 9600) read after a protocol
        // change: its old baud
        let spi = with_spi_order(on(Protocol::Spi), SpiOrder::LsbFirst);
        assert_eq!(spi.pack() >> 14 & 1, 1);
        for p in [Protocol::Uart, Protocol::Modbus, Protocol::Lin] {
            let o = with_protocol(spi, p);
            assert_eq!((baud(o), DecodeItem::Baud.get(o)), (9600, 3), "{p:?}");
        }
        // UART at 921600 -> Modbus keeps it; -> LIN / SPI the low 3 bits only (index 12 = 4 + 8:
        // 19200 / SPI order MSB)
        let u = DecodeItem::Baud.put(on(Protocol::Uart), 12);
        assert_eq!(baud(with_protocol(u, Protocol::Modbus)), 921_600);
        assert_eq!(baud(with_protocol(u, Protocol::Lin)), 19_200);
        assert_eq!(with_protocol(u, Protocol::Spi).spi_order, SpiOrder::MsbFirst);
        // the menu label and DECODE? baud
        let l = |o| text_of(|s| label(s, o));
        assert_eq!(l(u), "UART 921600 8N1");
        assert_eq!(bus_rate(with_protocol(u, Protocol::Modbus)), 921_600);
    }

    #[test]
    fn labels_per_protocol() {
        let l = |o| text_of(|s| label(s, o));
        let on = |p: Protocol| with_protocol(DecodeItem::Decode.put(DEFAULT, 1), p);
        assert_eq!(l(on(Protocol::Uart)), "UART 9600 8N1");
        assert_eq!(l(on(Protocol::I2c)), "I2C");
        assert_eq!(l(on(Protocol::Spi)), "SPI Rise MSB");
        assert_eq!(
            l(with_spi_order(
                with_spi_edge(on(Protocol::Spi), SpiEdge::Falling),
                SpiOrder::LsbFirst
            )),
            "SPI Fall LSB"
        );
        let can = |code| with_protocol(DecodeItem::Baud.put(DEFAULT, code), Protocol::Can);
        assert_eq!(
            (l(can(4)).as_str(), l(can(0)).as_str(), l(can(7)).as_str(), l(can(3)).as_str()),
            ("CAN 125k", "CAN 10k", "CAN 1M", "CAN 100k")
        );
        assert_eq!(l(with_protocol(DEFAULT, Protocol::Lin)), "LIN 9600");
        assert_eq!(l(with_protocol(DecodeItem::Baud.put(DEFAULT, 7), Protocol::Lin)), "LIN 115200");
        assert_eq!(
            (bus_rate(can(4)), bus_rate(on(Protocol::I2c)), bus_rate(DEFAULT)),
            (125_000, 0, 9600)
        );
    }

    #[test]
    fn entry_texts_and_tokens_by_kind() {
        let e = |k, v, f| Entry::new(k, 10, 20, v, f);
        let t = |en: Entry, f| text_of(|s| entry_text(s, &en, f));
        let k = |en: Entry| text_of(|s| entry_token(s, &en));
        assert_eq!(t(e(Kind::Start, 0, Fault::None), Format::Hex), "S");
        assert_eq!(t(e(Kind::Stop, 0, Fault::None), Format::Hex), "P");
        assert_eq!(t(e(Kind::Address, 0xA0, Fault::None), Format::Hex), "50W");
        assert_eq!(t(e(Kind::Address, 0xA1, Fault::None), Format::Hex), "50R");
        assert_eq!(t(e(Kind::Address, 0xA1, Fault::None), Format::Dec), "80R");
        assert_eq!(t(e(Kind::Data, 0x41, Fault::None), Format::Ascii), "A");
        assert_eq!(t(e(Kind::Data, 0x41, Fault::None), Format::Hex), "41");
        assert_eq!(t(e(Kind::Id, 0x100, Fault::None), Format::Hex), "100");
        assert_eq!(t(e(Kind::Id, 0x3C, Fault::None), Format::Dec), "60");
        assert_eq!(t(e(Kind::Id, 0x3C, Fault::None), Format::Ascii), "3C");
        assert_eq!(t(e(Kind::Control, 4, Fault::None), Format::Hex), "C4");
        assert_eq!(t(e(Kind::Control, 0x10 | 2, Fault::None), Format::Hex), "C2R");
        assert_eq!(t(e(Kind::Control, 0x28, Fault::None), Format::Hex), "C8", "29-bit identifier");
        assert_eq!(t(e(Kind::Control, 0x33, Fault::None), Format::Hex), "C3R", "and remote");
        for (byte, name) in
            [(0x33, "READ"), (0x55, "MATCH"), (0xCC, "SKIP"), (0xF0, "SEARCH"), (0xEC, "ALARM")]
        {
            assert_eq!(t(e(Kind::RomCommand, byte, Fault::None), Format::Dec), name);
        }
        assert_eq!(t(e(Kind::Check, 0x1A5F, Fault::Crc), Format::Hex), "1A5F");
        assert_eq!(t(e(Kind::Break, 0, Fault::None), Format::Hex), "BRK");
        assert_eq!(t(e(Kind::Sync, 0x55, Fault::None), Format::Hex), "SYN");
        assert_eq!(
            (
                t(e(Kind::Ack, 1, Fault::None), Format::Hex).as_str(),
                t(e(Kind::Ack, 0, Fault::NoAck), Format::Hex).as_str()
            ),
            ("ACK", "NAK")
        );
        assert_eq!(t(e(Kind::Error, 0, Fault::Stuff), Format::Hex), "ERR");
        // tokens: tag + hex of >= 2 digits, "!" for a fault
        assert_eq!(k(e(Kind::Data, 0x41, Fault::None)), "D41");
        assert_eq!(k(e(Kind::Data, 0x05, Fault::Parity)), "D05!");
        assert_eq!(k(e(Kind::Address, 0xA0, Fault::None)), "AA0");
        assert_eq!(k(e(Kind::Start, 0, Fault::None)) + &k(e(Kind::Stop, 0, Fault::None)), "SP");
        assert_eq!(k(e(Kind::Id, 0x100, Fault::None)), "ID100");
        assert_eq!(k(e(Kind::Control, 4, Fault::None)), "C04");
        assert_eq!(k(e(Kind::Check, 0x1A5F, Fault::Crc)), "CK1A5F!");
        assert_eq!(k(e(Kind::Break, 0, Fault::None)), "BRK");
        assert_eq!(k(e(Kind::Sync, 0x55, Fault::None)), "SYN55");
        assert_eq!(
            (k(e(Kind::Ack, 1, Fault::None)).as_str(), k(e(Kind::Ack, 0, Fault::NoAck)).as_str()),
            ("ACK01", "ACK00!")
        );
        assert_eq!(k(e(Kind::Error, 0, Fault::Stuff)), "ERR!");
        assert_eq!(k(e(Kind::Id, 0x1FFF_FFFF, Fault::None)), "ID1FFFFFFF");
    }

    /// WS2812 = NEC field + bit 13; a word saved with NEC (bit 13 clear) still reads NEC.
    #[test]
    fn ws2812_is_the_nec_field_with_bit_13() {
        let nec = with_protocol(DEFAULT, Protocol::Nec);
        let ws = with_protocol(DEFAULT, Protocol::Ws2812);
        let (nw, ww) = (nec.pack(), ws.pack());
        assert_eq!(ww, nw | 1 << 13);
        assert_eq!(DecodeOptions::unpack(nw).protocol, Protocol::Nec);
        assert_eq!(DecodeOptions::unpack(ww).protocol, Protocol::Ws2812);
        assert_eq!(DecodeOptions::unpack(ww), ws);
        // a word saved by the app before WS2812 existed: NEC, bits 13 / 14 written 0
        assert_eq!(
            DecodeOptions::unpack((Protocol::Nec as u16 * 0x400) | 1).protocol,
            Protocol::Nec
        );
        assert_eq!(DecodeItem::Decode.get(DecodeItem::Decode.put(DEFAULT, 10)), 10);
        assert_eq!(DecodeItem::Decode.put(DEFAULT, 10).protocol, Protocol::Ws2812);
        assert_eq!(DecodeItem::Decode.options(), 12);
        assert_eq!(text_of(|s| label(s, ws)), "WS2812");
        let led = Entry::new(Kind::Led, 0, 3, 7 << 24 | 0x00FF80, Fault::None);
        assert_eq!(text_of(|s| entry_text(s, &led, Format::Hex)), "7:00FF80");
        assert_eq!(text_of(|s| entry_token(s, &led)), "LD700FF80");
    }

    /// DALI = NEC field + bit 14; NEC and WS2812 words keep their protocol.
    #[test]
    fn dali_is_the_nec_field_with_bit_14() {
        let word = |p| with_protocol(DEFAULT, p).pack();
        let (nec, ws, dali) = (word(Protocol::Nec), word(Protocol::Ws2812), word(Protocol::Dali));
        assert_eq!((ws, dali), (nec | 1 << 13, nec | 1 << 14));
        for (w, p) in [(nec, Protocol::Nec), (ws, Protocol::Ws2812), (dali, Protocol::Dali)] {
            assert_eq!(DecodeOptions::unpack(w), with_protocol(DEFAULT, p));
        }
        let o = DecodeItem::Decode.put(DEFAULT, 11);
        assert_eq!((o.protocol, DecodeItem::Decode.get(o)), (Protocol::Dali, 11));
        assert_eq!(text_of(|s| label(s, o)), "DALI");
        assert_eq!(bus_rate(o), 0);
    }

    /// RGBW LEDs = NEC field + bits 13 and 14; a stored word without them reads as RGB LEDs.
    #[test]
    fn rgbw_leds_are_the_nec_field_with_bits_13_and_14() {
        for (word, p) in
            [(0x1C0C, Protocol::Nec), (0x3C0C, Protocol::Ws2812), (0x5C0C, Protocol::Dali)]
        {
            let o = DecodeOptions::unpack(word);
            assert_eq!(o, with_protocol(DEFAULT, p));
            assert_eq!((o.led, o.pack()), (LedType::Rgb, word));
        }
        let rgb = DecodeItem::Decode.put(DEFAULT, 10);
        let rgbw = DecodeItem::Led.put(rgb, 1);
        assert_eq!((DecodeItem::Led.options(), DecodeItem::Led.get(rgbw)), (2, 1));
        assert_eq!(rgbw, DecodeOptions { led: LedType::Rgbw, ..rgb });
        assert_eq!((rgb.pack(), rgbw.pack()), (0x3C0D, 0x7C0D));
        assert_eq!(DecodeOptions::unpack(0x7C0D), rgbw);
        // Off and On again keeps the LED type, another protocol in between does not
        assert_eq!(DecodeItem::Decode.put(DecodeItem::Decode.put(rgbw, 0), 10), rgbw);
        for p in Protocol::ALL.iter().filter(|&&p| p != Protocol::Ws2812) {
            assert_eq!(with_protocol(rgbw, *p), with_protocol(rgb, *p));
            assert_eq!(with_protocol(with_protocol(rgbw, *p), Protocol::Ws2812).led, LedType::Rgb);
        }
    }

    /// The bus row names the LED type; an RGBW LED is its 8 digits in every format.
    #[test]
    fn rgbw_leds_label_and_text() {
        let o = DecodeItem::Led.put(with_protocol(DEFAULT, Protocol::Ws2812), 1);
        assert_eq!(text_of(|s| label(s, o)), "WS2812 RGBW");
        for (value, digits) in [(0xFF80_0AC3, "FF800AC3"), (0x0000_0001, "00000001")] {
            let led = Entry::new(Kind::LedRgbw, 0, 3, value, Fault::None);
            for format in [Format::Hex, Format::Ascii, Format::Dec] {
                assert_eq!(text_of(|s| entry_text(s, &led, format)), digits);
            }
        }
        let led = Entry::new(Kind::LedRgbw, 0, 3, 0xFF80_0AC3, Fault::None);
        assert_eq!(text_of(|s| entry_token(s, &led)), "LWFF800AC3");
    }

    #[test]
    fn new_protocols_round_trip_and_label() {
        for (i, p) in Protocol::ALL.iter().enumerate() {
            let o = DecodeItem::Decode.put(DEFAULT, i as u8 + 1);
            assert_eq!((o.protocol, o.on), (*p, true));
            // the TRIG page's Protocol item shows a decode-only protocol as UART
            assert_eq!(DecodeItem::Protocol.get(o), p.trigger() as u8);
        }
        // Modbus = UART field + bit 13: a change of protocol resets the bit, the same protocol
        // keeps `o`
        let m = DecodeItem::Decode.put(DEFAULT, 9);
        assert_eq!(m.protocol, Protocol::Modbus);
        assert_eq!(with_protocol(m, Protocol::Uart).protocol, Protocol::Uart);
        assert_eq!(with_protocol(m, Protocol::Modbus), m);
        let spi = with_spi_edge(with_protocol(DEFAULT, Protocol::Spi), SpiEdge::Falling);
        assert_eq!((spi.protocol, spi.spi_edge), (Protocol::Spi, SpiEdge::Falling));
        assert_eq!(with_protocol(spi, Protocol::Modbus).protocol, Protocol::Modbus);
        assert_eq!(
            with_protocol(with_protocol(spi, Protocol::Modbus), Protocol::Spi).spi_edge,
            SpiEdge::Rising
        );
        let o = DecodeItem::Parity.put(m, 1);
        assert_eq!(text_of(|s| label(s, o)), "Modbus 9600 8E");
        assert_eq!(text_of(|s| label(s, DecodeItem::Decode.put(DEFAULT, 6))), "DMX512");
        assert_eq!(text_of(|s| label(s, DecodeItem::Decode.put(DEFAULT, 7))), "1-Wire");
        assert_eq!(text_of(|s| label(s, DecodeItem::Decode.put(DEFAULT, 8))), "NEC IR");
        assert_eq!(bus_rate(o), 9600);
        // entry texts of the new kinds
        let e = |k, v| Entry::new(k, 0, 0, v, Fault::None);
        assert_eq!(text_of(|s| entry_text(s, &e(Kind::Code, 0), Format::Hex)), "SC00");
        assert_eq!(text_of(|s| entry_text(s, &e(Kind::Reset, 1), Format::Hex)), "RST");
        assert_eq!(text_of(|s| entry_text(s, &e(Kind::Reset, 0), Format::Hex)), "RST?");
        assert_eq!(text_of(|s| entry_text(s, &e(Kind::Device, 0x1A), Format::Hex)), "A1A");
        assert_eq!(text_of(|s| entry_text(s, &e(Kind::Command, 0x45), Format::Hex)), "C45");
        assert_eq!(text_of(|s| entry_text(s, &e(Kind::Repeat, 0), Format::Hex)), "REP");
        assert_eq!(text_of(|s| entry_token(s, &e(Kind::Device, 0x1A))), "DV1A");
    }
    /// Modbus address and function code, NEC address and command follow the Format item like the
    /// data beside them, and so does the DMX start code; ASCII shows them as hex. `DECODE?` tokens
    /// stay hex.
    #[test]
    fn address_and_command_follow_the_format() {
        let t = |k, v, f| text_of(|s| entry_text(s, &Entry::new(k, 0, 0, v, Fault::None), f));
        for (kind, value, hex, dec) in [
            (Kind::Device, 0x1A, "A1A", "A26"),
            (Kind::Device, 0x05, "A05", "A5"),
            (Kind::Device, 0xFFFF, "AFFFF", "A65535"),
            (Kind::Command, 0x45, "C45", "C69"),
            (Kind::Code, 0x17, "SC17", "SC23"),
            (Kind::Code, 0x00, "SC00", "SC0"),
        ] {
            assert_eq!(t(kind, value, Format::Hex), hex);
            assert_eq!(t(kind, value, Format::Ascii), hex);
            assert_eq!(t(kind, value, Format::Dec), dec);
        }
        let command = Entry::new(Kind::Command, 0, 0, 0x45, Fault::None);
        assert_eq!(text_of(|s| entry_token(s, &command)), "CM45");
    }
}
