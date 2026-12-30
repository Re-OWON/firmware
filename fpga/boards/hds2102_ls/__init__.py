# The board of the models with an LVDS converter link (docs/developer/50-lvds-board.md): its
# constants, one module per subject, as the object BOARD (fpga/boards/__init__.py). What it shares
# with the board HDS307S is read from there. No image of it has run on an instrument.
import os
from types import SimpleNamespace

from ..hds307s import lcd_timing         # the same display
from ..pll_reference_rows import ImageFile
from . import board_pins, clock_params, converter_pads, crossings, pins, pll_reference

BOARD = SimpleNamespace(
    top="hds2102_ls_fpga",                   # top module of the chip
    code=1,                                  # board code, read in row image_kind [15:8] (regmap_v3.py)
    has_link=True,                           # the ADC sends over a serial link (scope/link.py)
    pins=pins,                               # chip ports with their direction and pad settings
    pins_csv=os.path.join(os.path.dirname(os.path.abspath(__file__)), "pins.csv"),   # ball -> pad, net
    board_pins=board_pins,                   # which pin carries which signal
    converter_pads=converter_pads,           # pad sites of the ADC and DAC interface
    clock_params=clock_params,               # oscillator, PLL parameters, clock buffers
    pll_reference=pll_reference,             # reference image of the PLLs, declared differences
    pad_reference=ImageFile(                 # configuration bits of the same image: every pad is compared with them
        path=os.path.dirname(pll_reference.PLL_REFERENCE.image) + "/dump/frames.bin",
        sha256="32a44a74ea2c325a6dc5f4abb73cd79d175025b56229a8230aaade23fb48910e"),
    crossings=crossings,                     # what each clock crossing has to show after routing
    lcd_timing=lcd_timing)                   # LCD scan
