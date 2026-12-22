//! Consumer check: every FPGA read item - each R / E / Q row and each status / events bit of
//! `regs::READ_ITEMS` (generated from fpga/hds307s/regmap_v3.py read_items) - has a non-test MCU reader, or a mark in
//! regmap_v3 (HOST_ONLY: host tools only; NO_READER: removal pending). A marked item that has an MCU reader fails too
//! (stale mark). Reader = a use of the generated constant (`regs::NAME`, `addr::NAME`, `status::NAME`, `events::NAME`, or the bare
//! name in a file that imports from that module with `::{`) in an MCU crate's src/ outside tests: files tests.rs /
//! *_tests.rs and everything from a file's first `#[cfg(test)]` on are skipped; mcu/host (host tools) is not MCU code.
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

/// A row of a per-channel pair is also read through the generated pair array (`regs::EVENTS_CH`, `regs::FIFO`).
fn pair_array(name: &str) -> Option<&str> {
    name.strip_suffix(['1', '2']).filter(|n| n.ends_with("_CH")).or_else(|| name.strip_suffix("_A").or(name.strip_suffix("_B")))
}

fn has_reader(text: &str, module: &str, name: &str) -> bool {
    let m = if module.is_empty() { "regs" } else { module };
    let one = |name: &str| word_at(text, &format!("{m}::{name}")) || (text.contains(&format!("{m}::{{")) && word_at(text, name));
    // a row with bits beyond its value (TAKE_REF [15]) is read raw by its address
    one(name) || (module.is_empty() && word_at(text, &format!("addr::{name}"))) || pair_array(name).is_some_and(|array| module.is_empty() && one(array))
}

#[test]
fn every_read_item_has_a_reader_or_a_mark() {
    let mcu = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    for e in fs::read_dir(mcu).unwrap() {
        let crate_dir = e.unwrap().path();
        let name = crate_dir.file_name().unwrap().to_string_lossy().to_string();
        if crate_dir.join("src").is_dir() && name != "host" {
            sources(&crate_dir.join("src"), &mut files);
        }
    }
    let texts: Vec<(PathBuf, String)> = files
        .into_iter()
        .map(|p| {
            let t = fs::read_to_string(&p).unwrap();
            let cut = t.find("#[cfg(test)]").unwrap_or(t.len());
            (p, t[..cut].to_string())
        })
        .collect();
    let mut unmarked = Vec::new();
    let mut stale = Vec::new();
    for &(module, name, mark) in fpgamap::regs::READ_ITEMS {
        let readers: Vec<_> = texts.iter().filter(|(_, t)| has_reader(t, module, name)).map(|(p, _)| p).collect();
        if mark.is_empty() && readers.is_empty() {
            unmarked.push(format!("{module}::{name}"));
        }
        if !mark.is_empty() && !readers.is_empty() {
            stale.push(format!("{module}::{name} ({mark}) read in {:?}", readers[0]));
        }
    }
    assert!(unmarked.is_empty(), "read items without a non-test MCU reader (mark or remove them): {unmarked:?}");
    assert!(stale.is_empty(), "marked items that have an MCU reader: {stale:?}");
}
