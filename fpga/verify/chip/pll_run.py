#!/usr/bin/env python3
"""The loaded files of one place-and-route run and the questions that chip/pll_post.py (the rules)
and chip/pll_ref_cmp.py (the optional comparison) ask about them. A module, no script (cwd =
hds307s/). Reads, all below the run directory: tiles/decoded.json + tiles/tiles.txt + nl/*.json (the
decoded bitstream), routed.json, synth.json; and the chip database meta file. Writes nothing."""
import json
import os
import re
import sys
from dataclasses import dataclass

sys.path.insert(0, "toolchain")
import prjeagle_env  # noqa: E402
sys.path.insert(0, prjeagle_env.check())      # the pinned prjeagle (refuses at another commit)
from prjeagle import netlist as NL  # noqa: E402
from prjeagle.chipfacts import SITE_K  # noqa: E402

# PLL site as in the tile names ("x40y71") -> name of its decoded cell ("pll2")
PLL_AT = {bel.split("/")[0].lower(): "pll%d" % k for bel, k in SITE_K.items()}
PADS = ("IOB_IN", "IOB", "EG_PHY_PAD")
# user control inputs of a PLL; an open pin reads as 1
CTL_NAMES = ["daddr_%d" % i for i in range(6)] + ["di_%d" % i for i in range(8)] + \
    ["psclksel_%d" % i for i in range(3)] + \
    ["dclk", "dcs", "dwe", "stdby", "psclk", "psdown", "psstep", "reset"]
# the pad-T7 arm: PLL3 takes REFCLK_10 from pad T7 (gclkiot_4, io tile x20y71 site 1) behind an
# explicit global buffer. It is the one use of REFCLK_10 that was measured to lock, and only at this
# site
ARM_PLL, ARM_SITE, ARM_FUNC, ARM_PAD = "u_clocks.pll3", "x40y71", "gclkiot_4", (20, 71, 1)


class Void(Exception):
    """A rule cannot judge: a file is missing or belongs to another image."""


class Report:
    """The printed lines of a run and the number of failures among them."""

    def __init__(self):
        self.failures = 0

    def line(self, text):
        print(text, flush=True)

    def fail(self, text):
        self.failures += 1
        self.line(text)


@dataclass
class Pll:
    """A PLL cell of the routed design at its placed site."""
    name: str
    bel: str
    site: str           # "x40y71"
    ptype: str          # name of the decoded cell there, "pll2"
    cell: dict          # the routed cell
    terms: set          # of its pll_m tile
    pll_terms: set      # of its pll_pll tile

    @property
    def tile(self):
        return "pll_m_" + self.site

    @property
    def xy(self):
        return tuple(int(v) for v in re.match(r"x(\d+)y(\d+)$", self.site).groups())

    @property
    def refclk(self):
        return self.cell["connections"].get("refclk", [])


def top_module(path):
    return [m for m in json.load(open(path))["modules"].values()
            if m.get("attributes", {}).get("top")][0]


def pib_neighbour(site):
    """the second pib tile that carries pins of the PLL at `site`"""
    x, y = re.match(r"x(\d+)(y\d+)$", site).groups()
    return "x%d%s" % (int(x) + (1 if x == "0" else -1), y)


def pll_tiles(site):
    """the tiles whose decode mismatches count as unexplained bits of the PLL at `site`"""
    return site, pib_neighbour(site), "pll_m_" + site


def tile_mismatches(path):
    """tiles.txt of the bitstream decoder -> {tile: number of bits that no term explains}"""
    return {ln.split()[1]: int(ln.rsplit("mismatches=", 1)[1]) for ln in open(path)
            if ln.startswith(".tile ")}


def clk0_sources(dec, xy):
    """sources of the CLK0 arcs in the routing tile at xy of a decode"""
    at = "x%dy%d" % xy
    return [m.group(1) for t, v in dec.items() if v.get("type") in NL.ROUTING_TYPES
            and t.endswith("_" + at) or t == at
            for a in v["terms"] for m in [re.match(r"ARCVAL\(CLK0,(\w+)\)$", a)] if m]


def pin_forms(nets, cells, cell):
    """input pin -> driver form (open / const x / own <pin> / pll / osc / pad / fabric) of the
    decoded PLL `cell`"""
    def form(drivers):
        if not drivers:
            return "open"
        who, pin = drivers[0]
        if who == "const":
            return "const %s" % pin
        if who == cell:
            return "own %s" % pin
        if who.startswith("pad_"):
            return "pad"
        return {"PLL": "pll", "OSC": "osc"}.get(cells.get(who, {}).get("type"), "fabric")
    return {p: form(v["drivers"]) for v in nets.values() for c, p in v["sinks"] if c == cell}


class Run:
    """The files of one run, read once and never changed afterwards."""

    def __init__(self, path, meta):
        self.dir = path
        for name, what in (("nl/cells.json", "decoded netlist"),
                           ("synth.json", "the global buffers before packing"),
                           ("tiles/tiles.txt", "decode mismatch counts")):
            if not os.path.isfile(self.path(name)):
                raise Void("%s missing (%s)" % (self.path(name), what))
        self.dec = json.load(open(self.path("tiles/decoded.json")))
        # PAD cells carry clock_pad, their clock function
        self.nl = json.load(open(self.path("nl/cells.json")))
        self.nets = json.load(open(self.path("nl/nets.json")))
        self.mismatches = tile_mismatches(self.path("tiles/tiles.txt"))
        self.cells = top_module(self.path("routed.json"))["cells"]
        # still has the global buffers that packing merges
        self.synth = top_module(self.path("synth.json"))
        # IOB BEL -> io tile + site: a BEL X<x>Y<y>/IOB<k> is a pib location and an index, not the
        # place of the decoded pad
        self.iob = json.load(open(meta))["iob"]
        self.driver = {}                                           # bit -> driving cell
        # bit -> number of cell inputs on it
        self.users = {}
        for c in self.cells.values():
            for port, bits in c["connections"].items():
                for b in bits:
                    if c.get("port_directions", {}).get(port) == "output":
                        self.driver[b] = c
                    else:
                        self.users[b] = self.users.get(b, 0) + 1
        # name -> Pll; name -> BEL that is no PLL site
        self.plls, self.unplaced = {}, {}
        for name, c in self.cells.items():
            if c["type"] == "EG_PHY_PLL":
                bel = c.get("attributes", {}).get("NEXTPNR_BEL")
                if bel not in SITE_K:
                    self.unplaced[name] = bel
                    continue
                site = bel.split("/")[0].lower()
                self.plls[name] = Pll(name, bel, site, PLL_AT[site], c, *(
                    set(self.dec.get(t + site, {}).get("terms", []))
                    for t in ("pll_m_", "pll_pll_")))

    def path(self, name):
        return os.path.join(self.dir, name)

    def drives(self, bits):
        return self.driver.get(bits[0]) if bits else None

    def ref_class(self, bits):
        """kind of cell that drives a reference net: pad, pll, osc or fabric (packing removes the
        global buffers)"""
        kind = (self.drives(bits) or {}).get("type")
        return "pad" if kind in PADS else {"EG_PHY_PLL": "pll", "EG_PHY_OSC": "osc"}.get(kind,
            "fabric")

    def ref_pad(self, bits):
        """(x, y, site) of the io tile of the pad that drives a net, None for another driver"""
        c = self.drives(bits)
        if self.ref_class(bits) != "pad":
            return None
        io = self.iob.get(c.get("attributes", {}).get("NEXTPNR_BEL", ""))
        m = re.search(r"_x(\d+)y(\d+)$", io["td_tile"]) if io else None
        return (int(m.group(1)), int(m.group(2)), io["site"]) if m else None

    def pad_func(self, bits):
        """decoded clock function of the pad that drives a net, "" if none"""
        loc = self.ref_pad(bits)
        return next((d.get("clock_pad", "") for d in self.nl.values()
                     if d["type"] == "PAD" and (d["x"], d["y"], d["site"]) == loc), "")

    def own_gpll_loads(self, pll):
        """the reference is a gpll pad of this very PLL that has fabric loads too"""
        return (self.pad_func(pll.refclk).startswith("gpll%s_clkin" % pll.ptype[3])
                and self.users.get(pll.refclk[0], 0) > 1)

    def clk0(self, pll):
        return clk0_sources(self.dec, pll.xy)

    def gclk_pad_ref(self, pll):
        """the reference is a gclkio pad that also drives an explicit global buffer in the
        synthesized netlist"""
        if not re.match(r"gclkio[lrtb]_\d$", self.pad_func(pll.refclk)):
            return False
        ref = self.synth["cells"].get(pll.name, {}).get("connections", {}).get("refclk", [])[:1]
        # refclk may be the input or the output net of that buffer
        return bool(ref) and any(g["type"] == "EG_PHY_GCLK"
                                 and ref in (g["connections"].get("clki", [])[:1],
                                                                        g["connections"].get("clko",
                                                                            [])[:1])
                                 for g in self.synth["cells"].values())

    def intent(self, name, pin):
        """synthesized value of the decoded pin (psclksel_0 -> psclksel[0]) of cell `name`: 0 / 1 /
        z / signal / absent"""
        m = re.match(r"(\w+?)_(\d)$", pin)
        base, i = (m.group(1), int(m.group(2))) if m else (pin, 0)
        bits = self.synth["cells"].get(name, {}).get("connections", {}).get(base) or []
        b = bits[i] if i < len(bits) else None
        return b if b in ("0", "1", "z") else "signal" if b is not None else "absent"

    def on_t7_arm(self, pll):
        """the term, the cell and the site of the pad-T7 arm (whether the pad is right is a rule of
        pll_post.py)"""
        return (pll.name == ARM_PLL and pll.site == ARM_SITE
                and "ARCVAL(REFCLK,REFCLK_10)" in pll.terms)
