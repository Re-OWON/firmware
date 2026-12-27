//! Writes the link script (the workspace config passes `-Tlink.x`; this crate has no cortex-m-rt,
//! so the file is its own), the constants of `fw/memory.x` and the installer's payload. That the
//! image is built from project source only is the code gate's check `inputs`.
use std::{
    env, fs,
    path::{Path, PathBuf},
};

/// Path of the bootloader image (.bin, variant R) for the feature `install`.
const PAYLOAD: &str = "REOWON_BOOTLOADER";
const BOOTLOADER_LENGTH: &str = "LENGTH = 0x5800";
/// The linker script of the app: the one place the app region (its FLASH line) and the RAM of both
/// programs (its RAM line) are set.
const APP_SCRIPT: &str = "../fw/memory.x";
/// The one place the addresses of the original bootloader are set.
const LAYOUT: &str = "src/layout.rs";
/// Bytes after the FLASH region: the app record (src/layout.rs RECORD).
const RECORD_BYTES: u32 = 16;

/// The bootloader the installer carries, checked and with its CRC-32 (zlib).
fn write_payload(path: &Path, out: &Path, ram_end: u32) {
    println!("cargo:rerun-if-changed={}", path.display());
    let image = fs::read(path).unwrap();
    let vector = |at: usize| u32::from_le_bytes(image[at..at + 4].try_into().unwrap());
    let end = 0x0800_0000 + image.len() as u32;
    assert!(
        image.len() <= 0x5800 && vector(0) == ram_end,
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

/// The value of the address constant `name` of src/layout.rs, as the link script takes it.
fn layout_address(name: &str) -> String {
    println!("cargo:rerun-if-changed={LAYOUT}");
    let text = fs::read_to_string(LAYOUT).unwrap();
    let value = after(LAYOUT, &text, &format!("pub const {name}"));
    let value = value.split_once('=').unwrap().1.trim_end_matches(';');
    format!("{:#010x}", hex(value))
}

/// The constants of src/layout.rs that the linker scripts own.
fn write_app_region(out: &Path, (origin, length): (u32, u32), ram_end: u32, bootloader_max: u32) {
    let text = format!(
        "/// First address of the app: the FLASH origin of the app's linker script.\n\
         pub const APP_BASE: u32 = {origin:#010x};\n\
         /// End of the app region (exclusive) = the status page: FLASH region and app record.\n\
         pub const APP_END: u32 = {:#010x};\n\
         /// First RAM byte that survives a reset: the end of the RAM region.\n\
         pub const PRESERVED: u32 = {ram_end:#010x};\n\
         /// Longest bootloader image: the FLASH length of link.x.\n\
         pub const BOOTLOADER_MAX: u32 = {bootloader_max:#x};\n",
        origin + length + RECORD_BYTES
    );
    fs::write(out.join("app_region.rs"), text).unwrap();
}

/// The restorer: the first two vectors at our app base, the program in the erased gap behind the
/// original bootloader, and what does not fit there in the app region of the original bootloader,
/// with the vectors that one looks for. The pages in between are the ones it overwrites.
fn restorer_script(script: &str, app_base: u32) -> String {
    let base = layout_address("ORIGINAL_APP_BASE");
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
    let own_script = fs::read_to_string("link.x").unwrap();
    // its origin is a placeholder, so `region` does not read this line
    let (_, bootloader_max) =
        after("link.x", &own_script, "FLASH").split_once("LENGTH =").expect("link.x: no LENGTH");
    write_app_region(&out, (app_base, app_length), ram_end, hex(bootloader_max));
    let mut script = own_script
        .replace("@RAM_ORIGIN@", &format!("{ram_origin:#X}"))
        .replace("@RAM_LENGTH@", &format!("{ram_length:#X}"));
    let (origin, reset) = if env::var_os("CARGO_FEATURE_INSTALL").is_some() {
        println!("cargo:rerun-if-env-changed={PAYLOAD}");
        write_payload(
            &PathBuf::from(
                env::var_os(PAYLOAD).unwrap_or_else(|| panic!("feature install needs {PAYLOAD}")),
            ),
            &out,
            ram_end,
        );
        // room for the payload; the original bootloader takes much more
        assert!(script.contains(BOOTLOADER_LENGTH));
        script = script.replace(BOOTLOADER_LENGTH, "LENGTH = 0x10000");
        (layout_address("ORIGINAL_APP_BASE"), "program_entry")
    } else if env::var_os("CARGO_FEATURE_RESTORE").is_some() {
        script = restorer_script(&script, app_base);
        (layout_address("ORIGINAL_BOOTLOADER_END"), "program_entry")
    } else {
        ("0x08000000".into(), "reset_hold")
    };
    // Only the variants that start the RAM loader (run.rs, not swap) prove its image region is
    // free RAM. The numbers are settings::loader_image LINK_ADDR and LINK_ADDR + MAX_LEN; a host
    // test (boot::tests) holds them equal to the constants.
    let loader_assert = if env::var_os("CARGO_FEATURE_SWAP").is_some() {
        String::new()
    } else {
        concat!(
            "ASSERT(_ebss <= 0x20002000, \"the bootloader statics reach into the RAM loader image region\");\n",
            "ASSERT(_boot_stack_top - 4096 >= 0x20008000, \"less than 4 KB between the RAM loader image and the bootloader stack\");"
        )
        .into()
    };
    let script = script
        .replace("@ORIGIN@", &origin)
        .replace("@RESET@", reset)
        .replace("/*@LOADER_RAM_ASSERT@*/", &loader_assert);
    fs::write(out.join("link.x"), script).unwrap();
    println!("cargo:rustc-link-search={}", out.display());
}
