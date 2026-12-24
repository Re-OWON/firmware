//! The generated register tables in the register doc must match the register map generator
//! (regmap_v3.py: DOC_BASE / DOC_BLOCKS / DOC_WINDOWS / DOC_IMAGES). The plain run of the
//! generator exits 1 with a STALE message when a generated row was hand-edited; rewrite with its
//! `--write-docs` option. The editors of the register doc and the MCU register users run these
//! host tests. Host only (needs python3).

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
