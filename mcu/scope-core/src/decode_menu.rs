//! Measure > Decode menu fields: the packed option bits the menu keeps (like
//! `fft::MenuItem` / `fft::MenuOptions`: a small `u16` in `ui::menu::Menu`, never a big struct: the fw main loop holds
//! the menu on its stack and a bigger one shifts the hot code) and the pure helpers on them: the UART `Config`, the
//! bus-row label per protocol ("UART 9600 8N1", "I2C", "SPI Rise MSB", "CAN 125k", "LIN 9600"), the entry text per
//! kind and the `DECODE?` token per kind.
//!
//! Bits: 0 on, 1 Input (one lane protocols), 2..4 Baud (UART / LIN baud, CAN rate), 5 Bits, 6..7 Parity,
//! 8..9 Format, 10..12 protocol, 13 SPI edge, 14 SPI order, 15 lane swap (I2C / SPI: SCL / CLK = CH2).
//! UART and Modbus (the protocols with no SPI order) read bit 14 as the high bit of a 4-bit Baud index (`BAUDS`, 16
//! entries); every other protocol keeps the 3-bit field (LIN `BAUDS[0..8]`, CAN `CAN_RATES`).
//! `DecodeItem::OnOff` is the menu's Decode item: Off, UART, I2C, SPI, CAN, LIN = the on bit + the protocol field;
//! `DecodeItem::Input` reads bit 15 instead of bit 1 for a two-lane protocol.
use crate::decode_list::{Entry, Fault, Kind};
use crate::decode_uart::{Bits, Config, Parity};
use core::fmt::Write;

/// Option index of each `DecodeItem`, packed (`DecodeItem::shift`): 1 / 1 / 3 / 1 / 2 / 2 bits = 10 bits, then the
/// protocol (10..12), SPI edge / order (13, 14) and the lane swap (15).
pub type DecodeOptions = u16;

/// The Baud list in units of 50 baud (the Baud list; a u16 table is half the flash of `BAUDS`); the
/// default is index 3 = 9600. Indexes 0..7 are the 3-bit list of LIN (and of every options word of before), 8..15 are
/// UART / Modbus only (the high bit of the index is bit 14).
const BAUD_UNITS: [u16; 16] = [24, 48, 96, 192, 384, 768, 1152, 2304, 4608, 5000, 9216, 10_000, 18_432, 20_000, 30_000, 40_000];
const BAUD_UNIT: u32 = 50;
/// The Baud list in baud (host tests; the fw reads `BAUD_UNITS` through `baud`).
pub const BAUDS: [u32; 16] = {
    let mut b = [0; 16];
    let mut i = 0;
    while i < 16 {
        b[i] = BAUD_UNITS[i] as u32 * BAUD_UNIT;
        i += 1;
    }
    b
};
/// Default packed options: Off, CH1, 9600, 8 bits, no parity, Hex.
pub const DEFAULT: DecodeOptions = 3 << 2;

/// One menu item = one field of the options.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeItem {
    /// Off, UART, I2C, SPI, CAN, LIN (the on bit and the protocol).
    OnOff,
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
    /// The protocol field alone (UART, I2C, SPI, CAN, LIN), the on bit untouched: the TRIG page's Protocol item
    /// (Mode Serial) sets the protocol with decode Off or On; `OnOff` sets the same bits plus the on bit.
    Protocol,
}

/// How a decoded byte is shown inside its box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Hex,
    Ascii,
    Dec,
}

impl DecodeItem {
    pub const ALL: [DecodeItem; 9] = [
        DecodeItem::OnOff,
        DecodeItem::Input,
        DecodeItem::Baud,
        DecodeItem::Bits,
        DecodeItem::Parity,
        DecodeItem::Format,
        DecodeItem::SpiEdge,
        DecodeItem::SpiOrder,
        DecodeItem::Protocol,
    ];

    const fn shift(self) -> u32 {
        match self {
            DecodeItem::OnOff => 0,
            DecodeItem::Input => 1,
            DecodeItem::Baud => 2,
            DecodeItem::Bits => 5,
            DecodeItem::Parity => 6,
            DecodeItem::Format => 8,
            DecodeItem::SpiEdge => SPI_EDGE_BIT,
            DecodeItem::SpiOrder => SPI_ORDER_BIT,
            DecodeItem::Protocol => PROTOCOL_SHIFT,
        }
    }

    const fn mask(self) -> u16 {
        match self {
            DecodeItem::OnOff | DecodeItem::Input | DecodeItem::Bits | DecodeItem::SpiEdge | DecodeItem::SpiOrder => 1,
            DecodeItem::Baud | DecodeItem::Protocol => 7,
            DecodeItem::Parity | DecodeItem::Format => 3,
        }
    }

    /// Number of options of the item.
    pub const fn options(self) -> u8 {
        match self {
            DecodeItem::OnOff => Protocol::DECODE.len() as u8 + 1,
            DecodeItem::Protocol => Protocol::ALL.len() as u8,
            DecodeItem::Input | DecodeItem::Bits | DecodeItem::SpiEdge | DecodeItem::SpiOrder => 2,
            DecodeItem::Baud => 8,
            DecodeItem::Parity | DecodeItem::Format => 3,
        }
    }

    /// Number of options of the item in `o`: `options`, but the Baud list of UART / Modbus has 16.
    pub const fn options_in(self, o: DecodeOptions) -> u8 {
        match self {
            DecodeItem::Baud if hi_baud(o) => 16,
            _ => self.options(),
        }
    }

    /// Option index of this item in packed `o`.
    pub const fn get(self, o: DecodeOptions) -> u8 {
        match self {
            DecodeItem::Baud => baud_index(o) as u8,
            DecodeItem::OnOff => {
                if o & 1 == 0 {
                    0
                } else {
                    1 + protocol(o) as u8
                }
            }
            DecodeItem::Protocol => protocol(o).trigger_index(),
            DecodeItem::Input if protocol(o).two_lanes() => lanes_swapped(o) as u8,
            _ => ((o >> self.shift()) & self.mask()) as u8,
        }
    }

    /// `o` with this item's option set to `v` (clamped to the last option).
    pub const fn put(self, o: DecodeOptions, v: u8) -> DecodeOptions {
        let v = if v < self.options_in(o) { v } else { self.options_in(o) - 1 };
        match self {
            DecodeItem::Baud if hi_baud(o) => {
                (o & !(7 << 2 | 1 << SPI_ORDER_BIT)) | ((v as u16 & 7) << 2) | ((v as u16 >> 3) << SPI_ORDER_BIT)
            }
            DecodeItem::OnOff => {
                if v == 0 {
                    o & !1
                } else {
                    with_protocol(o, Protocol::DECODE[v as usize - 1]) | 1
                }
            }
            DecodeItem::Protocol => with_protocol(o, Protocol::ALL[v as usize]),
            DecodeItem::Input if protocol(o).two_lanes() => with_lanes_swapped(o, v == 1),
            _ => (o & !(self.mask() << self.shift())) | ((v as u16) << self.shift()),
        }
    }
}

/// The protocol decoded: bits 10..12 of the options (free before the protocol option; 0 = UART, so every options value
/// of before decodes UART). Set through `DecodeItem::OnOff` (the menu's Decode item).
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
    /// Modbus RTU on the UART bytes (one lane; the protocol field of UART plus bit 13).
    Modbus,
}

const PROTOCOL_SHIFT: u32 = 10;
const PROTOCOL_MASK: u16 = 7;

impl Protocol {
    /// The protocols the serial trigger knows (the TRIG page's Protocol item).
    pub const ALL: [Protocol; 6] = [Protocol::Uart, Protocol::I2c, Protocol::Spi, Protocol::Can, Protocol::Lin, Protocol::Dmx];
    /// The protocols of the Decode item, in menu order (after Off).
    pub const DECODE: [Protocol; 9] = [
        Protocol::Uart,
        Protocol::I2c,
        Protocol::Spi,
        Protocol::Can,
        Protocol::Lin,
        Protocol::Dmx,
        Protocol::OneWire,
        Protocol::Nec,
        Protocol::Modbus,
    ];

    /// The TRIG page's Protocol option of this protocol: a decode-only protocol shows as UART there.
    pub const fn trigger_index(self) -> u8 {
        if (self as u8) < Protocol::ALL.len() as u8 { self as u8 } else { 0 }
    }

    /// Lanes the protocol reads: I2C (SDA + SCL) and SPI (clock + data) both channels, lane A = CH1, lane B = CH2;
    /// the others the `Input` channel only.
    pub const fn two_lanes(self) -> bool {
        matches!(self, Protocol::I2c | Protocol::Spi)
    }

    /// The name in the Decode item, the `DECODE?` reply and the labels.
    pub const fn name(self) -> &'static str {
        ["UART", "I2C", "SPI", "CAN", "LIN", "DMX", "1-Wire", "NEC", "Modbus"][self as usize]
    }
}

/// The protocol of `o` (an unused field value reads as UART).
pub const fn protocol(o: DecodeOptions) -> Protocol {
    match (o >> PROTOCOL_SHIFT) & PROTOCOL_MASK {
        1 => Protocol::I2c,
        2 => Protocol::Spi,
        3 => Protocol::Can,
        4 => Protocol::Lin,
        5 => Protocol::Dmx,
        6 => Protocol::OneWire,
        7 => Protocol::Nec,
        // Modbus RTU is the UART field value with the view bit (a UART never uses bit 13; SPI's clock edge shares it)
        _ if (o >> MODBUS_BIT) & 1 == 1 => Protocol::Modbus,
        _ => Protocol::Uart,
    }
}

/// The Baud field of `o` is the 4-bit UART / Modbus index (bit 14 = its high bit), not the 3-bit field with the SPI order.
const fn hi_baud(o: DecodeOptions) -> bool {
    // protocol field 0 = UART, and Modbus (UART plus the view bit): no other protocol field value
    (o >> PROTOCOL_SHIFT) & PROTOCOL_MASK == 0
}

/// The Baud list index of `o`: 4 bits for UART / Modbus, else the 3-bit field.
const fn baud_index(o: DecodeOptions) -> usize {
    let low = (o >> 2) as usize & 7;
    if hi_baud(o) { low | (o >> SPI_ORDER_BIT & 1) as usize * 8 } else { low }
}

/// `o` with protocol `p`.
/// A change of protocol clears bit 13 (the SPI edge returns to Rising, Modbus is off) and bit 14 (the SPI order returns
/// to MSB, the high Baud bit is 0: a word of SPI use reads as its old baud), except between UART and Modbus, which share
/// the Baud list; the same protocol leaves `o` as is.
pub const fn with_protocol(o: DecodeOptions, p: Protocol) -> DecodeOptions {
    if protocol(o) as u8 == p as u8 {
        return o;
    }
    let o = if hi_baud(o) && matches!(p, Protocol::Uart | Protocol::Modbus) { o } else { o & !(1 << SPI_ORDER_BIT) };
    let field = if matches!(p, Protocol::Modbus) { 0 } else { p as u16 };
    let view = (matches!(p, Protocol::Modbus) as u16) << MODBUS_BIT;
    (o & !((PROTOCOL_MASK << PROTOCOL_SHIFT) | 1 << MODBUS_BIT)) | (field << PROTOCOL_SHIFT) | view
}

/// SPI clock edge the data is taken at: bit 13 of the options (free before; 0 = Rising).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpiEdge {
    Rising,
    Falling,
}

/// SPI bit order: bit 14 of the options (free before; 0 = MSB first).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpiOrder {
    MsbFirst,
    LsbFirst,
}

const SPI_EDGE_BIT: u32 = 13;
/// The Modbus view of the UART protocol field (see `protocol`).
const MODBUS_BIT: u32 = 13;
const SPI_ORDER_BIT: u32 = 14;
const SWAP_BIT: u32 = 15;

/// I2C / SPI lanes swapped: bit 15 of the options (free before; 0 = SCL / CLK = CH1, SDA / DATA = CH2).
pub const fn lanes_swapped(o: DecodeOptions) -> bool {
    (o >> SWAP_BIT) & 1 == 1
}

/// `o` with the lane swap `s`.
pub const fn with_lanes_swapped(o: DecodeOptions, s: bool) -> DecodeOptions {
    (o & !(1 << SWAP_BIT)) | ((s as u16) << SWAP_BIT)
}

/// The SPI clock edge of `o`.
pub const fn spi_edge(o: DecodeOptions) -> SpiEdge {
    if (o >> SPI_EDGE_BIT) & 1 == 1 {
        SpiEdge::Falling
    } else {
        SpiEdge::Rising
    }
}

/// `o` with SPI clock edge `e`.
pub const fn with_spi_edge(o: DecodeOptions, e: SpiEdge) -> DecodeOptions {
    (o & !(1 << SPI_EDGE_BIT)) | ((e as u16) << SPI_EDGE_BIT)
}

/// The SPI bit order of `o`.
pub const fn spi_order(o: DecodeOptions) -> SpiOrder {
    if (o >> SPI_ORDER_BIT) & 1 == 1 {
        SpiOrder::LsbFirst
    } else {
        SpiOrder::MsbFirst
    }
}

/// `o` with SPI bit order `b`.
pub const fn with_spi_order(o: DecodeOptions, b: SpiOrder) -> DecodeOptions {
    (o & !(1 << SPI_ORDER_BIT)) | ((b as u16) << SPI_ORDER_BIT)
}

/// The decode is on (any protocol).
pub const fn is_on(o: DecodeOptions) -> bool {
    o & 1 == 1
}

/// The input channel is CH2 (one-lane protocols: the Input item's bit).
pub const fn input_ch2(o: DecodeOptions) -> bool {
    (o >> 1) & 1 == 1
}

// One copy (size: inlined, the index logic costs more than a call in each of its two callers).
#[inline(never)]
pub const fn baud(o: DecodeOptions) -> u32 {
    BAUD_UNITS[baud_index(o)] as u32 * BAUD_UNIT
}

/// The CAN bit rates the 3-bit Baud field selects for protocol CAN (the UART list `BAUDS` is not used there).
pub const CAN_RATES: [u32; 8] = [10_000, 20_000, 50_000, 100_000, 125_000, 250_000, 500_000, 1_000_000];

/// The CAN bit rate of `o` (bit/s): the Baud field's code indexes `CAN_RATES`.
pub const fn can_bit_rate(o: DecodeOptions) -> u32 {
    CAN_RATES[(o >> 2) as usize & 7]
}

pub const fn format(o: DecodeOptions) -> Format {
    match DecodeItem::Format.get(o) {
        0 => Format::Hex,
        1 => Format::Ascii,
        _ => Format::Dec,
    }
}

/// The decoder config of `o` for a record at `sample_rate` samples/s (what the main-loop feeding builds the `Uart` from).
pub fn config(o: DecodeOptions, sample_rate: u32) -> Config {
    Config {
        baud: baud(o),
        // a Modbus RTU byte always has 8 data bits; the word may still hold the UART's 7
        bits: if DecodeItem::Bits.get(o) == 0 || protocol(o) == Protocol::Modbus { Bits::Eight } else { Bits::Seven },
        parity: match DecodeItem::Parity.get(o) {
            0 => Parity::None,
            1 => Parity::Even,
            _ => Parity::Odd,
        },
        sample_rate,
    }
}

/// Bus-row label "UART 9600 8N1": baud, data bits, parity letter N / E / O, one stop bit.
// Cold (draw): own section, kept out of the fast-flash hot patterns (fw memory.x T4).
#[inline(never)]
pub fn label<W: Write>(w: &mut W, o: DecodeOptions) -> core::fmt::Result {
    // Plain writes, no write!: core::fmt::write sits in slow flash (hot_calls.py, statsband2).
    match protocol(o) {
        Protocol::Uart => uart_label(w, o),
        Protocol::I2c => w.write_str("I2C"),
        Protocol::Spi => {
            w.write_str(if spi_edge(o) == SpiEdge::Rising { "SPI Rise " } else { "SPI Fall " })?;
            w.write_str(if spi_order(o) == SpiOrder::MsbFirst { "MSB" } else { "LSB" })
        }
        Protocol::Can => {
            let r = can_bit_rate(o);
            w.write_str("CAN ")?;
            dec(w, if r >= 1_000_000 { r / 1_000_000 } else { r / 1000 })?;
            w.write_char(if r >= 1_000_000 { 'M' } else { 'k' })
        }
        Protocol::Lin => {
            w.write_str("LIN ")?;
            dec(w, baud(o))
        }
        Protocol::Dmx | Protocol::OneWire | Protocol::Nec | Protocol::Modbus => label_s7(w, o),
    }
}

/// The label of the four protocols (DMX512, 1-Wire, NEC, Modbus): cold (memory.x), called from `label`
/// only while one of them is selected.
#[inline(never)]
fn label_s7<W: Write>(w: &mut W, o: DecodeOptions) -> core::fmt::Result {
    match protocol(o) {
        Protocol::Dmx => w.write_str("DMX512"),
        Protocol::OneWire => w.write_str("1-Wire"),
        Protocol::Nec => w.write_str("NEC IR"),
        _ => {
            w.write_str("Modbus ")?;
            dec(w, baud(o))?;
            w.write_str(" 8")?;
            w.write_char(['N', 'E', 'O'][DecodeItem::Parity.get(o).min(2) as usize])
        }
    }
}

fn uart_label<W: Write>(w: &mut W, o: DecodeOptions) -> core::fmt::Result {
    let bits = if DecodeItem::Bits.get(o) == 0 { '8' } else { '7' };
    let parity = ['N', 'E', 'O'][DecodeItem::Parity.get(o).min(2) as usize];
    w.write_str("UART ")?;
    dec(w, baud(o))?;
    w.write_char(' ')?;
    w.write_char(bits)?;
    w.write_char(parity)?;
    w.write_char('1')
}

/// One decoded byte as text: Hex "41" (two upper-case digits), ASCII "A" (printable 0x20..=0x7E, else "."), Dec "65".
#[inline(never)]
pub fn byte_text<W: Write>(w: &mut W, byte: u8, f: Format) -> core::fmt::Result {
    match f {
        Format::Hex => hex(w, byte.into(), 2),
        Format::Ascii => w.write_char(if (0x20..0x7F).contains(&byte) { byte as char } else { '.' }),
        Format::Dec => dec(w, byte as u32),
    }
}

/// `v` in upper-case hex with at least `min` digits (no `core::fmt::write`).
fn hex<W: Write>(w: &mut W, v: u32, min: u32) -> core::fmt::Result {
    let mut d = 1;
    while d < 8 && v >> (4 * d) != 0 {
        d += 1;
    }
    for i in (0..d.max(min)).rev() {
        w.write_char(b"0123456789ABCDEF"[((v >> (4 * i)) & 15) as usize] as char)?;
    }
    Ok(())
}

/// `v` in decimal for Format Dec, else hex with at least `min` digits.
fn num<W: Write>(w: &mut W, v: u32, f: Format, min: u32) -> core::fmt::Result {
    if f == Format::Dec {
        dec(w, v)
    } else {
        hex(w, v, min)
    }
}

/// One entry as the bus row's box text: Start "S", Stop "P", Address "50W" / "50R" (7-bit address + R/W),
/// Id / Check = the value, Control "C4" (DLC, "R" = remote frame), Break "BRK", Sync "SYN", Ack "ACK" / "NAK",
/// Error "ERR", Data = the word in `f` (`byte_text`). Format Ascii shows the numbers as hex.
#[inline(never)]
pub fn entry_text<W: Write>(w: &mut W, e: &Entry, f: Format) -> core::fmt::Result {
    match e.kind {
        Kind::Data => byte_text(w, e.byte(), f),
        Kind::Address => {
            num(w, e.value >> 1, f, 2)?;
            w.write_char(if e.value & 1 == 1 { 'R' } else { 'W' })
        }
        Kind::Start => w.write_char('S'),
        Kind::Stop => w.write_char('P'),
        Kind::Id | Kind::Check => num(w, e.value, f, 1),
        Kind::Control => {
            w.write_char('C')?;
            dec(w, e.value & 15)?;
            if e.value & 0x10 != 0 {
                w.write_char('R')?;
            }
            Ok(())
        }
        Kind::Break => w.write_str("BRK"),
        Kind::Sync => w.write_str("SYN"),
        Kind::Ack => w.write_str(if e.value == 1 { "ACK" } else { "NAK" }),
        Kind::Error => w.write_str("ERR"),
        Kind::Reset | Kind::Device | Kind::Command | Kind::Repeat | Kind::Code => entry_text_s7(w, e),
    }
}

/// The box text of the entry kinds only the decoders produce (1-Wire Reset / Device / Command, NEC Repeat / Code):
/// cold (memory.x), called from `entry_text` only for those kinds. Any other kind never reaches it.
#[inline(never)]
fn entry_text_s7<W: Write>(w: &mut W, e: &Entry) -> core::fmt::Result {
    match e.kind {
        Kind::Reset => w.write_str(if e.value == 1 { "RST" } else { "RST?" }),
        Kind::Device => {
            w.write_char('A')?;
            hex(w, e.value, 2)
        }
        Kind::Command => {
            w.write_char('C')?;
            hex(w, e.value, 2)
        }
        Kind::Repeat => w.write_str("REP"),
        _ => {
            w.write_str("SC")?;
            hex(w, e.value, 2)
        }
    }
}

/// One entry as a `DECODE?` token: the kind tag (D data, A address, S start, P stop, ID, C control, CK check, BRK, SYN,
/// ACK, ERR) + the value in hex of >= 2 digits (none for S, P, BRK, ERR); "!" after it when the entry has a fault.
/// Examples: "", "AA0" (address byte 0xA0), "ID100", "C04" (DLC 4), "CK1A5F".
#[inline(never)]
pub fn entry_token<W: Write>(w: &mut W, e: &Entry) -> core::fmt::Result {
    let (tag, val) = match e.kind {
        Kind::Data => ("D", true),
        Kind::Address => ("A", true),
        Kind::Start => ("S", false),
        Kind::Stop => ("P", false),
        Kind::Id => ("ID", true),
        Kind::Control => ("C", true),
        Kind::Check => ("CK", true),
        Kind::Break => ("BRK", false),
        Kind::Sync => ("SYN", true),
        Kind::Ack => ("ACK", true),
        Kind::Error => ("ERR", false),
        Kind::Code => ("SC", true),
        Kind::Reset => ("RST", true),
        Kind::Device => ("DV", true),
        Kind::Command => ("CM", true),
        Kind::Repeat => ("REP", false),
    };
    w.write_str(tag)?;
    if val {
        hex(w, e.value, 2)?;
    }
    if e.fault != Fault::None {
        w.write_char('!')?;
    }
    Ok(())
}

/// The `input` word of `DECODE?`: CH1 / CH2 (one lane), CH1+CH2 / CH2+CH1 (I2C / SPI: SCL / CLK first).
pub const fn input_name(o: DecodeOptions) -> &'static str {
    if protocol(o).two_lanes() {
        ["CH1+CH2", "CH2+CH1"][lanes_swapped(o) as usize]
    } else {
        ["CH1", "CH2"][input_ch2(o) as usize]
    }
}

/// The `baud` number of `DECODE?`: the UART / LIN baud, the CAN bit rate, 0 for I2C / SPI.
pub const fn bus_rate(o: DecodeOptions) -> u32 {
    match protocol(o) {
        Protocol::Uart | Protocol::Lin | Protocol::Modbus => baud(o),
        Protocol::Can => can_bit_rate(o),
        Protocol::Dmx => crate::decode_dmx::BAUD,
        Protocol::OneWire | Protocol::Nec => 0,
        Protocol::I2c | Protocol::Spi => 0,
    }
}

/// `v` in decimal by `write_char` (no `core::fmt::write`, see `label`).
fn dec<W: Write>(w: &mut W, v: u32) -> core::fmt::Result {
    let mut digits = [0u8; 10]; // u32::MAX has 10 digits, least significant first
    let (mut rest, mut n) = (v, 0);
    loop {
        digits[n] = (rest % 10) as u8;
        rest /= 10;
        n += 1;
        if rest == 0 {
            break;
        }
    }
    digits[..n].iter().rev().try_for_each(|&d| w.write_char((b'0' + d) as char))
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use std::string::String;

    #[test]
    fn default_is_off_ch1_9600_8n1_hex() {
        let o = DEFAULT;
        assert!(!is_on(o) && !input_ch2(o));
        assert_eq!(baud(o), 9600);
        assert_eq!(format(o), Format::Hex);
        let c = config(o, 1_000_000);
        assert_eq!((c.baud, c.bits, c.parity, c.sample_rate), (9600, Bits::Eight, Parity::None, 1_000_000));
    }

    #[test]
    fn every_item_writes_its_own_bits_only() {
        for item in DecodeItem::ALL {
            for v in 0..item.options_in(DEFAULT) {
                let o = item.put(DEFAULT, v);
                assert_eq!(item.get(o), v, "{item:?} {v}");
                // OnOff and Protocol share the protocol bits by design (`protocol_item_leaves_the_on_bit`)
                let shared = |a: DecodeItem, b: DecodeItem| matches!((a, b), (DecodeItem::OnOff, DecodeItem::Protocol) | (DecodeItem::Protocol, DecodeItem::OnOff))
                    // Modbus = the UART field + the SPI edge bit (`protocol`): a protocol change resets that bit
                    || matches!((a, b), (DecodeItem::OnOff | DecodeItem::Protocol, DecodeItem::SpiEdge))
                    // the UART / Modbus Baud index 8..15 sets bit 14, which SPI reads as its bit order (`hi_baud`)
                    || matches!((a, b), (DecodeItem::Baud, DecodeItem::SpiOrder) | (DecodeItem::SpiOrder, DecodeItem::Baud));
                for other in DecodeItem::ALL.into_iter().filter(|&i| i != item && !shared(item, i)) {
                    assert_eq!(other.get(o), other.get(DEFAULT), "{item:?} {v} touched {other:?}");
                }
            }
            assert_eq!(item.get(item.put(DEFAULT, 99)), item.options_in(DEFAULT) - 1, "{item:?} clamps");
        }
        assert!(DecodeItem::ALL.iter().all(|i| i.mask() << i.shift() < 1 << 15), "below the lane swap bit");
    }

    /// The Protocol item writes the protocol bits of `OnOff` and never the on bit.
    #[test]
    fn protocol_item_leaves_the_on_bit() {
        for (i, p) in Protocol::ALL.into_iter().enumerate() {
            for on in [0u16, 1] {
                let o = DecodeItem::Protocol.put(DEFAULT | on, i as u8);
                assert_eq!(protocol(o), p);
                assert_eq!(o & 1, on, "on bit of {p:?}");
                assert_eq!(DecodeItem::Protocol.get(o), i as u8);
                assert_eq!(DecodeItem::OnOff.get(o), if on == 1 { 1 + i as u8 } else { 0 });
                assert_eq!(o, with_protocol(DEFAULT | on, p), "same bits as OnOff");
            }
        }
        assert_eq!(DecodeItem::Protocol.get(6 << 10), 0, "a decode-only protocol reads as UART");
    }

    #[test]
    fn labels() {
        let mut s = String::new();
        label(&mut s, DEFAULT).unwrap();
        assert_eq!(s, "UART 9600 8N1");
        let o = DecodeItem::Parity.put(DecodeItem::Bits.put(DecodeItem::Baud.put(DEFAULT, 7), 1), 1);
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
        assert_eq!((t(0x41, Format::Ascii).as_str(), t(0x0A, Format::Ascii).as_str(), t(0x7F, Format::Ascii).as_str()), ("A", ".", "."));
        assert_eq!((t(0x41, Format::Dec).as_str(), t(0, Format::Dec).as_str(), t(255, Format::Dec).as_str()), ("65", "0", "255"));
    }

    #[test]
    fn protocol_field_free_bits() {
        assert_eq!(protocol(DEFAULT), Protocol::Uart);
        for p in Protocol::ALL {
            let o = with_protocol(DecodeItem::Format.put(DEFAULT, 2), p);
            assert_eq!((protocol(o), format(o), baud(o)), (p, Format::Dec, 9600));
            assert_eq!(o & 0x3FF, DecodeItem::Format.put(DEFAULT, 2), "the 10 item bits unchanged");
        }
        assert!(Protocol::I2c.two_lanes() && Protocol::Spi.two_lanes());
        assert!(!Protocol::Uart.two_lanes() && !Protocol::Can.two_lanes() && !Protocol::Lin.two_lanes());
    }

    #[test]
    fn spi_fields_free_bits() {
        assert_eq!((spi_edge(DEFAULT), spi_order(DEFAULT)), (SpiEdge::Rising, SpiOrder::MsbFirst));
        let base = with_protocol(DecodeItem::Format.put(DEFAULT, 2), Protocol::Spi);
        for e in [SpiEdge::Rising, SpiEdge::Falling] {
            for b in [SpiOrder::MsbFirst, SpiOrder::LsbFirst] {
                let o = with_spi_order(with_spi_edge(base, e), b);
                assert_eq!((spi_edge(o), spi_order(o)), (e, b));
                assert_eq!((protocol(o), format(o), baud(o)), (Protocol::Spi, Format::Dec, 9600));
                assert_eq!(o & 0x1FFF, base, "the item and protocol bits unchanged");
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
        // Off, then Protocol::DECODE = the on bit + the protocol field
        assert_eq!(DecodeItem::OnOff.options() as usize, Protocol::DECODE.len() + 1);
        let mut seen = std::vec::Vec::new();
        for v in 0..DecodeItem::OnOff.options() {
            let o = DecodeItem::OnOff.put(DEFAULT, v);
            assert_eq!(DecodeItem::OnOff.get(o), v);
            seen.push((is_on(o), protocol(o)));
        }
        assert_eq!(seen[0].0, false);
        assert_eq!(seen[1..].iter().map(|s| s.1).collect::<std::vec::Vec<_>>(), Protocol::DECODE);
        assert!(seen[1..].iter().all(|s| s.0));
        // Off keeps the protocol field; On after Off restarts the list at UART
        let i2c = DecodeItem::OnOff.put(DEFAULT, 2);
        assert_eq!(protocol(DecodeItem::OnOff.put(i2c, 0)), Protocol::I2c);
        // Input: CH1 / CH2 one lane; lane order for I2C / SPI (bit 15), the one-lane bit untouched
        let ch2 = DecodeItem::Input.put(DEFAULT, 1);
        assert!(input_ch2(ch2) && !lanes_swapped(ch2));
        let o = DecodeItem::Input.put(i2c, 1);
        assert!(lanes_swapped(o) && DecodeItem::Input.get(o) == 1 && !input_ch2(o));
        assert_eq!((input_name(o), input_name(i2c), input_name(ch2), input_name(DEFAULT)), ("CH2+CH1", "CH1+CH2", "CH2", "CH1"));
        assert_eq!(DecodeItem::Input.get(with_protocol(o, Protocol::Can)), 0, "one lane again: bit 1");
        // SPI items = bits 13 / 14
        let spi = DecodeItem::OnOff.put(DEFAULT, 3);
        let o = DecodeItem::SpiOrder.put(DecodeItem::SpiEdge.put(spi, 1), 1);
        assert_eq!((spi_edge(o), spi_order(o)), (SpiEdge::Falling, SpiOrder::LsbFirst));
    }

    /// UART / Modbus read the 16 entry Baud list (bit 14 = high index bit); LIN and CAN keep 8; a word of SPI use
    /// (bit 14 = LSB first) reads as its old baud after a protocol change, and a UART word keeps its baud into Modbus.
    #[test]
    fn baud_list_reaches_2m_for_uart_and_modbus_only() {
        let on = |p: Protocol| with_protocol(DecodeItem::OnOff.put(DEFAULT, 1), p);
        assert_eq!(BAUDS[8..], [230_400, 250_000, 460_800, 500_000, 921_600, 1_000_000, 1_500_000, 2_000_000]);
        for p in [Protocol::Uart, Protocol::Modbus] {
            assert_eq!(DecodeItem::Baud.options_in(on(p)), 16);
            for (i, &b) in BAUDS.iter().enumerate() {
                let o = DecodeItem::Baud.put(on(p), i as u8);
                assert_eq!((DecodeItem::Baud.get(o), baud(o), protocol(o)), (i as u8, b, p));
                assert_eq!(DecodeItem::Parity.get(o), 0, "other fields untouched");
            }
            assert_eq!(baud(DecodeItem::Baud.put(on(p), 99)), 2_000_000, "clamps to the last entry");
        }
        for p in [Protocol::Lin, Protocol::Can, Protocol::Spi, Protocol::I2c] {
            assert_eq!(DecodeItem::Baud.options_in(on(p)), 8, "{p:?}");
        }
        // LIN: 3 bit field, a put past 7 clamps and never sets bit 14
        let lin = DecodeItem::Baud.put(on(Protocol::Lin), 12);
        assert_eq!((baud(lin), lin >> 14 & 1), (115_200, 0));
        // a saved word of SPI use (LSB first = bit 14, baud field 3 = 9600) read after a protocol change: its old baud
        let spi = with_spi_order(on(Protocol::Spi), SpiOrder::LsbFirst);
        assert_eq!(spi >> 14 & 1, 1);
        for p in [Protocol::Uart, Protocol::Modbus, Protocol::Lin] {
            let o = with_protocol(spi, p);
            assert_eq!((baud(o), DecodeItem::Baud.get(o)), (9600, 3), "{p:?}");
        }
        // UART at 921600 -> Modbus keeps it; -> LIN / SPI the low 3 bits only (index 12 = 4 + 8: 19200 / SPI order MSB)
        let u = DecodeItem::Baud.put(on(Protocol::Uart), 12);
        assert_eq!(baud(with_protocol(u, Protocol::Modbus)), 921_600);
        assert_eq!(baud(with_protocol(u, Protocol::Lin)), 19_200);
        assert_eq!(spi_order(with_protocol(u, Protocol::Spi)), SpiOrder::MsbFirst);
        // the menu label and DECODE? baud
        let l = |o| text_of(|s| label(s, o));
        assert_eq!(l(u), "UART 921600 8N1");
        assert_eq!(bus_rate(with_protocol(u, Protocol::Modbus)), 921_600);
    }

    #[test]
    fn labels_per_protocol() {
        let l = |o| text_of(|s| label(s, o));
        let on = |p: Protocol| with_protocol(DecodeItem::OnOff.put(DEFAULT, 1), p);
        assert_eq!(l(on(Protocol::Uart)), "UART 9600 8N1");
        assert_eq!(l(on(Protocol::I2c)), "I2C");
        assert_eq!(l(on(Protocol::Spi)), "SPI Rise MSB");
        assert_eq!(l(with_spi_order(with_spi_edge(on(Protocol::Spi), SpiEdge::Falling), SpiOrder::LsbFirst)), "SPI Fall LSB");
        let can = |code| with_protocol(DecodeItem::Baud.put(DEFAULT, code), Protocol::Can);
        assert_eq!((l(can(4)).as_str(), l(can(0)).as_str(), l(can(7)).as_str(), l(can(3)).as_str()), ("CAN 125k", "CAN 10k", "CAN 1M", "CAN 100k"));
        assert_eq!(l(with_protocol(DEFAULT, Protocol::Lin)), "LIN 9600");
        assert_eq!(l(with_protocol(DecodeItem::Baud.put(DEFAULT, 7), Protocol::Lin)), "LIN 115200");
        assert_eq!((bus_rate(can(4)), bus_rate(on(Protocol::I2c)), bus_rate(DEFAULT)), (125_000, 0, 9600));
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
        assert_eq!(t(e(Kind::Check, 0x1A5F, Fault::Crc), Format::Hex), "1A5F");
        assert_eq!(t(e(Kind::Break, 0, Fault::None), Format::Hex), "BRK");
        assert_eq!(t(e(Kind::Sync, 0x55, Fault::None), Format::Hex), "SYN");
        assert_eq!((t(e(Kind::Ack, 1, Fault::None), Format::Hex).as_str(), t(e(Kind::Ack, 0, Fault::NoAck), Format::Hex).as_str()), ("ACK", "NAK"));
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
        assert_eq!((k(e(Kind::Ack, 1, Fault::None)).as_str(), k(e(Kind::Ack, 0, Fault::NoAck)).as_str()), ("ACK01", "ACK00!"));
        assert_eq!(k(e(Kind::Error, 0, Fault::Stuff)), "ERR!");
        assert_eq!(k(e(Kind::Id, 0x1FFF_FFFF, Fault::None)), "ID1FFFFFFF");
    }

    #[test]
    fn new_protocols_round_trip_and_label() {
        for (i, p) in Protocol::DECODE.iter().enumerate() {
            let o = DecodeItem::OnOff.put(DEFAULT, i as u8 + 1);
            assert_eq!((protocol(o), is_on(o)), (*p, true));
            // the TRIG page's Protocol item shows a decode-only protocol as UART
            assert_eq!(DecodeItem::Protocol.get(o), p.trigger_index());
        }
        // Modbus = UART field + bit 13: a change of protocol resets the bit, the same protocol keeps `o`
        let m = DecodeItem::OnOff.put(DEFAULT, 9);
        assert_eq!(protocol(m), Protocol::Modbus);
        assert_eq!(protocol(with_protocol(m, Protocol::Uart)), Protocol::Uart);
        assert_eq!(with_protocol(m, Protocol::Modbus), m);
        let spi = with_spi_edge(with_protocol(DEFAULT, Protocol::Spi), SpiEdge::Falling);
        assert_eq!((protocol(spi), spi_edge(spi)), (Protocol::Spi, SpiEdge::Falling));
        assert_eq!(protocol(with_protocol(spi, Protocol::Modbus)), Protocol::Modbus);
        assert_eq!(spi_edge(with_protocol(with_protocol(spi, Protocol::Modbus), Protocol::Spi)), SpiEdge::Rising);
        let o = DecodeItem::Parity.put(m, 1);
        assert_eq!(text_of(|s| label(s, o)), "Modbus 9600 8E");
        assert_eq!(text_of(|s| label(s, DecodeItem::OnOff.put(DEFAULT, 6))), "DMX512");
        assert_eq!(text_of(|s| label(s, DecodeItem::OnOff.put(DEFAULT, 7))), "1-Wire");
        assert_eq!(text_of(|s| label(s, DecodeItem::OnOff.put(DEFAULT, 8))), "NEC IR");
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
}
