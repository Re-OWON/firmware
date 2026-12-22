# Core top: instantiates the blocks and wires them by the docs/31 interfaces (block list and data flow: docs/30-amaranth-fpga §2).
# Clock domains core / dac / lcd / fe are inputs (clocks.py drives them; DOMAINS in iface.py). The chip top with
# clocks, pads and the multiboot latch is chip.py (docs/43). Host registers: the facade over regmap_v3
# (docs/46). Image variants: one ImageSpec (name, caps, build) per image, built only by the CLI entry emit.py
# (environment HDS_REDUCED / HDS_TEST_FLAG / HDS_BUILD) and passed down chip.py -> Top: product (default),
# test (test flag) and unit (product + unit test bank + pull probe). The core is the same in all. This module reads no
# environment, so a testbench result does not depend on the shell.
# Verification: fpga/verify/chip/ (chip testbench + budget synthesis), fpga/verify/cosim/ (Verilator model of the core).
from dataclasses import dataclass
from types import SimpleNamespace

from amaranth.hdl import *
from amaranth.lib import data, wiring
from amaranth.lib.wiring import In, Out, connect

from .iface import *
from .frontend import FrontEnd
from .trigger import Trigger
from .recorder import Recorder
from .store import Store
from .readout import Readout
from .stats import Stats
from .xy import Xy
from .compose import Compose
from .gen import Gen
from .fectl import FeCtl
from .facade import Facade
from . import regmap_v3
from .eg4 import carry


# the blocks of the core, by name = module name (design order = the order of the facade's per-block ports; emit.py reads
# this list for its block emits); Top builds each from here, compose and facade with the arguments of the image
BLOCKS = {
    "frontend": FrontEnd, "trigger": Trigger, "recorder": Recorder, "store": Store, "readout": Readout, "stats": Stats,
    "compose": Compose, "gen": Gen, "fectl": FeCtl, "facade": Facade, "xy": Xy,
}

# trace render, measure and the FFT view are MCU work (D-ONE-VERSION; docs/46 caps bits 1-2 reserved)


@dataclass(frozen=True)
class ImageSpec:
    """one image: name = "product" | "test" | "unit" (unit = the product logic plus the unit
    test bank and the pull probe, chip.py), caps = caps word 0x05 (regmap_v3.image_caps), build = build word 0x06
    (first 4 hex digits of the image commit, 0 = unset). Built only by the CLI entry (emit.py)."""
    name: str
    caps: int
    build: int

    def __post_init__(self):
        if self.name not in ("product", "test", "unit"):
            raise ValueError("ImageSpec name %r: not product / test / unit" % (self.name,))

    @property
    def unit(self):
        """the unit image: the chip has the unit test bank with its delay measurement and the pull probe"""
        return self.name == "unit"


class Top(wiring.Component):
    tied = ("store.rd_xy__addr", "store.rd_host__addr")      # both readers fetch groups of 4 words: address bits 1:0 = 0

    def __init__(self, spec):
        """The Facade decodes regmap_v3 (interface v3, docs/46). spec = the image (ImageSpec): its caps word (0x05),
        build word (0x06)."""
        if not isinstance(spec, ImageSpec):
            raise TypeError("Top(spec): an ImageSpec (built by emit.py), not %r" % (spec,))
        self.spec = spec
        self.caps, self.build = spec.caps, spec.build
        super().__init__({"clk": In(data.StructLayout({d: 1 for d in DOMAINS})), "adc": In(AdcIn), "exmc": In(Exmc), "dac": Out(14), "lcd": Out(Lcd), "ser": Out(FeSerial),
                          "board": Out(Board), "gen_pins": Out(GenPins),
                          # chip pad layer (clocks.py, pads.py, docs/43): commands (cmd_cap_phase), top_settings
                          # (cap_phase, ets_dac_phase, toggle_ctl, toggle_half), gen_on (bit 0)
                          "cmd": Out(Commands), "top_settings": Out(settings_layout("top")), "gen_on": Out(1),
                          # shared core timebase: free-running core clock count since power-up, counted here (trigger,
                          # stats); out to the unit test bank, which reads it as its `core` clock row (testbank.py)
                          "timebase": Out(TIME_BITS)})

    def has_row(self, name):
        """the v3 row `name` exists in this image (its caps bit set, regmap_v3.has_row)"""
        return regmap_v3.has_row(regmap_v3.ADDR[name], self.caps)

    def elaborate(self, platform):
        m = Module()
        for d in DOMAINS:
            m.domains += ClockDomain(d)
            m.d.comb += ClockSignal(d).eq(self.clk[d])   # clock inputs, driven by chip.py (undriven = constant logic)
        core = lambda blk: DomainRenamer({"sync": "core"})(blk)
        args = {name: {} for name in BLOCKS}
        # the screenshot buffer only where its rows exist (0xA0-0xA5, caps shotbuf)
        args["compose"] = {"shotbuf": self.has_row("shot_ready"), "span3": bool(self.caps >> regmap_v3.CAPS["span3"] & 1)}
        # block_order: the blocks, then the pad layer pads.py + clocks.py ("top" in the register table)
        args["facade"] = {"caps": self.caps, "build": self.build, "block_order": (*BLOCKS, "top")}
        self.blocks = {name: cls(**args[name]) for name, cls in BLOCKS.items()}
        b = SimpleNamespace(**self.blocks)
        for name, blk in self.blocks.items():
            m.submodules[name] = core(blk)

        # Connections. Amaranth gives a block input that is left out here a constant 0 without a message; emit.py finds it
        # in the emitted text (port_check.py) and refuses to write the file.
        # samples and records (docs/31 mechanisms A, B)
        connect(m, wiring.flipped(self.adc), b.frontend.adc)
        connect(m, b.frontend.rec, b.recorder.rec)
        connect(m, b.frontend.raw, b.trigger.raw)
        connect(m, b.frontend.raw, b.stats.raw)
        connect(m, b.trigger.trig, b.recorder.trig)
        connect(m, b.recorder.store_wr, b.store.wr)
        connect(m, b.xy.slot, b.recorder.slot_xy)
        connect(m, b.xy.rd, b.store.rd_xy)
        connect(m, b.readout.slot, b.recorder.slot_host)
        connect(m, b.readout.rd, b.store.rd_host)
        connect(m, b.xy.plane, b.compose.xy_plane)       # XY picture, frame toggle back

        # host bus and registers (docs/31 mechanisms C, D; which block has which port: the register table, regmap_v3)
        connect(m, wiring.flipped(self.exmc), b.facade.exmc)
        m.d.comb += [
            b.frontend.settings.eq(b.facade.frontend_settings),
            b.trigger.settings.eq(b.facade.trigger_settings),
            b.trigger.cmd.eq(b.facade.cmd),
            b.facade.trigger_status.eq(b.trigger.status),
            b.recorder.settings.eq(b.facade.recorder_settings),
            b.recorder.cmd.eq(b.facade.cmd),
            b.facade.recorder_status.eq(b.recorder.status),
            b.readout.settings.eq(b.facade.readout_settings),
            b.readout.cmd.eq(b.facade.cmd),
            b.facade.readout_status.eq(b.readout.status),
            b.compose.settings.eq(b.facade.compose_settings),
            b.compose.cmd.eq(b.facade.cmd),
            b.facade.compose_status.eq(b.compose.status),
            b.gen.settings.eq(b.facade.gen_settings),
            b.fectl.settings.eq(b.facade.fectl_settings),
            b.xy.settings.eq(b.facade.xy_settings),
            b.stats.cmd.eq(b.facade.cmd),
            b.facade.stats_status.eq(b.stats.status),
        ]
        connect(m, b.facade.wstream, b.compose.wstream)  # spans, palette, screenshot reads
        connect(m, b.facade.wstream, b.gen.wstream)      # generator table
        connect(m, b.readout.fifo_ch1, b.facade.fifo_ch1)
        connect(m, b.readout.fifo_ch2, b.facade.fifo_ch2)
        connect(m, b.compose.shot, b.facade.shot)

        # to the pad layer (chip.py)
        m.d.comb += [self.cmd.eq(b.facade.cmd), self.top_settings.eq(b.facade.top_settings),
                     self.gen_on.eq(b.facade.gen_settings.gen_on[0])]

        # shared core timebase: one free-running counter (adder on carry()), read by trigger and stats
        m.d.core += self.timebase.eq(carry(m, "timebase_inc", self.timebase + 1, TIME_BITS))
        m.d.comb += b.trigger.timebase.eq(self.timebase[:len(b.trigger.timebase)])
        m.d.comb += b.stats.timebase.eq(self.timebase[:len(b.stats.timebase)])

        # pads
        m.d.comb += self.dac.eq(b.gen.dac)
        connect(m, b.gen.pins, wiring.flipped(self.gen_pins))
        connect(m, b.compose.lcd, wiring.flipped(self.lcd))
        connect(m, b.fectl.ser, wiring.flipped(self.ser))
        connect(m, b.fectl.board, wiring.flipped(self.board))
        return m
