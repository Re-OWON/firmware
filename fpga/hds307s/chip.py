# Chip top hds307s_fpga (spec docs/43): what place and route builds into the bitstream. One top-level port per chip pin
# (pins.py), named as the pin (the flow, the SDC and the cosim test benches address these names); the clock / IO layer
# is ONE submodule u_clk_io (clk_io.py) and the core `Top` (top.py) sits inside it as u_core. The submodule name is part
# of the flow (HIER_STRIP removes "u_clk_io."). Chip(spec): the image (top.ImageSpec, built by emit.py);
# the unit image (spec.reduced) = the on-device test image (reduced core, unit test bank, pull-probe input ports). Emit: `python -m hds307s.emit chip OUTDIR` (module name hds307s_fpga).
# Verification: fpga/verify/chip/verify.sh (chip testbench + budget synthesis), fpga/verify/chip/pnr.sh (place and route).
from amaranth.hdl import Elaboratable, IOPort, Module, Signal

from .clk_io import ClkIO
from .pins import PINS
from .probe import probe_pins


class Chip(Elaboratable):
    def __init__(self, spec):
        self.spec = spec            # the image (top.ImageSpec)
        self.pins = {}
        for name, direction in PINS:
            self.pins[name] = IOPort(1, name=name) if direction == "io" else Signal(name=name)
        self.probe = [port for port, *_ in probe_pins()] if spec.reduced else []   # pull-probe inputs (probe.py)
        for name in self.probe:
            self.pins[name] = Signal(name=name)

    def ports(self):
        return [self.pins[name] for name, direction in PINS if direction != "io"] + [self.pins[n] for n in self.probe]

    def elaborate(self, platform):
        m = Module()
        m.submodules.u_clk_io = ClkIO(self.pins, self.spec)
        return m
