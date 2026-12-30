#!/usr/bin/env python3
"""Optional comparison of the PLLs of a run with reference designs; the per-seed PLL check calls it
after its rules (a module). Reads toolchain/ext/simtest/<oracle>_<site>/t.bin (designs built with
the vendor tool, TD) and the reference image that the board names (fpga/boards/<board>/
pll_reference.py), neither published. A file that is absent: its comparison is skipped and named in
the one line "comparison not run: <files>"; that is no failure. A file that is there must be the
right one, decode, and match: a difference is declared by the board or fails the seed. Writes the
decoded references to RUN_DIR/oracles/<name>/ (kept by md5)."""
import hashlib
import json
import os
import re
import sys
from dataclasses import dataclass

sys.path.insert(0, "toolchain/bitstream")
sys.path.insert(0, "fpga")
import eg4_decode  # noqa: E402
from boards import BOARD  # noqa: E402  (stdlib only)
from pll_run import CTL_NAMES, PLL_AT, Void, clk0_sources  # noqa: E402
from pll_run import pib_neighbour, pin_forms, pll_tiles, tile_mismatches  # noqa: E402

# the reference image and the declared differences of the board
REFERENCE = BOARD.pll_reference.PLL_REFERENCE
# raw record bits of the reference select. Which of them a pad sets depends on the placed site
RAW_REF_FIELD = {235, 236, 244, 245}


@dataclass
class Ref:
    """A decoded reference design and the PLL in it that is compared."""
    label: str
    dir: str
    site: str
    dec: dict
    nl: dict
    nets: dict
    mismatches: dict

    def terms(self, prefix="pll_m_"):
        return set(self.dec.get(prefix + self.site, {}).get("terms", []))

    def raw(self):
        return raw_record(self.dir, self.site)

    def forms(self):
        return pin_forms(self.nets, self.nl, PLL_AT[self.site])


def short(name):
    """u_clocks.pll3 -> pll3"""
    return name.split(".")[1]


def raw_record(path, site):
    """raw configuration record of the PLL at a site: 288 bits as text, None if missing or short"""
    name = "%s/dump/bram/t1_id%03d.bin" % (path, int(PLL_AT[site][3:]))
    data = open(name, "rb").read()[:36] if os.path.exists(name) else b""
    return "".join(format(x, "08b") for x in data) if len(data) == 36 else None


def differing(a, b):
    return [i for i, (x, y) in enumerate(zip(a, b)) if x != y]


class Refs:
    """The reference designs of a run: decoded when first asked for; the absent files are
    collected."""

    def __init__(self, run):
        self.run, self.absent = run, set()

    def oracle(self, name, site):
        return self.load("%s_%s" % (name, site), "toolchain/ext/simtest/%s_%s/t.bin" % (name, site),
                         "TD", site)

    def stock(self, table):
        """the reference image of one ReferencePll row"""
        image, sha256 = table.image or (REFERENCE.image, REFERENCE.sha256)
        if os.path.exists(image):
            sha = hashlib.sha256(open(image, "rb").read()).hexdigest()
            if sha != sha256:
                raise Void("factory stock %s sha256 %s != %s" % (image, sha[:16], sha256[:16]))
        name = "stock_" + sha256[:8] if table.image else "stock_factory"
        return self.load(name, image, "stock", table.site)

    def load(self, name, src, label, site):
        """the decoded reference, None if its file is absent"""
        if not os.path.exists(src):
            self.absent.add(src)
            return None
        path, md5 = self.run.path("oracles/" + name), hashlib.md5(open(src,
            "rb").read()).hexdigest()
        # a rebuilt reference must not reuse the decode of the file before
        mark = path + "/src.md5"
        if not os.path.exists(path + "/nl/cells.json") or not os.path.exists(
            mark) or open(mark).read() != md5:
            os.makedirs(path, exist_ok=True)
            open(mark, "w").write("")
            with open(path + "/decode.log", "w") as log:
                if eg4_decode.decode(src, path, log=log):
                    raise Void("reference %s not decodable (%s/decode.log)" % (src, path))
            open(mark, "w").write(md5)
        files = (json.load(open(path + f))
                 for f in ("/tiles/decoded.json", "/nl/cells.json", "/nl/nets.json"))
        return Ref(label, path, site, *files, tile_mismatches(path + "/tiles/tiles.txt"))


def pib_ground(dec, tile):
    return sorted(a[7:].split(",")[0] for a in dec.get(tile, {}).get("terms", [])
                  if a.startswith("ARCVAL(") and a.endswith(",GND)"))


def undeclared_ground(side, design, site, tile, pins, bad):
    """pib letters tied to GND on one side without those of declared pins; a declared pin's letter
    is tied exactly where that side's form of the pin is const gnd, else it goes to `bad`"""
    dec, cells, forms = design
    ground, explained = pib_ground(dec, tile), set()
    for p in sorted(pins):
        places = cells.get(PLL_AT[site], {}).get("pins", {}).get(p)
        if not places or len(places[0]) != 3:
            print("PIB NOTE %s %s: declared pin %s has no pib letter (cells entry %s): "
                  "not checked" % (side, tile, p, places))
        elif "x%dy%d" % tuple(places[0][:2]) == tile:
            letter, tied = places[0][2].upper(), forms.get(p, "open") == "const gnd"
            if (letter in ground) != tied:
                bad.append("pib %s %s %s GND %s but declared pin %s form %s" % (side, tile, letter,
                    letter in ground, p, forms.get(p, "open")))
            if tied:
                explained.add(letter)
    return [a for a in ground if a not in explained]


def bit_faults(run, pll, ref, raw_bits=None, pins=()):
    """differences below the terms: the raw record (exactly `raw_bits`, or without them any if and
    only if the terms differ), the GND ties of both pib tiles (their letters mean the same pins only
    on the same x side), unexplained reference bits"""
    bad, ours, theirs = [], raw_record(run.dir, pll.site), ref.raw()
    if ours is None or theirs is None:
        bad.append("raw PLL record missing (ours %s, %s %s)" % (ours is not None, ref.label,
            theirs is not None))
    elif raw_bits is not None:
        if differing(ours, theirs) != raw_bits:
            bad.append("raw PLL record differing bits %s != declared %s" % (differing(ours, theirs),
                raw_bits))
    elif (ours != theirs) != (pll.terms != ref.terms()):
        bad.append("raw PLL record %d bits differ, terms %s: unexplained" % (
            len(differing(ours, theirs)), "equal" if pll.terms == ref.terms() else "differ"))
    if pll.site.split("y")[0] == ref.site.split("y")[0]:
        us = (run.dec, run.nl, pin_forms(run.nets, run.nl, pll.ptype))
        them = (ref.dec, ref.nl, ref.forms())
        for a, b in ((pll.site, ref.site), (pib_neighbour(pll.site), pib_neighbour(ref.site))):
            g, h = (undeclared_ground("ours", us, pll.site, a, pins, bad),
                    undeclared_ground(ref.label, them, ref.site, b, pins, bad))
            if g != h:
                bad.append("pib %s GND %s vs %s %s GND %s" % (a, ",".join(g) or "-", ref.label, b,
                    ",".join(h) or "-"))
    # our own tiles: pll_bits_explained of the caller. The decoder leaves out a tile without a set
    # bit in both files; a tile it decoded and did not list has no count of its unexplained bits
    bad += ["%s tile %s is decoded, not in tiles.txt" % (ref.label, t)
            for t in pll_tiles(ref.site) if t in ref.dec and t not in ref.mismatches]
    return bad + ["%s tile %s %d decode mismatches (bits unexplained)" % (ref.label, t,
        ref.mismatches[t])
                  for t in pll_tiles(ref.site) if ref.mismatches.get(t, 0)]


def oracle_pins(run, pll, ref, report):
    """our and the vendor tool's form of every input pin of the PLL, and the faults of the
    comparison"""
    ours, theirs = pin_forms(run.nets, run.nl, pll.ptype), ref.forms()
    bad = []
    # the phase shift inputs: the reference design drives them from pads, ours from fabric
    for forms in (ours, theirs):
        for p in forms:
            if re.match(r"ps(step|down|clksel_\d)$", p) and forms[p] in ("pad", "fabric"):
                forms[p] = "signal"
    if "reset" not in ours or "reset" not in theirs:       # two empty decodes would compare equal
        bad.append("pin compare void: reset pin ours %s TD %s (%d / %d pins)" % (
            ours.get("reset", "absent"), theirs.get("reset", "absent"), len(ours), len(theirs)))
    pins = sorted(set(ours) | set(theirs))
    for p in pins:
        # with VCO feedback fbclk is unused; the reference design drives it only as a side route of
        # its psclk
        if p.startswith("fbclk") and ours.get(p, "open") == "open" and \
                theirs.get(p) == theirs.get("psclk") and \
                "PROPERTY(PLL.FEEDBK_PATH,VCO_PHASE_0)" in pll.terms and \
                theirs.get(p, "").startswith("own "):
            ours[p] = theirs[p] = theirs[p] + " (TD psclk side route; ours open, TD g5_fb_vco)"
        if p in CTL_NAMES and theirs.get(p, "open") == "open" and run.intent(pll.name, p) != "1":
            report.fail("PNR VOID: TD oracle %s pin %s open (oracle RTL must tie it)" % (
                os.path.basename(ref.dir), p))
    bad += ["%s ours %s TD %s" % (p, ours.get(p, "none"), theirs.get(p, "none")) for p in pins
            if ours.get(p) != theirs.get(p)]
    return pins, ours, bad


def compare_oracle(run, report, refs, pll):
    """a PLL against the vendor tool's design of the same reference pad at the placed site: reference
    arcs, pll_pll terms, clock entry, pins, bits (the other PLL parameters of that design differ)"""
    arm = run.on_t7_arm(pll)
    table = REFERENCE.plls[pll.name].pad_input
    ref = refs.oracle(table.buffered_design if arm else table.design, pll.site)
    if ref is None:
        return
    name = os.path.basename(ref.dir)
    ours, theirs = ({a for a in terms if a.startswith("ARCVAL(REFCLK")}
                    for terms in (pll.terms, ref.terms()))
    bad = sorted("-" + a for a in theirs - ours) + sorted("+" + a for a in ours - theirs)
    # our reference pad = the reference design's pad of that clock function
    if arm:
        func = run.pad_func(pll.refclk)
        pads = [(d["x"], d["y"], d["site"]) for d in ref.nl.values() if func
                and d.get("clock_pad") == func]
        if pads != [run.ref_pad(pll.refclk)]:
            bad.append("ref pad ours %s %s TD %s" % (func or "none", run.ref_pad(pll.refclk), pads))
    tile, theirs_p = "pll_pll_" + pll.site, ref.terms("pll_pll_")
    bad += sorted("-%s:%s" % (tile, a) for a in theirs_p - pll.pll_terms) + sorted("+%s:%s" % (tile,
        a) for a in pll.pll_terms - theirs_p)
    # clock entry by class: the number of the global net is a free choice of the router
    entry, ref_entry = (",".join(sorted(re.sub(r"\d+$", "n", a) for a in clk0_sources(dec, pll.xy)))
                        or "none" for dec in (run.dec, ref.dec))
    if entry != ref_entry:
        bad.append("CLK0<- ours %s TD %s" % (entry, ref_entry))
    pins, forms, pin_faults = oracle_pins(run, pll, ref, report)
    bad += pin_faults + bit_faults(run, pll, ref)
    if bad:
        report.fail("PLL FAIL %s on %s: tile/pins differ from TD oracle %s: %s" % (pll.name,
            pll.bel, name, " ".join(bad)[:400]))
    else:
        report.line("TILE ok %s on %s: REFCLK arcs %d + %s %d terms, CLK0<- %s, "
                    "%d input pins (%s) = TD oracle %s" % (
            pll.name, pll.bel, len(ours), tile, len(pll.pll_terms), entry, len(pins),
            " ".join("%s=%s" % (p, forms.get(p)) for p in pins if forms.get(p) != "open"), name))


def pad_input_declared(run, report, refs, pll, stock):
    """(declared terms, raw bits) of the reference select against the reference image at the placed
    site, None if a design of the vendor tool is absent"""
    table = REFERENCE.plls[pll.name].pad_input
    if table is None:
        return {}, []
    name, home_site, buffered = table.design, stock.site, run.on_t7_arm(pll)
    placed, home = refs.oracle(name, pll.site), refs.oracle(name, home_site)
    arm = refs.oracle(table.buffered_design, pll.site) if buffered else None
    if placed is None or home is None or (buffered and arm is None):
        return None
    records = {"ours": raw_record(run.dir, pll.site), "stock": stock.raw()}
    records.update((os.path.basename(r.dir), r.raw()) for r in (placed, home, arm) if r)
    if None in records.values():
        raise Void("%s raw records missing: %s" % (short(pll.name), ", ".join(
            k for k, v in records.items() if v is None)))
    bits = differing(placed.raw(), home.raw())
    if not set(bits) <= RAW_REF_FIELD:
        raise Void("%s derived raw bits %s outside the reference-select field %s "
                   "(%s_%s vs %s_%s not one build)" % (
            short(pll.name), bits, sorted(RAW_REF_FIELD), name, pll.site, name, home_site))
    unbacked = [i for i in bits if placed.raw()[i] == stock.raw()[i]]
    if unbacked:
        report.fail("PLL FAIL %s on %s: declared raw bits %s not TD-backed (%s_%s == stock "
                    "there)" % (pll.name, pll.bel, unbacked, name, pll.site))
    # bits from the reference image to the direct pad, then from there to the buffered one
    if arm:
        return dict(table.buffered_terms), sorted(set(bits) ^ set(differing(arm.raw(), placed.raw())))
    # the vendor tool may take the input of the reference image at the placed site too
    declared = {term: why for term, why in table.terms.items() if term[1:] not in placed.terms()}
    for term, why in table.site_terms.get(pll.site, {}).items():
        if term[1:] in placed.terms():
            declared[term] = why
        else:
            report.fail("PLL FAIL %s on %s: declared %s not in TD %s_%s" % (pll.name, pll.bel,
                term, name, pll.site))
    return declared, bits


def off_outputs(name):
    """(declared terms, raw bits) of the outputs that the reference design runs and ours leaves off"""
    declared, bits = {}, []
    for k, fields, raw in REFERENCE.plls[name].off:
        assert BOARD.clock_params.PLL_NETS[short(name)][k] is None, \
            "%s output %d is in use" % (name, k)
        for a in ["-PROPERTY(PLL.CLKC%d_ENABLE,ENABLE)" % k,
                  "-WIRE(PLL_CLKC%d)" % k] + ["-SELECTOR(PLL,CLKC%d_%s)" % (k, f) for f in fields]:
            declared[a] = "output %d is off, no load" % k
        bits += raw
    return declared, bits


def settings(name):
    """(declared terms, raw bits) of the settings that have another value on purpose"""
    rows = REFERENCE.plls[name].settings
    return {a: row.reason for row in rows for a in row.terms}, [i for row in rows for i in row.bits]


def stock_pins(run, pll, stock, pins):
    """faults of the pin forms against the factory image; an absent pin is open"""
    ours, theirs, bad = pin_forms(run.nets, run.nl, pll.ptype), stock.forms(), []
    if "reset" not in ours or "reset" not in theirs:
        bad.append("pin compare void: reset ours %s stock %s" % (ours.get("reset", "absent"),
            theirs.get("reset", "absent")))
    for p in sorted(set(ours) | set(theirs) | set(pins)):
        o, r = ours.get(p, "open"), theirs.get(p, "open")
        if p not in pins:
            if o != r:
                bad.append("pin %s ours %s stock %s" % (p, ours.get(p, "none"),
                                                        theirs.get(p, "none")))
        elif o == r:
            bad.append("declared pin %s stale: ours and stock both %s" % (p, o))
        elif (o, r) != tuple(pins[p][:2]):
            bad.append("declared pin %s drift: ours %s stock %s, declared %s / %s" % (p, o, r,
                pins[p][0], pins[p][1]))
    return bad


def compare_stock(run, report, refs, pll):
    """a PLL against the same one of the factory image: every term, raw bit, GND tie and pin form,
    but for the declared ones"""
    table = REFERENCE.plls[pll.name]
    stock = refs.stock(table)
    known = pad_input_declared(run, report, refs, pll, stock) if stock else None
    if known is None:
        return
    declared, raw_bits = {}, set()
    for terms, bits in (known, off_outputs(pll.name), settings(pll.name)):
        declared.update(terms)
        raw_bits |= set(bits)
    raw_bits, pins = sorted(raw_bits), table.pins
    diff = sorted("-" + a for a in stock.terms() - pll.terms) + sorted("+" + a
        for a in pll.terms - stock.terms())
    bad = [a for a in diff if a not in declared]
    bad += ["declared %s not present" % a for a in declared if a not in diff]
    bad += bit_faults(run, pll, stock, raw_bits, pins) + stock_pins(run, pll, stock, pins)
    place = "%s %s" % (PLL_AT[stock.site], stock.site)
    if bad:
        report.fail("PLL FAIL %s on %s vs stock %s: %s" % (pll.name, pll.bel, place,
                                                           " ".join(bad)[:600]))
        return
    same_side = pll.site.split("y")[0] == stock.site.split("y")[0]
    report.line("STOCK ok %s on %s = factory stock %s (pll_m terms, raw record bits %s, %s, pins) "
                "except declared: %s" % (
        pll.name, pll.bel, place, raw_bits, "pib GND" if same_side
        else "pib GND n/a (other x side)",
        "; ".join(["%s (%s)" % row for row in declared.items()] + [
            "pin:%s (ours %s, stock %s: %s)" % (p, *form) for p, form in pins.items()]) or "none"))


def compare(run, report):
    """every comparison whose reference files are there; the absent files on one line"""
    refs = Refs(run)
    # a missing PLL fails in the rule plls_placed
    designs = [name for name, table in REFERENCE.plls.items() if table.compare_design]
    for name in designs:
        if name in run.plls:
            compare_oracle(run, report, refs, run.plls[name])
    for name in REFERENCE.plls:
        if name in run.plls:
            compare_stock(run, report, refs, run.plls[name])
    for name in sorted(set(run.plls) - set(designs)):
        report.line("TILE none %s: no TD oracle entry" % name)
    if refs.absent:
        report.line("comparison not run: %s" % ", ".join(sorted(refs.absent)))
