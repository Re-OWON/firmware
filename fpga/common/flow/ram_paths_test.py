#!/usr/bin/env python3
"""Test of ram_paths.py with the crossing table of the LVDS board: a word store written in `lane_word`
and read in `core`, a RAM inside `core`, and the colour table from `core` to `lcd`. It must refuse a slow bit, a RAM without a capture register,
a carry in without a delay (a path nobody timed; at the start of a carry chain it is no path),
a pair of clocks without a row and a design without the store. Texts are made up in the shape of
prjeagle.verilog and prjeagle.sta.sdf. Usage: python3 -I fpga/common/flow/ram_paths_test.py; last line
ram_paths_test: PASS|FAIL (exit 1)"""
import json
import os
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
CLOCKS = {"125": ["c_core"], "lcd_pix": ["c_lcd"], "lane_word": ["c_word"], "clk_in": ["c_in"]}
NETLIST = """module chip (input x);
  EG_PHY_LSLICE #(.MODE("RAMW")) store_w (.a(d0), .clk(c_word), .dpram_wclk(store_wclk));
  EG_PHY_MSLICE #(.MODE("DPRAM")) store_r (.a(count), .dpram_wclk(store_wclk), .f(word_0));
  EG_PHY_MSLICE word_core (.clk(c_core), .mi(word_0), .q(count));
  EG_PHY_LSLICE #(.MODE("RAMW")) line_w (.a(count), .clk(c_core), .dpram_wclk(line_wclk));
  EG_PHY_MSLICE #(.MODE("DPRAM")) line_r (.a(count), .dpram_wclk(line_wclk), .f(line_0));
  EG_PHY_LSLICE sum (.a(line_0), .f(sum_0));
  EG_PHY_MSLICE sum_core (.clk(c_core), .mi(sum_0), .q(d0));
  EG_PHY_LSLICE #(.MODE("RAMW")) colour_w (.a(count), .clk(c_core), .dpram_wclk(colour_wclk));
  EG_PHY_MSLICE #(.MODE("DPRAM")) colour_r (.a(count), .dpram_wclk(colour_wclk), .f(colour_0));
  EG_PHY_MSLICE shown (.clk(c_lcd), .mi(colour_0), .q(pixel));
  EG_PHY_MSLICE other (.clk(c_in), .mi(d0), .q(flag));
endmodule
"""
# a carry chain fed by the RAM inside `core`, and a second chain that starts above its end
CHAINS = NETLIST.replace("endmodule", """  EG_PHY_MSLICE #(.INIT_LUT0(16'h6008), .MODE("RIPPLE")) chain_end (.a(line_0), .fco(chain_end_fco));
  EG_PHY_MSLICE #(.INIT_LUT0(16'h000f), .MODE("RIPPLE")) chain_start (.a({count, 1'b0}), .f({top, nc_f_0}), .fci(chain_end_fco));
endmodule""")


def timing(name, routes, arcs="", setup=""):
    """one cell of dec.sdf; routes: "pin ps ...", arcs: "from to ps", setup: "pin ps\""""
    def text(form, words, count):
        words = words.split()
        return "".join(form.format(*words[i:i + count], *[words[i + count - 1]] * 2) for i in range(0, len(words), count))
    return '  (CELL\n    (CELLTYPE "EG_PHY_MSLICE")\n    (INSTANCE %s)\n%s%s%s  )\n' % (
        name, text("      (PORT {0} ({1}:{2}:{3}))\n", routes, 2), text("      (IOPATH {0} {1} ({2}:{3}:{4}))\n", arcs, 3),
        text("      (SETUP {0} (posedge clk) ({1}:{2}:{3}))\n", setup, 2))


def sdf(store_route=1000, sum_route=500):
    return "(DELAYFILE\n" + timing("store_w", "a[0] 100 clk 3000", setup="a[0] 109") + timing("store_r", "a[0] 100", "a[0] f[0] 400") \
        + timing("word_core", "mi[0] %d clk 2000" % store_route, "clk q[0] 146", "mi[0] 250") \
        + timing("line_w", "a[0] 100 clk 2000", setup="a[0] 109") + timing("line_r", "a[0] 100", "a[0] f[0] 400") \
        + timing("sum", "a[0] %d" % sum_route, "a[0] f[0] 400") + timing("sum_core", "mi[0] 100 clk 2000", "clk q[0] 146", "mi[0] 250") \
        + timing("colour_w", "a[0] 100 clk 2000", setup="a[0] 109") + timing("colour_r", "a[0] 100", "a[0] f[0] 400") \
        + timing("other", "mi[0] 100 clk 2000", "clk q[0] 146", "mi[0] 250") \
        + timing("shown", "mi[0] 100 clk 2000", "clk q[0] 146", "mi[0] 250") \
        + timing("chain_end", "a[0] 100", "a[0] fco 700") + timing("chain_start", "a[1] 100", "a[1] f[1] 400") + ")\n"


def run(tmp, netlist, delays):
    files = {os.path.join("timing", "timinglib.json"): json.dumps({"cells": {"slicedisram:tarc_dwt2q:slice_disram:clk:q": {"value": [718, 748, 718, 748]}}}),
             "sta_domains.json": json.dumps(CLOCKS), "hds.v": netlist, "dec.sdf": delays}
    os.makedirs(os.path.join(tmp, "timing"), exist_ok=True)
    for name, text in files.items():
        with open(os.path.join(tmp, name), "w") as f:
            f.write(text)
    r = subprocess.run([sys.executable, os.path.join(HERE, "ram_paths.py"), tmp, *(os.path.join(tmp, n) for n in list(files)[1:])],
                       capture_output=True, text=True, env=dict(os.environ, HDS_BOARD="hds2102_ls"))
    return r.returncode, r.stdout + r.stderr


def main():
    bad = 0
    without_store = "".join(line + "\n" for line in NETLIST.splitlines() if "store_" not in line)
    with tempfile.TemporaryDirectory(prefix="ram_paths_test_") as tmp:
        for name, netlist, delays, want in (
                # 1.000 clock trees + 0.748 + 0.400 + route 1.000 + setup 0.250
                ("the store within two core clocks", NETLIST, sdf(), "RAM_PATHS ok c_word -> c_core: 1 LUT RAMs, 1 bits, limit 16.000 ns, margin 12.602;"),
                # 0.748 + 0.400 + route 0.500 + LUT 0.400 + route 0.100 + setup 0.250
                ("a RAM within one core clock", NETLIST, sdf(), "RAM_PATHS ok c_core -> c_core: 1 LUT RAMs, 1 bits, limit 8.000 ns, margin 5.602;"),
                # 0.748 + 0.400 + route 0.100 + setup 0.250
                ("the colour table within one pixel clock", NETLIST, sdf(), "RAM_PATHS ok c_core -> c_lcd: 1 LUT RAMs, 1 bits, limit 154.000 ns, margin 152.502;"),
                ("a slow store bit", NETLIST, sdf(store_route=13700), "FAIL c_word -> c_core: 16.098 ns"),
                ("a slow bit inside one clock", NETLIST, sdf(sum_route=6200), "line_r.f[0] (line_0) -> sum_core.mi[0]"),
                ("a RAM without a capture register", NETLIST.replace(".mi(sum_0)", ".mi(d0)"), sdf(), "FAIL line_r.f[0] (line_0): no capture register"),
                ("a carry in at the start of a chain", CHAINS, sdf(), "RAM_PATHS ok c_core -> c_core: 1 LUT RAMs, 1 bits, limit 8.000 ns, margin 5.602;"),
                ("a carry in that is passed on, without a delay", CHAINS.replace("16'h000f", "16'h500a"), sdf(),
                 "FAIL line_r.f[0] (line_0): chain_start.fci[0] has neither a setup time nor a delay to an output"),
                ("a carry in to a sum that is read, without a delay", CHAINS.replace("nc_f_0", "sum_first"), sdf(),
                 "FAIL line_r.f[0] (line_0): chain_start.fci[0] has neither a setup time nor a delay to an output"),
                ("a pair of clocks without a row", NETLIST.replace(".mi(d0), .q(flag)", ".mi(sum_0), .q(flag)"), sdf(),
                 "RAM_PATHS FAIL c_core -> c_in: 1 LUT RAMs, 1 bits, no limit"),
                ("no store in the design", without_store.replace("(.clk(c_lcd)", "(.clk(c_lcd), .ce(c_word)"), sdf(),
                 "RAM_PATHS FAIL c_word -> c_core: the board has a row for it, the design no LUT RAM")):
            rc, text = run(tmp, netlist, delays)
            verdict = (0, "RAM_PATHS PASS") if " ok " in want else (1, "RAM_PATHS FAIL")
            good = want in text and (rc, text.splitlines()[-1]) == verdict
            bad += not good
            print("%s %s" % ("ok  " if good else "FAIL", name) + ("" if good else ": want %r, exit %d\n%s" % (want, rc, text)))
    print("ram_paths_test: %s" % ("FAIL" if bad else "PASS"))
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
