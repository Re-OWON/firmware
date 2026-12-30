#!/usr/bin/env python3
"""Test of the check that bounds the clock crossings: a pair that needs a path (`sync+`) fails on an
analysis text without it (a cut cross.txt, an analyzer that died after the first pairs), passes with
a path that ends in a synchroniser; plain `sync` still passes without a path. The line shape is the
CROSS line of the prjeagle analyzer (`CROSS a -> b inst pin d net q .. data .. capture clk .. delta
..`); the netlist has instances of the shape EG_* name (.pin(net)), which the check reads. Usage:
python3 -I fpga/common/flow/cross_bound_test.py; last line cross_bound_test: PASS|FAIL"""
import os
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
NETLIST = """module hds (input clk_lcd, input clk_core);
  EG_LOGIC_SLICE src (.clk(clk_lcd), .q(dnet));
  EG_LOGIC_SLICE s1 (.clk(clk_core), .mi(dnet), .q(m1));
  EG_LOGIC_SLICE s2 (.clk(clk_core), .mi(m1), .q(o));
endmodule
"""
PATH = "CROSS clk_lcd -> clk_core  s1  mi[0]  d dnet  q m1  data 1.000  capture clk 0.500  delta 0.500\n"
OTHER = "CROSS clk_core -> clk_lcd  src  mi[0]  d dnet  q m1  data 1.000  capture clk 0.500  delta 0.500\n"


def run(tmp, cross, bound):
    paths = [os.path.join(tmp, n) for n in ("cross.txt", "hds.v", "dec.sdf")]
    for p, text in zip(paths, (cross, NETLIST, "")):
        open(p, "w").write(text)
    r = subprocess.run([sys.executable, os.path.join(HERE, "cross_bound.py"), *paths, "clk_lcd=clk_core:" + bound],
                       capture_output=True, text=True)
    return r.returncode, (r.stdout.strip().splitlines() or [r.stderr.strip()[-80:]])[-1]


def main():
    cases = [("sync+ without a path", OTHER, "sync+", 1), ("sync+ with an empty text", "", "sync+", 1),
             ("sync+ with a synchroniser path", PATH, "sync+", 0), ("sync without a path", OTHER, "sync", 0)]
    bad = []
    with tempfile.TemporaryDirectory() as tmp:
        for name, cross, bound, want in cases:
            rc, last = run(tmp, cross, bound)
            print("%s %-34s rc %d  %s" % ("ok  " if rc == want else "FAIL", name, rc, last))
            if rc != want:
                bad.append(name)
    print("cross_bound_test: %s" % ("FAIL" if bad else "PASS"))
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
