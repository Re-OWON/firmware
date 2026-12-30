# Test design for the pads of a board with an LVDS converter, no product: one LVDS clock input, two LVDS outputs with an
# output DDR register, one 2.5 V output. build.sh builds it and compares its pads with a reference image. It has the
# parts of BOARD that the flow scripts read.
import os
from types import SimpleNamespace

from ..hds307s import clock_params   # flow_build.sh asks for the PLL inputs; the design has no PLL
from . import pins

BOARD = SimpleNamespace(
    top="lvds_pads",
    pins=pins,
    pins_csv=os.path.join(os.path.dirname(os.path.abspath(__file__)), "pins.csv"),
    clock_params=clock_params)
