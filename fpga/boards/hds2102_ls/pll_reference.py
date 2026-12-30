# Reference image of the PLLs of the board and the declared differences to it (types and rules:
# fpga/boards/pll_reference_rows.py; decisions and settings: docs/developer/50-lvds-board.md). PLL3
# has the site and the reference pad of the board HDS307S, so its input is declared there.
from ..hds307s import pll_reference as base
from ..pll_reference_rows import OffOutput, PadInput, PinForm, PllReference, ReferencePll, Setting

_LOAD_REG = PinForm("open", "const gnd", "left open, as on the board HDS307S, whose PLLs lock so")
_NO_STEP = PinForm("const gnd", "open", "tied to 0: no phase stepper on this board")

PLL3 = base.PLL3._replace(
    off=(),
    settings=(
        Setting(("-SELECTOR(PLL,CLKC1_FPHASE,1)",), (166,),
                "decision 5: fine phase 0, the reference has 2"),
        Setting(("-SELECTOR(PLL,CLKC2_CPHASE,0)", "-SELECTOR(PLL,CLKC2_CPHASE,2)",
                 "-SELECTOR(PLL,CLKC2_CPHASE,5)", "+SELECTOR(PLL,CLKC2_CPHASE,1)",
                 "+SELECTOR(PLL,CLKC2_CPHASE,4)", "+SELECTOR(PLL,CLKC2_FPHASE,1)",
                 "+SELECTOR(PLL,CLKC2_FPHASE,2)"), (66, 67, 69, 70, 71, 163, 179),
                "decision 6: phase 18 / 2, the reference has 37 / 4")),
    pins={"load_reg": _LOAD_REG})

PLL0 = ReferencePll(
    site="x0y0",
    pad_input=PadInput(
        design="g4p_K3",
        terms={"-ARCVAL(REFCLK,REFCLK_11)": "the reference has PLL0 at X0Y0, where K3 enters as REFCLK_11"},
        site_terms={"x40y0": {
            "+ARCVAL(REFCLK,PIO2PLL_1)": "pad K3 pad-direct at X40Y0 (TD g4p_K3_x40y0)"}}),
    off=(OffOutput(1, ("CPHASE,1", "CPHASE,2", "DIV,0", "DIV,1", "DIV,2"), (51, 52, 60, 61, 62, 212)),
         OffOutput(4, ("CPHASE,1", "CPHASE,2", "CPHASE,3", "DIV,0", "DIV,1", "DIV,2", "DIV,3"),
                   (104, 105, 106, 113, 114, 115, 116, 203))),
    pins={"load_reg": _LOAD_REG, **dict.fromkeys(
        ("psclk", "psclksel_0", "psclksel_1", "psclksel_2", "psdown", "psstep"), _NO_STEP)})

PLL_REFERENCE = PllReference(
    image="toolchain/ext/hds_re/6B9C037A/fpga.bin",
    sha256="2810bec7e914a6803f49f284af121f1ee0a6378e91a6598974edcdbd251f87d2",
    plls={"u_clocks.pll3": PLL3, "u_clocks.pll0": PLL0})
