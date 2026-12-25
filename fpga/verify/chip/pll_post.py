#!/usr/bin/env python3
"""Per-seed post-route PLL check + decoded STA (cwd = hds307s/; called by chip/pnr.sh). PLL placement is
free (no placement pins); every rule below exists because TD (Anlogic Tang Dynasty, the vendor tool) or the scope's
silicon was seen to do it, and a configuration TD never produced has no reference ("TD-seen" / "oracle" = a TD-built
reference design in the simtest directory (<name>, not published), decoded the same way).
1. Per routed PLL cell: its pll_m tile configured (COMP), a TD-seen reference source:
   REFCLK_11 (a pad only over a global and not where TD takes PIO2PLL; same rule at y0 and y71) or the PIO2PLL terms of
   prjeagle.netlist.PIO2PLL (REFCLK_10 a0 = FAIL except pll3 at X40Y71 from pad T7 behind a GCLK, the one arm read on
   silicon: "the pad-T7 arm"); fbclk connected -> FBCLK_8; a configured pll_m tile without a placed cell = FAIL.
2. prjeagle.sta.analyze per placed PLL output under its decoded names at the PLACED site (any layout):
   net_names.json pll<K>.clkc_<n> (the decode's y0 names) and pll<K>_clkc_<n>
   (K = site of the routed BEL: X0Y0 0, X0Y71 1, X40Y71 2, X40Y0 3), frequency of the cell; a clock with 0 endpoints on
   both names = VOID; sta_r.tsv / newfail.txt rebuilt from this STA.
3. IO-register clock kind of every clocked IOL register (ioclk_kinds.py): tileclk / iogclk / ioclkbk, no clkswi arc = tileclk-default, else FAIL;
   one "IOCLK net" line per pad net (compared by the package diff script pkg_diff_print).
Usage: pll_post.py RUN_DIR NAME META   (RUN_DIR = fpga/build/pnr/runs/s7pnr_s<SEED>, META = eg4x20_meta.json of the run chipdb)"""
import hashlib
import json
import os
import re
import subprocess
import sys

sys.path.insert(0, "toolchain/bitstream")
sys.path.insert(0, "toolchain")
sys.path.insert(0, "fpga")
import prjeagle_env  # noqa: E402
sys.path.insert(0, prjeagle_env.check())      # the pinned prjeagle (REFUSES at another commit)
import eg4_decode  # noqa: E402
from prjeagle import netlist as NL  # noqa: E402
from prjeagle.chipfacts import SITE_K  # noqa: E402
from hds307s import clock_table  # noqa: E402  (stdlib only)
# PLL cell -> (output number, MHz of the analysis, short clock name) of every output with a load, from the clock table of the source
# (the core clock at its sign-off period, clock_table.py CORE_SIGNOFF_NS)
OUTS = {}
for pll_, k_, net_, mhz_ in clock_table.PLL_CLOCKS:
    OUTS.setdefault("%s.%s" % (clock_table.HIER, pll_), []).append(
        (k_, "%.6g" % clock_table.analysis_mhz(net_, mhz_), clock_table.short_name(net_)))
# the pad-T7 arm: pll3's REFCLK_10 (gclkio pad T7 + explicit GCLK -> a0) is ok only at X40Y71/PLL from pad gclkiot_4
# x20y71.1 (the one configuration read on silicon); then judged by the TD oracle g1g_T7 (REF10_ARM set in the PLL loop
# below); any other site / pad = FAIL 'TD-only'
G1_T7_BEL, G1_T7_FUNC, G1_T7_PAD = "X40Y71/PLL", "gclkiot_4", (20, 71, 1)
DYNCFG_SITES = ("X0Y0/PLL",)               # TD DYNCFG oracle sites (docs/44); elsewhere = no oracle


def ref_class(bits):
    """class of a reference net, traced through EG_PHY_GCLK.clki: pad, gclk_pad, pll, fabric.
    ('gclk_pad' is not produced by the current fork: pack_gclk removes every GCLK from routed.json)"""
    t, c = drv.get(bits[0], (None, None)) if bits else (None, None)
    if t in ("IOB_IN", "IOB", "EG_PHY_PAD"):
        return "pad"
    if t == "EG_PHY_PLL":
        return "pll"
    if t == "EG_PHY_OSC":
        return "osc"
    if t == "EG_PHY_GCLK":
        k = ref_class(c["connections"].get("clki", []))
        return "gclk_pad" if k == "pad" else k
    return "fabric"


def ref_pad_loc(bits):
    """(x, y, site) of the TD io tile driving a pad reference net (meta iob[BEL]), None for other drivers."""
    t, c = drv.get(bits[0], (None, None)) if bits else (None, None)
    io = IOB.get((c or {}).get("attributes", {}).get("NEXTPNR_BEL", ""))
    m = re.search(r"_x(\d+)y(\d+)$", io["td_tile"]) if io else None
    return (int(m.group(1)), int(m.group(2)), io["site"]) if t in ("IOB_IN", "IOB", "EG_PHY_PAD") and m else None


def pad_func(bits):
    """decoded clock function (clock_pad) of the pad driving a reference net, '' if none"""
    loc = ref_pad_loc(bits)
    return next((d.get("clock_pad", "") for d in nl.values() if d["type"] == "PAD" and (d["x"], d["y"], d["site"]) == loc), "")


def n_users(bits):
    return sum(b == bits[0] for c in mod["cells"].values() for p, bb in c["connections"].items()
               if c.get("port_directions", {}).get(p) == "input" for b in bb)


def pad_fail(ptype, bits):
    """(TD reference scans at every site) why a pad reference into refclk_11 is not
    TD-seen, '' if it is: a gclk pad on the PLL's PIO2PLL sides (TD 16/16 PIO2PLL), a gpll pad of another PLL (TD_ERROR
    24/24) or of its own PLL as the pad's single load (TD PIO2PLL_8/9) or with loads at pll2 (TD REFCLK_10)."""
    f = pad_func(bits)
    m = re.match(r"gclkio([lrtb])_\d$", f)
    if m and m.group(1) in NL.PIO2PLL_SIDES[ptype]:
        return "%s on the PIO2PLL sides %s (TD: PIO2PLL)" % (f, NL.PIO2PLL_SIDES[ptype])
    m = re.match(r"gpll(\d)_clkin\d$", f)
    users = n_users(bits)
    if m and m.group(1) != ptype[3]:
        return "%s of another PLL (TD: TD_ERROR single load / REFCLK_10 with loads)" % f
    if not f:
        return "pad without a gclkio / gpll function (no TD oracle)"
    if m and users == 1:
        return "%s as single load (TD: PIO2PLL_8/9)" % f
    if m and ptype == "pll2":
        return "%s with fabric loads at pll2 (TD: REFCLK_10)" % f
    return ""


def clk0_src(x, y, d=None):
    """sources of the CLK0 arcs in the routing tile at (x, y) of decode d (default: ours)"""
    return [m.group(1) for t, v in (dec if d is None else d).items() if v.get("type") in NL.ROUTING_TYPES and t.endswith("_x%dy%d" % (x, y))
            or t == "x%dy%d" % (x, y) for a in v["terms"] for m in [re.match(r"ARCVAL\(CLK0,(\w+)\)$", a)] if m]


def gclk_pad_ref(name, bits):
    """True if PLL cell `name`'s refclk is a gclkio pad that also drives an explicit EG_PHY_GCLK in synth.json (TD g1g
    128/128 REFCLK_10: refused except the pad-T7 arm (pll3 at X40Y71); a gpll pad with a GCLK is TD's g4 case)"""
    if not re.match(r"gclkio[lrtb]_\d$", pad_func(bits)):
        return False
    c = SYN["cells"].get(name)
    ref = c["connections"].get("refclk", []) if c else []
    # also refclk = that GCLK's clko (the fork's pack_gclk merge puts the pad net on the refclk, uarch class a0); any such
    # GCLK, with or without fabric loads (the fork refuses both in pack_gclk)
    return bool(ref) and any(g["type"] == "EG_PHY_GCLK" and ref[:1] in (g["connections"].get("clki", [])[:1],
                                                                       g["connections"].get("clko", [])[:1])
                             for g in SYN["cells"].values())


def own_gpll_loads(ptype, bits):
    f = pad_func(bits)
    return bool(re.match(r"gpll%s_clkin\d$" % ptype[3], f)) and n_users(bits) > 1


def ora_decode(o, src=None):
    """decoded tiles + netlist (cells, nets) of TD oracle simtest/<o> (not published; or bitstream src) decoded once into R/oracles/<o>,
    None if absent"""
    W, src = "%s/oracles/%s" % (R, o), src or "toolchain/ext/simtest/%s/t.bin" % o
    if not os.path.exists(src):
        return None
    # the cache is keyed by the t.bin md5 (a rebuilt oracle, e.g. tied control pins, must not reuse the old decode)
    md5 = hashlib.md5(open(src, "rb").read()).hexdigest()
    if not os.path.exists(W + "/nl/cells.json") or (open(W + "/src.md5").read() if os.path.exists(W + "/src.md5") else "") != md5:
        os.makedirs(W, exist_ok=True)
        open(W + "/src.md5", "w").write("")
        with open(W + "/decode.log", "w") as log:     # dump + unpack + netlist (eg4_decode), one log
            if eg4_decode.decode(src, W, log=log):
                return None
        open(W + "/src.md5", "w").write(md5)
    return tuple(json.load(open(W + f)) for f in ("/tiles/decoded.json", "/nl/cells.json", "/nl/nets.json"))


NO_REF = False   # set by the 4th argument --no-stock-ref (pnr.sh, PNR_NO_STOCK_REF=1): references the reader does not have


def not_run(what):
    """A check that could not run because its reference is not available: printed, and kept in not_run.txt of R so that
    pnr.sh puts it in the verdict and the stamp. Only reached with --no-stock-ref and a reference file that is not there."""
    print("NOT RUN " + what)
    with open(R + "/not_run.txt", "a") as f:
        f.write("NOT RUN " + what + "\n")


def pin_forms(nets_, cells_, cell):
    """input pin -> driver form (open / const x / own <pin> / pll / pad / fabric) of decoded PLL cell `cell`; every input
    (refclk/fbclk source, DRP, ps*), not only ps*"""
    f = {}
    for v in nets_.values():
        for c, p in v["sinks"]:
            if c == cell:
                d = v["drivers"]
                f[p] = "open" if not d else "%s %s" % tuple(d[0]) if d[0][0] == "const" else \
                       "own %s" % d[0][1] if d[0][0] == cell else "pad" if d[0][0].startswith("pad_") else \
                       "pll" if cells_.get(d[0][0], {}).get("type") == "PLL" else \
                       "osc" if cells_.get(d[0][0], {}).get("type") == "OSC" else "fabric"
    return f


# 2-PLL oracles: the test-PLL oracles g5_img4tpb2 / g5_img4tpd2 take the reference from a second PLL's C0 over an
# EG_PHY_GCLK as ours (clk_10m) -> reference arcs and refclk pins are compared


# PLL user control inputs are never open unless the design ties them to 1 (TD implements a const 1 as an open pin =
# reads 1, the OPEN-1 rule: img2tpb psclksel_0); open with intent 0 / undriven = FAIL on every PLL.
CTL_PINS = r"(daddr_\d|di_\d|dclk|dcs|dwe|stdby|psclk|psclksel_\d|psdown|psstep|reset)$"
CTL_NAMES = ["daddr_%d" % i for i in range(6)] + ["di_%d" % i for i in range(8)] + ["psclksel_%d" % i for i in range(3)] + \
    ["dclk", "dcs", "dwe", "stdby", "psclk", "psdown", "psstep", "reset"]


def intent(n, p):
    """synth.json value of decoded pin p (psclksel_0 -> psclksel[0]) of design cell n: '0' / '1' / 'z' / 'signal'"""
    m = re.match(r"(\w+?)_(\d)$", p)
    base, i = (m.group(1), int(m.group(2))) if m else (p, 0)
    b = ((SYN or {}).get("cells", {}).get(n, {}).get("connections", {}).get(base) or [None] * (i + 1))[i]
    return b if b in ("0", "1", "z") else "signal" if b is not None else "absent"


# stock = silicon oracle: the FACTORY image, the stock fpga.bin (not published; runs on the scope; usercode 0x00860000 =
# golden slot A), not a TD rebuild of the stock design (usercode 0x00811681). Per stock-backed
# PLL: whole pll_m term set vs the stock tile (term names are site-free) minus the DECLARED diffs, pin forms of every decoded pin
# (non-user pins too), GND tie sets of both pib tiles (same x side only, letters identical at x40y0 / x40y71), raw PLL
# record (dump/bram t1_id<K>.bin, 288 site-free bits): the XOR bit set must equal the declared raw bits. Raw bits of the frame
# tiles (pib): the terms explain every bit when the bitstream decoder reports 0 mismatches; any mismatch = unexplained = FAIL.
STOCK_BIN, STOCK_SHA = "toolchain/ext/stock307/fpga.bin", "e62e776b2fd539d228096aa97e0b4a1f9ff804344947cf9879cb2eaa5af8ed2b"
STOCK = {"u_clocks.pll3": ("x40y0", "pll3"), "u_clocks.pll0": ("x0y0", "pll0")}
# declared ours-vs-stock differences: "-term" stock only, "+term" ours only (value = reason); "pin:<p>" pin form = (ours form,
# stock form, reason): other forms = FAIL (drift), equal forms = FAIL (stale declaration)
# (pll3 pin:refclk_11 / pin:refclk_10 dropped as stale by that check: both sides 'pad' on refclk_11, refclk_10 open; the reference
# select difference is the declared REFCLK term pair)
STOCK_DECLARED = {
    "u_clocks.pll3": {
        "-ARCVAL(REFCLK,REFCLK_11)": "stock REFCLK_11 from GCLK1; ours pad T7 PIO2PLL (locks on silicon)",
    },
    # pll0 reset: both sides fabric, so nothing is declared (stock: the write strobe of register 0xD1; ours: the
    # flip-flop pll0_reset of clocks.py, 1 until PLL3 has settled)
    "u_clocks.pll0": {},
}
# PLL outputs that the stock design runs and ours leaves off (clock_table.py PLL_NETS): cell -> list of (output, stock-only phase and
# divider bits of the fields "divider - 1" and "phase", raw record bits). Off = divider 1, phase 1, not enabled, as TD writes
# every unused output. The WIRE term decodes from the enable bit. Raw bits = the encoder's record (prjeagle.pack) of the stock
# tile with these terms removed, compared with the stock record
STOCK_OFF = {
    "u_clocks.pll3": [(1, ("CPHASE,1", "DIV,0", "DIV,1"), [52, 61, 62, 212])],
    "u_clocks.pll0": [(2, ("CPHASE,1", "CPHASE,2", "DIV,0", "DIV,1", "DIV,2"), [69, 70, 78, 79, 80, 183]),
                      (3, ("CPHASE,1", "CPHASE,2", "DIV,0", "DIV,1", "DIV,2"), [87, 88, 96, 97, 98, 213])],
}


def off_terms(n):
    """declared terms of STOCK_OFF[n], as in STOCK_DECLARED"""
    r = {}
    for k, fields, _ in STOCK_OFF[n]:
        assert clock_table.PLL_NETS[n.split(".")[1]][k] is None, "%s output %d is in use" % (n, k)
        for a in ["-PROPERTY(PLL.CLKC%d_ENABLE,ENABLE)" % k, "-WIRE(PLL_CLKC%d)" % k] + ["-SELECTOR(PLL,CLKC%d_%s)" % (k, f) for f in fields]:
            r[a] = "output %d is off, no load" % k
    return r


# raw PLL record bits (0..287) that differ from stock, measured once; any other differing bit = FAIL
STOCK_RAW = {"u_clocks.pll3": None, "u_clocks.pll0": []}   # pll3: reference select (REFCLK_11 vs PIO2PLL), per site below
# the pll3 reference-select bits depend on the placed site (PIO2PLL index of pad T7); derived at run time = raw
# g4p_T7_<site> ^ raw g4p_T7_x40y0 (same TD build at the stock site, where TD takes REFCLK_11 like stock: only the
# reference select differs; the 27 oracle-param bits where TD != stock cancel). Recorded: x0y71 {235,236,244,245},
# x40y71 {236,244,245}, x0y0 / x40y0 []. Either record missing = VOID.
STOCK_RAW_PLL3_REF = "x40y0"
STOCK_RAW_PLL3_FIELD = {235, 236, 244, 245}   # union of the recorded per-site sets (bound)
# same for the decoded pad-direct arc term (x40y71: no term; x0y71: PIO2PLL_4 = pad T7 gclkiot_4), TD-checked below
STOCK_DECLARED_PLL3 = {"x0y71": {"+ARCVAL(REFCLK,PIO2PLL_4)": "pad T7 pad-direct at X0Y71 (TD g4p_T7_x0y71)"}}


def tile_mm(f):
    """tiles.txt -> {tile: mismatches}"""
    r = {}
    for ln in open(f):
        if ln.startswith(".tile "):
            r[ln.split()[1]] = int(ln.rsplit("mismatches=", 1)[1])
    return r


def pib_gnd(d, t):
    return sorted(a[7:].split(",")[0] for a in d.get(t, {}).get("terms", []) if a.startswith("ARCVAL(") and a.endswith(",GND)"))


def raw_rec(dump, ptype):
    f = "%s/bram/t1_id%03d.bin" % (dump, int(ptype[3:]))
    if not os.path.exists(f):
        return None
    b = open(f, "rb").read()[:36]
    return "".join(format(x, "08b") for x in b) if len(b) == 36 else None   # short record = missing


def silicon_cmp(n, ours_s, ref_s, ref_dec, ref_mm, ref_dump, ref_nets, ref_cells, ref_ptype, declared, label, terms=True, pins=True,
                raw_bits=None):
    """ours PLL n on site ours_s vs a reference decode at ref_s; returns the list of unexplained differences. terms/pins
    False (TD oracle loop compares those itself): pib GND, decode mismatches and raw-vs-terms consistency only"""
    bad = []
    ptype = {"x0y0": "pll0", "x0y71": "pll1", "x40y71": "pll2", "x40y0": "pll3"}
    nb = lambda s: re.sub(r"^x(\d+)", lambda m: "x%d" % (int(m.group(1)) + (1 if m.group(1) == "0" else -1)), s)
    ot, rt = set(dec.get("pll_m_" + ours_s, {}).get("terms", [])), set(ref_dec.get("pll_m_" + ref_s, {}).get("terms", []))
    diff = sorted("-" + a for a in rt - ot) + sorted("+" + a for a in ot - rt)
    if terms:
        bad += [a for a in diff if a not in declared]
        bad += ["declared %s not present" % a for a in declared if not a.startswith("pin:") and a not in diff]
    ro, rr = raw_rec(R + "/dump", ptype[ours_s]), raw_rec(ref_dump, ref_ptype)
    if ro is None or rr is None:
        bad.append("raw PLL record missing (ours %s, %s %s)" % (ro is not None, label, rr is not None))
    elif raw_bits is not None:   # exact XOR set, not 'any bits when any term differs'
        xb = [i for i, (a, b) in enumerate(zip(ro, rr)) if a != b]
        if xb != raw_bits:
            bad.append("raw PLL record differing bits %s != declared %s" % (xb, raw_bits))
    elif (ro != rr) != bool(diff):
        bad.append("raw PLL record %d bits differ, terms %s: unexplained" % (sum(a != b for a, b in zip(ro, rr)), "differ" if diff else "equal"))
    sides = [] if ours_s.split("y")[0] != ref_s.split("y")[0] else ((ours_s, ref_s), (nb(ours_s), nb(ref_s)))
    pf, tf = pin_forms(nets, nl, ptype[ours_s]), pin_forms(ref_nets, ref_cells, ref_ptype)
    dp = {a[4:]: v for a, v in declared.items() if a.startswith("pin:")}

    def dl(d, cells, cell, t, forms, side):
        """a declared pin's pib letter (nl cells.json pins: pin -> (x, y, wire);
        2-field entries are skipped) is explained only where that side's form is const gnd; there and only there the
        letter is in the pib GND set"""
        r, gnd = set(), pib_gnd(d, t)
        for p_, v in cells.get(cell, {}).get("pins", {}).items():
            if p_ in dp and len(v[0]) == 3 and "x%dy%d" % tuple(v[0][:2]) == t:
                a, cg = v[0][2].upper(), forms.get(p_, "open") == "const gnd"
                if (a in gnd) != cg:
                    bad.append("pib %s %s %s GND %s but declared pin %s form %s" % (side, t, a, a in gnd, p_, forms.get(p_, "open")))
                if cg:
                    r.add(a)
        for p_ in sorted(dp):   # no 3-field pin entry = the iff above never ran for that pin: say so
            v = cells.get(cell, {}).get("pins", {}).get(p_)
            if not v or len(v[0]) != 3:
                print("PIB NOTE %s %s %s: declared pin %s has no pib letter (cells entry %s): iff not checked" % (n, side, t, p_, v))
        return [a for a in gnd if a not in r]
    for ot, rt in sides:   # pib letters map to PLL pins per x side (x40y0 == x40y71); other side: pin forms decide
        g, h = dl(dec, nl, ptype[ours_s], ot, pf, "ours"), dl(ref_dec, ref_cells, ref_ptype, rt, tf, label)
        if g != h:
            bad.append("pib %s GND %s vs %s %s GND %s" % (ot, ",".join(g) or "-", label, rt, ",".join(h) or "-"))
    for side, mm, ts in (("ours", OURS_MM, (ours_s, nb(ours_s), "pll_m_" + ours_s)), (label, ref_mm, (ref_s, nb(ref_s), "pll_m_" + ref_s))):
        bad += ["%s tile %s %d decode mismatches (bits unexplained)" % (side, t, mm[t]) for t in ts if mm.get(t, 0)]
    if not pins:
        return bad
    if "reset" not in pf or "reset" not in tf:
        bad.append("pin compare void: reset ours %s %s %s" % (pf.get("reset", "absent"), label, tf.get("reset", "absent")))
    for p in sorted(set(pf) | set(tf) | set(dp)):
        o, r = pf.get(p, "open"), tf.get(p, "open")   # absent sink == open
        if p in dp and o == r:
            bad.append("declared pin %s stale: ours and %s both %s" % (p, label, o))
        elif p in dp and (o, r) != tuple(dp[p][:2]):
            bad.append("declared pin %s drift: ours %s %s %s, declared %s / %s" % (p, o, label, r, dp[p][0], dp[p][1]))
        elif p not in dp and o != r:
            bad.append("pin %s ours %s %s %s" % (p, pf.get(p, "none"), label, tf.get(p, "none")))
    return bad
# flow_seed.sh built sta_r.tsv / newfail.txt from its stock-name STA; rebuild them from this STA
T = "toolchain/nextpnr_eg4"


def main():
    # the script body: it runs when the file is executed; the module-level defs above read these names as globals
    global DEC_NAMES, IOB, META, NAME, NOREG_LOADS, ORACLES, OURS_MM, PLL3_R11_PAD, R, REF10_ARM
    global SW, SYN, W, a, arc, args, b, bad, bel, bels, bits, c, clocks, cls, dec, dom, drv, dv, f
    global g7, go, got, gr, hashlib, hds, inst, k, kinds, lay, line, line_, listed, load_kinds, loaded, loads, m
    global mhz, mod, n, n_load, n_ref, names, nb_, nets, nl, noreg_doms, ns, o, oc, od, os_, ours, ours_p, outs, p
    global pad_gclk_hds, pad_gclk_syn, pf, pg, pin_, pins, pio, pll, port, ptype, r11_pad, ra, rb, rc, ref_pad
    global refclk_only, ro, rr, rs, rt, s, s3, s_, sc, sd, sdec, sha_bin, sha_dec, smm, sn, sp, src, ss, t, t_, tc
    global terms, tf, theirs, theirs_p, tiles, tp, tp_, tsv, users, v, want, what, what_, why, why_, x, y

    # flushed start marker: the boundary between pnr.sh's and this script's part of a seed's log
    print("pll_post: start", flush=True)

    global NO_REF
    R, NAME, META = sys.argv[1], sys.argv[2], sys.argv[3]
    NO_REF = sys.argv[4:] == ["--no-stock-ref"]
    if sys.argv[4:] and not NO_REF:
        print("pll_post.py: R NAME META [--no-stock-ref]")
        sys.exit(2)
    open(R + "/not_run.txt", "w").close()
    DEC_NAMES = json.load(open(R + "/net_names.json" if os.path.exists(R + "/net_names.json") else "toolchain/data/net_names.json"))   # decode names of the y0 PLL outputs ("pll0.clkc_1" -> net)
    REF10_ARM = False
    PLL3_R11_PAD = False   # pll3 on refclk_11 from its pad over a global (y0 sites, like stock)

    rc = 0
    dec = json.load(open("%s/tiles/decoded.json" % R))
    mod = [m for m in json.load(open("%s/routed.json" % R))["modules"].values() if m.get("attributes", {}).get("top")][0]
    drv = {}                                   # bit -> (driving cell type, cell) (pad-sourced reference check)
    for n, c in mod["cells"].items():
        for port, bits in c["connections"].items():
            if c.get("port_directions", {}).get(port) == "output":
                for b in bits:
                    drv[b] = (c["type"], c)
    if not os.path.isfile("%s/nl/cells.json" % R):
        print("PNR VOID: %s/nl/cells.json missing (decoded netlist)" % R)
        sys.exit(1)
    nl = json.load(open("%s/nl/cells.json" % R))    # decoded netlist: PAD cells carry clock_pad (their clock function)
    # a design IOB BEL X<x>Y<y>/IOB<k> is a pib location + enumerate index, not the decoded PAD tile xy + site;
    # the chipdb meta maps it to the TD io tile + site
    IOB = json.load(open(META))["iob"]


    # pack merges every EG_PHY_GCLK; the synthesized netlist of the run still has them
    SYN = [m for m in json.load(open("%s/synth.json" % R))["modules"].values() if m.get("attributes", {}).get("top")][0] \
        if os.path.isfile("%s/synth.json" % R) else None


    bels, tiles = {}, set()
    for n, c in mod["cells"].items():
        if c["type"] != "EG_PHY_PLL":
            continue
        bel = c.get("attributes", {}).get("NEXTPNR_BEL")
        bels[n] = bel
        m = re.match(r"X(\d+)Y(\d+)/PLL$", bel or "")
        if not m:
            print("PLL FAIL %s: BEL %s unknown" % (n, bel))
            rc = 1
            continue
        x, y = int(m.group(1)), int(m.group(2))
        t = "pll_m_x%dy%d" % (x, y)
        tiles.add(t)
        terms = set(dec.get(t, {}).get("terms", []))
        pll = dec.get("pll_pll_x%dy%d" % (x, y), {})
        ptype = {"x0y0": "pll0", "x0y71": "pll1", "x40y71": "pll2", "x40y0": "pll3"}["x%dy%d" % (x, y)]
        pio = NL.pio2pll_index(ptype, terms, pll.get("terms", []))
        cls = ref_class(c["connections"].get("refclk", []))
        ref_pad = cls == "pad"
        if SYN is None or n not in SYN["cells"]:
            print("PLL FAIL %s on %s: synth.json missing or without this cell (the reference class needs the GCLKs)" % (n, bel))
            rc = 1
            continue
        # the exemption needs the a0 term too (pad GCLK + pll3 at X40Y71 on PIO2PLL = not the pad-T7 arm)
        if ref_pad and gclk_pad_ref(n, c["connections"]["refclk"]) and not (
                n == "u_clocks.pll3" and bel == G1_T7_BEL and "ARCVAL(REFCLK,REFCLK_10)" in terms):
            print("PLL FAIL %s on %s: gclkio pad reference with explicit GCLK = TD REFCLK_10 class: TD-only site (validated only "
                  "pll3 at %s from pad T7, read on silicon)" % (n, bel, G1_T7_BEL))
            rc = 1
        if "COMP(PLL)" not in terms:
            print("PLL FAIL %s on %s: tile %s not configured" % (n, bel, t))
            rc = 1
        if "ARCVAL(REFCLK,REFCLK_11)" in terms:
            if ref_pad and not own_gpll_loads(ptype, c["connections"]["refclk"]) and not any(
                    re.match(r"GCLK\d+$", a) for a in clk0_src(x, y)):
                # a pad refclk into refclk_11 is TD-seen only over the global network (t_pll_x*y0); except an own gpll pad
                # with fabric loads: TD CLK0 <- LOCALn (4/4 at y0)
                print("PLL FAIL %s on %s: pad clock into refclk_11 not from a global (fabric route, not TD-seen)" % (n, bel))
                rc = 1
            elif ref_pad and own_gpll_loads(ptype, c["connections"]["refclk"]) and not (
                    clk0_src(x, y) and all(re.match(r"LOCAL\d+$", a) for a in clk0_src(x, y))):
                # TD enters only CLK0 <- LOCALn at the PLL tile, never CLK0 <- GCLKn
                print("PLL FAIL %s on %s: own gpll pad with loads, CLK0 sources %s (TD: LOCALn only)" % (n, bel, clk0_src(x, y)))
                rc = 1
            elif ref_pad and pad_fail(ptype, c["connections"]["refclk"]):
                print("PLL FAIL %s on %s: pad clock %s into refclk_11" % (n, bel, pad_fail(ptype, c["connections"]["refclk"])))
                rc = 1
            elif cls == "osc":   # TD takes the OSC only on REFCLK,OSC (g5_ref_osc), never refclk_11
                print("PLL FAIL %s on %s: OSC reference into refclk_11 (TD g5_ref_osc: REFCLK,OSC only)" % (n, bel))
                rc = 1
            elif cls in ("pll", "fabric") and not (clk0_src(x, y) and all(re.match(r"GCLK\d+$", a) for a in clk0_src(x, y))):
                # the fork forces a global for these (eg4.cc pll_ref); TD t_pllfab / t_casc CLK0 <- GCLKn only
                print("PLL FAIL %s on %s: %s reference into refclk_11, CLK0 sources %s (TD: GCLKn only)" % (n, bel, cls, clk0_src(x, y)))
                rc = 1
            else:
                print("PLL ok %s on %s: refclk_11 (%s; TD t_pll / t_casc)" % (n, bel, "pad, global" if ref_pad else cls))
                PLL3_R11_PAD = PLL3_R11_PAD or (n == "u_clocks.pll3" and bool(ref_pad))
        elif "ARCVAL(REFCLK,REFCLK_10)" in terms and n == "u_clocks.pll3" and bel == G1_T7_BEL:
            # pad identity as in the PIO2PLL branch: the design reference pad is the one decoded pad with its gclkio function
            # (oracle pad compare in the TILE loop below). The arm (term + site) selects the g1g_T7 oracle, not this verdict: a
            # pad FAIL here keeps the TILE loop's independent oracle-pad check
            REF10_ARM = True
            f = pad_func(c["connections"].get("refclk", []))
            want = ref_pad_loc(c["connections"].get("refclk", []))
            got = [(d["x"], d["y"], d["site"]) for d in nl.values() if f and d.get("clock_pad") == f]
            if f != G1_T7_FUNC or want != G1_T7_PAD or got != [want]:
                print("PLL FAIL %s on %s: refclk_10 pad identity: function '%s' decoded at %s, design reference pad at %s "
                      "(pad-T7 arm: only %s x%dy%d.%d = T7)" % ((n, bel, f, got, want, G1_T7_FUNC) + G1_T7_PAD))
                rc = 1
            elif not gclk_pad_ref(n, c["connections"].get("refclk", [])):
                # the silicon-read shape = pad T7 -> explicit EG_PHY_GCLK (fabric load) -> refclk; a0 without it is refused by
                # the fork (eg4.cc pll_src_init / pack_gclk)
                print("PLL FAIL %s on %s: refclk_10 (a0) without the silicon-read GCLK shape (no EG_PHY_GCLK on pad T7 in synth.json)"
                      % (n, bel))
                rc = 1
            else:
                print("PLL ok %s on %s: refclk_10 from pad %s x%dy%d.%d (pad-T7 arm, read on silicon; tile vs TD oracle g1g_T7 "
                      "below)" % ((n, bel, f) + want))
        elif "ARCVAL(REFCLK,REFCLK_10)" in terms:   # TD-only outside the pad-T7 arm
            print("PLL FAIL %s on %s: refclk_10 (fabric a0): TD-only site, no silicon read (validated only pll3 at %s from "
                  "pad T7, read on silicon)" % (n, bel, G1_T7_BEL))
            rc = 1
        elif "ARCVAL(REFCLK,OSC)" in terms:   # OSC reference: TD g5_ref_osc, the OSC feeds only X0Y71
            dv = c["parameters"].get("REFCLK_DIV", 1)        # synth.json: int or a binary string (eg4_bitgen param_int)
            dv = int(dv, 2) if isinstance(dv, str) and set(dv) <= {"0", "1"} else int(dv)
            if cls != "osc" or bel != "X0Y71/PLL":
                print("PLL FAIL %s on %s: REFCLK,OSC with reference %s (TD g5_ref_osc: EG_PHY_OSC on X0Y71 only)" % (n, bel, cls))
                rc = 1
            elif dv != 26:   # same rule as the bitgen: read on silicon only at 26
                print("PLL FAIL %s on %s: refclk OSC with REFCLK_DIV %d (silicon-read only at 26)" % (n, bel, dv))
                rc = 1
            else:
                print("PLL ok %s on %s: refclk OSC, REFCLK_DIV 26 (TD g5_img3tpo_x0y71; read on silicon)" % (n, bel))
        elif pio is not None:   # TD reference table; the premux arc picks the pad of a gckio pair
            src = NL.PIO2PLL[ptype][pio][0]
            m = re.match(r"gckio([lrtb])_(\d)$", src)
            if m:
                s_, k = m.group(1), int(m.group(2))
                arc = "ARCVAL(GCKIO%s_%d,GCLKIO%s_%d)" % (s_.upper(), k, s_.upper(), k + 4)
                src = "gclkio%s_%d" % (s_, k + 4 if any(arc in v["terms"] for t_, v in dec.items()
                                                         if t_.startswith("gclk_premux_")) else k)
            # the decoded pad of that clock function must be the design's reference pad (else e.g. the PLL is fed from T8 =
            # gclkiot_0 instead of the design pad T7 = gclkiot_4 when decoder and fork both bypass the premux)
            got = [(d["x"], d["y"], d["site"]) for d in nl.values() if d.get("clock_pad") == src]
            want = ref_pad_loc(c["connections"].get("refclk", []))
            if want is None or got != [want]:
                print("PLL FAIL %s on %s: PIO2PLL_%d = %s at %s, design reference pad at %s" % (n, bel, pio, src, got, want))
                rc = 1
            else:
                print("PLL ok %s on %s: refclk PIO2PLL_%d from pad %s x%dy%d.%d (TD-seen)" % ((n, bel, pio, src) + want))
        else:
            print("PLL FAIL %s on %s: no TD-seen reference source (%s)" % (n, bel, sorted(a for a in terms if "REFCLK" in a)))
            rc = 1
        if any(isinstance(b, int) for b in c["connections"].get("fbclk", [])) and "ARCVAL(FBCLK,FBCLK_8)" not in terms:
            print("PLL FAIL %s on %s: fbclk connected, no FBCLK_8 term" % (n, bel))
            rc = 1
    # free placement, any layout; site rules only where an oracle demands one: DYNCFG only on a TD DYNCFG oracle site (else
    # the config has no oracle); unit-test image (docs/44): the 'y71 arm' = pll3 (pad T7, PIO2PLL checked above) on a y71 site,
    # whichever the placer picked
    for n, c in mod["cells"].items():
        if c["type"] == "EG_PHY_PLL" and str(c.get("parameters", {}).get("DYNCFG", "")).strip() == "ENABLE" \
                and bels.get(n) not in DYNCFG_SITES:
            print("PLL FAIL %s on %s: DYNCFG on a site without a TD DYNCFG oracle (%s)" % (n, bels.get(n), DYNCFG_SITES))
            rc = 1
    for t, v in sorted(dec.items()):          # a configured PLL tile without a placed cell (stale blocks)
        if t.startswith("pll_m_") and "COMP(PLL)" in v["terms"] and t not in tiles:
            print("PLL FAIL %s configured without a placed PLL" % t)
            rc = 1
    # TD tile compare against the TD oracle of the same config at the placed site: test PLLs = whole pll_m tile term set
    # (oracle params = clock_table.py), pll3 pad-direct = its REFCLK terms vs g4p_T7 (pad T7 single load; TD PIO2PLL at the y71
    # sites, REFCLK_11 over a global at y0 like stock); ps* pin form (gnd / open / own clkc / fabric) from both decoded
    # netlists (TD img2tpb: psclksel_1/2 + psdown gnd, psclksel_0 open = 1, psclk own clkc_2; no PSCLK tile term)
    ORACLES = {"u_clocks.pll3": "g1g_T7" if REF10_ARM else "g4p_T7"}
    nets = json.load(open("%s/nl/nets.json" % R))


    for n in sorted(bels):
        if not re.match(r"X\d+Y\d+/PLL$", bels[n] or ""):
            continue
        pf = pin_forms(nets, nl, {"X0Y0": "pll0", "X0Y71": "pll1", "X40Y71": "pll2", "X40Y0": "pll3"}[bels[n].split("/")[0]])
        # floor = every control pin name, absent from the decode = open (not skipped)
        for p in sorted(set(pf) | set(CTL_NAMES)):
            if re.match(CTL_PINS, p) and pf.get(p, "open") == "open" and intent(n, p) != "1":
                print("PLL FAIL %s on %s: %s OPEN with synth intent %s (control pin must be driven or const gnd)" % (n, bels[n], p, intent(n, p)))
                rc = 1
    OURS_MM = tile_mm(R + "/tiles/tiles.txt") if os.path.exists(R + "/tiles/tiles.txt") else {}
    if not OURS_MM:
        print("PNR VOID: %s/tiles/tiles.txt missing (decode mismatch counts)" % R)
        rc = 1
    for n, o in ORACLES.items():
        m = re.match(r"X(\d+)Y(\d+)/PLL$", bels.get(n) or "")
        if not m:
            print("TILE none %s: %s" % (n, "not in this image" if n not in bels else "BEL %s" % bels[n]))
            continue
        s = "x%sy%s" % m.groups()
        t, ptype = "pll_m_" + s, {"x0y0": "pll0", "x0y71": "pll1", "x40y71": "pll2", "x40y0": "pll3"}[s]
        ours = set(dec.get(t, {}).get("terms", []))
        od = ora_decode("%s_%s" % (o, s))
        if od is None and NO_REF and not os.path.exists("toolchain/ext/simtest/%s_%s/t.bin" % (o, s)):
            not_run("TD oracle compare of %s: toolchain/ext/simtest/%s_%s/t.bin is not available" % (n, o, s))
            continue
        if od is None:
            print("PNR VOID: TD oracle %s_%s for %s missing or not decodable (push toolchain/ext/simtest/%s_%s with -i)" % (o, s, n, o, s))
            rc = 1
            continue
        x, y = int(m.group(1)), int(m.group(2))
        tp = "pll_pll_" + s    # DYNCFG / PIO2PLL fb terms live in the pll_pll tile
        theirs, ours_p, theirs_p = set(od[0].get(t, {}).get("terms", [])), set(dec.get(tp, {}).get("terms", [])), \
            set(od[0].get(tp, {}).get("terms", []))
        if n == "u_clocks.pll3":   # g4p oracle: other PLL parameters; reference arcs + pins + clock entry
            ours, theirs = {a for a in ours if a.startswith("ARCVAL(REFCLK")}, {a for a in theirs if a.startswith("ARCVAL(REFCLK")}
        bad = sorted("-" + a for a in theirs - ours) + sorted("+" + a for a in ours - theirs)
        if n == "u_clocks.pll3" and REF10_ARM:   # our reference pad = the oracle's pad of that clock function
            rb = mod["cells"][n]["connections"].get("refclk", [])
            f = pad_func(rb)
            tp_ = [(d["x"], d["y"], d["site"]) for d in od[1].values() if f and d.get("clock_pad") == f]
            if tp_ != [ref_pad_loc(rb)]:
                bad.append("ref pad ours %s %s TD %s" % (f or "none", ref_pad_loc(rb), tp_))
        bad += sorted("-%s:%s" % (tp, a) for a in theirs_p - ours_p) + sorted("+%s:%s" % (tp, a) for a in ours_p - theirs_p)
        # CLK0 arcs are in the routing tile; compared by class (the GCLK index = free global assignment)
        oc, tc = (sorted(re.sub(r"\d+$", "n", a) for a in clk0_src(x, y, d)) for d in (dec, od[0]))
        if oc != tc:
            bad.append("CLK0<- ours %s TD %s" % (",".join(oc) or "none", ",".join(tc) or "none"))
        pf, tf = pin_forms(nets, nl, ptype), pin_forms(od[2], od[1], ptype)
        for f in (pf, tf):   # data inputs (ps step/down/sel): the oracle's stimulus comes from pads, ours from fabric = one class
            for p in f:
                if re.match(r"ps(step|down|clksel_\d)$", p) and f[p] in ("pad", "fabric"):
                    f[p] = "signal"
        # floor = both sides have the always-connected reset pin (a decoded cell name != ptype gave two empty
        # dicts = 'equal')
        if "reset" not in pf or "reset" not in tf:
            bad.append("pin compare void: reset pin ours %s TD %s (%d / %d pins)" % (pf.get("reset", "absent"), tf.get("reset", "absent"), len(pf), len(tf)))
        pins = sorted(set(pf) | set(tf))
        # FEEDBK_PATH VCO_PHASE_0 leaves fbclk unused; TD g5_fb_vco = fbclk undriven (= ours), TD img2tpb
        # drives fbclk_8 from own clkc_2 only as a side route of psclk = own clkc_2 -> open == that form (VCO_PHASE_0 tile terms equal)
        for p in pins:
            if p.startswith("fbclk") and pf.get(p, "open") == "open" and tf.get(p) == tf.get("psclk") and \
                    "PROPERTY(PLL.FEEDBK_PATH,VCO_PHASE_0)" in ours and tf.get(p, "").startswith("own "):
                pf[p] = tf[p] + " (TD psclk side route; ours open, TD g5_fb_vco)"
                tf[p] = pf[p]
        # PLL user control inputs are never open (stock pll3/pll0 tie them to gnd; images with them open never lock,
        # HYPOTHESIS). Open in ours = FAIL; open in the oracle = oracle RTL defect = VOID
        for p in pins:
            if re.match(CTL_PINS, p):
                if tf.get(p, "open") == "open" and intent(n, p) != "1":
                    print("PNR VOID: TD oracle %s_%s pin %s open (oracle RTL must tie it)" % (o, s, p))
                    rc = 1
        bad += ["%s ours %s TD %s" % (p, pf.get(p, "none"), tf.get(p, "none")) for p in pins if pf.get(p) != tf.get(p)]
        W = "%s/oracles/%s_%s" % (R, o, s)   # pib GND sets, decode mismatches, raw record vs terms of the tied oracle
        bad += silicon_cmp(n, s, s, od[0], tile_mm(W + "/tiles/tiles.txt"), W + "/dump", od[2], od[1], ptype, {}, "TD", terms=False, pins=False)
        if bad:
            print("PLL FAIL %s on %s: tile/pins differ from TD oracle %s_%s: %s" % (n, bels[n], o, s, " ".join(bad)[:400]))
            rc = 1
        else:
            print("TILE ok %s on %s: %s %d + %s %d terms, CLK0<- %s, %d input pins (%s) = TD oracle %s_%s" % (
                n, bels[n], "REFCLK arcs" if n == "u_clocks.pll3" else t, len(ours), tp, len(ours_p), ",".join(oc) or "none",
                len(pins), " ".join("%s=%s" % (p, pf.get(p)) for p in pins if pf.get(p) != "open"), o, s))

    sdec = None
    if NO_REF and not os.path.exists(STOCK_BIN):
        not_run("factory stock compare of the PLLs and the pll3 raw bits: %s is not available" % STOCK_BIN)
    elif not os.path.exists(STOCK_BIN) or hashlib.sha256(open(STOCK_BIN, "rb").read()).hexdigest() != STOCK_SHA:
        print("PNR VOID: factory stock %s missing or sha256 != %s" % (STOCK_BIN, STOCK_SHA[:16]))
        rc = 1
    else:
        sdec = ora_decode("stock_factory", STOCK_BIN)
        if sdec is None:
            print("PNR VOID: factory stock %s not decodable (%s/oracles/stock_factory/decode.log)" % (STOCK_BIN, R))
            rc = 1
    if sdec:
        SW = R + "/oracles/stock_factory"
        sd, sc, sn = sdec
        smm = tile_mm(SW + "/tiles/tiles.txt")
        m = re.match(r"X(\d+)Y(\d+)/PLL$", bels.get("u_clocks.pll3") or "")
        s3 = "x%sy%s" % m.groups() if m else None
        if s3 is not None:   # per-site declared bits, each one TD-backed by g4p_T7 at the placed site
            go = ora_decode("g4p_T7_" + s3)
            gr = ora_decode("g4p_T7_" + STOCK_RAW_PLL3_REF)
            ro, rt, rs = (raw_rec(d, p_) for d, p_ in ((R + "/dump", "pll%d" % SITE_K[bels["u_clocks.pll3"]]),
                          ("%s/oracles/g4p_T7_%s/dump" % (R, s3), "pll%d" % SITE_K[bels["u_clocks.pll3"]]),
                          (SW + "/dump", STOCK["u_clocks.pll3"][1])))
            rr = raw_rec("%s/oracles/g4p_T7_%s/dump" % (R, STOCK_RAW_PLL3_REF), "pll%d" % SITE_K[STOCK_RAW_PLL3_REF.upper() + "/PLL"]) \
                if gr is not None else None
            STOCK_RAW["u_clocks.pll3"] = [i for i, (a, b) in enumerate(zip(rt, rr)) if a != b] if None not in (rt, rr) else []
            if not set(STOCK_RAW["u_clocks.pll3"]) <= STOCK_RAW_PLL3_FIELD:   # oracles of one build only
                print("PNR VOID: pll3 derived raw bits %s outside the reference-select field %s (g4p_T7_%s vs g4p_T7_%s not one build)" % (
                    STOCK_RAW["u_clocks.pll3"], sorted(STOCK_RAW_PLL3_FIELD), s3, STOCK_RAW_PLL3_REF))
                rc = 1
            if go is not None:
                # the '-REFCLK_11' side per site as the '+' side: where TD takes REFCLK_11 too (y0: pad T7 off
                # the PIO2PLL sides, over a global like stock) ours == stock there, nothing declared
                if "ARCVAL(REFCLK,REFCLK_11)" in go[0].get("pll_m_" + s3, {}).get("terms", []):
                    STOCK_DECLARED["u_clocks.pll3"].pop("-ARCVAL(REFCLK,REFCLK_11)", None)
                for t_, why in STOCK_DECLARED_PLL3.get(s3, {}).items():
                    if t_[1:] in go[0].get("pll_m_" + s3, {}).get("terms", []):
                        STOCK_DECLARED["u_clocks.pll3"][t_] = why
                    else:
                        print("PLL FAIL u_clocks.pll3 on %s: declared %s not in TD g4p_T7_%s" % (bels["u_clocks.pll3"], t_, s3))
                        rc = 1
            if NO_REF and go is None and not os.path.exists("toolchain/ext/simtest/g4p_T7_%s/t.bin" % s3):
                not_run("pll3 raw record compare: toolchain/ext/simtest/g4p_T7_%s/t.bin is not available" % s3)
            elif go is None or None in (ro, rt, rs, rr):
                print("PNR VOID: pll3 raw records missing (ours %s, g4p_T7_%s %s, stock %s, g4p_T7_%s %s; push both oracles with -i)" % (
                    ro is not None, s3, rt is not None, rs is not None, STOCK_RAW_PLL3_REF, rr is not None))
                rc = 1
            else:
                nb_ = [i for i in STOCK_RAW["u_clocks.pll3"] if rt[i] == rs[i]]   # ours == TD there follows from the exact XOR
                if nb_:
                    print("PLL FAIL u_clocks.pll3 on %s: declared raw bits %s not TD-backed (g4p_T7_%s == stock there)" % (
                        bels["u_clocks.pll3"], nb_, s3))
                    rc = 1
        if REF10_ARM and m:   # pad-T7 arm (read on silicon): stock vs ours = the g4p_T7 declared set with REFCLK_10 for the pad arm; raw bits =
            # stock-vs-g4p bits XOR (g1g_T7 vs g4p_T7 at the placed site, both TD with tied control pins)
            ra = [raw_rec("%s/oracles/%s_%s/dump" % (R, o, s3), "pll%d" % SITE_K[bels["u_clocks.pll3"]]) if ora_decode("%s_%s" % (o, s3)) else None
                  for o in ("g1g_T7", "g4p_T7")]
            if None in ra:
                print("PNR VOID: pad-T7 arm raw records g1g_T7_%s / g4p_T7_%s missing (push both with -i)" % (s3, s3))
                rc = 1
            else:
                STOCK_RAW["u_clocks.pll3"] = sorted(set(STOCK_RAW["u_clocks.pll3"]) ^ {i for i, (a, b) in enumerate(zip(*ra)) if a != b})
            STOCK_DECLARED["u_clocks.pll3"] = {
                "-ARCVAL(REFCLK,REFCLK_11)": "stock REFCLK_11 from GCLK1; ours REFCLK_10 (pad-T7 arm, read on silicon, TD g1g_T7)",
                "+ARCVAL(REFCLK,REFCLK_10)": "pad-T7 arm (read on silicon): gclkio pad T7 behind an explicit GCLK (TD g1g_T7)"}
        for n, (ss, sp) in STOCK.items():
            m = re.match(r"X(\d+)Y(\d+)/PLL$", bels.get(n) or "")
            if not m:
                print("PLL FAIL STOCK none %s: not in this image" % n)
                rc = 1
                continue
            os_ = "x%sy%s" % m.groups()
            STOCK_DECLARED[n].update(off_terms(n))
            STOCK_RAW[n] = sorted(set(STOCK_RAW[n]).union(*(bits for _, _, bits in STOCK_OFF[n])))
            bad = silicon_cmp(n, os_, ss, sd, smm, SW + "/dump", sn, sc, sp, STOCK_DECLARED[n], "stock", raw_bits=STOCK_RAW[n])
            if bad:
                print("PLL FAIL %s on %s vs stock %s %s: %s" % (n, bels[n], sp, ss, " ".join(bad)[:600]))
                rc = 1
            else:
                print("STOCK ok %s on %s = factory stock %s %s (pll_m terms, raw record bits %s, %s, pins) except declared: %s" % (
                    n, bels[n], sp, ss, STOCK_RAW[n], "pib GND" if os_.split("y")[0] == ss.split("y")[0] else "pib GND n/a (other x side)", "; ".join("%s (%s)" % (a, v if isinstance(v, str) else "ours %s, stock %s: %s" % v) for a, v in STOCK_DECLARED[n].items()) or "none"))

    for n in sorted(set(bels) - set(ORACLES)):   # every PLL without a TD tile compare is named
        print("TILE none %s: no TD oracle entry" % n)

    # IO-register clock kind per clocked IOL register from the decode (ioclk_kinds.py): tile clock (clk0/1), iogclk (TD t_iogclk*)
    # or the bank IO clock ioclkbkclko (TD t_bufio*); a register without a clkswi arc = tileclk-default; any other source = FAIL
    # (not TD-oracled). One 'IOCLK net <pad net> in|out <kind>' line per register: the package diff compares them per net
    sys.path.insert(0, "fpga/verify/chip")
    import ioclk_kinds  # noqa: E402
    kinds, ionets, iofails = ioclk_kinds.ioclk_kinds(dec)
    for f in iofails:
        print("IOCLK FAIL " + f)
        rc = 1
    print("\n".join(ioclk_kinds.lines(kinds, ionets)))

    # every loaded clkc of every routed PLL must be in OUTS (else that clock goes unconstrained)
    users = {}                                # bit -> number of cell inputs it drives
    for c in mod["cells"].values():
        for port, bits in c["connections"].items():
            if c.get("port_directions", {}).get(port) != "output":
                for b in bits:
                    users[b] = users.get(b, 0) + 1
    for inst in sorted(bels):
        loaded = [i for i, b in enumerate(mod["cells"][inst]["connections"].get("clkc", [])) if users.get(b)]
        listed = [o[0] for o in OUTS.get(inst, ())]
        if inst not in OUTS or set(loaded) - set(listed):
            print("PNR VOID: routed PLL %s loaded clkc %s, OUTS lists %s: unconstrained clock" % (inst, loaded, listed))
            rc = 1
    # cell input kinds per net: a domain whose PLL output feeds only the PLL feedback pin and / or the clock-forwarding output
    # pad has no register, hence no STA endpoint (decoded STA, prjeagle.sta.analyze: constrained clock, endpoints = register data pins)
    sys.path.insert(0, "fpga/verify/chip")
    from noreg_loads import NOREG_LOADS, load_kinds  # noqa: E402  (the pad clk rule, noreg_loads.py --selftest)
    load_kinds = load_kinds(mod["cells"])
    noreg_doms = {}
    clocks, names, loads = [], {}, {}      # domain -> decoded names of its PLL output at the placed site
    for inst, outs in OUTS.items():
        if inst not in bels:
            print("PLL INFO %s (OUTS) not in the routed design" % inst)
            continue
        k = SITE_K.get(bels.get(inst))
        if k is None:
            continue                           # reported above
        print("PLL %s on %s = pll%d" % (inst, bels[inst], k))
        for n, mhz, what in outs:
            ns = [x for x in (DEC_NAMES.get("pll%d.clkc_%d" % (k, n)), "pll%d_clkc_%d" % (k, n)) if x]
            clocks += ["%s=%s" % (x, mhz) for x in ns]
            names[what] = ns
            loads[what] = users.get(mod["cells"][inst]["connections"]["clkc"][n], 0)
            if loads[what] and load_kinds[mod["cells"][inst]["connections"]["clkc"][n]] <= NOREG_LOADS:
                noreg_doms[what] = sorted(load_kinds[mod["cells"][inst]["connections"]["clkc"][n]])
    for what_, why_ in sorted(noreg_doms.items()):   # still a constrained clock (clocks above); only the endpoint rule is lifted
        print("PLL INFO domain %s: loads only %s, no register -> no STA endpoint expected, endpoint check skipped" % (what_, why_))
        del names[what_], loads[what_]
    json.dump(names, open(R + "/sta_domains.json", "w"))     # domain -> decoded names at the placed site (sta_names.py)
    json.dump(loads, open(R + "/sta_loads.json", "w"))       # domain -> cell inputs on its PLL output
    # decode (dump/tiles/nl) of this fpga.bin, not of an older bitgen in the same dir
    sha_dec = open(R + "/dump/fpga.sha256").read().strip() if os.path.exists(R + "/dump/fpga.sha256") else None
    sha_bin = hashlib.sha256(open(R + "/fpga.bin", "rb").read()).hexdigest() if os.path.exists(R + "/fpga.bin") else None
    if sha_dec is None or sha_dec != sha_bin:
        print("PNR VOID: decode not of %s/fpga.bin (dump/fpga.sha256 %s, fpga.bin %s)" % (R, sha_dec, sha_bin))
        sys.exit(1)
    if not os.path.exists(R + "/hds.v"):   # the run's own netlist copy (pnr.sh copies it in)
        print("PNR VOID: %s/hds.v missing (run dir from before pnr.sh kept its netlist copy)" % R)
        sys.exit(1)
    # a pad clock behind a GCLK (unit-test image gclk_clk_in: pad T7 = iol4_t x20y71.1, SDC clk_in 10 MHz, 0x0D counter) is
    # its own decoded STA domain 'clk_in'; any other pad GCLK except a bus clock = unconstrained clock
    hds = open(R + "/hds.v").read()
    # the expectation comes from synth.json (EG_PHY_GCLK whose clki is a top input port = pad clock),
    # not from a regex hit in hds.v alone: a renamed instance / missing match = VOID instead of a silent untimed pad clock
    pad_gclk_syn = sorted(p for g in (SYN or {}).get("cells", {}).values() if g["type"] == "EG_PHY_GCLK"
                          for p, d in (SYN or {}).get("ports", {}).items()
                          if d["direction"] == "input" and g["connections"].get("clki", [])[:1] == d["bits"][:1])
    pad_gclk_hds = sorted(set(re.findall(r"EG_PHY_GCLK gclk_(pad_\w+) ", hds)))
    # clocks from a bus pin (clock_table.BUS_CLOCKS: the write strobe) = own STA domain at the period of that table, found
    # by the ball name of the pad; the fork puts them on a global itself, so synth.json has no GCLK for them
    for pin, period in clock_table.BUS_CLOCKS:
        nets = re.findall(r"\.di\((pad_\w+?_di)(?:_pre)?\),\s*\.ipad\(%s\)" % pin, hds)
        n_load = len(re.findall(r"\.clk\(%s\)" % nets[0], hds)) if len(nets) == 1 else 0
        if not n_load:
            print("PNR VOID: bus clock %s: pad nets %s, %d clock loads in hds.v" % (pin, nets, n_load))
            rc = 1
            continue
        print("PLL INFO bus clock %s: net %s, %d slices, %.3f ns" % (pin, nets[0], n_load, period))
        clocks.append("%s=%.6g" % (nets[0], 1000 / period))
        names[pin], loads[pin] = [nets[0]], n_load
        pad_gclk_hds = [pg for pg in pad_gclk_hds if pg != nets[0]]
    # pll3 on refclk_11 from pad T7 over a global (y0 sites) = a decoded pad global without a synth GCLK (the fork's own
    # global for the reference): clk_in domain, 10 MHz, as above
    r11_pad = PLL3_R11_PAD and not pad_gclk_syn and pad_gclk_hds == ["pad_iol4_t_x20y71_1_di"]
    if not r11_pad and (len(pad_gclk_syn) != len(pad_gclk_hds) or any(p != "clk_in" for p in pad_gclk_syn)):
        print("PNR VOID: pad GCLKs synth.json %s (expected only clk_in) vs hds.v %s: clock domain unknown" % (pad_gclk_syn, pad_gclk_hds))
        rc = 1
    refclk_only = []
    for pg in pad_gclk_hds:
        if pg != "pad_iol4_t_x20y71_1_di":
            print("PNR VOID: pad GCLK %s is not pad T7 (x20y71.1): unconstrained clock" % pg)
            rc = 1
            continue
        n_load = len(re.findall(r"\(%s\)" % pg, hds)) - 1     # cell inputs (minus the GCLK clko)
        n_ref = len(re.findall(r"\.refclk\(%s\)" % pg, hds))
        clocks.append("%s=%.6g" % (pg, clock_table.CLK_IN_MHZ))   # always timed, the skip below only lifts the endpoint rule
        if n_load == n_ref >= 1:   # full image: the global's only load = pll3 refclk -> no endpoints
            print("PLL INFO pad GCLK %s: only PLL refclk loads (%d), no clk_in STA domain (0 endpoints checked)" % (pg, n_ref))
            refclk_only.append(pg)
            continue
        names["clk_in"] = [pg]
        loads["clk_in"] = n_load
    json.dump(names, open(R + "/sta_domains.json", "w"))     # rewritten with the pad clock domain
    json.dump(loads, open(R + "/sta_loads.json", "w"))
    sys.path.insert(0, "toolchain")
    import prjeagle_env  # noqa: E402  (pin helper, python twin: REFUSES unless the clone = prjeagle_pin.txt)
    prjeagle_db = prjeagle_env.setup()      # also puts the pinned prjeagle on PYTHONPATH
    # data loads behind a global buffer move to its input net (the analyzer skips EG_PHY_GCLK)
    with open(R + "/gclk_through.txt", "w") as f:
        thru = ["python3", T + "/timing/gclk_through.py", R + "/hds.v", R + "/hds_thru.v"]
        if subprocess.call(thru, stdout=f, stderr=subprocess.STDOUT):
            print("PNR VOID: GCLK output with data loads and no driver (%s/gclk_through.txt)" % R)
            sys.exit(1)
    args = ["python3", "-m", "prjeagle.sta.analyze", "--db", prjeagle_db, R + "/hds_thru.v",
            "%s/dec.sdf" % R, "--tsv", "%s/sta.tsv" % R]
    for c in clocks:
        args += ["--clock", c]
    with open("%s/sta.txt" % R, "w") as f:
        if subprocess.call(args, stdout=f, stderr=subprocess.STDOUT):
            print("PNR FAILED (prjeagle.sta.analyze rc != 0, %s/sta.txt)" % R)
            sys.exit(1)
    tsv = open("%s/sta.tsv" % R).read()
    for pg in refclk_only:   # a load the refclk count missed shows up here as an endpoint
        if "\t%s\t" % pg in tsv:
            print("PNR VOID: pad GCLK %s counted as refclk-only but has STA endpoints" % pg)
            rc = 1
    for dom, ns in names.items():             # every clock domain, not only cap125 / dac125
        if not ns or not any("\t%s\t" % c in tsv for c in ns):
            print("PNR VOID: 0 %s endpoints in the decoded STA (names %s)" % (dom, ns))
            rc = 1
    for line in open("%s/sta.txt" % R):
        if " MHz (T " in line:                     # every named clock
            print(line.rstrip()[:200])
    if subprocess.call(["python3", T + "/eg4_rename_sites.py", R + "/routed.json", R + "/sta.tsv", R + "/sta_r.tsv"]):
        print("PNR FAILED (eg4_rename_sites.py rc != 0)")
        rc = 1
    with open(R + "/newfail.txt", "w") as f:
        if subprocess.call(["python3", T + "/newfail.py", R + "/sta_r.tsv", R + "/routed.json"], stdout=f):
            print("PNR FAILED (newfail.py rc != 0)")
            rc = 1
    print("newfail: " + (open(R + "/newfail.txt").read().strip().splitlines() or ["(empty)"])[-1][:160])
    sys.exit(rc)


if __name__ == "__main__":
    main()
