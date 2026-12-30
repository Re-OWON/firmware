# Which package pin carries which signal of the LCD, the board and the bus. LCD and bus are those of
# the board HDS307S; the control lines are on other balls
# (docs/reverse-engineering/devices/board-pins.md). Constants only.
from ..hds307s.board_pins import LCD_DE, LCD_F8, LCD_HSYNC, LCD_RGB, LCD_VSYNC, PAD_OF_BIT  # noqa: F401 (BOARD.board_pins)

# Board / GenPins field -> pins, bit 0 first. The fields adc_mux and adc_clk0_inv have no pin here.
# Bit 0 of a two-bit field and bits 0 to 2 of gain belong to CH1. The relay and gain lines of CH1 are
# the pins atten_1 (ball M5) and gain_3 to gain_5 (L4 N4 M4), those of CH2 atten_0 (C5) and gain_0 to
# gain_2 (E6 E4 D5); every other pair has CH1 on its pin 0 (docs/developer/50-lvds-board.md, section 4).
# HYPOTHESIS: the lines move on this board what they move on the board HDS307S; one register write
# each with a meter on the ball would prove it.
BOARD_PINS = {
    ("board", "coupling"): ("coupling_0", "coupling_1"), ("board", "atten"): ("atten_1", "atten_0"),
    ("board", "bw_limit"): ("bw_limit_0", "bw_limit_1"),
    ("board", "gain"): tuple("gain_%d" % k for k in (3, 4, 5, 0, 1, 2)),
    ("board", "aux_sw"): ("out18", "out19"), ("board", "ofs_pwm"): ("out46", "out47"),
    ("board", "backlight"): ("out20",), ("board", "buzzer"): ("out16",),
    ("gen_pins", "band_pwm"): ("band_pwm_0", "band_pwm_1"), ("gen_pins", "gen_off"): ("gen_off",),
    ("board", "toggle_1k"): ("toggle_1k",),              # ball D6
    ("board", "display_bus"): ("out0", "out2", "out26"),  # display setup bus, row 0xFC
}
# fields of BOARD_PINS whose balls carry the inverse of the field. bw_limit: a high ball = limit off;
# the field is 0 from power-up, so both balls are high (limit off) until the first write of fe_ch1 / fe_ch2
INVERTED = (("board", "bw_limit"),)
# port of the link block (fpga/scope/link.py) -> pins, bit 0 first
LINK_PINS = {
    "line_r5": ("line_r5",),
    "s24_data": ("s24_data",), "s24_clock": ("s24_clock",), "s24_select_n": ("s24_select_0", "s24_select_1"),
    "s32_data": ("s32_data",), "s32_clock": ("s32_clock",), "s32_select_n": ("s32_select",),
    "line_r7": ("line_r7",), "line_p7": ("line_p7",),
}
