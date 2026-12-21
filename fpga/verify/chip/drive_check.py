#!/usr/bin/env python3
"""Pad drive check (local or build host, light; run by the image packaging step, which is not in this tree yet - see
toolchain/README.md; docs/44): pad drive must be equal to or less than stock's, stock is the reference. Per ball of our
decoded package vs the stock decode (toolchain/ext/stock307): every driven ball (mode OUT / BI) has stock's IOTYPE and a
DRIVE <= stock's (decode names are not mA: compare only at equal IOTYPE), no SLEWRATE FAST where stock has none; a ball
stock does not drive passes only as listed in DRIVE_OK ("ball:IOTYPE:DRIVE ..." exact). Exit 1 on a breach.
Usage: drive_check.py STOCK/decoded.json OURS/decoded.json   (env DRIVE_OK)"""
import json
import os
import re
import sys

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../..")
sys.path.insert(0, os.path.join(ROOT, "toolchain"))
import prjeagle_env  # noqa: E402
DB_DIR = prjeagle_env.setup()            # TF-D17: the pinned prjeagle + its chip db (REFUSES at another commit)
from prjeagle import padtable as eg4_pins  # noqa: E402

pads = eg4_pins.load_pads(os.path.join(DB_DIR, "arch.txt"))
ok = {e.split(":")[0]: tuple(e.split(":")[1:]) for e in os.environ.get("DRIVE_OK", "").split()}


def table(path):
    """ball -> mode / iotype / drive / slew of the decode (prjeagle.padtable main's pad -> IOL site mapping)"""
    io, out = eg4_pins.io_settings(json.load(open(path))), {}
    for p in pads:
        m = re.match(r"p([lrtb])(\d+)([a-d])$", p["pad"])
        if m and p["ball"] not in ("-", ""):
            x, y = eg4_pins.SIDE_XY[m.group(1)](int(m.group(2)))
            s = io.get((x, y, "abcd".index(m.group(3))), {})
            out[p["ball"]] = dict(mode=s.get("MODE", ""), iotype=s.get("IOTYPE", ""), drive=s.get("DRIVE", ""),
                                  fast="FAST" in s.get("SLEWRATE", "").split("|"))
    return out


def mA(d):     # decode name value; a multi-valued field (bits shared, '4|8') counts as its largest
    return max(int(v) for v in d.split("|")) if d else 0


stock, ours = table(sys.argv[1]), table(sys.argv[2])
bad, n = [], 0
for ball, r in sorted(ours.items()):
    if r["mode"] not in ("OUT", "BI"):
        continue
    n += 1
    s = stock.get(ball, {})
    if s.get("drive"):
        if r["iotype"] != s["iotype"] or mA(r["drive"]) > mA(s["drive"]):
            bad.append("%s ours %s/%s > stock %s/%s" % (ball, r["iotype"], r["drive"], s["iotype"], s["drive"]))
        if r["fast"] and not s["fast"]:
            bad.append("%s ours SLEWRATE FAST, stock not" % ball)
    elif ok.get(ball) != (r["iotype"], r["drive"]):
        bad.append("%s driven, stock does not drive it (%s/%s not in DRIVE_OK)" % (ball, r["iotype"], r["drive"]))
for b in bad:
    print("DRIVE FAIL", b)
print("DRIVE<=stock: %d driven balls, %d above" % (n, len(bad)))
sys.exit(1 if bad else 0)
