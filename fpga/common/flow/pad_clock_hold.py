#!/usr/bin/env python3
"""Hold at the pad output registers of a clock without a register in the fabric, for p14m2_hold.sh. The rule: flow/README.md.
    python3 fpga/common/flow/pad_clock_hold.py hds_thru.v pad_clocks.json cross_specs.txt
pad_clocks.json: the clocks that pll_post.py found; cross_specs.txt: the crossings that cross_bound.py judged on this run.
Every input of such a pad is a constant or the reset that the board declares (RESET_ONLY in crossings.py): then a line
"clock NET=MHZ" puts the clock into the list of the analysis. Else PAD CLOCK FAIL, exit 1 (2 = usage). A clock that is not
in pad_clocks.json gives no line, and the analysis ends with HOLD VOID."""
import json
import re
import sys

from cross_bound import read_spec
from nwe_hold import INSTANCE, PIN, is_net, read_netlist
from pad_only_clocks import CLOCK_PINS, PORT_PINS, loads

CONSTANT = re.compile(r"1'b[01]$")
OUTPUT_PINS = ("di", "diq")              # pins that the pad cell drives
RELEASE = ("released near a clock edge, the output starts at this edge or the next one and its first pulse may be short; "
           "with constant data the pulses after it are the same")


def inputs(netlist, pad):
    """(pin with bit, value) of the inputs of a pad cell without its clocks and its port"""
    body = next(body for _, name, body in INSTANCE.findall(netlist) if name == pad)
    for pin, value in PIN.findall(body):
        for index, bit in enumerate([bit.strip() for bit in value.strip("{} \n").split(",")][::-1]):
            if pin not in OUTPUT_PINS and "%s[%d]" % (pin, index) not in (*CLOCK_PINS, *PORT_PINS):
                yield "%s[%d]" % (pin, index), bit


def reset_launch(cells, net):
    """the clock of the register that drives the net, None: no register of a slice drives it"""
    for kind, pins in cells.values():
        if kind.endswith("SLICE") and net in (pins.get("q[0]"), pins.get("q[1]")):
            return pins.get("clk[0]")
    return None


def judge_pad(netlist, cells, pad, clock, resets):
    """(texts, faults) of the inputs of one pad; resets = (launch clock, port) of the declared crossings"""
    port = next((cells[pad][1][pin] for pin in PORT_PINS if pin in cells[pad][1]), pad)
    constant, texts, faults = [], [], []
    for pin, value in inputs(netlist, pad):
        launch = reset_launch(cells, value) if pin == "rst[0]" and is_net(value) else None
        if CONSTANT.match(value):
            constant.append("%s=%s" % (pin, value[-1]))
        elif launch and (launch, port) in resets:
            texts.append("%s (%s) rst from %s, a register of %s, declared crossing: %s" % (port, pad, value, launch, RELEASE))
        else:
            faults.append("%s: %s (%s) %s is %s%s: no constant and no declared reset" % (
                clock, port, pad, pin, value or "open", " from a register of %s" % launch if launch else ""))
    return ["%s (%s) constant: %s" % (port, pad, " ".join(constant))] + texts, faults


def judge(netlist, clock, specs):
    """(texts, faults) of one clock net; no text and no fault: it has no output register"""
    cells = read_netlist(netlist)
    found = loads(cells, netlist, clock)
    if not any(kind == "EG_PHY_PAD" and "OUT" in CLOCK_PINS.get(pin, ()) for _, kind, pin in found):
        return [], []
    resets = {(pair.launch, port) for pair in specs if pair.capture == clock and pair.rule == "reset" for port in pair.resets}
    texts, faults = [], []
    for name, kind, pin in found:
        if kind != "EG_PHY_PAD" or pin not in CLOCK_PINS:
            faults.append("%s: load %s %s.%s is no pad register" % (clock, kind, name, pin))
            continue
        more, wrong = judge_pad(netlist, cells, name, clock, resets)
        texts += more
        faults += wrong
    return texts, faults


def main(netlist_file, clocks_file, specs_file):
    netlist, failed = open(netlist_file).read(), False
    specs = [read_spec(spec) for line in open(specs_file) if line.startswith("specs ") for spec in line.split()[1:]]
    for domain, rates in sorted(json.load(open(clocks_file)).items()):
        for clock, mhz in rates.items():
            texts, faults = judge(netlist, clock, specs)
            for text in texts:
                print("PAD CLOCK %s (%s): %s" % (clock, domain, text))
            for fault in faults:
                print("PAD CLOCK FAIL " + fault)
            if texts and not faults:
                print("clock %s=%s" % (clock, mhz))
            failed |= bool(faults)
    return 1 if failed else 0


if __name__ == "__main__":
    if len(sys.argv) != 4:
        sys.exit(print(__doc__, file=sys.stderr) or 2)
    sys.exit(main(*sys.argv[1:]))
