//! Writes the link script (the workspace config passes `-Tlink.x`; this crate has no cortex-m-rt, so the file is its own)
//! and refuses any build input that is not project source: the bootloader is built without stock bootloader bytes.
use std::{env, fs, path::{Path, PathBuf}};

/// The one file outside mcu/ that is part of the image: the reset stub, own source.
const RESET_STUB: &str = "../../toolchain/flash/blpatch/bl_patch.S";

/// Every file-reading macro and `#[path]` of src/ must name an allowed file.
fn check_inputs(dir: &Path) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.file_name().unwrap().to_str().unwrap().starts_with("tests") {
            continue; // host tests, not in the image
        }
        let text = fs::read_to_string(&path).unwrap();
        for (number, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap();
            let at = || format!("{}:{}", path.display(), number + 1);
            assert!(!code.contains("include_bytes!") && !code.contains(".incbin"), "{}: binary input", at());
            if code.contains("include_str!") || code.contains("include!") {
                assert!(code.contains("bl_patch.S\"") && code.contains("toolchain/flash/blpatch/"), "{}: input not on the list", at());
            }
            if code.contains("#[path") {
                assert!(code.contains("\"../../fw/src/"), "{}: module outside mcu/fw/src", at());
            }
        }
    }
}

fn main() {
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=link.x");
    println!("cargo:rerun-if-changed={RESET_STUB}");
    check_inputs(Path::new("src"));
    let stub = fs::read_to_string(RESET_STUB).unwrap();
    assert!(!stub.contains(".incbin") && !stub.contains(".include"), "the reset stub reads another file");

    let feature = |name: &str| env::var_os(name).is_some();
    let (origin, reset) = match (feature("CARGO_FEATURE_TRIAL"), feature("CARGO_FEATURE_PAYLOAD")) {
        (false, false) => ("0x08000000", "reset_hold"),
        (true, false) => ("0x0800C800", "trial_entry"),
        (false, true) => ("0x08040000", "boot_start"),
        (true, true) => panic!("trial and payload are two images"),
    };
    let script = fs::read_to_string("link.x").unwrap().replace("@ORIGIN@", origin).replace("@RESET@", reset);
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(out.join("link.x"), script).unwrap();
    println!("cargo:rustc-link-search={}", out.display());
}
