//! Writes the RAM loader's linker script into OUT_DIR as `ramloader.x` (the .cargo/config passes
//! -Tramloader.x; the source `link.x` has another name, because the linker would take a `link.x` of
//! the package directory first) and fills its values: the loader version from src/start.rs, the
//! header constants and the memory regions from `src/image_header.rs`, the owner of those values.
//! That the image is built from project source only is the code gate's check `inputs`.
use image_header::{FORMAT, LEN, LINK_ADDR, MAGIC, MAX_LEN, WORK};
use std::{env, fs, path::PathBuf};

#[path = "src/image_header.rs"]
mod image_header;

/// The source that owns the loader version (`pub const LOADER_VERSION: u16`).
const VERSION_SRC: &str = "src/start.rs";

/// The integer literal assigned to `LOADER_VERSION` in src/start.rs.
fn loader_version() -> String {
    println!("cargo:rerun-if-changed={VERSION_SRC}");
    let text = fs::read_to_string(VERSION_SRC).unwrap();
    let value = text
        .lines()
        .find_map(|line| line.trim_start().strip_prefix("pub const LOADER_VERSION: u16 ="))
        .unwrap_or_else(|| panic!("{VERSION_SRC}: no `pub const LOADER_VERSION: u16`"));
    value.trim().trim_end_matches(';').trim().to_owned()
}

fn main() {
    println!("cargo:rerun-if-changed=link.x");
    println!("cargo:rerun-if-changed=src/image_header.rs");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut script = fs::read_to_string("link.x").unwrap();
    for (name, value) in [
        ("@VERSION@", loader_version()),
        ("@LINK_ADDR@", format!("{LINK_ADDR:#X}")),
        ("@MAX_LEN@", MAX_LEN.to_string()),
        ("@WORK_ADDR@", format!("{:#X}", WORK.start)),
        ("@WORK_LEN@", (WORK.end - WORK.start).to_string()),
        ("@MAGIC@", format!("{MAGIC:#X}")),
        ("@FORMAT@", FORMAT.to_string()),
        ("@LEN@", LEN.to_string()),
    ] {
        assert!(script.contains(name), "link.x does not use {name}");
        script = script.replace(name, &value);
    }
    fs::write(out.join("ramloader.x"), script).unwrap();
    println!("cargo:rustc-link-search={}", out.display());
}
