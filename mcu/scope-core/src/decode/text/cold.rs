//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;
use crate::decode::list::led_parts;
use crate::decode::onewire::rom_command;

/// The box text of 1-Wire Reset and RomCommand, NEC and Modbus address (Device) and
/// command, NEC Repeat and the DMX start code (Code), the LED strip pixels (Led, LedRgbw): called
/// from `entry_text` only for those. Any other entry never reaches it.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub(super) fn entry_text_cold<W: Write>(w: &mut W, e: &Entry, f: Format) -> core::fmt::Result {
    match e.kind {
        Kind::Reset => w.write_str(if e.value == 1 { "RST" } else { "RST?" }),
        Kind::Device | Kind::Command => {
            w.write_char(if e.kind == Kind::Device { 'A' } else { 'C' })?;
            num(w, e.value, f, 2)
        }
        Kind::RomCommand => w.write_str(rom_command(e.byte()).unwrap_or("")),
        Kind::Repeat => w.write_str(e.kind.words().tag),
        Kind::Led => {
            let (number, colour) = led_parts(e.value);
            if let Some(number) = number {
                write_dec(w, u64::from(number), 0)?;
                w.write_char(':')?;
            }
            hex(w, colour, 6)
        }
        Kind::LedRgbw => hex(w, e.value, 8),
        _ => {
            w.write_str(e.kind.words().tag)?;
            num(w, e.value, f, 2)
        }
    }
}
