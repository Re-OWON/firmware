# Core top: instantiates the blocks and wires them by the docs/31 interfaces (block list and data flow: docs/30-amaranth-fpga §2).
# Clock domains core / dac / lcd / fe are inputs (clk_io.py drives them; DOMAINS in iface.py). The chip top with pads,
# PLLs and the multiboot latch is chip.py + clk_io.py (docs/43). Host registers: the facade over regmap_v3
# (docs/46). Image variants: one ImageSpec (name, caps, build) per image, built only by the CLI entry emit.py
# (environment HDS_REDUCED / HDS_TEST_FLAG / HDS_BUILD) and passed down chip.py -> clk_io.py -> Top: product (default),
# test (test flag) and unit (the reduced on-device test image: the data path is left out). This module reads no
# environment, so a testbench result does not depend on the shell.
# Verification: fpga/verify/chip/ (chip testbench + budget synthesis), fpga/verify/cosim/ (Verilator model of the core).
from dataclasses import dataclass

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
# this list for its block emits); Top builds each from here, compose and facade with the image's arguments
BLOCKS = {
    "frontend": FrontEnd, "trigger": Trigger, "recorder": Recorder, "store": Store, "readout": Readout, "stats": Stats,
    "compose": Compose, "gen": Gen, "fectl": FeCtl, "facade": Facade, "xy": Xy,
}

# reduced image (on-device test builds): host facade, board pins, generator and LCD compose only; the data path
# (DATA_PATH) is left out, its facade inputs read 0
DATA_PATH = ("frontend", "trigger", "recorder", "store", "readout", "stats", "xy")
# trace render, measure and the FFT view are MCU work (D-ONE-VERSION; docs/46 caps bits 1-2 reserved)
# XY block (xy.py): present with caps bit 'xy'; recorder / store reader 'xy'


class PortLedger:
    """the port ledger of Top.elaborate: every block port it wires is taken through port() (wire() = wiring.connect,
    assign() = a comb .eq onto or from a block port) and recorded as (block name, member path); absent() marks a port
    whose peer block is left out of this image (its In members read 0). check() raises naming every port member of
    every block signature (nested signatures recursed) that is not recorded; there is no exception list."""

    def __init__(self, blocks):
        self.blocks, self.done = blocks, {}

    def port(self, blk, path):
        """block `blk`'s port `path` (member name), recorded as wired"""
        if blk not in self.blocks:
            raise ValueError("top: port ledger: block %r is not in this image" % (blk,))
        if path not in self.blocks[blk].signature.members:
            raise ValueError("top: block %r has no %s port (facade wiring)" % (blk, path))
        self.done[(blk, (path,))] = "wired"
        return getattr(self.blocks[blk], path)

    def _end(self, end):
        return self.port(*end) if isinstance(end, tuple) else end    # (block, port) or a Top port / expression

    def wire(self, m, *ends):
        """wiring.connect of the ends; a (block, port) end is recorded"""
        connect(m, *(self._end(e) for e in ends))

    def assign(self, m, dst, src):
        """m.d.comb += dst.eq(src); a (block, port) end is recorded"""
        m.d.comb += self._end(dst).eq(self._end(src))

    def absent(self, blk, path, reason):
        """port `path` of block `blk` left unwired because its peer block is not in this image (reason)"""
        self.port(blk, path)
        self.done[(blk, (path,))] = reason

    def check(self):
        """raise on every unrecorded port member"""
        missing = []
        for name, blk in self.blocks.items():
            for path, member in blk.signature.members.flatten():
                if not member.is_port:
                    continue
                if any((name, path[:n]) in self.done for n in range(1, len(path) + 1)):
                    continue
                missing.append(name + "." + ".".join(str(p) for p in path))
        if missing:
            raise ValueError("top: port ledger: unwired block ports (wire them in Top.elaborate): " + ", ".join(missing))


@dataclass(frozen=True)
class ImageSpec:
    """one image: name = "product" | "test" | "unit" (unit = the reduced on-device test image: data path left out,
    unit test bank + pull probe in clk_io.py / chip.py), caps = caps word 0x05 (regmap_v3.image_caps), build = build word 0x06
    (first 4 hex digits of the image commit, 0 = unset). Built only by the CLI entry (emit.py)."""
    name: str
    caps: int
    build: int

    def __post_init__(self):
        if self.name not in ("product", "test", "unit"):
            raise ValueError("ImageSpec name %r: not product / test / unit" % (self.name,))

    @property
    def reduced(self):
        """the unit image: core without the data path (DATA_PATH), clk_io.py unit test bank + pull probe"""
        return self.name == "unit"


class Top(wiring.Component):
    def __init__(self, spec):
        """The Facade decodes regmap_v3 (interface v3, docs/46). spec = the image (ImageSpec): its caps word (0x05),
        build word (0x06) and whether the data path is built (spec.reduced)."""
        if not isinstance(spec, ImageSpec):
            raise TypeError("Top(spec): an ImageSpec (built by emit.py), not %r" % (spec,))
        self.spec = spec
        self.caps, self.build = spec.caps, spec.build
        super().__init__({"clk": In(data.StructLayout({d: 1 for d in DOMAINS})), "adc": In(AdcIn), "exmc": In(Exmc), "dac": Out(14), "lcd": Out(Lcd), "ser": Out(FeSerial),
                          "board": Out(Board), "gen_pins": Out(GenPins),
                          # chip pad layer (clk_io.py, docs/43): commands (cmd_cap_phase), top_settings
                          # (cap_phase, ets_dac_phase, toggle_ctl, toggle_half), gen_on (bit 0)
                          "cmd": Out(Commands), "top_settings": Out(settings_layout("top")), "gen_on": Out(1),
                          # shared core timebase: free-running core clock count since power-up, counted here (trigger,
                          # stats); out to clk_io.py, whose unit test bank reads it as its `core` clock row (unittest.py)
                          "timebase": Out(TIME_BITS)})

    def has_row(self, name):
        """the v3 row `name` exists in this image (its caps bit set, regmap_v3.has_row)"""
        return regmap_v3.has_row(regmap_v3.ADDR[name], self.caps)

    def elaborate(self, platform):
        m = Module()
        for d in DOMAINS:
            m.domains += ClockDomain(d)
            m.d.comb += ClockSignal(d).eq(self.clk[d])   # clock inputs, driven by clk_io.py (undriven = constant logic)
        core = lambda blk: DomainRenamer({"sync": "core"})(blk)
        make = dict(BLOCKS)
        # the screenshot buffer only where its rows exist (0xA0-0xA5, caps shotbuf)
        make["compose"] = lambda: Compose(shotbuf=self.has_row("shot_ready"), span3=bool(self.caps >> regmap_v3.CAPS["span3"] & 1))
        make["facade"] = lambda: Facade(caps=self.caps, build=self.build, block_order=design_order)
        design_order = tuple(make) + ("top",)        # the blocks, then the pad layer clk_io.py ("top" in regmap_v3 sinks)
        has_xy = bool(self.caps >> regmap_v3.CAPS["xy"] & 1)
        absent = lambda k: (self.spec.reduced and k in DATA_PATH) or (k == "xy" and not has_xy)
        b = {k: cls() for k, cls in make.items() if not absent(k)}       # the blocks of this image, by name
        for name, blk in b.items():
            m.submodules[name] = core(blk)
        # port ledger: every block port below is wired through led (wire / assign / absent); led.check() at the end
        # raises on any block port member left unwired (COUNTER-ZERO)
        led = PortLedger(b)
        no_xy = "XY block left out of this image (caps xy clear, or the unit image): its In members read 0"

        # data path (docs/31 mechanisms A, B)
        if not self.spec.reduced:
            led.wire(m, wiring.flipped(self.adc), ("frontend", "adc"))
            led.wire(m, ("frontend", "rec"), ("recorder", "rec"))
            led.wire(m, ("frontend", "raw"), ("trigger", "raw"))
            led.wire(m, ("frontend", "raw"), ("stats", "raw"))
            led.wire(m, ("trigger", "trig"), ("recorder", "trig"))
            led.wire(m, ("recorder", "store_wr"), ("store", "wr"))
            for reader, slot_port, rd_port in (("xy", "slot_xy", "rd_xy"), ("readout", "slot_host", "rd_host")):
                if reader in b:
                    led.wire(m, (reader, "slot"), ("recorder", slot_port))
                    led.wire(m, (reader, "rd"), ("store", rd_port))
                else:                    # only xy can be absent here (readout is in every full image)
                    led.absent("recorder", slot_port, no_xy)
                    led.absent("store", rd_port, no_xy)
            # live spans: the MCU's span_ptr / span_data reach compose on the write stream, cmd_span_swap as a command
            # (connected below)
            if "xy" in b:                # XY block -> compose's XY plane port (frame toggle back)
                led.wire(m, ("xy", "plane"), ("compose", "xy_plane"))
        if "xy" not in b:
            led.absent("compose", "xy_plane", no_xy)

        # host facade (docs/31 mechanisms C, D): settings / cmd / status of each block = the register table's sinks
        # (regmap_v3 SETTINGS_SINKS, COMMAND_SINKS, STATUS_SOURCES; PROCESS-CUT D3: no hand list), each port by its own
        # set (COUNTER-ZERO 12-12: a top loop keyed on one hand list lost the stats block's cmd / status). A sink block
        # without its port, or not a block of this design, raises (PortLedger.port); a block cmd / status port the table
        # does not wire too (PortLedger.check); never skipped. Order (the emitted assignments): the blocks with
        # settings first, then the settings-less ones, each in design order.
        led.wire(m, wiring.flipped(self.exmc), ("facade", "exmc"))
        rm = regmap_v3
        facade_blocks = rm.SETTINGS_SINKS | rm.COMMAND_SINKS | rm.STATUS_SOURCES
        wired_blocks = sorted(facade_blocks, key=lambda n: (n not in rm.SETTINGS_SINKS, design_order.index(n)
                                                            if n in design_order else len(design_order), n))
        for name in wired_blocks:
            if name == "top":            # settings and commands taken by the pad layer clk_io.py (latches, ADC clock
                continue                 # phase): Top.top_settings / Top.cmd below
            if absent(name):             # left out of this image: its facade inputs read 0
                for port in (name + "_settings", name + "_status"):
                    if port in b["facade"].signature.members:
                        led.absent("facade", port, "block %s left out of this image: its facade inputs read 0" % name)
                continue
            if name in rm.SETTINGS_SINKS:
                led.assign(m, (name, "settings"), ("facade", name + "_settings"))
            if name in rm.COMMAND_SINKS:
                led.assign(m, (name, "cmd"), ("facade", "cmd"))
            if name in rm.STATUS_SOURCES:
                led.assign(m, ("facade", name + "_status"), (name, "status"))
        for blk in ("compose", "gen"):
            led.wire(m, ("facade", "wstream"), (blk, "wstream"))
        # interface v3 status values and event sources (docs/46 §3) travel in the block status records above
        for fifo in ("fifo_ch1", "fifo_ch2"):
            if "readout" in b:
                led.wire(m, ("readout", fifo), ("facade", fifo))
            else:
                led.absent("facade", fifo, "readout left out of this image (unit image): the FIFO rows read 0")
        led.wire(m, ("compose", "shot"), ("facade", "shot"))

        led.assign(m, self.cmd, ("facade", "cmd"))
        led.assign(m, self.top_settings, ("facade", "top_settings"))
        led.assign(m, self.gen_on, led.port("facade", "gen_settings").gen_on[0])

        # shared core timebase: one free-running counter (adder on carry()), read by trigger and stats (gen, fectl: none)
        m.d.core += self.timebase.eq(carry(m, "timebase_inc", self.timebase + 1, TIME_BITS))
        for name in ("trigger", "stats"):
            if name in b:
                led.assign(m, (name, "timebase"), self.timebase[:len(b[name].timebase)])

        # pads
        led.assign(m, self.dac, ("gen", "dac"))
        led.wire(m, ("gen", "pins"), wiring.flipped(self.gen_pins))
        led.wire(m, ("compose", "lcd"), wiring.flipped(self.lcd))
        led.wire(m, ("fectl", "ser"), wiring.flipped(self.ser))
        led.wire(m, ("fectl", "board"), wiring.flipped(self.board))
        led.check()
        return m
