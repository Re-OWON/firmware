#!/usr/bin/env python3
"""The paths out of the LUT RAMs of a routed design: write clock -> read output -> capture register.
prjeagle.sta.analyze lists none of them, because dec.sdf has no arc from the write clock to a read output.
    python3 fpga/common/flow/ram_paths.py DB sta_domains.json hds.v dec.sdf [restore]
DB = chip database: its timing library has the arc. Limits: one period inside one clock; between two
clocks the field ram_ns of the row in CROSSINGS of the board (env HDS_BOARD). README.md, ram_paths.py.
One line per LUT RAM and capture clock and one per failing read bit, then one line RAM_PATHS ok|FAIL per pair
of clocks, last line RAM_PATHS PASS|FAIL (exit 1; 2 = usage). Slow corner, times in ns."""
import json
import os
import re
import sys
from typing import NamedTuple

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path[:0] = [HERE, os.path.join(HERE, "..", "..")]
from boards import BOARD, NAME  # noqa: E402
from common import clock_table  # noqa: E402
from cross_specs import Missing, clock_net  # noqa: E402
from nwe_hold import CELL, INSTANCE, TRIPLE, read_netlist, read_sdf, with_bit  # noqa: E402

# HYPOTHESIS: the pin q of this arc is the read output f. The slowest read arc of the bit (address -> f) is
# added on top, which also covers a q in front of the read multiplexer. A netlist with delays from the vendor
# tool with such a RAM in it would prove it
WRITE_ARC = "slicedisram:tarc_dwt2q:slice_disram:clk:q"
OUTPUTS = ("f", "fx", "fco", "q", "p", "di", "diq", "doa", "dob", "clko")
CARRY_IN = "fci[0]"                      # fixed wire from the slice below: dec.sdf may have no route for it
# The wire is there too where a new carry chain starts above the end of another one. LUT 0 of that slice makes
# the first carry and has 0 in bits 12 to 15: a carry in is not passed on. prjeagle.sta.sdf writes no arc then
# HYPOTHESIS: carry out = carry in only where the LUT has a 1 in these bits; a netlist with delays from the
# vendor tool with a chain on top of another one would prove it
CHAIN_START = re.compile(r"\.INIT_LUTF?0\(16'h0[0-9a-fA-F]{3}\)")


class Path(NamedTuple):
    """from a net to the slowest register input of one capture clock"""
    delay: int                           # routes, logic and setup in ps
    end: str                             # instance.pin


class Design:
    def __init__(self, netlist, sdf):
        self.cells, self.timing = read_netlist(netlist), read_sdf(sdf)
        self.setup = {name: {with_bit(pin): (with_bit(clock), int(slow)) for pin, clock, _, _, slow in re.findall(
            r"\(SETUP (\S+) \(\w+ (\S+)\) %s" % TRIPLE, body)} for name, body in CELL.findall(sdf)}
        self.falling = {m.group(2) for m in INSTANCE.finditer(netlist) if 'CLKMUX("INV")' in m.group(0)}
        self.chain_starts = {m.group(2) for m in INSTANCE.finditer(netlist) if self.starts_chain(m.group(2), m.group(0))}
        self.loads, self.write_slice, self.read_slices = {}, {}, {}
        for name, (_, pins) in self.cells.items():
            for pin, net in pins.items():
                if pin.split("[")[0] not in OUTPUTS and not pin.startswith("dpram_"):
                    self.loads.setdefault(net, []).append((name, pin))
            wire = pins.get("dpram_wclk[0]")
            if wire:                     # the slice with the clock pin writes, the others are read
                if "clk[0]" in pins:
                    self.write_slice[wire] = name
                else:
                    self.read_slices.setdefault(wire, []).append(name)
        self.memo = {}

    def starts_chain(self, name, text):
        """the carry in of the slice reaches nothing: LUT 0 does not pass it on, and nobody reads the sum of bit 0"""
        pins = self.cells[name][1]
        return ('.MODE("RIPPLE")' in text and CHAIN_START.search(text) is not None and "f[0]" not in pins
                and not ("q[0]" in pins and '.REG0_SD("F")' in text))

    def route(self, name, pin):
        delay = self.timing.get(name, ({}, {}, {}))[0].get(pin)
        if delay is None and pin != CARRY_IN:
            raise Missing("no route delay for %s.%s" % (name, pin))
        return delay[1] if delay else 0

    def paths(self, net):
        """(capture clock net, clock tree delay of the register) -> Path"""
        if net in self.memo:
            if self.memo[net] is None:
                raise Missing("combinational loop at net %s" % net)
            return self.memo[net]
        self.memo[net] = None
        found = {}
        for name, pin in self.loads.get(net, ()):
            route, timed = self.route(name, pin), False
            if pin in self.setup.get(name, {}):
                clock, setup = self.setup[name][pin]
                if name in self.falling:
                    raise Missing("%s.%s captures at the falling edge" % (name, pin))
                self.keep(found, (self.cells[name][1][clock], self.route(name, clock)), Path(route + setup, "%s.%s" % (name, pin)))
                timed = True
            for output, arcs in self.timing.get(name, ({}, {}, {}))[1].items():
                if pin in arcs:
                    timed = True         # an output without a net feeds nothing
                    after = self.paths(self.cells[name][1][output]) if output in self.cells[name][1] else {}
                    for key, path in after.items():
                        self.keep(found, key, Path(route + arcs[pin][1] + path.delay, path.end))
            if not timed and not (pin == CARRY_IN and name in self.chain_starts):
                raise Missing("%s.%s has neither a setup time nor a delay to an output" % (name, pin))
        self.memo[net] = found
        return found

    @staticmethod
    def keep(found, key, path):
        found[key] = max(found.get(key, path), path)


def period_limits(domains, netlist):
    """(clock net, the same net) -> one period in ns, for each clock of the board in the design"""
    limits = {}
    for domain, mhz in clock_table.DOMAIN_MHZ.items():
        try:
            net = clock_net(domain, domains, netlist)
        except Missing:
            continue                     # a RAM on it has no limit then, and fails
        limits[net, net] = clock_table.CORE_SIGNOFF_NS if domain == "core" else 1000 / mhz
    return limits


def judge(design, limits, required, write_arc):
    """report lines, verdict last. limits: (write clock, capture clock) -> ns; required: pairs that must have a path"""
    lines, pairs, bad = [], {}, 0
    for wire in sorted(set(design.write_slice) | set(design.read_slices)):
        writer, readers = design.write_slice.get(wire), design.read_slices.get(wire, [])
        if writer is None or not readers:
            lines.append("FAIL %s: %s" % (writer or readers[0], "a write side without a read side" if writer else "no write side"))
            bad += 1
            continue
        worst = {}
        for name, pin in ((name, pin) for name in readers for pin in sorted(design.cells[name][1]) if pin.startswith("f[")):
            bit = "%s.%s (%s)" % (name, pin, design.cells[name][1][pin])
            try:
                if writer in design.falling:
                    raise Missing("%s writes at the falling edge" % writer)
                launch, tree = design.cells[writer][1]["clk[0]"], design.route(writer, "clk[0]")
                read = max((slow for _, slow in design.timing[name][1].get(pin, {}).values()), default=None)
                if read is None:
                    raise Missing("no read delay")
                paths = design.paths(design.cells[name][1][pin])
                if not paths:
                    raise Missing("no capture register")
            except Missing as e:
                lines.append("FAIL %s: %s" % (bit, e))
                bad += 1
                design.memo = {net: found for net, found in design.memo.items() if found is not None}
                continue
            for (capture, capture_tree), path in paths.items():
                skew = max(0, tree - capture_tree)       # a capture tree that is later gives no credit
                delay = (skew + write_arc + read + path.delay) / 1000
                text = "%.3f ns = clock trees %.3f + write %.3f + read (HYPOTHESIS) %.3f + to the register %.3f, %s -> %s" % (
                    delay, skew / 1000, write_arc / 1000, read / 1000, path.delay / 1000, bit, path.end)
                limit = limits.get((launch, capture))
                pair = pairs.setdefault((launch, capture), [set(), set(), 0, 0, ""])
                pair[0].add(writer)
                pair[1].add(bit)
                if limit is None or delay > limit:
                    lines.append("FAIL %s -> %s: %s" % (launch, capture, text))
                    pair[2] += 1
                if delay > pair[3]:
                    pair[3:] = delay, text
                worst[launch, capture] = max(worst.get((launch, capture), (0, "")), (delay, text))
        lines += ["RAM %s %s -> %s: %s" % (writer, launch, capture, text) for (launch, capture), (_, text) in sorted(worst.items())]
    for pair in sorted(set(pairs) | required):
        if pair not in pairs:
            lines.append("RAM_PATHS FAIL %s -> %s: the board has a row for it, the design no LUT RAM" % pair)
            bad += 1
            continue
        rams, bits, failed, delay, text = pairs[pair]
        limit = limits.get(pair)
        bad += failed
        lines.append("RAM_PATHS %s %s -> %s: %d LUT RAMs, %d bits, %s; worst %s" % (
            "FAIL" if failed else "ok", *pair, len(rams), len(bits),
            "no limit: neither one clock of the board nor a row with ram_ns" if limit is None
            else "limit %.3f ns, margin %.3f" % (limit, limit - delay), text))
    lines.append("RAM_PATHS %s" % ("FAIL" if bad else "PASS"))
    return lines


def main(database, domains_path, netlist_path, sdf_path, restore):
    try:
        with open(os.path.join(database, "timing", "timinglib.json")) as library:
            write_arc = max(json.load(library)["cells"][WRITE_ARC]["value"])
        with open(domains_path) as f, open(netlist_path) as g, open(sdf_path) as h:
            domains, netlist, design = json.load(f), g.read(), None
            design = Design(netlist, h.read())
        limits, required = period_limits(domains, netlist), set()
        for row in () if restore else BOARD.crossings.CROSSINGS:
            if row.ram_ns is not None:
                pair = tuple(clock_net(domain, domains, netlist) for domain in (row.launch, row.capture))
                limits[pair] = row.ram_ns
                required.add(pair)
    except (Missing, OSError, ValueError, KeyError) as e:
        print("RAM_PATHS FAIL board %s: %s %s" % (NAME, type(e).__name__, e))
        return 1
    if not design.write_slice and not restore:
        print("RAM_PATHS FAIL board %s: no LUT RAM in the design" % NAME)
        return 1
    lines = judge(design, limits, required, write_arc)
    print("\n".join(lines))
    return 0 if lines[-1] == "RAM_PATHS PASS" else 1


if __name__ == "__main__":
    if len(sys.argv) not in (5, 6) or sys.argv[5:] not in ([], ["restore"]):
        print(__doc__, file=sys.stderr)
        sys.exit(2)
    sys.setrecursionlimit(20000)         # one level per LUT or carry stage of a path
    sys.exit(main(*sys.argv[1:5], sys.argv[5:] == ["restore"]))
