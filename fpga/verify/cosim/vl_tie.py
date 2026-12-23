#!/usr/bin/env python3
"""Cosim tie pass (light; called by cosim/build.sh): Verilator is 2-state, so toolchain/sim/eg4_prims.v
reads an open pin through `EG4_Z` = 0 there (the iverilog tbs see 1'bz). An open DFF CE (keep_reg, eg4.py: CE / SR open =
the OPEN-1 rule) then never loads: iverilog ff_q=1, Verilator ff_q=0 -> every keep_reg copy stuck at 0 in the cosim
(e.g. the boot record is lost). This pass ties the
open DFF pins to their open-pin value (CE 1 = enabled, SR 0 = no reset; eg4_prims.v DFF) in the Verilator copy only;
the netlist / synthesis keeps the pins open. MULT18 open sourcea/b/acin/bcin: same product in both (probe p=15), untouched.
Usage: vl_tie.py IN.v OUT.v  (prints the tie count)"""
import re
import sys

src = open(sys.argv[1]).read()
OPEN = {"CE": "1'b1", "SR": "1'b0"}
n = 0


def tie(m):
    global n
    body = m.group(2)
    add = ["." + p + "(" + v + ")" for p, v in OPEN.items() if not re.search(r"\.%s\s*\(" % p, body)]
    n += len(add)
    return m.group(1) + body + "".join(",\n    " + a for a in add) + m.group(3)


# DFF #( params ) name ( ports );  -- the port list closes with "\n  );" in the Amaranth/yosys emit
out = re.sub(r"(\n\s*DFF\s*#\((?:.|\n)*?\)\s*[\\\w$.\[\]]+\s*\()((?:.|\n)*?)(\n\s*\);)", tie, src)
# one name per clock bit: `posedge clk[0]` next to `posedge core_clk` (= clk[0] through a port) makes Verilator schedule the same edge
# as two unrelated clocks, which splits the clocked code and its combinational logic
nclk = 0


def clk_net(mod):
    global nclk
    text, nets = mod.group(0), {}
    text = re.sub(r"posedge ((?:\\\S+ |\w+))\s*\[(\d+)\]", lambda m: "posedge " + nets.setdefault((m[1], m[2]), "vl_tie_clk%d" % len(nets)), text)
    nclk += len(nets)
    for (sig, b), n in nets.items():           # the net goes right behind the declaration of its vector
        text = re.sub(r"(\n  wire \[\d+:\d+\] " + re.escape(sig) + r"\s*;)", lambda m: "%s\n  wire %s = %s[%s];" % (m[1], n, sig, b), text, count=1)
    return text


out = re.sub(r"^module (?:.|\n)*?^endmodule", clk_net, out, flags=re.M)
print("vl_tie: %d clock bit nets" % nclk)
open(sys.argv[2], "w").write(out)
print("vl_tie: %d open DFF pins tied (%d DFF instances)" % (n, len(re.findall(r"\n\s*DFF\s*#\(", src))))
