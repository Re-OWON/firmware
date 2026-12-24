//! The field table of a raw record of numbered words (`SETUP2?`, `SETUP3?`). `record_fields!` names
//! each word once, in wire order; the reply is written (`record`) and read back by the host tool
//! (`of_record`) from it, so a new value is one row.
//!
//! Record: `<text fields> <has> <words>`. `has` holds one bit per `Option` in table order, an outer
//! one before those inside it; an absent value has words 0 and empty texts. The `put` functions are
//! `inline(always)`: positions fold to constants only then, else the reply costs flash.
use super::raw;
use crate::ReplyText;
use fpgamap::refwave::Info;
use ui::refs::Missing;

/// A value of the table: what it takes in the record, and both directions.
pub trait Fields<'a>: Sized {
    const WORDS: usize;
    /// Bits of `has`.
    const BITS: u32 = 0;
    const TEXTS: usize = 0;
    fn put(&self, p: &mut Put<'_, 'a>);
    fn take(t: &mut Take<'_, 'a>) -> Result<Self, BadWord>;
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

impl Take<'_, '_> {
    fn word(&mut self) -> u32 {
        let v = self.words[self.at.word]; // in range: `of_record` checks the count
        self.at.word += 1;
        v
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
    ($($t:ty as $bits:ty),*) => {$(
        impl<'a> Fields<'a> for $t {
            const WORDS: usize = 1;
            #[inline(always)]
            fn put(&self, p: &mut Put<'_, 'a>) {
                p.word(*self as $bits as u32);
            }
            fn take(t: &mut Take<'_, 'a>) -> Result<Self, BadWord> {
                let value = t.word();
                <$t>::try_from(value as $bits).map_err(|_| BadWord { field: "", value })
            }
        }
    )*};
}
word_fields!(u8 as u32, u16 as u32, i16 as i32, usize as u32);

impl<'a> Fields<'a> for u32 {
    const WORDS: usize = 1;
    #[inline(always)]
    fn put(&self, p: &mut Put<'_, 'a>) {
        p.word(*self);
    }
    fn take(t: &mut Take<'_, 'a>) -> Result<Self, BadWord> {
        Ok(t.word())
    }
}

impl<'a> Fields<'a> for bool {
    const WORDS: usize = 1;
    #[inline(always)]
    fn put(&self, p: &mut Put<'_, 'a>) {
        p.word(u32::from(*self));
    }
    fn take(t: &mut Take<'_, 'a>) -> Result<Self, BadWord> {
        match t.word() {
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
    fn take(t: &mut Take<'_, 'a>) -> Result<Self, BadWord> {
        let lo = t.word();
        Ok(u64::from(lo) | u64::from(t.word()) << 32)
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
    fn take(t: &mut Take<'_, 'a>) -> Result<Self, BadWord> {
        let s = t.texts[t.at.text]; // in range: `of_record` checks the count
        t.at.text += 1;
        Ok(s)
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
    fn take(t: &mut Take<'_, 'a>) -> Result<Self, BadWord> {
        let there = t.has >> t.at.bit & 1 != 0;
        t.at.bit += 1;
        if there {
            T::take(t).map(Some)
        } else {
            t.at.skip::<T>();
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
    fn take(t: &mut Take<'_, 'a>) -> Result<Self, BadWord> {
        Ok((A::take(t)?, B::take(t)?))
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
    fn take(t: &mut Take<'_, 'a>) -> Result<Self, BadWord> {
        let mut all = [T::default(); N];
        for v in &mut all {
            *v = T::take(t)?;
        }
        Ok(all)
    }
}

/// A shown REF slot is one word: source | range << 8 | tb << 16 | probe << 24.
impl<'a> Fields<'a> for Info {
    const WORDS: usize = 1;
    #[inline(always)]
    fn put(&self, p: &mut Put<'_, 'a>) {
        p.word(u32::from_le_bytes([self.source, self.range, self.tb, self.probe]));
    }
    fn take(t: &mut Take<'_, 'a>) -> Result<Self, BadWord> {
        let [source, range, tb, probe] = t.word().to_le_bytes();
        Ok(Info { source, range, tb, probe })
    }
}

/// `Missing` by its word (= the variant's position); its `Debug` name is the word of the text form.
pub const MISSING: [Missing; 10] = [
    Missing::Empty,
    Missing::NoDrive,
    Missing::UsbBusy,
    Missing::ReadError,
    Missing::NoLayer,
    Missing::OtherFormat,
    Missing::Lost,
    Missing::DriveError,
    Missing::DriveFull,
    Missing::BadFile,
];

impl<'a> Fields<'a> for Missing {
    const WORDS: usize = 1;
    #[inline(always)]
    fn put(&self, p: &mut Put<'_, 'a>) {
        p.word(*self as u32);
    }
    fn take(t: &mut Take<'_, 'a>) -> Result<Self, BadWord> {
        let value = t.word();
        MISSING.get(value as usize).copied().ok_or(BadWord { field: "miss reason", value })
    }
}

/// A struct whose rows are the words in wire order; `impl <type> { .. }` = the rows of a struct
/// another crate owns.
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
    (impl $n:ty { $($f:ident: $t:ty,)* }) => {
        impl<'a> $crate::reply::fields::Fields<'a> for $n {
            const WORDS: usize = 0 $(+ <$t as $crate::reply::fields::Fields<'a>>::WORDS)*;
            const BITS: u32 = 0 $(+ <$t as $crate::reply::fields::Fields<'a>>::BITS)*;
            const TEXTS: usize = 0 $(+ <$t as $crate::reply::fields::Fields<'a>>::TEXTS)*;
            #[inline(always)]
            fn put(&self, p: &mut $crate::reply::fields::Put<'_, 'a>) {
                $(self.$f.put(p);)*
            }
            fn take(
                t: &mut $crate::reply::fields::Take<'_, 'a>,
            ) -> Result<Self, $crate::reply::fields::BadWord> {
                $(let $f = <$t as $crate::reply::fields::Fields<'a>>::take(t)
                    .map_err(|e| e.in_row(stringify!($f)))?;)*
                Ok(Self { $($f,)* })
            }
        }
    };
}
pub(super) use record_fields;
