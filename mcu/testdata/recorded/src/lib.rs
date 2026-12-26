//! `#[recorded("FILE")]` in front of `#[test]`: the test needs files that are not published
//! (recordings of the instrument, vendor data, large generated vectors), named relative to `mcu/`,
//! several separated by commas.
//! - Authors' tree: the attribute adds nothing. The test runs, and it fails when a file is missing.
//! - Published tree: the test is `ignored`, so `cargo test` counts it and prints the file names.
//!
//! The trees are told apart by `toolchain/publish/paths.txt`. The presence of the recordings does
//! not matter: a lost file is a failure, not a skipped test.
use proc_macro::TokenStream;
use std::path::Path;

/// The list of what is published; it is itself never published.
const AUTHORS_TREE: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/../../../toolchain/publish/paths.txt");

/// The test must read its files at run time: `include_bytes!` would not compile in the published
/// tree.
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

/// The random generator of the garbage tests, tested here once (its other users only draw from it).
#[cfg(test)]
#[path = "../../garbage.rs"]
mod garbage;

#[cfg(test)]
mod tests {
    use super::{AUTHORS_TREE, garbage, ignore_attr};
    use std::collections::HashSet;
    use std::path::Path;

    /// A moved list of published files would turn every recorded test into an ignored one. The
    /// project log is not published either: the two are present together or missing together.
    #[test]
    fn the_authors_tree_is_told_by_its_list_of_published_files() {
        let log = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../process/VLOG.md");
        assert_eq!(Path::new(AUTHORS_TREE).exists(), Path::new(log).exists());
    }

    /// Two thousand rounds that only toss coins see two thousand different rows of tosses, and
    /// `below` reaches both ends of a range wider than 24 bits.
    #[test]
    fn garbage_rounds_differ() {
        let tosses = |round| {
            let mut rng = garbage::Lcg::new(garbage::round_seed(1, round));
            (0..64).fold(0u64, |row, _| row << 1 | u64::from(rng.chance(2)))
        };
        let rows: HashSet<u64> = (0..garbage::ROUNDS).map(tosses).collect();
        assert_eq!(rows.len(), garbage::ROUNDS as usize);
        let mut rng = garbage::Lcg::new(1);
        let draws: Vec<u32> = (0..1000).map(|_| rng.below(1 << 30)).collect();
        assert!(draws.iter().any(|&v| v < 1 << 24) && draws.iter().any(|&v| v > 63 << 24));
    }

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
