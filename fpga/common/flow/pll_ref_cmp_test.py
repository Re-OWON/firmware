#!/usr/bin/env python3
"""Host test of the comparison of each PLL with its reference designs (pll_ref_cmp.py, as a step of
pll_post.py) on the made-up runs of pll_post_fakes.py. Last line PLL_REF_CMP_TEST PASS|FAIL, exit
code 0 = PASS."""
import hashlib
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from pll_post_fakes import (  # noqa: E402
    OWN_FILE, case, cell, edit, edit_cells, finish, off_terms, pll_terms, raw_record, remove, replace,
    reset_from, tile_terms, together, without, write)
import pll_ref_cmp  # noqa: E402
from boards.pll_reference_rows import ImageFile, Setting  # noqa: E402  (path: pll_ref_cmp)

STOCK_DIR, HOME_DIR = "oracles/stock_factory/", "oracles/g4p_T7_x40y0/"
STOCK_PLL0 = "PLL FAIL u_clocks.pll0 on X0Y0/PLL vs stock pll0 x0y0: "
ORACLE = "PLL FAIL u_clocks.pll3 on X40Y0/PLL: tile/pins differ from TD oracle g4p_T7_x40y0: "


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


def raw_bits(cell, bits, side=""):
    """a damage: another raw record of a PLL, of a reference design with side = its directory"""
    return lambda run: write("%s/%sdump/bram/t1_id00%s.bin" % (run, side, cell[3]),
                             raw_record(bits))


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


if __name__ == "__main__":
    finish("PLL_REF_CMP_TEST", (declared_pin, declared_term, image_of_one_pll, void_pin_compare,
                                declared_pin_ground, ground_ties, bits_below_terms,
                                oracle_differs, factory_differs, derived_declaration,
                                reference_unusable))
