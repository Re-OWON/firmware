#!/usr/bin/env python3
"""Ties the open pins of the DFF cells in the Verilator copy of the emitted top. Usage: vl_tie IN.v
OUT.v; prints the number of tied pins. The chip reads an open clock enable as 1 and an open reset as
0, and so does iverilog with toolchain/sim/eg4_prims.v. Verilator has no z state: an open enable
would read 0 there, and a register such as keep_reg of hds307s.eg4 would never load. So CE gets 1
and SR gets 0 here; the netlist for synthesis keeps the pins open. Open source and cascade pins of
the multiplier cell MULT18 give the same product in both simulators and are left as they are. The
second pass gives each clock bit one name."""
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
# one name per clock bit: `posedge clk[0]` next to `posedge core_clk` (= clk[0] through a port)
# makes Verilator schedule the same edge as two unrelated clocks, which splits the clocked code and
# its combinational logic
nclk = 0


def clk_net(mod):
    global nclk
    text, nets = mod.group(0), {}
    text = re.sub(r"posedge ((?:\\\S+ |\w+))\s*\[(\d+)\]", lambda m: "posedge " + nets.setdefault((m[1], m[2]), "vl_tie_clk%d" % len(nets)), text)
    nclk += len(nets)
    # the net goes right behind the declaration of its vector
    for (sig, b), n in nets.items():
        text = re.sub(r"(\n  wire \[\d+:\d+\] " + re.escape(sig) + r"\s*;)", lambda m: "%s\n  wire %s = %s[%s];" % (m[1], n, sig, b), text, count=1)
    return text


out = re.sub(r"^module (?:.|\n)*?^endmodule", clk_net, out, flags=re.M)
print("vl_tie: %d clock bit nets" % nclk)
open(sys.argv[2], "w").write(out)
print("vl_tie: %d open DFF pins tied (%d DFF instances)" % (n, len(re.findall(r"\n\s*DFF\s*#\(", src))))
