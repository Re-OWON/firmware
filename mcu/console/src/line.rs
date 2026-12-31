//! The reply line: its fixed buffer (`Line`), the values that write themselves into it
//! (`ReplyText`), the fixed texts (`FixedText`) and the answers of the parser (`Reply`).

use crate::VERSION;
use core::fmt::Write;

/// Reply line capacity incl. "\r\n", the one place that states it. The longest reply is `LOOP?`
/// with every field at its maximum (reply/loop_stat.rs `loop_status_record_and_worst_case`); a
/// larger `Line` pushes the stack frames of its users over the 1 KB frame gate of the build checks.
/// A longer reply is split into several queries.
pub const LINE_CAP: usize = 336;

/// Ends a reply cut at LINE_CAP: `~` glued to the last token (a cut number never parses) + the line
/// end, so the host never waits for a "\r\n" that did not fit (SCAL? idle with a long trace, 320 B
/// and no line end).
pub const CUT_TAIL: &[u8] = b"~\r\n";

/// One reply line (fixed capacity, no allocation). Content up to LINE_CAP; a write past it ends the
/// line with CUT_TAIL (over the last content bytes if needed) and every later write is refused. The
/// array is LINE_CAP bytes: its size is the stack frame of every function that holds a `Line`.
pub struct Line {
    /// Written up to `len` (no zero-fill: a reply line is built per command, its unwritten tail is
    /// never read).
    bytes: [core::mem::MaybeUninit<u8>; LINE_CAP],
    len: usize,
    cut: bool,
}

impl Line {
    pub fn new() -> Self {
        Line { bytes: [core::mem::MaybeUninit::uninit(); LINE_CAP], len: 0, cut: false }
    }
    /// Ends the line with CUT_TAIL (out of line: the hot write! sites stay small, fast-flash
    /// budget).
    #[cold]
    #[inline(never)]
    fn cut_here(&mut self) -> core::fmt::Result {
        let at = self.len.min(LINE_CAP - CUT_TAIL.len());
        self.write_at(at, CUT_TAIL);
        self.len = at + CUT_TAIL.len();
        self.cut = true;
        Err(core::fmt::Error)
    }
    /// True when a write did not fit (the line ends with CUT_TAIL).
    pub fn is_cut(&self) -> bool {
        self.cut
    }
    pub fn as_bytes(&self) -> &[u8] {
        // SAFETY: bytes[..len] were all written (`write_at` is the only writer, len never passes
        // its end).
        unsafe { core::slice::from_raw_parts(self.bytes.as_ptr().cast::<u8>(), self.len) }
    }
    /// Writes `s` at `at` (`at + s.len() <= LINE_CAP`, checked by the slice index).
    fn write_at(&mut self, at: usize, s: &[u8]) {
        for (d, &b) in self.bytes[at..at + s.len()].iter_mut().zip(s) {
            d.write(b);
        }
    }
    /// Writes the reply `r` at the end of the line.
    // Inlined: the code of a reply stays under its own `console::reply` name (cold: mcu/README.md,
    // flash placement).
    #[inline(always)]
    pub fn say(&mut self, r: impl ReplyText) {
        r.write(self);
    }
    /// Appends bytes (the `Write` rules: a write past LINE_CAP ends the line with CUT_TAIL, later
    /// writes refused).
    pub(crate) fn put(&mut self, s: &[u8]) -> core::fmt::Result {
        if self.cut {
            return Err(core::fmt::Error);
        }
        let room = LINE_CAP - self.len;
        if s.len() > room {
            return self.cut_here();
        }
        self.write_at(self.len, s);
        self.len += s.len();
        Ok(())
    }
}

impl Default for Line {
    fn default() -> Self {
        Self::new()
    }
}

impl Write for Line {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.put(s.as_bytes())
    }
}

/// The reply line `text` (the text, then "\r\n").
pub fn reply(text: &str) -> FixedText<'_> {
    reply_lit(text.as_bytes())
}

/// `reply` for a `lit!` byte literal.
pub fn reply_lit(text: &[u8]) -> FixedText<'_> {
    FixedText(text)
}

/// A reply not written yet: the values it prints, no text. A reply builder returns one, only the
/// owner of the `Line` writes it (`Line::say`), so no line is passed or copied by value.
pub trait ReplyText {
    fn write(self, out: &mut Line);
}

impl<F: FnOnce(&mut Line)> ReplyText for F {
    #[inline(always)]
    fn write(self, out: &mut Line) {
        self(out);
    }
}

/// The reply of a fixed text: the text, then "\r\n".
#[derive(Clone, Copy)]
pub struct FixedText<'a>(&'a [u8]);

impl ReplyText for FixedText<'_> {
    fn write(self, out: &mut Line) {
        let _ = out.put(self.0).and_then(|()| out.put(lit!(b"\r\n")));
    }
}

/// The reply of a line the parser answers itself.
#[derive(Clone, Copy)]
pub enum Reply {
    /// `ERR `, this text, then "\r\n".
    Err(&'static [u8]),
    /// `ID?`
    Id,
}

impl ReplyText for Reply {
    fn write(self, out: &mut Line) {
        let (head, text) = match self {
            Reply::Err(text) => (lit!(b"ERR "), text),
            Reply::Id => (lit!(b"ID Re:OWON "), VERSION.as_bytes()),
        };
        let _ = out.put(head);
        out.say(FixedText(text));
    }
}

#[cfg(test)]
impl Reply {
    /// The bytes sent.
    pub(crate) fn as_bytes(&self) -> crate::reply::std::vec::Vec<u8> {
        let mut l = Line::new();
        l.say(*self);
        l.as_bytes().to_vec()
    }
}
