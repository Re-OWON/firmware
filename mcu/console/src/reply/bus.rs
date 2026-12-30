//! Bus and memory probe replies: `REG`, `MEM`.
use super::line;
use super::raw::{self, words};
use crate::{Line, ReplyText, reply_lit};
use core::fmt::Write as _;
use core::ops::Range;

/// `REG <r> <v>` (read: the value read; write: the value written) as the record `%REG <r> <v>`.
pub fn reg(reg: u8, value: u16) -> impl ReplyText {
    move |out: &mut Line| raw::put_words(out, "REG", &words![reg, value])
}

/// `REG <r> <v>` on the row of the display's serial bus: only the display setup writes it.
pub fn reg_not_written(reg: u8) -> impl ReplyText {
    line(move |out| {
        let _ = write!(out, "ERR REG {} is not written by hand", u32::from(reg));
    })
}

/// Most bytes of one `MEM?`: the reply stays one line below `LINE_CAP`.
pub const MEM_MAX: u32 = 144;

/// `MEM <hex addr> <hex len> <hex bytes>`, or `ERR MEM range` when the `len` bytes from `addr` are
/// not 1 to `MEM_MAX` bytes inside one of `spaces`. `read` gives the byte at an address and is
/// called for addresses inside `spaces` only.
pub fn memory(
    addr: u32,
    len: u32,
    spaces: [Range<u32>; 2],
    read: impl Fn(u32) -> u8,
) -> impl ReplyText {
    move |out: &mut Line| {
        let inside = |s: &Range<u32>| s.contains(&addr) && len <= s.end - addr;
        if !(1..=MEM_MAX).contains(&len) || !spaces.iter().any(inside) {
            return out.say(reply_lit(lit!(b"ERR MEM range")));
        }
        out.say(line(|out| {
            let _ = write!(out, "MEM {addr:x} {len:x} ");
            let _ = out.put_hex((addr..addr + len).map(read));
        }));
    }
}

/// `FPGA?`, second line: slot A holds an image that only a power-on loads.
pub fn power_cycle_needed() -> impl ReplyText {
    line(|out| {
        let _ = out.write_str("FPGA slot A not loaded: switch the scope off and on");
    })
}

/// `FPGA?`, second line on a board whose ADC has a delay: the one in use, 0 to 7.
pub fn adc_delay(delay: u8) -> impl ReplyText {
    line(move |out| {
        let _ = out.write_str("FPGA ADC delay ");
        let _ = out.write_char(char::from(b'0' + delay));
    })
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use crate::reply::text;

    #[test]
    fn reg_text() {
        assert_eq!(text(reg(73, 65535)), "%REG 49 ffff\r\n");
        assert_eq!(text(reg(255, 0)), "%REG ff 0\r\n");
    }

    /// The chip's flash, and its RAM above a stack guard of 1 KB.
    fn mem(addr: u32, len: u32) -> std::string::String {
        text(memory(addr, len, [0x0800_0000..0x0808_0000, 0x2000_0400..0x2001_0000], |a| a as u8))
    }

    #[test]
    fn mem_gives_address_length_and_bytes_in_one_line_that_holds_the_longest_read() {
        assert_eq!(mem(0x0807_fffd, 3), "MEM 807fffd 3 fdfeff\r\n");
        let longest = mem(0x2000_ff70, MEM_MAX);
        assert!(longest.starts_with("MEM 2000ff70 90 7071") && longest.ends_with("feff\r\n"));
    }

    /// A byte outside the memories, or in the stack guard, would fault the running scope.
    #[test]
    fn mem_reads_nothing_outside_the_two_memories() {
        for (addr, len) in [
            (0x0800_0000, 0),
            (0x0800_0000, MEM_MAX + 1),
            (0x07ff_ffff, 2),
            (0x0807_ffff, 2),
            (0x0808_0000, 1),
            (0x2000_03ff, 2),
            (0x2000_ffff, 2),
            (0x2001_0000, 1),
            (u32::MAX, 2),
            (0x2000_0400, u32::MAX),
        ] {
            assert_eq!(mem(addr, len), "ERR MEM range\r\n", "{addr:x} {len:x}");
        }
    }
}
