#!/usr/bin/env python3
"""Host test of pad_clock_hold.py on the two clock output pads of a routed HDS2102 (text of its decoded
netlist) and damages of them. A wrong PASS is a pad register that takes wrong data on the unit.
Last line PAD_CLOCK_HOLD_TEST PASS|FAIL, exit code 0 = PASS."""
import contextlib
import io
import json
import os
import sys
import tempfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import pad_clock_hold  # noqa: E402

PAD = """
  EG_PHY_PAD #(
    .DO_DFFMODE("FF"),
    .IOTYPE("LVDS33"),
    .MODE("OUT"),
    .ODDRMODE("DDRX1"),
    .OUTRSTMUX("RST"),
    .SRMODE("ASYNC"),
    .TSMUX("0"))
  %s (
    .do({1'b1, 1'b1, 1'b1, 1'b0}),
    .opad(%s),
    .osclk(pll2_clkc_1),
    .rst(x31y20_s0_q_0),
    .ts(1'b1));"""
SLICE = """
  EG_PHY_MSLICE #(
    .SRMODE("SYNC"))
  %s (
    .ce(1'b0),
    .clk(%s),
    .mi({1'b1, x20y19_s0_q_1}),
    .q({nc_%s_q_1, %s_q_0}),
    .sr(x29y31_s1_q_1));"""


def register(name, clock):
    return SLICE % (name, clock, name, name)


GOOD = ("wire pll2_clkc_1;\n" + PAD % ("pad_iol4_r_x40y41_2", "adc_clk0") + PAD % ("pad_iol4_r_x40y50_2", "adc_clk1")
        + register("x31y20_s0", "pll2_clkc_3") + "\n  EG_PHY_GCLK gclk_pll2_clkc_1 (.clki(pll2_clkc_1_pre), .clko(pll2_clkc_1));\n")
SPECS = "clock pll2_clkc_3=125\nspecs pll2_clkc_4=pll2_clkc_3:sync+ pll2_clkc_3=pll2_clkc_1:reset@adc_clk0,adc_clk1\n"
KNOWN = {"adc_out": {"pll2_clkc_1": "125"}}
CLOCK = "clock pll2_clkc_1=125"
bad = []


def case(name, rc, *want, netlist=GOOD, clocks=KNOWN, specs=SPECS):
    """exit code, the texts that have to be in the output, and the clock line only in a pass that names it"""
    with tempfile.TemporaryDirectory() as folder:
        files = []
        for file, text in (("hds_thru.v", netlist), ("pad_clocks.json", json.dumps(clocks)), ("cross_specs.txt", specs)):
            files.append(os.path.join(folder, file))
            with open(files[-1], "w") as f:
                f.write(text)
        with contextlib.redirect_stdout(io.StringIO()) as out:
            got = pad_clock_hold.main(*files)
    text = out.getvalue()
    good = got == rc and all(w in text for w in want) and (CLOCK in text) == (CLOCK in want)
    print("%s %s" % ("ok  " if good else "FAIL", name) + ("" if good else "\n     | rc %d\n%s" % (got, text)))
    if not good:
        bad.append(name)


def damaged(old, new):
    assert old in GOOD, old
    return GOOD.replace(old, new, 1)


case("constant data and the declared reset", 0, "adc_clk0 (pad_iol4_r_x40y41_2) constant: do[0]=0 do[1]=1 do[2]=1 do[3]=1 ts[0]=1",
     "adc_clk1 (pad_iol4_r_x40y50_2) rst from x31y20_s0_q_0, a register of pll2_clkc_3, declared crossing", CLOCK)
case("a fabric register on the clock", 1, "PAD CLOCK FAIL pll2_clkc_1: load EG_PHY_MSLICE x9y9_s0.clk[0] is no pad register",
     netlist=GOOD + register("x9y9_s0", "pll2_clkc_1"))
case("a data input that is not constant", 1, "PAD CLOCK FAIL pll2_clkc_1: adc_clk0 (pad_iol4_r_x40y41_2) do[1] is x20y19_s0_q_1",
     netlist=damaged("1'b1, 1'b0})", "x20y19_s0_q_1, 1'b0})"))
case("a data input that is open", 1, "do[1] is nc_do_1", netlist=damaged("1'b1, 1'b0})", "nc_do_1, 1'b0})"))
case("a clock that pll_post.py did not find", 0, clocks={})
case("a reset from a register of another clock", 1, "rst[0] is x31y20_s0_q_0 from a register of pll2_clkc_4",
     netlist=damaged(".clk(pll2_clkc_3)", ".clk(pll2_clkc_4)"))
case("a reset that the board does not declare for one pad", 1, "adc_clk1 (pad_iol4_r_x40y50_2) rst[0] is",
     specs=SPECS.replace(",adc_clk1", ""))
case("a clock of input registers only", 0, netlist=GOOD.replace(".osclk(", ".isclk("))
print("PAD_CLOCK_HOLD_TEST " + ("FAIL: %d cases" % len(bad) if bad else "PASS"))
sys.exit(1 if bad else 0)
