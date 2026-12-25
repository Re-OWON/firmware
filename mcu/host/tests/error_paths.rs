//! The error path of every kind of operand: a missing file, a bad text and a bad number end the run
//! with exit 1, an empty stdout and `uirender: <what>` on stderr (only `main` prints it); no panic
//! (exit 101), no error line on stdout.
use std::process::Command;

/// (exit code, stdout, stderr) of one run of the binary.
fn run(args: &[&str]) -> (Option<i32>, String, String) {
    let out =
        Command::new(env!("CARGO_BIN_EXE_uirender")).args(args).output().expect("run uirender");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn scratch(name: &str) -> String {
    let dir = std::env::temp_dir().join(format!("uirender-error-paths-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir.join(name).to_str().expect("utf-8 path").to_string()
}

/// The run fails as an error: exit 1, nothing on stdout, the text on stderr containing `want`.
fn assert_error(args: &[&str], want: &str) {
    let (code, stdout, stderr) = run(args);
    assert_eq!(code, Some(1), "{args:?}: stderr {stderr:?}");
    assert_eq!(stdout, "", "{args:?}: an error line on stdout");
    assert!(stderr.starts_with("uirender: "), "{args:?}: stderr {stderr:?}");
    assert!(stderr.contains(want), "{args:?}: stderr {stderr:?} lacks {want:?}");
    assert!(!stderr.contains("panicked"), "{args:?}: {stderr:?}");
}

#[test]
fn a_missing_file_is_an_error_text_in_every_file_option() {
    let missing = scratch("no-such-dump.txt");
    let png = scratch("out.png");
    for args in [
        vec!["--frame", &missing, &png],
        vec!["--shot", &missing, &png],
        vec!["--read-bar", &missing],
        vec!["--model-bar", &missing],
    ] {
        assert_error(&args, "no-such-dump.txt");
    }
}

#[test]
fn a_bad_text_is_an_error_text_in_the_operand_options() {
    let prefix = scratch("bad-text");
    assert_error(&["--dmm", &prefix, "31", "NOTE=not a text of the page"], "NOTE=not a text");
    assert_error(&["--gen", &prefix, "NOKEY"], "unknown key NOKEY");
    assert_error(&["--gen", &prefix, "GEN=SQU"], "the console refuses it");
    assert_error(&["--gen", &prefix, "GENUI=not a reply"], "GENUI reply");
    assert_error(&["--gen", &prefix, "NOTE=not a reply"], "NOTE reply");
    assert_error(&["--scope", &prefix, "not a reply"], "SCOPE error");
}

#[test]
fn a_bad_number_is_an_error_text_in_the_operand_options() {
    let prefix = scratch("bad-number");
    assert_error(&["--dmm", &prefix, "31", "zz"], "hex byte \"zz\"");
    assert_error(&["--dmm", &prefix, "31", "100"], "hex byte \"100\"");
    assert_error(&["--scope", &prefix, "SET TriggerType x"], "SET operand: bad value");
    assert_error(&["--scope", &prefix, "SET TriggerType 1 2"], "SET operand: bad value");
}

#[test]
fn an_output_that_cannot_be_written_is_an_error_text() {
    // a directory below a file cannot be made
    let file = scratch("a-file");
    std::fs::write(&file, b"x").expect("file");
    let below = format!("{file}/sub");
    for flag in
        ["--screens", "--hor-tag", "--product", "--bar-dumps", "--uic-dumps", "--fresh-check"]
    {
        assert_error(&[flag, &below], "a-file");
    }
    assert_error(&["--dmm", &format!("{below}/x"), "31"], "a-file");
}

/// An operand past the ones an option takes is a usage error (exit 2, `usage:` on stderr, nothing
/// on stdout) before anything is written: `--fresh-ref <dir>` once ignored the operand and
/// overwrote the saved reference pictures.
#[test]
fn a_surplus_operand_is_a_usage_error_and_writes_nothing() {
    let dirs: Vec<String> = (0..6).map(|i| scratch(&format!("surplus-dir-{i}"))).collect();
    let (missing, png) = (scratch("surplus-missing.txt"), scratch("surplus.png"));
    let mut runs: Vec<Vec<&str>> = vec![vec!["--fresh-ref", "surplus"], vec!["--rects", "surplus"]];
    for (flag, dir) in
        ["--screens", "--hor-tag", "--product", "--bar-dumps", "--uic-dumps", "--fresh-check"]
            .into_iter()
            .zip(&dirs)
    {
        runs.push(vec![flag, dir, "surplus"]);
    }
    runs.push(vec!["--frame", &missing, &png, "surplus"]);
    runs.push(vec!["--shot", &missing, &png, "surplus"]);
    runs.push(vec!["--read-bar", &missing, "surplus"]);
    runs.push(vec!["--model-bar", &missing, "surplus"]);
    for args in runs {
        let (code, stdout, stderr) = run(&args);
        assert_eq!(code, Some(2), "{args:?}: stderr {stderr:?}");
        assert_eq!(stdout, "", "{args:?}");
        assert!(stderr.starts_with("usage: uirender "), "{args:?}: stderr {stderr:?}");
    }
    for path in dirs.iter().chain([&png]) {
        assert!(!std::path::Path::new(path).exists(), "{path} was written");
    }
}
