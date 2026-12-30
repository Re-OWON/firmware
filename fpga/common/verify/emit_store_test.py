#!/usr/bin/env python3
"""Host test of fpga/scope/emit_store.py (standard library, any cwd).
Fault it catches: an image built from the stored Verilog of another board, whose outputs would then
be on the inputs of this one. A small store made for one board serves that board only, and no
folder name of it is one of the other board.
Last line EMIT_STORE_TEST PASS|FAIL, exit code 0|1."""
import os
import subprocess
import sys
import tempfile

FPGA = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../..")
MAKE = """
folder = os.path.join(store, s.key("top"))
os.makedirs(folder)
for path, text in ((os.path.join(folder, "top.v"), "x"), (os.path.join(store, s.SOURCE), s.source_sum())):
    with open(path, "w") as f:
        f.write(text + "\\n")
names = [s.key("top") + "/top.v", s.SOURCE]
with open(os.path.join(store, s.SUMS), "w") as f:
    f.writelines("%s  %s\\n" % (s.file_sum(os.path.join(store, n)), n) for n in names)
print(s.key("top"))
"""
TAKE = 'print(s.key("top"), s.take(store, s.key("top"), store + "/out"))'


def run(board, code, store):
    """what `code` prints with the store module `s` of a board"""
    head = "import os, sys\nsys.path.insert(0, sys.argv[1])\nfrom scope import emit_store as s\nstore = sys.argv[2]\n"
    return subprocess.run([sys.executable, "-B", "-c", head + code, FPGA, store], env=dict(os.environ, HDS_BOARD=board),
                          check=True, capture_output=True, text=True).stdout.split()


with tempfile.TemporaryDirectory() as tmp:
    made = run("hds307s", MAKE, tmp + "/store")
    same, other = run("hds307s", TAKE, tmp + "/store"), run("hds2102_ls", TAKE, tmp + "/store")
good = same == made + ["True"] and other[1] == "False" and other[0] != made[0]
print("made %s, same board %s, other board %s" % (made, same, other))
print("EMIT_STORE_TEST " + ("PASS" if good else "FAIL"))
sys.exit(0 if good else 1)
