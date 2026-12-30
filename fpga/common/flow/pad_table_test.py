#!/usr/bin/env python3
"""Host test of the own pad table (parts D3 and D4; light, cwd = the tree root).
D3: the pad table of the design package (BOARD.pins) = pins.csv mode / iotype / drive per net (113
nets, UNSET = empty cell); every row has all PAD_KEYS (DIFFRESISTOR only where it is set); flow/pad_clk.txt = its pad_clk_text().
D4: the pin file the flow makes from pins.csv (option --from-csv of the pad key script) against
the recorded output pins_elec_ref/product.txt: every line equal except IN / BI lines that gain
exactly " PULLMODE=PULLUP"; no SRMODE in the pin file; pads.json = table rows.
Last line PAD_TABLE_TEST PASS|FAIL."""
import csv
import json
import os
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.join(HERE, "../../..")
sys.path.insert(0, os.path.join(ROOT, "fpga"))
from boards import BOARD  # noqa: E402

PAD_KEYS, UNSET, pad_clk_text, pad_table = BOARD.pins.PAD_KEYS, BOARD.pins.UNSET, BOARD.pins.pad_clk_text, BOARD.pins.pad_table

bad = []


def check_csv(table):
    rows = [r for r in csv.DictReader(open(BOARD.pins_csv)) if r["net"]]
    nets = {r["net"] for r in rows}
    if nets != set(table):
        bad.append("%s nets != table: %s" % (BOARD.pins_csv, sorted(nets ^ set(table))))
    for r in rows:
        t = table.get(r["net"])
        if not t:
            continue
        if set(t) | {"DIFFRESISTOR"} != set(PAD_KEYS) | {"MODE"}:   # only an LVDS input has that key
            bad.append("%s: keys %s" % (r["net"], sorted(t)))
        for col, key in (("mode", "MODE"), ("iotype", "IOTYPE"), ("drive", "DRIVE")):
            want = "" if t[key] == UNSET else t[key]
            if r[col] != want:
                bad.append("%s: pin list %s %r != table %s %r" % (r["net"], col, r[col], key, t[key]))
    print("D3 pin list: %d nets checked (mode / iotype / drive)" % len(rows))
    clk = open(os.path.join(HERE, "pad_clk.txt")).read()
    if clk != pad_clk_text():
        bad.append("pad_clk.txt %r != pins.py pad_clk_text() %r" % (clk, pad_clk_text()))
    print("D3 pad_clk.txt = pins.py PAD_CLK: %s" % (clk == pad_clk_text()))


def run_pins_elec():
    d = tempfile.mkdtemp(prefix="pad_table_test_")
    p, j = os.path.join(d, "pins.txt"), os.path.join(d, "pads.json")
    r = subprocess.run([sys.executable, os.path.join(HERE, "pins_elec.py"), p, j, "--from-csv",
                        BOARD.pins_csv], capture_output=True, text=True)
    print((r.stdout + r.stderr).strip())
    if r.returncode:
        bad.append("pins_elec.py exit %d" % r.returncode)
        return [], {}
    return open(p).read().split("\n"), json.load(open(j))


def check_pins_elec(table):
    ref = "product.txt"
    new, pads = run_pins_elec()
    old = open(os.path.join(HERE, "pins_elec_ref", ref)).read().split("\n")
    if len(new) != len(old):
        bad.append("%s: %d lines, recorded %d" % (ref, len(new), len(old)))
    diff = []
    for a, b in zip(old, new):
        if a == b:
            continue
        net = a.split()[0]
        if b == a + " PULLMODE=PULLUP" and table.get(net, {}).get("MODE") in ("IN", "BI"):
            diff.append(net)
        else:
            bad.append("%s: line %r -> %r (not a PULLMODE=PULLUP on IN/BI)" % (ref, a, b))
    print("D4 %s: %d lines differ, all IN/BI + PULLMODE=PULLUP: %s" % (ref, len(diff), " ".join(diff)))
    nio = sum(1 for t in table.values() if t["MODE"] in ("IN", "BI"))
    # the recorded reference predates the pull-ups on the IN / BI pads: every IN / BI line gains
    # PULLUP
    if len(diff) != nio:
        bad.append("%s: %d PULLUP lines, want %d (every IN/BI net)" % (ref, len(diff), nio))
    if any("SRMODE" in x for x in new):
        bad.append("%s: SRMODE in the pin file" % ref)
    for ball, row in pads.items():
        if row["net"] in table and {k: v for k, v in row.items() if k != "net"} != table[row["net"]]:
            bad.append("pads.json %s %s != table" % (ball, row["net"]))
    ns = sum(1 for r in pads.values() if r["SRMODE"] == "ASYNC")
    print("D4 pads.json: %d balls, SRMODE ASYNC %d" % (len(pads), ns))
    want = BOARD.pins.SRMODE_ASYNC_COUNT   # the converter pads and the ADC inputs
    if ns != want:
        bad.append("pads.json SRMODE ASYNC %d != %d" % (ns, want))


def main():
    table = pad_table()
    check_csv(table)
    check_pins_elec(table)
    for b in bad:
        print("FAIL:", b)
    print("PAD_TABLE_TEST %s" % ("FAIL" if bad else "PASS"))
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
