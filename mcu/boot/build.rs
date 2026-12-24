//! Writes the link script (the workspace config passes `-Tlink.x`; this crate has no cortex-m-rt, so the file is its own)
//! and refuses any build input that is not project source: the bootloader is built without original bootloader bytes.
use std::{
    env, fs,
    path::{Path, PathBuf},
};

/// The reset stub: own source in src/, the only file besides the payload that the image reads by name.
const RESET_STUB: &str = "src/reset_stub.S";

/// Path of the bootloader image (.bin, variant R) for the feature `install`.
const PAYLOAD: &str = "REOWON_BOOTLOADER";
/// The shared chip drivers: compiled into the image, so their source is under the same rule.
const DRIVERS: &str = "../drivers";
const BOOTLOADER_LENGTH: &str = "LENGTH = 0x5800";
/// The linker script of the app: its FLASH line is the one place the app region is set.
const APP_SCRIPT: &str = "../fw/memory.x";
/// Bytes after the FLASH region: the app record (src/layout.rs RECORD).
const RECORD_BYTES: u32 = 16;

/// Every file-reading macro of the sources in `dir` must name an allowed file; `#[path]` is refused.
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
            assert!(
                !code.contains("include_bytes!") && !code.contains(".incbin"),
                "{}: binary input",
                at()
            );
            if code.contains("include_str!") || code.contains("include!") {
                let own = code.contains("include_str!(\"reset_stub.S\")");
                assert!(
                    own || code.contains("(env!(\"OUT_DIR\"), \"/payload.rs\")")
                        || code.contains("(env!(\"OUT_DIR\"), \"/app_region.rs\")"),
                    "{}: input not on the list",
                    at()
                );
            }
            assert!(!code.contains("#[path"), "{}: module outside its crate", at());
        }
    }
}

/// The bootloader the installer carries, checked and with its CRC-32 (zlib).
fn write_payload(path: &Path, out: &Path) {
    println!("cargo:rerun-if-changed={}", path.display());
    let image = fs::read(path).unwrap();
    let vector = |at: usize| u32::from_le_bytes(image[at..at + 4].try_into().unwrap());
    let end = 0x0800_0000 + image.len() as u32;
    assert!(
        image.len() <= 0x5800 && vector(0) == 0x2000_FF00,
        "{}: not the bootloader image",
        path.display()
    );
    assert!(
        vector(4) % 2 == 1 && (0x0800_0144..end).contains(&vector(4)),
        "{}: linked at another base",
        path.display()
    );
    let crc = !image.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            if crc & 1 == 1 { crc >> 1 ^ 0xEDB8_8320 } else { crc >> 1 }
        })
    });
    fs::write(out.join("bootloader.bin"), &image).unwrap();
    let text = format!(
        "pub static IMAGE: [u8; {}] = *include_bytes!(\"bootloader.bin\");\npub const CRC: u32 = {crc:#010x};\n",
        image.len()
    );
    fs::write(out.join("payload.rs"), text).unwrap();
}

/// (origin, length) of the FLASH line of the app's linker script.
fn app_flash_region() -> (u32, u32) {
    println!("cargo:rerun-if-changed={APP_SCRIPT}");
    let script = fs::read_to_string(APP_SCRIPT).unwrap();
    let hex = |text: &str| u32::from_str_radix(text.trim().trim_start_matches("0x"), 16).unwrap();
    let mut lines = script.lines().filter(|line| {
        line.trim_start()
            .strip_prefix("FLASH")
            .is_some_and(|rest| rest.trim_start().starts_with(':'))
    });
    let line = lines.next().expect("memory.x: no FLASH line");
    assert!(lines.next().is_none(), "memory.x: more than one FLASH line");
    let (origin, length) = line.split_once("ORIGIN =").unwrap().1.split_once(", LENGTH =").unwrap();
    (hex(origin), hex(length))
}

/// The constants of src/layout.rs that the app's linker script owns.
fn write_app_region(out: &Path, origin: u32, length: u32) {
    let text = format!(
        "/// First address of the app: the FLASH origin of the app's linker script.\n\
         pub const APP_BASE: u32 = {origin:#010x};\n\
         /// End of the app region (exclusive) = the status page: FLASH region and app record.\n\
         pub const APP_END: u32 = {:#010x};\n",
        origin + length + RECORD_BYTES
    );
    fs::write(out.join("app_region.rs"), text).unwrap();
}

/// The restorer: the first two vectors at our app base, the program in the erased gap behind the original bootloader, and
/// what does not fit there in the app region of the original bootloader, with the vectors that one looks for. The pages in
/// between are the ones it overwrites.
fn restorer_script(script: &str, app_base: u32) -> String {
    let base = "0x0800C800"; // ORIGINAL_APP_BASE
    let original_app = format!("  ORIGINAL_APP : ORIGIN = {base}, LENGTH = 0x10000");
    let regions = format!("APP : ORIGIN = {app_base:#010x}, LENGTH = 8\n{original_app}");
    let placed = "\
.app_vectors ORIGIN(APP) : { KEEP(*(.app_vectors)) } > APP
  .original_app ORIGIN(ORIGINAL_APP) : { KEEP(*(.original_app_vectors)) *(.text.*usb* .text.*rescue* .text.*3msc*) } > ORIGINAL_APP";
    let mut text = script.to_owned();
    for (from, to) in [
        (BOOTLOADER_LENGTH, "LENGTH = 0x4000"),
        ("/*@REGIONS@*/", &regions),
        ("/*@PLACED_FIRST@*/", placed),
    ] {
        assert!(text.contains(from), "link.x: {from}");
        text = text.replace(from, to);
    }
    text
}

fn main() {
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=link.x");
    println!("cargo:rerun-if-changed={RESET_STUB}");
    println!("cargo:rerun-if-changed={DRIVERS}");
    check_inputs(Path::new("src"));
    check_inputs(&Path::new(DRIVERS).join("src"));
    assert!(
        !Path::new(DRIVERS).join("build.rs").exists(),
        "{DRIVERS}: a build script could bring in bytes this check does not see"
    );
    let stub = fs::read_to_string(RESET_STUB).unwrap();
    assert!(
        !stub.contains(".incbin") && !stub.contains(".include"),
        "the reset stub reads another file"
    );

    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let (app_base, app_length) = app_flash_region();
    write_app_region(&out, app_base, app_length);
    let mut script = fs::read_to_string("link.x").unwrap();
    let (origin, reset) = if env::var_os("CARGO_FEATURE_INSTALL").is_some() {
        println!("cargo:rerun-if-env-changed={PAYLOAD}");
        write_payload(
            &PathBuf::from(
                env::var_os(PAYLOAD).unwrap_or_else(|| panic!("feature install needs {PAYLOAD}")),
            ),
            &out,
        );
        // room for the payload; the original bootloader takes much more
        assert!(script.contains(BOOTLOADER_LENGTH));
        script = script.replace(BOOTLOADER_LENGTH, "LENGTH = 0x10000");
        ("0x0800C800", "program_entry") // ORIGINAL_APP_BASE
    } else if env::var_os("CARGO_FEATURE_RESTORE").is_some() {
        script = restorer_script(&script, app_base);
        ("0x08008800", "program_entry") // ORIGINAL_BOOTLOADER_END
    } else {
        ("0x08000000", "reset_hold")
    };
    let script = script.replace("@ORIGIN@", origin).replace("@RESET@", reset);
    fs::write(out.join("link.x"), script).unwrap();
    println!("cargo:rustc-link-search={}", out.display());
}
