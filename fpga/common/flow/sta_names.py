#!/usr/bin/env python3
"""Name the STA endpoints of a free-placement chip run (run per seed by the chip flow).
prjeagle.sta.analyze writes slice / BRAM sites (x18y1_s2 mi[1], emb_x32y63_0 ...); the register name
of a site comes from routed.json (NEXTPNR_BEL of the per-BEL cells: slice S pin index k = FF(2S+k)).
Prints per clock: endpoints, failing, then the worst endpoints grouped by register name without the
bit index.
    sta_names.py ROUTED.json STA.tsv [TOP]
HYPOTHESIS: slice S pin index k is FF(2S+k); a run whose worst endpoint carries the register name
of the critical path nextpnr reports would prove it."""
import json
import os
import re
import sys
from collections import OrderedDict

rf, tf = sys.argv[1:3]
top = int(sys.argv[3]) if len(sys.argv) > 3 else 8
mod = [m for m in json.load(open(rf))["modules"].values() if m.get("attributes", {}).get("top")][0]
bitname = {}
# readable name per net bit: no '$' first, then shortest
for nn, n in mod["netnames"].items():
    for i, b in enumerate(n["bits"]):
        nm = nn if len(n["bits"]) == 1 else "%s[%d]" % (nn, i)
        old = bitname.get(b)
        if old is None or (old.startswith("$"), len(old)) > (nm.startswith("$"), len(nm)):
            bitname[b] = nm
bel = {}
for cn, c in mod["cells"].items():
    b = c.get("attributes", {}).get("NEXTPNR_BEL", "")
    if b:
        bel[b] = (cn, c)


def name(inst, pin):
    m = re.match(r"^x(\d+)y(\d+)_s(\d)$", inst)
    if m:
        x, y, s = (int(v) for v in m.groups())
        k = re.search(r"\[(\d+)\]", pin)
        ffs = [2 * s + int(k.group(1))] if k else [2 * s, 2 * s + 1]
        out = []
        for f in ffs:
            c = bel.get("X%dY%d/FF%d" % (x, y, f))
            if c and c[1]["connections"].get("Q"):
                out.append(bitname.get(c[1]["connections"]["Q"][0], c[0]))
        return "|".join(out) or "?" + inst
    m = re.match(r"^emb_x(\d+)y(\d+)", inst)
    if m:
        cs = [cn for b, (cn, c) in bel.items() if b.startswith("X%sY%s/" % m.groups()) and c["type"] != "LUT4"]
        return "BRAM:" + ",".join(cs[:2]) if cs else "?" + inst
    return "?" + inst


rows = [ln.rstrip("\n").split("\t") for ln in open(tf) if ln.strip()]
if not rows:
    print("STA_NAMES FAILED: empty %s" % tf)
    sys.exit(1)
doms = OrderedDict()
for r in rows:
    doms.setdefault(r[1], []).append(r)
# PLLs placed on other sites than the reference decode's put its clock names on the wrong nets: e.g.
# 59 cap125 endpoints and "0 failing" = a void STA, never a timing closure. So the domains are named
# by their decoded names at the PLACED site (the PLL check writes sta_domains.json next to
# routed.json), with no fallback to fixed names: both files are required, and every domain needs
# >= half as many endpoints as cell inputs on its PLL output (sta_loads.json; a void run had 59
# endpoints for ~8000 loads, real runs >= 1.2x)
dm_f, ld_f = (os.path.join(os.path.dirname(rf), f) for f in ("sta_domains.json", "sta_loads.json"))
if not (os.path.exists(dm_f) and os.path.exists(ld_f)):
    print("STA_NAMES VOID: %s / %s missing (pll_post.py writes them)" % (dm_f, ld_f))
    sys.exit(1)
dm, ld = json.load(open(dm_f)), json.load(open(ld_f))
void = [(d, n) for d in dm for n in [sum(len(doms.get(x, ())) for x in dm[d])] if n < ld.get(d, 1) / 2 or n == 0]
for d, n in void:
    print("STA_NAMES VOID: %s %s has %d endpoints for %s loads (< half: clock names not mapped)" % (d, dm[d], n, ld.get(d)))
# label = our domain (sta_domains.json inverse); the decoded name is the name that the vendor
# tool gives the clock AT the placed site (e.g. clk_10m = pll0 c0 = our cap125 when pll0 sits at
# X40Y0), kept in brackets
ours = {x: d for d, xs in dm.items() for x in xs}
for dom, rs in doms.items():
    rs.sort(key=lambda r: float(r[0]))
    print("%s [%s]: %d endpoints, %d failing, worst slack %s ns"
          % (ours.get(re.sub(r" @.*", "", dom), "?"), dom, len(rs), sum(float(r[0]) < 0 for r in rs), rs[0][0]))
    seen = OrderedDict()
    for r in rs:
        reg = re.sub(r"\[\d+\]", "", name(r[2], r[3]))
        if reg not in seen:
            seen[reg] = r
        if len(seen) >= top:
            break
    for reg, r in seen.items():
        print("  slack %7s data %7s  %s %s  %s" % (r[0], r[4], r[2], r[3], reg[:110]))
sys.exit(1 if void else 0)
