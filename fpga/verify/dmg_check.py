"""Check of damage tables before a run: every damage of a .py file must find its text exactly once in the design source.

    python3 -I fpga/verify/dmg_check.py [TABLE or BLOCK ...]     run from the directory that holds fpga/

TABLE = a damages.tsv file, BLOCK = a directory name in fpga/verify/; without arguments every table there. Needs no
Amaranth. Damages of generated files (Verilog, include files) are only counted: they can be checked after an emit, which
the compile preflight of the build tools does. Prints "dmg_check <table>: <n> anchors, 0 bad" per table; exit 1 = a text was not found, or a
table has no damage. Format of the table: damage.py.
"""
import glob
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.dont_write_bytecode = True

import damage  # noqa: E402  (needs the path above)

rc = 0
tables = [a if os.path.isfile(a) else os.path.join(HERE, a, "damages.tsv") for a in sys.argv[1:]]
for path in tables or sorted(glob.glob(HERE + "/*/damages.tsv") + glob.glob(HERE + "/*damages.tsv")):
    if not os.path.isfile(path):
        sys.exit(f"no damage table {path}")
    rows, missed, generated = damage.rows(path), [], 0
    for number, (file, old, new, _, _, label) in enumerate(rows, 1):
        if not file.endswith(".py"):
            generated += 1
            continue
        file = file.removeprefix("fpga/hds307s/")
        with open(f"fpga/hds307s/{file}", encoding="utf-8") as f:
            why = damage.damaged(f.read(), file, old, new)[1]
        if why:
            missed.append(f"damage {number} ({label}): {why}")
    print(f"dmg_check {os.path.relpath(path)}: {len(rows) - generated} anchors, {len(missed)} bad"
          + (f" ({generated} damages of generated files not checked)" if generated else ""))
    for line in missed:
        print("  " + line)
    if missed or not rows:
        rc = 1
sys.exit(rc)
