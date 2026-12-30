#!/usr/bin/env python3
"""Pad electrical keys from our own pad table, run by the chip flow before place and route.
PINS.txt ("net ball" lines) gets IOTYPE / DRIVE / SLEWRATE / PULLMODE / DIFFRESISTOR of pad_table() of the board
per net (keys != UNSET, in PIN_FILE_KEYS order); the whole row incl. SRMODE goes to PADS.json
({ball: {"net", "MODE", IOTYPE, DRIVE, SLEWRATE, PULLMODE, SRMODE}} and
DIFFRESISTOR of an LVDS input, UNSET = "-" or an absent key = no term) for the
option --pads of the bitgen. Usage: pins_elec.py PINS.txt PADS.json [--from-csv PINS.csv] (rewrites
PINS.txt, prints one count line; --from-csv: PINS.txt is first written as the "net ball" lines of
the rows of PINS.csv that have a net). Why SRMODE stays out of the pin file: flow/README.md."""
import csv
import json
import os
import sys

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../..")
sys.path.insert(0, os.path.join(ROOT, "fpga"))
from boards import BOARD  # noqa: E402


PIN_FILE_KEYS, PAD_KEYS, UNSET = BOARD.pins.PIN_FILE_KEYS, BOARD.pins.PAD_KEYS, BOARD.pins.UNSET


def main():
    argv = sys.argv[1:]
    from_csv = argv.pop(argv.index("--from-csv") + 1) if "--from-csv" in argv else None
    if from_csv:
        argv.remove("--from-csv")
    if len(argv) != 2 or not argv[1].endswith(".json"):
        raise SystemExit(__doc__)
    pins_path, pads_path = argv
    if from_csv:
        with open(pins_path, "w") as f:
            for r in csv.DictReader(open(from_csv)):
                if r["net"]:
                    f.write("%s %s\n" % (r["net"], r["ball"]))
    table = BOARD.pins.pad_table()
    out, pads, seen = [], {}, set()
    for line in open(pins_path).read().split("\n"):
        f = line.split()
        if len(f) != 2:
            if line.strip():
                raise SystemExit("pins_elec: unexpected line %r (already has settings?)" % line)
            continue
        net, ball = f
        if net not in table:
            raise SystemExit("pins_elec: net %s (ball %s) not in PINS of %s" % (net, ball, BOARD.pins.__file__))
        row = table[net]
        out.append(" ".join(f + ["%s=%s" % (k, row[k]) for k in PIN_FILE_KEYS if row.get(k, UNSET) != UNSET]))
        pads[ball.upper()] = dict(row, net=net)
        seen.add(net)
    if seen != set(table):   # every table net has a ball: never a silently unconfigured pad
        raise SystemExit("pins_elec: pad-table nets without a pins.txt line: %s" % sorted(set(table) - seen))
    n = {"nets": len(seen)}
    open(pins_path, "w").write("\n".join(out) + "\n")
    json.dump(pads, open(pads_path, "w"), indent=0, sort_keys=True)
    print("pins_elec: " + ", ".join("%s %d" % e for e in n.items()))


if __name__ == "__main__":
    main()
