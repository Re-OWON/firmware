"""Cases of the selftest of net_terms_check.py for settings whose bits are absent, shared with another
setting or a coded PLL field. Each case changes the made-up netlists and decode of its fixture()."""
import re


def bitless_cases():
    """Entries of NO_TERM and SHARED_BIT that a real decode needs, each with the damage it must not
    hide: [(label, change of (cells of synth, cells of routed, decode), wanted)]."""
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

    def pad_as(par, *terms):
        def change(sy, ro, de):
            ro[pad]["parameters"].update(par)
            tile = de["iol4_b_x30y0"]
            tile["terms"] = [t for t in tile["terms"] if not re.search(r"\.(%s)," % "|".join(par), t)] + ["PROPERTY(IOL0.%s)" % t for t in terms]
        return change

    def pll(par, *bits):
        def change(sy, ro, de):
            for cells in (sy, ro):
                cells["u_clocks.pll3"]["parameters"].update(par)
            de["pll_m_x0y71"]["terms"] += ["SELECTOR(PLL,%s)" % b for b in bits]
        return change

    div2, phase4 = dict(REFCLK_DIV="2", FBCLK_DIV="2"), dict(CLKC1_FPHASE="4")
    slow, lvds = dict(IOTYPE="LVCMOS33", DRIVE="4", SLEWRATE="SLOW"), dict(IOTYPE="LVDS33", PULLMODE="NONE")
    return [
        ("LVDS pad PULLMODE=NONE, no pull term in the bits", pad_as(lvds, "IOTYPE,LVDS25", "IOTYPE,LVDS33"), True),
        ("damage: LVDS pad PULLMODE=NONE, a pull bit is set", pad_as(lvds, "IOTYPE,LVDS25", "IOTYPE,LVDS33", "PULLMODE,PULLDOWN"), False),
        ("damage: single-ended pad PULLMODE=NONE, no pull term in the bits", shared("PULLMODE,NONE", None), False),
        ("PLL output DISABLE, its bit is clear",
         lambda sy, ro, de: [c["u_clocks.pll3"]["parameters"].update(CLKC1_ENABLE="DISABLE") for c in (sy, ro)], True),
        ("damage: PLL output DISABLE, the bits enable it",
         lambda sy, ro, de: [c["u_clocks.pll3"]["parameters"].update(CLKC1_ENABLE="DISABLE") for c in (sy, ro)]
         + [de["pll_m_x0y71"]["terms"].append("PROPERTY(PLL.CLKC1_ENABLE,ENABLE)")], False),
        ("PLL input dividers 2", pll(div2, "REFCLK_DIV,0", "FBCLK_DIV,0"), True),
        ("damage: PLL input dividers 2, the bits of the reference say 1", pll(div2, "FBCLK_DIV,0"), False),
        ("damage: PLL input divider 1, the bits say 2", pll({}, "REFCLK_DIV,0"), False),
        ("PLL fine phase 4", pll(phase4, "CLKC1_FPHASE,0"), True),
        ("damage: PLL fine phase 4, the bits say 3", pll(phase4), False),
        ("pad LVCMOS33 4 mA SLOW, the bits print LVCMOS25 4 mA", pad_as(slow, "IOTYPE,LVCMOS25", "DRIVE,4"), True),
        ("damage: pad LVCMOS33 4 mA SLOW, a slew bit is set", pad_as(slow, "IOTYPE,LVCMOS25", "DRIVE,4", "SLEWRATE,MED"), False),
        ("damage: pad LVCMOS33 8 mA SLOW, the bits print LVCMOS25 4 mA", pad_as(dict(slow, DRIVE="8"), "IOTYPE,LVCMOS25", "DRIVE,4"), False),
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
