# Which package pin carries which signal of the LCD, the board and the bus
# (docs/reverse-engineering/09-fpga-pinout.md), and the bus rows that are answered at the pads.
# Constants only; used by fpga/scope/pads.py (the oscilloscope) and fpga/restore/chip.py (the
# restore image). The direction of every pin is in fpga/common/pins.py.
from . import rows_base
from .flash_map import RELOAD_SLOTS

# LCD: RGB565 one palette bit per pin (pin names: docs/reverse-engineering/09-fpga-pinout.md), then
# the sync pins
LCD_RGB = (3, 4, 8, 7, 14,               # B0..B4 = rgb bits 0..4
           15, 17, 16, 0, 19, 2,         # G0..G5 = rgb bits 5..10
           1, 6, 10, 5, 9)               # R0..R4 = rgb bits 11..15
LCD_HSYNC, LCD_VSYNC, LCD_DE, LCD_F8 = 12, 11, 13, 18  # lcd_18 = the LCD-on pin

# board pins (docs/reverse-engineering/09-fpga-pinout.md): Board / GenPins field -> pins, bit 0
# first
BOARD_PINS = {
    ("board", "coupling"): ("out45", "out31"), ("board", "atten"): ("out40", "out32"),
    ("board", "bw_limit"): ("out43", "out33"),
    ("board", "gain"): ("out42", "out41", "out44", "out37", "out36", "out34"),
    ("board", "aux_sw"): ("out18", "out19"), ("board", "ofs_pwm"): ("out46", "out47"),
    ("board", "backlight"): ("out20",), ("board", "buzzer"): ("out16",),
    ("gen_pins", "band_pwm"): ("out28", "out29"), ("gen_pins", "gen_off"): ("out30",),
    ("board", "adc_mux"): ("out38", "out39"), ("board", "toggle_1k"): ("out35",),
    ("board", "display_bus"): ("out0", "out2", "out26"),  # display setup bus, row 0xFC
}

# EXMC strobe-path rows (rows_base.py, answered beside the pads, not by the facade): 0xBE
# image ID read + multiboot write (docs/developer/18-fpga-multiboot.md), 0x49 fpga_ready, 0x4A
# pll_lock_lost; values in MCU bit order
_STROBE = {row.name: (row.addr, *row.strobe) for row in rows_base.ROWS if row.strobe}
# interface v3 (docs/developer/46-register-map.md, "Base ABI"): bits 13 and 14 of the image ID
# differ, so a missing pad swap shows in the read; the multiboot key (0xB007 at the pads) goes
# through the same bit 13/14 swap
REG_ID, IMAGE_ID, MBOOT_KEY = _STROBE["image_id"]
# bit 0 = both PLLs locked and the core released
REG_READY, _, _ = _STROBE["fpga_ready"]
# bit 0 = a lock was lost since the release from reset, 1..4 = clock state
REG_LOCK_LOST, _, _ = _STROBE["pll_lock_lost"]
assert set(_STROBE) == {"image_id", "fpga_ready", "pll_lock_lost"} and MBOOT_KEY == RELOAD_SLOTS["A"][0]
# identity rows that the core answers in the oscilloscope and the pads in the restore image
_ADDRESS = {row.name: row.addr for row in rows_base.ROWS}
REG_MAP_REV, REG_BUILD = _ADDRESS["map_rev"], _ADDRESS["build"]
PAD_OF_BIT = list(range(16))
# MCU data bit 13 is on pad exmc_d14 and bit 14 on exmc_d13 (docs/reverse-engineering/09-fpga-pinout.md)
PAD_OF_BIT[13], PAD_OF_BIT[14] = 14, 13
