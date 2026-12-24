//! Hook: the architecture gate script of the toolchain (checks 2 to 6: target crates
//! only in fw, forbidden Cargo edges, no `.rs:<line>` comment reference, static reasons, link_section placement; the old check 3, no Bus
//! in the pure algorithm files, is split: scope-core has no path to fpgamap and, by the check 3 grep, uses regs only as the generated field packers, no bus access, no row address) runs with the host tests; any FAIL line fails this test and its output is printed.
//! Host only (needs sh, find, grep, awk, xargs).

use std::path::PathBuf;
use std::process::Command;

#[test]
fn mcu_arch_gate_passes() {
    // CARGO_MANIFEST_DIR = <repo>/hds307s/mcu/app
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let script = manifest.join("../../toolchain/check/mcu_arch.sh");
    let out = Command::new("sh")
        .arg(&script)
        .env("MCU_ARCH_HOST_TEST", "1")
        .output()
        .expect("run sh on the gate script");
    let text =
        format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "architecture gate failed ({:?}):\n{}", out.status.code(), text);
    // check 6 (placement on the release ELF) is skipped here and runs in the stack-frame check
    // after the fw build
    assert!(text.matches(": PASS").count() == 4, "expected 4 PASS lines:\n{}", text);
    assert!(
        text.contains("CHECK 6 placement on the release ELF: SKIP"),
        "expected the check 6 SKIP line:\n{}",
        text
    );
}
