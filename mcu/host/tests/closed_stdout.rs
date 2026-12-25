//! A stdout closed early (`uirender <option> | head`) ends every option with the SIGPIPE death (status 141 in a shell), never with 0:
//! the pipe's read end is closed before the binary starts, so its first write to stdout fails. No match on any panic message text.
#![cfg(unix)]
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, Stdio};

/// The binary with its stdout on a pipe nobody reads: (exit code, terminating signal).
fn run_closed(args: &[&str]) -> (Option<i32>, Option<i32>) {
    let (reader, writer) = std::io::pipe().expect("pipe");
    drop(reader);
    let st = Command::new(env!("CARGO_BIN_EXE_uirender"))
        .args(args)
        .stdout(writer)
        .stderr(Stdio::null())
        .status()
        .expect("run uirender");
    (st.code(), st.signal())
}

fn tmp_prefix(name: &str) -> String {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("closed_stdout");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name).to_str().unwrap().to_string()
}

const SIGPIPE: i32 = 13;

#[test]
fn closed_stdout_is_a_sigpipe_death_in_every_printing_option() {
    let scope = tmp_prefix("scope");
    let gen = tmp_prefix("gen");
    let rec = "%SETUP2 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0";
    let setup = "%SETUP peak f 1 0 0 -21 1 9 -c 0 0 0 1 -2625a0 -1 1 0 1 1 2 1 0 a 1 123 2 805 2 1 3 2 3c 96 64 dc 1 3";
    for args in [
        vec!["--rects"],
        vec!["--scope", &scope, setup, rec],
        vec!["--gen", &gen],
    ] {
        assert_sigpipe_death(&args);
    }
}

/// `--fresh-check` compares with the reference pictures of `ref/fresh_check`, which are not published.
#[recorded::recorded("host/ref/fresh_check/")]
#[test]
fn closed_stdout_is_a_sigpipe_death_in_fresh_check() {
    let fresh = tmp_prefix("fresh");
    std::fs::create_dir_all(&fresh).unwrap();
    assert_sigpipe_death(&["--fresh-check", &fresh]);
}

fn assert_sigpipe_death(args: &[&str]) {
    let (code, sig) = run_closed(args);
    assert!(
        sig == Some(SIGPIPE) && code.is_none(),
        "{args:?}: exit code {code:?}, signal {sig:?} (want the SIGPIPE death, 141 in a shell)"
    );
}
