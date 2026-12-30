# What follows from the clock parameters of the board (BOARD.clock_params, fpga/boards/): the clock
# constraints of place and route (sdc(), written beside chip.v by
# emit.py) and the clock arguments of the timing analysis (sta_args() for flow_seed.sh, PLL_CLOCKS
# for pll_post.py). Frequencies are computed from the PLL dividers. Standard library only, so the
# flow scripts run it without Amaranth:
#   python3 -m common.clock_table sdc|sta|hold_min|pll_fin|main_clock [restore]
import math
import re
import sys
from typing import NamedTuple

from boards import BOARD

clock_params = BOARD.clock_params
PLLS = {"pll3": clock_params.PLL3_PARAMS, "pll0": clock_params.PLL0_PARAMS}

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
PLL_CLOCKS = tuple((pll, k, net, output_mhz(pll, k)) for pll, nets in clock_params.PLL_NETS.items() for k, net in enumerate(nets) if net)


class ImageClocks(NamedTuple):
    """the clocks that an image has: only these are constrained, and each has to be found in it"""
    plls: tuple                          # rows of PLL_CLOCKS
    bus: tuple                           # rows of BUS_CLOCKS (pin, shortest period in ns)


PRODUCT = ImageClocks(PLL_CLOCKS, clock_params.BUS_CLOCKS)
# the restore image (restore/chip.py): the oscillator, the feedback of PLL3 and the two LCD clocks. It
# has no core and no converter link, so no other output of PLL3, no PLL0 and no pin that feeds PLL0
RESTORE_GCLKS = tuple(row for row in clock_params.GCLKS if row[1] in ("clk_in_pad", "clk_10m_pre", "clk_lcd_out_pre", "clk_lcd_pix_pre"))
RESTORE = ImageClocks(tuple(row for row in PLL_CLOCKS if row[2] in {pre for _, pre, _ in RESTORE_GCLKS}),
                      tuple(row for row in clock_params.BUS_CLOCKS if row[0] != clock_params.PLL_REFERENCE["pll0"]))


def pin_clocks(image):
    """(pin, MHz) of the clocks that come from a pin"""
    return [("clk_in", clock_params.CLK_IN_MHZ)] + [(pin, 1000 / ns) for pin, ns in image.bus]


PIN_CLOCKS = pin_clocks(PRODUCT)
# net -> MHz of what a PLL can take its reference from
_REFERENCE_MHZ = {"clk_in_pad": clock_params.CLK_IN_MHZ, **dict(PIN_CLOCKS), **{net: mhz for _, _, net, mhz in PLL_CLOCKS}}
assert all(float(p["FIN"]) == _REFERENCE_MHZ[clock_params.PLL_REFERENCE[pll]] for pll, p in PLLS.items())
assert {net for _, _, net, _ in PLL_CLOCKS} | {"clk_in_pad"} == {pre for _, pre, _ in clock_params.GCLKS}
# every shared clock domain: those with a release from reset and those of the converter link
_DOMAIN_NET = {**clock_params.DOMAIN_CLOCK, **clock_params.LINK_CLOCK}
assert set(_DOMAIN_NET.values()) <= {net for _, _, net in clock_params.GCLKS}
_PRE = {net: pre for _, pre, net in clock_params.GCLKS}
# clock frequency of a domain, for the crossings (cdc.py)
DOMAIN_MHZ = {domain: {net: mhz for _, _, net, mhz in PLL_CLOCKS}[_PRE[net]] for domain, net in _DOMAIN_NET.items()}

# Two periods of the core clock besides its true 8 ns, both judged in ns:
#  - sign-off (analysis of the finished bitstream, sta_args() and pll_post.py): on a board whose core
#    clock comes from a PLL with a phase stepper (PHASE_STEP_PLL), a step moves its edge by one
#    eighth of the oscillator period and so shortens one core period by that much. Every setup path
#    of the core is judged at that period.
#    The sign-off holds no jitter allowance: a path that passes it at slack 0 has no margin for the
#    jitter of the PLLs, and the achieved slack is what the report states.
#  - place and route (sdc()): ROUTER_MARGIN_NS shorter. The router stops improving a path once
#    it meets this number, so a path that passes there keeps the margin against the sign-off figure,
#    for the differences between the delay model of the router and the analysis of
#    the bitstream (chosen, not measured; the jitter has no figure here).
ROUTER_MARGIN_NS = 0.125


def phase_step_ns(pll):
    """how far one phase step of a PLL moves its output; None = no PLL is stepped"""
    return 1000 / (output_mhz(pll, 0) * PLLS[pll]["CLKC0_DIV"]) / 8 if pll else 0.0


def output_lag_ns(pll, k):
    """how far the rising edge of clkc[k] is set behind the edge of an output with no phase: whole
    oscillator periods (CPHASE, where divider - 1 is no lag) and eighths of one (FPHASE, 0 when not set).
    HYPOTHESIS: outputs of one PLL with CPHASE = divider - 1 and FPHASE 0 rise at the same oscillator
    edge; the timing report of the vendor tool for such a pair, or both clocks on pins, would prove it"""
    p = PLLS[pll]
    coarse = (p["CLKC%d_CPHASE" % k] - (p["CLKC%d_DIV" % k] - 1)) % p["CLKC%d_DIV" % k]
    return (8 * coarse + p.get("CLKC%d_FPHASE" % k, 0)) * phase_step_ns(pll)


def edge_window(launch, capture):
    """(period of the launch clock, distance of its edge from the edge of the capture clock), both in
    ns, of two domains from one PLL where the capture period is a whole number of launch periods. The
    distance is the smaller one of the two directions: which clock is the late one is not known.
    ValueError when the two clocks are not such a pair"""
    (launch_pll, launch_k), (capture_pll, capture_k) = (
        next((pll, k) for pll, k, pre, _ in PLL_CLOCKS if pre == _PRE[_DOMAIN_NET[domain]]) for domain in (launch, capture))
    ratio = DOMAIN_MHZ[launch] / DOMAIN_MHZ[capture]
    if launch_pll != capture_pll or ratio != int(ratio):
        raise ValueError("%s and %s: not two outputs of one PLL with a whole number of %s periods in one of %s" % (
            launch, capture, launch, capture))
    period = 1000 / DOMAIN_MHZ[launch]
    lag = (output_lag_ns(launch_pll, launch_k) - output_lag_ns(capture_pll, capture_k)) % period
    return period, min(lag, period - lag)


CORE_SIGNOFF_NS = 1000 / DOMAIN_MHZ["core"] - phase_step_ns(clock_params.PHASE_STEP_PLL)
CORE_CONSTRAINT_NS = CORE_SIGNOFF_NS - ROUTER_MARGIN_NS
assert (CORE_SIGNOFF_NS, CORE_CONSTRAINT_NS) == clock_params.CORE_PERIODS_NS


def analysis_mhz(net, mhz):
    """frequency at which the analysis of the finished bitstream judges a PLL output (net before the
    buffer): the core clock at CORE_SIGNOFF_NS or below (the frequency rounded up to the kHz the
    arguments print), every other clock at its true frequency"""
    return math.ceil(1e6 / CORE_SIGNOFF_NS) / 1e3 if net == _PRE[clock_params.DOMAIN_CLOCK["core"]] else mhz


def short_name(net):
    """clk_cap125_ps_pre -> cap125, clk_125_pll0ref_pre -> pll0ref, clk_125_pre -> 125: the clock
    names in the flow's reports"""
    return re.sub(r"^clk_(125_(?!pre$))?|(_ps)?_pre$", "", net)


def domain_short_name(domain):
    return short_name(_PRE[_DOMAIN_NET[domain]])


def sdc(image=PRODUCT):
    """clock constraints for nextpnr: the PLL output nets by their flattened names (nextpnr merges
    each buffer into its PLL output net), the oscillator pin and the write strobe; the core clock at
    CORE_CONSTRAINT_NS"""
    core = _PRE[clock_params.DOMAIN_CLOCK["core"]]
    rows = [(HIER + "." + net, 1000 / CORE_CONSTRAINT_NS if net == core else mhz) for _, _, net, mhz in image.plls]
    rows += pin_clocks(image)
    return "# generated by fpga/common/clock_table.py; do not edit\n" + "".join(
        "create_clock -period %.3f [get_nets %s]\n" % (1000 / mhz, net) for net, mhz in rows)


def sta_args(image=PRODUCT):
    """--clock arguments of the timing analysis of the decoded bitstream, by the net name behind
    each global buffer; the core clock at CORE_SIGNOFF_NS"""
    out = {pre: net for _, pre, net in clock_params.GCLKS}
    return ["--clock %s=%.6g" % (out[net], analysis_mhz(net, mhz)) for _, _, net, mhz in image.plls] + ["--clock %s=%.6g" % c for c in pin_clocks(image)]


if __name__ == "__main__":
    restore = sys.argv[2:] == ["restore"]
    what = sys.argv[1] if len(sys.argv) == 2 or restore else ""
    image = RESTORE if restore else PRODUCT
    text = {"sdc": lambda: sdc(image), "sta": lambda: " ".join(sta_args(image)) + "\n", "hold_min": lambda: "%.3f\n" % HOLD_SLACK_MIN_NS,
            "pll_fin": lambda: ",".join("%s=%s" % (pll, p["FIN"]) for pll, p in PLLS.items()) + "\n",
            # the PLL output whose critical path the log of place and route shows
            "main_clock": lambda: _PRE[_DOMAIN_NET["lcd" if restore else "core"]] + "\n"}
    if what not in text:
        sys.exit("usage: python3 -m common.clock_table sdc|sta|hold_min|pll_fin|main_clock [restore]")
    sys.stdout.write(text[what]())
