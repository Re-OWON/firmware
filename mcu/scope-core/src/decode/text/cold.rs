//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

/// The label of the five protocols (DMX512, 1-Wire, NEC, Modbus, WS2812): called from
/// `label` only while one of them is selected.
#[inline(never)]
pub(super) fn label_cold<W: Write>(w: &mut W, o: DecodeOptions) -> core::fmt::Result {
    match protocol(o) {
        Protocol::Dmx => w.write_str("DMX512"),
        Protocol::OneWire => w.write_str("1-Wire"),
        Protocol::Nec => w.write_str("NEC IR"),
        Protocol::Ws2812 => w.write_str("WS2812"),
        _ => {
            w.write_str("Modbus ")?;
            write_dec(w, u64::from(baud(o)), 0)?;
            w.write_str(" 8")?;
            w.write_char(['N', 'E', 'O'][o.parity as usize])
        }
    }
}

/// The box text of 1-Wire Reset, NEC and Modbus address (Device) and command, NEC Repeat and the
/// DMX start code (Code), the LED strip pixel (Led): called from `entry_text` only for those
/// kinds. Any other kind never reaches it.
#[inline(never)]
pub(super) fn entry_text_cold<W: Write>(w: &mut W, e: &Entry, f: Format) -> core::fmt::Result {
    match e.kind {
        Kind::Reset => w.write_str(if e.value == 1 { "RST" } else { "RST?" }),
        Kind::Device | Kind::Command => {
            w.write_char(if e.kind == Kind::Device { 'A' } else { 'C' })?;
            num(w, e.value, f, 2)
        }
        Kind::Repeat => w.write_str(e.kind.words().tag),
        Kind::Led => {
            write_dec(w, u64::from(e.value >> 24), 0)?;
            w.write_char(':')?;
            hex(w, e.value & 0xFF_FFFF, 6)
        }
        _ => {
            w.write_str(e.kind.words().tag)?;
            num(w, e.value, f, 2)
        }
    }
}
