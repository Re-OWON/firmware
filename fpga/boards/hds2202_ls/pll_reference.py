# Reference image of the PLLs of the HDS2202 board and the declared differences to it (types and
# rules: fpga/boards/pll_reference_rows.py). The unused outputs, C1 of PLL3 and C3 / C4 of PLL0, are
# set as in the image, so no OffOutput row is left.
from ..hds2102_ls import pll_reference as base
from ..lvds_pads_2202.pll_reference import PLL_REFERENCE as _PADS
from ..pll_reference_rows import PllReference, Setting

# The phase interpolator has one power bit each for the fine phase fields 1 / 5, 2 / 6 and 3 /
# 7. The five outputs share them, so the decoder names every output for such a bit. Field =
# (fine phase + 5) mod 8: the pixel clock at fine phase 2 has field 7, the image has only phases
# 0 and 4, fields 5 and 1
_PHASE_POWER = Setting(
    tuple("+PROPERTY(PLL.CLKC%d_FPHASE,0000000000000%s)" % (output, field)
          for output in range(5) for field in ("011", "111")), (239,),
    "power of the fine phase fields 3 / 7 on, for the pixel clock at fine phase 2")
_IMAGE = _PADS.plls["u_clocks.pll0"].image
PLL_REFERENCE = PllReference(
    image=_IMAGE.path, sha256=_IMAGE.sha256,
    plls={"u_clocks.pll3": base.PLL3._replace(settings=(base.PIXEL_PHASE, _PHASE_POWER)),
          "u_clocks.pll0": base.PLL0._replace(off=())})
