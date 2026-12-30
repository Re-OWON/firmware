#!/usr/bin/env python3
"""Per-seed check after routing: the PLL rules and the static timing of the decoded bitstream (cwd =
hds307s/; run by the seed flow and the packaging). Usage: pll_post.py RUN_DIR NAME META [restore]
(META = eg4x20_meta.json of the run's chip database; restore = the clock list of the restore image). Reads the decode, hds.v, dec.sdf and fpga.bin of
RUN_DIR; writes sta.txt, sta.tsv, io.txt (a clock without an endpoint, a board with lanes), newfail.txt, sta_domains.json, sta_loads.json,
pad_clocks.json (the clocks of pad registers only), gclk_through.txt, hds_thru.v there. The rules decide and need no reference design; one that is there
is compared too, and a difference fails. Last line "PLL_POST PASS <name>" (exit 0): every rule ran,
nothing failed; else "PLL_POST FAILED ..." (exit 1, 2 = usage). "TD" / "TD-seen" in a line = the
vendor tool (Tang Dynasty) builds that configuration."""
import hashlib
import json
import os
import re
import subprocess
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, "toolchain")
sys.path.insert(0, "fpga")
import prjeagle_env  # noqa: E402
import pll_run  # noqa: E402  (puts the pinned prjeagle on the path)
from pll_run import ARM_FUNC, ARM_PAD, CTL_NAMES, NL, SITE_K, Report, Run, Void  # noqa: E402
import ioclk_kinds  # noqa: E402
import lane_windows  # noqa: E402
import noreg_loads  # noqa: E402
import pad_only_clocks  # noqa: E402
import pll_ref_cmp  # noqa: E402
from boards import BOARD  # noqa: E402  (stdlib only)
from common import clock_table  # noqa: E402

TIMING = "toolchain/nextpnr_eg4"
# the only site where the vendor tool builds DYNCFG
DYNCFG_BELS = ("X0Y0/PLL",)
PAD_T7_NET = "pad_iol4_t_x20y71_1_di"        # decoded net of the oscillator pad
CTL_PINS = r"(daddr_\d|di_\d|dclk|dcs|dwe|stdby|psclk|psclksel_\d|psdown|psstep|reset)$"


# ---- rules: each prints its lines, counts its failures in the report and returns how many things
# it judged; None or 0 means that it did not run, which fails the seed (run_rules)

def pll_outputs(clocks):
    """PLL cell -> (output number, MHz of the analysis, short clock name) of every output with a load,
    from a clock list of the source (the core clock at its sign-off period)"""
    outs = {}
    for pll, k, net, mhz in clocks:
        outs.setdefault("%s.%s" % (clock_table.HIER, pll), []).append(
            (k, "%.6g" % clock_table.analysis_mhz(net, mhz), clock_table.short_name(net)))
    return outs


def pad_fault(run, pll):
    """why the vendor tool does not route this pad reference into refclk_11, "" if it does: a global
    pad on the PLL's own PIO2PLL sides goes there directly; a gpll pad of another PLL is an error;
    its own one as single load takes PIO2PLL_8/9"""
    func = run.pad_func(pll.refclk)
    m = re.match(r"gclkio([lrtb])_\d$", func)
    if m and m.group(1) in NL.PIO2PLL_SIDES[pll.ptype]:
        return "%s on the PIO2PLL sides %s (TD: PIO2PLL)" % (func, NL.PIO2PLL_SIDES[pll.ptype])
    if not func:
        return "pad without a gclkio / gpll function (no TD oracle)"
    m = re.match(r"gpll(\d)_clkin\d$", func)
    if m and m.group(1) != pll.ptype[3]:
        return "%s of another PLL (TD: TD_ERROR single load / REFCLK_10 with loads)" % func
    if m and run.users.get(pll.refclk[0], 0) == 1:
        return "%s as single load (TD: PIO2PLL_8/9)" % func
    if m and pll.ptype == "pll2":
        return "%s with fabric loads at pll2 (TD: REFCLK_10)" % func
    return ""


def refclk_11(run, pll):
    """(ok text, fault text) of a reference on REFCLK_11, which the routing tile feeds: only over a
    global clock net, except an own gpll pad with fabric loads (local routing)"""
    kind, sources = run.ref_class(pll.refclk), run.clk0(pll)
    over_global = [bool(re.match(r"GCLK\d+$", s)) for s in sources]
    if kind == "pad":
        if run.own_gpll_loads(pll):
            if not (sources and all(re.match(r"LOCAL\d+$", s) for s in sources)):
                return "", "own gpll pad with loads, CLK0 sources %s (TD: LOCALn only)" % sources
        elif not any(over_global):
            return "", "pad clock into refclk_11 not from a global (fabric route, not TD-seen)"
        fault = pad_fault(run, pll)
        if fault:
            return "", "pad clock %s into refclk_11" % fault
    elif kind == "osc":
        return "", "OSC reference into refclk_11 (TD g5_ref_osc: REFCLK,OSC only)"
    elif not (sources and all(over_global)):
        return "", "%s reference into refclk_11, CLK0 sources %s (TD: GCLKn only)" % (kind, sources)
    return "refclk_11 (%s; TD t_pll / t_casc)" % ("pad, global" if kind == "pad" else kind), ""


def pads_with(run, func):
    """places of the decoded pads that have this clock function"""
    return [(d["x"], d["y"], d["site"]) for d in run.nl.values() if func and d.get("clock_pad") == func]


def refclk_10(run, pll):
    """(ok text, fault text) of a reference on REFCLK_10: only the pad-T7 arm (pll_run.ARM_*)"""
    if not run.on_t7_arm(pll):
        return "", ("refclk_10 (fabric a0): TD-only site, no silicon read (validated only pll3 at X40Y71/PLL from "
                    "pad T7, read on silicon)")
    func, want = run.pad_func(pll.refclk), run.ref_pad(pll.refclk)
    got = pads_with(run, func)
    if func != ARM_FUNC or want != ARM_PAD or got != [want]:
        return "", ("refclk_10 pad identity: function '%s' decoded at %s, design reference pad at %s "
                    "(pad-T7 arm: only %s x%dy%d.%d = T7)" % ((func, got, want, ARM_FUNC) + ARM_PAD))
    if not run.gclk_pad_ref(pll):      # measured only with the explicit buffer
        return "", "refclk_10 (a0) without the silicon-read GCLK shape (no EG_PHY_GCLK on pad T7 in synth.json)"
    return "refclk_10 from pad %s x%dy%d.%d (pad-T7 arm, read on silicon; tile vs TD oracle g1g_T7 below)" % ((func,) + want), ""


def ref_osc(run, pll):
    """(ok text, fault text) of the internal oscillator as reference: only at X0Y71, measured only
    with divider 26"""
    # an integer or a binary string
    kind, div = run.ref_class(pll.refclk), pll.cell["parameters"].get("REFCLK_DIV", 1)
    div = int(div, 2) if isinstance(div, str) and set(div) <= {"0", "1"} else int(div)
    if kind != "osc" or pll.bel != "X0Y71/PLL":
        return "", "REFCLK,OSC with reference %s (TD g5_ref_osc: EG_PHY_OSC on X0Y71 only)" % kind
    if div != 26:
        return "", "refclk OSC with REFCLK_DIV %d (silicon-read only at 26)" % div
    return "refclk OSC, REFCLK_DIV 26 (TD g5_img3tpo_x0y71; read on silicon)", ""


def ref_direct(run, pll):
    """(ok text, fault text) of a pad reference on the direct input PIO2PLL_n: the decoded pad of
    that input's clock function must be the design's reference pad, else the PLL runs from the
    neighbour pad"""
    index = NL.pio2pll_index(pll.ptype, pll.terms, pll.pll_terms)
    if index is None:
        return "", "no TD-seen reference source (%s)" % sorted(a for a in pll.terms if "REFCLK" in a)
    func = NL.PIO2PLL[pll.ptype][index][0]
    m = re.match(r"gckio([lrtb])_(\d)$", func)
    if m:                              # the premux arc picks the pad of a pair
        side, k = m.group(1), int(m.group(2))
        arc = "ARCVAL(GCKIO%s_%d,GCLKIO%s_%d)" % (side.upper(), k, side.upper(), k + 4)
        upper = any(arc in v["terms"] for t, v in run.dec.items() if t.startswith("gclk_premux_"))
        func = "gclkio%s_%d" % (side, k + 4 if upper else k)
    got, want = pads_with(run, func), run.ref_pad(pll.refclk)
    if want is None or got != [want]:
        return "", "PIO2PLL_%d = %s at %s, design reference pad at %s" % (index, func, got, want)
    return "refclk PIO2PLL_%d from pad %s x%dy%d.%d (TD-seen)" % ((index, func) + want), ""


def pll_reference(run, report):
    """every PLL sits on a PLL site, its tile is configured, and its reference and feedback use an
    input the vendor tool uses"""
    for name, bel in run.unplaced.items():
        report.fail("PLL FAIL %s: BEL %s unknown" % (name, bel))
    for name, pll in run.plls.items():
        where = "%s on %s" % (name, pll.bel)
        if name not in run.synth["cells"]:
            report.fail("PLL FAIL %s: synth.json without this cell (the reference class needs the GCLKs)" % where)
            continue
        if run.gclk_pad_ref(pll) and not run.on_t7_arm(pll):
            report.fail("PLL FAIL %s: gclkio pad reference with explicit GCLK = TD REFCLK_10 class: TD-only site (validated only "
                        "pll3 at X40Y71/PLL from pad T7, read on silicon)" % where)
        if "COMP(PLL)" not in pll.terms:
            report.fail("PLL FAIL %s: tile %s not configured" % (where, pll.tile))
        judge = next((f for source, f in (("REFCLK_11", refclk_11), ("REFCLK_10", refclk_10), ("OSC", ref_osc))
                      if "ARCVAL(REFCLK,%s)" % source in pll.terms), ref_direct)
        good, fault = judge(run, pll)
        if fault:
            report.fail("PLL FAIL %s: %s" % (where, fault))
        else:
            report.line("PLL ok %s: %s" % (where, good))
        if any(isinstance(b, int) for b in pll.cell["connections"].get("fbclk", [])) and "ARCVAL(FBCLK,FBCLK_8)" not in pll.terms:
            report.fail("PLL FAIL %s: fbclk connected, no FBCLK_8 term" % where)
    return len(run.plls)


def plls_placed(run, report):
    """every PLL of the clock table is in the routed design"""
    for name in run.outs:
        if name not in run.plls:
            report.fail("PLL FAIL %s: not in this image" % name)
    return len(run.outs)


def pll_sites(run, report):
    """dynamic configuration only where the vendor tool builds it; no configured PLL tile without a
    placed cell"""
    for name, pll in run.plls.items():
        if str(pll.cell.get("parameters", {}).get("DYNCFG", "")).strip() == "ENABLE" and pll.bel not in DYNCFG_BELS:
            report.fail("PLL FAIL %s on %s: DYNCFG on a site without a TD DYNCFG oracle (%s)" % (name, pll.bel, DYNCFG_BELS))
    placed = {pll.tile for pll in run.plls.values()}
    tiles = [t for t, v in sorted(run.dec.items()) if t.startswith("pll_m_") and "COMP(PLL)" in v["terms"]]
    for t in tiles:
        if t not in placed:
            report.fail("PLL FAIL %s configured without a placed PLL" % t)
    return len(tiles)


def control_pins(run, report):
    """a control pin is open only where the design ties it to 1 (an open pin reads as 1)"""
    judged = 0
    for name, pll in sorted(run.plls.items()):
        forms = pll_run.pin_forms(run.nets, run.nl, pll.ptype)
        # a control pin that the decode does not name is open
        for p in sorted(set(forms) | set(CTL_NAMES)):
            if re.match(CTL_PINS, p):
                judged += 1
                if forms.get(p, "open") == "open" and run.intent(name, p) != "1":
                    report.fail("PLL FAIL %s on %s: %s OPEN with synth intent %s (control pin must be driven or const gnd)" % (
                        name, pll.bel, p, run.intent(name, p)))
    return judged


def pll_bits_explained(run, report):
    """the decoder explains every bit of the PLL tile and of the two pib tiles that carry its
    pins"""
    judged = 0
    for name, pll in sorted(run.plls.items()):
        for t in pll_run.pll_tiles(pll.site):
            judged += t in run.mismatches
            if t not in run.mismatches:
                report.fail("PLL FAIL %s on %s: tile %s is not in tiles.txt" % (name, pll.bel, t))
            elif run.mismatches[t]:
                report.fail("PLL FAIL %s on %s: ours tile %s %d decode mismatches (bits unexplained)" % (
                    name, pll.bel, t, run.mismatches[t]))
    return judged


def io_register_clocks(run, report):
    """every clocked pad register runs from a tile clock, a global IO clock or the bank IO clock;
    one "IOCLK net" line each (compared by the package diff)"""
    kinds, nets, faults = ioclk_kinds.ioclk_kinds(run.dec)
    for f in faults:
        report.fail("IOCLK FAIL " + f)
    report.line("\n".join(ioclk_kinds.lines(kinds, nets)))
    return len(nets) + len(faults)


def outputs_constrained(run, report):
    """every PLL output with a load is in the clock table, else its clock would be untimed"""
    for name, pll in sorted(run.plls.items()):
        loaded = [i for i, b in enumerate(pll.cell["connections"].get("clkc", [])) if run.users.get(b)]
        listed = [o[0] for o in run.outs.get(name, ())]
        if name not in run.outs or set(loaded) - set(listed):
            report.fail("PNR VOID: routed PLL %s loaded clkc %s, the clock table lists %s: unconstrained clock" % (name, loaded, listed))
    return len(run.plls)


class Clocks:
    """What the timing analysis gets and what it must show."""

    def __init__(self):
        self.args = []       # "<decoded net>=<MHz>"
        # domain -> decoded names of its clock net, at least one of them needs endpoints
        self.names = {}
        self.loads = {}      # domain -> cell inputs on its clock
        self.idle = []       # pad clock nets that must have no endpoint
        self.pad_only = {}   # domain with pad registers only -> {decoded net: MHz}


def pll_clocks(run, report, clocks):
    """the clocks of the PLL outputs under both names of the decode at the placed site"""
    decoded = json.load(open(run.path("net_names.json")))
    kinds = noreg_loads.load_kinds(run.cells)
    skipped = []
    for inst, outs in run.outs.items():
        if inst not in run.plls:
            continue                         # failed in plls_placed
        pll = run.plls[inst]
        report.line("PLL %s on %s = %s" % (inst, pll.bel, pll.ptype))
        for n, mhz, domain in outs:
            nets = [x for x in (decoded.get("%s.clkc_%d" % (pll.ptype, n)), "%s_clkc_%d" % (pll.ptype, n)) if x]
            clocks.args += ["%s=%s" % (x, mhz) for x in nets]
            bit = pll.cell["connections"]["clkc"][n]
            # timed, but no register = no endpoint
            if run.users.get(bit) and kinds[bit] <= noreg_loads.NOREG_LOADS:
                skipped.append((domain, sorted(kinds[bit])))
                continue
            clocks.names[domain], clocks.loads[domain] = nets, run.users.get(bit, 0)
    for domain, loads in sorted(skipped):
        report.line("PLL INFO domain %s: loads only %s, no register -> no STA endpoint expected, endpoint check skipped" % (domain, loads))


def only_references(report, clocks, hds, net, what, domain):
    """True if a pad clock feeds nothing but references of PLLs: it has no register, so it is idle, and
    static_timing fails at any endpoint on it"""
    references = pad_only_clocks.only_references(hds, net)
    if not references:
        return False
    report.line("PLL INFO %s %s: only PLL refclk loads (%d), no %s STA domain (0 endpoints checked)" % (what, net, references, domain))
    clocks.idle.append(net)
    return True


def bus_clocks(report, clocks, hds, rows):
    """clocks from a pin besides clk_in (rows = the bus clocks of the image, clock_table.py), found by the
    ball name of the pad; returns their nets. A pin needs a slice clock, or a PLL that it alone feeds"""
    found = []
    for pin, period in rows:
        nets = pad_only_clocks.pin_nets(hds, pin)
        if len(nets) == 1 and only_references(report, clocks, hds, nets[0], "bus clock", pin):
            clocks.args.append("%s=%.6g" % (nets[0], 1000 / period))
            found += nets
            continue
        n_load = len(re.findall(r"\.clk\(%s\)" % nets[0], hds)) if len(nets) == 1 else 0
        if not n_load:
            report.fail("PNR VOID: bus clock %s: pad nets %s, %d clock loads in hds.v" % (pin, nets, n_load))
            continue
        report.line("PLL INFO bus clock %s: net %s, %d slices, %.3f ns" % (pin, nets[0], n_load, period))
        clocks.args.append("%s=%.6g" % (nets[0], 1000 / period))
        clocks.names[pin], clocks.loads[pin] = nets, n_load
        found += nets
    return found


def pad_clocks(run, report, clocks, hds, bus_nets):
    """the oscillator pad behind a global buffer = the domain clk_in; any other pad on a global = an
    untimed clock"""
    # the expected ones are read from synth.json, so that a renamed instance in hds.v cannot hide
    # one
    ports = run.synth.get("ports", {}).items()
    expected = sorted(p for g in run.synth["cells"].values() if g["type"] == "EG_PHY_GCLK"
                      for p, d in ports if d["direction"] == "input" and g["connections"].get("clki", [])[:1] == d["bits"][:1])
    found = sorted(set(re.findall(r"EG_PHY_GCLK gclk_(pad_\w+) ", hds)) - set(bus_nets))
    # PLL3 on refclk_11 from pad T7: the router's own global, without a buffer in synth.json
    pll3 = run.plls.get("u_clocks.pll3")
    routed_ref = pll3 and "ARCVAL(REFCLK,REFCLK_11)" in pll3.terms and run.ref_class(pll3.refclk) == "pad" \
        and not expected and found == [PAD_T7_NET]
    if not routed_ref and (len(expected) != len(found) or any(p != "clk_in" for p in expected)):
        report.fail("PNR VOID: pad GCLKs synth.json %s (expected only clk_in) vs hds.v %s: clock domain unknown" % (expected, found))
    for net in found:
        if net != PAD_T7_NET:
            report.fail("PNR VOID: pad GCLK %s is not pad T7 (x20y71.1): unconstrained clock" % net)
            continue
        clocks.args.append("%s=%.6g" % (net, BOARD.clock_params.CLK_IN_MHZ))
        if not only_references(report, clocks, hds, net, "pad GCLK", "clk_in"):
            clocks.names["clk_in"], clocks.loads["clk_in"] = [net], len(re.findall(r"\(%s\)" % net, hds)) - 1


def analyzer(run, report):
    """(command, database) of prjeagle.sta.analyze with the inputs of flow_seed.sh: the checkout PRJ_NEW
    (tables.sh) in place of the pinned one, and the bank voltages in pins.adc of the run"""
    database = prjeagle_env.setup()          # also puts the pinned prjeagle on PYTHONPATH
    checkout, voltages = os.environ.get("PRJ_NEW"), run.path("pins.adc")
    if checkout:
        if not os.path.isdir(os.path.join(checkout, "prjeagle")):
            raise Void("no prjeagle in PRJ_NEW=%s" % checkout)
        os.environ["PYTHONPATH"] = os.path.abspath(checkout)
    adc = ["--adc", voltages] if os.path.exists(voltages) else []
    if checkout and not adc:
        report.line("PLL INFO no pins.adc in the run: bank voltages from the decoded bits")
    return ["python3", "-m", "prjeagle.sta.analyze", "--db", database], adc


def pad_report(run, command, adc):
    """the pad paths of the decoded netlist: writes io.txt, returns its text"""
    args = command + [run.path("hds.v"), run.path("dec.sdf")] + adc + ["--io", "."]
    with open(run.path("io.txt"), "w") as f:
        if subprocess.call(args, stdout=f, stderr=subprocess.STDOUT):
            raise Void("prjeagle.sta.analyze --io rc != 0 (%s)" % run.path("io.txt"))
    return open(run.path("io.txt")).read()


def lanes_judged(run, report, clocks, pads):
    """the input windows of the lanes against the width that the delay search of the board needs"""
    search = clock_table.clock_params.LANE_SEARCH
    lines, faults = lane_windows.judge(search, clocks.names.get(search.clock, ()), lane_mhz(run), pads)
    for line in lines:
        report.line("LANES PASS " + line)
    for fault in faults:
        report.fail("LANES FAIL " + fault)


def lane_mhz(run):
    """the rate of the bit clock of the lanes; None: a board or an image (restore) without lanes"""
    search = clock_table.clock_params.LANE_SEARCH
    return next((float(mhz) for outs in run.outs.values() for _, mhz, domain in outs if search and domain == search.clock), None)


def without_endpoint(run, report, clocks, hds, domains, pads):
    """a domain without an endpoint passes only as a clock of pad registers; it leaves the domain lists,
    which name the clocks with registers in the fabric"""
    search = clock_table.clock_params.LANE_SEARCH
    for domain in domains:
        lines, faults = pad_only_clocks.judge(hds, domain, clocks.names[domain], pads, bool(search) and domain == search.clock)
        if faults:
            report.fail("PNR VOID: 0 %s endpoints in the decoded STA (names %s)" % (domain, clocks.names[domain]))
        else:
            rates = dict(clock.split("=") for clock in clocks.args)
            clocks.pad_only[domain] = {net: rates[net] for net in clocks.names[domain]}
            del clocks.names[domain], clocks.loads[domain]
        for fault in faults:
            report.fail("PNR VOID: " + fault)
        for line in lines:
            report.line(line)


def analyze(run, clocks, command, adc):
    """static timing of the decoded netlist: writes sta.txt and sta.tsv, returns both texts"""
    # the analyzer does not follow data through a global buffer and skips the loads of a PLL lock
    with open(run.path("gclk_through.txt"), "w") as f:
        if subprocess.call(["python3", TIMING + "/timing/gclk_through.py", run.path("hds.v"), run.path("hds_thru.v")],
                           stdout=f, stderr=subprocess.STDOUT):
            verdicts = [x.strip() for x in open(run.path("gclk_through.txt")) if x.startswith(("ASYNC FAIL", "GCLK VOID"))]
            raise Void("gclk_through.py: %s (%s)" % ((verdicts or ["no verdict line"])[0], run.path("gclk_through.txt")))
    args = command + [run.path("hds_thru.v"), run.path("dec.sdf")] + adc + ["--tsv", run.path("sta.tsv")]
    for c in clocks.args:
        args += ["--clock", c]
    with open(run.path("sta.txt"), "w") as f:
        if subprocess.call(args, stdout=f, stderr=subprocess.STDOUT):
            raise Void("prjeagle.sta.analyze rc != 0 (%s)" % run.path("sta.txt"))
    return open(run.path("sta.txt")).read(), open(run.path("sta.tsv")).read()


def failing_endpoints(table, path):
    """Writes the setup endpoints below 0 ns of the analyzer's table (slack, clock, site, pin) to
    `path`, worst first, each once with its worst slack; the last line, returned too, starts with
    their number (pnr.sh reads it)."""
    worst = {}
    for row in table.splitlines():
        slack, *endpoint = row.split("\t")[:4]
        slack, endpoint = float(slack), tuple(endpoint)
        worst[endpoint] = min(slack, worst.get(endpoint, slack))
    failing = sorted((slack, endpoint) for endpoint, slack in worst.items() if slack < 0)
    last = "%d failing endpoints" % len(failing)
    with open(path, "w") as f:
        f.writelines("%.3f %s\n" % (slack, " ".join(endpoint)) for slack, endpoint in failing)
        f.write(last + "\n")
    return last


def static_timing(run, report):
    """every clock domain is timed and has endpoints; writes the files that the later gates and the
    package read"""
    sha = open(run.path("dump/fpga.sha256")).read().strip() if os.path.exists(run.path("dump/fpga.sha256")) else None
    image = hashlib.sha256(open(run.path("fpga.bin"), "rb").read()).hexdigest() if os.path.exists(run.path("fpga.bin")) else None
    if sha is None or sha != image:
        raise Void("decode not of %s (dump/fpga.sha256 %s, fpga.bin %s)" % (run.path("fpga.bin"), sha, image))
    if not os.path.exists(run.path("hds.v")):
        raise Void("%s missing (pnr.sh copies the decoded netlist there)" % run.path("hds.v"))
    hds, clocks = open(run.path("hds.v")).read(), Clocks()
    pll_clocks(run, report, clocks)
    pad_clocks(run, report, clocks, hds, bus_clocks(report, clocks, hds, run.bus))
    tool = analyzer(run, report)
    text, table = analyze(run, clocks, *tool)
    for net in clocks.idle:                  # a load that the count missed shows up as an endpoint
        if "\t%s\t" % net in table:
            report.fail("PNR VOID: pad clock %s counted as refclk-only but has STA endpoints" % net)
    judged = len(clocks.names)
    idle = [domain for domain, nets in clocks.names.items() if not any("\t%s\t" % net in table for net in nets)]
    pads = pad_report(run, *tool) if idle or lane_mhz(run) else ""
    if lane_mhz(run):
        lanes_judged(run, report, clocks, pads)
    without_endpoint(run, report, clocks, hds, idle, pads)
    json.dump(clocks.names, open(run.path("sta_domains.json"), "w"))
    json.dump(clocks.loads, open(run.path("sta_loads.json"), "w"))
    json.dump(clocks.pad_only, open(run.path("pad_clocks.json"), "w"))
    for line in text.splitlines():
        if " MHz (T " in line:               # one per clock
            report.line(line.rstrip()[:200])
    report.line("newfail: " + failing_endpoints(table, run.path("newfail.txt")))
    return judged


RULES = [pll_reference, plls_placed, pll_sites, control_pins, pll_bits_explained, io_register_clocks, outputs_constrained,
         static_timing]


def run_step(step, run, report):
    """one rule, or the comparison: an error inside it is a failure, never a pass"""
    try:
        return step(run, report)
    except Void as e:
        report.fail("PNR VOID: %s" % e)
    # prjeagle_env ends a refusal with SystemExit
    except (Exception, SystemExit) as e:  # noqa: BLE001
        report.fail("PNR VOID: %s stopped: %s: %s" % (step.__name__, type(e).__name__, e))
    return None


def main():
    restore = sys.argv[4:] == ["restore"]
    if len(sys.argv) != 4 and not restore:
        print("usage: pll_post.py RUN_DIR NAME META [restore]")
        sys.exit(2)
    path, name, meta = sys.argv[1:4]
    report = Report()
    report.line("pll_post: start")           # the boundary to the caller's part of a log
    try:
        run = Run(path, meta)
        image = clock_table.RESTORE if restore else clock_table.PRODUCT
        run.outs, run.bus = pll_outputs(image.plls), image.bus
    except (Void, OSError, ValueError, LookupError) as e:
        report.fail("PNR VOID: run %s: %s" % (path, e))
        report.line("PLL_POST FAILED %s: no rule ran" % name)
        sys.exit(1)
    judged = {rule.__name__: run_step(rule, run, report) for rule in RULES}
    if restore and judged.get("io_register_clocks") == 0:
        report.line("IOCLK check not asked of the restore image: it has no clocked pad register")
        del judged["io_register_clocks"]
    not_run = [rule for rule, count in judged.items() if not count]
    run_step(pll_ref_cmp.compare, run, report)
    if not_run or report.failures:
        report.line("PLL_POST FAILED %s: %d failures, rules that did not run: %s" % (name, report.failures, ", ".join(not_run) or "none"))
        sys.exit(1)
    report.line("PLL_POST PASS %s" % name)
    sys.exit(0)


if __name__ == "__main__":
    main()
