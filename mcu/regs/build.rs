//! Generates the register table `regs` (lib.rs) from the FPGA map at build time: runs
//! `python3 -I -B gen_regs.py <OUT_DIR>/regs.rs`, which reads fpga/hds307s/regmap_v3.py (interface v3, docs/46).
//! There is no committed copy, so the MCU map is always the FPGA map of the same tree. Runs on the build host for
//! every target (fw thumbv7em and the host tests).
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let crate_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    // hds307s/ = mcu/regs/../..
    let hds307s = crate_dir.join("../..");
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("regs.rs");
    let script = crate_dir.join("gen_regs.py");
    // every input of gen_regs.py: the script, the FPGA map and its package
    for input in [
        script.clone(),
        hds307s.join("fpga/hds307s/regmap_v3.py"),
        hds307s.join("fpga/hds307s/__init__.py"),
    ] {
        println!("cargo:rerun-if-changed={}", input.display());
    }
    let run = Command::new("python3")
        .arg("-I")
        .arg("-B") // no __pycache__ in the fpga tree
        .arg(&script)
        .arg(&out)
        .output()
        .unwrap_or_else(|e| panic!("gen_regs.py: cannot run python3: {e}"));
    if !run.status.success() {
        panic!(
            "gen_regs.py failed ({}):\n{}{}",
            run.status,
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        );
    }
}
