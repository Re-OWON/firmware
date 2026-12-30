# Which package pin carries which signal of the LCD, the board and the bus. LCD and bus are those of
# the board HDS307S; the control lines are on other balls
# (docs/reverse-engineering/devices/board-pins.md). Constants only.
from ..hds307s.board_pins import LCD_DE, LCD_F8, LCD_HSYNC, LCD_RGB, LCD_VSYNC, PAD_OF_BIT  # noqa: F401 (BOARD.board_pins)

# Board / GenPins field -> pins, bit 0 first. The fields adc_mux and adc_clk0_inv have no pin here.
# HYPOTHESIS: the offset and generator band lines act as on the board HDS307S; one register write
# each with a meter on the ball would prove it.
BOARD_PINS = {
    ("board", "coupling"): ("coupling_0", "coupling_1"), ("board", "atten"): ("atten_0", "atten_1"),
    ("board", "bw_limit"): ("bw_limit_0", "bw_limit_1"),
    ("board", "gain"): tuple("gain_%d" % k for k in range(6)),
    ("board", "aux_sw"): ("out18", "out19"), ("board", "ofs_pwm"): ("out46", "out47"),
    ("board", "backlight"): ("out20",), ("board", "buzzer"): ("out16",),
    ("gen_pins", "band_pwm"): ("band_pwm_0", "band_pwm_1"), ("gen_pins", "gen_off"): ("gen_off",),
    ("board", "toggle_1k"): ("toggle_1k",),              # ball D6
    ("board", "display_bus"): ("out0", "out2", "out26"),  # display setup bus, row 0xFC
}
# port of the link block (fpga/scope/link.py) -> pins, bit 0 first
LINK_PINS = {
    "line_r5": ("link_run",),             # ball R5
    "s24_data": ("s24_data",), "s24_clock": ("s24_clock",), "s24_select_n": ("s24_select_0", "s24_select_1"),
    "s32_data": ("s32_data",), "s32_clock": ("s32_clock",), "s32_select_n": ("s32_select",),
    "line_r7": ("line_r7",), "line_p7": ("line_p7",),
}
