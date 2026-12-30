# Reference image of the PLLs of the board and the declared differences to it (types and rules:
# fpga/boards/pll_reference_rows.py). The image runs on the scope.
from ..pll_reference_rows import OffOutput, PadInput, PllReference, ReferencePll

PLL3 = ReferencePll(
    site="x40y0",
    pad_input=PadInput(
        design="g4p_T7",
        terms={"-ARCVAL(REFCLK,REFCLK_11)":
               "stock REFCLK_11 from GCLK1; ours pad T7 PIO2PLL (locks on silicon)"},
        site_terms={"x0y71": {
            "+ARCVAL(REFCLK,PIO2PLL_4)": "pad T7 pad-direct at X0Y71 (TD g4p_T7_x0y71)"}},
        buffered_design="g1g_T7",
        buffered_terms={
            "-ARCVAL(REFCLK,REFCLK_11)":
                "stock REFCLK_11 from GCLK1; ours REFCLK_10 (pad-T7 arm, read on silicon, TD g1g_T7)",
            "+ARCVAL(REFCLK,REFCLK_10)":
                "pad-T7 arm (read on silicon): gclkio pad T7 behind an explicit GCLK (TD g1g_T7)"}),
    compare_design=True,
    off=(OffOutput(1, ("CPHASE,1", "DIV,0", "DIV,1"), (52, 61, 62, 212)),))

# the reset is fabric on both sides
PLL0 = ReferencePll(
    site="x0y0",
    off=(OffOutput(2, ("CPHASE,1", "CPHASE,2", "DIV,0", "DIV,1", "DIV,2"), (69, 70, 78, 79, 80, 183)),
         OffOutput(3, ("CPHASE,1", "CPHASE,2", "DIV,0", "DIV,1", "DIV,2"), (87, 88, 96, 97, 98, 213))))

PLL_REFERENCE = PllReference(
    image="toolchain/ext/stock307/fpga.bin",
    sha256="e62e776b2fd539d228096aa97e0b4a1f9ff804344947cf9879cb2eaa5af8ed2b",
    plls={"u_clocks.pll3": PLL3, "u_clocks.pll0": PLL0})
