#!/usr/bin/env python3
"""Host test of the own pad table (parts D3 and D4; light, no stock input, cwd = hds307s/).
D3: fpga/hds307s/pins.py pad_table() = pins.csv mode / iotype / drive per net (113 nets, UNSET = empty
    cell); every row has all PAD_KEYS; fpga/verify/chip/pad_clk.txt = pins.py pad_clk_text().
D4: pins_elec.py --from-csv (pin file from pins.csv as chip/flow_build.sh makes it), product and HDS_IMAGE=unit, vs the recorded
    outputs of the stock-copy code (pins_elec_ref/product.txt, reduced.txt; pins_elec.py at 42d05b934): every line equal
    except IN / BI lines that gain exactly " PULLMODE=PULLUP" (listed); no SRMODE in the pin file; pads.json = table rows.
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
from hds307s.pins import PAD_KEYS, UNSET, pad_clk_text, pad_table  # noqa: E402

bad = []


def check_csv(table):
    rows = [r for r in csv.DictReader(open(os.path.join(ROOT, "toolchain/data/pins.csv"))) if r["net"]]
    nets = {r["net"] for r in rows}
    if nets != set(table):
        bad.append("pins.csv nets != table: %s" % sorted(nets ^ set(table)))
    for r in rows:
        t = table.get(r["net"])
        if not t:
            continue
        if set(t) != set(PAD_KEYS) | {"MODE"}:
            bad.append("%s: keys %s" % (r["net"], sorted(t)))
        for col, key in (("mode", "MODE"), ("iotype", "IOTYPE"), ("drive", "DRIVE")):
            want = "" if t[key] == UNSET else t[key]
            if r[col] != want:
                bad.append("%s: pins.csv %s %r != table %s %r" % (r["net"], col, r[col], key, t[key]))
    print("D3 pins.csv: %d nets checked (mode / iotype / drive)" % len(rows))
    clk = open(os.path.join(HERE, "pad_clk.txt")).read()
    if clk != pad_clk_text():
        bad.append("pad_clk.txt %r != pins.py pad_clk_text() %r" % (clk, pad_clk_text()))
    print("D3 pad_clk.txt = pins.py PAD_CLK: %s" % (clk == pad_clk_text()))


def run_pins_elec(reduced):
    d = tempfile.mkdtemp(prefix="pad_table_test_")
    p, j = os.path.join(d, "pins.txt"), os.path.join(d, "pads.json")
    env = dict(os.environ, HDS_IMAGE="unit" if reduced else "product")
    r = subprocess.run([sys.executable, os.path.join(HERE, "pins_elec.py"), p, j, "--from-csv",
                        os.path.join(ROOT, "toolchain/data/pins.csv")], env=env, capture_output=True, text=True)
    print(("reduced " if reduced else "product ") + (r.stdout + r.stderr).strip())
    if r.returncode:
        bad.append("pins_elec.py exit %d" % r.returncode)
        return [], {}
    return open(p).read().split("\n"), json.load(open(j))


def check_pins_elec(table):
    for reduced, ref in ((False, "product.txt"), (True, "reduced.txt")):
        new, pads = run_pins_elec(reduced)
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
        if len(diff) != nio:   # the recorded reference predates the pull-ups on the IN / BI pads: every IN / BI line gains PULLUP
            bad.append("%s: %d PULLUP lines, want %d (every IN/BI net)" % (ref, len(diff), nio))
        if any("SRMODE" in x for x in new):
            bad.append("%s: SRMODE in the pin file" % ref)
        for ball, row in pads.items():
            if row["net"] in table and {k: v for k, v in row.items() if k != "net"} != table[row["net"]]:
                bad.append("pads.json %s %s != table" % (ball, row["net"]))
        ns = sum(1 for r in pads.values() if r["SRMODE"] == "ASYNC")
        print("D4 pads.json: %d balls, SRMODE ASYNC %d" % (len(pads), ns))
        if ns != 33:   # the converter pads and the ADC inputs
            bad.append("pads.json SRMODE ASYNC %d != 33" % ns)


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
