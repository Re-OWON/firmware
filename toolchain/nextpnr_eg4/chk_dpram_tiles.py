#!/usr/bin/env python3
"""Placement check of a nextpnr result: MODE=DPRAM is ONE setting for both MSLICEs (slices 0 and 1) of a tile
(decoded TD builds: slice 1 of a DPRAM tile is always DPRAM too, empty or RAM; never logic or flip-flops), so in a
tile holding a DPRAM cell, slices 0/1 may hold nothing but DPRAM cells: no LUT4 / DFF bels (LUT0..3 / FF0..3) and no
non-DPRAM MSLICE. Violations are logic turned into RAM (HDS deep build: CH2 read mux -> one CH2 sub-stream lost).
Usage: chk_dpram_tiles.py ROUTED.json        exit 1 on a violation"""
import collections
import json
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
import prjeagle_env  # noqa: E402   TF-D18-REPOINT: the pinned prjeagle.bels (REFUSES at another commit)
sys.path.insert(0, prjeagle_env.check())
from prjeagle import bels  # noqa: E402


def main():
    r = json.load(open(sys.argv[1]))
    mods = r["modules"]
    mod = next((m for m in mods.values() if m.get("attributes", {}).get("top")), next(iter(mods.values())))
    tiles = collections.defaultdict(list)
    for name, c in mod["cells"].items():
        loc = bels.cell_bel_loc(c)
        kind_n = bels.bel_kind(loc[2]) if loc else None
        if kind_n:
            tiles[(loc[0], loc[1])].append((kind_n[0], kind_n[1], name, c))
    bad = n_dp = 0
    for (x, y), cells in sorted(tiles.items()):
        dp = [c for kind, n, _, c in cells if kind == "SLICE" and n < 2 and c["type"] == "EG_PHY_MSLICE"
              and str(c["parameters"].get("MODE", "")) == "DPRAM"]
        if not dp:
            continue
        n_dp += 1
        for kind, n, name, c in cells:
            if (kind in ("LUT", "FF") and n < 4) or (kind == "SLICE" and n < 2 and c not in dp):
                print("VIOLATION X%dY%d: %s%d %s (%s) in a DPRAM tile's MSLICE pair" % (x, y, kind, n, name, c["type"]))
                bad += 1
    print("chk_dpram_tiles: %d DPRAM tiles, %d violations -> %s" % (n_dp, bad, "FAIL" if bad else "PASS"))
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
