# Chip pins: the 113 top-level ports of hds307s_fpga (the chip top, chip.py; spec docs/developer/43-top.md,
# "Contract"). Names follow docs/09; the balls are only in docs/09 (the pin table of the chip build
# is not published). Used by chip.py (one port per entry) and pads.py. (name, direction): 'i' input,
# 'o' output, 'io' bidirectional (EXMC data bus). cfg_cclk, cfg_csi_b, cfg_cso_b and cfg_din are
# inputs that no logic reads: the configuration pins stay inputs after boot.
from ..pad_classes import PAD_KEYS, PAD_MODE, PIN_FILE_KEYS, UNSET  # noqa: F401 (part of BOARD.pins)

PINS = (
    ("adc_clk0", "o"), ("adc_clk1", "o"), ("adc_d0", "i"), ("adc_d1", "i"), ("adc_d10", "i"), ("adc_d11", "i"),
    ("adc_d12", "i"), ("adc_d13", "i"), ("adc_d14", "i"), ("adc_d15", "i"), ("adc_d2", "i"), ("adc_d3", "i"),
    ("adc_d4", "i"), ("adc_d5", "i"), ("adc_d6", "i"), ("adc_d7", "i"), ("adc_d8", "i"), ("adc_d9", "i"),
    ("cfg_cclk", "i"), ("cfg_csi_b", "i"), ("cfg_cso_b", "i"), ("cfg_din", "i"), ("clk_in", "i"), ("dac_clk", "o"),
    ("dac_d0", "o"), ("dac_d1", "o"), ("dac_d10", "o"), ("dac_d11", "o"), ("dac_d12", "o"), ("dac_d13", "o"),
    ("dac_d2", "o"), ("dac_d3", "o"), ("dac_d4", "o"), ("dac_d5", "o"), ("dac_d6", "o"), ("dac_d7", "o"),
    ("dac_d8", "o"), ("dac_d9", "o"), ("exmc_a16", "i"), ("exmc_a17", "i"), ("exmc_a18", "i"), ("exmc_a19", "i"),
    ("exmc_a20", "i"), ("exmc_a21", "i"), ("exmc_a22", "i"), ("exmc_a23", "i"), ("exmc_d0", "io"), ("exmc_d1", "io"),
    ("exmc_d10", "io"), ("exmc_d11", "io"), ("exmc_d12", "io"), ("exmc_d13", "io"), ("exmc_d14", "io"), ("exmc_d15", "io"),
    ("exmc_d2", "io"), ("exmc_d3", "io"), ("exmc_d4", "io"), ("exmc_d5", "io"), ("exmc_d6", "io"), ("exmc_d7", "io"),
    ("exmc_d8", "io"), ("exmc_d9", "io"), ("exmc_ne0", "i"), ("exmc_noe", "i"), ("exmc_nwe", "i"), ("lcd_0", "o"),
    ("lcd_1", "o"), ("lcd_10", "o"), ("lcd_11", "o"), ("lcd_12", "o"), ("lcd_13", "o"), ("lcd_14", "o"),
    ("lcd_15", "o"), ("lcd_16", "o"), ("lcd_17", "o"), ("lcd_18", "o"), ("lcd_19", "o"), ("lcd_2", "o"),
    ("lcd_3", "o"), ("lcd_4", "o"), ("lcd_5", "o"), ("lcd_6", "o"), ("lcd_7", "o"), ("lcd_8", "o"),
    ("lcd_9", "o"), ("lcd_pclk", "o"), ("out0", "o"), ("out16", "o"), ("out18", "o"), ("out19", "o"),
    ("out2", "o"), ("out20", "o"), ("out26", "o"), ("out28", "o"), ("out29", "o"), ("out30", "o"),
    ("out31", "o"), ("out32", "o"), ("out33", "o"), ("out34", "o"), ("out35", "o"), ("out36", "o"),
    ("out37", "o"), ("out38", "o"), ("out39", "o"), ("out40", "o"), ("out41", "o"), ("out42", "o"),
    ("out43", "o"), ("out44", "o"), ("out45", "o"), ("out46", "o"), ("out47", "o"),
)
NET_COUNT = 113   # entries of PINS

# Balls that the board drives, so they have to stay inputs: ADC data, oscillator, bus
# (docs/reverse-engineering/devices/board-pins.md, column 62732C27)
INPUT_BALLS = frozenset((
    "D14 D16 E13 E15 F13 F14 G14 H13 D11 D12 E11 T3 T7 P10 R11 T10 "
    "A2 B1 C2 J1 K1 L1 B2 C1 J3 K2 M2 D1 E1 H1 A3 H2").split())

# PAD TABLE: the one source of every pad electrical setting of the 113 nets. pins_elec.py writes
# IOTYPE / DRIVE / SLEWRATE / PULLMODE into the pin file (nextpnr copies them onto the IOB /
# EG_PHY_PAD cells) and the whole row incl. SRMODE into pads.json (bitstream generator option
# --pads). Values = group rules below, one reason each; checked per ball against the decoded image
# by fpga/common/flow/pad_table_check.py (fpga/common/flow/pnr.sh).
# Meaning of each value = the TD bit db (eg4_chipfacts.TD_DB/bits/iol_*); the chip build's pin table
# columns mode / iotype / drive = this table (fpga/common/flow/pad_table_test.py).
# CONVERTER: the 125 MHz ADC clock / DAC interface on the 3.3 V bank: LVCMOS33 8 mA FAST (fast edges
# at 125 MHz), no pull (always driven outputs).
CONVERTER_NETS = ("adc_clk0", "adc_clk1", "dac_clk") + tuple("dac_d%d" % i for i in range(14))
CONVERTER = {"IOTYPE": "LVCMOS33", "DRIVE": "8", "SLEWRATE": "FAST", "PULLMODE": "NONE"}
# OUT18: every other output (LCD bus, control outputs): LVCMOS18 4 mA, no pull (always driven).
# SLEWRATE UNSET, not SLOW: db MC12_SLEW_0 = LVCMOS18*SLOW+.., MC12_SLEW_1 = LVCMOS18*(MED+FAST) ->
# an explicit SLOW sets MC12_SLEW_0; no value leaves both bits clear, only UNSET does.
# HYPOTHESIS: slew bits 00 on LVCMOS18 give the slowest edge; an edge-rate measurement of an LCD
# output pin would prove it.
OUT18 = {"IOTYPE": "LVCMOS18", "DRIVE": "4", "SLEWRATE": UNSET, "PULLMODE": "NONE"}
# IN18 / BI18: inputs and the EXMC data bus, LVCMOS18, PULLUP. EXMC strobes (exmc_ne0 / nwe / noe)
# are active low and float before the MCU's EXMC init (MCU reset, bootloader, SWD halt): low ne0 +
# noe turns the FPGA data-bus drivers on, low ne0 + nwe is a register write (d_oe and we_s in
# facade.py, multiboot.py); pull-up = the idle level = no access. One rule for every IN / BI pad
# (one group, no per-net exception).
# PULLUP sets no bit: it is in no db expression, and a pad with neither pull bit set has its
# pull-up on (NONE sets MC12_USR_PD, so NONE would change bits on these pads).
# HYPOTHESIS: the silicon pulls such a pad up as the db says; the level of an undriven input
# ball measured on the board would prove it.
IN18 = {"IOTYPE": "LVCMOS18", "DRIVE": UNSET, "SLEWRATE": UNSET, "PULLMODE": "PULLUP"}
BI18 = {"IOTYPE": "LVCMOS18", "DRIVE": "4", "SLEWRATE": UNSET, "PULLMODE": "PULLUP"}
# SRMODE ASYNC (db bit MC1_RST_ASYN_<n>; ASYNC is the only SRMODE value in the db): the IOL-wide
# reset mode, set on the pads with an IO register: the converter pads (ODDR outputs) and the ADC
# data inputs (IDDR).
# The other pads (LCD, control outputs, bus) have no IO register and run on the unit without
# the mode.
SRMODE_ASYNC = frozenset(CONVERTER_NETS + tuple("adc_d%d" % i for i in range(16)))
SRMODE_ASYNC_COUNT = 33   # nets of SRMODE_ASYNC


def pad_table():
    """net -> {MODE, IOTYPE, DRIVE, SLEWRATE, PULLMODE, SRMODE} (UNSET = no term) for every net of
    PINS."""
    out = {}
    for net, d in PINS:
        mode = PAD_MODE[d]
        keys = CONVERTER if net in CONVERTER_NETS else {"OUT": OUT18, "IN": IN18, "BI": BI18}[mode]
        out[net] = dict(keys, MODE=mode, SRMODE="ASYNC" if net in SRMODE_ASYNC else UNSET)
    assert SRMODE_ASYNC <= set(out) and len(SRMODE_ASYNC) == SRMODE_ASYNC_COUNT and len(out) == NET_COUNT
    return out


# pad clock options for nextpnr (-o pad_clk=fpga/common/flow/pad_clk.txt, flow/flow_seed.sh):
# lcd_pclk (input side), exmc_d0 (output side). lcd_18 is not in it: this design drives lcd_18 from
# its own power-up preset logic. fpga/common/flow/pad_clk.txt = pad_clk_text() (pad_table_test.py).
PAD_CLK = (("lcd_pclk", "I"), ("exmc_d0", "O"))


def pad_clk_text():
    return "# = fpga/boards/hds307s/pins.py PAD_CLK (own list; pad_table_test.py asserts equality)\n" + "".join("%s =%s\n" % e for e in PAD_CLK)
