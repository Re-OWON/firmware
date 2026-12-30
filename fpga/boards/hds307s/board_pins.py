# Which package pin carries which signal of the LCD, the board and the bus
# (docs/reverse-engineering/09-fpga-pinout.md). Constants only; used by the pads of the oscilloscope
# and by the restore image. The direction of every pin is in fpga/boards/hds307s/pins.py.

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
INVERTED = ()                            # fields of BOARD_PINS whose balls carry the inverse of the field

PAD_OF_BIT = list(range(16))
# MCU data bit 13 is on pad exmc_d14 and bit 14 on exmc_d13 (docs/reverse-engineering/09-fpga-pinout.md)
PAD_OF_BIT[13], PAD_OF_BIT[14] = 14, 13
