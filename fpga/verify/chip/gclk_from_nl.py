#!/usr/bin/env python3
"""Global-clock driver list of our own decoded bitstream (prjeagle.netlist --out dir), for prjeagle.verilog --gclk (build host,
called by chip/flow_build.sh). A net is global when one of its decoded arcs sits in a gclk_ctmux tile (centre mux of the
global network). The list comes from our image, not from the stock one (a stock list wraps our pad net in a fake
EG_PHY_GCLK and the timing run is void).
Known limits (a missed global = no list entry: the PLL / pad domain timing is void; a non-OUTS fabric clock is untimed
either way, simulation is its check):
- the decoder adds a VTK0 arc only for HSPXnL/R: a VTK0 clock used only in x=16 (VPBX) has no arc here;
- a pad GCLK whose only load is the PLL refclk arm is refused by the fork (eg4.cc pack_gclk); the TD reference
  g1g_T7_x40y71 lists its pad GCLK with fabric loads (10 fabric clocks + pll2).
The cap is 16 global nets PER CHIP HALF (ctmux x16y18/19 = rows 0-35, x16y54/55 = rows 36-71; track numbers reused per
half = separate wires; ../docs/08 'Global clocks'), so a chip-wide count > 16 is legal when each half <= 16.
usage: gclk_from_nl.py NL_DIR OUT.json"""
import json, sys
nl, out = sys.argv[1], sys.argv[2]
nets = json.load(open(nl + "/nets.json"))
half = {"lower": set(), "upper": set()}
for t, dst, src, nid in json.load(open(nl + "/arcs.json")):
    if nid and t.startswith("gclk_ctmux"):
        half["lower" if int(t.rsplit("y", 1)[1]) < 36 else "upper"].add(nid)
glob = half["lower"] | half["upper"]
drv = sorted("%s.%s" % tuple(nets[n]["drivers"][0][:2]) for n in glob if nets[n]["drivers"])
if len(drv) != len(glob) or max(len(v) for v in half.values()) > 16:
    sys.exit("GCLK FAIL: %d global nets (lower %d, upper %d), %d with a driver (max 16 per half)"
             % (len(glob), len(half["lower"]), len(half["upper"]), len(drv)))
json.dump(drv, open(out, "w"))
print("GCLK %d drivers (lower %d, upper %d): %s" % (len(drv), len(half["lower"]), len(half["upper"]), " ".join(drv)))
