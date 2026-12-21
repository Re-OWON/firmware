//! The generated register tables of docs/46 must match fpga/hds307s/regmap_v3.py (DOC_BASE /
//! DOC_BLOCKS / DOC_WINDOWS / DOC_IMAGES). The plain run of regmap_v3.py exits 1 with "DOCS docs/46 STALE" when a
//! generated row was hand-edited; rewrite: `python3 -I fpga/hds307s/regmap_v3.py --write-docs`. This used to be part of
//! fpga/verify/emit_check.sh, where it turned every RTL block's emit check red (R1 F1); the editors of docs/46 and the
//! MCU register users run these host tests. Host only (needs python3).

use std::path::PathBuf;
use std::process::Command;

#[test]
fn docs46_tables_current() {
    // CARGO_MANIFEST_DIR = <repo>/hds307s/mcu/app
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = manifest.join("../..");
    let out = Command::new("python3")
        .current_dir(&root)
        .args(["-I", "-B", "fpga/hds307s/regmap_v3.py"])
        .output()
        .expect("run python3 regmap_v3.py");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        out.status.success(),
        "regmap_v3.py failed ({:?}); rewrite docs/46 with `python3 -I fpga/hds307s/regmap_v3.py --write-docs`:\n{}",
        out.status.code(),
        text
    );
    assert!(text.contains("DOCS docs/46 tables current"), "docs/46 not compared:\n{}", text);
}
