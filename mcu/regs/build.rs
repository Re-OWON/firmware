//! Generates the register table `regs` (lib.rs) from the FPGA map at build time: runs
//! `python3 -I -B gen_regs.py <OUT_DIR>/regs.rs`, which reads the FPGA register map (fpga/scope,
//! module regmap_v3 with its rows_* modules) and the settings structs of the block modules
//! (interface v3).
//! A second run writes `<OUT_DIR>/regs_hds2102_ls.rs`, the same table for the board hds2102_ls: its
//! link rows (hds2102_ls.rs) are named by code that compiles for every board.
//! There is no committed copy, so the MCU map is always the FPGA map of the same tree. Runs for
//! every target (fw thumbv7em and the host tests).
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let crate_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    // the script lists every file it read in `<table>.inputs`; these lists also end cargo's default
    // watch of the crate directory
    println!("cargo:rerun-if-changed=build.rs");
    // the board package the script reads (fpga/boards): its code is in the table
    println!("cargo:rerun-if-env-changed=HDS_BOARD");
    let script = crate_dir.join("gen_regs.py");
    generate(Command::new("python3").arg("-I").arg("-B").arg(&script), &out_dir.join("regs.rs"));
    generate(
        Command::new("python3").env("HDS_BOARD", "hds2102_ls").arg("-I").arg("-B").arg(&script),
        &out_dir.join("regs_hds2102_ls.rs"),
    );
}

/// Runs `gen_regs` (`-B`: no __pycache__ in the fpga tree) and has cargo watch the files it read.
fn generate(gen_regs: &mut Command, out: &Path) {
    let run = gen_regs
        .arg(out)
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
    let listing = std::fs::read_to_string(out.with_extension("rs.inputs"))
        .unwrap_or_else(|e| panic!("gen_regs.py: no input list: {e}"));
    for input in listing.lines() {
        println!("cargo:rerun-if-changed={input}");
    }
}
