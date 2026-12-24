//! The one JSON string writer of the host tool (`--rects`, `--read-bar`).

/// `s` as a JSON string literal: `"` and `\` escaped, control characters as `\u00xx`.
pub(crate) fn quote(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

#[cfg(test)]
mod tests {
    use super::quote;

    /// Quotes, backslashes and control characters never end the literal early.
    #[test]
    fn quote_escapes_what_would_end_the_literal() {
        assert_eq!(quote("a\"b\\c\n"), "\"a\\\"b\\\\c\\u000a\"");
    }
}
