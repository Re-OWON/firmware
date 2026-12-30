#!/usr/bin/env python3
"""Test of the crossing table of each board (fpga/boards/<board>/crossings.py) through cross_specs.py
and cross_bound.py: what the HDS307S asks, that a clock without a net and a DAC pad on another clock
fail on either board, and that the LVDS board refuses a slow bit, a lost path, another number of end points and a reset that does not
come from the core. Texts are made up; the CROSS line has the shape that prjeagle.sta.analyze prints,
the netlist that of prjeagle.verilog. Usage: python3 -I fpga/common/flow/cross_specs_test.py; last
line cross_specs_test: PASS|FAIL (exit 1)"""
import json
import os
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
NAMES = {"hds307s": {"cap125": ["c_core"], "lcd_pix": ["x", "c_lcd"], "pll0ref": ["c_ps"], "clk_in": ["c_in"]},
         "hds2102_ls": {"125": ["c_core"], "lcd_pix": ["x", "c_lcd"], "lane_word": ["c_word"], "clk_in": ["c_in"]}}
WANT = {"hds307s": ["clock c_core=125",
                    "cross --cross c_core=c_lcd --cross c_core=c_ps --cross c_lcd=c_core --cross c_in=c_core --cross c_in=c_ps --cross c_in=c_lcd",
                    "specs c_core=c_lcd:154 c_core=c_ps:8 c_lcd=c_core:sync+ c_in=c_core:sync c_in=c_ps:sync c_in=c_lcd:sync"]}
RESTORE = ["clock c_lcd=6.49351", "cross --cross c_in=c_lcd", "specs c_in=c_lcd:sync+"]
LANES = ["lane_%s%d" % (g, k) for g in "ab" for k in range(8)]


def cell(kind, name, settings="", **pins):
    return "  %s%s %s (%s);\n" % (kind, settings, name, ", ".join(".%s(%s)" % p for p in pins.items()))


def stages(name, source, clock):
    return cell("EG_PHY_MSLICE", name, clk=clock, mi=source, q=name + "_0") + \
        cell("EG_PHY_MSLICE", name + "s", clk=clock, mi=name + "_0", q=name + "_1")


DAC_PORTS = ["dac_clk"] + ["dac_d%d" % bit for bit in range(14)]
DAC = "".join(cell("EG_PHY_PAD", "p_" + n, opad=n, osclk="c_core") for n in DAC_PORTS)


def lvds_netlist():
    text = cell("EG_PHY_MSLICE", "link_ctl", clk="c_core", q="link_reset") + cell("EG_PHY_MSLICE", "sleep", clk="c_core", q="asleep") \
        + cell("EG_PHY_MSLICE", "req", clk="c_core", q="request") + stages("far", "request", "c_word") \
        + cell("EG_PHY_MSLICE", "row", clk="c_lcd", q="shown") + stages("near", "shown", "c_core") \
        + cell("EG_PHY_MSLICE", "osc", clk="c_in", q="tick") + cell("EG_PHY_PLL", "pll1", reset="link_reset", clkc="word_pre") \
        + cell("EG_PHY_GCLK", "g", clki="word_pre", clko="c_word") + cell("EG_PHY_MSLICE", "other", clk="c_lcd", q="lcd_bit")
    text += "".join(cell("EG_PHY_PAD", "p_" + n, ' #(.INRSTMUX("RST"))', ipad=n, clk="c_word", isclk="c_fast", rst="link_reset") for n in LANES)
    text += "".join(cell("EG_PHY_PAD", "p_" + n, ' #(.OUTRSTMUX("RST"))', opad=n, osclk="c_adc", rst="asleep") for n in ("adc_clk0", "adc_clk1"))
    return "module chip (input x);\n" + text + DAC + "endmodule\n"


def path(launch, capture, instance, pin, net, delay):
    return "CROSS %s -> %s  %-12s %-8s d %-40s q -  data 9.000  capture clk 1.000  delta %.3f  min delta 0.100\n" % (
        launch, capture, instance, pin, net, delay)


def lvds_paths(slowest=7.9, ends=21, request=True):
    text = "".join(path("c_word", "c_core", "w%d" % n, "mi[0]", "n%d" % n, slowest if n == 0 else 3) for n in range(ends))
    text += path("c_core", "c_lcd", "l", "mi[0]", "h", 100) + path("c_lcd", "c_core", "near", "mi[0]", "shown", 50)
    text += path("c_core", "c_word", "p_lane_a0", "rst", "link_reset", 12) + path("c_core", "c_adc", "p_adc_clk0", "rst", "asleep", 12)
    return text + (path("c_core", "c_word", "far", "mi[0]", "request", 30) if request else "")


def run(script, board, *args):
    r = subprocess.run([sys.executable, os.path.join(HERE, script), *args], capture_output=True, text=True,
                       env=dict(os.environ, HDS_BOARD=board))
    return r.returncode, r.stdout, r.stderr


def specs(tmp, board, names, netlist, *image):
    files = [os.path.join(tmp, n) for n in ("sta_domains.json", "hds.v")]
    for name, text in zip(files, (json.dumps(names), netlist)):
        with open(name, "w") as f:
            f.write(text)
    return run("cross_specs.py", board, *files, *image)


def bound(tmp, netlist, paths):
    """last line and the FAIL lines of cross_bound.py with the specs of the LVDS board"""
    rc, out, err = specs(tmp, "hds2102_ls", NAMES["hds2102_ls"], netlist)
    if rc:
        return rc, err
    cross = os.path.join(tmp, "cross.txt")
    with open(cross, "w") as f:
        f.write(paths)
    rc, out, err = run("cross_bound.py", "hds2102_ls", cross, os.path.join(tmp, "hds.v"), *out.splitlines()[2].split()[1:])
    return rc, "\n".join(x for x in (out + err).splitlines() if "FAIL" in x or "PASS" in x)


def main():
    bad = []

    def judge(name, good, got):
        print("%s %s%s" % ("ok  " if good else "FAIL", name, "" if good else ": %s" % (got,)))
        if not good:
            bad.append(name)

    good, reset = lvds_netlist(), ".rst(link_reset)"
    first, second = (".opad(adc_clk%d), .osclk(c_adc)" % n for n in (0, 1))
    plain = "module chip (input x);\n" + "".join(cell("EG_PHY_MSLICE", "r" + c, clk=c, q="q" + c) for c in ("c_core", "c_lcd", "c_ps", "c_in")) + DAC
    with tempfile.TemporaryDirectory() as tmp:
        got = specs(tmp, "hds307s", NAMES["hds307s"], plain)
        judge("hds307s asks its pairs", got[:2] == (0, "\n".join(WANT["hds307s"]) + "\n"), got)
        for board, netlist in (("hds307s", plain), ("hds2102_ls", good)):
            got = specs(tmp, board, NAMES[board], netlist, "restore")
            judge("%s restore image" % board, got[:2] == (0, "\n".join(RESTORE) + "\n"), got)
            for name, ports, want in (("one DAC data pad", DAC_PORTS[-1:], "pads on different clocks: dac_clk on c_core,"),
                                      ("every DAC pad", DAC_PORTS, "pads dac_clk to dac_d13 on c_lcd, not on c_core (core)")):
                moved = netlist
                for port in ports:
                    moved = moved.replace(".opad(%s), .osclk(c_core)" % port, ".opad(%s), .osclk(c_lcd)" % port)
                got = specs(tmp, board, NAMES[board], moved)
                judge("%s: %s on the display clock fails" % (board, name), got[0] == 1 and not got[1] and want in got[2], got)
            for name, nets in NAMES[board].items():
                got = specs(tmp, board, {k: v for k, v in NAMES[board].items() if k != name}, netlist)
                judge("%s without the name %s fails" % (board, name), got[0] == 1 and not got[1] and "(%s)" % name in got[2], got)
                got = specs(tmp, board, NAMES[board], netlist.replace("(%s)" % nets[-1], "(gone)"))
                judge("%s without the net of %s fails" % (board, name), got[0] == 1 and not got[1], got)
        for name, old, new, want in (
                ("a clock output with two clocks", first, first + ", .clk(c_word)", "pad of adc_clk0 has the clocks c_adc c_word, one clock expected"),
                ("a clock output without a clock", second, ".opad(adc_clk1)", "pad of adc_clk1 has no clock, one clock expected"),
                ("a clock output without a pad", second, ".opad(gone), .osclk(c_adc)", "port adc_clk1: 0 pads in the routed design"),
                ("clock outputs on two clocks", second, ".opad(adc_clk1), .osclk(c_fast)",
                 "pads on different clocks: adc_clk0 on c_adc, adc_clk1 on c_fast")):
            got = specs(tmp, "hds2102_ls", NAMES["hds2102_ls"], good.replace(old, new))
            judge("hds2102_ls: %s fails" % name, good.count(old) == 1 and got[0] == 1 and not got[1] and want in got[2], got)
        for name, netlist, paths, want in (
                ("all good", good, lvds_paths(), "CROSS_BOUND PASS"),
                ("a bit after 8 ns", good, lvds_paths(slowest=8.1), "FAIL c_word -> c_core: 8.100 ns > 8.0 ns"),
                ("an end point less", good, lvds_paths(ends=20), "FAIL c_word -> c_core: 20 paths, 21 expected"),
                ("an end point more", good, lvds_paths(ends=22), "FAIL c_word -> c_core: 22 paths, 21 expected"),
                ("no path of clear_request", good, lvds_paths(request=False), "FAIL c_core -> c_word: no path"),
                ("a path to another pin", good, lvds_paths() + path("c_core", "c_adc", "p_adc_clk0", "do[0]", "asleep", 1),
                 "FAIL c_core -> c_adc: p_adc_clk0.do[0]"),
                ("a lane reset by the display", good.replace(reset, ".rst(lcd_bit)", 1), lvds_paths(), "FAIL c_core -> c_word: reset of lane_a0"),
                ("a lane on another word clock", good.replace(".clk(c_word), .isclk", ".clk(c_lcd), .isclk", 1), lvds_paths(),
                 "FAIL c_core -> c_word: pad of lane_a0 has the clocks c_fast c_lcd, not c_word"),
                ("a clock output with its reset off", good.replace('OUTRSTMUX("RST")', 'OUTRSTMUX("0")', 1), lvds_paths(),
                 "FAIL c_core -> c_adc: pad of adc_clk0 has its reset switch at 0, not at RST"),
                ("a clock output without a reset net", good.replace(".rst(asleep)", ".rst(1'b0)", 1), lvds_paths(),
                 "FAIL c_core -> c_adc: no net at the reset pin of adc_clk0"),
                ("PLL0 without a reset", good.replace(".reset(link_reset), ", ""), lvds_paths(), "FAIL c_core -> c_word: no net at the reset pin of pll")):
            rc, text = bound(tmp, netlist, paths)
            judge("hds2102_ls: " + name, rc == (0 if "PASS" in want else 1) and want in text, (rc, text))
    print("cross_specs_test: %s" % ("FAIL" if bad else "PASS"))
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
