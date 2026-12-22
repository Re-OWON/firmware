#!/usr/bin/env python3
"""Cell parameters and ties between synthesis and bitstream (NET-TERMS = review 2026-12-22-fork-rebase-d11-fable D5 + D6;
build host, light; called by chip/pnr.sh per seed; replaces the BRAM-only gate of NI10-BRAMTERM (review 2026-12-21 D8), whose terms and 4 damage cases are part (a) here).
Why: eg4_bitgen.py silently drops a PROPERTY the bit database does not know (comment at the PLL_DB_NAMES line): a cell parameter
the synthesis asked for can vanish between synth.json and decoded.json with no other gate noticing (NI10: an OUTREG block RAM
without register bit reads one clock early). And RULES F-OPEN1: unused block RAM / multiplier / pad inputs stay open, never tied
to 0 (ties to 0 on unused block RAM address bits scrambled the LCD of every rebuilt image).

(a) PARAMETERS. Cells: EG_PHY_BRAM, EG_PHY_FIFO, EG_PHY_BRAM32K, EG_PHY_MULT18, EG_PHY_PLL (parameters from routed.json, which
    must equal synth.json per type / name / value: nextpnr changed or lost nothing) and the pad cells EG_PHY_PAD / IOB (born in
    nextpnr, so routed.json only; synth.json has no pad cell). Per cell, located by its BEL XnYm/NAME (decoded tile x/y, block
    prefix EMB<n> / EMB32K<n> / MULT18_<n> / PLL / IOL<n>), every parameter must have
      - a decoded PROPERTY(<block>.<NAME>,<VALUE>) of the same value, or
      - for the numeric PLL parameters, SELECTOR(PLL,<NAME>,<bit>) terms whose bit set is the value in the db encoding
        (PLL_SEL_OFFSET), or
      - an entry in NO_TERM (parameter without a bit, with its reason), or in VALUE_ALIAS (decoded spelling differs).
    A parameter in none of them = FAIL (cell, parameter, value printed). Block RAM, 32K block RAM and multiplier are compared
    both ways: a decoded term the cell never asked for = FAIL too. Pads and PLLs one way only (the bitgen adds registers /
    tristate terms of its own: TO_DFFMODE, TSMUX INV).
(b) TIES. A constant-0 tie = a cell input on a net driven by the GND_DRV cell (or a literal "0"). Counted per cell kind on
    UNUSED inputs only, defined by mode and width:
      block RAM (9K, 32K): a control pin cea/ceb/wea/web/ocea/oceb/rsta/rstb/csa/csb whose paired *MUX parameter is a
        constant (0 or 1, not SIG): the mux ignores the pin; every address bit addra/addrb (a constant address bit is depth the
        design does not use; ASSUMPTION: which end of the address is unused for a wide word is not known, so none is exempt);
        data bit dia/dib[i] with i >= DATA_WIDTH of its port.
      multiplier (MULT18X18C): the control pins cea ceb cepd rstan rstbn rstpdn signeda signedb whose *MUX parameter
        (CEAMUX ... SIGNEDBMUX) is a constant. The operand pins a/b[17:0] are all in use in this mode (18 x 18), a zero in an
        operand is data: counted as INFO only (zero-extension of a narrow operand cannot be told from used data).
      pad (EG_PHY_PAD / IOB): rst unless OUTRSTMUX or INRSTMUX is RST; do unless MODE is OUT / BI / BIDIR; ts unless MODE is
        BI / BIDIR.
    PLL control inputs are driven on purpose (F-OPEN1) and not counted. Above 0 = FAIL.
Data on neither table is a finding: never widen the tables to hide a FAIL.
Usage: net_terms_check.py RUN_DIR | --synth S.json --routed R.json --decoded D.json | --selftest
Last line NET_TERMS_CHECK PASS|FAIL (--selftest: NET_TERMS_CHECK SELFTEST PASS|FAIL)."""
import argparse
import collections
import copy
import json
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
PAD_TYPES = ("EG_PHY_PAD", "IOB")
KIND = {"EG_PHY_BRAM": "BRAM", "EG_PHY_FIFO": "BRAM", "EG_PHY_BRAM32K": "BRAM32K", "EG_PHY_MULT18": "MULT", "EG_PHY_PLL": "PLL",
        "EG_PHY_PAD": "PAD", "IOB": "PAD"}
TWO_WAY = ("BRAM", "BRAM32K", "MULT")          # decoded terms the cell never asked for are checked too
BEL = re.compile(r"X(\d+)Y(\d+)/(\w+)$")
PROP = re.compile(r"PROPERTY\((\w+)\.(\w+),(\w+)\)$")
SELE = re.compile(r"SELECTOR\(PLL,(\w+),(\d+)\)$")

# (cell kind, parameter pattern, value or None = any, reason). A parameter here has no PROPERTY term on purpose.
NO_TERM = [
    ("BRAM*", r"INITP?_[0-9A-F]+", None, "memory content: stored as MEMORY terms, not PROPERTY; no gate compares it with the decode (review Q3)"),
    ("BRAM*", r"\w+MUX", "SIG", "SIG = the mux passes the pin: db default, no bit (s9: 57 EMB + 16 EMB32K cells carry it, decode has 0 terms)"),
    ("BRAM*", r"REGMODE_[AB]", "NOREG", "NOREG is the db default and may be left out of the decode (NI10-BRAMTERM header text)"),
    ("PAD", "BALL", None, "ball = placement of the pad cell, the tile of the BEL itself; no config bit (pad_table_check.py checks the ball table)"),
    ("PLL", "FIN", None, "input frequency in MHz: timing information of nextpnr, no bit"),
    ("PLL", "FEEDBK_PATH", None, "feedback source: the routed arc ARCVAL(FBCLK,..) carries it (pll_post.py rule 1), no PROPERTY"),
    ("PLL", "REFCLK_DIV", "1", "divider 1 = db default, leaves no bit; UNSURE, a value other than 1 has no entry and FAILs until the encoding is known"),
    ("PLL", "FBCLK_DIV", "1", "divider 1 = db default, leaves no bit; UNSURE (same as REFCLK_DIV)"),
]
# decoded spelling differs from the cell parameter: (kind, parameter, cell value) -> decoded value
VALUE_ALIAS = {
    ("PAD", "MODE", "BIDIR"): "BI",    # s9: 15 pad cells MODE=BIDIR, decode IOL MODE,BI (16 terms, one more is a MODE=BI cell)
}
# numeric PLL parameters: decode = SELECTOR(PLL,<NAME>,<bit>) with value + offset as bit set; observed on both s9 PLLs
# (pll_m_x0y71, pll_m_x0y0), not read from the bitgen: UNSURE until a third value disagrees. No entry = offset 0.
PLL_SEL_OFFSET = {"DIV": -1, "FPHASE": 5, "ICP_CURRENT": -1}
PLL_SEL_NAMES = r"CLKC\d_(CPHASE|DIV|FPHASE)|FREQ_LOCK_ACCURACY|GMC_GAIN|GMC_TEST|ICP_CURRENT|KVCO|LPF_CAPACITOR|LPF_RESISTOR"
MULT_CTRL = {"cea": "CEAMUX", "ceb": "CEBMUX", "cepd": "CEPDMUX", "rstan": "RSTANMUX", "rstbn": "RSTBNMUX",
             "rstpdn": "RSTPDNMUX", "signeda": "SIGNEDAMUX", "signedb": "SIGNEDBMUX"}
BRAM_CTRL = {"cea": "CEAMUX", "ceb": "CEBMUX", "wea": "WEAMUX", "web": "WEBMUX", "ocea": "OCEAMUX", "oceb": "OCEBMUX",
             "rsta": "RSTAMUX", "rstb": "RSTBMUX", "csa": "CSAMUX", "csb": "CSBMUX"}


def nv(v):
    """Normalised parameter value: str, trailing space of bit-like strings stripped, 32-bit binary -> decimal."""
    v = v.strip() if isinstance(v, str) else str(v)
    return str(int(v, 2)) if re.fullmatch("[01]{32}", v) else v


def cells_of(netlist):
    for mod in netlist["modules"].values():
        for name, cell in mod.get("cells", {}).items():
            yield name, cell


def no_term(kind, name, val):
    for k, pat, v, why in NO_TERM:
        if (k == kind or (k.endswith("*") and kind.startswith(k[:-1]))) and re.fullmatch(pat, name) and (v is None or v == val):
            return why
    return None


class Decoded:
    def __init__(self, decoded):
        self.props = collections.defaultdict(lambda: collections.defaultdict(set))   # (x, y) -> "block.NAME" -> values
        self.sel = collections.defaultdict(lambda: collections.defaultdict(set))     # (x, y) -> NAME -> bits
        self.iol = set()                                                              # (x, y) of the iol quad tiles
        for tile in decoded.values():
            xy = (tile["x"], tile["y"])
            if tile.get("type", "").startswith("iol"):
                self.iol.add(xy)
            for t in tile.get("terms", []):
                m = PROP.match(t)
                if m:
                    self.props[xy]["%s.%s" % (m.group(1), m.group(2))].add(m.group(3))
                m = SELE.match(t)
                if m:
                    self.sel[xy][m.group(1)].add(int(m.group(2)))


def block_of(cell, dec):
    """(x, y, decoded block prefix) of a cell from its BEL, None when it has none. A pad BEL XnYm/PAD<k> (IOB<k>) sits in an
    iol quad tile with 4 blocks IOL0..3: the quad at the pad's own x/y holds it as IOL<k>; else the quad one row up (left / right
    edge) or one column left (bottom / top edge) holds it as IOL<2+k>. Checked on the 113 pads of s9: each finds a quad."""
    m = BEL.match(cell.get("attributes", {}).get("NEXTPNR_BEL", ""))
    if not m:
        return None
    x, y, b = int(m.group(1)), int(m.group(2)), m.group(3)
    m = re.fullmatch(r"(?:PAD|IOB)(\d)", b)
    if not m:
        return (x, y, b)
    k = int(m.group(1))
    for tx, ty, idx in ((x, y, k), (x, y + 1, 2 + k), (x - 1, y, 2 + k)):
        if (tx, ty) in dec.iol:
            return (tx, ty, "IOL%d" % idx)
    return None


def check_params(synth, routed, dec, out):
    """Part (a); out = list of failure lines. Returns per-kind counters (cells, params, matched, listed)."""
    stat = collections.Counter()
    # synth.json against routed.json: nextpnr changed or lost no parameter of the checked cell types
    sc, rc = collections.Counter(), collections.Counter()
    for src, c in ((synth, sc), (routed, rc)):
        for _, cell in cells_of(src):
            if cell.get("type") in KIND and cell["type"] not in PAD_TYPES:
                for k, v in cell.get("parameters", {}).items():
                    c[(cell["type"], k, nv(v))] += 1
    for key in sorted(set(sc) | set(rc)):
        if sc[key] != rc[key]:
            out.append("FAIL synth.json has %d, routed.json %d cells of %s with %s=%s" % (sc[key], rc[key], key[0], key[1], key[2]))
    for name, cell in sorted(cells_of(routed)):
        kind = KIND.get(cell.get("type"))
        if kind is None:
            continue
        blk = block_of(cell, dec)
        if blk is None:
            out.append("FAIL %s %s: no NEXTPNR_BEL, no decoded tile holds it" % (kind, name))
            continue
        x, y, b = blk
        stat[(kind, "cells")] += 1
        props, sel = dec.props.get((x, y), {}), dec.sel.get((x, y), {})
        asked = set()
        for k, v in sorted(cell.get("parameters", {}).items()):
            v = nv(v)
            stat[(kind, "params")] += 1
            if kind == "PLL" and re.fullmatch(PLL_SEL_NAMES, k):
                off = PLL_SEL_OFFSET.get(k.split("_", 1)[-1] if k.startswith("CLKC") else k, 0)
                bits = sel.get(k, set())
                enc = sum(1 << i for i in bits)
                if enc == int(v) + off:
                    stat[(kind, "matched")] += 1
                else:
                    out.append("FAIL %s %s %s=%s: SELECTOR bits %s = %d, expected %d (value %+d)" % (kind, name, k, v, sorted(bits), enc, int(v) + off, off))
                continue
            got = props.get("%s.%s" % (b, k), set())
            want = VALUE_ALIAS.get((kind, k, v), v)
            if want in got:
                asked.add((k, want))
                stat[(kind, "matched")] += 1
            elif no_term(kind, k, v) and not got:
                stat[(kind, "listed")] += 1
            else:
                out.append("FAIL %s %s %s=%s: %s" % (kind, name, k, v, ("decoded %s.%s has %s" % (b, k, sorted(got))) if got else "no decoded term %s.%s" % (b, k)))
        if kind in TWO_WAY:
            for pn, vals in sorted(props.items()):
                if pn.startswith(b + "."):
                    for v in sorted(vals):
                        if (pn.split(".", 1)[1], v) not in asked:
                            out.append("FAIL %s %s: decoded term %s,%s the cell never asked for" % (kind, name, pn, v))
    return stat


def gnd_bits(routed):
    g = set()
    for _, cell in cells_of(routed):
        if cell.get("type") == "GND_DRV":
            g.update(cell["connections"].get("GND", []))
    return g


def check_ties(routed, out):
    """Part (b): constant-0 ties on unused inputs; returns per-kind Counter (+ the INFO operand ties)."""
    g = gnd_bits(routed)
    tied = lambda b: b in g or b == "0"
    cnt = collections.Counter()
    for name, cell in sorted(cells_of(routed)):
        t, con = cell.get("type"), cell.get("connections", {})
        par = {k: nv(v) for k, v in cell.get("parameters", {}).items()}
        kind = KIND.get(t)
        if t == "EG_PHY_FIFO" or kind not in ("BRAM", "BRAM32K", "MULT", "PAD"):
            continue
        hits = []
        const = lambda p: par.get(p) in ("0", "1")
        ties = lambda pin: [i for i, b in enumerate(con.get(pin, [])) if tied(b)]
        if kind in ("BRAM", "BRAM32K"):
            for pin, mux in BRAM_CTRL.items():
                if const(mux):
                    hits += [(pin, i) for i in ties(pin)]
            for pin in ("addra", "addrb"):
                hits += [(pin, i) for i in ties(pin)]
            for pin, w in (("dia", "DATA_WIDTH_A"), ("dib", "DATA_WIDTH_B")):
                wd = int(par.get(w) or 0)
                hits += [(pin, i) for i in ties(pin) if i >= wd]
        elif kind == "MULT":
            for pin, mux in MULT_CTRL.items():
                if const(mux):
                    hits += [(pin, i) for i in ties(pin)]
            cnt[("MULT", "info")] += len(ties("a")) + len(ties("b"))
        else:
            if "RST" not in (par.get("OUTRSTMUX"), par.get("INRSTMUX")):
                hits += [("rst", i) for i in ties("rst")]
            if par.get("MODE") not in ("OUT", "BI", "BIDIR"):
                hits += [("do", i) for i in ties("do")]
            if par.get("MODE") not in ("BI", "BIDIR"):
                hits += [("ts", i) for i in ties("ts")]
        for pin, i in hits:
            cnt[(kind, "tied")] += 1
            out.append("FAIL %s %s: unused input %s[%d] tied to constant 0 (F-OPEN1)" % (kind, name, pin, i))
    return cnt


def check(synth, routed, decoded, quiet=False):
    out = []
    stat = check_params(synth, routed, Decoded(decoded), out)
    ties = check_ties(routed, out)
    if not quiet:
        for o in out[:60]:
            print(o)
        if len(out) > 60:
            print("... %d more FAIL lines" % (len(out) - 60))
        for kind in ("BRAM", "BRAM32K", "MULT", "PLL", "PAD"):
            print("%-8s cells %3d params %4d (same value decoded %4d, on NO_TERM table %4d)  unused inputs tied to 0: %d%s" % (
                kind, stat[(kind, "cells")], stat[(kind, "params")], stat[(kind, "matched")], stat[(kind, "listed")],
                ties[(kind, "tied")], ("  [info: operand bits a/b tied %d]" % ties[("MULT", "info")]) if kind == "MULT" else ""))
    print("NET_TERMS_CHECK %s" % ("FAIL" if out else "PASS"))
    return not out


# ---------------------------------------------------------------- selftest
def fixture():
    """Undamaged data. Block RAM / 32K part: the real ni10 slice (preflash tiles/decoded.json: 8 emb_32k + 3 emb_slice tiles,
    REGMODE/OCE terms only) with one cell per decoded EMB<n> / EMB32K<n> block, in the yosys json shape of
    fpga/build/pnr/runs/s7pnr_s1/synth.json. Pad, PLL, multiplier, GND_DRV part: values recorded from
    work/net-terms/s9 (decoded.json tiles iol4_b_x30y0 IOL0 and pll_m_x0y71, the MULT18_3 terms of 5/5 MULT18 blocks;
    routed.json cells dac_d9, u_clocks.pll3, u_core.gen.source.mul_source, $PACKER_GND_DRV, GND net 61754)."""
    G = 61754
    ref = json.load(open(os.path.join(HERE, "net_terms_ref/ni10_emb_slice.json")))
    cells = {}
    for tname, tile in sorted(ref.items()):
        by_blk = collections.defaultdict(dict)
        for t in tile["terms"]:
            m = re.match(r"PROPERTY\((EMB(?:32K)?)(\d)\.(\w+),(\w+)\)$", t)
            by_blk[(m.group(1), m.group(2))][m.group(3)] = m.group(4)
        for (kind, n), par in sorted(by_blk.items()):
            cells["%s_%s_%s" % (tname, kind, n)] = {"hide_name": 0, "type": "EG_PHY_BRAM32K" if kind == "EMB32K" else "EG_PHY_BRAM",
                "parameters": {k: (v + " " if v in "01" else v) for k, v in par.items()},
                "attributes": {"NEXTPNR_BEL": "X%dY%d/%s%s" % (tile["x"], tile["y"], kind, n)}, "connections": {}}
    dec = copy.deepcopy(ref)
    # pad dac_d9 (X30Y0/PAD0): parameters of routed.json, terms of decoded iol4_b_x30y0 IOL0 (BALL has no term)
    cells["dac_d9"] = {"type": "EG_PHY_PAD", "attributes": {"NEXTPNR_BEL": "X30Y0/PAD0"}, "connections": {"rst": [G], "do": [G, 49577], "I": []},
        "parameters": {"PULLMODE": "NONE", "SLEWRATE": "FAST", "DRIVE": "8", "IOTYPE": "LVCMOS33", "BALL": "B6", "OUTRSTMUX": "RST", "SRMODE": "ASYNC",
                       "TSMUX": "0 ", "DO_DFFMODE": "FF", "ODDRMODE": "DDRX1", "MODE": "OUT"}}
    dec["iol4_b_x30y0"] = {"type": "iol_quad_b", "x": 30, "y": 0, "terms": ["PROPERTY(IOL0.%s)" % s for s in (
        "DO_DFFMODE,FF", "DRIVE,8", "IOTYPE,LVCMOS33", "MODE,OUT", "ODDRMODE,DDRX1", "OUTRSTMUX,RST", "PULLMODE,NONE", "SLEWRATE,FAST", "SRMODE,ASYNC", "TSMUX,0")]}
    # pll3 (X0Y71): a subset of its parameters with the SELECTOR bits of pll_m_x0y71; FIN / FEEDBK_PATH have no term
    cells["u_clocks.pll3"] = {"type": "EG_PHY_PLL", "attributes": {"NEXTPNR_BEL": "X0Y71/PLL"}, "connections": {"reset": [G]}, "parameters": {
        "CLKC0_CPHASE": "%032d" % int("110001"), "CLKC0_DIV": "%032d" % int("110010"), "CLKC0_ENABLE": "ENABLE", "CLKC2_FPHASE": "%032d" % int("10"),
        "ICP_CURRENT": "%032d" % int("1001"), "FIN": "10.000", "FEEDBK_PATH": "CLKC0_EXT", "REFCLK_DIV": "%032d" % 1}}
    dec["pll_m_x0y71"] = {"type": "pll_matrix", "x": 0, "y": 71, "terms": ["PROPERTY(PLL.CLKC0_ENABLE,ENABLE)"] + [
        "SELECTOR(PLL,%s,%d)" % (n, b) for n, bs in (("CLKC0_CPHASE", (0, 4, 5)), ("CLKC0_DIV", (0, 4, 5)), ("CLKC2_FPHASE", (0, 1, 2)), ("ICP_CURRENT", (3,))) for b in bs]}
    # multiplier mul_source (X16Y0/MULT18_3): its control pins are open, operand zero bits tied (data)
    mp = {"CEAMUX": "1", "CEBMUX": "1", "CEPDMUX": "1", "INPUTREGA": "ENABLE", "INPUTREGB": "ENABLE", "MODE": "MULT18X18C", "OUTPUTREG": "ENABLE",
          "RSTANMUX": "1", "RSTBNMUX": "1", "RSTPDNMUX": "1", "SIGNEDAMUX": "0", "SIGNEDBMUX": "0", "SRMODE": "SYNC"}
    cells["u_core.gen.source.mul_source"] = {"type": "EG_PHY_MULT18", "attributes": {"NEXTPNR_BEL": "X16Y0/MULT18_3"},
        "parameters": {k: v + " " if v in "01" else v for k, v in mp.items()}, "connections": {"a": [49708, 49710, G, G], "b": [56495, G]}}
    dec["mult_x16y0"] = {"type": "mult", "x": 16, "y": 0, "terms": ["PROPERTY(MULT18_3.%s,%s)" % kv for kv in mp.items()]}
    cells["$PACKER_GND_DRV"] = {"type": "GND_DRV", "attributes": {}, "parameters": {}, "connections": {"GND": [G]}}
    routed = {"modules": {"top": {"cells": cells}}}
    synth = {"modules": {"top": {"cells": {k: v for k, v in cells.items() if v["type"] not in PAD_TYPES and v["type"] != "GND_DRV"}}}}
    return synth, routed, dec


def selftest():
    synth, routed, dec = fixture()
    res = []

    def case(label, data, want):
        print("--- selftest: %s (expect %s)" % (label, "PASS" if want else "FAIL"))
        got = check(*data, quiet=True)
        res.append(got == want)
        if got != want:
            print("SELFTEST case wrong: %s" % label)

    def mut(fn):
        d = (copy.deepcopy(synth), copy.deepcopy(routed), copy.deepcopy(dec))
        fn(*d)
        return d

    def cell(netlist, pred):
        return next(c for c in netlist["modules"]["top"]["cells"].values() if pred(c))

    case("undamaged: ni10 block RAM slice + pad + PLL + multiplier + GND_DRV", (synth, routed, dec), True)
    # the 4 damage cases of the former NI10-BRAMTERM gate
    for pat, label in (("REGMODE_B,OUTREG", "one REGMODE_B=OUTREG term removed"), ("OCEBMUX,1", "one OCEBMUX=1 term removed")):
        def rm(sy, ro, de, pat=pat):
            t = next((t, tile) for tile in de.values() for t in tile["terms"] if t.endswith(pat + ")"))
            t[1]["terms"].remove(t[0])
        case("damage: decoded " + label, mut(rm), False)

    def lost_oce(sy, ro, de):
        for s in (sy, ro):
            del cell(s, lambda c: c["type"] == "EG_PHY_BRAM32K" and c["parameters"].get("REGMODE_B") == "OUTREG")["parameters"]["OCEBMUX"]
    case("damage: synth cell lost its OCEBMUX (decoded term unexplained)", mut(lost_oce), False)

    def more_outreg(sy, ro, de):
        for s in (sy, ro):
            cell(s, lambda c: c["type"] == "EG_PHY_BRAM32K")["parameters"]["REGMODE_A"] = "OUTREG"
    case("damage: synth asks one more REGMODE_A=OUTREG (decoded lacks the term)", mut(more_outreg), False)

    # new (a) cases
    case("damage: pad SLEWRATE=FAST term lost in the decode", mut(lambda sy, ro, de: de["iol4_b_x30y0"]["terms"].remove("PROPERTY(IOL0.SLEWRATE,FAST)")), False)
    case("damage: PLL CLKC0_DIV selector bit 5 lost in the decode", mut(lambda sy, ro, de: de["pll_m_x0y71"]["terms"].remove("SELECTOR(PLL,CLKC0_DIV,5)")), False)

    def unknown_param(sy, ro, de):
        for s in (sy, ro):
            s["modules"]["top"]["cells"]["u_core.gen.source.mul_source"]["parameters"]["SOMENEWMODE"] = "ON"
    case("damage: multiplier parameter SOMENEWMODE on neither decode nor table", mut(unknown_param), False)

    def mult_val(sy, ro, de):
        for s in (sy, ro):
            s["modules"]["top"]["cells"]["u_core.gen.source.mul_source"]["parameters"]["SIGNEDAMUX"] = "1 "
    case("damage: multiplier SIGNEDAMUX=1 in the cell, decode says 0", mut(mult_val), False)

    # (b) cases
    case("damage: unused multiplier pin cea tied to 0 (CEAMUX=1)", mut(lambda sy, ro, de: ro["modules"]["top"]["cells"]["u_core.gen.source.mul_source"]["connections"].update(cea=[61754])), False)
    case("damage: block RAM address bit tied to 0", mut(lambda sy, ro, de: cell(ro, lambda c: c["type"] == "EG_PHY_BRAM")["connections"].update(addra=[61754, 5, 6])), False)

    def pad_tie(sy, ro, de):
        ro["modules"]["top"]["cells"]["dac_d9"]["parameters"].pop("OUTRSTMUX")
        de["iol4_b_x30y0"]["terms"].remove("PROPERTY(IOL0.OUTRSTMUX,RST)")
    case("damage: pad without reset use keeps rst tied to 0", mut(pad_tie), False)
    ok = all(res)
    print("NET_TERMS_CHECK SELFTEST %s (%d cases)" % ("PASS" if ok else "FAIL", len(res)))
    return ok


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("run", nargs="?")
    ap.add_argument("--synth")
    ap.add_argument("--routed")
    ap.add_argument("--decoded")
    ap.add_argument("--selftest", action="store_true")
    a = ap.parse_args()
    if a.selftest:
        sys.exit(0 if selftest() else 1)
    if not (a.run or (a.synth and a.routed and a.decoded)):
        ap.error("RUN_DIR or --synth/--routed/--decoded")
    pick = lambda opt, f: opt or os.path.join(a.run, f)
    ok = check(*(json.load(open(pick(o, f))) for o, f in ((a.synth, "synth.json"), (a.routed, "routed.json"), (a.decoded, "decoded.json"))))
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
