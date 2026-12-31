# Core top: instantiates the blocks and wires them by the docs/31 interfaces (block list and data
# flow: docs/developer/30-amaranth-fpga, Components). Clock domains core / lcd are inputs (clocks.py drives
# them; DOMAINS in iface.py). The chip top with clocks, pads and the reload trigger is chip.py
# (docs/43). Host registers: the facade over regmap_v3 (docs/46). Image variants: one ImageSpec
# (kind, build) per image, built only by the CLI entry emit.py (environment HDS_IMAGE / HDS_BUILD)
# and passed down chip.py -> Top: product (default), debug (product + page 1 of the unit test
# bank) and unit (product + the whole bank with the delay measurement); the core is the same in
# all. This module reads no environment. Verification: fpga/scope/verify/chip/, fpga/scope/verify/cosim/.
from dataclasses import dataclass
from types import SimpleNamespace

from amaranth.hdl import *
from amaranth.lib import data, wiring
from amaranth.lib.wiring import In, Out, connect

from .iface import *
from boards import BOARD
from common.eg4 import keep_reg
from .noreset import holds
from .link import LinkStatus
from .frontend import FrontEnd
from .trigger import Trigger, TrigSweep, TrigTypeRow
from .record_capture import RecordCapture
from .store import Store
from .readout import Readout
from .stats import Stats
from .xy import Xy
from .compose import Compose
from .gen import Gen
from .fectl import FeCtl
from .facade import Facade
from . import regmap_v3


# the blocks of the core, by name = module name (design order = the order of the facade's per-block
# ports; emit.py reads this list for its block emits); Top builds each from here, the facade with
# the arguments of the image. Traces, measurements and the FFT view have no block: the firmware
# computes them
BLOCKS = {
    "frontend": FrontEnd, "trigger": Trigger, "recorder": RecordCapture, "store": Store, "readout": Readout, "stats": Stats,
    "compose": Compose, "gen": Gen, "fectl": FeCtl, "facade": Facade, "xy": Xy,
}


@dataclass(frozen=True)
class ImageSpec:
    """one image: kind = "product" | "debug" | "unit" (regmap_v3.IMAGE_KINDS, read at 0x05; debug =
    the product logic plus page 1 of the unit test bank, unit = plus the whole bank, chip.py),
    build = build word 0x06 (first 4 hex digits of the image commit, 0 = unset). Built only by the
    CLI entry (emit.py)."""
    kind: str
    build: int

    def __post_init__(self):
        if self.kind not in regmap_v3.IMAGE_KINDS:
            raise ValueError("ImageSpec kind %r: not one of %s" % (self.kind, ", ".join(regmap_v3.IMAGE_KINDS)))


class Top(wiring.Component):
    # both readers fetch groups of 4 words: address bits 1:0 = 0
    tied = ("store.rd_xy__addr", "store.rd_host__addr")

    def __init__(self, spec, own_domains=True):
        """The Facade decodes regmap_v3 (interface v3, docs/46). spec = the image (ImageSpec): its
        kind (0x05), build word (0x06). own_domains: the core defines the clock domains `core` and
        `lcd` (DOMAINS) and drives them from `clk` (the core emitted alone); False = a parent
        defines them (chip.py: its pads and test bank use them too, so they must belong to the
        parent, not to a sibling)."""
        if not isinstance(spec, ImageSpec):
            raise TypeError("Top(spec): an ImageSpec (built by emit.py), not %r" % (spec,))
        self.spec = spec
        self.own_domains = own_domains
        # clk: the clock inputs of the core emitted alone (testbenches, the co-simulation model,
        # block synthesis); in the chip the parent drives the domains and the core has none.
        # released (`core`): 0 = the core is held in reset; the core emitted alone starts from its
        # power-up values instead
        own = {"clk": In(data.StructLayout({d: 1 for d in DOMAINS}))} if own_domains else {"released": In(1)}
        super().__init__({**own, "adc": In(AdcIn), "exmc": In(Exmc), "dac": Out(14), "lcd": Out(Lcd),
                          "board": Out(Board), "gen_pins": Out(GenPins),
                          # chip pad layer (clocks.py, pads.py, docs/43): commands (cmd_cap_phase),
                          # top_settings (cap_phase, sleep), the switch of the DAC clock pad
                          "cmd": Out(Commands), "top_settings": Out(TopSettings), "dac_clk_on": Out(1),
                          # shared core timebase: core clock count since the release of the core
                          # from reset (0 while it is held), counted here (trigger, stats); out to
                          # the unit test bank, which reads it as its `core` clock row (testbank.py)
                          "timebase": Out(TIME_BITS),
                          # link.py stands beside the core: its write stream and its status record
                          **({"link_writes": Out(WStream), "link_status": In(LinkStatus)} if BOARD.has_link else {})})

    def elaborate(self, platform):
        m = Module()
        if self.own_domains:
            for d in DOMAINS:
                m.domains += ClockDomain(d)
                # clock inputs (undriven = constant logic)
                m.d.comb += ClockSignal(d).eq(self.clk[d])

        def core(name, blk):
            blk = DomainRenamer({"sync": "core"})(blk)
            if self.own_domains:
                return blk
            # Which registers have a reset (docs/43). The reset is the default. A register of a
            # block may be reset_less only in one of two classes:
            # - It holds: its enable is 0 for any pad input while the registers with a reset are at
            #   their reset values. It then keeps its power-up value, also on an irregular clock
            #   edge during the release.
            # - It is read only under a valid bit that has a reset. Its value during the reset does
            #   not matter.
            # In doubt: reset, because a forgotten counter without a reset fails silently. The
            # registers that pads.py and clocks.py clock with `core` have no reset, because the
            # domain itself has none. They hold because their inputs come from registers that are
            # held. One reset register per block: a single one for all flip-flops of `core` would
            # have too long a net for one clock, and the router has no path from a global buffer to
            # a set / reset pin. All blocks start with the same clock edge. Active low, because the
            # chip powers a flip-flop up to 0 (= reset)
            released = keep_reg(m, name + "_released", self.released, "core")
            holds(released)
            return ResetInserter({"core": ~released})(blk)

        # block_order: the blocks, then the pad layer pads.py + clocks.py ("top" in the register
        # table)
        facade_args = {"kind": self.spec.kind, "build": self.spec.build, "block_order": (*BLOCKS, "top")}
        self.blocks = {name: cls(**facade_args) if cls is Facade else cls() for name, cls in BLOCKS.items()}
        b = SimpleNamespace(**self.blocks)
        for name, blk in self.blocks.items():
            m.submodules[name] = core(name, blk)

        # Connections. Amaranth gives a block input that is left out here a constant 0 without a
        # message; emit.py finds it in the emitted text (port_check.py) and refuses to write the
        # file.
        # Sample streams and record parts: docs/developer/31-interfaces.md, mechanisms A and B.
        connect(m, wiring.flipped(self.adc), b.frontend.adc)
        connect(m, b.frontend.rec, b.recorder.rec)
        connect(m, b.frontend.raw, b.trigger.raw)
        connect(m, b.frontend.raw, b.stats.raw)
        connect(m, b.trigger.trig, b.recorder.trig)
        connect(m, b.recorder.store_wr, b.store.wr)
        connect(m, b.xy.take, b.recorder.take_xy)
        connect(m, b.xy.rd, b.store.rd_xy)
        connect(m, b.readout.take, b.recorder.take_host)
        connect(m, b.readout.rd, b.store.rd_host)
        connect(m, b.xy.plane, b.compose.xy_plane)       # XY picture, frame toggle back

        # host bus and registers (docs/31 mechanisms C, D; which block has which port: the register
        # table, regmap_v3)
        connect(m, wiring.flipped(self.exmc), b.facade.exmc)
        trig_type = data.View(TrigTypeRow, b.facade.trigger_settings.trig_type)
        m.d.comb += [
            b.frontend.settings.eq(b.facade.frontend_settings),
            b.trigger.settings.eq(b.facade.trigger_settings),
            b.trigger.qualifier.on.eq(trig_type.qual_on),
            b.trigger.qualifier.low.eq(trig_type.qual_low),
            b.trigger.restart.eq(b.facade.trigger_restart),
            b.trigger.thresholds_written.eq(b.facade.thresholds_written),
            b.trigger.front_end_changed.eq(b.facade.front_end_changed),
            b.trigger.cmd.eq(b.facade.cmd),
            b.facade.trigger_status.eq(b.trigger.status),
            b.readout.settings.eq(b.facade.readout_settings),
            b.readout.cmd.eq(b.facade.cmd),
            b.facade.readout_status.eq(b.readout.status),
            b.compose.settings.eq(b.facade.compose_settings),
            b.compose.cmd.eq(b.facade.cmd),
            b.facade.compose_status.eq(b.compose.status),
            b.gen.settings.eq(b.facade.gen_settings),
            b.gen.cmd.eq(b.facade.cmd),
            b.fectl.settings.eq(b.facade.fectl_settings),
            b.xy.settings.eq(b.facade.xy_settings),
            b.stats.cmd.eq(b.facade.cmd),
            b.facade.stats_status.eq(b.stats.status),
        ]
        # The recorder has no settings / status ports: each of its ports is the port of the part
        # inside that has the signal, with the same name and width (iface.py RecordCapturePorts),
        # and the record model bench replays those ports. So the structs of the register table are
        # taken apart here
        recorder_settings, recorder_status = b.facade.recorder_settings, b.facade.recorder_status
        m.d.comb += [
            b.recorder.restart.eq(b.facade.cmd.record_start),
            b.frontend.restart.eq(b.facade.cmd.record_start),
            b.recorder.run.eq(recorder_settings.run), b.recorder.stop_req.eq(recorder_settings.stop_req),
            b.recorder.mode.n.eq(recorder_settings.n), b.recorder.mode.sequence.eq(recorder_settings.sequence),
            b.recorder.mode.roll.eq(recorder_settings.roll),
            b.recorder.single_sweep.eq(recorder_settings.trig_sweep == TrigSweep.SINGLE),
            b.recorder.lengths.pre.eq(recorder_settings.pre), b.recorder.lengths.post.eq(recorder_settings.post),
            b.recorder.seg_sel.eq(recorder_settings.seg_sel),
            recorder_status.stopped.eq(b.recorder.stopped), recorder_status.done_any.eq(b.recorder.done_any),
            recorder_status.seg_count.eq(b.recorder.seg_count), recorder_status.seg_time.eq(b.recorder.seg_time),
            recorder_status.record_done.eq(b.recorder.record_done),
        ]
        connect(m, b.facade.wstream, b.compose.wstream)  # overlay, spans, palette
        connect(m, b.facade.wstream, b.gen.wstream)      # generator table
        connect(m, b.facade.wstream, b.fectl.wstream)    # display words
        connect(m, b.readout.fifo, b.facade.record_fifo)
        connect(m, b.compose.shot_fifo, b.facade.shot_fifo)

        if BOARD.has_link:
            connect(m, b.facade.wstream, wiring.flipped(self.link_writes))
            m.d.comb += b.facade.link_status.eq(self.link_status)

        # to the pad layer (chip.py)
        m.d.comb += [self.cmd.eq(b.facade.cmd), self.top_settings.eq(b.facade.top_settings)]

        # shared core timebase: one counter from the release of the core, read by trigger and stats
        m.d.core += self.timebase.eq(self.timebase + 1)
        if not self.own_domains:
            with m.If(~self.released):
                m.d.core += self.timebase.eq(0)
        m.d.comb += b.trigger.timebase.eq(self.timebase[:len(b.trigger.timebase)])
        m.d.comb += b.stats.timebase.eq(self.timebase[:len(b.stats.timebase)])

        # pads
        m.d.comb += [self.dac.eq(b.gen.dac), self.dac_clk_on.eq(b.gen.dac_clk_on)]
        connect(m, b.gen.pins, wiring.flipped(self.gen_pins))
        connect(m, b.compose.lcd, wiring.flipped(self.lcd))
        connect(m, b.fectl.board, wiring.flipped(self.board))
        return m
