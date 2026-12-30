#!/usr/bin/env python3
"""The clock crossings of the board as arguments for the timing analysis and cross_bound.py (pnr.sh).
    python3 fpga/common/flow/cross_specs.py sta_domains.json hds.v [restore]
Reads the rows CROSSINGS of the board package (fpga/boards/<board>/crossings.py, env HDS_BOARD), the
clock names that pll_post.py found (sta_domains.json) and the routed netlist. The pads of PAD_CLOCKS
(same file of the board) must be on the clock named there. Prints three lines:
"clock NET=MHZ", "cross --cross A=B ...", "specs A=B:RULE ...". A clock that is not found, a pad
on another clock or a row EDGE_BETWEEN or FALLING_EDGE whose clocks are no such pair: a line CROSS_SPECS FAIL on
stderr, exit 1, no output (exit 2 = usage)."""
import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path[:0] = [HERE, os.path.join(HERE, "..", "..")]
from boards import BOARD, NAME, crossing  # noqa: E402
from common import clock_table  # noqa: E402
from nwe_hold import read_netlist  # noqa: E402
from pad_only_clocks import CLOCK_PINS, PORT_PINS  # noqa: E402

# the restore image has no PLL0 and no core clock, on any board
RESTORE_CROSSINGS = (crossing.Crossing("ref", "lcd", crossing.FIRST_STAGE_REQUIRED),)
SYNC = {crossing.FIRST_STAGE: "sync", crossing.FIRST_STAGE_REQUIRED: "sync+", crossing.RESET_ONLY: "reset"}


class Missing(Exception):
    pass


def report_name(domain):
    """name of the domain in sta_domains.json"""
    return "clk_in" if domain == "ref" else clock_table.domain_short_name(domain)


def clock_net(domain, domains, netlist):
    """the net of the clock in the routed design; domains = sta_domains.json"""
    name = report_name(domain)
    for candidate in domains.get(name, ()):
        if "(%s)" % candidate in netlist:
            return candidate
    raise Missing("clock %s (%s): no net in the routed design" % (domain, name))


def pad_clock(cells, ports):
    """the one clock net of the pad registers of these ports: a clock without a register in the
    fabric has no name in sta_domains.json"""
    clocks = {}
    for port in ports:
        pads = [pins for kind, pins in cells.values() if kind == "EG_PHY_PAD" and port in map(pins.get, PORT_PINS)]
        if len(pads) != 1:
            raise Missing("port %s: %d pads in the routed design, one expected" % (port, len(pads)))
        nets = sorted({pads[0][pin] for pin in CLOCK_PINS if pin in pads[0]})
        if len(nets) != 1:
            raise Missing("pad of %s has %s, one clock expected" % (port, "the clocks " + " ".join(nets) if nets else "no clock"))
        clocks[port] = nets[0]
    if len(set(clocks.values())) != 1:
        raise Missing("pads on different clocks: %s" % ", ".join("%s on %s" % item for item in clocks.items()))
    return clocks[ports[0]]


def spec(row, launch, capture):
    """the argument of cross_bound.py for one row"""
    if row.rule == crossing.TWO_PERIODS:
        rule = "%.6g" % (1000 / clock_table.DOMAIN_MHZ[row.capture])
    elif row.rule == crossing.EDGE_BETWEEN:
        rule = "between%.6g~%.6g" % clock_table.edge_window(row.launch, row.capture)
    elif row.rule == crossing.FALLING_EDGE:
        rule = "fall%.6g~%.6g" % clock_table.edge_window(row.capture, row.launch)
    else:
        rule = SYNC.get(row.rule) or "%.6g" % (row.rule / 2)         # cross_bound.py allows 2 periods
    count = "" if row.paths is None else "/%d" % row.paths
    return "%s=%s:%s%s%s" % (launch, capture, rule, count, "@" + ",".join(row.resets) if row.resets else "")


def arguments(rows, pad_clocks, domains, netlist):
    """the three lines; Missing when a clock has no net in the netlist or a pad is on another clock"""
    cells = read_netlist(netlist)

    def net(domain):
        return clock_net(domain, domains, netlist)

    for domain, ports in pad_clocks.items():
        clock = pad_clock(cells, ports)
        if clock != net(domain):
            raise Missing("pads %s to %s on %s, not on %s (%s)" % (ports[0], ports[-1], clock, net(domain), domain))
    def capture(row):
        """a clock whose only loads are pads has no name in sta_domains.json: read at the pads it resets"""
        pads_only = row.rule == crossing.RESET_ONLY and report_name(row.capture) not in domains
        return pad_clock(cells, row.resets) if pads_only else net(row.capture)

    pairs = list(zip([net(row.launch) for row in rows], [capture(row) for row in rows]))
    timed = "lcd" if rows is RESTORE_CROSSINGS else "core"
    return ["clock %s=%.6g" % (net(timed), clock_table.DOMAIN_MHZ[timed]),
            "cross " + " ".join("--cross %s=%s" % pair for pair in pairs),
            "specs " + " ".join(spec(row, *pair) for row, pair in zip(rows, pairs))]


def main(domains_path, netlist_path, restore):
    rows, pad_clocks = BOARD.crossings.CROSSINGS, BOARD.crossings.PAD_CLOCKS
    if restore:
        print("PNR check not asked of the restore image: crossings %s (no PLL0, no core clock)" % ", ".join(
            "%s to %s" % (report_name(row.launch), report_name(row.capture)) for row in rows
            if (row.launch, row.capture) not in {r[:2] for r in RESTORE_CROSSINGS}), file=sys.stderr)
        rows, pad_clocks = RESTORE_CROSSINGS, {}
    try:
        with open(domains_path) as domains, open(netlist_path) as netlist:
            print("\n".join(arguments(rows, pad_clocks, json.load(domains), netlist.read())))
    except (Missing, OSError, ValueError) as e:
        print("CROSS_SPECS FAIL board %s: %s" % (NAME, e), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    if len(sys.argv) not in (3, 4) or sys.argv[3:] not in ([], ["restore"]):
        print(__doc__, file=sys.stderr)
        sys.exit(2)
    sys.exit(main(sys.argv[1], sys.argv[2], sys.argv[3:] == ["restore"]))
