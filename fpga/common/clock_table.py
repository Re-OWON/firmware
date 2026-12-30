# The clocks of the chip in one table: PLL parameters, PLL outputs, global clock buffers, and what
# follows from them: the clock constraints of place and route (sdc(), written beside chip.v by
# emit.py) and the clock arguments of the timing analysis (sta_args() for flow_seed.sh, PLL_CLOCKS
# for pll_post.py). Frequencies are computed from the PLL dividers. Standard library only, so the
# flow scripts run it without Amaranth:
#   python3 -m common.clock_table sdc|sta|hold_min [restore]
import math
import re
import sys

CLK_IN_MHZ = 10.0                        # board oscillator on pin clk_in, reference of PLL3

# FIN 10 MHz; C0 10 MHz feedback, C1 off, C3 125 MHz, C2 / C4 6.4935 MHz; C2 (the lcd_pclk pad) lags
# C4 (the `lcd` registers that drive the LCD pins) by about 38.5 ns, see PLL3_LCD_SHIFT_NS
PLL3_PARAMS = dict(
    CLKC0_CPHASE=49, CLKC0_DIV=50, CLKC0_ENABLE="ENABLE", CLKC0_FPHASE=0,
    CLKC1_CPHASE=1, CLKC1_DIV=1, CLKC1_FPHASE=0,
    CLKC2_CPHASE=18, CLKC2_DIV=77, CLKC2_ENABLE="ENABLE", CLKC2_FPHASE=2,
    CLKC3_CPHASE=3, CLKC3_DIV=4, CLKC3_ENABLE="ENABLE", CLKC3_FPHASE=0,
    CLKC4_CPHASE=76, CLKC4_DIV=77, CLKC4_ENABLE="ENABLE", CLKC4_FPHASE=0,
    FBCLK_DIV=1, FEEDBK_PATH="CLKC0_EXT", FIN="10.000", FREQ_LOCK_ACCURACY=2, GMC_GAIN=0, GMC_TEST=14,
    ICP_CURRENT=9, KVCO=2, LPF_CAPACITOR=2, LPF_RESISTOR=8, PLLRST_ENA="ENABLE", REFCLK_DIV=1,
    SYNC_ENABLE="DISABLE", STDBY_ENABLE="DISABLE")

# The LCD pins are driven by fabric registers in `lcd` (PLL3 output C4), the lcd_pclk pad by C2.
# C2 has CPHASE 18 against 76 at divider 77 (modulo 77 a lag of 19 oscillator periods of 2 ns: the
# oscillator runs at 10 MHz x 50 = 500 MHz) and FPHASE 2 (2 x 1/8 period = 0.5 ns more): 38.5 ns,
# a quarter of the 154 ns pixel period. The pins therefore change a quarter period before the
# pad's rising edge and stay a quarter period after it plus the register delay: the shift is the
# whole setup and hold argument of the LCD data.
# The edge at which the panel samples is a setting of its controller (ST7272A data sheet, register
# 0x19 bit 0). Display types 1 and 2 get the word 0x19E0 (mcu/fpgamap/src/glass/panel_setup.rs):
# rising edge, 38.5 ns setup and 115.5 ns hold. Without that word (kinds U and Z, a display of
# unknown kind, the bootloader, the RAM loader) the default holds: falling edge, 115.5 ns and
# 38.5 ns. Both are above the 12 ns that the data sheet asks for (nominal, pad delays not counted).
# HYPOTHESIS: bit 0 = 0 means the rising edge and the lag has this sign; a margin measured at the
# panel pins would prove it. The picture does not depend on it: either edge has at least 38.5 ns.
PLL3_VCO_NS = 1000 / (float(PLL3_PARAMS["FIN"]) * PLL3_PARAMS["CLKC0_DIV"])          # 2 ns
PLL3_LCD_SHIFT_NS = ((PLL3_PARAMS["CLKC2_CPHASE"] - PLL3_PARAMS["CLKC4_CPHASE"]) % PLL3_PARAMS["CLKC2_DIV"]
                     + (PLL3_PARAMS["CLKC2_FPHASE"] - PLL3_PARAMS["CLKC4_FPHASE"]) / 8) * PLL3_VCO_NS
assert PLL3_LCD_SHIFT_NS == 38.5

# FIN 125 MHz; C0 feedback, C1 capture and DAC (both 125 MHz), C2..C4 off, dynamic phase shift on
PLL0_PARAMS = dict(
    CLKC0_CPHASE=7, CLKC0_DIV=8, CLKC0_ENABLE="ENABLE", CLKC0_FPHASE=0,
    CLKC1_CPHASE=7, CLKC1_DIV=8, CLKC1_ENABLE="ENABLE", CLKC1_FPHASE=0,
    CLKC2_CPHASE=1, CLKC2_DIV=1, CLKC2_FPHASE=0,
    CLKC3_CPHASE=1, CLKC3_DIV=1, CLKC3_FPHASE=0,
    CLKC4_CPHASE=1, CLKC4_DIV=1, CLKC4_FPHASE=0,
    DPHASE_SOURCE="ENABLE", FBCLK_DIV=1, FEEDBK_PATH="CLKC0_EXT", FIN="125.000", FREQ_LOCK_ACCURACY=2, GMC_GAIN=6,
    GMC_TEST=15, ICP_CURRENT=13, KVCO=4, LPF_CAPACITOR=1, LPF_RESISTOR=2, PLLRST_ENA="ENABLE", REFCLK_DIV=1,
    SYNC_ENABLE="DISABLE", STDBY_ENABLE="DISABLE")

# Clocks that come from a bus pin: (pin, shortest period in ns). exmc_nwe = the write strobe, clock
# of the reload trigger (multiboot.py). The shortest period is 11 bus clocks of 8.333 ns: the
# fastest write timing in use is 5 + 6 bus clocks (scope/verify/chip/tb_chip.v wr; the firmware's own is
# slower). The constraint only covers paths between registers of this clock. The relations to the
# bus pins are checked on the routed design by pnr.sh: nwe_hold.py (exmc_nwe pad -> clock pin
# against the data, address and NE0 pads -> D / CE pins). Two hold numbers, one reason each: the bus
# keeps these pins valid 8.3 ns after the rising edge of NWE (one 120 MHz bus clock: the bus figure,
# hold must satisfy clock path (slowest) + hold time - data path (fastest) < 8.3 ns), and valid >=
# 41.7 ns before it (setup). nwe_hold.py fails at a need above 4.0 ns, about half the bus figure:
# the stricter gate leaves the other half for the pad and delay model of the analysis.
# HYPOTHESIS: the pad and delay model of the analysis needs no more than the other half; a hold
# measured on the unit at the NWE pad would prove it. The read paths of the bus pads are checked
# by bus_io.awk, the held-bus paths between clock domains by cross_bound.py.
BUS_CLOCKS = (("exmc_nwe", 11 * 1000 / 120),)

PLLS = {"pll3": PLL3_PARAMS, "pll0": PLL0_PARAMS}
# net of each used PLL output clkc[0..4] (None = no load), before its global buffer: every one of
# these is constrained
PLL_NETS = {
    "pll3": ("clk_10m_pre", None, "clk_lcd_out_pre", "clk_125_pll0ref_pre", "clk_lcd_pix_pre"),
    "pll0": ("pll0_fb_pre", "clk_cap125_ps_pre", None, None, None),
}

# global clock buffers: instance -> (input net, output net)
GCLKS = (
    # `ref`: the reset generator, runs without a PLL
    ("gclk_clk_in", "clk_in_pad", "clk_in_ref"),
    ("gclk_clk_10m", "clk_10m_pre", "clk_10m"),                       # PLL3 feedback
    # PLL0 reference, psclk (`ps`), ADC clock pads
    ("gclk_clk_125_pll0ref", "clk_125_pll0ref_pre", "clk_125_pll0ref"),
    ("gclk_clk_lcd_out", "clk_lcd_out_pre", "clk_lcd_out"),           # lcd_pclk pad
    ("gclk_clk_lcd_pix", "clk_lcd_pix_pre", "clk_lcd_pix"),           # `lcd`
    ("gclk_pll0_fb", "pll0_fb_pre", "pll0_fb"),                       # PLL0 feedback
    # `core` (capture, generator and DAC)
    ("gclk_clk_cap125_ps", "clk_cap125_ps_pre", "clk_cap125_ps"),
)
# the clock domains that several parts of the chip share, all defined in chip.py. `ps`: phase
# stepper, control bits of the ADC clock pads
DOMAIN_CLOCK = {"core": "clk_cap125_ps", "lcd": "clk_lcd_pix", "ps": "clk_125_pll0ref"}

# instance name of clocks.py in chip.py = prefix of the nets after flattening
HIER = "u_clocks"

# Smallest hold slack in ns that the flow accepts after routing (pnr.sh). 0 = the hold check itself:
# the router repairs every path to 0.050 ns and its delay model already uses the fastest corner, so
# a path between 0 and 0.050 still holds.
HOLD_SLACK_MIN_NS = 0.0


def output_mhz(pll, k):
    """frequency of clkc[k]. Feedback runs through output 0 and its buffer (FEEDBK_PATH CLKC0_EXT),
    so output 0 equals reference / REFCLK_DIV * FBCLK_DIV and the oscillator runs at that times the
    divider of output 0"""
    p = PLLS[pll]
    assert p["FEEDBK_PATH"] == "CLKC0_EXT"
    return float(p["FIN"]) / p["REFCLK_DIV"] * p["FBCLK_DIV"] * p["CLKC0_DIV"] / p["CLKC%d_DIV" % k]


# (PLL, output number, net before the buffer, MHz) of every PLL output with a load
PLL_CLOCKS = tuple((pll, k, net, output_mhz(pll, k)) for pll, nets in PLL_NETS.items() for k, net in enumerate(nets) if net)
# the restore image (restore/chip.py): the buffers of PLL3 without the PLL0 reference, and their clocks
RESTORE_GCLKS = tuple(row for row in GCLKS if row[1] == "clk_in_pad" or row[1] in PLL_NETS["pll3"] and row[1] != "clk_125_pll0ref_pre")
RESTORE_PLL_CLOCKS = tuple(row for row in PLL_CLOCKS if row[2] in {pre for _, pre, _ in RESTORE_GCLKS})
# (pin, MHz)
PIN_CLOCKS = [("clk_in", CLK_IN_MHZ)] + [(pin, 1000 / ns) for pin, ns in BUS_CLOCKS]
assert float(PLL3_PARAMS["FIN"]) == CLK_IN_MHZ and float(PLL0_PARAMS["FIN"]) == output_mhz("pll3", 3)
assert {net for _, _, net, _ in PLL_CLOCKS} | {"clk_in_pad"} == {pre for _, pre, _ in GCLKS}
assert set(DOMAIN_CLOCK.values()) <= {net for _, _, net in GCLKS}
_PRE = {net: pre for _, pre, net in GCLKS}
# clock frequency of a domain, for the crossings (cdc.py)
DOMAIN_MHZ = {domain: {net: mhz for _, _, net, mhz in PLL_CLOCKS}[_PRE[net]] for domain, net in DOMAIN_CLOCK.items()}

# Two periods of the core clock besides its true 8 ns, both judged in ns:
#  - sign-off (analysis of the finished bitstream, sta_args() and pll_post.py): a phase step of the
#    capture clock moves its edge by one eighth of the oscillator period of PLL0 and so shortens one
#    core period by that much, to 7.875 ns. Every setup path of the core is judged at that period.
#    The sign-off holds no jitter allowance: a path that passes it at slack 0 has no margin for the
#    jitter of the two cascaded PLLs, and the achieved slack is what the report states.
#  - place and route (sdc()): one more step shorter, 7.75 ns. The router stops improving a path once
#    it meets this number, so a path that passes there keeps 0.125 ns against the sign-off figure,
#    as a margin against the differences between the delay model of the router and the analysis of
#    the bitstream (chosen, not measured; the jitter has no figure here).
PHASE_STEP_NS = 1000 / (output_mhz("pll0", 0) * PLL0_PARAMS["CLKC0_DIV"]) / 8
CORE_SIGNOFF_NS = 1000 / DOMAIN_MHZ["core"] - PHASE_STEP_NS
CORE_CONSTRAINT_NS = CORE_SIGNOFF_NS - PHASE_STEP_NS
assert (CORE_SIGNOFF_NS, CORE_CONSTRAINT_NS) == (7.875, 7.75)


def analysis_mhz(net, mhz):
    """frequency at which the analysis of the finished bitstream judges a PLL output (net before the
    buffer): the core clock at CORE_SIGNOFF_NS or below (the frequency rounded up to the kHz the
    arguments print), every other clock at its true frequency"""
    return math.ceil(1e6 / CORE_SIGNOFF_NS) / 1e3 if net == _PRE[DOMAIN_CLOCK["core"]] else mhz


def short_name(net):
    """clk_cap125_ps_pre -> cap125, clk_125_pll0ref_pre -> pll0ref: the clock names in the
    flow's reports"""
    return re.sub(r"^clk_(125_)?|(_ps)?_pre$", "", net)


def sdc(clocks=PLL_CLOCKS):
    """clock constraints for nextpnr: the PLL output nets by their flattened names (nextpnr merges
    each buffer into its PLL output net), the oscillator pin and the write strobe; the core clock at
    CORE_CONSTRAINT_NS. clocks = the PLL outputs of the image"""
    core = _PRE[DOMAIN_CLOCK["core"]]
    rows = [(HIER + "." + net, 1000 / CORE_CONSTRAINT_NS if net == core else mhz) for _, _, net, mhz in clocks]
    rows += PIN_CLOCKS
    return "# generated by fpga/common/clock_table.py; do not edit\n" + "".join(
        "create_clock -period %.3f [get_nets %s]\n" % (1000 / mhz, net) for net, mhz in rows)


def sta_args(clocks=PLL_CLOCKS):
    """--clock arguments of the timing analysis of the decoded bitstream, by the net name behind
    each global buffer; the core clock at CORE_SIGNOFF_NS"""
    out = {pre: net for _, pre, net in GCLKS}
    return ["--clock %s=%.6g" % (out[net], analysis_mhz(net, mhz)) for _, _, net, mhz in clocks] + ["--clock %s=%.6g" % c for c in PIN_CLOCKS]


if __name__ == "__main__":
    restore = sys.argv[2:] == ["restore"]
    what = sys.argv[1] if len(sys.argv) == 2 or restore else ""
    image = RESTORE_PLL_CLOCKS if restore else PLL_CLOCKS
    text = {"sdc": lambda: sdc(image), "sta": lambda: " ".join(sta_args(image)) + "\n", "hold_min": lambda: "%.3f\n" % HOLD_SLACK_MIN_NS}
    if what not in text:
        sys.exit("usage: python3 -m common.clock_table sdc|sta|hold_min [restore]")
    sys.stdout.write(text[what]())
