//! Measure > Decode texts: the bus-row label per protocol ("UART 9600 8N1", "I2C", "SPI Rise MSB",
//! "CAN 125k", "LIN 9600", ...), the entry text per kind and the `DECODE?` token per kind. The
//! options these read are `decode::menu`; every number is written by `text::write_dec` / `hex`
//! (no `core::fmt::write`, it sits in slow flash).
use crate::decode::list::{Entry, Fault, Kind};
use crate::decode::menu::{
    DecodeOptions, Format, Protocol, SpiEdge, SpiOrder, baud, can_bit_rate, protocol, spi_edge,
    spi_order,
};
use crate::decode::uart::Bits;
use crate::text::write_dec;
use core::fmt::Write;

/// Bus-row label "UART 9600 8N1": baud, data bits, parity letter N / E / O, one stop bit.
// Cold (draw): own section, kept out of the fast-flash hot patterns (fw memory.x T4).
#[inline(never)]
pub fn label<W: Write>(w: &mut W, o: DecodeOptions) -> core::fmt::Result {
    // Plain writes, no write!: core::fmt::write sits in slow flash.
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
            write_dec(w, u64::from(if r >= 1_000_000 { r / 1_000_000 } else { r / 1000 }), 0)?;
            w.write_char(if r >= 1_000_000 { 'M' } else { 'k' })
        }
        Protocol::Lin => {
            w.write_str("LIN ")?;
            write_dec(w, u64::from(baud(o)), 0)
        }
        Protocol::Dmx | Protocol::OneWire | Protocol::Nec | Protocol::Modbus => label_s7(w, o),
    }
}

/// The label of the four protocols (DMX512, 1-Wire, NEC, Modbus): cold (memory.x), called from
/// `label` only while one of them is selected.
#[inline(never)]
fn label_s7<W: Write>(w: &mut W, o: DecodeOptions) -> core::fmt::Result {
    match protocol(o) {
        Protocol::Dmx => w.write_str("DMX512"),
        Protocol::OneWire => w.write_str("1-Wire"),
        Protocol::Nec => w.write_str("NEC IR"),
        _ => {
            w.write_str("Modbus ")?;
            write_dec(w, u64::from(baud(o)), 0)?;
            w.write_str(" 8")?;
            w.write_char(['N', 'E', 'O'][o.parity as usize])
        }
    }
}

fn uart_label<W: Write>(w: &mut W, o: DecodeOptions) -> core::fmt::Result {
    let bits = if o.bits == Bits::Eight { '8' } else { '7' };
    let parity = ['N', 'E', 'O'][o.parity as usize];
    w.write_str("UART ")?;
    write_dec(w, u64::from(baud(o)), 0)?;
    w.write_char(' ')?;
    w.write_char(bits)?;
    w.write_char(parity)?;
    w.write_char('1')
}

/// One decoded byte as text: Hex "41" (two upper-case digits), ASCII "A" (printable 0x20..=0x7E,
/// else "."), Dec "65".
#[inline(never)]
pub fn byte_text<W: Write>(w: &mut W, byte: u8, f: Format) -> core::fmt::Result {
    match f {
        Format::Hex => hex(w, byte.into(), 2),
        Format::Ascii => {
            w.write_char(if (0x20..0x7F).contains(&byte) { byte as char } else { '.' })
        }
        Format::Dec => write_dec(w, u64::from(byte), 0),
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
    if f == Format::Dec { write_dec(w, u64::from(v), 0) } else { hex(w, v, min) }
}

/// One entry as the bus row's box text: Start "S", Stop "P", Address "50W" / "50R" (7-bit address +
/// R/W), Id / Check = the value, Control "C4" (DLC, "R" = remote frame), Break "BRK", Sync "SYN",
/// Ack "ACK" / "NAK", Error "ERR", Data = the word in `f` (`byte_text`). Format Ascii shows the
/// numbers as hex.
#[inline(never)]
pub fn entry_text<W: Write>(w: &mut W, e: &Entry, f: Format) -> core::fmt::Result {
    match e.kind {
        Kind::Data => byte_text(w, e.byte(), f),
        Kind::Address => {
            num(w, e.value >> 1, f, 2)?;
            w.write_char(if e.value & 1 == 1 { 'R' } else { 'W' })
        }
        Kind::Id | Kind::Check => num(w, e.value, f, 1),
        Kind::Control => {
            w.write_str(e.kind.words().tag)?;
            write_dec(w, u64::from(e.value & 15), 0)?;
            if e.value & 0x10 != 0 {
                w.write_char('R')?;
            }
            Ok(())
        }
        Kind::Ack => w.write_str(if e.value == 1 { e.kind.words().tag } else { "NAK" }),
        Kind::Start | Kind::Stop | Kind::Break | Kind::Sync | Kind::Error => {
            w.write_str(e.kind.words().tag)
        }
        Kind::Reset | Kind::Device | Kind::Command | Kind::Repeat | Kind::Code => {
            entry_text_s7(w, e, f)
        }
    }
}

/// The box text of 1-Wire Reset, NEC and Modbus address (Device) and command, NEC Repeat and the
/// DMX start code (Code): cold (memory.x), called from `entry_text` only for those
/// kinds. Any other kind never reaches it.
#[inline(never)]
fn entry_text_s7<W: Write>(w: &mut W, e: &Entry, f: Format) -> core::fmt::Result {
    match e.kind {
        Kind::Reset => w.write_str(if e.value == 1 { "RST" } else { "RST?" }),
        Kind::Device | Kind::Command => {
            w.write_char(if e.kind == Kind::Device { 'A' } else { 'C' })?;
            num(w, e.value, f, 2)
        }
        Kind::Repeat => w.write_str(e.kind.words().tag),
        _ => {
            w.write_str(e.kind.words().tag)?;
            num(w, e.value, f, 2)
        }
    }
}

/// One entry as a `DECODE?` token: the kind tag (D data, A address, S start, P stop, ID, C control,
/// CK check, BRK, SYN, ACK, ERR) + the value in hex of >= 2 digits (none for S, P, BRK, ERR); "!"
/// after it when the entry has a fault. Examples: "", "AA0" (address byte 0xA0), "ID100", "C04"
/// (DLC 4), "CK1A5F".
#[inline(never)]
pub fn entry_token<W: Write>(w: &mut W, e: &Entry) -> core::fmt::Result {
    let words = e.kind.words();
    w.write_str(words.tag)?;
    if words.tag_value {
        hex(w, e.value, 2)?;
    }
    if e.fault != Fault::None {
        w.write_char('!')?;
    }
    Ok(())
}
