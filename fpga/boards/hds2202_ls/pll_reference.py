# Reference image of the PLLs of the HDS2202 board and the declared differences to it (types and
# rules: fpga/boards/pll_reference_rows.py). The unused outputs, C1 of PLL3 and C3 / C4 of PLL0, are
# set as in the image, so no OffOutput row is left.
from ..hds2102_ls import pll_reference as base
from ..lvds_pads_2202.pll_reference import PLL_REFERENCE as _PADS
from ..pll_reference_rows import PllReference

_IMAGE = _PADS.plls["u_clocks.pll0"].image
PLL_REFERENCE = PllReference(
    image=_IMAGE.path, sha256=_IMAGE.sha256,
    plls={"u_clocks.pll3": base.PLL3._replace(settings=(base.PIXEL_PHASE,)),
          "u_clocks.pll0": base.PLL0._replace(off=())})
