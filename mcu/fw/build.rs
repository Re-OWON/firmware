// Put memory.x on the linker search path (cortex-m-rt link.x includes it), and stamp the app build id.
use std::{env, fs, path::PathBuf, process::Command};

fn git(args: &[&str]) -> Option<String> {
    let o = Command::new("git").args(args).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::copy("memory.x", out.join("memory.x")).unwrap();
    println!("cargo:rustc-link-search={}", out.display());
    println!("cargo:rerun-if-changed=memory.x");
    // The app's side of the SYSTEM/TABLE.BIN guard (drive.rs, pass/usb_io.rs); always on, together with the feature
    // `table-guard` of crate drivers in Cargo.toml, which holds the guard itself.
    println!("cargo:rustc-check-cfg=cfg(table_guard)");
    println!("cargo:rustc-cfg=table_guard");

    // App build id (TODO): `*IDN?` version field = `<VERSION>+<commit>[.dirty]`, so two app builds differ
    // (s3_exit --table same-image check). Dirty = uncommitted change under mcu/ when this script ran. Re-run on every
    // HEAD move (reflog) and index write (git add); an unstaged edit without either keeps the previous stamp.
    let id = match git(&["rev-parse", "--short=9", "HEAD"]) {
        Some(h) => {
            let dirty = git(&["status", "--porcelain", "--", ".."]).is_some_and(|s| !s.is_empty());
            if dirty { format!("{h}.dirty") } else { h }
        }
        None => "nogit".to_string(),
    };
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
