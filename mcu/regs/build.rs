//! Generates the register table `regs` (lib.rs) from the FPGA map at build time: runs
//! `python3 -I -B gen_regs.py <OUT_DIR>/regs.rs`, which reads the FPGA register map fpga/hds307s/regmap_v3.py with its rows_*.py and the
//! settings structs of the block modules (interface v3, docs/46).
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
    // every input of gen_regs.py: the script and the modules of the FPGA package (the register table, and the block
    // modules whose settings structs give the widths; all of them, so a new module cannot be missed)
    let fpga_pkg = hds307s.join("fpga/hds307s");
    let mut inputs = vec![script.clone()];
    let modules = std::fs::read_dir(&fpga_pkg).unwrap_or_else(|e| panic!("cannot list {}: {e}", fpga_pkg.display()));
    for entry in modules {
        let path = entry.expect("directory entry").path();
        if path.extension().is_some_and(|e| e == "py") {
            inputs.push(path);
        }
    }
    for input in inputs {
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
