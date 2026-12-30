#!/usr/bin/env python3
"""Host test of the per-seed PLL check and its reference comparison on small made-up runs (no tool,
no factory file, nothing written outside a temporary directory; cwd = any). A run has PLL0 at X0Y0
and PLL3 at one of three places: "y0" = X40Y0 (its pad over a global clock), "y71" = X0Y71 (its pad
directly), "arm" = X40Y71 (the pad-T7 arm). Each case damages one file or takes a reference design
away and names the lines that have to appear. Only the timing analyzer is replaced, by one that
reports an endpoint on every clock it is given. Last line PLL_POST_TEST PASS|FAIL, exit code 0 =
PASS."""
import contextlib
import copy
import hashlib
import io
import json
import os
import subprocess
import sys
import tempfile
from types import SimpleNamespace

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "../../.."))
os.chdir(ROOT)                               # the modules take their paths from hds307s/
os.environ.pop("PRJ_NEW", None)              # the cases choose the checkout themselves
os.environ["PRJEAGLE_DB"] = "no database, the analyzer is replaced"
sys.path.insert(0, HERE)
import pll_post  # noqa: E402
import pll_ref_cmp  # noqa: E402
from boards.hds2102_ls.clock_params import LANE_SEARCH  # noqa: E402
from boards.pll_reference_rows import ImageFile, Setting  # noqa: E402  (path: pll_ref_cmp)

# the scripts that a run starts look for the clone from another working directory
os.environ["PRJEAGLE"] = os.path.abspath(pll_post.prjeagle_env.clone())
T7 = {"type": "PAD", "x": 20, "y": 71, "site": 1, "clock_pad": "gclkiot_4"}
T7_NET, NWE_NET = "pad_iol4_t_x20y71_1_di", "pad_iol4_l_x0y11_3_di"
STOCK_FILE = b"stand-in for the factory image"
OWN_FILE = b"stand-in for the image of one PLL"
# place of PLL3 -> (site, decoded cell, reference input, raw bits of that input in the vendor tool's
# design)
PLACES = {"y0": ("x40y0", "pll3", "REFCLK_11", []), "y71": ("x0y71", "pll1", "PIO2PLL_4", [235]),
          "arm": ("x40y71", "pll2", "REFCLK_10", [236])}
G4P_ARM = [236, 244, 245]                    # raw bits of the direct pad input at x40y71
# two lines of a pad report of the routed test design fpga/boards/lvds_pads, with the net of this run
PAD_LINES = (
    "   1 OUT lvds_clk_out0  opad from pll0_clkc_1 (output register)                      arrival    4.500 ns\n"
    "IOREG IN lvds_lane0     pad_iol4_r_x40y2_0 clk pll0_clkc_1 edges rise+fall vccio 2.5 adc data 1.050..1.370 "
    "clk 1.788..2.099 setup -0.170 hold 0.207 -> window at clock root: setup -0.588 hold 1.256\n")
ONLY_STOCK = "comparison not run: toolchain/ext/stock307/fpga.bin"
bad = []


def write(path, data):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        f.write(data if isinstance(data, bytes)
                else (data if isinstance(data, str) else json.dumps(data)).encode())


def raw_record(bits):
    return bytes(sum(0x80 >> i for i in range(8) if 8 * k + i in bits) for k in range(36))


def neighbour(site):
    return {"x0": "x1", "x4": "x39"}[site[:2]] + site[site.index("y"):]


def decode(plls):
    """the files of a decoded bitstream; plls = {site: (decoded cell, terms, raw bits, reference pin
    driver, reset driver)}"""
    dec, cells, files = {}, {"pad_iol4_t_x20y71_1": T7}, {}
    nets = {"gnd": {"drivers": [["const", "gnd"]], "sinks": []}}
    for site, (cell, terms, raw, ref, reset) in plls.items():
        x, y = (int(v) for v in site[1:].split("y"))
        at = {"x": x, "y": y}
        dec["pll_m_" + site] = {"type": "pll_matrix", **at, "terms": terms}
        dec["pll_pll_" + site] = {"type": "pll", **at, "terms": [
            a for a in ("ARCVAL(REFCLK,PIO2PLL_4)", "ARCVAL(FBCLK,PIO2PLL_4)")
            if "ARCVAL(REFCLK,PIO2PLL_4)" in terms]}
        dec[site] = {"type": "pib", **at, "terms": ["ARCVAL(CLK0,GCLK1)"]}
        dec[neighbour(site)] = {"type": "pib", **at, "terms": []}
        cells[cell] = {"type": "PLL", "pins": {}}
        nets[cell + "_ref"] = {"drivers": [[ref, "o"]], "sinks": [[cell, "refclk_11"]]}
        nets["gnd"]["sinks"] += [[cell, p] for p in pll_ref_cmp.CTL_NAMES if p != "reset"]
        nets[cell + "_rst"] = {"drivers": [["const", "gnd"] if reset == "gnd"
                                           else ["x1y1_s0", "q"]], "sinks": [[cell, "reset"]]}
        files["dump/bram/t1_id%03d.bin" % int(cell[3])] = raw_record(raw)
    dec["gclk_premux_t"] = {"type": "gclk", "terms": ["ARCVAL(GCKIOT_0,GCLKIOT_4)"]}
    dec["iol4_t_x1y71"] = {"type": "iol_pair", "terms": ["ARCVAL(OPCLKSWI0,CLK0)"]}
    files.update({"tiles/decoded.json": dec, "nl/cells.json": cells, "nl/nets.json": nets,
                  "tiles/tiles.txt": "".join(
        ".tile %s x mismatches=0\n" % t for t in dec if t.startswith("pll_m_") or t[0] == "x")})
    return files


def pll_terms(source):
    """terms of a PLL tile; without a source: the direct input 0, which has no term"""
    return ["COMP(PLL)", "ARCVAL(FBCLK,FBCLK_8)"] + (["ARCVAL(REFCLK,%s)" % source] if source
                                                     else [])


def pll0(pll3="pll3"):
    return "pll0", pll_terms("REFCLK_11"), [], pll3, "fabric"


def off_terms(cell):
    declared, raw = pll_ref_cmp.off_outputs(cell)
    return [a[1:] for a in declared], raw


def cell(kind, inputs, outputs=None, bel=None, **parameters):
    outputs = outputs or {}
    return {"type": kind, "parameters": parameters, "attributes": {"NEXTPNR_BEL": bel} if bel
            else {},
            "connections": {**inputs, **outputs},
            "port_directions": {**dict.fromkeys(inputs, "input"),
                                **dict.fromkeys(outputs, "output")}}


def netlists(place):
    """(routed.json, synth.json) with the oscillator pad, both PLLs and one register on each
    clock"""
    site = PLACES[place][0]
    low = {"daddr": ["0"] * 6, "di": ["0"] * 8, "psclksel": ["0"] * 3, "reset": ["0"]}
    low.update({p: ["0"] for p in ("dclk", "dcs", "dwe", "stdby", "psclk", "psdown", "psstep")})
    cells = {
        "clk_in_pad": cell("EG_PHY_PAD", {"ipad": [1]}, {"di": [2]}, "X20Y71/IOB1"),
        "u_clocks.pll3": cell("EG_PHY_PLL", {**low, "refclk": [2], "fbclk": [10]},
                              {"clkc": [10, 11, 12, 13, 14]},
                              site.upper() + "/PLL"),
        "u_clocks.pll0": cell("EG_PHY_PLL", {**low, "reset": [40], "refclk": [13], "fbclk": [20]},
                              {"clkc": [20, 21, 22, 23, 24]},
                              "X0Y0/PLL")}
    cells.update(("reg%d" % b, cell("EG_PHY_MSLICE", {"clk": [b]}, {"q": [100 + b]}))
                 for b in (10, 12, 13, 14, 20, 21))
    synth = copy.deepcopy(cells)
    if place == "arm":
        synth["gclk_clk_in"] = cell("EG_PHY_GCLK", {"clki": [2]}, {"clko": [3]})
    ports = {"clk_in": {"direction": "input", "bits": [2]}}
    return tuple({"modules": {"top": {"attributes": {"top": "1"}, "ports": ports, "cells": c}}}
                 for c in (cells, synth))


def make_run(path, place):
    """the files of a run without a fault"""
    site, name, source, raw = PLACES[place]
    files = decode({site: (name, pll_terms(source), raw, "pad_iol4_t_x20y71_1", "gnd"),
                    "x0y0": pll0(name)})
    files["routed.json"], files["synth.json"] = netlists(place)
    buffer = "" if place == "y71" else "\n  EG_PHY_GCLK gclk_%s (.clki(%s_pre), .clko(%s));" % (
        (T7_NET,) * 3) + \
        "\n  EG_PHY_PLL pll (.refclk(%s));" % T7_NET
    files["hds.v"] = "module top;\n  EG_PHY_PAD nwe (.di(%s), .ipad(exmc_nwe));" % NWE_NET + \
        buffer + \
        "\n  EG_PHY_MSLICE x1y1_s0 (.clk(%s));\nendmodule\n" % NWE_NET
    files.update({"fpga.bin": b"image", "dump/fpga.sha256": hashlib.sha256(b"image").hexdigest(),
                  "dec.sdf": "",
                  "meta.json": {"iob": {"X20Y71/IOB1": {"td_tile": "iol4_t_x20y71", "site": 1}}}})
    for f, data in files.items():
        write(os.path.join(path, f), data)
    subprocess.run([sys.executable, "toolchain/nextpnr_eg4/names.py", path + "/net_names.json",
                    path + "/nl"], stdout=subprocess.DEVNULL, check=True)


def references(place):
    """name -> (file below toolchain/ext, content, decoded files) of the reference designs that a
    run at `place` is compared with"""
    site, name, source, raw = PLACES[place]
    pad = "pad_iol4_t_x20y71_1"
    off3, off0 = off_terms("u_clocks.pll3"), off_terms("u_clocks.pll0")
    refs = {"stock_factory": ("stock307/fpga.bin", decode({
        "x40y0": ("pll3", pll_terms("REFCLK_11") + off3[0], off3[1], pad, "gnd"),
        "x0y0": ("pll0", pll0()[1] + off0[0], off0[1], "pll3", "fabric")}))}
    own = pll_ref_cmp.REFERENCE.plls["u_clocks.pll0"].image
    if own:                                  # PLL0 is in this file alone
        source_file, files = refs["stock_factory"]
        refs = {"stock_factory": (source_file, decode({
            "x40y0": ("pll3", pll_terms("REFCLK_11") + off3[0], off3[1], pad, "gnd")})),
                "stock_" + own.sha256[:8]: (own.path.removeprefix("toolchain/ext/"), files)}
    refs["g4p_T7_x40y0"] = ("simtest/g4p_T7_x40y0/t.bin",
                            decode({"x40y0": ("pll3", pll_terms("REFCLK_11"), [], pad, "gnd")}))
    if place == "arm":
        refs["g1g_T7_" + site] = ("simtest/g1g_T7_%s/t.bin" % site,
                                  decode({site: (name, pll_terms(source), raw, pad, "gnd")}))
        source, raw = None, G4P_ARM
    if place != "y0":
        refs["g4p_T7_" + site] = ("simtest/g4p_T7_%s/t.bin" % site,
                                  decode({site: (name, pll_terms(source), raw, pad, "gnd")}))
    return refs


def content(name):
    """what stands in the file of a reference design"""
    if name == "stock_factory":
        return STOCK_FILE
    return OWN_FILE if name.startswith("stock_") else name.encode()


def analyzer(command, **options):
    """subprocess.call: the timing analyzer writes one endpoint for each --clock (lines as in a
    recorded sta.tsv / sta.txt)"""
    if "prjeagle.sta.analyze" not in command:
        return subprocess.run(command, **{"stdout": subprocess.DEVNULL, **options}).returncode
    if "--io" in command:
        options["stdout"].write(PAD_LINES)
        return 0
    clocks = [command[i + 1].split("=") for i, a in enumerate(command) if a == "--clock"]
    idle = "gclk_%s " % T7_NET in open(command[command.index("--db") + 2]).read()
    clocks = [c for c in clocks if not (idle and c[0] == T7_NET)]
    write(command[command.index("--tsv") + 1],
          "".join("0.531\t%s\tx19y1_s1\tmi[1]\t9.393\t2.308\t0.259\n" % c for c, _ in clocks))
    options["stdout"].write("".join("%s @ %s MHz (T 1.000 ns): 1 endpoints, 0 failing\n" % (c, mhz)
                                    for c, mhz in clocks))
    return 0


def workdir(base, refs, absent):
    """a working directory like hds307s/ that has only the wanted reference files"""
    os.makedirs(base + "/toolchain/ext")
    for d in ("toolchain", "toolchain/ext"):
        for f in os.listdir(d) if os.path.isdir(d) else ():   # a fresh clone has no toolchain/ext
            if f not in ("ext", "simtest", "stock307"):
                os.symlink(os.path.join(ROOT, d, f), os.path.join(base, d, f))
    os.symlink(ROOT + "/fpga", base + "/fpga")
    for name, (src, _) in refs.items():
        if name not in absent:
            write(os.path.join(base, "toolchain/ext", src), content(name))


def execute(place="y0", damage=None, absent=(), call=analyzer):
    """-> (exit code, output) of the check on a fresh run; damage(run directory) changes files
    before it"""
    with tempfile.TemporaryDirectory() as tmp:
        run, refs = tmp + "/s7pnr_s1", references(place)
        make_run(run, place)
        workdir(tmp + "/hds307s", refs, absent)
        for name, (_, files) in refs.items():
            for f, data in files.items():
                write("%s/oracles/%s/%s" % (run, name, f), data)
            write("%s/oracles/%s/src.md5" % (run, name), hashlib.md5(content(name)).hexdigest())
        if damage:
            damage(run)
        pll_ref_cmp.REFERENCE = pll_ref_cmp.REFERENCE._replace(
            sha256=hashlib.sha256(STOCK_FILE).hexdigest())
        pll_post.subprocess = type("Calls", (),
                                   {"call": staticmethod(call), "STDOUT": subprocess.STDOUT})
        sys.argv, out, rc = ["pll_post.py", run, "s7pnr_s1", run + "/meta.json"], io.StringIO(), 0
        os.chdir(tmp + "/hds307s")
        try:
            with contextlib.redirect_stdout(out):
                pll_post.main()
        except SystemExit as e:
            rc = e.code
        finally:
            os.chdir(ROOT)
        return rc, out.getvalue()


def case(name, want, absent=(), forbid=(), rc=1, **options):
    """one run: its exit code, the texts that have to be in the output and those that must not"""
    got, out = execute(absent=absent, **options)
    last = out.splitlines()[-1] if out else ""
    faults = ["missing: " + w for w in want if w not in out] + ["unwanted: " + f for f in forbid
        if f in out]
    if got != rc:
        faults.append("rc %s, expected %s" % (got, rc))
    if (last == "PLL_POST PASS s7pnr_s1") != (rc == 0) or (rc
                                                           and not last.startswith(
                                                               "PLL_POST FAILED s7pnr_s1: ")):
        faults.append("last line: " + last)
    print("%s %s" % ("FAIL" if faults else "ok  ", name))
    if faults:
        bad.append(name)
        print("\n".join("     " + x[:300] for x in faults))
        print("\n".join("     | " + ln[:300] for ln in out.splitlines() if " FAIL" in ln
                        or "VOID" in ln or "RUN" in ln))


def edit(name, change):
    """a damage: change(data) of one JSON file"""
    def damage(run):
        path = os.path.join(run, name)
        data = json.load(open(path))
        change(data)
        write(path, data)
    return damage


def edit_cells(name, change):
    return edit(name, lambda d: change(d["modules"]["top"]["cells"]))


def replace(name, old, new):
    def damage(run):
        path = os.path.join(run, name)
        text = open(path).read()
        assert old in text, (name, old)
        write(path, text.replace(old, new))
    return damage


def remove(name):
    return lambda run: os.rename(os.path.join(run, name), os.path.join(run, name + ".gone"))


def without(terms, name, decoded="tiles/decoded.json"):
    """a damage of tiles/decoded.json: a tile loses one term"""
    return edit(decoded, lambda d: d[terms]["terms"].remove(name))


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

    def no_endpoint(command, **options):
        rc = analyzer(command, **options)
        if "prjeagle.sta.analyze" in command:
            path = command[command.index("--tsv") + 1]
            rows = open(path).read().splitlines(True)
            write(path, "".join(row for row in rows if NWE_NET not in row))
        return rc
    case("bus pin feeds a PLL only", (idle,), rc=0, forbid=(" FAIL", "VOID"), call=no_endpoint,
         damage=replace("hds.v", slice_clock, reference))
    case("bus pin feeds a PLL only, yet has an endpoint", (
        idle, "PNR VOID: pad clock %s counted as refclk-only but has STA endpoints" % NWE_NET),
         damage=replace("hds.v", slice_clock, reference))
    case("bus pin feeds a PLL and a data input", ("PNR VOID: bus clock exmc_nwe",), call=no_endpoint,
         forbid=(idle,), damage=replace("hds.v", slice_clock, reference + ";\n  EG_PHY_LSLICE x1y1_s2 (.a(%s))" % NWE_NET))


def clock_of_pads_only():
    """a clock without an endpoint passes only if it feeds pad registers alone and each has its line in
    the pad report; the domain leaves sta_domains.json, whose names need endpoints"""
    nets = ("pll0_clkc_1", "clk_cap125_ps")

    def no_endpoint(command, **options):
        rc = analyzer(command, **options)
        if "--tsv" in command:
            path = command[command.index("--tsv") + 1]
            rows = open(path).read().splitlines(True)
            write(path, "".join(row for row in rows if row.split("\t")[1] not in nets))
        return rc

    def loads(*cells):
        return replace("hds.v", "\nendmodule", "".join("\n  %s;" % c for c in cells) + "\nendmodule")
    lane = "EG_PHY_PAD #(\n    .IDDRMODE(\"DDRX2\"))\n  pad_iol4_r_x40y2_0 (.ipad(lvds_lane0), .isclk(pll0_clkc_1))"
    clock = "EG_PHY_PAD pad_iol4_r_x40y41_2 (.opad(lvds_clk_out0), .osclk(pll0_clkc_1))"
    register = "EG_PHY_MSLICE x5y5_s0 (.clk(pll0_clkc_1))"
    other = "EG_PHY_PAD pad_iol4_r_x40y50_2 (.opad(lvds_clk_out1), .osclk(pll0_clkc_1))"
    shown, none = "2 loads, all clock pins of pad registers", "PNR VOID: 0 cap125 endpoints"
    case("a clock of pad registers only", (shown, "1 input windows, 1 outputs", "NOT JUDGED"), rc=0,
         forbid=(" FAIL", "VOID"), call=no_endpoint, damage=loads(lane, clock))
    case("a fabric register without an endpoint on it", (none, "1 of 3 loads are no clock pin of a pad register "
         "(first: EG_PHY_MSLICE x5y5_s0.clk[0])"), forbid=(shown,), call=no_endpoint, damage=loads(lane, clock, register))
    case("a pad register without its line", (none, "pad register pad_iol4_r_x40y50_2.osclk[0] (clock pll0_clkc_1) has no line"),
         forbid=(shown,), call=no_endpoint, damage=loads(lane, clock, other))
    case("a clock net without a load", (none, "has no load in hds.v"), call=no_endpoint)


def lane_windows():
    """the lanes of the board with a converter link on a clock of this run: all in the pad report, and
    together they leave two steps of the delay search"""
    search = SimpleNamespace(**{**vars(LANE_SEARCH), "clock": "cap125"})
    worst = "setup -0.445 (lane_a1) + hold 1.256 (lane_a0)"

    def report(change=lambda rows: rows, windows=lambda n: (-0.588, 1.256) if n in (0, 15) else (-0.445, 1.084)):
        rows = ["IOREG IN %s %s clk pll0_clkc_1 edges rise+fall vccio 2.5 -> window at clock root: setup %.3f hold %.3f\n" % (
            port, pad, *windows(n)) for n, (port, pad) in enumerate(search.lanes)]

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
        case("16 lanes as routed", ("LANES PASS 16 lanes: " + worst + " of a bit of 2.000 ns leave 1.189 ns", "limit 0.500 ns"),
             rc=0, call=report())
        case("one lane 1 ns late", ("LANES FAIL 16 lanes: setup 0.555 (lane_b2) + hold 1.256 (lane_a0)", "leave 0.189 ns"),
             call=report(windows=lambda n: (0.555, 0.084) if n == 10 else (-0.588, 1.256) if n in (0, 15) else (-0.445, 1.084)))
        case("a lane without a window", ("LANES FAIL lane lane_a3 (pad_iol4_r_x40y14_2) has no input window",),
             forbid=("LANES PASS",), call=report(lambda rows: rows[:3] + rows[4:]))
        case("a lane at one edge", ("LANES FAIL lane lane_a0 takes data at the edges rise, rise+fall expected",),
             forbid=("LANES PASS",), call=report(lambda rows: [rows[0].replace("rise+fall", "rise")] + rows[1:]))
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


def reset_from(net, driver, name="nl/nets.json"):
    """a damage: another driver of a PLL's reset net"""
    return edit(name, lambda d: d[net].update(drivers=[driver]))


def together(*damages):
    def damage(run):
        for d in damages:
            d(run)
    return damage


def pll0_table(**fields):
    """other declarations for PLL0; the caller puts the table of the board back"""
    table = pll_ref_cmp.REFERENCE
    row = table.plls["u_clocks.pll0"]._replace(**fields)
    pll_ref_cmp.REFERENCE = table._replace(plls={**table.plls, "u_clocks.pll0": row})


def declared_pin():
    """a declared pin difference to the factory image: both sides have the declared forms, else the
    declaration is stale (no difference) or has drifted (another one). The table declares no pin
    now, so a made-up entry stands in it"""
    stock_nets, gnd = "oracles/stock_factory/nl/nets.json", ["const", "gnd"]
    fault = "PLL FAIL u_clocks.pll0 on X0Y0/PLL vs stock pll0 x0y0: declared pin reset %s\n"
    drift = fault % "drift: ours %s stock %s, declared fabric / const gnd"
    known = pll_ref_cmp.REFERENCE
    pll0_table(pins={"reset": ("fabric", "const gnd", "made up")})
    case("declared pin: both forms as declared", (
        "pin:reset (ours fabric, stock const gnd: made up)",), rc=0, forbid=(" FAIL", "VOID"),
         damage=reset_from("pll0_rst", gnd, stock_nets))
    case("declared pin: stale, both forms equal",
         (fault % "stale: ours and stock both fabric",))
    case("declared pin: drift of our form", (drift % ("pll", "const gnd"),),
         damage=together(reset_from("pll0_rst", gnd, stock_nets),
                         reset_from("pll0_rst", ["pll3", "clkc0"])))
    case("declared pin: drift of the factory form", (drift % ("fabric", "const vcc"),),
         damage=reset_from("pll0_rst", ["const", "vcc"], stock_nets))
    pll_ref_cmp.REFERENCE = known


def declared_term():
    """a declared term difference that is not there: our image runs an output declared as off"""
    case("declared term not present", (
        "PLL FAIL u_clocks.pll0 on X0Y0/PLL vs stock pll0 x0y0: "
        "declared -WIRE(PLL_CLKC2) not present\n",),
         damage=edit("tiles/decoded.json",
                     lambda d: d["pll_m_x0y0"]["terms"].append("WIRE(PLL_CLKC2)")))
    known = pll_ref_cmp.REFERENCE
    pll0_table(settings=(Setting(("+OURS",), (), "made up"),))
    case("declared setting", ("+OURS (made up)",), rc=0, forbid=(" FAIL", "VOID"),
         damage=tile_terms("pll_m_x0y0", "OURS"))
    case("declared setting not present", (STOCK_PLL0 + "declared +OURS not present\n",))
    pll_ref_cmp.REFERENCE = known


def image_of_one_pll():
    """a PLL with a reference image of its own is compared with that one. A wrong input divider in the
    built image puts the clocks of the converter link at a wrong rate: no lock, no trace"""
    known, image = pll_ref_cmp.REFERENCE, "toolchain/ext/stock307/pll0.bin"
    pll0_table(image=ImageFile(image, hashlib.sha256(OWN_FILE).hexdigest()))
    own = "stock_" + pll_ref_cmp.REFERENCE.plls["u_clocks.pll0"].image.sha256[:8]
    divider = "SELECTOR(PLL,REFCLK_DIV,0)"
    case("image of one PLL", ("STOCK ok u_clocks.pll0", "STOCK ok u_clocks.pll3"), rc=0,
         forbid=(" FAIL", "VOID", "not run"))
    case("image of one PLL: another divider", (STOCK_PLL0 + "-" + divider, "STOCK ok u_clocks.pll3"),
         damage=tile_terms("pll_m_x0y0", divider, name="oracles/%s/tiles/decoded.json" % own))
    case("image of one PLL: absent", ("comparison not run: " + image, "STOCK ok u_clocks.pll3"),
         (own,), forbid=(" FAIL", "VOID", "STOCK ok u_clocks.pll0"), rc=0)
    pll_ref_cmp.REFERENCE = known


def void_pin_compare():
    """two decodes without the reset pin are equal, yet nothing was compared. The design ties the
    reset to 1, where an open pin is right, so no other rule fails"""
    def tied(name):
        return together(*(edit_cells(f, lambda c: c["u_clocks." + name]["connections"].update(
            reset=["1"])) for f in ("routed.json", "synth.json")))

    def no_reset(net, *files):
        return together(*(edit(f, lambda d: d.pop(net)) for f in files))
    ours, stock = "nl/nets.json", "oracles/stock_factory/nl/nets.json"
    oracle = "oracles/g4p_T7_x40y0/nl/nets.json"
    case("pin compare void: factory image", (
        "PLL FAIL u_clocks.pll0 on X0Y0/PLL vs stock pll0 x0y0: "
        "pin compare void: reset ours absent stock absent\n",),
         damage=together(tied("pll0"), no_reset("pll0_rst", ours, stock)))
    case("pin compare void: vendor tool's design", (
        "PLL FAIL u_clocks.pll3 on X40Y0/PLL: tile/pins differ from TD oracle g4p_T7_x40y0: "
        "pin compare void: reset pin ours absent TD absent (25 / 25 pins)\n",), ("stock_factory",),
         damage=together(tied("pll3"), no_reset("pll3_rst", ours, oracle)))
    case("reset tied to 1 on both sides and named", ("STOCK ok u_clocks.pll0",), rc=0,
         forbid=(" FAIL", "VOID"), damage=together(tied("pll0"), *(
             reset_from("pll0_rst", ["const", "vcc"], f) for f in (ours, stock))))


def tile_terms(tile, *more, only=None, name="tiles/decoded.json"):
    """a damage: a tile has more terms, or `only` these"""
    return edit(name, lambda d: d[tile].update(
        terms=(d[tile]["terms"] if only is None else only) + list(more)))


def raw_bits(cell, bits, side=""):
    """a damage: another raw record of a PLL, of a reference design with side = its directory"""
    return lambda run: write("%s/%sdump/bram/t1_id00%s.bin" % (run, side, cell[3]),
                             raw_record(bits))


STOCK_DIR, HOME_DIR = "oracles/stock_factory/", "oracles/g4p_T7_x40y0/"
STOCK_PLL0 = "PLL FAIL u_clocks.pll0 on X0Y0/PLL vs stock pll0 x0y0: "
ORACLE = "PLL FAIL u_clocks.pll3 on X40Y0/PLL: tile/pins differ from TD oracle g4p_T7_x40y0: "


def declared_pin_ground():
    """the pib letter of a declared pin is tied to GND exactly where the pin is const gnd. The pin
    entry is that of a recorded decode (work/fpga/v_burst: pll0 reset at x0y0 a1), the declaration
    is made up as in declared_pin()"""
    def lettered(name):
        return edit(name + "nl/cells.json",
                    lambda d: d["pll0"]["pins"].update(reset=[[0, 0, "a1"], "in"]))
    forms = together(lettered(""), lettered(STOCK_DIR),
                     reset_from("pll0_rst", ["const", "gnd"], STOCK_DIR + "nl/nets.json"))
    tied = tile_terms("x0y0", "ARCVAL(A1,GND)", name=STOCK_DIR + "tiles/decoded.json")
    fault = STOCK_PLL0 + "pib %s x0y0 A1 GND %s but declared pin reset form %s"
    known = pll_ref_cmp.REFERENCE
    pll0_table(pins={"reset": ("fabric", "const gnd", "made up")})
    case("declared pin: its letter tied where it is const gnd", ("STOCK ok u_clocks.pll0",), rc=0,
         forbid=(" FAIL", "VOID", "PIB NOTE"), damage=together(forms, tied))
    case("declared pin: const gnd, its letter not tied",
         (fault % ("stock", "False", "const gnd") + "\n",), damage=forms)
    case("declared pin: fabric, its letter tied", (fault % ("ours", "True", "fabric"),),
         damage=together(forms, tied, tile_terms("x0y0", "ARCVAL(A1,GND)")))
    pll_ref_cmp.REFERENCE = known


def ground_ties():
    """the GND ties of both pib tiles against the factory image"""
    stock = STOCK_DIR + "tiles/decoded.json"
    case("pib GND: the same letters", ("STOCK ok u_clocks.pll0",), rc=0, forbid=(" FAIL", "VOID"),
         damage=together(*(tile_terms(t, "ARCVAL(B4,GND)", name=f) for t in ("x0y0", "x1y0")
                           for f in ("tiles/decoded.json", stock))))
    case("pib GND: a letter of ours only", (STOCK_PLL0 + "pib x1y0 GND B4 vs stock x1y0 GND -\n",),
         damage=tile_terms("x1y0", "ARCVAL(B4,GND)"))
    case("pib GND: a letter of the factory image only", (
        STOCK_PLL0 + "pib x0y0 GND - vs stock x0y0 GND B4\n",),
         damage=tile_terms("x0y0", "ARCVAL(B4,GND)", name=stock))


def bits_below_terms():
    """raw records and unexplained bits; the design of the vendor tool: records differ if and only
    if the terms do"""
    case("raw record missing", (STOCK_PLL0 + "raw PLL record missing (ours False, stock True)\n",),
         damage=remove("dump/bram/t1_id000.bin"))
    case("oracle: other raw record, equal terms", (
        ORACLE + "raw PLL record 1 bits differ, terms equal: unexplained\n",), ("stock_factory",),
         damage=raw_bits("pll3", [5], HOME_DIR))
    case("oracle: other terms, equal raw record", (
        ORACLE + "raw PLL record 0 bits differ, terms differ: unexplained\n",), ("stock_factory",),
         damage=tile_terms("pll_m_x40y0", "MADE_UP", name=HOME_DIR + "tiles/decoded.json"))
    case("unexplained bits in the factory image", (
        STOCK_PLL0 + "stock tile x1y0 3 decode mismatches (bits unexplained)\n",),
         damage=replace(STOCK_DIR + "tiles/tiles.txt", ".tile x1y0 x mismatches=0",
                        ".tile x1y0 x mismatches=3"))
    unlisted = replace(STOCK_DIR + "tiles/tiles.txt", ".tile x1y0 x mismatches=0\n", "")
    case("tile of the factory image decoded, not listed", (
        STOCK_PLL0 + "stock tile x1y0 is decoded, not in tiles.txt\n",), damage=unlisted)
    # the decoder leaves a tile without a set bit out of both files
    case("empty tile of the factory image", ("STOCK ok u_clocks.pll0",), forbid=(" FAIL",), rc=0,
         damage=together(unlisted, edit(STOCK_DIR + "tiles/decoded.json",
                                        lambda dec: dec.pop("x1y0"))))


def oracle_differs():
    """our PLL3 against the vendor tool's design: a damage of that design for each rule"""
    tiles, nets = HOME_DIR + "tiles/decoded.json", HOME_DIR + "nl/nets.json"
    direct, arm = "oracles/g4p_T7_x0y71/", "oracles/g1g_T7_x40y71/"
    case("oracle: another reference input", (
        ORACLE + "-ARCVAL(REFCLK,REFCLK_10) +ARCVAL(REFCLK,REFCLK_11)\n",), ("stock_factory",),
         damage=together(raw_bits("pll3", [235], HOME_DIR), tile_terms(
             "pll_m_x40y0", only=pll_terms("REFCLK_10"), name=tiles)))
    case("oracle: another reference pad", (
        "TD oracle g1g_T7_x40y71: ref pad ours gclkiot_4 (20, 71, 1) TD [(22, 71, 1)]\n",),
         place="arm", damage=edit(arm + "nl/cells.json",
                                  lambda d: d["pad_iol4_t_x20y71_1"].update(x=22)))
    case("oracle: other terms of the clock tile", (
        "g4p_T7_x0y71: -pll_pll_x0y71:MADE_UP +pll_pll_x0y71:ARCVAL(FBCLK,PIO2PLL_4)\n",),
         place="y71", damage=tile_terms("pll_pll_x0y71", "MADE_UP", name=direct +
                                        "tiles/decoded.json", only=["ARCVAL(REFCLK,PIO2PLL_4)"]))
    case("oracle: another clock entry", (ORACLE + "CLK0<- ours GCLKn TD LOCALn\n",),
         damage=tile_terms("x40y0", only=["ARCVAL(CLK0,LOCAL1)"], name=tiles))
    case("oracle: another form of a pin", (ORACLE + "reset ours const gnd TD const vcc\n",),
         damage=reset_from("pll3_rst", ["const", "vcc"], nets))
    case("oracle: a control pin is open", (
        "PNR VOID: TD oracle g4p_T7_x40y0 pin stdby open (oracle RTL must tie it)\n",),
         damage=edit(nets, lambda d: d["gnd"]["sinks"].remove(["pll3", "stdby"])))


def factory_differs():
    """PLL0 against the factory image: a difference that no declaration names"""
    case("factory image: undeclared terms", (STOCK_PLL0 + "-THEIRS +OURS\n",), damage=together(
        tile_terms("pll_m_x0y0", "OURS"),
        tile_terms("pll_m_x0y0", "THEIRS", name=STOCK_DIR + "tiles/decoded.json")))
    case("factory image: undeclared form of a pin", (
        STOCK_PLL0 + "pin reset ours fabric stock const gnd\n",),
         damage=reset_from("pll0_rst", ["const", "gnd"], STOCK_DIR + "nl/nets.json"))


def derived_declaration():
    """PLL3 at x0y71: its declared terms and raw bits come from two designs of the vendor tool"""
    direct, off = "oracles/g4p_T7_x0y71/", off_terms("u_clocks.pll3")[1]
    case("pll3: a raw record is missing", ("PNR VOID: pll3 raw records missing: g4p_T7_x40y0\n",),
         place="y71", damage=remove(HOME_DIR + "dump/bram/t1_id003.bin"))
    case("pll3: designs of two builds", (
        "PNR VOID: pll3 derived raw bits [5, 235] outside the reference-select field "
        "[235, 236, 244, 245] (g4p_T7_x0y71 vs g4p_T7_x40y0 not one build)\n",), place="y71",
         damage=together(raw_bits("pll3", [5], HOME_DIR), raw_bits("pll3", [5] + off, STOCK_DIR)))
    # ours without the bit and one more term in the vendor tool's design: no other rule fails
    case("pll3: the factory image has the declared raw bit too", (
        "PLL FAIL u_clocks.pll3 on X0Y71/PLL: declared raw bits [235] not TD-backed "
        "(g4p_T7_x0y71 == stock there)\n",), place="y71", damage=together(
            raw_bits("pll1", []), raw_bits("pll3", [235] + off, STOCK_DIR),
            tile_terms("pll_m_x0y71", "MADE_UP", name=direct + "tiles/decoded.json")))
    case("pll3: a declared term that the vendor tool does not write", (
        "PLL FAIL u_clocks.pll3 on X0Y71/PLL: declared +ARCVAL(REFCLK,PIO2PLL_4) not in TD "
        "g4p_T7_x0y71\n",), place="y71",
         damage=without("pll_m_x0y71", "ARCVAL(REFCLK,PIO2PLL_4)", direct + "tiles/decoded.json"))


def reference_unusable():
    """a reference design that does not decode, and an output declared as off that is in use"""
    decode_file, known = pll_ref_cmp.eg4_decode.decode, pll_ref_cmp.REFERENCE

    def declare_used(_run):
        pll0_table(off=((0, (), ()),))
    # eg4_decode.decode returns the exit code of the step that failed
    pll_ref_cmp.eg4_decode.decode = lambda src, path, log: 1
    case("reference not decodable", ("PNR VOID: reference toolchain/ext/stock307/fpga.bin not "
                                     "decodable (", "/oracles/stock_factory/decode.log)\n"),
         damage=lambda run: write(run + "/" + STOCK_DIR + "src.md5", "of another file"))
    pll_ref_cmp.eg4_decode.decode = decode_file
    case("an output declared as off is in use", (
        "PNR VOID: compare stopped: AssertionError: u_clocks.pll0 output 0 is in use\n",),
         damage=declare_used)
    pll_ref_cmp.REFERENCE = known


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


def main():
    for group in (counted_endpoints, passes, moved_rules, changed_behaviour, rules, declared_pin, declared_term,
                  void_pin_compare, declared_pin_ground, ground_ties, bits_below_terms,
                  oracle_differs, factory_differs, derived_declaration, reference_unusable,
                  rule_that_stops):
        group()
    print("PLL_POST_TEST %s" % ("FAIL: %d cases" % len(bad) if bad else "PASS"))
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
