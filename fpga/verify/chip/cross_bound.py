#!/usr/bin/env python3
"""Bound of the held-bus clock crossings (fpga/hds307s/cdc.py handover_words, pulse_to) on a routed design: every path from
the core clock to a register of the lcd or ps clock must arrive within 2 periods of that clock.
There is no list of path names: the check takes every path of a clock pair. For CORE=LCD these are the held words with
their index and the request toggle. For CORE=PS they are the capture phase beside its load pulse, that pulse, and the control bits of the ADC clock pads.
Not judged here: the route between the flip-flops of one synchronizer. Both have the receiving clock, so it is a path inside
that clock and must arrive within one period of it: the clock constraints made from clock_table.py, which cover every clock,
and the setup result of the static timing analysis of the same routed design (sta.tsv there).
Input = the text that prjeagle.sta.analyze prints with --cross, on the files the pre-flash STA script leaves in its output directory
(NET names of the clocks: clock_map.tsv there):
    python3 -m prjeagle.sta.analyze --db DB hds.v dec.sdf --clock ... --cross CORE=LCD --cross CORE=PS > cross.txt
    python3 fpga/verify/chip/cross_bound.py cross.txt CORE=LCD:154 CORE=PS:8
The number is the period of the receiving clock in ns. Last line CROSS_BOUND PASS|FAIL; a pair without a path = FAIL."""
import re
import sys

LINE = re.compile(r"^CROSS (\S+) -> (\S+)\s+(\S+)\s+(\S+)\s+d (\S+) .*? delta (-?[\d.]+)")


def main(path, specs):
    worst, over = {}, []
    limit = {}
    for spec in specs:
        pair, period = spec.rsplit(":", 1)
        limit[tuple(pair.split("=", 1))] = 2 * float(period)
    for line in open(path):
        hit = LINE.match(line)
        if not hit or hit.group(1, 2) not in limit:
            continue
        pair, delay = hit.group(1, 2), float(hit.group(6))
        end = "%s.%s net %s" % hit.group(3, 4, 5)
        count, slowest, _ = worst.get(pair, (0, float("-inf"), ""))
        worst[pair] = (count + 1,) + max((slowest, worst.get(pair, (0, 0, ""))[2]), (delay, end))
        if delay > limit[pair]:
            over.append("FAIL %s -> %s: %.3f ns > %.1f ns at %s" % (*pair, delay, limit[pair], end))
    for pair, ns in limit.items():
        if pair in worst:
            print("%s -> %s: %d paths, slowest %.3f ns of %.1f ns, %s" % (*pair, worst[pair][0], worst[pair][1], ns, worst[pair][2]))
        else:
            over.append("FAIL %s -> %s: no path in %s" % (*pair, path))
    print("\n".join(over + ["CROSS_BOUND %s" % ("FAIL" if over or not limit else "PASS")]))
    return 1 if over or not limit else 0


if __name__ == "__main__":
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    sys.exit(main(sys.argv[1], sys.argv[2:]))
