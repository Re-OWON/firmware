//! The enumeration bytes (device / configuration / string descriptors) must not change when the
//! usb-device string-descriptor list is trimmed to one language (mcu/vendor/usb-device). The golden
//! bytes were recorded from upstream usb-device 0.3.3 (capacity 16) before the patch; the test
//! fails on any difference.

mod model;

use model::fw::Fw;
use model::{Handshake, SetupBlockedWhen, SetupWhileRxPending, Variant};

fn get_descriptor(fw: &mut Fw, kind: u8, index: u8, lang: u16, length: u8) -> Vec<u8> {
    let packet = [0x80, 0x06, index, kind, lang as u8, (lang >> 8) as u8, length, 0];
    let acked = fw.host_setup(packet) == Handshake::Ack;
    fw.finish_control_in(packet, acked, length as usize).expect("descriptor transfer")
}

#[test]
fn enumeration_descriptors_byte_equal() {
    let v =
        Variant { setup: SetupWhileRxPending::Discard, blocked_when: SetupBlockedWhen::RxPending };
    let (peripheral, bus) = model::fw::allocator(v);
    let mut fw = Fw::build_three_strings(peripheral, bus);
    fw.bus_reset();

    let device = get_descriptor(&mut fw, 1, 0, 0, 18);
    let config = get_descriptor(&mut fw, 2, 0, 0, 255);
    let lang = get_descriptor(&mut fw, 3, 0, 0, 255);
    let manufacturer = get_descriptor(&mut fw, 3, 1, 0x0409, 255);
    let product = get_descriptor(&mut fw, 3, 2, 0x0409, 255);
    let serial = get_descriptor(&mut fw, 3, 3, 0x0409, 255);
    assert_eq!(
        device,
        [18, 1, 16, 2, 239, 2, 1, 8, 69, 83, 52, 18, 16, 0, 1, 2, 3, 1],
        "device descriptor"
    );
    assert_eq!(config, [9, 2, 9, 0, 0, 1, 0, 128, 50], "configuration descriptor");
    assert_eq!(lang, [4, 3, 9, 4], "string 0 (language list)");
    assert_eq!(manufacturer, utf16_descriptor("Re:OWON"), "string 1");
    assert_eq!(product, utf16_descriptor("HDS307S"), "string 2");
    assert_eq!(serial, utf16_descriptor("SN0001"), "string 3");
}

fn utf16_descriptor(text: &str) -> Vec<u8> {
    let mut d = vec![0, 3];
    for unit in text.encode_utf16() {
        d.extend_from_slice(&unit.to_le_bytes());
    }
    d[0] = d.len() as u8;
    d
}

// The vendored copy (mcu/vendor/usb-device, `[patch.crates-io]` in mcu/Cargo.toml) wins over the
// registry without a message: a newer upstream release never arrives. This test compares the copy's
// version with the registry versions that are on this machine without network: a registry entry of
// usb-device in Cargo.lock and the crates.io sparse index cache cargo keeps (refreshed by
// `cargo update` / a fetch; absent = skipped). A newer release: re-vendor the patch (the capacity
// change, see mcu/Cargo.toml) or drop the copy.

type Version = (u64, u64, u64);

fn parse_version(text: &str) -> Option<Version> {
    let mut parts = text.split('.').map(|part| part.parse::<u64>().ok());
    let version = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(version)
}

/// Newest non-yanked, non-prerelease version in a sparse-index cache file (the records are JSON
/// lines: `"vers"` and `"yanked"` of the same record; the file also holds etag text and NULs
/// between the records).
fn newest_in_index_cache(cache: &str) -> Option<Version> {
    cache
        .split("{\"name\":\"usb-device\"")
        .skip(1)
        .filter(|record| record.contains("\"yanked\":false"))
        .filter_map(|record| {
            let after = &record[record.find("\"vers\":\"")? + 8..];
            parse_version(&after[..after.find('"')?])
        })
        .max()
}

fn vendored_version() -> Version {
    let manifest = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../vendor/usb-device/Cargo.toml"
    ))
    .unwrap();
    let line =
        manifest.lines().find(|line| line.starts_with("version = \"")).expect("package version");
    parse_version(line.trim_start_matches("version = \"").trim_end_matches('"'))
        .expect("version x.y.z")
}

#[test]
fn index_cache_parser() {
    // record layout of ~/.cargo/registry/index/*/.cache/us/b-/usb-device (JSON lines after a
    // version string and NUL)
    let cache = "etag: \"x\"\u{0}0.3.0\u{0}{\"name\":\"usb-device\",\"vers\":\"0.3.0\",\"deps\":[],\"yanked\":false}\u{0}\
                 0.3.4\u{0}{\"name\":\"usb-device\",\"vers\":\"0.3.4\",\"deps\":[],\"yanked\":true}\u{0}\
                 0.4.0-alpha.1\u{0}{\"name\":\"usb-device\",\"vers\":\"0.4.0-alpha.1\",\"deps\":[],\"yanked\":false}\u{0}\
                 0.3.2\u{0}{\"name\":\"usb-device\",\"vers\":\"0.3.2\",\"deps\":[],\"yanked\":false}";
    assert_eq!(newest_in_index_cache(cache), Some((0, 3, 2)), "yanked and prerelease skipped");
    assert_eq!(newest_in_index_cache("etag"), None);
}

#[test]
fn vendored_usb_device_is_the_registry_version() {
    let vendored = vendored_version();
    let lock =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../Cargo.lock")).unwrap();
    for package in
        lock.split("[[package]]").filter(|package| package.contains("\nname = \"usb-device\"\n"))
    {
        if package.contains("\nsource = \"registry+") {
            let version = package
                .lines()
                .find_map(|line| line.strip_prefix("version = \""))
                .and_then(|v| parse_version(v.trim_end_matches('"')));
            assert_eq!(
                version,
                Some(vendored),
                "Cargo.lock holds a registry usb-device that is not the vendored copy"
            );
        }
    }
    let cargo_home = std::env::var_os("CARGO_HOME").map(std::path::PathBuf::from).or_else(|| {
        std::env::var_os("HOME").map(|home| std::path::Path::new(&home).join(".cargo"))
    });
    let Some(registry) = cargo_home
        .map(|home| home.join("registry/index"))
        .and_then(|dir| std::fs::read_dir(dir).ok())
    else {
        return;
    };
    for index in registry.flatten() {
        let Ok(cache) = std::fs::read(index.path().join(".cache/us/b-/usb-device")) else {
            continue;
        };
        let newest = newest_in_index_cache(&String::from_utf8_lossy(&cache));
        assert_eq!(
            newest,
            Some(vendored),
            "the crates.io index cache {:?} lists another newest usb-device than the vendored copy (mcu/vendor/usb-device): re-vendor the patch or drop the copy",
            index.path()
        );
    }
}
