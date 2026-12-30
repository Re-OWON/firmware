//! Vocabularies: the words of one text, one space between two of them. A list of `&str` costs a
//! pointer and a length for every word.

/// The first word of `list` and what follows its space.
const fn first(list: &str) -> (&str, &str) {
    let bytes = list.as_bytes();
    let mut end = 0;
    while end < bytes.len() && bytes[end] != b' ' {
        end += 1;
    }
    match (list.split_at_checked(end), list.split_at_checked(end + 1)) {
        (Some((word, _)), Some((_, rest))) => (word, rest),
        _ => (list, ""),
    }
}

/// Word `n` of `list`, counted from 0; past the end the last word.
pub(super) const fn word(list: &str, mut n: usize) -> &str {
    let (mut word, mut rest) = first(list);
    while n > 0 && !rest.is_empty() {
        (word, rest) = first(rest);
        n -= 1;
    }
    word
}

/// How many words `list` has.
pub(super) const fn count(list: &str) -> usize {
    let (mut n, mut rest) = (1, first(list).1);
    while !rest.is_empty() {
        rest = first(rest).1;
        n += 1;
    }
    n
}

/// The bytes of `joined`.
pub(super) const fn joined_len(words: &[&str]) -> usize {
    let (mut len, mut k) = (words.len() - 1, 0);
    while k < words.len() {
        len += words[k].len();
        k += 1;
    }
    len
}

/// `words` with a space between two of them (`word_list!`).
pub(super) const fn joined<const LEN: usize>(words: &[&str]) -> [u8; LEN] {
    let mut out = [b' '; LEN];
    let (mut at, mut k) = (0, 0);
    while k < words.len() {
        let (word, mut i) = (words[k].as_bytes(), 0);
        while i < word.len() {
            assert!(word[i] != b' ');
            out[at + i] = word[i];
            i += 1;
        }
        at += word.len() + 1;
        k += 1;
    }
    out
}

/// The vocabulary of a word table that exists only at compile time.
macro_rules! word_list {
    ($words:expr) => {{
        const WORDS: &[&str] = $words;
        const TEXT: [u8; $crate::scpi_tree::words::joined_len(WORDS)] =
            $crate::scpi_tree::words::joined(WORDS);
        match core::str::from_utf8(&TEXT) {
            Ok(text) => text,
            Err(_) => panic!(),
        }
    }};
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A wrong word here is a wrong reply to a query, or a setting taken for its neighbour.
    #[test]
    fn a_joined_table_gives_back_its_words() {
        const TABLE: [&str; 4] = ["AUTo", "1", "2.4KOHM", "X"];
        const LIST: &str = word_list!(&TABLE);
        assert_eq!(LIST, "AUTo 1 2.4KOHM X");
        assert_eq!(count(LIST), TABLE.len());
        for (n, w) in TABLE.iter().enumerate() {
            assert_eq!(word(LIST, n), *w);
        }
        assert_eq!(word(LIST, 9), "X", "past the end");
        assert_eq!((word("MANual", 0), count("MANual")), ("MANual", 1));
    }
}
