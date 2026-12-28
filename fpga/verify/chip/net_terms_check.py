#!/usr/bin/env python3
"""Cell parameters and ties between synthesis and bitstream (light; called by chip/pnr.sh per seed).
Reads the decode of the bits of fpga.bin (RUN_DIR/tiles/decoded.json, toolchain/bitstream/eg4_decode.py), never the term list the
bitgen wrote (RUN_DIR/decoded.json): a term of that list is no proof of a bit.
Why: the bitgen silently drops a PROPERTY the bit database does not know: a cell parameter the synthesis asked for can vanish
between synth.json and fpga.bin with no other gate noticing (an OUTREG block RAM without register bit reads one clock early).
And unused block RAM / multiplier / pad inputs stay open, never tied
to 0 (ties to 0 on unused block RAM address bits scrambled the LCD of every rebuilt image).

(a) PARAMETERS. Cells: EG_PHY_BRAM, EG_PHY_FIFO, EG_PHY_BRAM32K, EG_PHY_MULT18, EG_PHY_PLL (parameters from routed.json, which
    must equal synth.json per type / name / value: nextpnr changed or lost nothing) and the pad cells EG_PHY_PAD / IOB (born in
    nextpnr, so routed.json only; synth.json has no pad cell). Per cell, located by its BEL XnYm/NAME (decoded tile x/y, block
    prefix EMB<n> / EMB32K<n> / MULT18_<n> / PLL / IOL<n>), every parameter must have
      - a decoded PROPERTY(<block>.<NAME>,<VALUE>) of the same value, or
      - for the numeric PLL parameters, SELECTOR(PLL,<NAME>,<bit>) terms whose bit set is the value in the db encoding
        (PLL_SEL_OFFSET), or
      - an entry in NO_TERM (parameter without a bit, with its reason; a decoded term of another value still FAILs), or in
        VALUE_ALIAS (decoded spelling differs), or
      - a term of SHARED_BIT: two parameters set the same bit and the decode names one of them; neither term = FAIL.
    A parameter in none of them = FAIL (cell, parameter, value printed). Block RAM, 32K block RAM and multiplier are compared
    both ways: a decoded term the cell never asked for = FAIL too. Pads and PLLs one way only (the bitgen adds registers /
    tristate terms of its own: TO_DFFMODE, TSMUX INV).
(b) TIES, read from routed.json (which pins are tied is no term of a decode).
    A constant-0 tie = a cell input on a net driven by the GND_DRV cell (or a literal "0"). Counted per cell kind on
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
    PLL control inputs are driven on purpose (OPEN-1 rule) and not counted. Above 0 = FAIL.
(c) START CONTENT of the block RAMs (9K and 32K). The cell's INIT_xx / INITP_xx parameters of synth.json must equal the memory
    block the decoder dumped from fpga.bin (RUN_DIR/dump/bram/t0_id<N>.bin, written by prjeagle.bitfile from the blocks of the
    bitstream itself, not the generator's own bram/ dir). N = the decoded SELECTOR(<blk>,RID,..) of the cell's block (the
    WID selector must give the same number). Layout of a block (1152 bytes = 1024 words of 9 bits, word 0 first, MSB first;
    the layout of prjeagle bitgen.py, comment above init_contents, from TD oracles; the same for every DATA_WIDTH mode):
      9K cell:  one block id N, word k = {INITP bit k, INIT byte k}   (INIT = INIT_00 .. INIT_1F, INITP = INITP_00 .. INITP_03,
                each parameter a 256-bit string, INIT_00 the lowest bits)
      32K cell: blocks N .. N+3 (N a multiple of 4), word k of block j = INIT byte 1024 j + k, bit 8 = 0
    All 9 bits of every word are compared (the 8 content bits of a 32K word are the ones counted in the verdict line).
    A cell with no INIT_xx / INITP_xx parameter at all is NOT "content 0": the generator writes no block for it (prjeagle
    bitgen.py lines 366-367 "cells without INIT get none; presence, not value, decides" and 409 "if not (init or initp or has):
    continue", while the RID / WID selectors are still written, line 407) and the decoder dumps only the blocks present in the
    bitstream (prjeagle bitfile.py line 202, "for t, i, m in r["mem"]"). So such a cell is "content not defined": FAIL when a
    block of its id exists. An all-zero INIT with the parameters present = a zero block that must exist. A dumped block that
    no cell with INIT owns = FAIL. 0 cells compared (or no block dir given) = FAIL, never PASS.
    (The decoder's own netlist writer, toolchain/bitstream/eg4_verilog.py bram_init_params lines 51-52 and 60, reads a missing
    block file as 1024 zero words and writes no INIT parameter for all-zero content: in the decoded netlist "no INIT" and "zero
    INIT" look alike. This gate is stricter on purpose: it compares the presence of the block too.)
    (the verdict line prints cells, blocks and bits compared.)
Data on neither table is a finding: never widen the tables to hide a FAIL.
Usage: net_terms_check.py RUN_DIR [--bram DIR] | --synth S.json --routed R.json --decoded D.json --bram DIR | --selftest
(RUN_DIR alone reads the files of RUN_FILES in it.)
Last line NET_TERMS_CHECK PASS|FAIL (--selftest: NET_TERMS_CHECK SELFTEST PASS|FAIL)."""
import argparse
import collections
import copy
import json
import os
import random
import re
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
# what is read of a run directory
RUN_FILES = {"synth": "synth.json", "routed": "routed.json", "decoded": "tiles/decoded.json", "bram": "dump/bram"}
PAD_TYPES = ("EG_PHY_PAD", "IOB")
KIND = {"EG_PHY_BRAM": "BRAM", "EG_PHY_FIFO": "BRAM", "EG_PHY_BRAM32K": "BRAM32K", "EG_PHY_MULT18": "MULT", "EG_PHY_PLL": "PLL",
        "EG_PHY_PAD": "PAD", "IOB": "PAD"}
# decoded terms the cell never asked for are checked too
TWO_WAY = ("BRAM", "BRAM32K", "MULT")
BEL = re.compile(r"X(\d+)Y(\d+)/(\w+)$")
PROP = re.compile(r"PROPERTY\((\w+)\.(\w+),(\w+)\)$")
SELE = re.compile(r"SELECTOR\(PLL,(\w+),(\d+)\)$")
BLKID = re.compile(r"SELECTOR\((EMB(?:32K)?\d),(RID|WID),(\d+)\)$")
WORDS, BLOCK_BYTES = 1024, 1152                    # one memory block: 1024 words of 9 bits

# (cell kind, parameter pattern, value or None = any, reason). A parameter here has no PROPERTY term
# on purpose.
NO_TERM = [
    ("BRAM*", r"INITP?_[0-9A-F]+", None, "memory content: stored in memory blocks, not as a PROPERTY; compared with the dumped blocks by part (c)"),
    ("BRAM*", r"\w+MUX", "SIG", "SIG = the mux passes the pin: db default, no bit (s9: 57 EMB + 16 EMB32K cells carry it, decode has 0 terms)"),
    ("BRAM*", r"REGMODE_[AB]", "NOREG", "NOREG is the db default and may be left out of the decode"),
    ("PAD", "BALL", None, "ball = placement of the pad cell, the tile of the BEL itself; no config bit (pad_table_check.py checks the ball table)"),
    ("PLL", "FIN", None, "input frequency in MHz: timing information of nextpnr, no bit"),
    ("PLL", "FEEDBK_PATH", None, "feedback source: the routed arc ARCVAL(FBCLK,..) carries it (pll_post.py rule 1), no PROPERTY"),
    ("PLL", "REFCLK_DIV", "1", "divider 1 = db default, leaves no bit; UNSURE, a value other than 1 has no entry and FAILs until the encoding is known"),
    ("PLL", "FBCLK_DIV", "1", "divider 1 = db default, leaves no bit; UNSURE (same as REFCLK_DIV)"),
    ("PLL", r"(STDBY|SYNC)_ENABLE", "DISABLE", "the bit means ENABLE (pll_matrix MC1_STDBY, MC1_ENABLE_SYNC); DISABLE = bit clear"),
    ("MULT", "SRMODE", "SYNC", "the bit means ASYNC (dsp MC1_ASYN); SYNC = bit clear"),
    ("PAD", "PULLMODE", "PULLUP", "in no db expression: NONE, PULLDOWN and KEEPER each set a bit (iol USR_PD, USR_PU_N), pull-up = both "
     "clear; pad_table_check.py checks that the bitgen asked for it"),
]
# one bit, several parameters: F_WEN_0 of a 9K block is set by READBACK OFF and by each of the modes
# DP8K, PDPW8K, FIFO8K, and the decode names one term for it. (kind, parameter, value) -> the terms
# that prove the bit. The bits cannot tell DP8K with READBACK OFF from SP8K with READBACK OFF.
SHARED_BIT = {
    ("BRAM", "MODE", "DP8K"): {("READBACK", "OFF")},
    ("BRAM", "READBACK", "OFF"): {("MODE", "DP8K"), ("MODE", "PDPW8K"), ("MODE", "FIFO8K")},
}
# decoded spelling differs from the cell parameter: (kind, parameter, cell value) -> decoded value
VALUE_ALIAS = {
    # s9: 15 pad cells MODE=BIDIR, decode IOL MODE,BI (16 terms, one more is a MODE=BI cell)
    ("PAD", "MODE", "BIDIR"): "BI",
}
# numeric PLL parameters: decode = SELECTOR(PLL,<NAME>,<bit>) with value + offset as bit set;
# observed on both s9 PLLs (pll_m_x0y71, pll_m_x0y0), not read from the bitgen: UNSURE until a third
# value disagrees. No entry = offset 0.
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
        # (x, y) -> "block.NAME" -> values
        self.props = collections.defaultdict(lambda: collections.defaultdict(set))
        # (x, y) -> NAME -> bits
        self.sel = collections.defaultdict(lambda: collections.defaultdict(set))
        # (x, y) of the iol quad tiles
        self.iol = set()
        # (x, y) -> (block, "RID"|"WID") -> bits
        self.ids = collections.defaultdict(lambda: collections.defaultdict(set))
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
                m = BLKID.match(t)
                if m:
                    self.ids[xy][(m.group(1), m.group(2))].add(int(m.group(3)))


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
            elif not got and any(v2 in props.get("%s.%s" % (b, k2), ()) for k2, v2 in SHARED_BIT.get((kind, k, v), ())):
                stat[(kind, "shared")] += 1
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
            out.append("FAIL %s %s: unused input %s[%d] tied to constant 0" % (kind, name, pin, i))
    return cnt


def init_int(v):
    """Value of an INIT_xx / INITP_xx parameter as the generator reads it (prjeagle bitgen.py, function param_int): a binary
    string MSB first (x / z = 0), else an integer."""
    if isinstance(v, int):
        return v
    v = v.strip()
    if re.fullmatch(r"[01xz]+", v):
        return int(v.replace("x", "0").replace("z", "0"), 2)
    return int(v, 0)


def pack_words(words):
    v = 0
    for w in words:
        v = v << 9 | (w & 0x1FF)
    return v.to_bytes(BLOCK_BYTES, "big")


def unpack_words(block):
    v = int.from_bytes(block, "big")
    return [(v >> 9 * (WORDS - 1 - k)) & 0x1FF for k in range(WORDS)]


def expected_blocks(par, k32):
    """{block offset j: 1152 bytes} the parameters ask for (layout: docstring part (c))."""
    n = 128 if k32 else 32
    init = sum(init_int(par.get("INIT_%02X" % i, 0)) << (256 * i) for i in range(n))
    if k32:
        by = init.to_bytes(4096, "little")
        return {j: pack_words(list(by[1024 * j:1024 * (j + 1)])) for j in range(4)}
    initp = sum(init_int(par.get("INITP_%02X" % i, 0)) << (256 * i) for i in range(4))
    by = init.to_bytes(1024, "little")
    return {0: pack_words([(initp >> k & 1) << 8 | by[k] for k in range(WORDS)])}


def load_blocks(path):
    """{id: 1152 bytes} of the type-0 (block RAM) files t0_id<N>.bin in a dump/bram dir."""
    out = {}
    for f in sorted(os.listdir(path)):
        m = re.fullmatch(r"t0_id(\d+)\.bin", f)
        if m:
            out[int(m.group(1))] = open(os.path.join(path, f), "rb").read()
    return out


def check_init(synth, routed, dec, blocks, out):
    """Part (c); returns Counter: cells, undefined, blocks, bits, badbits, and per-mode counts ("mode", label)."""
    st = collections.Counter()
    sc = {n: c for n, c in cells_of(synth)}
    owned = {}                                    # block id -> cell name
    seen = set()                                  # ids of cells with INIT
    if blocks is None:
        out.append("FAIL BRAMINIT: no decoded block files given (--bram DIR / RUN_DIR/dump/bram): nothing to compare with")
        blocks = {}
    for name, cell in sorted(cells_of(routed)):
        t = cell.get("type")
        if t not in ("EG_PHY_BRAM", "EG_PHY_BRAM32K"):
            continue
        k32 = t == "EG_PHY_BRAM32K"
        kind = "32K" if k32 else "9K"
        blk = block_of(cell, dec)
        if blk is None:
            continue                              # part (a) reports a cell without a decoded tile
        x, y, b = blk
        sy = sc.get(name)
        if sy is None:
            out.append("FAIL BRAMINIT %s %s: not in synth.json" % (kind, name))
            continue
        par = sy.get("parameters", {})
        ids = dec.ids.get((x, y), {})
        rid, wid = (sum(1 << i for i in ids.get((b, f), set())) if ids.get((b, f)) else None for f in ("RID", "WID"))
        if rid is None and "RID" in par:
            rid = init_int(par["RID"])
        if rid is None:
            out.append("FAIL BRAMINIT %s %s: no decoded SELECTOR(%s,RID,..), block id unknown" % (kind, name, b))
            continue
        if wid is not None and wid != rid:
            out.append("FAIL BRAMINIT %s %s: decoded RID %d != WID %d" % (kind, name, rid, wid))
            continue
        if k32 and rid % 4:
            out.append("FAIL BRAMINIT %s %s: decoded RID %d is not a multiple of 4" % (kind, name, rid))
            continue
        mine = list(range(rid, rid + (4 if k32 else 1)))
        for i in mine:
            if i in owned:
                out.append("FAIL BRAMINIT %s %s: block id %d is also the block of %s" % (kind, name, i, owned[i]))
            owned[i] = name
        if not any(k.startswith(("INIT_", "INITP_")) for k in par):
            # no INIT parameter: content not defined, the generator writes no block
            st["undefined"] += 1
            for i in mine:
                if i in blocks:
                    out.append("FAIL BRAMINIT %s %s: no INIT parameter (content not defined, no block expected) but block t0_id%03d exists" % (kind, name, i))
            continue
        try:
            want = expected_blocks(par, k32)
        except (OverflowError, ValueError) as e:
            out.append("FAIL BRAMINIT %s %s: INIT parameters unreadable (%s)" % (kind, name, e))
            continue
        seen.update(mine)
        have = [rid + j in blocks and len(blocks[rid + j]) == BLOCK_BYTES for j in want]
        # a cell counts as compared once every block of it was read
        if all(have):
            st["cells"] += 1
            st[("mode", "%s %s W=%s" % (kind, par.get("MODE", "-").strip(), par.get("DATA_WIDTH_A", "-").strip()))] += 1
        for j, exp in sorted(want.items()):
            got = blocks.get(rid + j)
            if got is None or len(got) != BLOCK_BYTES:
                out.append("FAIL BRAMINIT %s %s: %s" % (kind, name, ("decoded block t0_id%03d missing" % (rid + j)) if got is None
                                                      else "decoded block t0_id%03d has %d bytes" % (rid + j, len(got))))
                continue
            st["blocks"] += 1
            ew, gw = unpack_words(exp), unpack_words(got)
            # all 9 bits of a word; bit 8 of a 32K word must be 0
            mask = 0x1FF
            bad = [(k, ew[k], gw[k]) for k in range(WORDS) if (ew[k] ^ gw[k]) & mask]
            st["bits"] += WORDS * (8 if k32 else 9)
            st["badbits"] += sum(bin((e ^ g) & mask).count("1") for _, e, g in bad)
            if bad:
                k, e, g = bad[0]
                out.append("FAIL BRAMINIT %s %s block t0_id%03d: %d bits in %d words differ, first word %d: INIT asks 0x%03x, decoded 0x%03x"
                           % (kind, name, rid + j, sum(bin((e_ ^ g_) & mask).count("1") for _, e_, g_ in bad), len(bad), k, e, g))
    for i in sorted(set(blocks) - seen):
        out.append("FAIL BRAMINIT: decoded block t0_id%03d belongs to no block RAM cell with INIT parameters%s" % (
            i, (" (id of %s, which has none)" % owned[i]) if i in owned else ""))
    if st["cells"] == 0:
        out.append("FAIL BRAMINIT: 0 block RAM cells compared")
    return st


def check(synth, routed, decoded, blocks=None, quiet=False):
    out = []
    dec = Decoded(decoded)
    stat = check_params(synth, routed, dec, out)
    ties = check_ties(routed, out)
    ini = check_init(synth, routed, dec, blocks, out)
    if not quiet:
        for o in out[:60]:
            print(o)
        if len(out) > 60:
            print("... %d more FAIL lines" % (len(out) - 60))
        for kind in ("BRAM", "BRAM32K", "MULT", "PLL", "PAD"):
            print("%-8s cells %3d params %4d (same value decoded %4d, on NO_TERM table %4d, shared bit %3d)  unused inputs tied to 0: %d%s" % (
                kind, stat[(kind, "cells")], stat[(kind, "params")], stat[(kind, "matched")], stat[(kind, "listed")],
                stat[(kind, "shared")],
                ties[(kind, "tied")], ("  [info: operand bits a/b tied %d]" % ties[("MULT", "info")]) if kind == "MULT" else ""))
        print("BRAMINIT cells %d compared (%d 9K, %d 32K; %d without INIT = content not defined), blocks %d, content bits %d, differing %d" % (
            ini["cells"], sum(v for k, v in ini.items() if isinstance(k, tuple) and k[1].startswith("9K")),
            sum(v for k, v in ini.items() if isinstance(k, tuple) and k[1].startswith("32K")), ini["undefined"],
            ini["blocks"], ini["bits"], ini["badbits"]))
        print("BRAMINIT modes: " + "; ".join("%s x%d" % (k[1], v) for k, v in sorted(ini.items(), key=str) if isinstance(k, tuple)))
    print("NET_TERMS_CHECK %s" % ("FAIL" if out else "PASS"))
    return not out


# ---------------------------------------------------------------- selftest
def fixture():
    """Undamaged data. Block RAM / 32K part: the real slice of an image decode (preflash tiles/decoded.json: 8 emb_32k + 3 emb_slice tiles,
    REGMODE/OCE terms only) with one cell per decoded EMB<n> / EMB32K<n> block, in the yosys json shape of
    fpga/build/pnr/runs/s7pnr_s1/synth.json. Pad, PLL, multiplier, GND_DRV part: values recorded from
    a real run (decoded.json tiles iol4_b_x30y0 IOL0 and pll_m_x0y71, the MULT18_3 terms of 5/5 MULT18 blocks;
    routed.json cells dac_d9, u_clocks.pll3, u_core.gen.source.mul_source, $PACKER_GND_DRV, GND net 61754)."""
    G = 61754
    ref = json.load(open(os.path.join(HERE, "net_terms_ref/ni10_emb_slice.json")))
    cells, where = {}, {}
    for tname, tile in sorted(ref.items()):
        by_blk = collections.defaultdict(dict)
        for t in tile["terms"]:
            m = re.match(r"PROPERTY\((EMB(?:32K)?)(\d)\.(\w+),(\w+)\)$", t)
            by_blk[(m.group(1), m.group(2))][m.group(3)] = m.group(4)
        for (kind, n), par in sorted(by_blk.items()):
            where["%s_%s_%s" % (tname, kind, n)] = (tname, kind + n)
            cells["%s_%s_%s" % (tname, kind, n)] = {"hide_name": 0, "type": "EG_PHY_BRAM32K" if kind == "EMB32K" else "EG_PHY_BRAM",
                "parameters": {k: (v + " " if v in "01" else v) for k, v in par.items()},
                "attributes": {"NEXTPNR_BEL": "X%dY%d/%s%s" % (tile["x"], tile["y"], kind, n)}, "connections": {}}
    dec = copy.deepcopy(ref)
    # start content of the block RAMs: INIT_xx / INITP_xx parameters (random bits per cell, seeded
    # by the cell name; the first 9K cell all-zero INIT = a zero block, the last 9K cell no INIT
    # parameter at all), RID / WID selectors in its decoded tile, and the dumped blocks. Id rule of
    # prjeagle bitgen.py, function assign_init_blocks: the 9K cells from id 4 in cell-name order,
    # then the 32K cells on the next multiples of 4 (a cell without INIT still gets an id). The
    # layout is packed by the same expected_blocks() the check uses: the independent evidence is the
    # known-answer case of selftest() and the check on real decodes of build runs; the damage cases
    # of selftest() show that each class of difference is seen.
    blocks, rids = {}, {}
    order = sorted((c["type"] == "EG_PHY_BRAM32K", n) for n, c in cells.items() if c["type"] in ("EG_PHY_BRAM", "EG_PHY_BRAM32K"))
    nine = [n for k, n in order if not k]
    nxt = 4
    for k32, n in order:
        if k32:
            nxt = (nxt + 3) // 4 * 4
        par = cells[n]["parameters"]
        rnd = random.Random(n)
        if not k32 and n == nine[-1]:
            pass                                           # no INIT parameter: content not defined
        else:
            for i in range(128 if k32 else 36):
                nm = "INIT_%02X" % i if i < (128 if k32 else 32) else "INITP_%02X" % (i - 32)
                par[nm] = "%0256d" % int(bin(0 if (not k32 and n == nine[0]) else rnd.getrandbits(256))[2:])
        rids[n] = nxt
        tname, blk = where[n]
        dec[tname]["terms"] += ["SELECTOR(%s,%s,%d)" % (blk, f, b) for f in ("RID", "WID") for b in range(9) if nxt >> b & 1]
        if any(k.startswith(("INIT_", "INITP_")) for k in par):
            for j, data in expected_blocks(par, k32).items():
                blocks[nxt + j] = data
        nxt += 4 if k32 else 1
    # F_WEN_0 of a 9K block: a real decode names READBACK for a DP8K cell, MODE for a PDPW8K cell
    for n, mode, term in ((nine[1], "DP8K", "READBACK,OFF"), (nine[2], "PDPW8K", "MODE,PDPW8K")):
        cells[n]["parameters"].update(MODE=mode, READBACK="OFF")
        dec[where[n][0]]["terms"].append("PROPERTY(%s.%s)" % (where[n][1], term))
    # pad dac_d9 (X30Y0/PAD0): parameters of routed.json, terms of decoded iol4_b_x30y0 IOL0 (BALL
    # has no term)
    cells["dac_d9"] = {"type": "EG_PHY_PAD", "attributes": {"NEXTPNR_BEL": "X30Y0/PAD0"}, "connections": {"rst": [G], "do": [G, 49577], "I": []},
        "parameters": {"PULLMODE": "NONE", "SLEWRATE": "FAST", "DRIVE": "8", "IOTYPE": "LVCMOS33", "BALL": "B6", "OUTRSTMUX": "RST", "SRMODE": "ASYNC",
                       "TSMUX": "0 ", "DO_DFFMODE": "FF", "ODDRMODE": "DDRX1", "MODE": "OUT"}}
    dec["iol4_b_x30y0"] = {"type": "iol_quad_b", "x": 30, "y": 0, "terms": ["PROPERTY(IOL0.%s)" % s for s in (
        "DO_DFFMODE,FF", "DRIVE,8", "IOTYPE,LVCMOS33", "MODE,OUT", "ODDRMODE,DDRX1", "OUTRSTMUX,RST", "PULLMODE,NONE", "SLEWRATE,FAST", "SRMODE,ASYNC", "TSMUX,0")]}
    # pll3 (X0Y71): a subset of its parameters with the SELECTOR bits of pll_m_x0y71; FIN /
    # FEEDBK_PATH have no term
    cells["u_clocks.pll3"] = {"type": "EG_PHY_PLL", "attributes": {"NEXTPNR_BEL": "X0Y71/PLL"}, "connections": {"reset": [G]}, "parameters": {
        "CLKC0_CPHASE": "%032d" % int("110001"), "CLKC0_DIV": "%032d" % int("110010"), "CLKC0_ENABLE": "ENABLE", "CLKC2_FPHASE": "%032d" % int("10"),
        "ICP_CURRENT": "%032d" % int("1001"), "FIN": "10.000", "FEEDBK_PATH": "CLKC0_EXT", "REFCLK_DIV": "%032d" % 1}}
    dec["pll_m_x0y71"] = {"type": "pll_matrix", "x": 0, "y": 71, "terms": ["PROPERTY(PLL.CLKC0_ENABLE,ENABLE)"] + [
        "SELECTOR(PLL,%s,%d)" % (n, b) for n, bs in (("CLKC0_CPHASE", (0, 4, 5)), ("CLKC0_DIV", (0, 4, 5)), ("CLKC2_FPHASE", (0, 1, 2)), ("ICP_CURRENT", (3,))) for b in bs]}
    # multiplier mul_source (X16Y0/MULT18_3): its control pins are open, operand zero bits tied
    # (data)
    mp = {"CEAMUX": "1", "CEBMUX": "1", "CEPDMUX": "1", "INPUTREGA": "ENABLE", "INPUTREGB": "ENABLE", "MODE": "MULT18X18C", "OUTPUTREG": "ENABLE",
          "RSTANMUX": "1", "RSTBNMUX": "1", "RSTPDNMUX": "1", "SIGNEDAMUX": "0", "SIGNEDBMUX": "0", "SRMODE": "SYNC"}
    cells["u_core.gen.source.mul_source"] = {"type": "EG_PHY_MULT18", "attributes": {"NEXTPNR_BEL": "X16Y0/MULT18_3"},
        "parameters": {k: v + " " if v in "01" else v for k, v in mp.items()}, "connections": {"a": [49708, 49710, G, G], "b": [56495, G]}}
    dec["mult_x16y0"] = {"type": "mult", "x": 16, "y": 0, "terms": ["PROPERTY(MULT18_3.%s,%s)" % kv for kv in mp.items() if kv[0] != "SRMODE"]}
    cells["$PACKER_GND_DRV"] = {"type": "GND_DRV", "attributes": {}, "parameters": {}, "connections": {"GND": [G]}}
    routed = {"modules": {"top": {"cells": cells}}}
    synth = {"modules": {"top": {"cells": {k: v for k, v in cells.items() if v["type"] not in PAD_TYPES and v["type"] != "GND_DRV"}}}}
    return synth, routed, dec, blocks, rids


def run_dir_cases():
    """The gate as chip/pnr.sh calls it, on a run directory whose bitgen list has every term: [(label, passed, wanted)]."""
    synth, routed, bits, blocks, _ = fixture()
    listed = copy.deepcopy(bits)
    listed["mult_x16y0"]["terms"].append("PROPERTY(MULT18_3.SRMODE,SYNC)")
    for tile in listed.values():
        tile["terms"] += [t.replace("READBACK,OFF", "MODE,DP8K").replace("MODE,PDPW8K", "READBACK,OFF") for t in tile["terms"]
                          if t.endswith((".READBACK,OFF)", ".MODE,PDPW8K)"))]
    lost = "PROPERTY(IOL0.SLEWRATE,FAST)"
    res = []
    for label, term, want in (("run directory, every term in the bits", None, True),
                              ("damage: run directory, %s in the bitgen list and not in the bits" % lost, lost, False)):
        dec = copy.deepcopy(bits)
        if term:
            dec["iol4_b_x30y0"]["terms"].remove(term)
        with tempfile.TemporaryDirectory(prefix="net_terms_") as run:
            for d in ("tiles", "dump/bram"):
                os.makedirs(os.path.join(run, d))
            for f, data in (("synth.json", synth), ("routed.json", routed), ("decoded.json", listed), ("tiles/decoded.json", dec)):
                with open(os.path.join(run, f), "w") as fh:
                    json.dump(data, fh)
            for i, block in blocks.items():
                with open(os.path.join(run, "dump/bram", "t0_id%03d.bin" % i), "wb") as fh:
                    fh.write(block)
            print("--- selftest: %s (expect %s)" % (label, "PASS" if want else "FAIL"))
            res.append((label, check(*load(run), quiet=True), want))
    return res


def bitless_cases():
    """Entries of NO_TERM and SHARED_BIT that a real decode needs, each with the damage it must not hide:
    [(label, change of (cells of synth, cells of routed, decode), wanted)]."""
    mult, pad = "u_core.gen.source.mul_source", "dac_d9"

    def pullup(term):
        def change(sy, ro, de):
            ro[pad]["parameters"]["PULLMODE"] = "PULLUP"
            if not term:
                de["iol4_b_x30y0"]["terms"].remove("PROPERTY(IOL0.PULLMODE,NONE)")
        return change

    def shared(find, new):
        def change(sy, ro, de):
            tile = next(t for t in de.values() if any(find in x for x in t["terms"]))
            i = next(i for i, x in enumerate(tile["terms"]) if find in x)
            old = tile["terms"].pop(i)
            if new:
                tile["terms"].append(old.replace(find, new))
        return change

    return [
        ("pad PULLMODE=PULLUP, no pull term in the bits", pullup(False), True),
        ("damage: pad PULLMODE=PULLUP, the bits say NONE", pullup(True), False),
        ("damage: multiplier SRMODE=SYNC, the bits say ASYNC",
         lambda sy, ro, de: de["mult_x16y0"]["terms"].append("PROPERTY(MULT18_3.SRMODE,ASYNC)"), False),
        ("damage: multiplier asks SRMODE=ASYNC, no term in the bits",
         lambda sy, ro, de: [c[mult]["parameters"].update(SRMODE="ASYNC") for c in (sy, ro)], False),
        ("damage: block RAM DP8K + READBACK=OFF, the bit of both lost", shared("READBACK,OFF", None), False),
        ("damage: block RAM DP8K, the bits say PDPW8K", shared("READBACK,OFF", "MODE,PDPW8K"), False),
        ("damage: block RAM PDPW8K, only READBACK=OFF in the bits", shared("MODE,PDPW8K", "READBACK,OFF"), False),
    ]


def selftest():
    synth, routed, dec, blocks, rids = fixture()
    res = []

    def case(label, data, want):
        print("--- selftest: %s (expect %s)" % (label, "PASS" if want else "FAIL"))
        got = check(*data, quiet=True)
        res.append(got == want)
        if got != want:
            print("SELFTEST case wrong: %s" % label)

    def mut(fn):
        d = (copy.deepcopy(synth), copy.deepcopy(routed), copy.deepcopy(dec), copy.deepcopy(blocks))
        fn(*d)
        return d

    def cell(netlist, pred):
        return next(c for c in netlist["modules"]["top"]["cells"].values() if pred(c))

    case("undamaged: block RAM slice + pad + PLL + multiplier + GND_DRV + start content", (synth, routed, dec, blocks), True)
    for label, got, want in run_dir_cases():
        res.append(got == want)
        if got != want:
            print("SELFTEST case wrong: %s" % label)
    for label, change, want in bitless_cases():
        case(label, mut(lambda sy, ro, de, bl, change=change: change(*(x["modules"]["top"]["cells"] for x in (sy, ro)), de)), want)
    for pat, label in (("REGMODE_B,OUTREG", "one REGMODE_B=OUTREG term removed"), ("OCEBMUX,1", "one OCEBMUX=1 term removed")):
        def rm(sy, ro, de, bl, pat=pat):
            t = next((t, tile) for tile in de.values() for t in tile["terms"] if t.endswith(pat + ")"))
            t[1]["terms"].remove(t[0])
        case("damage: decoded " + label, mut(rm), False)

    def lost_oce(sy, ro, de, bl):
        for s in (sy, ro):
            del cell(s, lambda c: c["type"] == "EG_PHY_BRAM32K" and c["parameters"].get("REGMODE_B") == "OUTREG")["parameters"]["OCEBMUX"]
    case("damage: synth cell lost its OCEBMUX (decoded term unexplained)", mut(lost_oce), False)

    def more_outreg(sy, ro, de, bl):
        for s in (sy, ro):
            cell(s, lambda c: c["type"] == "EG_PHY_BRAM32K")["parameters"]["REGMODE_A"] = "OUTREG"
    case("damage: synth asks one more REGMODE_A=OUTREG (decoded lacks the term)", mut(more_outreg), False)

    # new (a) cases
    case("damage: pad SLEWRATE=FAST term lost in the decode", mut(lambda sy, ro, de, bl: de["iol4_b_x30y0"]["terms"].remove("PROPERTY(IOL0.SLEWRATE,FAST)")), False)
    case("damage: PLL CLKC0_DIV selector bit 5 lost in the decode", mut(lambda sy, ro, de, bl: de["pll_m_x0y71"]["terms"].remove("SELECTOR(PLL,CLKC0_DIV,5)")), False)

    def unknown_param(sy, ro, de, bl):
        for s in (sy, ro):
            s["modules"]["top"]["cells"]["u_core.gen.source.mul_source"]["parameters"]["SOMENEWMODE"] = "ON"
    case("damage: multiplier parameter SOMENEWMODE on neither decode nor table", mut(unknown_param), False)

    def mult_val(sy, ro, de, bl):
        for s in (sy, ro):
            s["modules"]["top"]["cells"]["u_core.gen.source.mul_source"]["parameters"]["SIGNEDAMUX"] = "1 "
    case("damage: multiplier SIGNEDAMUX=1 in the cell, decode says 0", mut(mult_val), False)

    # (b) cases
    case("damage: unused multiplier pin cea tied to 0 (CEAMUX=1)", mut(lambda sy, ro, de, bl: ro["modules"]["top"]["cells"]["u_core.gen.source.mul_source"]["connections"].update(cea=[61754])), False)
    case("damage: block RAM address bit tied to 0", mut(lambda sy, ro, de, bl: cell(ro, lambda c: c["type"] == "EG_PHY_BRAM")["connections"].update(addra=[61754, 5, 6])), False)

    def pad_tie(sy, ro, de, bl):
        ro["modules"]["top"]["cells"]["dac_d9"]["parameters"].pop("OUTRSTMUX")
        de["iol4_b_x30y0"]["terms"].remove("PROPERTY(IOL0.OUTRSTMUX,RST)")
    case("damage: pad without reset use keeps rst tied to 0", mut(pad_tie), False)
    # (c) start content of the block RAMs
    c9 = [n for n in sorted(rids) if synth["modules"]["top"]["cells"][n]["type"] == "EG_PHY_BRAM"]
    c32 = [n for n in sorted(rids) if synth["modules"]["top"]["cells"][n]["type"] == "EG_PHY_BRAM32K"]
    zero9, undef9, mid9 = c9[0], c9[-1], c9[1]
    pr = lambda sy, n: sy["modules"]["top"]["cells"][n]["parameters"]

    def flip(block, word, bit):
        w = unpack_words(block)
        w[word] ^= 1 << bit
        return pack_words(w)

    # known answer worked by hand from the layout comment of prjeagle bitgen.py (not computed by
    # expected_blocks): INIT_00 bit 0 = byte 0 bit 0 = word 0 bit 0 (word 0 = 0b000000001); INITP_00
    # bit 1 = word 1 bit 8 (0b100000000); INIT_1F bit 255 = byte 1023 bit 7 = word 1023 bit 7
    # (0b010000000). Words packed 9 bits each, word 0 first: 000000001 100000000 ... = bytes 00 C0
    # 00 ...; the last 16 bits are 7 zero bits of word 1022 + word 1023 = 0000000 010000000 = bytes
    # 00 80.
    kn = expected_blocks({"INIT_00": "1", "INITP_00": "10", "INIT_1F": "1" + "0" * 255}, False)[0]
    ew = unpack_words(kn)
    kn_ok = (len(kn) == BLOCK_BYTES and kn[:3] == bytes([0x00, 0xC0, 0x00]) and kn[-2:] == bytes([0x00, 0x80])
             and sum(1 for w in ew if w) == 3 and (ew[0], ew[1], ew[1023]) == (0x001, 0x100, 0x080))
    print("--- selftest: known answer of the block layout (expect PASS)")
    res.append(bool(kn_ok))
    if not kn_ok:
        print("SELFTEST case wrong: block layout known answer: head %s tail %s words %s" % (kn[:3].hex(), kn[-3:].hex(), [hex(ew[0]), hex(ew[1]), hex(ew[1023])]))

    def flip_init(sy, ro, de, bl):
        bl[rids[mid9]] = flip(bl[rids[mid9]], 300, 3)
    case("damage: one INIT bit flipped in the decoded block (9K, word 300 bit 3)", mut(flip_init), False)

    def flip_initp(sy, ro, de, bl):
        bl[rids[mid9]] = flip(bl[rids[mid9]], 700, 8)
    case("damage: one INITP bit flipped in the decoded block (9K, word 700 bit 8)", mut(flip_initp), False)

    def flip_initp_param(sy, ro, de, bl):
        for s_ in (sy, ro):
            v = pr(s_, mid9)["INITP_02"]
            pr(s_, mid9)["INITP_02"] = v[:-9] + ("1" if v[-9] == "0" else "0") + v[-8:]
    case("damage: one INITP bit flipped in the netlist (INITP_02 bit 8, decoded block unchanged)", mut(flip_initp_param), False)

    def flip_32k(sy, ro, de, bl):
        bl[rids[c32[0]] + 2] = flip(bl[rids[c32[0]] + 2], 17, 5)
    case("damage: one bit flipped in the 3rd block of a 32K cell", mut(flip_32k), False)

    def swap_blocks(sy, ro, de, bl):
        a, b = rids[c9[1]], rids[c9[2]]
        assert bl[a] != bl[b]
        bl[a], bl[b] = bl[b], bl[a]
    case("damage: two 9K cells swapped (their decoded blocks exchanged)", mut(swap_blocks), False)

    def swap_init(sy, ro, de, bl):
        for s_ in (sy, ro):
            a, b = pr(s_, c9[1]), pr(s_, c9[2])
            for k in [k for k in a if k.startswith("INIT")]:
                a[k], b[k] = b[k], a[k]
    case("damage: two 9K cells swapped (their INIT parameters exchanged in the netlist)", mut(swap_init), False)

    def swap_32k(sy, ro, de, bl):
        a, b = rids[c32[0]], rids[c32[1]]
        for j in range(4):
            bl[a + j], bl[b + j] = bl[b + j], bl[a + j]
    case("damage: two 32K cells swapped (their four decoded blocks each exchanged)", mut(swap_32k), False)

    def zero_missing(sy, ro, de, bl):
        del bl[rids[zero9]]
    case("damage: all-zero INIT cell, its zero block missing in the bitstream", mut(zero_missing), False)

    def undef_block(sy, ro, de, bl):
        bl[rids[undef9]] = bytes(BLOCK_BYTES)
    case("damage: cell without any INIT parameter, but a block exists at its id", mut(undef_block), False)

    def extra_block(sy, ro, de, bl):
        bl[max(bl) + 4] = bytes(BLOCK_BYTES)
    case("damage: a dumped block that no cell owns", mut(extra_block), False)

    def rid_wid(sy, ro, de, bl):
        t = next(t for tile in de.values() for t in tile["terms"] if t.startswith("SELECTOR(") and ",WID," in t)
        for tile in de.values():
            if t in tile["terms"]:
                tile["terms"].remove(t)
    case("damage: one WID selector bit lost (RID != WID)", mut(rid_wid), False)
    case("damage: no block directory given (0 cells compared)", (synth, routed, dec, None), False)
    case("damage: empty block directory", (synth, routed, dec, {}), False)

    def no_bram(sy, ro, de, bl):
        for s_ in (sy, ro):
            cs = s_["modules"]["top"]["cells"]
            for n in [n for n, c in cs.items() if c["type"] in ("EG_PHY_BRAM", "EG_PHY_BRAM32K")]:
                del cs[n]
        bl.clear()
    d = mut(no_bram)
    out = []
    check_init(d[0], d[1], Decoded(d[2]), d[3], out)
    case("damage: netlist without block RAM cells (0 cells compared, no other finding)", d, False)
    print("    0 cells compared reported alone: %s" % (out == ["FAIL BRAMINIT: 0 block RAM cells compared"]))
    res.append(out == ["FAIL BRAMINIT: 0 block RAM cells compared"])
    ok = all(res)
    print("NET_TERMS_CHECK SELFTEST %s (%d cases)" % ("PASS" if ok else "FAIL", len(res)))
    return ok


def load(run=None, **given):
    """(synth, routed, decoded, blocks): each file as given, else the one of RUN_FILES in the run directory."""
    path = {k: given.get(k) or (os.path.join(run, f) if run else None) for k, f in RUN_FILES.items()}
    blocks = load_blocks(path["bram"]) if path["bram"] and os.path.isdir(path["bram"]) else None
    return (*(json.load(open(path[k])) for k in ("synth", "routed", "decoded")), blocks)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("run", nargs="?")
    ap.add_argument("--synth")
    ap.add_argument("--routed")
    ap.add_argument("--decoded")
    ap.add_argument("--bram", help="dir of the decoded memory blocks t0_id<N>.bin (default RUN_DIR/dump/bram)")
    ap.add_argument("--selftest", action="store_true")
    a = ap.parse_args()
    if a.selftest:
        sys.exit(0 if selftest() else 1)
    if not (a.run or (a.synth and a.routed and a.decoded)):
        ap.error("RUN_DIR or --synth/--routed/--decoded")
    ok = check(*load(a.run, synth=a.synth, routed=a.routed, decoded=a.decoded, bram=a.bram))
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
