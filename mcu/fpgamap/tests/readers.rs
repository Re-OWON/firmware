//! Consumer check: every FPGA read item - each R / E / Q row and each status / events bit of
//! `regs::READ_ITEMS` (generated from fpga/scope/regmap_v3 read_items) - has a non-test MCU
//! reader. Reader = a use of the generated constant (`regs::NAME`, `status::NAME`, `events::NAME`,
//! or the bare name in a file that imports from that module with `::{`; a row of the board
//! hds2102_ls also by `hds2102_ls::NAME`) in an MCU crate's src/
//! outside tests: files tests.rs / *_tests.rs and everything from a file's first `#[cfg(test)]` on
//! are skipped; comments and string literals do not count (`code_only`); mcu/host (host tools) is
//! not MCU code.
use std::fs;
use std::path::{Path, PathBuf};

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        if p.is_dir() {
            if !matches!(name.as_str(), "target" | "tests" | "testdata" | "examples" | "benches") {
                sources(&p, out);
            }
        } else if name.ends_with(".rs") && name != "tests.rs" && !name.ends_with("_tests.rs") {
            out.push(p);
        }
    }
}

fn word_at(text: &str, pat: &str) -> bool {
    let ident = |c: char| c.is_ascii_alphanumeric() || c == '_';
    text.match_indices(pat).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let after = text[i + pat.len()..].chars().next();
        !before.is_some_and(ident) && !after.is_some_and(ident)
    })
}

/// A row of a per-channel pair is also read through the generated pair array (`regs::EVENTS_CH`,
/// `regs::FIFO`).
fn pair_array(name: &str) -> Option<&str> {
    name.strip_suffix(['1', '2'])
        .filter(|n| n.ends_with("_CH"))
        .or_else(|| name.strip_suffix("_A").or(name.strip_suffix("_B")))
}

/// The event bits the product only clears (`regs::events::ALL`); a new bit needs a reader or a
/// place here.
const ONLY_CLEARED: [&str; 2] = ["RECORD_READY", "SPAN_SWAP"];

/// The rows the firmware does not use, each with its reader outside it. They are read with the
/// console's `REG?`; a new row needs a reader in the firmware or a place here.
const READ_BY_THE_HOST: [(&str, &str); 2] = [
    ("LANE_SNAP", "report of the installer: one word of all lanes"),
    ("LINK_RATE", "report of the installer: the word rate of the link"),
];

fn has_reader(text: &str, module: &str, name: &str) -> bool {
    let modules = if module.is_empty() { &["regs", "hds2102_ls"][..] } else { &[module] };
    let one = |name: &str| {
        modules.iter().any(|m| {
            word_at(text, &format!("{m}::{name}"))
                || (text.contains(&format!("{m}::{{")) && word_at(text, name))
        })
    };
    one(name) || pair_array(name).is_some_and(|array| module.is_empty() && one(array))
}

/// `text` with comments, string literals and char literals blanked (newlines kept), so a name only
/// mentioned in a doc line or a message is no reader.
fn code_only(text: &str) -> String {
    let c: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let at = |i: usize| c.get(i).copied().unwrap_or('\0');
    let blank = |ch: char| if ch == '\n' { '\n' } else { ' ' };
    let mut i = 0;
    while i < c.len() {
        let end = if at(i) == '/' && at(i + 1) == '/' {
            (i..c.len()).find(|&j| c[j] == '\n').unwrap_or(c.len())
        } else if at(i) == '/' && at(i + 1) == '*' {
            let (mut j, mut depth) = (i, 0);
            loop {
                match (at(j), at(j + 1)) {
                    ('/', '*') => (depth, j) = (depth + 1, j + 2),
                    ('*', '/') => (depth, j) = (depth - 1, j + 2),
                    _ => j += 1,
                }
                if depth == 0 || j >= c.len() {
                    break j.min(c.len());
                }
            }
        } else if at(i) == 'r' && matches!(at(i + 1), '"' | '#') && !ident_before(&c, i) {
            let hashes = c[i + 1..].iter().take_while(|&&h| h == '#').count();
            if at(i + 1 + hashes) != '"' {
                0
            } else {
                let close: Vec<char> = std::iter::once('"').chain(vec!['#'; hashes]).collect();
                let from = i + 2 + hashes;
                (from..c.len())
                    .find(|&j| c[j..].starts_with(&close))
                    .map_or(c.len(), |j| j + close.len())
            }
        } else if at(i) == '"' {
            let mut j = i + 1;
            while j < c.len() && c[j] != '"' {
                j += if c[j] == '\\' { 2 } else { 1 };
            }
            (j + 1).min(c.len())
        } else if at(i) == '\'' && (at(i + 1) == '\\' || at(i + 2) == '\'') {
            // a char literal ('x', '\n', '"'); a lifetime has no closing quote after a backslash
            // the next char is the escaped one ('\'' holds a quote)
            let mut j = if at(i + 1) == '\\' { i + 3 } else { i + 2 };
            while j < c.len() && c[j] != '\'' {
                j += 1;
            }
            (j + 1).min(c.len())
        } else {
            0
        };
        if end > i {
            out.extend(c[i..end].iter().map(|&ch| blank(ch)));
            i = end;
        } else {
            out.push(c[i]);
            i += 1;
        }
    }
    out
}

fn ident_before(c: &[char], i: usize) -> bool {
    i > 0 && (c[i - 1].is_ascii_alphanumeric() || c[i - 1] == '_')
}

#[test]
fn code_only_drops_comments_and_strings() {
    let src = "a(); // regs::X\n/* regs::Y /* nested */ regs::Z */ b();\n\
               let s = \"regs::S \\\" regs::Q\"; let c = '\"'; let r = r#\"regs::R\"#; \
               let q = '\\''; let b = '\\\\'; let n = '\\n'; regs::KEEP<'a>";
    let code = code_only(src);
    assert!(word_at(&code, "regs::KEEP") && word_at(&code, "a") && word_at(&code, "b"));
    for gone in ["regs::X", "regs::Y", "regs::Z", "regs::S", "regs::Q", "regs::R"] {
        assert!(!word_at(&code, gone), "{gone} survived: {code}");
    }
    assert_eq!(code.len(), src.len());
    assert!(!code.contains("';"), "the escaped quote ends the char literal early: {code}");
}

#[test]
fn every_read_item_has_a_reader() {
    let mcu = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    for e in fs::read_dir(mcu).unwrap() {
        let crate_dir = e.unwrap().path();
        let name = crate_dir.file_name().unwrap().to_string_lossy().to_string();
        // fpga-model is the host model of the FPGA: it writes the status and event bits
        if crate_dir.join("src").is_dir() && !matches!(name.as_str(), "host" | "fpga-model") {
            sources(&crate_dir.join("src"), &mut files);
        }
    }
    let texts: Vec<(PathBuf, String)> = files
        .into_iter()
        .map(|p| {
            let t = fs::read_to_string(&p).unwrap();
            let cut = t.find("#[cfg(test)]").unwrap_or(t.len());
            (p, code_only(&t[..cut]))
        })
        .collect();
    let mut unread = Vec::new();
    for &(module, name) in fpgamap::regs::READ_ITEMS {
        let read = texts.iter().any(|(_, t)| has_reader(t, module, name));
        let only_cleared = module == "events" && ONLY_CLEARED.contains(&name);
        let by_host = module.is_empty() && READ_BY_THE_HOST.iter().any(|(row, _)| *row == name);
        assert!(!(read && only_cleared), "{name} has a reader: not only cleared");
        assert!(!(read && by_host), "{name} has a reader in the firmware: not only the host's");
        if !read && !only_cleared && !by_host {
            unread.push(format!("{module}::{name}"));
        }
    }
    assert!(
        unread.is_empty(),
        "read items without a non-test MCU reader (read or remove them): {unread:?}"
    );
}
