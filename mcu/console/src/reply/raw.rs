//! Raw hex records: a reply whose text costs flash in the fw (many `write!` arguments and format
//! pieces) is sent as one line `%<TAG> <tok> <tok> ...` of plain values instead. The tokens, the
//! rule for a value that is not there and the host decoder: mcu/console/README.md "Reply lines".
//! The fields of a tag are in the doc of the function that writes it.
use super::line;
use crate::{Line, ReplyText};
use fpgamap::glass::Mismatch;

/// The first byte of every raw record line (no text reply starts with it).
pub const MARK: &[u8] = b"%";

/// Appends ` ` + `w` as signed hex (module doc). Out of line: every record field goes through this
/// one copy.
#[inline(never)]
fn put_word(out: &mut Line, w: u32) {
    let mut buf = [0u8; 10];
    let mut i = buf.len();
    let neg = (w as i32) < 0;
    let mut v = if neg { (w as i32).unsigned_abs() } else { w };
    loop {
        i -= 1;
        buf[i] = b"0123456789abcdef"[(v & 15) as usize];
        v >>= 4;
        if v == 0 {
            break;
        }
    }
    if neg {
        i -= 1;
        buf[i] = b'-';
    }
    i -= 1;
    buf[i] = b' ';
    let _ = out.put(&buf[i..]);
}

/// One word token of a record: a flag as 0 / 1, an unsigned value as it is, a signed one with its
/// sign kept (`-5` is sent as `-5`).
#[derive(Clone, Copy)]
pub struct Word(pub(super) u32);

macro_rules! word_from {
    ($($t:ty as $wide:ty),*) => {$(
        impl From<$t> for Word {
            #[inline(always)]
            fn from(v: $t) -> Word {
                Word(<$wide>::from(v) as u32)
            }
        }
    )*};
}
word_from!(bool as u32, u8 as u32, u16 as u32, u32 as u32, i8 as i32, i16 as i32, i32 as i32);

/// The words of the values `words![a, b, ..]` in wire order, each of a type with a `Word` form: the
/// list for `Rec::ws` and `put_words` (one call for all; a `Rec::w` each costs more flash).
macro_rules! words {
    ($($v:expr),* $(,)?) => {
        [$($crate::reply::raw::Word::from($v).0),*]
    };
}
pub(crate) use words;

/// The record being written (`rec`).
pub struct Rec<'a>(&'a mut Line);

impl Rec<'_> {
    /// One word token.
    #[inline(always)]
    pub fn w(&mut self, v: impl Into<Word>) {
        put_word(self.0, v.into().0);
    }
    /// A 64-bit value as two word tokens: the low word, then the high word.
    pub fn w64(&mut self, v: u64) {
        put_word(self.0, v as u32);
        put_word(self.0, (v >> 32) as u32);
    }
    /// One word token per value.
    pub fn ws(&mut self, v: &[u32]) {
        for &x in v {
            put_word(self.0, x);
        }
    }
    /// A first-mismatch field (x, y, got, expected) in its fixed place: `1` + the four words; no
    /// mismatch = five zeros.
    pub fn first4(&mut self, f: Option<Mismatch>) {
        let m = f.unwrap_or_default();
        self.ws(&words![f.is_some(), m.x, m.y, m.got, m.expected,]);
    }
    /// A string token: ` ` + `s`. `s` holds no space or control byte (a space would split the token
    /// for the host decoder); every caller passes a name of our own, so only a debug build checks
    /// it.
    pub fn tok(&mut self, s: &str) {
        debug_assert!(s.bytes().all(|b| b > b' ' && b != 0x7f), "record token {s:?}");
        let _ = self.0.put(b" ");
        let _ = self.0.put(s.as_bytes());
    }
    /// A text field (spaces allowed): its byte length as a word token, then ` ` + the bytes, a
    /// control byte (< 0x20, 0x7f) sent as `?` so the record stays one line.
    pub fn text(&mut self, s: &str) {
        put_word(self.0, s.len() as u32);
        let _ = self.0.put(b" ");
        for &b in s.as_bytes() {
            let _ = self.0.put(&[if b < 0x20 || b == 0x7f { b'?' } else { b }]);
        }
    }
}

/// A `Rec` writing into `out` (host tests of a token writer).
#[cfg(test)]
pub fn rec_of<'a>(out: &'a mut Line) -> Rec<'a> {
    Rec(out)
}

/// Writes `%<tag>`. Out of line: every record starts with this one call.
#[inline(never)]
fn start<'a>(out: &'a mut Line, tag: &str) -> Rec<'a> {
    let _ = out.put(MARK);
    let _ = out.put(tag.as_bytes());
    Rec(out)
}

/// The record `%<tag>` with the tokens `f` writes, ended with the line end.
pub fn rec<'a>(tag: &'a str, f: impl FnOnce(&mut Rec) + 'a) -> impl ReplyText + 'a {
    line(move |out| {
        f(&mut start(out, tag));
    })
}

/// Writes the record `%<tag>` of the word tokens `v`.
pub(crate) fn put_words(out: &mut Line, tag: &str, v: &[u32]) {
    out.say(rec(tag, |r| r.ws(v)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reply::text;

    fn words<'a>(tag: &'a str, v: &'a [u32]) -> impl ReplyText + 'a {
        rec(tag, move |r| r.ws(v))
    }

    #[test]
    fn word_tokens() {
        assert_eq!(
            text(words("T", &[0, 1, 0xabc, 0x7fff_ffff, 0x8000_0000, u32::MAX, (-5i32) as u32])),
            "%T 0 1 abc 7fffffff -80000000 -1 -5\r\n"
        );
        assert_eq!(
            text(rec("N", |r| {
                r.text("a b");
                r.tok("x");
                r.text("");
                r.w(2);
            })),
            "%N 3 a b x 0  2\r\n"
        );
        assert_eq!(text(rec("C", |r| r.text("a\r\nb\t\x7f"))), "%C 6 a??b??\r\n");
        assert_eq!(text(words("E", &[])), "%E\r\n");
    }
}
