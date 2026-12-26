# Undriven block inputs of the emitted chip. Amaranth gives a signal that nothing drives its reset
# value (0 unless set) without a message, so an input left out of the connections of top.py or
# chip.py would run on a constant. In the emitted Verilog such an input is no port of its module but
# a wire with `assign <input> = <constant>;`. undriven() looks for this form in every block; emit.py
# refuses to write the file on a hit. Not seen: two connections swapped, a connection to the wrong
# signal of the same width, a block output that nothing uses, an input that the block itself never
# reads. The testbenches cover those. A part of the design names its children in `blocks` (instance
# name -> object) and in `tied` the inputs that are constant by design ("<instance>.<signal>"), in
# full or in some bits.
#
# foreign_ports(): ports of the emitted chip that are no pin. Amaranth makes ports of the clock and
# the reset of a domain that a part uses and no part above it defines.
import re

from amaranth.hdl import Value
from amaranth.lib import wiring
from amaranth.lib.wiring import In

CONST = r"\d+'h([0-9a-f]+)"


def inputs(part):
    """name -> reset value of the signals that need a driver: the In members of the signature. The chip itself has none, its
    ports are the pins"""
    if not isinstance(part, wiring.Component):
        return {}
    signals = [Value.cast(value) for _, member, value in part.signature.flatten(part) if member.flow == In]
    return {signal.name: signal.init for signal in signals}


def modules(text):
    """module name -> body of the emitted Verilog"""
    return {name.lstrip("\\"): body for name, body in
            re.findall(r"^module (\S+?) ?\((.*?)^endmodule", text, re.M | re.S)}


def tree(name, part):
    """[(module name, object)] of a part and everything below it"""
    return [(name, part)] + [x for child, blk in getattr(part, "blocks", {}).items() for x in tree(name + "." + child, blk)]


def undriven(text, top_name, top):
    """the inputs that the emitted text of `top` (module top_name) leaves on their reset value or on constant bits, and the
    domain clocks of any module with a constant, as a sorted list of module.signal names"""
    parts = dict(tree(top_name, top))
    tied = {name + "." + signal for name, part in parts.items() for signal in getattr(part, "tied", ())}
    bodies = modules(text)
    if set(parts) - set(bodies):         # a renamed module would go unchecked
        raise ValueError("no emitted module for " + " ".join(sorted(set(parts) - set(bodies))))
    need = {module: inputs(part) for module, part in parts.items()}
    found = set()
    for module, body in bodies.items():
        part = module
        # an input that only a submodule reads gets its constant there
        while part not in need and "." in part:
            part = part.rpartition(".")[0]
        reset = need.get(part, {})
        for name, bits, value in re.findall(r"^  assign ([^\s\[]+)( ?\[[\d:]+\])? += (.*);$", body, re.M):
            name, constant = name.lstrip("\\"), re.fullmatch(CONST, value)
            if constant and (int(constant[1], 16) == reset.get(name) or re.search(r"(?<!_)_clk$", name)) \
                    or name in reset and (bits and constant or value.startswith("{") and re.search(CONST, value)):
                found.add(module + "." + name)
    return sorted(found - tied)


def foreign_ports(text, top_name, pins):
    """the ports of the emitted module top_name that are not in `pins`, sorted"""
    header = re.search(r"^module %s ?\((.*?)\);" % re.escape(top_name), text, re.M | re.S)
    if not header:
        raise ValueError("no emitted module " + top_name)
    return sorted({name.strip().lstrip("\\") for name in header[1].split(",")} - set(pins))


def constant_pins(text, top_name, outputs, tied):
    """the pins of `outputs` (output pins of the module top_name) that nothing drives: neither an instance output
    connected to the pin (`.pin(pin)`) nor an assignment from a signal. Amaranth gives an output that no part drives its
    reset value, so the pin would sit on `assign pin = 1'h0;` without a message. `tied` = the pins that are constant by
    design; they must be on a constant. Sorted list of pin names (a tied pin on a signal is also listed)"""
    bodies = modules(text)
    if top_name not in bodies:
        raise ValueError("no emitted module " + top_name)
    body = bodies[top_name]
    driven = set(re.findall(r"^\s*\.\\?(\S+?)\s*\(\\?\1\s*\)", body, re.M))
    for name, value in re.findall(r"^  assign \\?(\S+) += (.*);$", body, re.M):
        if not re.fullmatch(CONST, value):
            driven.add(name)
    return sorted(pin for pin in outputs if (pin in driven) == (pin in tied))
