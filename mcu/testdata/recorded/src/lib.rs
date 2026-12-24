//! `#[recorded("FILE")]` in front of `#[test]`: the test needs files that are not published (recordings of the
//! instrument, vendor data, large generated vectors), named relative to `mcu/`, several separated by commas.
//! - Authors' tree: the attribute adds nothing. The test runs, and it fails when a file is missing.
//! - Published tree: the test is `ignored`, so `cargo test` counts it and prints the file names.
//!
//! The trees are told apart by `toolchain/publish/paths.txt` (the list of what is published), which is itself never
//! published. The presence of the recordings does not matter: a lost file is a failure, not a skipped test.
//! The test must read its files at run time: `include_bytes!` would not compile in the published tree.
use proc_macro::TokenStream;
use std::path::Path;

const AUTHORS_TREE: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/../../../toolchain/publish/paths.txt");

#[proc_macro_attribute]
pub fn recorded(files: TokenStream, test: TokenStream) -> TokenStream {
    let Some(attr) = ignore_attr(&files.to_string(), Path::new(AUTHORS_TREE).exists()) else {
        return test;
    };
    let mut out: TokenStream = attr.parse().expect("attribute");
    out.extend(test);
    out
}

/// The attribute a test on `files` (the macro's argument text) gets: none in the authors' tree.
fn ignore_attr(files: &str, authors_tree: bool) -> Option<String> {
    let files = files.replace('"', "");
    assert!(!files.is_empty(), "#[recorded(\"FILE\", ..)]: name the files the test needs");
    (!authors_tree).then(|| format!("#[ignore = \"needs {files}, not published\"]"))
}

#[cfg(test)]
mod tests {
    use super::ignore_attr;

    #[test]
    fn runs_in_the_authors_tree_and_is_ignored_in_the_published_one() {
        let files = r#""a.txt", "b.bin""#;
        assert_eq!(ignore_attr(files, true), None);
        assert_eq!(
            ignore_attr(files, false).unwrap(),
            r#"#[ignore = "needs a.txt, b.bin, not published"]"#
        );
    }

    #[test]
    #[should_panic(expected = "name the files")]
    fn an_attribute_without_a_file_does_not_compile() {
        ignore_attr("", true);
    }
}
