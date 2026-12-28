#!/usr/bin/env python3
"""Global-clock driver list of our own decoded bitstream (prjeagle.netlist --out dir), for the
--gclk option of prjeagle.verilog when the flow writes the netlist for timing. A net is global when
one of its decoded arcs sits in a gclk_ctmux tile (centre mux of the global network). The list comes
from our image: a list read from another image wraps our pad net in a fake EG_PHY_GCLK and the
timing run is void. Usage: gclk_from_nl.py NL_DIR OUT.json
Limits of the list and the cap of 16 global nets per chip half: chip/README.md."""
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
