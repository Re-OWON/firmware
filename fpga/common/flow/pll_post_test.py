#!/usr/bin/env python3
"""Host test of the rules of the per-seed PLL check pll_post.py on the made-up runs of
pll_post_fakes.py; the comparison with the reference designs has its own, pll_ref_cmp_test.py. Last
line PLL_POST_TEST PASS|FAIL, exit code 0 = PASS."""
import os
import runpy
import sys
import tempfile
from types import SimpleNamespace
from unittest import mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from pll_post_fakes import (  # noqa: E402
    NWE_NET, ONLY_STOCK, PLACES, analyzer, bad, case, edit, edit_cells, finish, no_endpoint, raw_record,
    references, remove, replace, without, write)
from lane_report_fakes import lane_rows  # noqa: E402
import pll_post  # noqa: E402
import boards  # noqa: E402  (path: pll_post)
from boards.hds2102_ls import clock_params as link_board  # noqa: E402


def passes():
    """a run without a fault passes at every place, with all, some or none of the reference
    designs"""
    stock3, stock0, tile = ("STOCK ok u_clocks.pll3", "STOCK ok u_clocks.pll0",
                            "TILE ok u_clocks.pll3")
    for place in PLACES:
        site = PLACES[place][0]
        every = tuple(references(place))
        oracles = tuple(n for n in every if n != "stock_factory")
        case(place + ": all references", (stock3, stock0, tile), place=place, rc=0,
             forbid=("comparison not run", " FAIL"))
        case(place + ": no reference", ("comparison not run: ",), every,
             (" FAIL", "VOID", "TILE ok", "STOCK ok"), 0, place=place)
        case(place + ": factory image only", ("g4p_T7_%s/t.bin" % site, stock0), oracles,
             (" FAIL", "VOID", stock3), 0, place=place)
        case(place + ": no factory image", (tile, ONLY_STOCK), ("stock_factory",),
             (" FAIL", "STOCK"), 0, place=place)
    case("y71: only g4p_T7_x40y0 absent", (
        stock0, tile, "comparison not run: toolchain/ext/simtest/g4p_T7_x40y0/t.bin"),
         ("g4p_T7_x40y0",), (" FAIL", stock3), 0, place="y71")
    case("arm: only g1g_T7 absent", (
        stock0, "(pad-T7 arm, read on silicon",
        "comparison not run: toolchain/ext/simtest/g1g_T7_x40y71/t.bin"),
         ("g1g_T7_x40y71",), (" FAIL", stock3, tile), 0, place="arm")


def moved_rules():
    """rules that were part of the comparison: they judge without any reference design"""
    absent = tuple(references("y0"))
    for pll in ("pll3", "pll0"):
        def drop(run, name="u_clocks." + pll):
            for f in ("routed.json", "synth.json"):
                edit_cells(f, lambda cells: cells.pop(name))(run)
        case("%s is not in the image" % pll, ("PLL FAIL u_clocks.%s: not in this image" % pll,),
             absent, damage=drop)
    for tile in ("pll_m_x40y0", "x40y0", "x39y0", "pll_m_x0y0", "x0y0", "x1y0"):
        case("unexplained bits in %s" % tile, ("ours tile %s 3 decode mismatches" % tile,), absent,
             damage=replace("tiles/tiles.txt", ".tile %s x mismatches=0" % tile,
                            ".tile %s x mismatches=3" % tile))


def changed_behaviour():
    """what the split changed on purpose"""
    for tile in ("pll_m_x0y0", "x39y0"):
        case("%s not in tiles.txt" % tile, ("tile %s is not in tiles.txt" % tile,),
             damage=replace("tiles/tiles.txt", ".tile %s x mismatches=0\n" % tile, ""))
    for name in ("synth.json", "tiles/tiles.txt", "nl/cells.json", "routed.json"):
        case("%s missing: no rule runs" % name, ("PNR VOID: ", name, "no rule ran"),
             forbid=("PLL ok", "IOCLK"), damage=remove(name))

    def refuses(command, **options):
        return 1 if "prjeagle.sta.analyze" in command else analyzer(command, **options)
    case("the analyzer ends with an error", ("PNR VOID: prjeagle.sta.analyze rc != 0",
                                             "did not run: static_timing"), call=refuses)


def rules():
    """a damage for each of the other rules and for the comparison"""
    case("pll3 tile not configured", ("tile pll_m_x40y0 not configured",),
         damage=without("pll_m_x40y0", "COMP(PLL)"))
    case("no feedback term", ("fbclk connected, no FBCLK_8 term",),
         damage=without("pll_m_x0y0", "ARCVAL(FBCLK,FBCLK_8)"))
    case("y71: another pad of the pair", ("PIO2PLL_4 = gclkiot_0",), place="y71",
         damage=without("gclk_premux_t", "ARCVAL(GCKIOT_0,GCLKIOT_4)"))
    case("arm: no buffer on the pad", ("without the silicon-read GCLK shape",), place="arm",
         damage=edit_cells("synth.json", lambda c: c.pop("gclk_clk_in")))
    case("arm: another pad", ("refclk_10 pad identity",), place="arm",
         damage=edit("nl/cells.json", lambda d: d["pad_iol4_t_x20y71_1"].update(x=22)))
    case("PLL tile without a cell", ("pll_m_x0y71 configured without a placed PLL",),
         damage=edit("tiles/decoded.json", lambda d: d.update(pll_m_x0y71={"type": "pll_matrix",
             "terms": ["COMP(PLL)"]})))
    case("dynamic configuration at pll3", ("DYNCFG on a site without",),
         damage=edit_cells("routed.json",
                           lambda c: c["u_clocks.pll3"]["parameters"].update(DYNCFG="ENABLE")))
    case("open control pin", ("stdby OPEN with synth intent 0",),
         damage=edit("nl/nets.json", lambda d: d["gnd"]["sinks"].remove(["pll0", "stdby"])))
    case("unknown clock of a pad register", ("IOCLK FAIL",),
         damage=replace("tiles/decoded.json", "OPCLKSWI0,CLK0", "OPCLKSWI0,LOCAL1"))
    case("load on an output without a clock",
         ("PNR VOID: routed PLL u_clocks.pll0 loaded clkc [0, 1, 2]",),
         damage=edit_cells("routed.json", lambda c: c["reg21"]["connections"].update(ce=[22])))
    case("write strobe without loads", ("PNR VOID: bus clock exmc_nwe",),
         damage=replace("hds.v", ".clk(" + NWE_NET, ".clk(other"))
    bus_pin_of_a_pll()
    clock_of_pads_only()
    restore_image()
    lane_windows()
    tables_of_the_run()
    case("decode of another image", ("PNR VOID: decode not of",),
         damage=replace("fpga.bin", "image", "other"))
    case("raw record differs from the factory image", ("raw PLL record differing bits",),
         damage=lambda run: write(run + "/dump/bram/t1_id000.bin", raw_record([5])))
    case("factory image of another version", ("PNR VOID: factory stock", "sha256"),
         damage=lambda run: write(run + "/../hds307s/toolchain/ext/stock307/fpga.bin", b"another"))
    case("the comparison fails without its report", ("PNR VOID: compare stopped: KeyError",),
         damage=edit("oracles/stock_factory/nl/nets.json", lambda d: d["gnd"].pop("drivers")))


def bus_pin_of_a_pll():
    """a clock pin whose one load is the reference of a PLL is idle; an endpoint on it, or another
    load beside the reference that is no slice clock, fails. The PLL cell stands for the slice"""
    slice_clock = "EG_PHY_MSLICE x1y1_s0 (.clk(%s))" % NWE_NET
    reference = "EG_PHY_PLL pll0 (.refclk(%s))" % NWE_NET
    idle = "PLL INFO bus clock %s: only PLL refclk loads (1), no exmc_nwe STA domain" % NWE_NET
    case("bus pin feeds a PLL only", (idle,), rc=0, forbid=(" FAIL", "VOID"), call=no_endpoint(NWE_NET),
         damage=replace("hds.v", slice_clock, reference))
    case("bus pin feeds a PLL only, yet has an endpoint", (
        idle, "PNR VOID: pad clock %s counted as refclk-only but has STA endpoints" % NWE_NET),
         damage=replace("hds.v", slice_clock, reference))
    case("bus pin feeds a PLL and a data input", ("PNR VOID: bus clock exmc_nwe",), call=no_endpoint(NWE_NET),
         forbid=(idle,), damage=replace("hds.v", slice_clock, reference + ";\n  EG_PHY_LSLICE x1y1_s2 (.a(%s))" % NWE_NET))


def clock_of_pads_only():
    """a clock without an endpoint passes only if it feeds pad registers alone and each has its line in
    the pad report; the domain leaves sta_domains.json, whose names need endpoints"""
    idle = no_endpoint("pll0_clkc_1", "clk_cap125_ps")

    def loads(*cells):
        return replace("hds.v", "\nendmodule", "".join("\n  %s;" % c for c in cells) + "\nendmodule")
    lane = "EG_PHY_PAD #(\n    .IDDRMODE(\"DDRX2\"))\n  pad_iol4_r_x40y2_0 (.ipad(lvds_lane0), .isclk(pll0_clkc_1))"
    clock = "EG_PHY_PAD pad_iol4_r_x40y41_2 (.opad(lvds_clk_out0), .osclk(pll0_clkc_1))"
    register = "EG_PHY_MSLICE x5y5_s0 (.clk(pll0_clkc_1))"
    other = "EG_PHY_PAD pad_iol4_r_x40y50_2 (.opad(lvds_clk_out1), .osclk(pll0_clkc_1))"
    shown, none = "2 loads, all clock pins of pad registers", "PNR VOID: 0 cap125 endpoints"
    case("a clock of pad registers only", (shown, "1 input windows, 1 outputs", "NOT JUDGED"), rc=0,
         forbid=(" FAIL", "VOID"), call=idle, damage=loads(lane, clock))
    case("a fabric register without an endpoint on it", (none, "1 of 3 loads are no clock pin of a pad register "
         "(first: EG_PHY_MSLICE x5y5_s0.clk[0])"), forbid=(shown,), call=idle, damage=loads(lane, clock, register))
    case("a pad register without its line", (none, "pad register pad_iol4_r_x40y50_2.osclk[0] (clock pll0_clkc_1) has no line"),
         forbid=(shown,), call=idle, damage=loads(lane, clock, other))
    case("a clock net without a load", (none, "has no load in hds.v"), call=idle)
    # the shape of the decoded lvds_pads_2202: a PLL output behind a global buffer is bit clock and feedback
    buffer = "EG_PHY_GCLK gclk_pll0_clkc_1 (.clki(pll0_clkc_1_pre), .clko(pll0_clkc_1))"
    pll = "EG_PHY_PLL %s (.clkc({nc_4, nc_3, nc_2, %s, nc_0}), .fbclk(pll0_clkc_1))"
    own, foreign = pll % ("pll3", "pll0_clkc_1_pre"), pll % ("pll2", "pll2_clkc_1_pre")
    case("a clock of pad registers and of the feedback of its PLL", (
        "2 loads beside the feedback of its PLL, all clock pins of pad registers", "1 input windows, 1 outputs"), rc=0,
         forbid=(" FAIL", "VOID"), call=idle, damage=loads(buffer, own, lane, clock))
    case("the feedback of another PLL", (none, "1 of 4 loads are no clock pin of a pad register (first: EG_PHY_PLL pll2.fbclk[0])"),
         call=idle, damage=loads(buffer, own, foreign, lane, clock))
    case("a fabric register beside the feedback", (none, "1 of 4 loads are no clock pin of a pad register "
         "(first: EG_PHY_MSLICE x5y5_s0.clk[0])"), call=idle, damage=loads(buffer, own, lane, clock, register))


def clock_table_of(clock_params):
    """clock_table.py as a tool of the board with these clock parameters loads it"""
    with mock.patch.object(boards, "BOARD", SimpleNamespace(clock_params=clock_params)):
        return SimpleNamespace(**runpy.run_path(pll_post.clock_table.__file__))


def restore_run(run):
    """a run of the restore image: no PLL0, and of PLL3 only the feedback and the LCD clocks have loads"""
    for name in ("routed.json", "synth.json"):
        edit_cells(name, lambda cells: [cells.pop(gone, None) for gone in ("u_clocks.pll0", "reg13", "reg20", "reg21")])(run)
    edit("tiles/decoded.json", lambda tiles: [tiles.pop(tile) for tile in list(tiles) if tile.endswith("x0y0")])(run)


def restore_image():
    """the restore image of both boards has to show exactly the clocks that it has: a clock without an
    endpoint fails, and so does a list with a clock of the product image in it"""
    def restore_case(name, table, want, call=analyzer, **options):
        with mock.patch.object(pll_post, "clock_table", table):
            case(name, want, tuple(references("arm")), place="arm", damage=restore_run, words=("restore",), call=call, **options)
    link = clock_table_of(link_board)
    for board, table in (("hds307s", pll_post.clock_table), ("hds2102_ls", link)):
        restore_case(board + ": restore image", table, ("PLL_POST PASS",), rc=0, forbid=(" FAIL", "VOID"))
        restore_case(board + ": restore image, no endpoint on the pixel clock", table, ("PNR VOID: 0 lcd_pix endpoints",),
                     no_endpoint("pll2_clkc_4"))
    link.RESTORE = link.PRODUCT._replace(plls=tuple(row for row in link.PLL_CLOCKS if row[0] == "pll3"))
    restore_case("restore image with product clocks in its list", link, (
        "PNR VOID: bus clock link_clk", "PNR VOID: 0 adc_out endpoints", "PNR VOID: 0 125 endpoints"),
                 no_endpoint("pll2_clkc_1", "pll2_clkc_3"))


def lane_windows():
    """the lanes of the board with a converter link on a clock of this run: all in the pad report, and
    together they leave two steps of the delay search"""
    search = SimpleNamespace(**{**vars(link_board.LANE_SEARCH), "clock": "cap125"})
    worst = "setup -0.445 (lane_a1) + hold 1.227 (lane_a0) - shared clock band 0.091 = 0.691"

    def report(change=lambda rows: rows, late=None):
        rows = lane_rows(search.lanes, "pll0_clkc_1", late)

        def call(command, **options):
            if "--io" not in command:
                return analyzer(command, **options)
            options["stdout"].write("".join(change(rows)))
            return 0
        return call
    table = pll_post.clock_table
    table.clock_params.LANE_SEARCH = search
    rate, table.analysis_mhz = table.analysis_mhz, lambda net, mhz: 250.0 if net == "clk_cap125_ps_pre" else mhz
    try:
        case("16 lanes as routed", ("LANES PASS 16 lanes: " + worst + " of a bit of 2.000 ns leave 1.309 ns", "limit 0.500 ns"),
             rc=0, call=report())
        case("one lane 1 ns late", ("LANES FAIL 16 lanes: setup 0.555 (lane_b2) + hold 1.227 (lane_a0)", "leave 0.309 ns"),
             call=report(late={"lane_b2": 1.0}))
        case("a lane without a window", ("LANES FAIL lane lane_a3 (pad_iol4_r_x40y14_2) has no input window",),
             forbid=("LANES PASS",), call=report(lambda rows: [row for row in rows if " lane_a3 " not in row]))
        case("a lane at one edge", ("LANES FAIL lane lane_a0 takes data at the edges rise, rise+fall expected",),
             forbid=("LANES PASS",), call=report(lambda rows: [rows[0].replace("rise+fall", "rise")] + [r for r in rows[1:] if " lane_a0 " not in r]))
    finally:
        table.clock_params.LANE_SEARCH, table.analysis_mhz = None, rate


def tables_of_the_run():
    """the analyzer gets the checkout PRJ_NEW and the bank voltages of the run, as in flow_seed.sh; with
    others the report shows delays that the image was not built with"""
    def wants(checkout, adc):
        def call(command, **options):
            if "prjeagle.sta.analyze" in command:
                first = os.environ["PYTHONPATH"].split(os.pathsep)[0]
                if first != checkout or [a for a in command if a.endswith("pins.adc")] != adc(command):
                    return 1
            return analyzer(command, **options)
        return call
    pinned = os.environ["PRJEAGLE"]
    case("pinned prjeagle, no pins.adc", ("PLL_POST PASS",), rc=0, call=wants(pinned, lambda c: []))
    with tempfile.TemporaryDirectory() as checkout:
        os.environ["PRJ_NEW"] = checkout
        case("PRJ_NEW without a prjeagle", ("PNR VOID: no prjeagle in PRJ_NEW=",))
        os.symlink(pinned + "/prjeagle", checkout + "/prjeagle")
        case("PRJ_NEW and pins.adc", ("PLL_POST PASS",), rc=0, damage=lambda run: write(run + "/pins.adc", ""),
             call=wants(checkout, lambda c: [c[c.index("--adc") + 1]] if "--adc" in c else ["missing"]))
        del os.environ["PRJ_NEW"]


def rule_that_stops():
    """a rule that raises or judges nothing never ends in a pass"""
    def raises(_run, _report):
        raise IndexError("made up")

    def refuses(_run, _report):
        sys.exit("made up")

    def judges_nothing(_run, _report):
        return 0
    known = pll_post.RULES
    for rule, text in ((raises, "PNR VOID: raises stopped: IndexError: made up"),
                       (refuses, "PNR VOID: refuses stopped: SystemExit"),
                       (judges_nothing, "0 failures")):
        pll_post.RULES = known + [rule]
        case("a rule %s" % rule.__name__.replace("_", " "),
             (text, "rules that did not run: %s" % rule.__name__))
    pll_post.RULES = known


def counted_endpoints():
    """an endpoint below 0 ns counts once, with its worst slack; one at 0 ns does not"""
    rows = [("-0.100", "a"), ("0.000", "b"), ("-0.300", "a"), ("-0.200", "c"), ("0.500", "a")]
    table = "".join("%s\tclk\tx1y1_s0\t%s\t9.000\t2.000\t0.200\n" % row for row in rows)
    with tempfile.TemporaryDirectory() as tmp:
        last = pll_post.failing_endpoints(table, tmp + "/newfail.txt")
        got = open(tmp + "/newfail.txt").read()
    good = got == "-0.300 clk x1y1_s0 a\n-0.200 clk x1y1_s0 c\n%s\n" % last and last.startswith("2 ")
    print("%s counted endpoints" % ("ok  " if good else "FAIL"))
    if not good:
        bad.append("counted endpoints")


if __name__ == "__main__":
    finish("PLL_POST_TEST", (counted_endpoints, passes, moved_rules, changed_behaviour, rules,
                             rule_that_stops))
