# The board of the HDS2202 models (docs/developer/51-lvds-board-2202.md): that of the HDS2102 with
# twice the rate on the converter link and no clock output to the ADC. Its constants as the object
# BOARD (fpga/boards/__init__.py); what is the same is read from ../hds2102_ls. No image of it has
# run on an instrument.
import os
from types import SimpleNamespace

from ..hds2102_ls import BOARD as HDS2102
from . import clock_params, converter_pads, crossings, pins, pll_reference

BOARD = SimpleNamespace(**{
    **vars(HDS2102),
    "top": "hds2202_ls_fpga", "code": 2,
    "pins": pins, "pins_csv": os.path.join(os.path.dirname(os.path.abspath(__file__)), "pins.csv"),
    "converter_pads": converter_pads, "clock_params": clock_params, "pll_reference": pll_reference,
    "crossings": crossings})
