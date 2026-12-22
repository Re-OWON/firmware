//! `#[recorded("testdata/x.txt")]` in front of `#[test]`: the test needs files that are not published (recordings of the
//! instrument, vendor data, large generated vectors), named relative to `mcu/`, several separated by commas.
//! - Authors' tree: the attribute adds nothing. The test runs, and it fails when a file is missing.
//! - Published tree: the test is `ignored`, so `cargo test` counts it and prints the file names.
//!
//! The trees are told apart by `toolchain/publish/paths.txt` (the list of what is published), which is itself never
//! published. The presence of the recordings does not matter: a lost file is a failure, not a skipped test.
//! The test must read its files at run time: `include_bytes!` would not compile in the published tree.
use proc_macro::TokenStream;
use std::path::Path;

const AUTHORS_TREE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../toolchain/publish/paths.txt");

#[proc_macro_attribute]
pub fn recorded(files: TokenStream, test: TokenStream) -> TokenStream {
    let files = files.to_string().replace('"', "");
    assert!(!files.is_empty(), "#[recorded(\"FILE\", ..)]: name the files the test needs");
    if Path::new(AUTHORS_TREE).exists() {
        return test;
    }
    let mut out: TokenStream = format!("#[ignore = \"needs {files}, not published\"]").parse().expect("attribute");
    out.extend(test);
    out
}
