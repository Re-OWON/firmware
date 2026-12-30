# Reference images of the PLLs of the test design with the clocks of the HDS2202 board. PLL3 is that of
# lvds_pads with its image; PLL0 is compared with an image of its own, whose outputs 3 and 4 are off too.
from ..lvds_pads import pll_reference as pads
from ..pll_reference_rows import ImageFile

_PLL0 = pads.PLL_REFERENCE.plls["u_clocks.pll0"]._replace(
    off=(),
    image=ImageFile(
        path="toolchain/ext/hds_re/1A8279E0/fpga.bin",
        sha256="502512eb56da4d2bf50ee40a035bfe39d9a555fd0aaa9e3d6ff49a037509f2c2"))
PLL_REFERENCE = pads.PLL_REFERENCE._replace(plls={**pads.PLL_REFERENCE.plls, "u_clocks.pll0": _PLL0})
