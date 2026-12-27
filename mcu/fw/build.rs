// Put memory.x on the linker search path (cortex-m-rt link.x includes it), and stamp the app build
// id.
use std::{env, fs, path::PathBuf, process::Command};

mod build_id;

/// What the image is built from, relative to fw/: the mcu tree, the register map that `regs` is
/// generated from, and the linker wrapper.
const SOURCES: [&str; 3] = ["..", "../../fpga/hds307s", "../../toolchain/flash/link_cold.py"];

fn git(args: &[&str]) -> Option<String> {
    let o = Command::new("git").args(args).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::copy("memory.x", out.join("memory.x")).unwrap();
    println!("cargo:rustc-link-search={}", out.display());
    println!("cargo:rerun-if-changed=memory.x");
    // Functions and literals with equal bytes are linked once. Nothing may tell two of them apart
    // by address: a named read-only static that is compared by address needs contents of its own.
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("none") {
        println!("cargo:rustc-link-arg-bins=--icf=all");
        println!("cargo:rustc-link-arg-bins=--ignore-data-address-equality");
    }

    // App build id: `*IDN?` version field = `<VERSION>+<commit>[.dirty][.nodebug]`, so two app
    // builds differ (s3_exit --table same-image check). Dirty = an uncommitted change in SOURCES.
    // Every file there is watched, so an edit that cargo builds in also renews the id; HEAD moves
    // (reflog) and index writes are watched below. A listed file that is deleted runs this script
    // on every build.
    let sources = |args: &[&str]| git(&[args, &["--"], &SOURCES].concat());
    let files = sources(&["ls-files", "-z", "--cached", "--others", "--exclude-standard"]);
    for file in files.iter().flat_map(|list| list.split_terminator('\0')) {
        println!("cargo:rerun-if-changed={file}");
    }
    let head = git(&["rev-parse", "--short=9", "HEAD"]);
    // without the optional lock: a refreshed index would run this script again at the next build
    let status = sources(&["--no-optional-locks", "status", "--porcelain"]);
    let id = build_id::build_id(head.as_deref(), status.as_deref());
    // The feature set: the default one (the unit image) keeps the id; an image without `debug-cmds`
    // is told apart.
    let id = build_id::with_features(id, env::var_os("CARGO_FEATURE_DEBUG_CMDS").is_some());
    // Optional tag (set by the bootloader install test): two builds of one commit report different
    // ids.
    // Unset or empty = no change.
    println!("cargo:rerun-if-env-changed=HDS_APP_TAG");
    let id = match env::var("HDS_APP_TAG") {
        Ok(tag) if !tag.is_empty() => {
            assert!(
                tag.bytes().all(|b| b.is_ascii_alphanumeric()),
                "HDS_APP_TAG: letters and digits only"
            );
            format!("{id}.{tag}")
        }
        _ => id,
    };
    println!("cargo:rustc-env=HDS_APP_BUILD={id}");
    if let Some(d) = git(&["rev-parse", "--absolute-git-dir"]) {
        println!("cargo:rerun-if-changed={d}/logs/HEAD");
        println!("cargo:rerun-if-changed={d}/index");
    }
}
