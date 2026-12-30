# The board HDS307S: its constants, one module per subject, as the object BOARD (fpga/boards/__init__.py).
import os
from types import SimpleNamespace

from . import board_pins, clock_params, converter_pads, crossings, lcd_timing, pins, pll_reference

BOARD = SimpleNamespace(
    top="hds307s_fpga",                      # top module of the chip
    code=0,                                  # board code, read in row image_kind [15:8] (regmap_v3.py)
    has_link=False,                          # no serial link to the ADC: parallel samples (scope/link.py)
    pins=pins,                               # chip ports with their direction and pad settings
    pins_csv=os.path.join(os.path.dirname(os.path.abspath(__file__)), "pins.csv"),   # ball -> pad, net
    board_pins=board_pins,                   # which pin carries which signal
    converter_pads=converter_pads,           # pad sites of the ADC and DAC interface
    clock_params=clock_params,               # oscillator, PLL parameters, clock buffers
    pll_reference=pll_reference,             # reference image of the PLLs, declared differences
    pad_reference=None,                      # no original image that image_pads.sh compares the pads with
    crossings=crossings,                     # what each clock crossing has to show after routing
    lcd_timing=lcd_timing)                   # LCD scan
