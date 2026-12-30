//! The field table of a raw record of numbered words (`SETUP2?`, `SETUP3?`). `record_fields!` names
//! each word once, in wire order; the reply is written (`record`) and read back by the host tool
//! (`of_record`) from it, so a new value is one row. A row's keys name it in the text form of saved
//! logs, which the host tool reads by the same rows (`Rows`, its own `Source`).
//!
//! Record: `<text fields> <has> <words>`. `has` holds one bit per `Option` in table order, an outer
//! one before those inside it; an absent value has words 0 and empty texts. The `put` functions are
//! `inline(always)`: positions fold to constants only then, else the reply costs flash.
use super::raw;
use crate::ReplyText;
use scope_core::fft::{Peak, RunPeak};
use scope_core::hold::MaskCounts;
use scope_core::ref_shown::{Missing, ShownRef};
use scope_core::refwave::{HzPerDiv, Info};
use scope_core::timebase::Tb;

/// A value of the table: what it takes in the record, and both directions.
pub trait Fields<'a>: Sized {
    const WORDS: usize;
    /// Bits of `has`.
    const BITS: u32 = 0;
    const TEXTS: usize = 0;
    fn put(&self, p: &mut Put<'_, 'a>);
    fn take<S: Source<'a>>(s: &mut S) -> Result<Self, BadWord>;
}

/// What the values of a table are read from. The methods beyond the first three are the values the
/// text form writes in another way than as one word.
pub trait Source<'a> {
    fn word(&mut self) -> Result<u32, BadWord>;
    /// The next text field.
    fn text(&mut self) -> Result<&'a str, BadWord>;
    /// Whether the `Option` that comes next has a value.
    fn present(&mut self) -> bool;
    /// Passes the place of an absent `T`.
    fn skip<T: Fields<'a>>(&mut self);
    fn signed(&mut self) -> Result<i32, BadWord> {
        self.word().map(|w| w as i32)
    }
    /// The low word, then the high word.
    fn long(&mut self) -> Result<u64, BadWord> {
        Ok(u64::from(self.word()?) | u64::from(self.word()?) << 32)
    }
    /// Four bytes, the first in the low bits of one word.
    fn bytes(&mut self) -> Result<[u8; 4], BadWord> {
        self.word().map(u32::to_le_bytes)
    }
    fn missing(&mut self) -> Result<Missing, BadWord> {
        let value = self.word()?;
        MISSING.get(value as usize).copied().ok_or(BadWord { field: "miss reason", value })
    }
}

/// A table whose rows have keys: the text form is `<key> <value>` per row.
pub trait Rows<'a>: Fields<'a> {
    /// The keys in table order; one that ends in `+` is not written: its value follows the value of
    /// the key before the `+`.
    const KEYS: &'static [&'static str];
    /// Reads the value of `key` into its row; `None` = no key of the table.
    fn take_row<S: Source<'a>>(&mut self, key: &str, s: &mut S) -> Option<Result<(), BadWord>>;
}

/// The record being filled; everything starts absent (0, empty).
pub struct Put<'b, 'a> {
    has: u32,
    words: &'b mut [u32],
    texts: &'b mut [&'a str],
    at: At,
}

/// The record being read.
pub struct Take<'b, 'a> {
    has: u32,
    words: &'b [u32],
    texts: &'b [&'a str],
    at: At,
}

/// The next word, `has` bit and text field.
#[derive(Default)]
struct At {
    word: usize,
    bit: u32,
    text: usize,
}

impl At {
    fn skip<'a, T: Fields<'a>>(&mut self) {
        self.word += T::WORDS;
        self.bit += T::BITS;
        self.text += T::TEXTS;
    }
}

/// A word outside the range of its field.
#[derive(Debug, PartialEq, Eq)]
pub struct BadWord {
    /// Name of the table row (empty until the row adds it).
    pub field: &'static str,
    pub value: u32,
}

impl BadWord {
    /// The innermost row that names it stays.
    pub(super) fn in_row(self, row: &'static str) -> BadWord {
        if self.field.is_empty() { BadWord { field: row, ..self } } else { self }
    }
}

impl Put<'_, '_> {
    #[inline(always)]
    fn word(&mut self, v: u32) {
        self.words[self.at.word] = v; // in range: `record` sizes the buffer by `WORDS`
        self.at.word += 1;
    }
}

impl<'a> Source<'a> for Take<'_, 'a> {
    fn word(&mut self) -> Result<u32, BadWord> {
        let v = self.words[self.at.word]; // in range: `of_record` checks the count
        self.at.word += 1;
        Ok(v)
    }
    fn text(&mut self) -> Result<&'a str, BadWord> {
        let s = self.texts[self.at.text]; // in range: `of_record` checks the count
        self.at.text += 1;
        Ok(s)
    }
    fn present(&mut self) -> bool {
        self.at.bit += 1;
        self.has >> (self.at.bit - 1) & 1 != 0
    }
    fn skip<T: Fields<'a>>(&mut self) {
        self.at.skip::<T>();
    }
}

/// The record `%<tag>` of `f`; `W` = `F::WORDS`, `T` = `F::TEXTS`.
pub(super) fn record<'a, F: Fields<'a>, const W: usize, const T: usize>(
    tag: &'a str,
    f: &'a F,
) -> impl ReplyText + 'a {
    const { assert!(W == F::WORDS && T == F::TEXTS && F::BITS <= 32) }
    raw::rec(tag, move |r| {
        let (mut words, mut texts) = ([0; W], [""; T]);
        let mut p = Put { has: 0, words: &mut words, texts: &mut texts, at: At::default() };
        f.put(&mut p);
        let has = p.has;
        for t in &texts {
            r.text(t);
        }
        r.w(has);
        r.ws(&words);
    })
}

/// The value of a record's text fields, `has` and words; `None` = not the count the table has.
pub fn of_record<'a, F: Fields<'a>>(
    texts: &[&'a str],
    has: u32,
    words: &[u32],
) -> Option<Result<F, BadWord>> {
    (words.len() == F::WORDS && texts.len() == F::TEXTS)
        .then(|| F::take(&mut Take { has, words, texts, at: At::default() }))
}

/// Integers of one word: `$bits` = the 32-bit type the word is sent as.
macro_rules! word_fields {
    ($($t:ty as $bits:ty => $read:ident),*) => {$(
        impl<'a> Fields<'a> for $t {
            const WORDS: usize = 1;
            #[inline(always)]
            fn put(&self, p: &mut Put<'_, 'a>) {
                p.word(*self as $bits as u32);
            }
            fn take<S: Source<'a>>(s: &mut S) -> Result<Self, BadWord> {
                let v = s.$read()?;
                <$t>::try_from(v).map_err(|_| BadWord { field: "", value: v as u32 })
            }
        }
    )*};
}
word_fields!(u8 as u32 => word, u16 as u32 => word, i16 as i32 => signed, usize as u32 => word);

impl<'a> Fields<'a> for u32 {
    const WORDS: usize = 1;
    #[inline(always)]
    fn put(&self, p: &mut Put<'_, 'a>) {
        p.word(*self);
    }
    fn take<S: Source<'a>>(s: &mut S) -> Result<Self, BadWord> {
        s.word()
    }
}

impl<'a> Fields<'a> for bool {
    const WORDS: usize = 1;
    #[inline(always)]
    fn put(&self, p: &mut Put<'_, 'a>) {
        p.word(u32::from(*self));
    }
    fn take<S: Source<'a>>(s: &mut S) -> Result<Self, BadWord> {
        match s.word()? {
            0 => Ok(false),
            1 => Ok(true),
            value => Err(BadWord { field: "", value }),
        }
    }
}

/// The low word, then the high word.
impl<'a> Fields<'a> for u64 {
    const WORDS: usize = 2;
    #[inline(always)]
    fn put(&self, p: &mut Put<'_, 'a>) {
        p.word(*self as u32);
        p.word((*self >> 32) as u32);
    }
    fn take<S: Source<'a>>(s: &mut S) -> Result<Self, BadWord> {
        s.long()
    }
}

/// A text field: no word, sent before `has`.
impl<'a> Fields<'a> for &'a str {
    const WORDS: usize = 0;
    const TEXTS: usize = 1;
    #[inline(always)]
    fn put(&self, p: &mut Put<'_, 'a>) {
        p.texts[p.at.text] = self; // in range: `record` sizes the buffer by `TEXTS`
        p.at.text += 1;
    }
    fn take<S: Source<'a>>(s: &mut S) -> Result<Self, BadWord> {
        s.text()
    }
}

impl<'a, T: Fields<'a>> Fields<'a> for Option<T> {
    const WORDS: usize = T::WORDS;
    const BITS: u32 = 1 + T::BITS;
    const TEXTS: usize = T::TEXTS;
    #[inline(always)]
    fn put(&self, p: &mut Put<'_, 'a>) {
        let bit = p.at.bit;
        p.at.bit += 1;
        match self {
            Some(v) => {
                p.has |= 1 << bit;
                v.put(p);
            }
            None => p.at.skip::<T>(),
        }
    }
    fn take<S: Source<'a>>(s: &mut S) -> Result<Self, BadWord> {
        if s.present() {
            T::take(s).map(Some)
        } else {
            s.skip::<T>();
            Ok(None)
        }
    }
}

impl<'a, A: Fields<'a>, B: Fields<'a>> Fields<'a> for (A, B) {
    const WORDS: usize = A::WORDS + B::WORDS;
    const BITS: u32 = A::BITS + B::BITS;
    const TEXTS: usize = A::TEXTS + B::TEXTS;
    #[inline(always)]
    fn put(&self, p: &mut Put<'_, 'a>) {
        self.0.put(p);
        self.1.put(p);
    }
    fn take<S: Source<'a>>(s: &mut S) -> Result<Self, BadWord> {
        Ok((A::take(s)?, B::take(s)?))
    }
}

/// The mask counts: failed, then tested.
impl<'a> Fields<'a> for MaskCounts {
    const WORDS: usize = <(u32, u32)>::WORDS;
    const BITS: u32 = <(u32, u32)>::BITS;
    #[inline(always)]
    fn put(&self, p: &mut Put<'_, 'a>) {
        (self.failed, self.tested).put(p);
    }
    fn take<S: Source<'a>>(s: &mut S) -> Result<Self, BadWord> {
        <(u32, u32)>::take(s).map(|(failed, tested)| MaskCounts { tested, failed })
    }
}

/// A spectrum peak: the bin with the offset of the tone (`Peak::fine`) in bits 16 to 23, then the
/// dBFS code. A saved log without an offset reads as one of 0.
impl<'a> Fields<'a> for Peak {
    const WORDS: usize = <(u32, i16)>::WORDS;
    const BITS: u32 = <(u32, i16)>::BITS;
    #[inline(always)]
    fn put(&self, p: &mut Put<'_, 'a>) {
        (u32::from(self.bin) | u32::from(self.fine as u8) << 16, self.code).put(p);
    }
    fn take<S: Source<'a>>(s: &mut S) -> Result<Self, BadWord> {
        let (value, code) = <(u32, i16)>::take(s)?;
        if value >> 24 != 0 {
            return Err(BadWord { field: "", value });
        }
        Ok(Peak { bin: value as u16, code, fine: (value >> 16) as u8 as i8 })
    }
}

/// The last run's peak, then whether the run is of the shown view.
impl<'a> Fields<'a> for RunPeak {
    const WORDS: usize = <(Peak, bool)>::WORDS;
    const BITS: u32 = <(Peak, bool)>::BITS;
    #[inline(always)]
    fn put(&self, p: &mut Put<'_, 'a>) {
        (self.peak, self.of_view).put(p);
    }
    fn take<S: Source<'a>>(s: &mut S) -> Result<Self, BadWord> {
        <(Peak, bool)>::take(s).map(|(peak, of_view)| RunPeak { peak, of_view })
    }
}

impl<'a, T: Fields<'a> + Copy + Default, const N: usize> Fields<'a> for [T; N] {
    const WORDS: usize = N * T::WORDS;
    const BITS: u32 = N as u32 * T::BITS;
    const TEXTS: usize = N * T::TEXTS;
    #[inline(always)]
    fn put(&self, p: &mut Put<'_, 'a>) {
        for v in self {
            v.put(p);
        }
    }
    fn take<S: Source<'a>>(s: &mut S) -> Result<Self, BadWord> {
        let mut all = [T::default(); N];
        for v in &mut all {
            *v = T::take(s)?;
        }
        Ok(all)
    }
}

/// A shown REF slot is one word. A time trace: source, range, time base, probe. A spectrum: 2
/// (drawn) or 3 (not drawn), then its Hz per division: exp, digits.
#[inline(always)]
pub fn ref_bytes(shown: ShownRef) -> [u8; 4] {
    match shown {
        ShownRef::Trace(i) => [i.source, i.range, i.tb as u8, i.probe],
        ShownRef::Spectrum(hz) => [2, hz.exp as u8, hz.digits[0], hz.digits[1]],
        ShownRef::HiddenSpectrum(hz) => [3, hz.exp as u8, hz.digits[0], hz.digits[1]],
    }
}

impl<'a> Fields<'a> for ShownRef {
    const WORDS: usize = 1;
    #[inline(always)]
    fn put(&self, p: &mut Put<'_, 'a>) {
        p.word(u32::from_le_bytes(ref_bytes(*self)));
    }
    fn take<S: Source<'a>>(s: &mut S) -> Result<Self, BadWord> {
        let [source, range, tb, probe] = s.bytes()?;
        let hz = HzPerDiv { digits: [tb, probe], exp: range as i8 };
        match source {
            2 => return Ok(ShownRef::Spectrum(hz)),
            3 => return Ok(ShownRef::HiddenSpectrum(hz)),
            _ => {}
        }
        let tb = Tb::from_index(tb.into())
            .ok_or(BadWord { field: "time base", value: u32::from(tb) })?;
        Ok(ShownRef::Trace(Info { source, range, tb, probe }))
    }
}

/// `Missing` by its word (= the variant's position); its name is the word of the text form.
pub const MISSING: [Missing; 10] = Missing::ALL;

impl<'a> Fields<'a> for Missing {
    const WORDS: usize = 1;
    #[inline(always)]
    fn put(&self, p: &mut Put<'_, 'a>) {
        p.word(*self as u32);
    }
    fn take<S: Source<'a>>(s: &mut S) -> Result<Self, BadWord> {
        s.missing()
    }
}

/// A struct whose rows are the words in wire order; `impl <type> { .. }` = the rows of a struct
/// another crate owns; `=> "<key>"` on every row = a table with a text form, a key per element of
/// an array row.
macro_rules! record_fields {
    ($(#[$m:meta])* pub struct $n:ident $(<$l:lifetime>)? {
        $($(#[$fm:meta])* pub $f:ident: $t:ty,)*
    }) => {
        $(#[$m])*
        pub struct $n $(<$l>)? {
            $($(#[$fm])* pub $f: $t,)*
        }
        record_fields!(impl $n $(<$l>)? { $($f: $t,)* });
    };
    ($(#[$m:meta])* pub struct $n:ident $(<$l:lifetime>)? {
        $($(#[$fm:meta])* pub $f:ident: $t:ty => $($k:literal)+,)*
    }) => {
        record_fields! {
            $(#[$m])*
            pub struct $n $(<$l>)? {
                $($(#[$fm])* pub $f: $t,)*
            }
        }
        impl<'a> $crate::reply::fields::Rows<'a> for $n $(<$l>)? {
            const KEYS: &'static [&'static str] = &[$($($k,)+)*];
            fn take_row<S: $crate::reply::fields::Source<'a>>(
                &mut self,
                key: &str,
                s: &mut S,
            ) -> Option<Result<(), $crate::reply::fields::BadWord>> {
                $(record_fields!(row self.$f, key, s, $($k)+);)*
                None
            }
        }
    };
    (row $row:expr, $key:ident, $s:ident, $k:literal) => {
        if $key == $k {
            return Some($crate::reply::fields::Fields::take($s).map(|v| $row = v));
        }
    };
    (row $row:expr, $key:ident, $s:ident, $($k:literal)+) => {
        if let Some(i) = [$($k),+].iter().position(|k| *k == $key) {
            return Some($crate::reply::fields::Fields::take($s).map(|v| $row[i] = v));
        }
    };
    (impl $n:ty { $($f:ident: $t:ty,)* }) => {
        impl<'a> $crate::reply::fields::Fields<'a> for $n {
            const WORDS: usize = 0 $(+ <$t as $crate::reply::fields::Fields<'a>>::WORDS)*;
            const BITS: u32 = 0 $(+ <$t as $crate::reply::fields::Fields<'a>>::BITS)*;
            const TEXTS: usize = 0 $(+ <$t as $crate::reply::fields::Fields<'a>>::TEXTS)*;
            #[inline(always)]
            fn put(&self, p: &mut $crate::reply::fields::Put<'_, 'a>) {
                $(self.$f.put(p);)*
            }
            fn take<S: $crate::reply::fields::Source<'a>>(
                s: &mut S,
            ) -> Result<Self, $crate::reply::fields::BadWord> {
                $(let $f = <$t as $crate::reply::fields::Fields<'a>>::take(s)
                    .map_err(|e| e.in_row(stringify!($f)))?;)*
                Ok(Self { $($f,)* })
            }
        }
    };
}
pub(super) use record_fields;
