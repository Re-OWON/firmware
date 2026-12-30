"""Made-up runs of the per-seed PLL check for its tests pll_post_test.py and pll_ref_cmp_test.py (no
tool, no factory file, nothing written outside a temporary directory; cwd = any). A run has PLL0 at
X0Y0 and PLL3 at one of three places: "y0" = X40Y0 (its pad over a global clock), "y71" = X0Y71 (its
pad directly), "arm" = X40Y71 (the pad-T7 arm). case() damages one file or takes a reference design
away and names the lines that have to appear. Only the timing analyzer is replaced, by one that
reports an endpoint on every clock it is given."""
import contextlib
import copy
import hashlib
import io
import json
import os
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "../../.."))
os.chdir(ROOT)                               # the modules take their paths from hds307s/
os.environ.pop("PRJ_NEW", None)              # the cases choose the checkout themselves
os.environ["PRJEAGLE_DB"] = "no database, the analyzer is replaced"
sys.path.insert(0, HERE)
from lane_report_fakes import lane_rows  # noqa: E402
import pll_post  # noqa: E402
import pll_ref_cmp  # noqa: E402  (puts fpga/ on the path)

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
# the lines of an output and of a lane in a pad report of the routed test design fpga/boards/lvds_pads, with the net of this run
PAD_LINES = (
    "   1 OUT lvds_clk_out0  opad from pll0_clkc_1 (output register)                      arrival    4.500 ns\n"
    + "".join(lane_rows([("lvds_lane0", "pad_iol4_r_x40y2_0")], "pll0_clkc_1")))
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
    if own:
        refs["stock_" + own.sha256[:8]] = (own.path.removeprefix("toolchain/ext/"), refs["stock_factory"][1])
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


def no_endpoint(*nets):
    """an analyzer that finds no endpoint on these clock nets"""
    def call(command, **options):
        rc = analyzer(command, **options)
        if "--tsv" in command:
            path = command[command.index("--tsv") + 1]
            rows = open(path).read().splitlines(True)
            write(path, "".join(row for row in rows if row.split("\t")[1] not in nets))
        return rc
    return call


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


def execute(place="y0", damage=None, absent=(), call=analyzer, words=()):
    """-> (exit code, output) of the check on a fresh run; damage(run directory) changes files
    before it, words = further arguments of the check"""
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
        pll_post.subprocess = type("Calls", (), {"call": staticmethod(call), "STDOUT": subprocess.STDOUT})
        sys.argv, out, rc = ["pll_post.py", run, "s7pnr_s1", run + "/meta.json", *words], io.StringIO(), 0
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
    faults = ["missing: " + w for w in want if w not in out] + ["unwanted: " + f for f in forbid if f in out]
    if got != rc:
        faults.append("rc %s, expected %s" % (got, rc))
    if (last == "PLL_POST PASS s7pnr_s1") != (rc == 0) or (rc and not last.startswith("PLL_POST FAILED s7pnr_s1: ")):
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


def reset_from(net, driver, name="nl/nets.json"):
    """a damage: another driver of a PLL's reset net"""
    return edit(name, lambda d: d[net].update(drivers=[driver]))


def together(*damages):
    def damage(run):
        for d in damages:
            d(run)
    return damage


def tile_terms(tile, *more, only=None, name="tiles/decoded.json"):
    """a damage: a tile has more terms, or `only` these"""
    return edit(name, lambda d: d[tile].update(
        terms=(d[tile]["terms"] if only is None else only) + list(more)))


def finish(name, groups):
    """runs the groups of cases of a test; last line <name> PASS|FAIL, exit code 0 = PASS"""
    for group in groups:
        group()
    print("%s %s" % (name, "FAIL: %d cases" % len(bad) if bad else "PASS"))
    sys.exit(1 if bad else 0)
