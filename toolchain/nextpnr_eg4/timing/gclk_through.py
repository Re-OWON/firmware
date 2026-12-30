#!/usr/bin/env python3
"""Look through the global-clock buffer for the data loads of its output (netlist step before prjeagle.sta.analyze).
prjeagle.sta.analyze does not follow EG_PHY_GCLK (clki -> clko): a net behind a global buffer has no driver, so its
loads are never reached and no endpoint is judged. A register output that feeds a global buffer (a fabric-driven
global) and whose buffered net also reaches data pins (sr, ce, a, d, wea ...) would hide those endpoints.
Here every load of a buffer output on a pin without "clk" in its name is moved to the buffer input net (the
register output wire); the clock pins stay on the buffer output, so the clock domains are unchanged.
A clock forwarded to its own output pad (EG_PHY_PAD whose .do is the net of its .clk, the LCD pixel clock) is no data
load: it stays, as in an image whose PLL output reaches the pad without a global buffer.
A moved load whose buffer input net still has no driver (no output pin of a cell: a PLL clock or an
undecoded source) cannot be judged = VOID.
The analysis launches nothing from an output of ASYNC_OUTS (a PLL lock has no clock) and skips its loads without a
message. They are judged here by structure, on the text after the move and with or without a global buffer on the net.
Every endpoint of the cone through LUT, carry and fx outputs is one of
  synchroniser  the data input of a slice register (mi, or the LUT output f / fx of its own slice) whose cone has no
                other net; constants are no net
  status pad    .do of a pad exmc_d* of the pin list of the board (the processor reads the level)
  other         everything else, also ce / sr / clk pins, latches, RAM inputs and a slice pin with no known way out
usage: gclk_through.py HDS.v OUT.v     (needs the pinned prjeagle on PYTHONPATH: toolchain/prjeagle_env.sh)
reads HDS.v (prjeagle.verilog output) and the pin list of the board (HDS_BOARD, fpga/boards/), writes OUT.v (same text, data loads of buffer
outputs moved) and prints
  GCLK THROUGH <n> buffers with data loads: <buffer> <loads> ...   (info)
  GCLK VOID: <buffer output> <n> data loads (<first pins>), input net <net> has no driver   (one line per buffer)
  GCLK ASYNC: <net> <n> loads: <k> synchroniser, <m> status pads   (a net of ASYNC_OUTS without an "other" endpoint)
  ASYNC FAIL: <net> <cell>.<pin>   (one line per "other" endpoint; f / fx = the register behind that LUT output)
exit 0 = ok (also with no buffer data loads), 2 = usage / unreadable input, 3 = at least one GCLK VOID or ASYNC FAIL."""
import csv
import os
import re
import sys

from prjeagle.sta.analyze import OUTS, isnet, pname

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../../fpga"))
from boards import BOARD  # noqa: E402

ASYNC_OUTS = {("EG_PHY_PLL", "extlock")}     # (cell type, output pin) without a launching clock
SLICES = ("EG_PHY_LSLICE", "EG_PHY_MSLICE")
SLICE_COMB = ("f", "fx", "fco")
REG_SOURCE = {"": "mi", "MI": "mi", "F": "f", "FX": "fx"}      # REGk_SD -> what feeds register k of the slice
PARAM = re.compile(r'\.(\w+)\("([^"]*)"\)')
INST = re.compile(r"\n  (EG_\w+)(\s*#\(.*?\))?\s+(\S+) \((.*?)\);", re.S)
PIN = re.compile(r"\.(\w+)\(")


def pin_spans(body):
    """(pin, start, end) of the expression inside each pin's parentheses (nested braces / parentheses kept)."""
    out = []
    for pm in PIN.finditer(body):
        i = pm.end()
        depth, j = 1, i
        while depth:
            depth += {"(": 1, ")": -1}.get(body[j], 0)
            j += 1
        out.append((pm.group(1), i, j - 1))
    return out


def nets_of(expr):
    return [x.strip() for x in (expr[1:-1].split(",") if expr.strip().startswith("{") else [expr])]


def through(text):
    """-> (new text, {buffer output: [(cell, pin), ...] moved loads}, {buffer output: input net}, driven nets)."""
    cells = [(m, pin_spans(m.group(4))) for m in INST.finditer(text)]
    buf_in = {}
    driven = set()
    for m, spans in cells:
        body = m.group(4)
        if m.group(1) == "EG_PHY_GCLK":
            pins = {p: body[a:b].strip() for p, a, b in spans}
            buf_in[pins["clko"]] = pins["clki"]
            continue
        for p, a, b in spans:
            if p in OUTS:
                driven.update(n for n in nets_of(body[a:b]) if isnet(n))
    moved = {}
    edits = []                     # (absolute start, end, new text), applied back to front
    for m, spans in cells:
        if m.group(1) == "EG_PHY_GCLK":
            continue
        pad_clk = [m.group(4)[a:b].strip() for p, a, b in spans if p == "clk" and m.group(1) == "EG_PHY_PAD"]
        for p, a, b in spans:
            if "clk" in p or p in OUTS:
                continue
            expr = m.group(4)[a:b]
            hit = [n for n in nets_of(expr) if n in buf_in and not (p == "do" and n in pad_clk)]
            if not hit:
                continue
            new = expr
            for n in hit:
                new = re.sub(r"(?<![\w$])%s(?![\w$])" % re.escape(n), buf_in[n], new)
                moved.setdefault(n, []).append((m.group(3), p))
            edits.append((m.start(4) + a, m.start(4) + b, new))
    for a, b, new in sorted(edits, reverse=True):
        text = text[:a] + new + text[b:]
    return text, moved, buf_in, driven


def slice_reach(par, base, k):
    """the combinational outputs {(pin, bit)} of a slice with the parameters par that its input base[k] can change"""
    if par.get("MODE") == "RAMW":
        return set()
    wide = {("fx", j) for j in (0, 1) if par.get("LSFXMUX%d" % j) == "FUNC6"}      # fx selects between both halves
    if par.get("MSFXMUX") == "ON":
        wide.add(("fx", 0))
    if base == "mi":
        return wide
    ripple = par.get("MODE") == "RIPPLE"
    if base == "fci":
        halves = (0, 1)
    elif base in ("a", "b", "c", "d", "e"):
        halves = range(k, 2) if ripple else (k,)
    else:
        return set()
    out = {(o, j) for o in ("f", "fx") for j in halves} | wide
    return out | {("fco", 0)} if ripple else out


class Netlist:
    """cells and nets of a netlist text; the output net of a global buffer counts as its input net"""

    def __init__(self, text):
        self.cells = {}      # name -> (type, parameters, {pin: [net of bit 0, ...]})
        self.driver = {}     # net -> (cell, pin, bit), only of slice combinational outputs and ASYNC_OUTS
        self.loads = {}      # net -> [(cell, pin, bit), ...], every other pin
        alias = {}
        for m in INST.finditer(text):
            pins = {p: nets_of(m.group(4)[a:b].strip())[::-1] for p, a, b in pin_spans(m.group(4))}
            if m.group(1) == "EG_PHY_GCLK":
                alias[pins["clko"][0]] = pins["clki"][0]
            else:
                self.cells[m.group(3)] = (m.group(1), dict(PARAM.findall(m.group(2) or "")), pins)
        for cell, (kind, _, pins) in self.cells.items():
            for pin, bits in pins.items():
                for k, net in enumerate(bits):
                    while net in alias:
                        net = alias[net]
                    bits[k] = net
                    if not isnet(net):
                        continue
                    if (kind, pin) in ASYNC_OUTS or (kind in SLICES and pin in SLICE_COMB):
                        self.driver[net] = (cell, pin, k)
                    else:
                        self.loads.setdefault(net, []).append((cell, pin, k))

    def async_nets(self):
        return sorted(n for n, (cell, pin, _) in self.driver.items() if (self.cells[cell][0], pin) in ASYNC_OUTS)

    def pin_name(self, cell, pin, k):
        return pname(pin, k, len(self.cells[cell][2].get(pin, [])))

    def registers(self, cell):
        """{(source pin, bit)} of the slice registers and latches with a used output"""
        _, par, pins = self.cells[cell]
        return {(REG_SOURCE[par.get("REG%d_SD" % k, "")], k) for k, q in enumerate(pins.get("q", [])) if isnet(q)}

    def second_net(self, cell, pin, k, net):
        """True if the register source pin[k] of a slice depends on anything but net"""
        todo, seen = [(cell, pin, k)], set()
        while todo:
            node = todo.pop()
            if node in seen:
                continue
            seen.add(node)
            cell, pin, k = node
            _, par, pins = self.cells[cell]
            if pin == "mi":
                sources = [pins["mi"][k]]
            else:
                sources = [n for p, bits in pins.items() for j, n in enumerate(bits) if (pin, k) in slice_reach(par, p, j)]
            for n in sources:
                if not isnet(n) or n == net:
                    continue
                if n not in self.driver or self.cells[self.driver[n][0]][0] not in SLICES:
                    return True
                todo.append(self.driver[n])
        return False

    def endpoints(self, net, status_ports):
        """{(cell, pin name): "synchroniser" | "status" | "other"} of the forward cone of net"""
        out = {}
        todo, seen = [net], set()
        while todo:
            n = todo.pop()
            if n in seen:
                continue
            seen.add(n)
            for cell, pin, k in self.loads.get(n, []):
                kind, par, pins = self.cells[cell]
                if kind not in SLICES:
                    port = (pins.get("opad") or pins.get("bpad") or [""])[0]
                    status = kind == "EG_PHY_PAD" and pin == "do" and port in status_ports
                    out[cell, self.pin_name(cell, pin, k)] = "status" if status else "other"
                    continue
                reached = slice_reach(par, pin, k)
                taken = self.registers(cell) & (reached | {(pin, k)})
                for source, j in taken:
                    bad = par.get("DFFMODE") == "LATCH" or self.second_net(cell, source, j, net)
                    out[cell, self.pin_name(cell, source, j)] = "other" if bad else "synchroniser"
                nets = [pins[o][j] for o, j in reached if o in pins and j < len(pins[o]) and isnet(pins[o][j])]
                todo += nets
                if not taken and not nets:
                    out[cell, self.pin_name(cell, pin, k)] = "other"
        return out


def async_lines(netlist, status_ports):
    """the verdict lines of every net of ASYNC_OUTS -> (lines, number of ASYNC FAIL)"""
    lines, fails = [], 0
    for net in netlist.async_nets():
        found = netlist.endpoints(net, status_ports)
        other = sorted(e for e, kind in found.items() if kind == "other")
        fails += len(other)
        lines += ["ASYNC FAIL: %s %s.%s" % (net, cell, pin) for cell, pin in other]
        if not other:
            kinds = list(found.values())
            lines.append("GCLK ASYNC: %s %d loads: %d synchroniser, %d status pads" % (
                net, len(kinds), kinds.count("synchroniser"), kinds.count("status")))
    return lines, fails


def main(argv):
    if len(argv) != 2:
        print(__doc__.split("usage:")[1].split("\n")[0].strip(), file=sys.stderr)
        return 2
    try:
        text = open(argv[0]).read()
        with open(BOARD.pins_csv, newline="") as f:
            status_ports = {row["net"] for row in csv.DictReader(f) if row["net"].startswith("exmc_d")}
    except OSError as e:
        print("gclk_through: %s" % e, file=sys.stderr)
        return 2
    new, moved, buf_in, driven = through(text)
    netlist = Netlist(new)
    void = 0
    for out, loads in sorted(moved.items()):
        if buf_in[out] not in driven and buf_in[out] not in netlist.async_nets():
            void += 1
            print("GCLK VOID: %s %d data loads (%s), input net %s has no driver" % (
                out, len(loads), " ".join("%s.%s" % l for l in loads[:3]), buf_in[out]))
    print("GCLK THROUGH %d buffers with data loads: %s" % (
        len(moved), " ".join("%s(%d)" % (o, len(l)) for o, l in sorted(moved.items()))))
    lines, fails = async_lines(netlist, status_ports)
    for line in lines:
        print(line)
    open(argv[1], "w").write(new)
    return 3 if void or fails else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
