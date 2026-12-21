#!/usr/bin/env python3
"""Pad electrical keys from our own pad table (build host, light; called by chip/flow_build.sh). STOCK-CFG-OWN D4.
pins.txt ("net ball" lines) gets IOTYPE / DRIVE / SLEWRATE / PULLMODE of fpga/hds307s/pins.py pad_table() per net (keys
!= UNSET, in pins.py PIN_FILE_KEYS order): nextpnr copies them onto the IOB / EG_PHY_PAD cells (fork
uarch/eg4.cc:455-465) = the cell parameters eg4_bitgen.py writes, and the fork's PAD timing signature hits TD's learned
pad keys. SRMODE is not written into the pin file (the fork would copy it onto the PAD cells, and the timing signature
keeps register keys -> td_pad_nodata risk); the whole row incl. SRMODE goes to PADS.json for eg4_bitgen.py --pads.
PADS.json: {ball: {"net", "MODE", IOTYPE, DRIVE, SLEWRATE, PULLMODE, SRMODE}} (UNSET = "-" = no term).
Unit-test images (HDS_REDUCED=1, docs/44): the probe balls of fpga/hds307s/probe.py as inputs with their pull (own
source too), in pins.txt and PADS.json.
Own sources only: toolchain/ext/stock307 is checker-only (drive_check.py, pll_post.py, bitgen_own_cmp.py), never read here.
Usage: pins_elec.py PINS.txt PADS.json [--from-csv PINS.csv]   (rewrites PINS.txt, writes PADS.json; one count line;
--from-csv: PINS.txt is first written as the "net ball" lines of the rows of PINS.csv (toolchain/data/pins.csv) that have a net)"""
import csv
import json
import os
import sys

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../..")
sys.path.insert(0, os.path.join(ROOT, "fpga"))
from hds307s.pins import PIN_FILE_KEYS, PAD_KEYS, UNSET, pad_table  # noqa: E402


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
    table = pad_table()
    out, pads, seen = [], {}, set()
    for line in open(pins_path).read().split("\n"):
        f = line.split()
        if len(f) != 2:
            if line.strip():
                raise SystemExit("pins_elec: unexpected line %r (already has settings?)" % line)
            continue
        net, ball = f
        if net not in table:
            raise SystemExit("pins_elec: net %s (ball %s) not in fpga/hds307s/pins.py PINS" % (net, ball))
        row = table[net]
        out.append(" ".join(f + ["%s=%s" % (k, row[k]) for k in PIN_FILE_KEYS if row[k] != UNSET]))
        pads[ball.upper()] = dict(row, net=net)
        seen.add(net)
    if seen != set(table):   # every table net has a ball: never a silently unconfigured pad
        raise SystemExit("pins_elec: pad-table nets without a pins.txt line: %s" % sorted(set(table) - seen))
    n = {"nets": len(seen)}
    # unit-test images (HDS_REDUCED=1, docs/44): the stock-unused probe balls as inputs with their pull; never driven
    if os.environ.get("HDS_REDUCED") == "1":
        from hds307s.probe import probe_pins  # noqa: E402
        for port, ball, iotype, pull in probe_pins():
            if ball.upper() in pads:
                raise SystemExit("pins_elec: probe ball %s is a design pin (%s)" % (ball, pads[ball.upper()]["net"]))
            out.append("%s %s IOTYPE=%s PULLMODE=%s" % (port, ball, iotype, pull))
            pads[ball.upper()] = dict({k: UNSET for k in PAD_KEYS}, net=port, MODE="IN", IOTYPE=iotype, PULLMODE=pull)
        n["probe balls"] = len(probe_pins())
    open(pins_path, "w").write("\n".join(out) + "\n")
    json.dump(pads, open(pads_path, "w"), indent=0, sort_keys=True)
    print("pins_elec: " + ", ".join("%s %d" % e for e in n.items()))


if __name__ == "__main__":
    main()
