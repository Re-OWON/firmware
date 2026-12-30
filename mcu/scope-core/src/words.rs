//! `Words`: the option words of a menu item as one text, each word behind a byte with its length.
//! A list of `&str` costs a pointer and a length for every word.

/// A word list made by `words!`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Words(&'static str);

impl Words {
    /// The list of the bytes `packed` made.
    pub const fn of(packed: &'static [u8]) -> Words {
        match core::str::from_utf8(packed) {
            Ok(text) => Words(text),
            Err(_) => panic!("a word list is UTF-8"),
        }
    }

    /// The first word and the words behind it; `None` = the list has no word.
    const fn first(self) -> Option<(&'static str, Words)> {
        let [len, ..] = *self.0.as_bytes() else { return None };
        let Some((_, words)) = self.0.split_at_checked(1) else { return None };
        match words.split_at_checked(len as usize) {
            Some((word, rest)) => Some((word, Words(rest))),
            None => None,
        }
    }

    /// Word `n`, counted from 0; past the end the last word.
    pub const fn get(self, mut n: usize) -> &'static str {
        let (mut word, mut rest) = ("", self);
        while let Some((next, behind)) = rest.first() {
            (word, rest) = (next, behind);
            if n == 0 {
                break;
            }
            n -= 1;
        }
        word
    }

    /// How many words the list has.
    pub const fn count(self) -> usize {
        let (mut n, mut rest) = (0, self);
        while let Some((_, behind)) = rest.first() {
            rest = behind;
            n += 1;
        }
        n
    }

    /// The words in order.
    pub fn iter(self) -> impl Iterator<Item = &'static str> {
        let mut rest = self;
        core::iter::from_fn(move || {
            let (word, behind) = rest.first()?;
            rest = behind;
            Some(word)
        })
    }
}

impl core::fmt::Debug for Words {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

/// The bytes of `packed`.
pub const fn packed_len(words: &[&str]) -> usize {
    let (mut len, mut k) = (words.len(), 0);
    while k < words.len() {
        len += words[k].len();
        k += 1;
    }
    len
}

/// Each word of `words` behind its length (`words!`).
pub const fn packed<const LEN: usize>(words: &[&str]) -> [u8; LEN] {
    let mut out = [0; LEN];
    let (mut at, mut k) = (0, 0);
    while k < words.len() {
        let (word, mut i) = (words[k].as_bytes(), 0);
        // a length of 128 or more is no character of its own in UTF-8
        assert!(word.len() < 128);
        out[at] = word.len() as u8;
        while i < word.len() {
            out[at + 1 + i] = word[i];
            i += 1;
        }
        at += 1 + word.len();
        k += 1;
    }
    out
}

/// The `Words` of a list of texts; the list itself exists only at compile time.
#[macro_export]
macro_rules! words {
    ($words:expr) => {{
        const WORDS: &[&str] = $words;
        const PACKED: [u8; $crate::words::packed_len(WORDS)] = $crate::words::packed(WORDS);
        const { $crate::words::Words::of(&PACKED) }
    }};
}

#[cfg(test)]
mod tests {
    /// A wrong word here is a menu item that shows its neighbour's option.
    #[test]
    fn a_packed_list_gives_back_its_words() {
        const LIST: [&str; 4] = ["Off", "Flat top", "500μs", "1"];
        let words = words!(&LIST);
        assert_eq!(words.count(), LIST.len());
        assert!(words.iter().eq(LIST));
        for (n, word) in LIST.into_iter().enumerate() {
            assert_eq!(words.get(n), word);
        }
        assert_eq!(words.get(9), "1", "past the end");
        assert_eq!((words!(&[]).count(), words!(&[]).get(0)), (0, ""));
    }
}
