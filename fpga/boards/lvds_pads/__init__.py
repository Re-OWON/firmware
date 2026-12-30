# Test design for the pads of a board with an LVDS converter, no product: the two PLLs
# of the board, the 16 LVDS lanes of the board with 1:4 input registers, two LVDS outputs
# with output DDR register, two slow 3.3 V outputs. build.sh builds it and compares its pads with a
# reference image. It has the parts of BOARD that the flow scripts read.
import os
from types import SimpleNamespace

from ..hds2102_ls import BOARD as HDS2102
from . import clock_params, pins, pll_reference

BOARD = SimpleNamespace(
    top="lvds_pads",
    pins=pins,
    pins_csv=os.path.join(os.path.dirname(os.path.abspath(__file__)), "pins.csv"),
    clock_params=clock_params,
    pll_reference=pll_reference,
    pad_reference=HDS2102.pad_reference)
