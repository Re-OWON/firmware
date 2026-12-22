#!/usr/bin/env python3
"""Pad electrical gate (STOCK-CFG-OWN D8; build host, light; called by chip/pnr.sh per seed and toolchain/package/s7pkg.sh):
the run's IOL electrical terms (pnr.sh / s7pkg.sh: <run>/decoded.json = the eg4_bitgen.py term list, read with
prjeagle.padtable io_settings) equal the own pad table fpga/hds307s/pins.py pad_table() per ball. Replaces the stock-copy stat gates (bitgen.log 'ELEC: ...', pins_pull_check.py,
elec_probe_ok.py).
Ball -> IOL site: toolchain/data/pins.csv pad column P<side><n><letter> (prjeagle.padtable SIDE_XY: l x=0 y=n, r x=40 y=n,
t x=n y=71, b x=n y=0; letter A..D = IOL0..3); net -> ball: pins.csv net column (the pins.txt flow_build.sh writes).
Expected keys per ball: MODE + every PAD_KEYS value != UNSET, PULLUP included: eg4_bitgen.py keeps the cell's PULLMODE
term (bitgen_pads_test.py case 2). A bit decode (<run>/tiles/decoded.json, prjeagle.unpack_fast) has no PULLUP term (in no TD db
expression, pins.py H-pad-pullup) and is not this checker's input. Compared keys: MODE + PAD_KEYS; register / mux keys (TSMUX, *DFFMODE,
*DDRMODE, ...) are not electrical and not compared. A decoded IOL with an electrical term outside the expected balls FAILS.
--probe (unit-test images: pnr.sh HDS_REDUCED=1, s7pkg.sh PKG_NOMODE_PROBE=1): fpga/hds307s/probe.py probe_pins() balls
too, as pins_elec.py writes them (MODE IN, IOTYPE, PULLMODE); their sites (not in pins.csv) from the TD pad table
(--db, default = arch.txt of the prjeagle chip db = chip/flow_build.sh $DB_DIR/arch.txt; prjeagle.padtable load_pads, package prjeagle.chipfacts.PACKAGE).
--damage NET:KEY=VAL alters one table value before the compare (damage case; must FAIL on a passing run).
--selftest: synthetic decode built from the table (encoding = prjeagle.padtable io_settings regex 'PROPERTY(IOL<n>.<key>,<val>)'
on 'iol_*' tiles) -> PASS; one table value altered -> FAIL; one extra electrical term -> FAIL; with and without --probe.
Last line PAD_TABLE_CHECK PASS|FAIL.
Usage: pad_table_check.py DECODED.json [--probe [--db DECRYPTED.txt]] [--damage NET:KEY=VAL] | --selftest [--db ..]"""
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
import prjeagle_env  # noqa: E402
from hds307s.pins import PAD_KEYS, UNSET, pad_table  # noqa: E402
sys.path.insert(0, prjeagle_env.check())      # TF-D17: the pinned prjeagle (REFUSES at another commit)
from prjeagle.padtable import SIDE_XY, io_settings, load_pads  # noqa: E402

DB = os.path.join(prjeagle_env.db_dir(), "arch.txt")      # the pad table = the "architecture" table of the prjeagle chip db

ELEC_KEYS = ("MODE",) + PAD_KEYS


def pad_site(pad):
    m = re.fullmatch(r"P([LRTB])(\d+)([A-D])", pad.upper())
    if not m:
        return None
    x, y = SIDE_XY[m[1].lower()](int(m[2]))
    return x, y, "ABCD".index(m[3])


def ball_sites(db=None):
    """(ball -> (x, y, iol), net -> ball) from toolchain/data/pins.csv; db: + every ball of the TD pad table (pins.csv
    rows win; a differing site FAILS loudly)."""
    site, net_ball = {}, {}
    for r in csv.DictReader(open(os.path.join(ROOT, "toolchain/data/pins.csv"))):
        k = pad_site(r["pad"])
        if not k:
            continue
        site[r["ball"].upper()] = k
        if r["net"]:
            net_ball[r["net"]] = r["ball"].upper()
    if db:
        for p in load_pads(db):
            k = pad_site(p["pad"])
            if not k or p["ball"] in ("-", ""):
                continue
            if site.setdefault(p["ball"], k) != k:
                raise SystemExit("pad_table_check: ball %s: pins.csv site %s != TD pad table %s" % (p["ball"], site[p["ball"]], k))
    return site, net_ball


def expected_rows(probe, damage=None, db=DB):
    """ball -> table row (net, MODE, PAD_KEYS) for the image; probe rows as pins_elec.py writes them."""
    table = pad_table()
    if damage:
        net, kv = damage.split(":", 1)
        k, v = kv.split("=", 1)
        if net not in table or k not in ELEC_KEYS:
            raise SystemExit("pad_table_check: --damage %r: unknown net or key" % damage)
        table[net] = dict(table[net], **{k: v})
    site, net_ball = ball_sites(db if probe else None)
    rows = {}
    for net, row in table.items():
        if net not in net_ball:
            raise SystemExit("pad_table_check: net %s has no ball in toolchain/data/pins.csv" % net)
        rows[net_ball[net]] = dict(row, net=net)
    if probe:
        from hds307s.probe import probe_pins  # noqa: E402
        for port, ball, iotype, pull in probe_pins():
            if ball.upper() in rows:
                raise SystemExit("pad_table_check: probe ball %s is a design pin" % ball)
            rows[ball.upper()] = dict({k: UNSET for k in PAD_KEYS}, net=port, MODE="IN", IOTYPE=iotype, PULLMODE=pull)
    for b in rows:
        if b not in site:
            raise SystemExit("pad_table_check: ball %s has no P<side><n><letter> pad in toolchain/data/pins.csv" % b)
    return rows, site


def want_terms(row):
    return {k: row[k] for k in ELEC_KEYS if row[k] != UNSET}


def check(decoded, probe, damage=None, db=DB):
    rows, site = expected_rows(probe, damage, db)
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
    print("pad_table_check: %d balls (%s), %d decoded IOL sites, %d mismatches%s"
          % (len(rows), "table + probe" if probe else "table", sum(1 for k in io if k[2] != "arcs"), len(bad),
             " (damage %s)" % damage if damage else ""))
    for b in bad[:12]:
        print("  " + b)
    return not bad


def synth_decoded(probe, db=DB):
    """decoded.json tiles carrying exactly the table's expected terms (prjeagle.padtable io_settings input format)."""
    rows, site = expected_rows(probe, db=db)
    tiles = {}
    for ball, row in rows.items():
        x, y, n = site[ball]
        t = tiles.setdefault("x%dy%d" % (x, y), {"type": "iol_synth", "x": x, "y": y, "terms": []})
        t["terms"] += ["PROPERTY(IOL%d.%s,%s)" % (n, k, v) for k, v in sorted(want_terms(row).items())]
        t["terms"].append("PROPERTY(IOL%d.TSMUX,0)" % n)   # non-electrical key: ignored
    return tiles


def selftest(db=DB):
    ok = True
    for probe in (False, True):
        dec = synth_decoded(probe, db)
        cases = [("clean", None, True), ("DRIVE altered", "out0:DRIVE=8", False), ("MODE altered", "out2:MODE=BI", False),
                 ("PULLMODE altered", "exmc_ne0:PULLMODE=NONE", False), ("SRMODE altered", "adc_d0:SRMODE=-", False)]
        for name, dmg, want in cases:
            r = check(dec, probe, dmg, db)
            print("selftest probe=%d %s: %s (want %s)" % (probe, name, r, want))
            ok &= r == want
        extra = json.loads(json.dumps(dec))
        extra["x99y99"] = {"type": "iol_synth", "x": 99, "y": 99, "terms": ["PROPERTY(IOL0.IOTYPE,LVCMOS33)"]}
        r = check(extra, probe, None, db)
        print("selftest probe=%d extra electrical site: %s (want False)" % (probe, r))
        ok &= not r
        nopull = {n: dict(t, terms=[x for x in t["terms"] if "PULLMODE,PULLUP" not in x]) for n, t in dec.items()}
        r = check(nopull, probe, None, db)
        print("selftest probe=%d PULLUP term dropped: %s (want False)" % (probe, r))
        ok &= not r
    return ok


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("decoded", nargs="?")
    ap.add_argument("--probe", action="store_true")
    ap.add_argument("--damage")
    ap.add_argument("--selftest", action="store_true")
    ap.add_argument("--db", default=DB)
    a = ap.parse_args()
    if a.selftest:
        ok = selftest(a.db)
    elif a.decoded:
        ok = check(json.load(open(a.decoded)), a.probe, a.damage, a.db)
    else:
        raise SystemExit(__doc__)
    print("PAD_TABLE_CHECK %s" % ("PASS" if ok else "FAIL"))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
