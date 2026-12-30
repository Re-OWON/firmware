# The board HDS307S: its constants, one module per subject, as the object BOARD (fpga/boards/__init__.py).
import os
from types import SimpleNamespace

from . import board_pins, clock_params, converter_pads, lcd_timing, pins

BOARD = SimpleNamespace(
    pins=pins,                               # chip ports with their direction and pad settings
    pins_csv=os.path.join(os.path.dirname(os.path.abspath(__file__)), "pins.csv"),   # ball -> pad, net
    board_pins=board_pins,                   # which pin carries which signal
    converter_pads=converter_pads,           # pad sites of the ADC and DAC interface
    clock_params=clock_params,               # oscillator, PLL parameters, clock buffers
    lcd_timing=lcd_timing)                   # LCD scan
