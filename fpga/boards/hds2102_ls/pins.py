# Chip pins: the top-level ports of the chip and their pad settings; the balls are in pins.csv. Ports
# that the board shares with the HDS307S (display, bus, generator data, configuration) keep the
# names of fpga/boards/hds307s/pins.py; the others are named by their function.
from ..hds307s import pins as base
from ..hds307s.pins import PAD_CLK, pad_clk_text  # noqa: F401 (part of BOARD.pins)
from ..pad_classes import LVDS_IN, LVDS_OUT, OUT25, PAD_KEYS, PAD_MODE, PIN_FILE_KEYS, UNSET  # noqa: F401

_SHARED_PREFIX = ("cfg_", "clk_in", "dac_", "exmc_", "lcd_")
_SHARED = ("out0", "out2", "out16", "out18", "out19", "out20", "out26", "out46", "out47")

LANE_NETS = tuple("lane_%s%d" % (group, k) for group in "ab" for k in range(8))
LVDS_INPUTS = LANE_NETS + ("link_clk",)
LVDS_OUTPUTS = ("adc_clk0", "adc_clk1")
# set-up buses, coupling, attenuator and bandwidth lines: 2.5 V
OUTPUTS_25 = ("s24_data", "s24_clock", "s24_select_0", "s24_select_1", "s32_data", "s32_clock", "s32_select",
              "line_d6", "line_r7", "line_p7", "coupling_0", "coupling_1", "atten_0", "atten_1",
              "bw_limit_0", "bw_limit_1")
# link_run = the inverse of link_reset
OUTPUTS_18 = tuple("gain_%d" % k for k in range(6)) + ("gen_off", "band_pwm_0", "band_pwm_1", "link_run")

PINS = tuple((net, d) for net, d in base.PINS if net.startswith(_SHARED_PREFIX) or net in _SHARED) \
    + tuple((net, "i") for net in LVDS_INPUTS) + tuple((net, "o") for net in LVDS_OUTPUTS + OUTPUTS_25 + OUTPUTS_18)
NET_COUNT = 122   # entries of PINS

# pads with an IO register
SRMODE_ASYNC = frozenset(LANE_NETS + LVDS_OUTPUTS + ("dac_clk",) + tuple("dac_d%d" % i for i in range(14)))


def pad_table():
    """net -> {MODE, key: value} of every net of PINS; an absent or UNSET key = no term"""
    classes = {**dict.fromkeys(LVDS_INPUTS, LVDS_IN), **dict.fromkeys(LVDS_OUTPUTS, LVDS_OUT),
               **dict.fromkeys(OUTPUTS_25, OUT25), **dict.fromkeys(OUTPUTS_18, base.OUT18)}
    shared = base.pad_table()
    out = {net: dict(classes[net] if net in classes else shared[net], MODE=PAD_MODE[d],
                     SRMODE="ASYNC" if net in SRMODE_ASYNC else UNSET) for net, d in PINS}
    assert SRMODE_ASYNC <= set(out) and len(out) == NET_COUNT
    return out
