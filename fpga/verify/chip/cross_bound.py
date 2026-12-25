#!/usr/bin/env python3
"""Bound of the clock crossings on a routed design (fpga/hds307s/cdc.py: handover_words, pulse_to, cross_flag).
Two kinds of pair, one spec each:
  LAUNCH=CAPTURE:PERIOD  every path from a register of the launch clock to a register of the capture clock must arrive
                         within 2 periods of the capture clock (PERIOD in ns). A pair without a path = FAIL. For
                         CORE=LCD these are the held words with their index and the request toggle, for CORE=PS the
                         capture phase beside its load pulse, that pulse and the control bits of the ADC clock pads.
  LAUNCH=CAPTURE:sync    every path ends in the first stage of a synchronizer: the capture pin is the direct register
                         input mi of a slice, its data net is the output q of a register, and every load of the capture
                         register's output is the mi pin of a register on the capture clock (the second stage). A pair
                         without a path passes (the clock name has to occur in the netlist, else FAIL).
  LAUNCH=CAPTURE:sync+   as sync, but a pair without a path = FAIL: for a pair the design always has (LCD=CORE: the
                         request flags of cdc.py cross_flag), so a cut or empty analysis text is no PASS.
Not judged here: the route between the flip-flops of one synchronizer. Both have the receiving clock, so it is a path
inside that clock and must arrive within one period of it: the clock constraints made from clock_table.py, which cover
every clock, and the setup result of the static timing analysis of the same routed design (sta.tsv there).
Input = the text that prjeagle.sta.analyze prints with --cross, and the netlist it ran on (NET names of the clocks:
clock_map.tsv of the pre-flash STA, sta_domains.json of the build run):
    python3 -m prjeagle.sta.analyze --db DB hds.v dec.sdf --clock ... --cross CORE=LCD --cross LCD=CORE > cross.txt
    python3 fpga/verify/chip/cross_bound.py cross.txt hds.v CORE=LCD:154 LCD=CORE:sync
Prints one line per pair and every failing path; last line CROSS_BOUND PASS|FAIL. Exit 0 = PASS, 1 = FAIL, 2 = usage."""
import collections
import re
import sys

from nwe_hold import read_netlist

LINE = re.compile(r"^CROSS (\S+) -> (\S+)\s+(\S+)\s+(\S+)\s+d (\S+) .*? delta (-?[\d.]+)")


def synchronizer_loads(cells):
    """net -> [(instance, pin)] of its loads, net -> (instance, pin) of its register output driver"""
    loads, drivers = collections.defaultdict(list), {}
    for name, (_kind, pins) in cells.items():
        for pin, net in pins.items():
            if pin.startswith("q["):
                drivers[net] = (name, pin)
            else:
                loads[net].append((name, pin))
    return loads, drivers


def first_stage_problem(netlist, instance, pin, data_net, clock):
    """"" when the path ends in the first stage of a synchronizer, else why not"""
    cells, loads, drivers = netlist
    if not pin.startswith("mi["):
        return "capture pin %s is not the direct register input mi" % pin
    if data_net not in drivers:
        return "data net %s is not a register output" % data_net
    out = cells[instance][1].get("q[%s" % pin[3:])
    if out is None or not loads[out]:
        return "register output unused or missing"
    for name, load_pin in loads[out]:
        if not load_pin.startswith("mi[") or cells[name][1].get("clk[0]") != clock:
            return "output %s also loads %s.%s, not a register input on %s" % (
                out, name, load_pin, clock)
    return ""


def main(path, netlist_path, specs):
    text = open(netlist_path).read()
    cells = read_netlist(text)
    netlist = (cells,) + synchronizer_loads(cells)
    worst, over, limit, sync, needed = {}, [], {}, set(), set()
    for spec in specs:
        pair, bound = spec.rsplit(":", 1)
        key = tuple(pair.split("=", 1))
        if bound in ("sync", "sync+"):
            sync.add(key)
            if bound == "sync+":
                needed.add(key)
        else:
            limit[key] = 2 * float(bound)
        for net in key:
            if not re.search(r"\(%s\)" % re.escape(net), text):
                over.append("FAIL %s: clock net %s is not in %s" % (pair, net, netlist_path))
    count = collections.Counter()
    for line in open(path):
        hit = LINE.match(line)
        if not hit or hit.group(1, 2) not in set(limit) | sync:
            continue
        pair, delay = hit.group(1, 2), float(hit.group(6))
        end = "%s.%s net %s" % hit.group(3, 4, 5)
        count[pair] += 1
        if pair in sync:
            why = first_stage_problem(netlist, hit.group(3), hit.group(4), hit.group(5), pair[1])
            if why:
                over.append("FAIL %s -> %s: %s at %s" % (*pair, why, end))
            continue
        slowest = worst.get(pair, (float("-inf"), ""))
        worst[pair] = max(slowest, (delay, end))
        if delay > limit[pair]:
            over.append("FAIL %s -> %s: %.3f ns > %.1f ns at %s" % (*pair, delay, limit[pair], end))
    for pair, ns in limit.items():
        if pair in worst:
            print("%s -> %s: %d paths, slowest %.3f ns of %.1f ns, %s"
                  % (*pair, count[pair], worst[pair][0], ns, worst[pair][1]))
        else:
            over.append("FAIL %s -> %s: no path in %s" % (*pair, path))
    for pair in sorted(sync):
        print("%s -> %s: %d paths, each ends in the first stage of a synchronizer"
              % (*pair, count[pair]))
        if pair in needed and not count[pair]:
            over.append("FAIL %s -> %s: no path in %s" % (*pair, path))
    print("\n".join(over + ["CROSS_BOUND %s" % ("FAIL" if over or not (limit or sync) else "PASS")]))
    return 1 if over or not (limit or sync) else 0


if __name__ == "__main__":
    if len(sys.argv) < 4:
        sys.exit(__doc__)
    sys.exit(main(sys.argv[1], sys.argv[2], sys.argv[3:]))
