# Unit test rows (docs/44; testbank.py): read-only rows of the unit test images, outside the v3 rows. Each row names
# the image kinds that have it. UNIT_REV = layout revision read at row 0x90 (a host decoder refuses another value; an
# image that is not the unit image reads 0 there).
# Assembled with the other row files by regmap_v3.py (the one table; Row notes: regtypes.py).
from hds307s.regtypes import Row

UNIT_REV = 11

PAGE1 = [
    Row(0x90, "ut_rev", "R", 16, images=("unit",)),
    Row(0x91, "ut_clk_10m", "R", 16, images=("debug", "unit")),
    Row(0x92, "ut_clk_pll0ref", "R", 16, images=("debug", "unit")),
    Row(0x93, "ut_clk_adc125", "R", 16, images=("debug", "unit")),
    Row(0x94, "ut_clk_lcd_out", "R", 16, images=("debug", "unit")),
    Row(0x95, "ut_clk_lcd_pix", "R", 16, images=("debug", "unit")),
    Row(0x96, "ut_clk_pll0_fb", "R", 16, images=("debug", "unit")),
    Row(0x97, "ut_clk_cap125", "R", 16, images=("debug", "unit")),
    Row(0x98, "ut_clk_dac125", "R", 16, images=("debug", "unit")),
    Row(0x99, "ut_pll_lock", "R", 16, images=("debug", "unit")),
    Row(0x9A, "ut_psdone", "R", 16, images=("debug", "unit")),
    Row(0x9B, "ut_psstep", "R", 16, images=("debug", "unit")),
    Row(0x9C, "ut_bram_status", "R", 16, images=("debug", "unit")),
    Row(0x9D, "ut_bram_mismatch", "R", 16, images=("debug", "unit")),
    Row(0x9E, "ut_bram_rdw", "R", 16, images=("debug", "unit")),
    Row(0x9F, "ut_bram_after", "R", 16, images=("debug", "unit")),
]

TDC = [
    Row(0xD8, "ut_tdc_status", "R", 16, images=("unit",)),
    Row(0xD9, "ut_tdc_hold_half", "R", 16, images=("unit",)),
    Row(0xDA, "ut_tdc_hold_lut", "R", 16, images=("unit",)),
    Row(0xDB, "ut_tdc_hold_carry", "R", 16, images=("unit",)),
    Row(0xDC, "ut_tdc_hold_fan", "R", 16, images=("unit",)),
    Row(0xDD, "ut_tdc_hold_bram", "R", 16, images=("unit",)),
    Row(0xDE, "ut_tdc_hold_dsp", "R", 16, images=("unit",)),
    Row(0xDF, "ut_tdc_hold_ocv", "R", 16, images=("unit",)),
]

PROBE = [
    Row(0xE0, "ut_probe_level_0", "R", 16, images=("unit",)),
    Row(0xE1, "ut_probe_level_1", "R", 16, images=("unit",)),
    Row(0xE2, "ut_probe_level_2", "R", 16, images=("unit",)),
    Row(0xE3, "ut_probe_level_3", "R", 16, images=("unit",)),
    Row(0xE4, "ut_probe_level_4", "R", 16, images=("unit",)),
    Row(0xE5, "ut_probe_changed_0", "R", 16, images=("unit",)),
    Row(0xE6, "ut_probe_changed_1", "R", 16, images=("unit",)),
    Row(0xE7, "ut_probe_changed_2", "R", 16, images=("unit",)),
    Row(0xE8, "ut_probe_changed_3", "R", 16, images=("unit",)),
    Row(0xE9, "ut_probe_changed_4", "R", 16, images=("unit",)),
]
