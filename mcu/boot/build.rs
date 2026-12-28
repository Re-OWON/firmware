//! Writes the link script (the workspace config passes `-Tlink.x`; this crate has no cortex-m-rt,
//! so the file is its own) and the constants of `fw/memory.x`. That the image
//! is built from project source only is the code gate's check `inputs`.
use std::{
    env, fs,
    path::{Path, PathBuf},
};

/// The linker script of the app: the one place the app region (its FLASH line) and the RAM of both
/// programs (its RAM line) are set.
const APP_SCRIPT: &str = "../fw/memory.x";
/// Bytes of the app record, which follows the FLASH region.
const RECORD_BYTES: u32 = 16;

fn hex(text: &str) -> u32 {
    let digits = text.trim().trim_start_matches("0x").replace('_', "");
    u32::from_str_radix(&digits, 16).unwrap()
}

/// What follows the colon on the one line `<name> : ..` of `text` (from the file `path`).
fn after<'a>(path: &str, text: &'a str, name: &str) -> &'a str {
    let mut found = text
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix(name)?.trim_start().strip_prefix(':'));
    let rest = found.next().unwrap_or_else(|| panic!("{path}: no line {name}"));
    assert!(found.next().is_none(), "{path}: more than one line {name}");
    rest
}

/// (origin, length) of the memory region `name` of the app's linker script.
fn region(script: &str, name: &str) -> (u32, u32) {
    let line = after(APP_SCRIPT, script, name);
    let (origin, length) = line.split_once("ORIGIN =").unwrap().1.split_once(", LENGTH =").unwrap();
    (hex(origin), hex(length))
}

/// The constants of src/layout.rs that the app's linker script owns.
fn write_app_region(out: &Path, origin: u32, length: u32, ram_end: u32) {
    let record = origin + length;
    let text = format!(
        "/// First address of the app: the FLASH origin of the app's linker script.\n\
         pub const APP_BASE: u32 = {origin:#010x};\n\
         /// The app record: magic, image length, CRC-32, reserved (erased).\n\
         pub const RECORD: u32 = {record:#010x};\n\
         /// End of the app region (exclusive): FLASH region and app record.\n\
         pub const APP_END: u32 = {:#010x};\n\
         /// First RAM byte that survives a reset: the end of the RAM region.\n\
         pub const PRESERVED: u32 = {ram_end:#010x};\n",
        record + RECORD_BYTES
    );
    fs::write(out.join("app_region.rs"), text).unwrap();
}

fn main() {
    println!("cargo:rerun-if-changed=link.x");

    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    println!("cargo:rerun-if-changed={APP_SCRIPT}");
    let app_script = fs::read_to_string(APP_SCRIPT).unwrap();
    let (app_base, app_length) = region(&app_script, "FLASH");
    let (ram_origin, ram_length) = region(&app_script, "RAM");
    let ram_end = ram_origin + ram_length;
    assert_eq!(
        region(&app_script, "PRESERVED").0,
        ram_end,
        "memory.x: PRESERVED does not start at the end of RAM"
    );
    write_app_region(&out, app_base, app_length, ram_end);
    let script = fs::read_to_string("link.x")
        .unwrap()
        .replace("@RAM_ORIGIN@", &format!("{ram_origin:#X}"))
        .replace("@RAM_LENGTH@", &format!("{ram_length:#X}"));
    fs::write(out.join("link.x"), script).unwrap();
    println!("cargo:rustc-link-search={}", out.display());
}
