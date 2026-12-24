// Put memory.x on the linker search path (cortex-m-rt link.x includes it), and stamp the app build id.
use std::{env, fs, path::PathBuf, process::Command};

mod build_id;

fn git(args: &[&str]) -> Option<String> {
    let o = Command::new("git").args(args).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::copy("memory.x", out.join("memory.x")).unwrap();
    println!("cargo:rustc-link-search={}", out.display());
    println!("cargo:rerun-if-changed=memory.x");
    // The link step is part of the image: the linker wrapper and the config that names it.
    println!("cargo:rerun-if-changed=../../toolchain/flash/link_cold.py");
    println!("cargo:rerun-if-changed=../.cargo/config.toml");

    // App build id (TODO): `*IDN?` version field = `<VERSION>+<commit>[.dirty]`, so two app builds differ
    // (s3_exit --table same-image check). Dirty = uncommitted change under mcu/ when this script ran. Re-run on every
    // HEAD move (reflog) and index write (git add); an unstaged edit without either keeps the previous stamp.
    let head = git(&["rev-parse", "--short=9", "HEAD"]);
    let status = git(&["status", "--porcelain", "--", ".."]);
    let id = build_id::build_id(head.as_deref(), status.as_deref());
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
