"""Check of damage tables before a run: every damage of a .py file must find its text exactly once
in the design source (table format: fpga/common/verify/README.md, "Damages").
    python3 -I fpga/common/verify/dmg_check.py [TABLE or BLOCK ...]     (from the directory with fpga/)
TABLE = a damages.tsv file, BLOCK = the directory name of a bench; without arguments every table of
fpga/<package>/verify/. Needs no Amaranth. Damages of generated files (Verilog, include files) are only counted; the
compile preflight of the build tools checks them after an emit. Prints "dmg_check <table>: <n>
anchors, 0 bad" per table; exit 1 = a text was not found, or a table has no damage."""
import glob
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.dont_write_bytecode = True

import damage  # noqa: E402  (needs the path above)
from module_path import module_path  # noqa: E402



def tables(name):
    """the damage tables of all benches with this name (a pattern): <name>damages.tsv"""
    return sorted(glob.glob(f"fpga/*/verify/{name}damages.tsv"))


rc = 0
paths = []
for arg in sys.argv[1:]:
    paths += [arg] if os.path.isfile(arg) else tables(arg + "/") or sys.exit(f"no damage table {arg}")
for path in paths or sorted(tables("*/") + tables("*")):
    rows, missed, generated = damage.rows(path), [], 0
    for number, (file, old, new, _, _, label) in enumerate(rows, 1):
        if not file.endswith(".py"):
            generated += 1
            continue
        try:
            with open(module_path("fpga", path, file), encoding="utf-8") as f:
                why = damage.damaged(f.read(), file, old, new)[1]
        except FileNotFoundError as error:
            why = str(error)
        if why:
            missed.append(f"damage {number} ({label}): {why}")
    print(f"dmg_check {os.path.relpath(path)}: {len(rows) - generated} anchors, {len(missed)} bad"
          + (f" ({generated} damages of generated files not checked)" if generated else ""))
    for line in missed:
        print("  " + line)
    if missed or not rows:
        rc = 1
sys.exit(rc)
