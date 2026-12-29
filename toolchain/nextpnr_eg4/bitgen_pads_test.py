#!/usr/bin/env python3
"""Host test of prjeagle.bitgen pad handling (STOCK-CFG-OWN D5; light, no routed design, cwd any).
Fake cells: parameters as nextpnr writes them for our pads (recorded: fpga/build/pnr/runs/s7pnr_s1/routed.json cell
lcd_17 IOB {'PULLMODE': 'NONE', 'DRIVE': '4', 'IOTYPE': 'LVCMOS18', 'BALL': 'H16', 'MODE': 'OUT'}); USED_PADS rows in the
format eg4_bitgen.py site_terms / generate append them; pads.json rows as fpga/verify/chip/pins_elec.py writes them.
1. eg4_bitgen.py has none of the removed knobs / merge names (D5 list).
2. site_terms EG_PHY_PAD: electrical keys only from the cell (PULLUP kept, no PULLMODE NONE default, no template
   IOTYPE / DRIVE), MODE / TSMUX from the template; a pad lacking PULLMODE / IOTYPE / DRIVE (OUT) -> SystemExit naming it.
3. apply_pads (--pads): SRMODE ASYNC term from the row; UNSET row -> no SRMODE term; ball missing, MODE / key / cell
   SRMODE mismatch -> SystemExit naming net + ball.
Last line BITGEN_PADS_TEST PASS|FAIL."""
import collections
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, ".."))
import prjeagle_env  # noqa: E402   TF-D17: the tests run against the PINNED prjeagle.bitgen
sys.path.insert(0, prjeagle_env.check())
from prjeagle import bitgen as B  # noqa: E402

bad = []
FORBIDDEN = ("EG4_REF_IO", "EG4_REF_IO_ELEC", "EG4_REF_IO_REGS", "EG4_REF_IO_REGS_OURS", "EG4_REF_SITES",
             "EG4_REF_CELLS", "DESIGN_IO_KEYS", "PIN_FILE_IO_KEYS", "EG4_PAD_TEMPLATE_FILL")


def expect_exit(f, want, what):
    try:
        f()
    except SystemExit as e:
        if not all(w in str(e) for w in want):
            bad.append("%s: SystemExit %r lacks %s" % (what, str(e), want))
        else:
            print("refused as expected (%s): %s" % (what, str(e)[:110]))
        return
    bad.append("%s: not refused" % what)


def pad_cell(name, **par):
    return {"name": name, "parameters": par, "connections": {}}


SITE = {"token": "IOL2", "prim": "EG_PHY_PAD", "td_tile": "iol4_l_x0y31"}   # fake site (format of meta["sites"])


def check_names():
    src = open(B.__file__).read()
    hit = [n for n in FORBIDDEN if re.search(r"\b%s\b" % n, src)]
    if hit:
        bad.append("eg4_bitgen.py still names %s" % hit)
    print("D5 removed names absent: %s" % (not hit))


def check_site_terms():
    st = collections.Counter()
    t = B.site_terms(pad_cell("exmc_ne0_pad", MODE="IN", IOTYPE="LVCMOS18", PULLMODE="PULLUP", BALL="D14"), SITE, st)
    want = {"PROPERTY(IOL2.MODE,IN)", "PROPERTY(IOL2.IOTYPE,LVCMOS18)", "PROPERTY(IOL2.PULLMODE,PULLUP)"}
    if set(t) != want:
        bad.append("IN pad terms %s != %s" % (sorted(t), sorted(want)))
    t = B.site_terms(pad_cell("dac_d0_pad", MODE="OUT", IOTYPE="LVCMOS33", DRIVE="8", SLEWRATE="FAST", PULLMODE="NONE",
                              SRMODE="ASYNC", BALL="A2"), SITE, st)
    if "PROPERTY(IOL2.TSMUX,0)" not in t or any("DRIVE,4" in x or "LVCMOS18" in x for x in t):
        bad.append("OUT pad terms %s (template TSMUX wanted, no template DRIVE / IOTYPE)" % sorted(t))
    print("D5 site_terms: IN %s" % sorted(want))
    expect_exit(lambda: B.site_terms(pad_cell("adc_d0_pad", MODE="IN", IOTYPE="LVCMOS18", BALL="T2"), SITE, st),
                ["adc_d0_pad", "PULLMODE"], "pad without PULLMODE")
    expect_exit(lambda: B.site_terms(pad_cell("lcd_0_pad", MODE="OUT", PULLMODE="NONE", DRIVE="4", BALL="J16"), SITE, st),
                ["lcd_0_pad", "IOTYPE"], "pad without IOTYPE")
    expect_exit(lambda: B.site_terms(pad_cell("lcd_1_pad", MODE="OUT", IOTYPE="LVCMOS18", PULLMODE="NONE", BALL="K15"),
                                     SITE, st), ["lcd_1_pad", "DRIVE"], "OUT pad without DRIVE")


def row(net, mode, iotype, drive, slew, pull, sr):
    return {"net": net, "MODE": mode, "IOTYPE": iotype, "DRIVE": drive, "SLEWRATE": slew, "PULLMODE": pull, "SRMODE": sr}


def check_apply_pads():
    lcd17 = {"PULLMODE": "NONE", "DRIVE": "4", "IOTYPE": "LVCMOS18", "BALL": "H16", "MODE": "OUT"}   # recorded (doc)
    B.PADS = {"H16": row("lcd_17", "OUT", "LVCMOS18", "4", "-", "NONE", "ASYNC"),
              "J14": row("out0", "OUT", "LVCMOS18", "4", "-", "NONE", "-")}
    out0 = dict(lcd17, BALL="J14")

    def run(pads):
        B.USED_PADS[:] = pads
        terms, st = collections.defaultdict(set), collections.Counter()
        B.apply_pads(terms, st)
        return terms, st
    terms, st = run([("iol4_l_x0y31", 1, "lcd_17", "OUT", lcd17), ("iol4_l_x0y41", 2, "out0", "OUT", out0)])
    if terms["iol4_l_x0y31"] != {"PROPERTY(IOL1.SRMODE,ASYNC)"} or terms["iol4_l_x0y41"]:
        bad.append("apply_pads terms %s" % dict(terms))
    print("D5 apply_pads: %s %s" % (dict(terms), dict(st)))
    expect_exit(lambda: run([("t", 0, "probe_x", "IN", dict(lcd17, BALL="A1"))]), ["probe_x", "A1"], "ball not in pads")
    expect_exit(lambda: run([("t", 0, "lcd_17", "OUT", dict(lcd17, PULLMODE="PULLUP"))]), ["lcd_17", "H16", "PULLMODE"],
                "pin-file key != table")
    expect_exit(lambda: run([("t", 0, "lcd_17", "IN", lcd17)]), ["lcd_17", "MODE"], "MODE != table")
    expect_exit(lambda: run([("t", 0, "out0", "OUT", dict(out0, SRMODE="ASYNC"))]), ["out0", "SRMODE"], "cell SRMODE != table")
    B.USED_PADS[:] = []
    B.PADS = None


def main():
    check_names()
    check_site_terms()
    check_apply_pads()
    for b in bad:
        print("FAIL:", b)
    print("BITGEN_PADS_TEST %s" % ("FAIL" if bad else "PASS"))
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
