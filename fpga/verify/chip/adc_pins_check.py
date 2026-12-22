#!/usr/bin/env python3
"""ADC pin order of the emitted chip: which pad feeds which sample bit, compared with the wiring of the board.

    python3 -I adc_pins_check.py CHIP.v

CHIP.v is the emitted chip (python -m hds307s.emit chip). The check starts at the sample inputs `adc__a` (CH1) and `adc__b`
(CH2) of the front end and follows every bit through the module instances (up to the parent, or into the instance that drives
it) to the output q0 (the rising-edge sample) of an input register EG_LOGIC_IDDR, and from its input d up to the pin of the
top module. BOARD below is the wiring of the converters
on the circuit board, not a copy of the design's own table.

That the front end computes with these inputs is shown by the simulation (tb_chip.v, signal path).

As a proof that the check can fail, the same text with two pads exchanged is checked as well and must be refused.
The last line is ADC_PINS PASS or ADC_PINS FAIL (exit 1).
"""
import re
import sys

# Pins of the converter data bits 0..7 per channel: board notes, 'ADC input stage' (found by simulating the stock image:
# single pins driven, the codes read back)
BOARD = {
    "CH1": ("adc__a", "adc_d8 adc_d9 adc_d10 adc_d11 adc_d12 adc_d13 adc_d14 adc_d15".split()),
    "CH2": ("adc__b", "adc_d7 adc_d6 adc_d5 adc_d4 adc_d3 adc_d2 adc_d0 adc_d1".split()),
}
TOP, FRONTEND, PAD_REGISTER = "hds307s_fpga", ".frontend", "EG_LOGIC_IDDR"

NAME = r"(?:\\\S+|[A-Za-z_][\w$]*)"                       # a Verilog name, plain or escaped (\name up to a space)
MODULE = re.compile(rf"^module ({NAME}) *\(.*?^endmodule", re.M | re.S)
INSTANCE = re.compile(rf"^  ({NAME}) +(?:#\(.*?\n  \) )?({NAME}) +\(\n(.*?)\n  \);", re.M | re.S)
OUTPUT = re.compile(rf"^  output (?:\[[^\]]*\] )?({NAME}) *;", re.M)
CONNECTION = re.compile(rf"\.({NAME}) *\(([^()]*)\)")


def plain(name):
    return name.strip().lstrip("\\")


class Chip:
    """modules[name] = its text; inside[module] = its instances; users[module] = where it is instantiated;
    outputs[module] = its output ports"""

    def __init__(self, text):
        self.modules, self.inside, self.users = {}, {}, {}
        for module in MODULE.finditer(text):
            self.modules[plain(module[1])] = module[0]
        self.outputs = {name: {plain(port) for port in OUTPUT.findall(body)} for name, body in self.modules.items()}
        for parent, body in self.modules.items():
            self.inside[parent] = []
            for kind, _, pins in INSTANCE.findall(body):
                pins = {plain(pin): plain(net) for pin, net in CONNECTION.findall(pins)}
                self.inside[parent].append((plain(kind), pins))
                self.users.setdefault(plain(kind), []).append((parent, pins))

    def outside(self, module, net):
        """(parent, net there) of the port `net` of `module`; every module of the chip is used once"""
        if len(self.users.get(module, [])) != 1:
            raise ValueError(f"module {module} is used {len(self.users.get(module, []))} times")
        parent, pins = self.users[module][0]
        if net not in pins:
            raise ValueError(f"{net} is no port of {module}")
        return parent, pins[net]

    def pad_of(self, module, net):
        """the pin of the top module behind the sample bit `net` of `module`"""
        seen = set()
        while True:
            if (module, net) in seen:
                raise ValueError(f"{net} of {module} has no driver")
            seen.add((module, net))
            drivers = [pins for kind, pins in self.inside[module] if kind == PAD_REGISTER and net in (pins.get("q0"), pins.get("q1"))]
            if drivers:
                break
            sources = [(kind, pin) for kind, pins in self.inside[module] for pin, there in pins.items()
                       if there == net and pin in self.outputs.get(kind, ())]
            if len(sources) > 1:
                raise ValueError(f"{net} of {module} has {len(sources)} drivers")
            module, net = sources[0] if sources else self.outside(module, net)
        if len(drivers) != 1 or drivers[0].get("q0") != net:
            raise ValueError(f"{net} is not the q0 of one {PAD_REGISTER}")
        net = drivers[0]["d"]
        while module != TOP:
            module, net = self.outside(module, net)
        return net


def errors(text):
    """what differs from the board, one line per sample bit (empty = equal)"""
    chip = Chip(text)
    frontend = [name for name in chip.modules if name.endswith(FRONTEND)]
    if len(frontend) != 1 or TOP not in chip.modules:
        return [f"no module {TOP} or not one front end: {frontend}"]
    found = []
    for channel, (port, pins) in BOARD.items():
        bits = re.search(rf"^  assign {port} = \{{(.*?)\}};", chip.modules[frontend[0]], re.M)
        nets = [plain(net) for net in reversed(bits[1].split(","))] if bits else []      # bit 0 first
        if len(nets) != len(pins):
            found.append(f"{channel}: {port} of the front end is not a list of {len(pins)} nets")
            continue
        for bit, (net, pin) in enumerate(zip(nets, pins)):
            try:
                pad = chip.pad_of(frontend[0], net)
            except (KeyError, ValueError) as why:
                pad = f"nothing ({why})"
            if pad != pin:
                found.append(f"{channel} bit {bit}: the board has {pin}, the chip takes {pad}")
    return found


def exchanged(text, one, other):
    """the text with the inputs of two pad registers exchanged"""
    swap = {f".d({one})": f".d({other})", f".d({other})": f".d({one})"}
    return re.sub(rf"\.d\((?:{one}|{other})\)", lambda m: swap[m[0]], text)


def main(argv):
    if len(argv) != 1:
        sys.exit(__doc__)
    text = open(argv[0], encoding="utf-8").read()
    wrong = errors(text)
    if not wrong:
        for one, other in (("adc_d0", "adc_d1"), ("adc_d7", "adc_d8")):      # inside CH2; between CH2 and CH1
            if len(errors(exchanged(text, one, other))) != 2:
                wrong.append(f"the check does not see {one} and {other} exchanged")
    for line in wrong:
        print("BAD", line)
    print("ADC_PINS", "FAIL" if wrong else "PASS", argv[0])
    return 1 if wrong else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
