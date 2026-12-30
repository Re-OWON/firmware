#!/usr/bin/env python3
"""The clocks of a decoded image by clock domain: the name of a PLL net depends on the site of its PLL.
  preflash_domains.py clocks HDS.v MAP.tsv [--domains sta_domains.json]   print the --clock arguments of prjeagle.sta.analyze, write MAP.tsv
  preflash_domains.py pins MAP_A.tsv MAP_B.tsv     both pin clocks (clk_in, exmc_nwe) are in both maps and equal
  preflash_domains.py report STA.tsv REF.tsv CLK.txt OFF STA.txt STRICT MAP.tsv   print the report of one image against a reference
  preflash_domains.py untimed STA.txt DOMAINS.json HDS.v [restore]   print the domains the image must have and STA.txt has no clock line of;
                                                   HDS.v = the decoded netlist of the run (a pin that only feeds PLL references is not asked for)
  preflash_domains.py --selftest
Exit 0 = done, 1 = a finding of pins or untimed, 2 = usage; report always ends with 0, its verdict is the PREFLASH line."""
import json
import os
import re
import sys

_FPGA = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../../fpga")
sys.path[:0] = [_FPGA, _FPGA + "/common/flow"]
import pad_only_clocks  # noqa: E402  (standard library only)
from boards import BOARD  # noqa: E402
from common import clock_table  # noqa: E402  (standard library only)

# A domain finds its net through sta_domains.json (written by fpga/common/flow/pll_post.py for the run: domain -> decoded names),
# without that file through the netlist: the PLL with CLKC4 enabled is pll3, the other one pll0, and the name is the one of
# the optional name table (net_names.json, 'pllK.clkc_N', K = instance number) or pllK_clkc_N. Only names declared as wires
# in HDS.v are timed. The report names the domains and pin clocks without a net and the clocks without an endpoint.
# domain: (clock name in the reference report, MHz, PLL role, clkc index) of every PLL output with a load, from the clock table
_REF_NAME = {pre: net for _, pre, net in BOARD.clock_params.GCLKS}
# the analysis frequency of the build gate (clock_table.analysis_mhz: the core clock at its sign-off period), not the nominal one
DOMAINS = {clock_table.short_name(net): (_REF_NAME[net], "%.6g" % clock_table.analysis_mhz(net, mhz), pll, k)
           for pll, k, net, mhz in clock_table.PLL_CLOCKS}
# pin clocks of the clock table (clk_in 10 MHz, the write strobe exmc_nwe at its bus period), timed like the seed run (pll_post.py): the net is a pad's
# global-buffer output; sta_domains.json names it, else it is found in HDS.v by the rule of pll_post.py (pad T7 for clk_in, ipad(<pin>) for a bus pin)
PIN_MHZ = {pin: "%.6g" % mhz for pin, mhz in clock_table.PIN_CLOCKS}
CLK_IN_NET = "pad_iol4_t_x20y71_1_di"      # pll_post.py: pad T7 = the oscillator pin
# the domains an image must time: the design's clock domains of BOARD.clock_params.DOMAIN_CLOCK (core, lcd, ps) and the bus clock (the write strobe, a pad of
# every image). Every other clock of the table may be without a clock line, each for its reason: 10m = pll3 feedback only, lcd_out = the lcd_pclk pad
# output (no register endpoint), pll0_fb = pll0 feedback only (PLL outputs without a register load), clk_in = the oscillator
# pad, a clock only of an image whose global feeds more than the PLL refclks (pll_post.py)
_PRE = {net: pre for _, pre, net in BOARD.clock_params.GCLKS}
REQUIRED = [clock_table.short_name(_PRE[net]) for net in BOARD.clock_params.DOMAIN_CLOCK.values()] + [pin for pin, _ in BOARD.clock_params.BUS_CLOCKS]
# the pins that a PLL of the board takes its reference from. One that feeds nothing else in the netlist of the image (unclocked_pins) has no
# register, so no clock line is asked for it; with any other load it is a required clock like the write strobe
REFERENCE_PINS = tuple(pin for pin, _ in BOARD.clock_params.BUS_CLOCKS if pin in BOARD.clock_params.PLL_REFERENCE.values())
# the restore image: the design domains whose clock it has, its bus clock, and clk_in, which clocks its reset and trigger
_RESTORE_PRE = {net for _, _, net, _ in clock_table.RESTORE.plls}
REQUIRED_RESTORE = [clock_table.short_name(_PRE[net]) for net in BOARD.clock_params.DOMAIN_CLOCK.values() if _PRE[net] in _RESTORE_PRE] + [
    pin for pin, _ in clock_table.RESTORE.bus] + ["clk_in"]
SUMM = r"(\S+) @ .*?(\d+) endpoints, (\d+) failing, worst slack (\S+) ns.*Fmax (\S+) MHz"


def plls(hds):
    """instance number -> (has CLKC4, refclk net) of the EG_PHY_PLL cells of a prjeagle.verilog netlist"""
    out = {}
    for par, inst, body in re.findall(r"EG_PHY_PLL #\(((?:(?!EG_PHY_)[\s\S])*?)\)\s+(\w+) \(([\s\S]*?)\);", hds):
        m = re.match(r"pll(\d)$", inst)
        if m:
            r = re.search(r"\.refclk\((\w+)\)", body)
            out[int(m.group(1))] = ('CLKC4_ENABLE("ENABLE")' in par, r.group(1) if r else None)
    return out


def unclocked_pins(hds, pins=REFERENCE_PINS):
    """those of the reference pins whose pad feeds only references of PLLs"""
    nets = {pin: pad_only_clocks.pin_nets(hds, pin) for pin in pins}
    return [pin for pin, n in nets.items() if len(n) == 1 and pad_only_clocks.only_references(hds, n[0])]


def clocks(hds, dec_names, domains=None):
    """[(domain, reference name, net of this image, MHz)], [missing domains]"""
    wires = set(re.findall(r"^wire (\w+);", hds, re.M))
    p = plls(hds)
    role = {}
    if domains is None:
        r3 = [k for k, (c4, _) in p.items() if c4]
        r0 = [k for k, (c4, _) in p.items() if not c4]
        if len(r3) == 1:
            role["pll3"] = r3[0]
            if len(r0) > 1:     # test PLLs besides: pll0 = the one fed by pll3 clkc_3 (the pll0ref net)
                r0 = [k for k in r0 if p[k][1] in ("pll%d_clkc_3" % r3[0], dec_names.get("pll3.clkc_3"))]
        if len(r0) == 1:
            role["pll0"] = r0[0]
    got, missing = [], []
    for dom, (ref_name, mhz, rl, n) in DOMAINS.items():
        if domains is not None:
            cand = domains.get(dom, [])
        elif rl in role:
            cand = [dec_names.get("pll%d.clkc_%d" % (role[rl], n)), "pll%d_clkc_%d" % (role[rl], n)]
        else:
            cand = []
        cand = [c for c in cand if c and c in wires]
        if cand:
            got.append((dom, ref_name, cand[0], mhz))
        else:
            missing.append(dom)
    unclocked = unclocked_pins(hds)
    for pin, mhz in PIN_MHZ.items():
        if pin in unclocked:       # no domain of the run, but timed as pll_post.py does: an endpoint on it would show
            cand = pad_only_clocks.pin_nets(hds, pin)
        elif domains is not None:
            cand = domains.get(pin, [])
        elif pin == "clk_in":      # a global of the pad whose loads are not only PLL refclks (else no clk_in domain, pll_post.py)
            cand = [CLK_IN_NET] if re.search(r"EG_PHY_GCLK gclk_%s " % CLK_IN_NET, hds) and not pad_only_clocks.only_references(hds, CLK_IN_NET) else []
        else:
            cand = pad_only_clocks.pin_nets(hds, pin)[:1]
        cand = [c for c in cand if c in wires]
        if cand:
            got.append((pin, pin, cand[0], mhz))
        elif pin != "clk_in":      # the oscillator pad is no clock of an image whose global only feeds PLL refclks; a bus clock is always there
            missing.append(pin)
    return got, missing


def summaries(f):
    s = {}
    for line in open(f) if isinstance(f, str) else f:
        m = re.match(SUMM, line)
        if m:
            s[m.group(1)] = m.groups()[1:]
    return s


def report(tsv, ref, clk, off, sta, strict, mapf):
    cmap = {r[2]: (r[0], r[1]) for r in (ln.rstrip("\n").split("\t") for ln in open(mapf)) if len(r) >= 4}   # clock net -> (domain, reference name)

    def load(f, ren, worst=False):
        """{(clock, cell, pin): slack}, number of lines that are no row; worst = the lowest slack of a repeated key stays"""
        r, unread = {}, 0
        for ln in open(f):
            p = ln.rstrip("\n").split("\t")
            try:
                k, v = (ren.get(p[1], p[1]), p[2], p[3]), float(p[0])
                if v != v:       # nan is no slack: it is below nothing
                    raise ValueError(p[0])
            except (ValueError, IndexError):
                unread += bool(ln.strip())
                continue
            r[k] = min(v, r[k]) if worst and k in r else v
        return r, unread
    st, _ = load(ref, {})
    b, unread = load(tsv, {n: s for n, (d, s) in cmap.items()}, True)   # clock name of this image -> reference name of its domain
    summ, refsumm = summaries(sta), summaries(ref.replace(".tsv", ".txt")) if ref.endswith(".tsv") else {}
    out = ["== image @%s" % off, "  %-26s %21s %21s" % ("clock (domain)", "this: fail/worst/Fmax", "reference: fail/worst/Fmax")]
    for c, v in summ.items():
        d, s = cmap.get(c, ("?", c))
        r = refsumm.get(s, ("-", "-", "-", "-"))
        out.append("  %-26s %6s %7s %6s %6s %7s %6s" % (s if c == s else "%s<-%s" % (s, c), v[1], v[2], v[3], r[1], r[2], r[3]))
    miss = [d for d, (s, *_r) in DOMAINS.items() if s not in {x[1] for x in cmap.values()}]
    if miss:
        out.append("  WARN domains not timed in this image (no clock net): %s" % " ".join(miss))
    # the write strobe is a pad of every image (pll_post.py times it); the oscillator pad (clk_in) is none of an image whose global only feeds PLL refclks
    pins = [p for p in PIN_MHZ if p != "clk_in" and p not in {x[0] for x in cmap.values()}]
    if pins:
        out.append("  WARN pin clock not timed in this image (no net found): %s" % " ".join(pins))
    idle = [d for c, (d, _s) in cmap.items() if c not in summ]
    if idle:
        out.append("  clocks without a timed endpoint in this image: %s" % " ".join(idle))
    st_clocks = {k[0] for k in st}
    new = sorted((s, k) for k, s in b.items() if s < 0 and st.get(k, 1) >= 0)
    for s, k in new[:30]:
        out.append("  NEW %8.3f  %-16s %-12s %-8s reference %s" % (s, k[0], k[1], k[2], st.get(k, "(no endpoint)" if k[0] in st_clocks else "(clock not recorded)")))
    m = re.search(r"ours-only (\d+), ref-only (\d+)", open(clk).read())
    oo, ro = (int(m.group(1)), int(m.group(2))) if m else (-1, -1)
    # an image with no endpoint rows, rows that do not parse, or no clock compare result is not a pass: nothing was judged
    broken = (["no endpoint rows in %s" % tsv] if not b else []) + (["%d lines of %s are no endpoint row" % (unread, tsv)] if unread else []) + (
        ["no `ours-only N, ref-only N` line in %s (the clock compare died)" % clk] if not m else [])
    out += ["  FAIL %s" % x for x in broken]
    fail = bool(new) or bool(broken) or ((oo != 0 or ro != 0) and strict == "1")
    if m and (oo or ro):
        out.append("  WARN clock network differs from the reference (%s): ours-only %d, ref-only %d" % (clk, oo, ro))
    out.append("PREFLASH @%s: %s  new failing endpoints %d, clock terms ours-only %d ref-only %d" % (
        off, "FAIL" if fail else "PASS", len(new), oo, ro))
    return "\n".join(out)


def untimed(sta, domains, hds, required=REQUIRED, pins=REFERENCE_PINS):
    """the required domains without a clock line in the analyzer report STA (a path or lines), but not those of the reference pins that
    are unclocked in the decoded netlist hds; a domain counts when one of its names in DOMAINS (sta_domains.json form, domain -> names)
    heads a '<clock> @ <MHz> MHz (T ...' line"""
    timed = {m.group(1) for m in (re.match(r"(\S+) @ \S+ MHz \(T ", ln) for ln in (open(sta) if isinstance(sta, str) else sta)) if m}
    unclocked = unclocked_pins(hds, pins)
    return [d for d in required if d not in unclocked and not timed & set(domains.get(d, []))]


def pins_check(map_a, map_b):
    """problems of the pin-clock rows (clk_in, exmc_nwe) of the maps made with (a) and without (b) sta_domains.json:
    a pin missing in a map, or rows that differ"""
    rows = [{r[0]: r for r in (ln.rstrip("\n").split("\t") for ln in open(f)) if r[0] in PIN_MHZ} for f in (map_a, map_b)]
    bad = ["%s: no row in map %s" % (p, n) for p in PIN_MHZ for n, m in zip("ab", rows) if p not in m]
    return bad + ["%s: rows differ (%s / %s)" % (p, rows[0][p], rows[1][p]) for p in PIN_MHZ if p in rows[0] and p in rows[1] and rows[0][p] != rows[1][p]]


def selftest_judged(d, ref, sta):
    """an image that was not judged is no PASS; a failing row of a repeated key is not overwritten by a later passing one"""
    import os

    def w(n, t):
        with open(os.path.join(d, n), "w") as f:
            f.write(t)
        return os.path.join(d, n)
    good = w("good.tsv", "-1.0\tpll1_clkc_0\tx1_s0\tmi[0]\t1\n")
    ok_clk = w("ok_clk.txt", "ours-only 0, ref-only 0\n")
    ok_mp = w("ok_map.tsv", "10m\tclk_10m\tpll1_clkc_0\t10\n")
    assert "FAIL  new failing endpoints 1," in report(good, ref, ok_clk, "0x0", sta, "0", ok_mp)
    for what, args in (("clock compare without a result line", (good, ref, w("empty_clk.txt", ""))),
                       ("empty endpoint file", (w("empty.tsv", ""), ref, ok_clk)),
                       ("a line that is no endpoint row", (w("junk.tsv", "0.5\tpll1_clkc_0\tx1_s0\tmi[0]\t1\nTraceback\n"), ref, ok_clk)),
                       ("a nan slack", (w("nan.tsv", "nan\tpll1_clkc_0\tx1_s0\tmi[0]\t1\n"), ref, ok_clk))):
        t = report(args[0], args[1], args[2], "0x0", sta, "0", ok_mp)
        assert "  FAIL " in t and "PREFLASH @0x0: FAIL" in t, (what, t)
    t = report(w("ok.tsv", "0.5\tpll1_clkc_0\tx1_s0\tmi[0]\t1\n"), ref, ok_clk, "0x0", sta, "0", ok_mp)
    assert "PREFLASH @0x0: PASS" in t and "  FAIL " not in t, t
    twice = w("twice.tsv", "-1.0\tpll1_clkc_0\tx1_s0\tmi[0]\t1\n1.0\tpll1_clkc_0\tx1_s0\tmi[0]\t1\n")
    assert "FAIL  new failing endpoints 1," in report(twice, ref, ok_clk, "0x0", sta, "0", ok_mp), "a later passing row hid the failing one"


def selftest():
    import io
    import os
    import tempfile
    # sample in the form of a decoded product netlist: wires pll1_clkc_0..4, pll0_fb, clk_cap125_ps; pll0 (3 CLKC enabled, refclk pll1_clkc_3), pll1 (CLKC4 enabled)
    hds = "wire pll0_fb;\nwire clk_cap125_ps;\n" + "".join("wire pll1_clkc_%d;\n" % i for i in range(5)) + """
  EG_PHY_PLL #(
    .CLKC3_ENABLE("ENABLE"),
    .SYNC_ENABLE("DISABLE"))
  pll0 (
    .clkc({nc_pll0_clkc_4, nc_pll0_clkc_3, nc_pll0_clkc_2, clk_cap125_ps_pre, pll0_fb_pre}),
    .refclk(pll1_clkc_3),
    .stdby(1'b0));
  EG_PHY_PLL #(
    .CLKC3_ENABLE("ENABLE"),
    .CLKC4_ENABLE("ENABLE"),
    .SYNC_ENABLE("DISABLE"))
  pll1 (
    .clkc({pll1_clkc_4, pll1_clkc_3, pll1_clkc_2, pll1_clkc_1, pll1_clkc_0}),
    .refclk(pad_di),
    .stdby(1'b0));
"""
    # pin clocks as in a decoded image (hds.v of a seed run): the write strobe pad and the oscillator pad's global
    hds += ("wire pad_iol4_l_x0y11_3_di;\nwire pad_iol4_t_x20y71_1_di;\n  EG_PHY_IOL #(.X(1))\n  pad_iol4_l_x0y11_3 (\n    .di(pad_iol4_l_x0y11_3_di_pre),\n"
            "    .ipad(exmc_nwe),\n    .ts(1'b1));\n"
            "  EG_PHY_GCLK gclk_pad_iol4_t_x20y71_1_di (.clki(pad_iol4_t_x20y71_1_di_pre), .clko(pad_iol4_t_x20y71_1_di));\n"
            "  EG_PHY_FF ff0 (.clk(pad_iol4_t_x20y71_1_di), .d(a));\n")
    nn = {"pll0.clkc_0": "pll0_fb", "pll0.clkc_1": "clk_cap125_ps", "pll3.clkc_0": "clk_10m"}   # the form of net_names.json
    got, miss = clocks(hds, nn)
    names = {d: n for d, _s, n, _m in got}
    assert len(names) == len(DOMAINS) + len(PIN_MHZ) and not miss, (got, miss)   # every clock of the table, PLL outputs and pins
    assert names == {"cap125": "clk_cap125_ps", "pll0_fb": "pll0_fb", "pll0ref": "pll1_clkc_3",
                     "lcd_pix": "pll1_clkc_4", "10m": "pll1_clkc_0", "lcd_out": "pll1_clkc_2",
                     "clk_in": "pad_iol4_t_x20y71_1_di", "exmc_nwe": "pad_iol4_l_x0y11_3_di"}, got
    assert [m for _d, _s, _n, m in got if _d in PIN_MHZ] == ["10", "10.9091"], got   # clock_table.PIN_CLOCKS
    for dom, net in names.items():      # each clock whose net is not in the netlist is reported (the oscillator: not timed), and only that one
        g1, m1 = clocks(hds.replace("wire %s;\n" % net, ""), nn)
        assert m1 == ([] if dom == "clk_in" else [dom]) and len(g1) == len(names) - 1, (dom, g1, m1)
    assert [d for d, *_ in clocks(hds.replace(".ipad(exmc_nwe)", ".ipad(x)"), nn)[0]].count("exmc_nwe") == 0   # no pad of the strobe: missing
    # sta_domains.json form: only listed domains
    g2, _ = clocks(hds, nn, {"cap125": ["clk_cap125_ps"], "10m": ["x", "pll1_clkc_0"], "exmc_nwe": ["pad_iol4_l_x0y11_3_di"]})
    assert {d: n for d, _s, n, _m in g2} == {"cap125": "clk_cap125_ps", "10m": "pll1_clkc_0", "exmc_nwe": "pad_iol4_l_x0y11_3_di"}, g2
    # report: a timing report in the form of prjeagle.sta.analyze against reference rows
    d = tempfile.mkdtemp()
    def w(n, t):
        with open(os.path.join(d, n), "w") as f:
            f.write(t)
        return os.path.join(d, n)
    sta = w("sta.txt", "pll1_clkc_0 @ 10 MHz (T 100.000 ns): 57 endpoints, 0 failing, worst slack 96.468 ns, total negative 0.0 ns, Fmax 283.1 MHz\n"
                       "pll1_clkc_1 @ 125 MHz (T 8.000 ns): 5 endpoints, 1 failing, worst slack -0.200 ns, total negative -0.2 ns, Fmax 121.9 MHz\n"
                       "clk_cap125_ps @ 125 MHz (T 8.000 ns): 14055 endpoints, 0 failing, worst slack 0.634 ns, total negative 0.0 ns, Fmax 135.8 MHz\n")
    ref = w("ref.tsv", "0.5\tclk_10m\tx1_s0\tmi[0]\t1\n")
    w("ref.txt", "clk_10m @ 10 MHz (T 100.000 ns): 285 endpoints, 0 failing, worst slack 94.475 ns, total negative 0.0 ns, Fmax 181.0 MHz\n"
                 "clk_cap125_ps @ 125 MHz (T 8.000 ns): 24752 endpoints, 22 failing, worst slack -1.666 ns, total negative -10.5 ns, Fmax 103.5 MHz\n")
    tsv = w("sta.tsv", "-1.0\tpll1_clkc_0\tx1_s0\tmi[0]\t1\n-0.2\tpll1_clkc_1\tx2_s0\tmi[0]\t1\n")
    mp = w("map.tsv", "10m\tclk_10m\tpll1_clkc_0\t10\ncap125\tclk_cap125_ps\tclk_cap125_ps\t125\n"
                        "adc125\tclk_adc125\tpll1_clkc_1\t125\npll0_fb\tpll0_fb\tpll0_fb\t125\n")
    clk = w("clk.txt", "ours-only 1, ref-only 2\n")
    txt = report(tsv, ref, clk, "0x000000", sta, "0", mp)
    assert "clk_10m<-pll1_clkc_0" in txt and "94.475" in txt, txt                   # the reference row found through the domain
    assert "NEW   -1.000" in txt and "reference 0.5" in txt, txt                        # endpoint compared with the reference endpoint of its domain
    assert re.search(r"clk_adc125<-pll1_clkc_1 +1 +-0.200 +121.9 +- +- +-\n", txt), txt   # a clock the reference rows do not have
    assert re.search(r"NEW   -0.200  clk_adc125 .*\(clock not recorded\)", txt), txt
    assert "without a timed endpoint in this image: pll0_fb\n" in txt, txt
    assert "(no clock net): lcd_out pll0ref lcd_pix\n" in txt and "PREFLASH @0x000000: FAIL" in txt, txt
    # a write strobe whose net was not found is named in the report (the packaging step turns the line into a FAIL);
    # the oscillator pad is no clock of every image
    assert "WARN pin clock not timed in this image (no net found): exmc_nwe\n" in txt, txt
    mp2 = w("map2.tsv", open(mp).read() + "exmc_nwe\texmc_nwe\tpad_iol4_l_x0y11_3_di\t10.9091\n")
    txt2 = report(tsv, ref, clk, "0x000000", sta, "0", mp2)
    assert "pin clock not timed" not in txt2 and "clk_in" not in txt2, txt2
    selftest_judged(d, ref, sta)
    # a pin lost in BOTH maps (equal, empty rows) fails
    ra = w("map_a.tsv", "10m\tclk_10m\tp\t10\nclk_in\tclk_in\tpad_t\t10\nexmc_nwe\texmc_nwe\tpad_l\t10.9091\n")
    rb = w("map_b.tsv", open(ra).read())
    assert pins_check(ra, rb) == [], pins_check(ra, rb)
    for lost in ("clk_in", "exmc_nwe"):
        both = w("map_%s.tsv" % lost, "".join(l for l in open(ra) if not l.startswith(lost + "\t")))
        assert [m for m in pins_check(both, both) if m.startswith(lost)], (lost, pins_check(both, both))
    assert pins_check(ra, w("map_c.tsv", open(ra).read().replace("pad_t", "pad_u"))), "pin rows with / without sta_domains.json differ"
    # a required domain without a clock line is named; the optional ones (10m lcd_out pll0_fb clk_in) are not
    assert REQUIRED == ["cap125", "lcd_pix", "pll0ref", "exmc_nwe"], REQUIRED
    assert REQUIRED_RESTORE == ["lcd_pix", "exmc_nwe", "clk_in"], REQUIRED_RESTORE
    dj = {"cap125": ["clk_cap125_ps"], "lcd_pix": ["pll2_clkc_4"], "pll0ref": ["pll2_clkc_3"], "exmc_nwe": ["pad_l"], "10m": ["pll2_clkc_0"]}
    ln = ["%s @ 10 MHz (T 100.000 ns): 5 endpoints, 0 failing, worst slack 1.0 ns" % c for c in ("clk_cap125_ps", "pll2_clkc_4", "pll2_clkc_3", "pad_l")]
    assert untimed(ln, dj, hds) == [], untimed(ln, dj, hds)
    for gone, dom in enumerate(REQUIRED):      # ln is in the order of REQUIRED
        assert untimed(ln[:gone] + ln[gone + 1:], dj, hds) == [dom], (gone, dom)
    assert untimed(ln, {k: v for k, v in dj.items() if k != "exmc_nwe"}, hds) == ["exmc_nwe"]    # no name for the domain at all
    # a pin that only feeds the reference of a PLL is not asked for; with a register on it, without its PLL or without its pad it is
    pad = "  EG_PHY_PAD\n  pad_r_di0 (\n    .di(pad_r_di),\n    .ipad(link_pin),\n    .ts(1'b1));\n"
    pll = "  pll2 (\n    .refclk(pad_r_di));\n"
    for what, net, want in (("reference only", pad + pll, []), ("one register", pad + pll + "  ff1 (.clk(pad_r_di), .d(a));\n", ["link_pin"]),
                            ("no PLL", pad, ["link_pin"]), ("no pad", pll, ["link_pin"])):
        assert untimed(ln, dj, hds + net, REQUIRED + ["link_pin"], ("link_pin",)) == want, what
    print("preflash_domains selftest ok")


if __name__ == "__main__":
    a = sys.argv[1:]
    if a == ["--selftest"]:
        selftest()
    elif a[:1] == ["clocks"] and len(a) in (3, 5):
        hds = open(a[1]).read()
        import os
        nf = "toolchain/data/net_names.json"
        dn = {k: v for k, v in json.load(open(nf)).items() if "clkc" in k} if os.path.exists(nf) else {}
        dm = json.load(open(a[4])) if len(a) == 5 and a[3] == "--domains" else None
        got, miss = clocks(hds, dn, dm)
        with open(a[2], "w") as f:
            for d, s, n, m in got:
                f.write("%s\t%s\t%s\t%s\n" % (d, s, n, m))
                print("--clock %s=%s" % (n, m))
        if miss:
            print("preflash_domains: no clock net for domain(s) %s" % " ".join(miss), file=sys.stderr)
    elif a[:1] == ["untimed"] and (len(a) == 4 or a[4:] == ["restore"]):     # exit 1 + the domain names on stdout
        bad = untimed(a[1], json.load(open(a[2])), open(a[3]).read(), REQUIRED_RESTORE if a[4:] else REQUIRED)
        print(" ".join(bad))
        sys.exit(1 if bad else 0)
    elif a[:1] == ["pins"] and len(a) == 3:     # exit 1 + the problems on stdout
        bad = pins_check(a[1], a[2])
        print("\n".join(bad))
        sys.exit(1 if bad else 0)
    elif a[:1] == ["report"] and len(a) == 8:
        print(report(*a[1:]))
    else:
        print(__doc__)
        sys.exit(2)
