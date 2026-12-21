#!/usr/bin/env python3
"""IO-register clock kind per pad net from a decode (tiles/decoded.json), shared by pll_post.py (IOCLK lines of pll_post.txt)
and the package diff (toolchain/package/pkg_diff_print.sh compares the 'IOCLK net' lines of the new and the live package).
A clocked IOL register is one with a DO_DFFMODE / ODDRMODE (output) or IN_DFFMODE / IDDRMODE (input) property. Its clock is
the source of its [io][sp]clkswi<k> arc: clk<n> = tileclk, iogclk<n> = iogclk, ioclkbkclko = ioclkbk (TD t_iogclk*, t_bufio*).
A register without such an arc keeps the tile clock the decode does not name: kind tileclk-default (ni8 review D8: the ADC
IDDR bits 0-9 sit on it and no arc shows it). Pad net name = the decoded PAD cell pad_<tile>_<site>, site = IOL index k.
    ioclk_kinds.py DECODED_JSON     prints the pll_post IOCLK lines of a decode
    ioclk_kinds.py --selftest"""
import json
import re
import sys

REG_KEYS = {"DO_DFFMODE": "out", "ODDRMODE": "out", "IN_DFFMODE": "in", "IDDRMODE": "in"}
ARC_RE = re.compile(r"^ARCVAL\((\w+),(\w+)\)$")
PROP_RE = re.compile(r"^PROPERTY\(IOL(\d)\.(\w+),(\w+)\)$")
SRC_KINDS = (("clk", "tileclk"), ("iogclk", "iogclk"), ("ioclkbkclko", "ioclkbk"))


def ioclk_kinds(dec):
    """-> (kinds {kind: [tile, ...]}, nets {(pad net, 'in'|'out'): kind}, fails [text]); fails = arcs of another clock source"""
    kinds, nets, fails, regs = {}, {}, [], set()
    for t, v in sorted(dec.items()):
        if not v.get("type", "").startswith("iol_"):
            continue
        for a in v["terms"]:
            m = PROP_RE.match(a)
            if m and m.group(2) in REG_KEYS:
                regs.add((t, m.group(1), REG_KEYS[m.group(2)]))
        for a in v["terms"]:
            m = ARC_RE.match(a)
            n = re.match(r"^[io][sp]clkswi(\d)$", m.group(1).lower()) if m else None
            if not n:
                continue
            src = m.group(2).lower()
            k = next((k for p, k in SRC_KINDS if src.startswith(p)), None)
            if k is None:
                fails.append("%s %s <- %s: not a TD-oracled IO-register clock kind" % (t, m.group(1), m.group(2)))
                k = "other"
            kinds.setdefault(k, []).append(t)
            d = "out" if m.group(1)[0].lower() == "o" else "in"
            nets[("pad_%s_%s" % (t, n.group(1)), d)] = k
            regs.discard((t, n.group(1), d))
    for t, k, d in sorted(regs):
        kinds.setdefault("tileclk-default", []).append(t)
        nets[("pad_%s_%s" % (t, k), d)] = "tileclk-default"
    return kinds, nets, fails


def lines(kinds, nets):
    """the pll_post.txt text: the kind-count line (tileclk kinds without the tile list) and one 'IOCLK net' line per pad net register"""
    out = ["IOCLK kinds: " + ", ".join("%s %d" % (k, len(v)) for k, v in sorted(kinds.items())) +
           "".join(" | %s: %s" % (k, " ".join(sorted(set(v))[:6])) for k, v in sorted(kinds.items()) if not k.startswith("tileclk"))]
    out += ["IOCLK net %s %s %s" % (n, d, k) for (n, d), k in sorted(nets.items())]
    return out


def selftest():
    dec = {"iol4_r_x40y35": {"type": "iol_quad_r", "terms": ["ARCVAL(OSCLKSWI1,IOGCLK1)", "PROPERTY(IOL1.DO_DFFMODE,FF)",
                                                              "PROPERTY(IOL3.ODDRMODE,DDRX1)", "ARCVAL(OSCLKSWI3,CLK0)"]},
           "iol4_l_x0y5": {"type": "iol_quad_l", "terms": ["PROPERTY(IOL2.IN_DFFMODE,FF)", "PROPERTY(IOL2.IDDRMODE,DDRX1)",
                                                           "PROPERTY(IOL3.IN_DFFMODE,FF)", "ARCVAL(IPCLKSWI3,IOGCLK0)",
                                                           "PROPERTY(IOL0.TO_DFFMODE,LATCH)"]},
           "iol4_t_x1y2": {"type": "iol_quad_t", "terms": ["ARCVAL(ISCLKSWI0,IOCLKBKCLKO)", "ARCVAL(OSCLKSWI1,FOO)"]},
           "other_x1y1": {"type": "lut", "terms": ["PROPERTY(IOL0.DO_DFFMODE,FF)"]}}
    kinds, nets, fails = ioclk_kinds(dec)
    assert nets == {("pad_iol4_r_x40y35_1", "out"): "iogclk", ("pad_iol4_r_x40y35_3", "out"): "tileclk",
                    ("pad_iol4_l_x0y5_3", "in"): "iogclk", ("pad_iol4_l_x0y5_2", "in"): "tileclk-default",
                    ("pad_iol4_t_x1y2_0", "in"): "ioclkbk", ("pad_iol4_t_x1y2_1", "out"): "other"}, nets
    assert {k: len(v) for k, v in kinds.items()} == {"iogclk": 2, "tileclk": 1, "ioclkbk": 1, "other": 1, "tileclk-default": 1}, kinds
    assert len(fails) == 1 and "FOO" in fails[0], fails
    assert lines(kinds, nets)[0].startswith("IOCLK kinds: ioclkbk 1, iogclk 2, other 1, tileclk 1, tileclk-default 1 | ioclkbk:"), lines(kinds, nets)[0]
    print("ioclk_kinds selftest ok")


if __name__ == "__main__":
    if sys.argv[1:] == ["--selftest"]:
        selftest()
    elif len(sys.argv) == 2:
        print("\n".join(lines(*ioclk_kinds(json.load(open(sys.argv[1])))[:2])))
    else:
        sys.exit(__doc__)
