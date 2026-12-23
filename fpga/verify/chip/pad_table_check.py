#!/usr/bin/env python3
"""Pad electrical gate (build host, light; called by chip/pnr.sh per seed):
the run's IOL electrical terms (<run>/decoded.json = the eg4_bitgen term list, read with
prjeagle.padtable io_settings) equal the own pad table fpga/hds307s/pins.py pad_table() per ball.
Needs the build tools beside the design: toolchain/prjeagle_env.py (the decoder prjeagle) and toolchain/data/pins.csv (package
pins of the chip with the net names of the board). A tree without them can run neither the check nor its --selftest.
Ball -> IOL site: pins.csv pad column P<side><n><letter> (prjeagle.padtable SIDE_XY: l x=0 y=n, r x=40 y=n,
t x=n y=71, b x=n y=0; letter A..D = IOL0..3); net -> ball: pins.csv net column (the pins.txt flow_build.sh writes).
Expected keys per ball: MODE + every PAD_KEYS value != UNSET, PULLUP included: eg4_bitgen keeps the cell's PULLMODE
term. A bit decode (<run>/tiles/decoded.json, prjeagle.unpack_fast) has no PULLUP term (in no TD db
expression, pins.py H-pad-pullup) and is not this checker's input. Compared keys: MODE + PAD_KEYS; register / mux keys (TSMUX, *DFFMODE,
*DDRMODE, ...) are not electrical and not compared. A decoded IOL with an electrical term outside the expected balls FAILS.
--damage NET:KEY=VAL alters one table value before the compare (damage case; must FAIL on a passing run).
--selftest: synthetic decode built from the table (encoding = prjeagle.padtable io_settings regex 'PROPERTY(IOL<n>.<key>,<val>)'
on 'iol_*' tiles) -> PASS; one table value altered -> FAIL; one extra electrical term -> FAIL.
Last line PAD_TABLE_CHECK PASS|FAIL.
Usage: pad_table_check.py DECODED.json [--damage NET:KEY=VAL] | --selftest"""
import argparse
import csv
import json
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.join(HERE, "../../..")
sys.path.insert(0, os.path.join(ROOT, "fpga"))
sys.path.insert(0, os.path.join(ROOT, "toolchain"))
try:
    import prjeagle_env  # noqa: E402
except ImportError:
    sys.exit("pad_table_check: toolchain/prjeagle_env.py is missing, the build tools are not in this tree")
from hds307s.pins import PAD_KEYS, UNSET, pad_table  # noqa: E402
sys.path.insert(0, prjeagle_env.check())      # the pinned prjeagle (REFUSES at another commit)
from prjeagle.padtable import SIDE_XY, io_settings  # noqa: E402

ELEC_KEYS = ("MODE",) + PAD_KEYS


def pad_site(pad):
    m = re.fullmatch(r"P([LRTB])(\d+)([A-D])", pad.upper())
    if not m:
        return None
    x, y = SIDE_XY[m[1].lower()](int(m[2]))
    return x, y, "ABCD".index(m[3])


def ball_sites():
    """(ball -> (x, y, iol), net -> ball) from pins.csv"""
    site, net_ball = {}, {}
    for r in csv.DictReader(open(os.path.join(ROOT, "toolchain/data/pins.csv"))):
        k = pad_site(r["pad"])
        if not k:
            continue
        site[r["ball"].upper()] = k
        if r["net"]:
            net_ball[r["net"]] = r["ball"].upper()
    return site, net_ball


def expected_rows(damage=None):
    """ball -> table row (net, MODE, PAD_KEYS) per ball of the pad table"""
    table = pad_table()
    if damage:
        net, kv = damage.split(":", 1)
        k, v = kv.split("=", 1)
        if net not in table or k not in ELEC_KEYS:
            raise SystemExit("pad_table_check: --damage %r: unknown net or key" % damage)
        table[net] = dict(table[net], **{k: v})
    site, net_ball = ball_sites()
    rows = {}
    for net, row in table.items():
        if net not in net_ball:
            raise SystemExit("pad_table_check: net %s has no ball in toolchain/data/pins.csv" % net)
        rows[net_ball[net]] = dict(row, net=net)
    for b in rows:
        if b not in site:
            raise SystemExit("pad_table_check: ball %s has no P<side><n><letter> pad in toolchain/data/pins.csv" % b)
    return rows, site


def want_terms(row):
    return {k: row[k] for k in ELEC_KEYS if row[k] != UNSET}


def check(decoded, damage=None):
    rows, site = expected_rows(damage)
    io = io_settings(decoded)
    bad, used = [], set()
    for ball, row in sorted(rows.items()):
        k = site[ball]
        used.add(k)
        got = {p: v for p, v in io.get(k, {}).items() if p in ELEC_KEYS}
        want = want_terms(row)
        if got != want:
            bad.append("%s %s x%dy%d.%d: decoded %s != table %s" % (ball, row["net"], k[0], k[1], k[2],
                                                                     sorted(got.items()), sorted(want.items())))
    for k, s in sorted(io.items(), key=str):
        if k[2] == "arcs" or k in used:
            continue
        extra = {p: v for p, v in s.items() if p in ELEC_KEYS}
        if extra:
            bad.append("x%dy%d.%d: electrical terms %s on a ball outside the table" % (k[0], k[1], k[2], sorted(extra.items())))
    print("pad_table_check: %d balls (table), %d decoded IOL sites, %d mismatches%s"
          % (len(rows), sum(1 for k in io if k[2] != "arcs"), len(bad),
             " (damage %s)" % damage if damage else ""))
    for b in bad[:12]:
        print("  " + b)
    return not bad


def synth_decoded():
    """decoded.json tiles carrying exactly the table's expected terms (prjeagle.padtable io_settings input format)."""
    rows, site = expected_rows()
    tiles = {}
    for ball, row in rows.items():
        x, y, n = site[ball]
        t = tiles.setdefault("x%dy%d" % (x, y), {"type": "iol_synth", "x": x, "y": y, "terms": []})
        t["terms"] += ["PROPERTY(IOL%d.%s,%s)" % (n, k, v) for k, v in sorted(want_terms(row).items())]
        t["terms"].append("PROPERTY(IOL%d.TSMUX,0)" % n)   # non-electrical key: ignored
    return tiles


def selftest():
    ok = True
    dec = synth_decoded()
    cases = [("clean", None, True), ("DRIVE altered", "out0:DRIVE=8", False), ("MODE altered", "out2:MODE=BI", False),
             ("PULLMODE altered", "exmc_ne0:PULLMODE=NONE", False), ("SRMODE altered", "adc_d0:SRMODE=-", False)]
    for name, dmg, want in cases:
        r = check(dec, dmg)
        print("selftest %s: %s (want %s)" % (name, r, want))
        ok &= r == want
    extra = json.loads(json.dumps(dec))
    extra["x99y99"] = {"type": "iol_synth", "x": 99, "y": 99, "terms": ["PROPERTY(IOL0.IOTYPE,LVCMOS33)"]}
    r = check(extra)
    print("selftest extra electrical site: %s (want False)" % r)
    ok &= not r
    nopull = {n: dict(t, terms=[x for x in t["terms"] if "PULLMODE,PULLUP" not in x]) for n, t in dec.items()}
    r = check(nopull)
    print("selftest PULLUP term dropped: %s (want False)" % r)
    ok &= not r
    return ok


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("decoded", nargs="?")
    ap.add_argument("--damage")
    ap.add_argument("--selftest", action="store_true")
    a = ap.parse_args()
    if a.selftest:
        ok = selftest()
    elif a.decoded:
        ok = check(json.load(open(a.decoded)), a.damage)
    else:
        raise SystemExit(__doc__)
    print("PAD_TABLE_CHECK %s" % ("PASS" if ok else "FAIL"))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
