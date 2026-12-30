# The link to the ADC of the LVDS board (docs/developer/50-lvds-board.md, sections 2 to 5): the
# registers of the window 0xE0, the capture part (lvds_capture.py) and the two set-up buses
# (setup_bus.py). It stands beside the core (top.py), which hands it the write stream and reads its
# status record. Only a board with BOARD.has_link has it. `sync` is the core clock with the reset of
# the core; `lane_word` and `adc_out` have no reset. Pads, PLL0 and clock buffers are outside.
# Verification: fpga/scope/verify/link/.
from amaranth.hdl import Module
from amaranth.lib import data, wiring
from amaranth.lib.wiring import In, Out

from .iface import AdcIn, WStream
from .lvds_capture import WORD


class LinkStatus(data.Struct):
    """what the read rows 0xE1, 0xE9 to 0xEC, 0xED and 0xEE show (rows_link.py)"""
    pll0_locked: 1          # now
    lock_lost: 1            # stays until link_reset
    slip: 1                 # stays until link_reset
    s24_busy: 1
    s32_busy: 1
    lane_snap: WORD
    lane_align_a: 9
    lane_align_b: 9


class Link(wiring.Component):
    def __init__(self):
        super().__init__({
            # ---- core side, domain sync (= core)
            "wstream": In(WStream),              # Top.link_writes: valid, addr (8), data (16)
            "status": Out(LinkStatus),           # to Top.link_status
            "adc": Out(AdcIn),                   # a, b: one sample per core clock, to Top.adc; 0 while the link is down
            "sleep_adc": In(1),                  # row 0xB9 bit 0 (Top.top_settings.sleep), 1 = clock on J6 / K5 off
            # ---- PLL0 and the lane pads
            "lanes": In(WORD),                   # domain lane_word: lane n in bits 4n+3:4n, bit 4n first in time
            "pll0_lock": In(1),                  # no clock: lock output of PLL0
            "link_reset": Out(1, init=1),        # sync, a register: reset of PLL0 and of the lane pads
            # ---- pads, sync, each a register or the inverse of one
            "link_run": Out(1),                  # ball R5 = not link_reset, 0 from power-up
            "s24_data": Out(1),                  # T4
            "s24_clock": Out(1),                 # P5
            "s24_select_n": Out(2, init=0b11),   # bit 0 = T5, bit 1 = P6
            "s32_data": Out(1),                  # E8
            "s32_clock": Out(1),                 # D8
            "s32_select_n": Out(1, init=1),      # E7
            "line_d6": Out(1, init=1),
            "line_r7": Out(1, init=1),
            "line_p7": Out(1, init=1),
            # ---- domain adc_out, a register: d1 of the output registers of J6 and K5 (d0 = 0)
            "awake": Out(1),
        })

    def elaborate(self, platform):
        return Module()
