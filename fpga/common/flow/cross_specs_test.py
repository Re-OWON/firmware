#!/usr/bin/env python3
"""Test of the crossing table of each board (fpga/boards/<board>/crossings.py) through cross_specs.py
and cross_bound.py: what the HDS307S asks; a clock without a net and a DAC pad on another clock fail
on every board; the LVDS board refuses a slow bit, a lost path, another number of end points and a
reset not from the core; the HDS2202 board refuses a pair of pad words or a turn bit too late, too
early, lost or at the wrong edge, and a pair without its clock enable. Texts are made up in the shape
that prjeagle.sta.analyze and prjeagle.verilog print. Usage: python3 -I
fpga/common/flow/cross_specs_test.py; last line cross_specs_test: PASS|FAIL (exit 1)"""
import json
import os
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
NAMES = {"hds307s": {"cap125": ["c_core"], "lcd_pix": ["x", "c_lcd"], "pll0ref": ["c_ps"], "clk_in": ["c_in"]},
         "hds2102_ls": {"125": ["c_core"], "lcd_pix": ["x", "c_lcd"], "lane_word": ["c_word"], "clk_in": ["c_in"]},
         "hds2202_ls": {"125": ["c_core"], "lcd_pix": ["x", "c_lcd"], "lane_word": ["c_word"], "lane_pad": ["c_pad"],
                        "clk_in": ["c_in"]}}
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


def lvds_netlist(pad_clock="c_word"):
    """the chip of hds2102_ls; with pad_clock c_pad that of hds2202_ls, whose pad words go through `pair` into the word"""
    text = cell("EG_PHY_MSLICE", "link_ctl", clk="c_core", q="link_reset") + cell("EG_PHY_MSLICE", "sleep", clk="c_core", q="asleep") \
        + cell("EG_PHY_MSLICE", "req", clk="c_core", q="request") + stages("far", "request", "c_word") \
        + cell("EG_PHY_MSLICE", "row", clk="c_lcd", q="shown") + stages("near", "shown", "c_core") \
        + cell("EG_PHY_MSLICE", "osc", clk="c_in", q="tick") + cell("EG_PHY_PLL", "pll1", reset="link_reset", clkc="word_pre") \
        + cell("EG_PHY_GCLK", "g", clki="word_pre", clko="c_word") + cell("EG_PHY_MSLICE", "other", clk="c_lcd", q="lcd_bit")
    text += "".join(cell("EG_PHY_PAD", "p_" + n, ' #(.INRSTMUX("RST"))', ipad=n, clk=pad_clock, isclk="c_fast", rst="link_reset") for n in LANES)
    if pad_clock != "c_word":
        return "module chip (input x);\n" + text + DAC + cell("EG_PHY_MSLICE", "load", clk=pad_clock, mi="near", q="load_pair") \
            + cell("EG_PHY_MSLICE", "pair", clk=pad_clock, ce="load_pair", mi="pad_word", q="paired") \
            + "".join(cell("EG_PHY_MSLICE", "word%d" % n, clk="c_word", mi="paired", q="w%d" % n) for n in range(PAIR_BITS)) \
            + cell("EG_PHY_MSLICE", "turn", clk="c_word", q="word_turn") \
            + cell("EG_PHY_MSLICE", "seen", ' #(.CLKMUX("INV"))', clk=pad_clock, mi="word_turn", q="turn_seen") + "endmodule\n"
    text += "".join(cell("EG_PHY_PAD", "p_" + n, ' #(.OUTRSTMUX("RST"))', opad=n, osclk="c_adc", rst="asleep") for n in ("adc_clk0", "adc_clk1"))
    return "module chip (input x);\n" + text + DAC + "endmodule\n"


def path(launch, capture, instance, pin, net, delay, early=0.1):
    return "CROSS %s -> %s  %-12s %-8s d %-40s q -  data 9.000  capture clk 1.000  delta %.3f  min delta %.3f\n" % (
        launch, capture, instance, pin, net, delay, early)


# hds2202_ls: `pair` has 4 ns less the 0.5 ns of phase between the two clocks on each side of the edge
# of the word clock, the turn bit 2 ns less that phase on each side of the falling edge. The end points
# have 0.3 ns of setup, 0.1 ns of hold and a clock that arrives within 0.1 ns.
PAIR_BITS = 128
PAIR_TIMES = "".join('  (CELL\n    (CELLTYPE "EG_PHY_MSLICE")\n    (INSTANCE %s)\n      (PORT clk (900:950:1000))\n'
                     '      (SETUP mi[0] (posedge clk) (200:250:300))\n      (HOLD mi[0] (posedge clk) (100:100:100))\n  )\n' % name
                     for name in ("seen", *("word%d" % n for n in range(PAIR_BITS))))


def pad_paths(latest=3.1, earliest=-3.3, bits=PAIR_BITS, net="paired", turn=(1.0, -1.2), edge=" neg"):
    text = "".join(path("c_word", "c_core", "w%d" % n, "mi[0]", "n%d" % n, 3) for n in range(21))
    text += path("c_core", "c_lcd", "l", "mi[0]", "h", 100) + path("c_lcd", "c_core", "near", "mi[0]", "shown", 50)
    text += path("c_core", "c_pad", "p_lane_a0", "rst", "link_reset", 12) + path("c_core", "c_word", "far", "mi[0]", "request", 30)
    text += "".join(path("c_pad", "c_word", "word%d" % n, "mi[0]", net, latest, earliest) for n in range(bits))
    return text + (path("c_word", "c_pad", "seen", "mi[0]", "word_turn", *turn).replace("  min delta", edge + "  min delta") if turn else "")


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


def bound(tmp, netlist, paths, board="hds2102_ls", times=""):
    """last line and the FAIL lines of cross_bound.py with the specs of the board"""
    rc, out, err = specs(tmp, board, NAMES[board], netlist)
    if rc:
        return rc, err
    cross, sdf = os.path.join(tmp, "cross.txt"), os.path.join(tmp, "dec.sdf")
    for name, text in ((cross, paths), (sdf, times)):
        with open(name, "w") as f:
            f.write(text)
    rc, out, err = run("cross_bound.py", board, cross, os.path.join(tmp, "hds.v"), sdf, *out.splitlines()[2].split()[1:])
    return rc, "\n".join(x for x in (out + err).splitlines() if "FAIL" in x or "PASS" in x)


def main():
    bad = []

    def judge(name, good, got):
        print("%s %s%s" % ("ok  " if good else "FAIL", name, "" if good else ": %s" % (got,)))
        if not good:
            bad.append(name)

    good, reset, paired = lvds_netlist(), ".rst(link_reset)", lvds_netlist("c_pad")
    first, second = (".opad(adc_clk%d), .osclk(c_adc)" % n for n in (0, 1))
    plain = "module chip (input x);\n" + "".join(cell("EG_PHY_MSLICE", "r" + c, clk=c, q="q" + c) for c in ("c_core", "c_lcd", "c_ps", "c_in")) + DAC
    with tempfile.TemporaryDirectory() as tmp:
        got = specs(tmp, "hds307s", NAMES["hds307s"], plain)
        judge("hds307s asks its pairs", got[:2] == (0, "\n".join(WANT["hds307s"]) + "\n"), got)
        for board, netlist in (("hds307s", plain), ("hds2102_ls", good), ("hds2202_ls", paired)):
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
        enable, moved = ".ce(load_pair)", paired.replace(".mi(near), .q(load_pair)", ".mi(near), .q(gone)")
        for name, netlist, paths, times, want in (
                ("all good", paired, pad_paths(), PAIR_TIMES, "CROSS_BOUND PASS"),
                ("a pair 0.1 ns too late", paired, pad_paths(latest=3.2), PAIR_TIMES, "FAIL c_pad -> c_word: too late, 3.600 ns > 3.500 ns"),
                ("a pair 0.1 ns too early", paired, pad_paths(earliest=-3.4), PAIR_TIMES, "FAIL c_pad -> c_word: too early, -3.600 ns < -3.500 ns"),
                ("no path of the pair", paired, pad_paths(bits=0), PAIR_TIMES, "FAIL c_pad -> c_word: no path"),
                ("a bit of the pair less", paired, pad_paths(bits=127), PAIR_TIMES, "FAIL c_pad -> c_word: 127 paths, 128 expected"),
                ("a pad word straight into the word", paired.replace(enable + ", ", ""), pad_paths(), PAIR_TIMES,
                 "FAIL c_pad -> c_word: register pair loads at every edge of c_pad"),
                ("an enable that is switched off", paired.replace("EG_PHY_MSLICE pair (", 'EG_PHY_MSLICE #(\n    .CEMUX("1"))\n  pair ('),
                 pad_paths(), PAIR_TIMES, "FAIL c_pad -> c_word: register pair loads at every edge of c_pad"),
                ("an enable from another clock", paired.replace(enable, ".ce(word_turn)"), pad_paths(), PAIR_TIMES,
                 "FAIL c_pad -> c_word: clock enable of pair (net word_turn) does not come from c_pad"),
                ("an enable without a register", moved, pad_paths(), PAIR_TIMES, "does not come from c_pad"),
                ("logic behind the pair", paired, pad_paths(net="made"), PAIR_TIMES, "FAIL c_pad -> c_word: data net made is not a register output"),
                ("the turn bit 0.1 ns too late", paired, pad_paths(turn=(1.2, -1.3)), PAIR_TIMES, "FAIL c_word -> c_pad: too late, 1.600 ns > 1.500 ns"),
                ("the turn bit 0.1 ns too early", paired, pad_paths(turn=(1.0, -1.4)), PAIR_TIMES, "FAIL c_word -> c_pad: too early, -1.600 ns < -1.500 ns"),
                ("the turn bit at the rising edge", paired, pad_paths(edge=""), PAIR_TIMES, "FAIL c_word -> c_pad: takes its data at the rising edge"),
                ("no path of the turn bit", paired, pad_paths(turn=None), PAIR_TIMES, "FAIL c_word -> c_pad: no path"),
                ("an end point without a hold time", paired, pad_paths(), PAIR_TIMES.replace("(HOLD", "(WIDTH"),
                 "FAIL c_pad -> c_word: no hold time in the delay file")):
            rc, text = bound(tmp, netlist, paths, "hds2202_ls", times)
            judge("hds2202_ls: " + name, rc == (0 if "PASS" in want else 1) and want in text, (rc, text))
    print("cross_specs_test: %s" % ("FAIL" if bad else "PASS"))
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
