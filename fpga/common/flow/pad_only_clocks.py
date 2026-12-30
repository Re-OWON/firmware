#!/usr/bin/env python3
"""The rule of pll_post.py for a clock without an endpoint in the fabric table: it passes only if it
feeds a pad register, every load of its net is a clock pin of a pad register or the feedback of the PLL
that makes the clock, and the pad report (io.txt = prjeagle.sta.analyze --io .) has a line for each of
these registers. The rule is one for all boards."""
import re

from nwe_hold import read_netlist

# pins of a pad cell that carry the port of the chip
PORT_PINS = ("ipad[0]", "opad[0]", "bpad[0]")
# clock pins of a pad cell, as the decoded netlist names them -> direction of the registers behind it
# ("clk" is the shared pin of input and output registers)
CLOCK_PINS = {"isclk[0]": ("IN",), "osclk[0]": ("OUT",), "clk[0]": ("IN", "OUT")}
DRIVER_PINS = {("EG_PHY_GCLK", "clko[0]")} | {("EG_PHY_PLL", "clkc[%d]" % n) for n in range(5)}
IN_LINE = re.compile(r"^IOREG IN +\S+ +(\S+) clk (\S+) edges (\S+) .*window at clock root: setup (-?[\d.]+) hold (-?[\d.]+)", re.M)
EDGES_LINE = re.compile(r"^IOREG EDGES +\S+ +(\S+) clk (\S+) rise setup (-?[\d.]+) hold (-?[\d.]+) fall setup (-?[\d.]+) "
                        r"hold (-?[\d.]+) shared by \d+ registers: band ([\d.]+) in (\S+)$", re.M)
EDGES_VOID = re.compile(r"^IOREG EDGES VOID \S+ +(\S+) clk (\S+): (.+)$", re.M)
OUT_LINE = re.compile(r"^ *\d+ OUT +(\S+) +opad from (\S+) \(output register\) +arrival +(-?[\d.]+) ns", re.M)


def pin_nets(netlist, pin):
    """the nets that the pad of a pin of the chip drives, before a global buffer behind it"""
    return re.findall(r"\.di\((pad_\w+?_di)(?:_pre)?\),\s*\.ipad\(%s\)" % pin, netlist)


def only_references(netlist, net):
    """the number of PLL reference inputs on a net from a pad; 0 if it has any other load, or none"""
    # cell inputs: without the output that drives the net (the pad, or the buffer behind it)
    inputs = len(re.findall(r"\(%s\)" % net, netlist)) - 1
    references = len(re.findall(r"\.refclk\(%s\)" % net, netlist))
    return references if inputs == references else 0


def windows(report):
    """(pad, clock net) -> (edges, setup, hold) of every input window, ns at the clock root"""
    return {(pad, net): (edges, float(setup), float(hold)) for pad, net, edges, setup, hold in IN_LINE.findall(report)}


def edge_windows(report):
    """({(pad, clock net): (setup, hold, clock net, band, shared clock pieces)}, {(pad, clock net): reason}) of
    the registers at both clock edges, ns: setup and hold are the worst of the rising and the falling
    data edge and contain the band; the second has the registers that the tool gives no window"""
    edges = {}
    for pad, net, *numbers, pieces in EDGES_LINE.findall(report):
        rise_setup, rise_hold, fall_setup, fall_hold, band = map(float, numbers)
        edges[pad, net] = (max(rise_setup, fall_setup), max(rise_hold, fall_hold), net, band, pieces)
    return edges, {(pad, net): reason for pad, net, reason in EDGES_VOID.findall(report)}


def loads(cells, netlist, net):
    """(instance, cell type, pin) of every cell input on the net. A place of the net that is no cell
    pin (an assignment, a port) stands in the list with the type "text": it is no pad register"""
    pins = [(name, kind, pin) for name, (kind, used) in cells.items() for pin, n in used.items() if n == net]
    declared = len(re.findall(r"^\s*wire %s;" % net, netlist, re.M))
    other = len(re.findall(r"\b%s\b" % net, netlist)) - declared - len(pins)
    return [p for p in pins if p[1:] not in DRIVER_PINS] + [(net, "text", "outside of a cell")] * other


def own_feedback(cells, net, name, pin):
    """True for the feedback pin of a PLL that makes the clock on the net itself, directly or through a
    global buffer: the one load that sets the phase of the clock and stores nothing with it"""
    kind, pins = cells.get(name, ("", {}))
    if (kind, pin) != ("EG_PHY_PLL", "fbclk[0]"):
        return False
    made = {pins.get("clkc[%d]" % n) for n in range(5)}
    buffered = {used.get("clki[0]") for kind, used in cells.values() if kind == "EG_PHY_GCLK" and used.get("clko[0]") == net}
    return bool(made & (buffered | {net}))


def judge(netlist, domain, names, report, lanes=False):
    """(lines, faults) of a clock domain without an endpoint; names = its possible net names, lanes =
    lane_windows.py judges its input windows"""
    cells = read_netlist(netlist)
    found = [(net, *pin) for net in names for pin in loads(cells, netlist, net)]
    if not found:
        return [], ["%s: its net (names %s) has no load in hds.v" % (domain, names)]
    registers = [load for load in found if not own_feedback(cells, load[0], load[1], load[3])]
    alien = ["%s %s.%s" % (kind, name, pin) for _, name, kind, pin in registers if kind != "EG_PHY_PAD" or pin not in CLOCK_PINS]
    if alien:
        return [], ["%s: %d of %d loads are no clock pin of a pad register (first: %s)" % (domain, len(alien), len(found), alien[0])]
    if not registers:
        return [], ["%s: its net feeds the feedback of its PLL and no pad register" % domain]
    seen = windows(report)
    outputs = {(ball, net): float(arrival) for ball, net, arrival in OUT_LINE.findall(report)}
    faults, inputs, driven = [], [], {}
    for net, name, _, pin in registers:
        pins = cells[name][1]
        ball = pins.get("opad[0]") or pins.get("bpad[0]")
        window = seen.get((name, net)) if "IN" in CLOCK_PINS[pin] else None
        output = "OUT" in CLOCK_PINS[pin] and (ball, net) in outputs
        if window is None and not output:
            faults.append("%s: pad register %s.%s (clock %s) has no line in the pad report" % (domain, name, pin, net))
        inputs += [window[1:]] if window else []
        if output:
            driven[ball] = outputs[ball, net]
    if faults:
        return [], faults
    feedback = " beside the feedback of its PLL" if len(found) > len(registers) else ""
    lines = ["PLL INFO domain %s: %d loads%s, all clock pins of pad registers, no register in the fabric -> no STA endpoint; "
             "pad report: %d input windows, %d outputs" % (domain, len(registers), feedback, len(inputs), len(driven))]
    if inputs and not lanes:
        lines.append("PLL INFO domain %s: input windows at the clock root: setup %.3f..%.3f hold %.3f..%.3f ns: NOT JUDGED, the flow "
                     "has no arrival time of the data at the balls" % (
                         domain, min(s for s, _ in inputs), max(s for s, _ in inputs), min(h for _, h in inputs), max(h for _, h in inputs)))
    if len(driven) > 1:
        lines.append("PLL INFO domain %s: outputs %s: difference %.3f ns: NOT JUDGED, it shifts the clock inputs of the converter "
                     "against each other and no limit is known" % (
                         domain, ", ".join("%s %.3f" % ball for ball in sorted(driven.items())), max(driven.values()) - min(driven.values())))
    return lines, []
