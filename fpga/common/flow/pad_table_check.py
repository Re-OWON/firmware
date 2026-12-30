#!/usr/bin/env python3
"""Pad electrical gate, run per seed by the chip flow: the IOL electrical terms of the run
(<run>/decoded.json, the term list of the bitgen) equal the own pad table (BOARD.pins) per ball, and
the second leg of an LVDS pair carries what its first leg needs (second_legs).
    pad_table_check.py DECODED.json [--damage NET:KEY=VAL] | --selftest
Last line PAD_TABLE_CHECK PASS|FAIL. --damage alters one table value before the compare (must FAIL
on a passing run); --selftest checks a synthetic decode built from the table (PASS), one value
altered (FAIL), one extra electrical term (FAIL) and two LVDS pairs, good and damaged. A tree without the prjeagle setup or the pin
list of toolchain/ runs neither. Mapping, expected keys, why the bitgen list: flow/README.md."""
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
from boards import BOARD, pad_classes  # noqa: E402
sys.path.insert(0, prjeagle_env.check())      # the pinned prjeagle (REFUSES a clone beside the tag)
from prjeagle.padtable import SIDE_XY, io_settings  # noqa: E402

UNSET = BOARD.pins.UNSET
ELEC_KEYS = ("MODE",) + BOARD.pins.PAD_KEYS


def pad_site(pad):
    m = re.fullmatch(r"P([LRTB])(\d+)([A-D])", pad.upper())
    if not m:
        return None
    x, y = SIDE_XY[m[1].lower()](int(m[2]))
    return x, y, "ABCD".index(m[3])


def ball_sites():
    """(ball -> (x, y, iol), net -> ball) from pins.csv"""
    site, net_ball = {}, {}
    for r in csv.DictReader(open(BOARD.pins_csv)):
        k = pad_site(r["pad"])
        if not k:
            continue
        site[r["ball"].upper()] = k
        if r["net"]:
            net_ball[r["net"]] = r["ball"].upper()
    return site, net_ball


def expected_rows(damage=None):
    """ball -> table row (net, MODE, PAD_KEYS) per ball of the pad table"""
    table = BOARD.pins.pad_table()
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
            raise SystemExit("pad_table_check: net %s has no ball in %s" % (net, BOARD.pins_csv))
        rows[net_ball[net]] = dict(row, net=net)
    for b in rows:
        if b not in site:
            raise SystemExit("pad_table_check: ball %s has no P<side><n><letter> pad in %s" % (b, BOARD.pins_csv))
    return rows, site


def want_terms(row):
    return {k: row[k] for k in ELEC_KEYS if row.get(k, UNSET) != UNSET}


def second_legs(rows, site):
    """site of the second leg -> (ball of the first leg, terms). Both legs lie in one IO tile, the second one IOL after
    the first. Input: a receiver of the differential standard with the same termination; output: its driver on (TSMUX).
    Source of DIFF_SSTL18 and of TSMUX 0|INV: the decoded second legs of the LVDS pairs of the FPGA image 6B9C037A
    (inputs J4, J1 and R1, output H5), written by the module prjeagle.diffpads; fpga/boards/lvds_pads/build.sh compares the
    bits of such legs with that image."""
    legs = {}
    for ball, row in rows.items():
        if row["IOTYPE"].startswith("LVDS"):
            x, y, n = site[ball]
            legs[x, y, n + 1] = ball, ({"MODE": "IN", "IOTYPE": "DIFF_SSTL18", "DIFFRESISTOR": row["DIFFRESISTOR"]}
                                       if row["MODE"] == "IN" else {"TSMUX": "0|INV"})
    return legs


def check(decoded, expected, note=""):
    """expected: (rows, site) of expected_rows"""
    rows, site = expected
    io = io_settings(decoded)
    bad, used = [], set()
    for k, (ball, want) in second_legs(rows, site).items():
        used.add(k)
        keys = ELEC_KEYS + (("TSMUX",) if "TSMUX" in want else ())
        got = {p: "|".join(sorted(v.split("|"))) for p, v in io.get(k, {}).items() if p in keys}
        if got != want:
            bad.append("%s %s second leg x%dy%d.%d: decoded %s != %s" % (ball, rows[ball]["net"], *k, sorted(got.items()),
                                                                         sorted(want.items())))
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
             " (%s)" % note if note else ""))
    for b in bad[:12]:
        print("  " + b)
    return not bad


def synth_decoded(expected):
    """decoded.json tiles carrying exactly the expected terms (prjeagle.padtable io_settings input
    format)."""
    rows, site = expected
    tiles = {}

    def put(k, terms):
        t = tiles.setdefault("x%dy%d" % k[:2], {"type": "iol_synth", "x": k[0], "y": k[1], "terms": []})
        t["terms"] += ["PROPERTY(IOL%d.%s,%s)" % (k[2], key, v) for key, vs in terms for v in vs.split("|")]
    for ball, row in rows.items():
        put(site[ball], sorted(want_terms(row).items()) + [("TSMUX", "0")])   # TSMUX: not electrical, ignored
    for k, (_, want) in second_legs(rows, site).items():
        put(k, sorted(want.items()))
    return tiles


def with_pairs():
    """the expected rows with an LVDS input and an LVDS output on the first two pad pairs A / B of the table"""
    rows, site = expected_rows()
    ball_of = {k: b for b, k in site.items()}
    pairs = [(b, ball_of.get((site[b][0], site[b][1], 1))) for b in sorted(rows) if site[b][2] == 0]
    for (first, second), mode, keys in zip(pairs, ("IN", "OUT"), (pad_classes.LVDS_IN, pad_classes.LVDS_OUT)):
        rows.pop(second, None)
        rows[first] = dict(keys, MODE=mode, net="lvds_" + mode.lower())
    return rows, site


def selftest_pairs():
    expected = with_pairs()
    dec = synth_decoded(expected)
    legs = {want.get("MODE", "OUT"): k for k, (_, want) in second_legs(*expected).items()}
    ok = len(legs) == 2 and check(dec, expected, "two LVDS pairs")
    for mode, term in (("IN", "DIFFRESISTOR,130"), ("IN", "IOTYPE,DIFF_SSTL18"), ("OUT", "TSMUX,INV")):
        x, y, n = legs[mode]
        damaged = json.loads(json.dumps(dec))
        damaged["x%dy%d" % (x, y)]["terms"].remove("PROPERTY(IOL%d.%s)" % (n, term))
        ok &= not check(damaged, expected, "second leg without " + term)
    print("selftest LVDS pairs: %s (want True)" % ok)
    return ok


def selftest():
    ok = True
    clean = expected_rows()
    dec = synth_decoded(clean)
    cases = [("clean", None, True), ("DRIVE altered", "out0:DRIVE=8", False), ("MODE altered", "out2:MODE=BI", False),
             ("PULLMODE altered", "exmc_ne0:PULLMODE=NONE", False), ("SRMODE altered", "adc_d0:SRMODE=-", False)]
    for name, dmg, want in cases:
        r = check(dec, expected_rows(dmg), dmg)
        print("selftest %s: %s (want %s)" % (name, r, want))
        ok &= r == want
    extra = json.loads(json.dumps(dec))
    extra["x99y99"] = {"type": "iol_synth", "x": 99, "y": 99, "terms": ["PROPERTY(IOL0.IOTYPE,LVCMOS33)"]}
    r = check(extra, clean)
    print("selftest extra electrical site: %s (want False)" % r)
    ok &= not r
    nopull = {n: dict(t, terms=[x for x in t["terms"] if "PULLMODE,PULLUP" not in x]) for n, t in dec.items()}
    r = check(nopull, clean)
    print("selftest PULLUP term dropped: %s (want False)" % r)
    ok &= not r
    return selftest_pairs() and ok


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("decoded", nargs="?")
    ap.add_argument("--damage")
    ap.add_argument("--selftest", action="store_true")
    a = ap.parse_args()
    if a.selftest:
        ok = selftest()
    elif a.decoded:
        ok = check(json.load(open(a.decoded)), expected_rows(a.damage), a.damage and "damage " + a.damage)
    else:
        raise SystemExit(__doc__)
    print("PAD_TABLE_CHECK %s" % ("PASS" if ok else "FAIL"))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
