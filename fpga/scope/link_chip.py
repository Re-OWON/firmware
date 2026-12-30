# Chip top of a board with an LVDS converter link (docs/developer/50-lvds-board.md): chip.py with
# the clock part and the pads of the link, and the block u_link (link.py) beside the core. emit.py
# takes this class for a board with BOARD.has_link.
from amaranth.hdl import DomainRenamer, ResetInserter
from amaranth.lib.wiring import connect

from boards import BOARD
from common.eg4 import keep_reg
from common.link_clocks import LinkClocks
from .chip import Chip
from .link import Link
from .link_pads import CLOCK_OUTPUTS, LinkPads
from .noreset import holds


class LinkChip(Chip):
    # the unit test bank counts clocks that this board does not have (testbank.py)
    CLOCKS, PADS, KINDS = LinkClocks, LinkPads, ("product",)

    def phase_stepper(self, clocks, core):
        # the capture phase is set in the ADC: its register 0x29, a word sent through the rows
        # 0xE4 and 0xE5
        return ()

    def add_converter(self, m, clocks, core, pads):
        self.blocks["u_link"] = link = Link()
        # reset as for the blocks of the core (top.py)
        released = keep_reg(m, "link_released", clocks.released["core"], "core")
        holds(released)
        m.submodules.u_link = ResetInserter({"core": ~released})(DomainRenamer({"sync": "core"})(link))
        connect(m, link.adc, core.adc)
        connect(m, core.link_writes, link.wstream)
        m.d.comb += [
            core.link_status.eq(link.status), link.sleep_adc.eq(pads.sleep.sleep_adc),
            # the board has no analog switch: the capture part puts a channel that is on alone on both lanes
            link.solo.eq(core.board.adc_mux),
            clocks.link_clk.eq(self.pins["link_clk"]), clocks.link_reset.eq(link.link_reset),
            link.pll0_lock.eq(clocks.lock[1]), link.lanes.eq(pads.lanes),
            pads.link_reset.eq(link.link_reset),
            *([pads.adc_clock_off.eq(link.adc_clock_off)] if CLOCK_OUTPUTS else ()),
            *(getattr(pads, field).eq(getattr(link, field)) for field in BOARD.board_pins.LINK_PINS),
        ]
