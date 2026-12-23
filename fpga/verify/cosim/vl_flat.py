#!/usr/bin/env python3
"""Flat word-level netlist of the emitted top for vl_gate.py (cosim model only).   vl_flat.py TOP_VL.v PRIMS.v OUT.json
TOP_VL.v = vl_tie.py output, PRIMS.v = toolchain/sim/eg4_prims.v. Needs yosys (YOSYS, default `yosys`; about 1 s).
Two rewrites make yosys fast and exact, each with a check that stops the build when it does not hold:
- memory words with a 0 start value are dropped (Verilator starts a memory at 0; 100000 initial assignments cost yosys 100 s);
- the primitives' INIT parameters are dropped: every block RAM of the top must start at 0;
- yosys has no `pullup`: the open source pins of EG_PHY_MULT18 are tied to 1 (their open value); no instance may connect them."""
import os
import re
import subprocess
import sys

USED = ("DFF", "EG_PHY_BRAM32K", "EG_PHY_MULT18")


def need(ok, what):
    if not ok:
        raise SystemExit("vl_flat: " + what)


def strip_top(s):
    other = set(re.findall(r"^\s*((?:EG_|DFF)\w*) #?\(", s, re.M)) - set(USED)
    need(not other, "primitives not handled here: %s" % sorted(other))
    need(not re.search(r"\.INIT_\w+\(256'h(?!0+\))", s), "a block RAM has a start value other than 0")
    s = re.sub(r"\n\s*\.INIT_\w+\(256'h0+\),?", "", s)
    s = re.sub(r",(\s*\)\s*\\?\w)", r"\1", s)               # a comma left at the end of a parameter list
    zero = lambda m: re.sub(r"\n    (?:\\\S+ |\w+)\s*\[\d+\] = \d+'[hd]0+;", "", m[0])
    return re.sub(r"\n  initial begin\n(?:    [^\n]*\n)*  end", zero, s)


def strip_prims(p, top):
    out = p[: p.index("module eg4_cfg")]
    for m in USED:
        i = p.index("module %s " % m)
        t = p[i : p.index("endmodule", i)] + "endmodule\n"
        t = re.sub(r"\n\s*(?:parameter \[255:0\] INIT_\w+ =|localparam \[32767:0\] INIT_ALL)[^;]*;", "", t)
        t = re.sub(r"\n\s*initial for \(k = 0[^;]*;[^;]*;[^)]*\) mem\[k\] = [^;]*;", "", t)
        need(not re.search(r"INIT_ALL|parameter \[255:0\]|mem\[k\]", t), "%s still uses its INIT parameters" % m)
        if m == "EG_PHY_MULT18":
            need(".sourcea(" not in top and ".sourceb(" not in top, "an EG_PHY_MULT18 connects sourcea / sourceb")
            t, a = re.subn(r"\n\s*pullup \(sourcea\); pullup \(sourceb\);", "", t)
            t, b = re.subn(r"`EG4_Z\((source[ab])\) \? 1'b1 : \1", "1'b1", t)
            need((a, b) == (1, 2), "the source pins of EG_PHY_MULT18 are written differently now")
        need(not re.search(r"^\s*pullup\s*\(", t, re.M), "%s has a pullup" % m)
        out += t
    return out


def main():
    top, prims, out = sys.argv[1:4]
    src = open(top).read()
    a, b = out + ".top.v", out + ".prims.v"
    open(a, "w").write(strip_top(src))
    open(b, "w").write(strip_prims(open(prims).read(), src))
    cmd = ("read_verilog %s; read_verilog -DVERILATOR=1 %s; hierarchy -top top; proc -noopt; flatten; opt_expr; opt_clean; "
           "memory_collect; opt_dff -simple-dffe; opt_clean; write_json %s") % (a, b, out)
    r = subprocess.run([os.environ.get("YOSYS", "yosys"), "-q", "-p", cmd], capture_output=True, text=True)
    need(r.returncode == 0, "yosys: " + (r.stderr or r.stdout)[-600:])


main()
