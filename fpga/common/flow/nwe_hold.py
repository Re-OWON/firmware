#!/usr/bin/env python3
"""Hold at the registers clocked by the write strobe pad exmc_nwe (the reload trigger) on a routed
design: per register input, the slowest path pad exmc_nwe -> clock pin plus the hold time of the
input, minus the fastest path from any other pad to that input. The bus master keeps data, address
and NE0 at least that long after NWE rises.
    python3 fpga/common/flow/nwe_hold.py NETLIST.v dec.sdf [LIMIT_NS]   (default 4.0)
    python3 fpga/common/flow/nwe_hold.py --selftest
Clock delays are the slow corner, data delays the fast corner of dec.sdf (pessimistic).
Last line NWE_HOLD PASS|FAIL; no register found, or one without a pad path = FAIL."""
import re
import sys

STROBE = "exmc_nwe"
INSTANCE = re.compile(r"\n  (EG_\w+)(?:\s*#\(.*?\))?\s+(\S+) \((.*?)\);", re.S)
PIN = re.compile(r"\.(\w+)\((\{.*?\}|[^{}()]*)\)", re.S)
TRIPLE = r"\((-?\d+):(-?\d+):(-?\d+)\)"
CELL = re.compile(r'\(CELLTYPE "\w+"\)\s*\(INSTANCE (\S+)\)(.*?)(?=\(CELLTYPE|\Z)', re.S)


def is_net(text):
    return bool(re.match(r"[A-Za-z_]\w*$", text)) and not text.startswith("nc_")


def read_netlist(text):
    """instance -> pin name with bit ("a[0]", "clk") -> net"""
    cells = {}
    for kind, name, body in INSTANCE.findall(text):
        pins = {}
        for pin, value in PIN.findall(body):
            bits = [bit.strip() for bit in value.strip("{} \n").split(",")][::-1]
            for index, net in enumerate(bits):
                if is_net(net):
                    pins["%s[%d]" % (pin, index)] = net
        cells[name] = (kind, pins)
    return cells


def with_bit(pin):
    return pin if "[" in pin else pin + "[0]"


def read_sdf(text):
    """instance -> (route to an input pin, arcs into an output pin, hold per input pin); times in
    ps, (fast, slow)"""
    timing = {}
    for name, body in CELL.findall(text):
        port, arc, hold = timing.setdefault(name, ({}, {}, {}))
        for pin, low, _, high in re.findall(r"\(PORT (\S+) %s" % TRIPLE, body):
            port[with_bit(pin)] = (int(low), int(high))
        for start, end, low, _, high in re.findall(r"\(IOPATH (\S+) (\S+) %s" % TRIPLE, body):
            arc.setdefault(with_bit(end), {})[with_bit(start)] = (int(low), int(high))
        for pin, *times in re.findall(r"\(HOLD (\S+) \(\w+ \w+\) %s" % TRIPLE, body):
            hold[with_bit(pin)] = max(int(time) for time in times)
    return timing


def read_setup(text):
    """instance -> input pin -> (clock pin, slow setup time in ps)"""
    return {name: {with_bit(pin): (with_bit(clock), int(slow)) for pin, clock, _, _, slow in re.findall(
        r"\(SETUP (\S+) \(\w+ (\S+)\) %s" % TRIPLE, body)} for name, body in CELL.findall(text)}


def check(netlist, sdf, limit):
    cells, timing = read_netlist(netlist), read_sdf(sdf)
    none = ({}, {}, {})
    driver = {net: (name, pin) for name, (_, pins) in cells.items() for pin, net in pins.items()
              if pin in timing.get(name, none)[1] or pin.split("[")[0] in ("q", "di", "f", "fx", "fco", "doa", "dob", "p")}
    ball = {}
    for name, (kind, pins) in cells.items():
        if kind == "EG_PHY_PAD":
            ball[name] = next((pins[pin] for pin in ("ipad[0]", "bpad[0]") if pin in pins), None)
    memo = {}

    def fastest(net):
        """(ps, ball) of the fastest path from a pad other than the strobe to net, None without
        one"""
        if net in memo:
            return memo[net]
        memo[net] = None                                        # a loop adds no faster path
        name, output = driver.get(net, (None, None))
        found = []
        if name in ball:
            if output == "di[0]" and ball[name] not in (None, STROBE):
                found = [(low, ball[name]) for low, _ in timing[name][1].get(output, {}).values()]
        elif name and output.split("[")[0] in ("f", "fx", "fco"):
            port, arc, _ = timing.get(name, none)
            for start, (low, _) in arc.get(output, {}).items():
                before = fastest(cells[name][1][start]) if start in cells[name][1] else None
                if before:
                    found.append((before[0] + port.get(start, (0, 0))[0] + low, before[1]))
        memo[net] = min(found) if found else None
        return memo[net]

    strobe = [name for name in ball if ball[name] == STROBE]
    if len(strobe) != 1:
        return ["FAIL %d pads named %s" % (len(strobe), STROBE), "NWE_HOLD FAIL"]
    strobe = strobe[0]
    # the pad net and the same net behind a global buffer;
    clock = {cells[strobe][1].get("di[0]")} - {None}
    # the clock pin delay of the SDF is the whole route
    clock |= {pins["clko[0]"] for kind, pins in cells.values()
              if kind == "EG_PHY_GCLK" and pins.get("clki[0]") in clock and "clko[0]" in pins}
    pad_slow = max((high for _, high in timing[strobe][1].get("di[0]", {}).values()), default=None)
    lines, bad, worst, registers = [], 0, None, []
    for name, (kind, pins) in sorted(cells.items()):
        if kind == "EG_PHY_PAD" or pins.get("clk[0]") not in clock:
            continue
        port, _, hold = timing.get(name, none)
        registers += [pins[pin] for pin in sorted(pins) if pin.startswith("q[")]
        if pad_slow is None or "clk[0]" not in port:
            lines.append("FAIL %s: no delay for its clock path" % name)
            bad += 1
            continue
        reached = 0
        for pin in sorted(hold):
            start = fastest(pins[pin]) if pin in pins else None
            if start is None:
                continue
            reached += 1
            late, early = pad_slow + port["clk[0]"][1], start[0] + port.get(pin, (0, 0))[0]
            need = (late + hold[pin] - early) / 1000
            worst = need if worst is None else max(worst, need)
            bad += need > limit
            lines.append("%s %s.%s: clock %.3f + hold %.3f - data %.3f (%s) = %.3f ns" % (
                "FAIL" if need > limit else "ok  ", name, pin, late / 1000, hold[pin] / 1000, early / 1000, start[1], need))
        if not reached:
            lines.append("FAIL %s: no input with a path from a pad" % name)
            bad += 1
    lines.append("registers on %s: %d (%s)" % (STROBE, len(registers), " ".join(registers) or "none"))
    good = worst is not None and not bad
    lines.append("NWE_HOLD %s worst %s ns of %.1f ns" % ("PASS" if good else "FAIL", "-" if worst is None else "%.3f" % worst, limit))
    return lines


def selftest():
    """one register behind one LUT, times by hand: clock 2.0 + 3.0, hold 0.1, data 1.0 + 0.5 + 0.2 +
    0.4 -> 3.000 ns"""
    netlist = """
  EG_PHY_PAD #(.MODE("IN")) pad_s (
    .di(s_di),
    .ipad(exmc_nwe));
  EG_PHY_PAD #(.MODE("BI")) pad_d (
    .di(d_di),
    .bpad(exmc_d0));
  EG_PHY_MSLICE lut (
    .a({1'b1, d_di}),
    .f({nc_1, lut_f}));
  EG_PHY_MSLICE reg (
    .clk(s_di),
    .mi({1'b0, lut_f}),
    .q({nc_2, held}));
"""
    sdf = """(CELLTYPE "EG_PHY_PAD") (INSTANCE pad_s) (IOPATH ipad di (1500:2000:2000))
(CELLTYPE "EG_PHY_PAD") (INSTANCE pad_d) (IOPATH bpad di (1000:2000:2000))
(CELLTYPE "EG_PHY_MSLICE") (INSTANCE lut) (PORT a[0] (500:900:900)) (IOPATH a[0] f[0] (200:400:400))
(CELLTYPE "EG_PHY_MSLICE") (INSTANCE reg) (PORT clk (2500:3000:3000)) (PORT mi[0] (400:600:600))
  (HOLD mi[0] (posedge clk) (100:100:100))
"""
    cases = [("limit 4", netlist, sdf, 4.0, "NWE_HOLD PASS worst 3.000 ns of 4.0 ns"),
             ("limit 2.9", netlist, sdf, 2.9, "NWE_HOLD FAIL worst 3.000 ns of 2.9 ns"),
             ("global buffer", netlist.replace(".clk(s_di)", ".clk(s_g)") + "  EG_PHY_GCLK g (.clki(s_di), .clko(s_g));\n",
              sdf, 4.0, "NWE_HOLD PASS worst 3.000 ns of 4.0 ns"),
             ("no register", netlist.replace(".clk(s_di)", ".clk(other)"), sdf, 4.0, "NWE_HOLD FAIL worst - ns of 4.0 ns"),
             ("no pad path", netlist.replace("d_di}", "1'b0}"), sdf, 4.0, "NWE_HOLD FAIL worst - ns of 4.0 ns"),
             ("no clock delay", netlist, sdf.replace("PORT clk", "PORT x"), 4.0, "NWE_HOLD FAIL worst - ns of 4.0 ns")]
    failed = 0
    for name, net, times, limit, want in cases:
        got = check(net, times, limit)[-1]
        failed += got != want
        print("%s %s: %s" % ("ok " if got == want else "BAD", name, got))
    print("nwe_hold selftest %s" % ("FAIL" if failed else "ok"))
    return 1 if failed else 0


if __name__ == "__main__":
    if sys.argv[1:] == ["--selftest"]:
        sys.exit(selftest())
    if len(sys.argv) not in (3, 4):
        sys.exit(__doc__)
    report = check(open(sys.argv[1]).read(), open(sys.argv[2]).read(), float(sys.argv[3]) if len(sys.argv) == 4 else 4.0)
    print("\n".join(report))
    sys.exit(0 if report[-1].startswith("NWE_HOLD PASS") else 1)
