//! Generates the register table `regs` (lib.rs) from the FPGA map at build time: runs
//! `python3 -I -B gen_regs.py <OUT_DIR>/regs.rs`, which reads the FPGA register map (fpga/scope,
//! module regmap_v3 with its rows_* modules) and the settings structs of the block modules
//! (interface v3).
//! There is no committed copy, so the MCU map is always the FPGA map of the same tree. Runs for
//! every target (fw thumbv7em and the host tests).
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let crate_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("regs.rs");
    let script = crate_dir.join("gen_regs.py");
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
    // the script lists every file it read in `regs.rs.inputs`; this list also ends cargo's default
    // watch of the crate directory
    println!("cargo:rerun-if-changed=build.rs");
    // the board package the script reads (fpga/boards): its code is in the table
    println!("cargo:rerun-if-env-changed=HDS_BOARD");
    let listing = std::fs::read_to_string(out.with_extension("rs.inputs"))
        .unwrap_or_else(|e| panic!("gen_regs.py: no input list: {e}"));
    for input in listing.lines() {
        println!("cargo:rerun-if-changed={input}");
    }
}
