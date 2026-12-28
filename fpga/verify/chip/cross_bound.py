#!/usr/bin/env python3
"""Bound of the clock crossings on a routed design: the handover, pulse and flag cells of the design
package (hds307s.cdc) rely on it. One spec per pair LAUNCH=CAPTURE:PERIOD (every path arrives within
2 capture periods, PERIOD in ns, a pair without a path fails), :sync (every path ends in a
synchroniser first stage) or :sync+ (as :sync, a pair without a path fails). Input: the --cross text
of prjeagle.sta.analyze and the netlist it ran on:
    python3 fpga/verify/chip/cross_bound.py cross.txt hds.v CORE=LCD:154 LCD=CORE:sync
Prints one line per pair and every failing path; last line CROSS_BOUND PASS|FAIL (exit 2 = usage).
What each spec requires and what is not judged: chip/README.md."""
import collections
import re
import sys

from nwe_hold import read_netlist

LINE = re.compile(r"^CROSS (\S+) -> (\S+)\s+(\S+)\s+(\S+)\s+d (\S+) .*? delta (-?[\d.]+)")


def synchronizer_loads(cells):
    """net -> [(instance, pin)] of its loads, net -> (instance, pin) of its register output
    driver"""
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
