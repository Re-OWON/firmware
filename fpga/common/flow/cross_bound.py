#!/usr/bin/env python3
"""Bound of the clock crossings on a routed design: the handover, pulse and flag cells of the design
package (common.cdc) rely on it. Input: the --cross text of prjeagle.sta.analyze, the netlist and the
delay file it ran on, and one spec per pair, LAUNCH=CAPTURE:RULE[/COUNT][@NAME,...] (cross_specs.py
makes them); the delay file is read for the rules `between` and `fall` only:
    python3 fpga/common/flow/cross_bound.py cross.txt hds.v dec.sdf CORE=LCD:154 LCD=CORE:sync
Prints one line per pair and every failing path; last line CROSS_BOUND PASS|FAIL (exit 1 = FAIL, 2 =
usage). The rules, COUNT, the reset pins @NAME and what is not judged: flow/README.md."""
import collections
import functools
import re
import sys
from typing import NamedTuple

from nwe_hold import read_netlist, read_sdf, read_setup, with_bit
from pad_only_clocks import CLOCK_PINS, PORT_PINS

LINE = re.compile(r"^CROSS (\S+) -> (\S+)\s+(\S+)\s+(\S+)\s+d (\S+) .*? delta (-?[\d.]+)( neg)?(?:\s+min delta (\S+))?")
NUMBER = r"\d+(?:\.\d+)?"
SPEC = re.compile(r"([^=:]+)=([^=:]+):(sync\+?|reset|(?:between|fall)%s~%s|%s)(?:/(\d+))?(?:@([\w,]+))?$" % (NUMBER, NUMBER, NUMBER))
PAD = re.compile(r"\n  EG_PHY_PAD\s*#\(([^;]*?)\)\s+(\S+) \(")
# reset switches of a pad cell for the registers of its directions; "0" = the reset pin does nothing
RESET_SWITCH = re.compile(r'\.(?:IN|OUT)RSTMUX\("(\w+)"\)')
# a slice whose registers load at every clock edge, whatever is at its enable pin
ALWAYS_LOADED = re.compile(r'\n  EG_PHY_[LM]SLICE\s*#\([^;]*?\.CEMUX\("[01]"\)[^;]*?\)\s+(\S+) \(')
EDGE_RULES = ("between", "fall")


class Pair(NamedTuple):
    launch: str
    capture: str
    rule: str                # sync, sync+, reset, between, fall or "" (limit)
    limit: float | None      # ns; of between and fall what each side of the capture edge has
    count: int | None        # end points beside the reset pins
    resets: tuple            # ports of pad registers, "pll" = the PLL of the capture clock

    def __str__(self):
        return "%s -> %s" % (self.launch, self.capture)


class Path(NamedTuple):
    instance: str
    pin: str
    net: str
    delay: float             # ns after the capture clock, both at their latest
    falling: bool = False    # the end point takes its data at the falling edge
    early: float = float("nan")              # ns after the capture clock, both at their earliest

    def __str__(self):
        return "%s.%s net %s" % self[:3]


def read_spec(text):
    hit = SPEC.match(text)
    if not hit:
        sys.exit("cross_bound.py: spec %r is not LAUNCH=CAPTURE:RULE[/COUNT][@NAME,...]" % text)
    launch, capture, rule, count, names = hit.groups()
    for kind in EDGE_RULES:
        if rule.startswith(kind):
            period, apart = map(float, rule[len(kind):].split("~"))
            return Pair(launch, capture, kind, (period if kind == "between" else period / 2) - apart,
                        None if count is None else int(count), tuple(names.split(",")) if names else ())
    timed = rule[0].isdigit()
    return Pair(launch, capture, "" if timed else rule, 2 * float(rule) if timed else None,
                None if count is None else int(count), tuple(names.split(",")) if names else ())


class Netlist:
    def __init__(self, text):
        self.text, self.cells = text, read_netlist(text)
        self.loads, self.drivers = collections.defaultdict(list), {}     # drivers: register outputs
        self.outputs = {}                                                # any other cell output
        self.reset_switches = {name: RESET_SWITCH.findall(settings) for settings, name in PAD.findall(text)}
        self.always_loaded = set(ALWAYS_LOADED.findall(text))
        for name, (_kind, pins) in self.cells.items():
            for pin, net in pins.items():
                if pin.startswith("q["):
                    self.drivers[net] = (name, pin)
                else:
                    self.loads[net].append((name, pin))
                    if pin.split("[")[0] in ("f", "fx", "clkc", "clko"):
                        self.outputs[net] = (name, pin)

    def first_stage_problem(self, path, clock):
        """"" when the path ends in the first stage of a synchronizer, else why not"""
        if not path.pin.startswith("mi["):
            return "capture pin %s is not the direct register input mi" % path.pin
        if path.net not in self.drivers:
            return "data net %s is not a register output" % path.net
        out = self.cells[path.instance][1].get("q[%s" % path.pin[3:])
        if out is None or not self.loads[out]:
            return "register output unused or missing"
        for name, load_pin in self.loads[out]:
            if not load_pin.startswith("mi[") or self.cells[name][1].get("clk[0]") != clock:
                return "output %s also loads %s.%s, not a register input on %s" % (
                    out, name, load_pin, clock)
        return ""

    def held_problem(self, path, clock):
        """"" when the data come straight from a register whose clock enable is made on `clock`, so it
        can leave out the edges that both clocks have, else why not"""
        if path.net not in self.drivers:
            return "data net %s is not a register output" % path.net
        name = self.drivers[path.net][0]
        enable = self.cells[name][1].get("ce[0]")
        if enable is None or name in self.always_loaded:
            return "register %s loads at every edge of %s" % (name, clock)
        return "" if self.launched_by(enable, clock, set()) else "clock enable of %s (net %s) does not come from %s" % (name, enable, clock)

    def reset_pin(self, name, clock):
        """(instance, reset pin) of the pad of a port, or of the PLL that makes `clock`; None without
        one"""
        if name == "pll":
            source, _ = self.outputs.get(clock, (None, None))
            if source and self.cells[source][0] == "EG_PHY_GCLK":
                source, _ = self.outputs.get(self.cells[source][1].get("clki[0]"), (None, None))
            return (source, "reset[0]") if source and self.cells[source][0] == "EG_PHY_PLL" else None
        pads = [n for n, (kind, pins) in self.cells.items() if kind == "EG_PHY_PAD" and name in map(pins.get, PORT_PINS)]
        return (pads[0], "rst[0]") if len(pads) == 1 else None

    def launched_by(self, net, clock, seen):
        """a register on `clock` reaches the net directly or through logic"""
        if net in self.drivers:
            return self.cells[self.drivers[net][0]][1].get("clk[0]") == clock
        if net in seen or net not in self.outputs:
            return False
        seen.add(net)
        name, output = self.outputs[net]
        bit = "" if output.startswith("fx[") else output[output.index("["):]
        return any(pin[0] in "abcde" and pin[1] == "[" and pin.endswith(bit) and self.launched_by(source, clock, seen)
                   for pin, source in self.cells[name][1].items())


def pad_problem(pair, netlist, instance):
    """"" when the pad has a register on the capture clock that obeys its reset pin, else why not"""
    pins = netlist.cells[instance][1]
    clocks = [pins[p] for p in CLOCK_PINS if p in pins]
    if pair.capture not in clocks:
        return "has the clocks %s, not %s" % (" ".join(clocks) or "none", pair.capture)
    switches = netlist.reset_switches.get(instance, [])
    return "" if switches and set(switches) == {"RST"} else "has its reset switch at %s, not at RST" % (" ".join(switches) or "none")


def judge_resets(pair, netlist):
    """(reset pins the pair may end in, faults): each named one is there and reset by the launch
    clock, a pad on the capture clock and with its reset switched on. Read from the netlist, because the analysis lists no path to the reset of a PLL."""
    pins, faults = set(), []
    for name in pair.resets:
        found = netlist.reset_pin(name, pair.capture)
        net = netlist.cells[found[0]][1].get(found[1]) if found else None
        if net is None:
            faults.append("FAIL %s: no %s of %s in the netlist" % (pair, "net at the reset pin" if found else "cell", name))
        elif not netlist.launched_by(net, pair.launch, set()):
            faults.append("FAIL %s: reset of %s (net %s) does not come from %s" % (pair, name, net, pair.launch))
        elif name != "pll" and pad_problem(pair, netlist, found[0]):
            faults.append("FAIL %s: pad of %s %s" % (pair, name, pad_problem(pair, netlist, found[0])))
        else:
            pins.add(found)
    return pins, faults


class Arrival(NamedTuple):
    path: Path
    latest: float            # ns from the launch edge to the capture edge that the data need
    earliest: float          # ns after the launch edge up to which the old data stay


class EdgeTimes:
    """Setup and hold of the end points of the rules `between` and `fall`, from the delay file. A CROSS line has neither
    the setup nor the hold time of its end point, and it takes the capture clock at its latest for
    `delta` and at its earliest for `min delta`: the opposite corner is the bad one for each, so the
    difference of the two clock arrivals is taken off both."""

    def __init__(self, sdf_path):
        text = open(sdf_path).read()
        self.timing, self.setup = read_sdf(text), read_setup(text)

    def arrival(self, pair, path, netlist):
        """(Arrival, "") or (None, why the end point cannot be judged)"""
        pin = with_bit(path.pin)
        clock, setup = self.setup.get(path.instance, {}).get(pin, (None, None))
        routes, _, holds = self.timing.get(path.instance, ({}, {}, {}))
        if clock is None or pin not in holds:
            return None, "no %s time in the delay file" % ("setup" if clock is None else "hold")
        if netlist.cells[path.instance][1].get(clock) != pair.capture or clock not in routes:
            return None, "its setup time is not against a routed pin %s on %s" % (clock, pair.capture)
        if path.falling != (pair.rule == "fall"):
            return None, "takes its data at the %s edge" % ("falling" if path.falling else "rising")
        held = netlist.held_problem(path, pair.launch) if pair.rule == "between" else ""
        if held:
            return None, held
        if path.early != path.early:
            return None, "no earliest arrival in the analysis text"
        spread = (routes[clock][1] - routes[clock][0]) / 1000
        return Arrival(path, path.delay + spread + setup / 1000, path.early - spread - holds[pin] / 1000), ""


def judge_edge(pair, paths, netlist, times):
    """(line of the pair, faults): the data change at least `limit` before the edge that takes
    them and at least `limit` after the one before it"""
    late, early = pair.limit, -pair.limit
    found, faults = [], []
    for path in paths:
        arrival, why = times.arrival(pair, path, netlist)
        if arrival is None:
            faults.append("FAIL %s: %s at %s" % (pair, why, path))
            continue
        found.append(arrival)
        if arrival.latest > late:
            faults.append("FAIL %s: too late, %.3f ns > %.3f ns at %s" % (pair, arrival.latest, late, path))
        if arrival.earliest < early:
            faults.append("FAIL %s: too early, %.3f ns < %.3f ns at %s" % (pair, arrival.earliest, early, path))
    if not found:
        return None, faults
    last, first = max(found, key=lambda a: (a.latest, str(a.path))), min(found, key=lambda a: (a.earliest, str(a.path)))
    return "%s: %d paths, latest %.3f ns of %.3f ns, %s; earliest %.3f ns of %.3f ns, %s" % (
        pair, len(paths), last.latest, late, last.path, first.earliest, early, first.path), faults


def judge(pair, paths, netlist, source, times):
    """(line of the pair, faults); times() = the EdgeTimes of the run"""
    resets, faults = judge_resets(pair, netlist)
    paths = [p for p in paths if (p.instance, p.pin if "[" in p.pin else p.pin + "[0]") not in resets]
    note = ", resets %s" % " ".join(pair.resets) if pair.resets else ""
    if pair.count is not None and len(paths) != pair.count:
        faults.append("FAIL %s: %d paths, %d expected in %s" % (pair, len(paths), pair.count, source))
    if not paths and pair.rule in ("", "sync+", *EDGE_RULES):
        faults.append("FAIL %s: no path in %s" % (pair, source))
    if pair.rule in EDGE_RULES:
        line, found = judge_edge(pair, paths, netlist, times()) if paths else (None, [])
        return line and line + note, faults + found
    if pair.rule == "reset":
        faults += ["FAIL %s: %s is none of the reset pins" % (pair, p) for p in paths]
        return "%s: no path but to reset pins%s" % (pair, note), faults
    if pair.rule:
        faults += ["FAIL %s: %s at %s" % (pair, why, p) for p in paths
                   for why in [netlist.first_stage_problem(p, pair.capture)] if why]
        return "%s: %d paths, each ends in the first stage of a synchronizer%s" % (pair, len(paths), note), faults
    faults += ["FAIL %s: %.3f ns > %.1f ns at %s" % (pair, p.delay, pair.limit, p) for p in paths if p.delay > pair.limit]
    if not paths:
        return None, faults
    slowest = max(paths, key=lambda p: (p.delay, str(p)))
    return "%s: %d paths, slowest %.3f ns of %.1f ns, %s%s" % (
        pair, len(paths), slowest.delay, pair.limit, slowest, note), faults


def main(path, netlist_path, sdf_path, specs):
    pairs = [read_spec(text) for text in specs]
    netlist = Netlist(open(netlist_path).read())
    times = functools.cache(lambda: EdgeTimes(sdf_path))
    faults = ["FAIL %s=%s: clock net %s is not in %s" % (p.launch, p.capture, net, netlist_path)
              for p in pairs for net in p[:2] if "(%s)" % net not in netlist.text]
    listed = collections.defaultdict(list)
    for line in open(path):
        hit = LINE.match(line)
        if hit:
            listed[hit.group(1, 2)].append(Path(*hit.group(3, 4, 5), float(hit.group(6)), bool(hit.group(7)),
                                                float(hit.group(8) or "nan")))
    # the timed pairs in their order, then the others by name
    for pair in [p for p in pairs if not p.rule] + sorted((p for p in pairs if p.rule), key=lambda p: p[:2]):
        line, found = judge(pair, listed[pair[:2]], netlist, path, times)
        if line:
            print(line)
        faults += found
    print("\n".join(faults + ["CROSS_BOUND %s" % ("FAIL" if faults else "PASS")]))
    return 1 if faults else 0


if __name__ == "__main__":
    if len(sys.argv) < 5 or "=" in sys.argv[3]:
        print(__doc__, file=sys.stderr)
        sys.exit(2)
    sys.exit(main(sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4:]))
