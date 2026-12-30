#!/usr/bin/env python3
"""ADC pins of the emitted chip: which pad feeds which sample bit, as the board is wired.
    [HDS_BOARD=<board>] python3 -I adc_pins_check.py CHIP.v
Parallel converters: errors(). LVDS link: lane_errors(), which also reads the ball of each pin in
pins.csv of the board. BOARD_PINS and BOARD_LANES are the wiring of the circuit board, not a copy of
the design's tables; damaged copies of the text have to be refused. README.md has the details.
Last line ADC_PINS PASS or ADC_PINS FAIL (exit 1)."""
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "..", ".."))
from boards import BOARD  # noqa: E402

# Pins of the converter data bits 0..7 per channel: board notes, 'ADC input stage' (each pin
# found by driving it alone and reading the code back)
BOARD_PINS = {
    "CH1": ("adc__a", "adc_d8 adc_d9 adc_d10 adc_d11 adc_d12 adc_d13 adc_d14 adc_d15".split()),
    "CH2": ("adc__b", "adc_d7 adc_d6 adc_d5 adc_d4 adc_d3 adc_d2 adc_d0 adc_d1".split()),
}
# LVDS link: positive balls of the lanes of bits 0..7 per group, group A = lanes 0..7, and the ball
# of the capture clock (docs/developer/50-lvds-board.md, "What differs on the board")
BOARD_LANES = {
    "A": "B3 B2 C1 C3 D3 E2 F2 G3".split(),
    "B": "H2 J3 K2 L3 M2 N3 P2 R2".split(),
}
CAPTURE_CLOCK_BALL = "K3"
TOP, FRONTEND, CAPTURE, PAD_REGISTER = BOARD.top, ".frontend", ".u_link.capture", "EG_LOGIC_IDDR"
# 1:4 input register: q0 is the first sample; sclk = bit clock (two samples per clock), pclk = word
# clock (four samples), so pclk has half the rate of sclk
LANE_REGISTER, SAMPLES = "EG_LOGIC_IDDRx2", ["q0", "q1", "q2", "q3"]
LANE_CLOCKS = {"sclk": "bit clock", "pclk": "word clock"}

# a Verilog name, plain or escaped (\name up to a space)
NAME = r"(?:\\\S+|[A-Za-z_][\w$]*)"
MODULE = re.compile(rf"^module ({NAME}) *\(.*?^endmodule", re.M | re.S)
INSTANCE = re.compile(rf"^  ({NAME}) +(?:#\((.*?)\n  \) )?({NAME}) +\(\n(.*?)\n  \);", re.M | re.S)
OUTPUT = re.compile(rf"^  output (?:\[[^\]]*\] )?({NAME}) *;", re.M)
COPY = re.compile(rf"^  assign ({NAME}) += ({NAME}) *;", re.M)
CONNECTION = re.compile(rf"\.({NAME}) *\(([^()]*)\)")


def plain(name):
    return name.strip().lstrip("\\")


class Chip:
    """modules[name] = its text; inside[module] = its instances (kind, pins, parameters);
    users[module] = where it is instantiated; outputs[module] = its output ports;
    copies[module] = net -> net of its plain assigns"""

    def __init__(self, text):
        self.modules, self.inside, self.users = {}, {}, {}
        for module in MODULE.finditer(text):
            self.modules[plain(module[1])] = module[0]
        self.outputs = {name: {plain(port) for port in OUTPUT.findall(body)} for name, body in self.modules.items()}
        self.copies = {name: {plain(to): plain(net) for to, net in COPY.findall(body)} for name, body in self.modules.items()}
        for parent, body in self.modules.items():
            self.inside[parent] = []
            for kind, parameters, _, pins in INSTANCE.findall(body):
                pins = {plain(pin): plain(net) for pin, net in CONNECTION.findall(pins)}
                self.inside[parent].append((plain(kind), pins, parameters))
                self.users.setdefault(plain(kind), []).append((parent, pins))

    def outside(self, module, net):
        """(parent, net there) of the port `net` of `module`; every module of the chip is used
        once"""
        if len(self.users.get(module, [])) != 1:
            raise ValueError(f"module {module} is used {len(self.users.get(module, []))} times")
        parent, pins = self.users[module][0]
        if net not in pins:
            raise ValueError(f"{net} is no port of {module}")
        return parent, pins[net]

    def drivers(self, module, net, primitive, pins_out):
        """(module, net there, [(pins, parameters)]) of the instances of `primitive` that drive
        `net` with one of their pins `pins_out`"""
        seen = set()
        while True:
            if (module, net) in seen:
                raise ValueError(f"{net} of {module} has no driver")
            seen.add((module, net))
            found = [(pins, parameters) for kind, pins, parameters in self.inside[module]
                     if kind == primitive and net in [pins.get(pin) for pin in pins_out]]
            if found:
                return module, net, found
            sources = [(kind, pin) for kind, pins, _ in self.inside[module] for pin, there in pins.items()
                       if there == net and pin in self.outputs.get(kind, ())]
            if len(sources) > 1:
                raise ValueError(f"{net} of {module} has {len(sources)} drivers")
            if sources:
                module, net = sources[0]
            elif net in self.copies[module]:
                net = self.copies[module][net]
            else:
                module, net = self.outside(module, net)

    def top_pin(self, module, net):
        """the pin of the top module that `net` of `module` is connected to"""
        while module != TOP or net in self.copies[module]:
            if net in self.copies[module]:
                net = self.copies[module][net]
                continue
            module, net = self.outside(module, net)
        return net

    def pad_of(self, module, net):
        """the pin of the top module behind the sample bit `net` of `module`"""
        module, net, drivers = self.drivers(module, net, PAD_REGISTER, ("q0", "q1"))
        if len(drivers) != 1 or drivers[0][0].get("q0") != net:
            raise ValueError(f"{net} is not the q0 of one {PAD_REGISTER}")
        return self.top_pin(module, drivers[0][0]["d"])

    def lane_sample(self, module, net):
        """(module, pins, output pin) of the 1:4 input register that drives `net`"""
        module, net, drivers = self.drivers(module, net, LANE_REGISTER, SAMPLES)
        outputs = [pin for pin in SAMPLES if drivers[0][0].get(pin) == net]
        if len(drivers) != 1 or len(outputs) != 1:
            raise ValueError(f"{net} is not one output of one {LANE_REGISTER}")
        return module, drivers[0][0], outputs[0]

    def pll_clock(self, module, net):
        """(top pin of the reference, output divider) of the PLL behind the clock `net`"""
        module, net, buffers = self.drivers(module, net, "EG_PHY_GCLK", ("clko",))
        output = re.fullmatch(r"(.*?) ?\[(\d)\]", buffers[0][0]["clki"])
        if len(buffers) != 1 or not output:
            raise ValueError(f"{net} is not the buffer of one PLL output")
        module, _, plls = self.drivers(module, output[1], "EG_PHY_PLL", ("clkc",))
        divider = re.search(rf"\.CLKC{output[2]}_DIV\(32'd(\d+)\)", plls[0][1])
        return self.top_pin(module, plls[0][0]["refclk"]), int(divider[1])


def concatenation(body, name):
    """nets of `assign name = { ... };`, bit 0 first; empty = no such line"""
    bits = re.search(rf"^  assign {name} = \{{(.*?)\}};", body, re.M)
    return [plain(net) for net in reversed(bits[1].split(","))] if bits else []


def errors(text):
    """what differs from the board, one line per sample bit (empty = equal)"""
    chip = Chip(text)
    frontend = [name for name in chip.modules if name.endswith(FRONTEND)]
    if len(frontend) != 1 or TOP not in chip.modules:
        return [f"no module {TOP} or not one front end: {frontend}"]
    found = []
    for channel, (port, pins) in BOARD_PINS.items():
        nets = concatenation(chip.modules[frontend[0]], port)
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


def parallel_damages(text):
    """inside CH2; between CH2 and CH1"""
    return [f"the check does not see {one} and {other} exchanged" for one, other in (("adc_d0", "adc_d1"), ("adc_d7", "adc_d8"))
            if len(errors(exchanged(text, one, other))) != 2]


def balls_of(pins_csv):
    """net -> ball of the text of a pins.csv"""
    head, *rows = [line.split(",") for line in pins_csv.splitlines()]
    ball, net = head.index("ball"), head.index("net")
    return {row[net]: row[ball] for row in rows}


def clock_errors(chip, module, pins, balls):
    """what is wrong with the two clocks of one input register"""
    found, divider = [], {}
    for pin, name in LANE_CLOCKS.items():
        try:
            reference, divider[pin] = chip.pll_clock(module, pins[pin])
            source = "the PLL with reference ball " + balls.get(reference, f"none (net {reference})")
        except (KeyError, ValueError) as why:
            source = f"no PLL ({why})"
        if source != "the PLL with reference ball " + CAPTURE_CLOCK_BALL:
            found.append(f"{name} ({pin}): the board has the capture clock on ball {CAPTURE_CLOCK_BALL}, the chip takes {source}")
    if not found and divider["pclk"] != 2 * divider["sclk"]:
        found.append(f"word clock is not half the bit clock: PLL dividers pclk {divider['pclk']}, sclk {divider['sclk']}")
    return found


def lane_errors(text, pins_csv):
    """what differs from the board: a line per lane (ball, order of the samples) and a line per
    fault of the clocks with its lanes (empty = equal)"""
    chip, balls = Chip(text), balls_of(pins_csv)
    capture = [name for name in chip.modules if name.endswith(CAPTURE)]
    if len(capture) != 1 or TOP not in chip.modules:
        return [f"no module {TOP} or not one capture part: {capture}"]
    wiring = [(group, bit, ball) for group, lanes in BOARD_LANES.items() for bit, ball in enumerate(lanes)]
    nets = concatenation(chip.modules[capture[0]], "lanes")
    if len(nets) != len(wiring) * len(SAMPLES):
        return [f"lanes of the capture part is not a list of {len(wiring) * len(SAMPLES)} nets"]
    found, clocks = [], {}
    for lane, (group, bit, ball) in enumerate(wiring):
        name = f"lane {lane} (group {group} bit {bit})"
        try:
            samples = [chip.lane_sample(capture[0], net) for net in nets[lane * 4:lane * 4 + 4]]
            taken = {chip.top_pin(module, pins["d"]) for module, pins, _ in samples}
        except (KeyError, ValueError) as why:
            found.append(f"{name}: the board has ball {ball}, the chip takes nothing ({why})")
            continue
        taken = " and ".join(sorted(balls.get(net, f"none (net {net})") for net in taken))
        if taken != ball:
            found.append(f"{name}: the board has ball {ball}, the chip takes ball {taken}")
        order = [output for _, _, output in samples]
        if order != SAMPLES:
            found.append(f"{name}: the samples in time are {' '.join(order)}, not {' '.join(SAMPLES)}")
        for fault in clock_errors(chip, *samples[0][:2], balls):
            clocks.setdefault(fault, []).append(str(lane))
    return found + [f"lanes {' '.join(lanes)}: {fault}" for fault, lanes in clocks.items()]


def register_of(text, net):
    """the match of the pin connections of the input register of the pin `net`"""
    return re.search(rf"^    \.d\({net}\),\n.*?^  \);", text, re.M | re.S)


def in_register(text, net, changes):
    """the text with pin connections of the input register of the pin `net` changed: pin -> net"""
    register = register_of(text, net)
    body = register[0]
    for pin, new in changes.items():
        body = re.sub(rf"\.{pin}\([^()]*\)", lambda _, pin=pin, new=new: f".{pin}({new})", body)
    return text[:register.start()] + body + text[register.end():]


def in_pins(pins_csv, one, other):
    """the text of a pins.csv with two balls exchanged"""
    swap = {one: other, other: one}
    return re.sub(r"^\w+(?=,)", lambda m: swap.get(m[0], m[0]), pins_csv, flags=re.M)


def lane_damages(text, pins_csv):
    """one damage per kind of fault: prints the line that names it, returns the kinds not found"""
    outputs = re.search(r"\.d\(lane_b7\),.*?\.q0\(([^()]*)\),.*?\.q1\(([^()]*)\)", text, re.S)
    clocks = dict(re.findall(r"\.(pclk|sclk)\(([^()]*)\)", register_of(text, "lane_b1")[0]))
    missed = []
    for kind, bad_text, bad_pins, want in (
            ("ball: B3 and B2 exchanged in pins.csv", text, in_pins(pins_csv, "B3", "B2"),
             "lane 0 (group A bit 0): the board has ball B3, the chip takes ball B2"),
            ("lane number: bits 1 and 2 of group A exchanged", exchanged(text, "lane_a1", "lane_a2"), pins_csv,
             "lane 1 (group A bit 1): the board has ball B2, the chip takes ball C1"),
            ("group: bit 3 of A and B exchanged", exchanged(text, "lane_a3", "lane_b3"), pins_csv,
             "lane 11 (group B bit 3): the board has ball L3, the chip takes ball C3"),
            ("sample order: q0 and q1 of lane 15 exchanged", in_register(text, "lane_b7", {"q0": outputs[2], "q1": outputs[1]}),
             pins_csv, "lane 15 (group B bit 7): the samples in time are q1 q0 q2 q3"),
            ("word clock: lane 5 on the core clock", in_register(text, "lane_a5", {"pclk": "core_clk"}), pins_csv,
             "lanes 5: word clock (pclk): the board has the capture clock on ball K3, the chip takes the PLL with reference ball T7"),
            ("bit clock: lane 8 on the core clock", in_register(text, "lane_b0", {"sclk": "core_clk"}), pins_csv,
             "lanes 8: bit clock (sclk): the board has the capture clock on ball K3, the chip takes the PLL with reference ball T7"),
            ("clock pins: both clocks of lane 9 exchanged",
             in_register(text, "lane_b1", {"pclk": clocks["sclk"], "sclk": clocks["pclk"]}), pins_csv,
             "lanes 9: word clock is not half the bit clock"),
            ("K3: the oscillator as reference of the link PLL", text.replace(".refclk(link_clk)", ".refclk(clk_in_pad)"), pins_csv,
             "lanes 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15: bit clock (sclk): the board has the capture clock on ball K3"),
            ("K3: exchanged with H4 in pins.csv", text, in_pins(pins_csv, "K3", "H4"),
             "the chip takes the PLL with reference ball H4")):
        line = next((line for line in lane_errors(bad_text, bad_pins) if want in line), None)
        if line:
            print(f"damage ({kind}): caught by '{line}'")
        else:
            missed.append(f"the check does not see the damage ({kind})")
    return missed


def main(argv):
    if len(argv) != 1:
        sys.exit(__doc__)
    with open(argv[0], encoding="utf-8") as f:
        text = f.read()
    if BOARD.has_link:
        with open(BOARD.pins_csv, encoding="utf-8") as f:
            pins_csv = f.read()
        wrong = lane_errors(text, pins_csv) or lane_damages(text, pins_csv)
    else:
        wrong = errors(text) or parallel_damages(text)
    for line in wrong:
        print("BAD", line)
    print("ADC_PINS", "FAIL" if wrong else "PASS", argv[0])
    return 1 if wrong else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
