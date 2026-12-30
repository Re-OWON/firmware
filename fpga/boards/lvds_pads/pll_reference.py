# Reference image of the PLLs of the test design: the table of the board with the LVDS converter link
# and the one pin that the test design ties because it has no register for it.
from ..hds2102_ls import pll_reference as board
from ..pll_reference_rows import PinForm

_PLL0 = board.PLL0._replace(pins={
    **board.PLL0.pins, "reset": PinForm("const gnd", "fabric", "the test design has no reset register")})
PLL_REFERENCE = board.PLL_REFERENCE._replace(plls={**board.PLL_REFERENCE.plls, "u_clocks.pll0": _PLL0})
