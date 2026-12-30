# The link to the ADC of the LVDS board (docs/developer/50-lvds-board.md, sections 2 to 5): the
# registers of the window 0xE0, the capture part (lvds_capture.py) and the two set-up buses
# (setup_bus.py). It stands beside the core (top.py), which hands it the write stream and reads its
# status record. Only a board with BOARD.has_link has it. `sync` is the core clock with the reset of
# the core; `lane_word` has no reset. Pads, PLL0 and clock buffers are outside.
# Verification: fpga/scope/verify/link/.
from amaranth.hdl import Cat, Module, Signal
from amaranth.lib import data, wiring
from amaranth.lib.wiring import In, Out

from boards import BOARD
from common.clock_table import DOMAIN_MHZ
from .iface import AdcIn, WStream, stream_word
from .lvds_capture import LvdsCapture, SAMPLES, WORD
from .regmap_v3 import ADDR
from .setup_bus import SetupBus


def samples_per_word():
    """samples per lane in one clock of `lane_word`: SAMPLES in each clock of the lane pads"""
    return SAMPLES * round(DOMAIN_MHZ[BOARD.clock_params.LANE_PAD_DOMAIN] / DOMAIN_MHZ["lane_word"])


class LinkStatus(data.Struct):
    """what the read rows 0xE1 and 0xE9 to 0xEF show (rows_link.py)"""
    pll0_locked: 1          # now
    lock_lost: 1            # stays until link_reset or cmd_lane_clear
    slip: 1                 # stays until link_reset or cmd_lane_clear
    s24_busy: 1
    s32_busy: 1
    lane_snap: 64           # one pad word (WORD of lvds_capture.py) on every board
    lane_align_a: 9
    lane_align_b: 9
    link_rate: 16           # unsigned, 0 = no clock on `lane_word`


class LinkCtlRow(data.Struct):
    """row 0xE0; every bit is 1 from power-up"""
    link_reset: 1
    level_r5: 1
    level_r7: 1
    level_p7: 1


class LanePickRow(data.Struct):
    """row 0xE2 of a board with 4 samples a word"""
    sample: 2               # which of the 4 samples of a word goes to the core
    swap: 1                 # 1 = group B on `a`, group A on `b`
    unused: 1
    snap_word: 3            # which word of the snapshot 0xE9 to 0xEC show, 0 = the first in time


class LanePickPairedRow(data.Struct):
    """row 0xE2 of a board with 8 samples a word"""
    unused: 2               # the drift step of the capture part owns the place of the sample
    swap: 1                 # as in LanePickRow
    snap_half: 1            # which pad word of the snapshot word 0xE9 to 0xEC show, 0 = the earlier one
    snap_word: 3            # as in LanePickRow


class Setup24HiRow(data.Struct):
    """row 0xE5"""
    word_hi: 8
    select: 2               # bit 0 = T5, bit 1 = P6: 1 = low during the frame


class Link(wiring.Component):
    """The registers of the write rows are here, not in the facade: the rows come over the write
    stream (rows_link.py). The write of a high row of a set-up bus sends the word."""
    def __init__(self):
        super().__init__({
            # ---- core side, domain sync (= core)
            "wstream": In(WStream),              # Top.link_writes: valid, addr (8), data (16)
            "status": Out(LinkStatus),           # to Top.link_status
            "adc": Out(AdcIn),                   # a, b: one sample per core clock, to Top.adc; 0 while the link is down
            "solo": In(2),                       # the core's GenPins.adc_mux, see LvdsCapture
            "sleep_adc": In(1),                  # row 0xB9 bit 0 (Top.top_settings.sleep), 1 = clock on J6 / K5 off
            # ---- PLL0 and the lane pads
            "lanes": In(WORD),                   # clock of the lane pads: lane n in bits 4n+3:4n, bit 4n first in time
            "pll0_lock": In(1),                  # no clock: lock output of PLL0
            "link_reset": Out(1, init=1),        # sync, a register: reset of PLL0 and of the lane pads
            # ---- pads, sync, each a register or the inverse of one
            "line_r5": Out(1, init=1),           # its level bit, as R7 and P7
            "s24_data": Out(1),                  # T4
            "s24_clock": Out(1),                 # P5
            "s24_select_n": Out(2, init=0b11),   # bit 0 = T5, bit 1 = P6
            "s32_data": Out(1),                  # E8
            "s32_clock": Out(1),                 # ball D8
            "s32_select_n": Out(1, init=1),      # E7
            "line_r7": Out(1, init=1),
            "line_p7": Out(1, init=1),
            "adc_clock_off": Out(1),             # reset of the output registers of J6 and K5
        })

    def elaborate(self, platform):
        m = Module()
        m.submodules.capture = capture = LvdsCapture(samples_per_word())
        m.submodules.setup = setup = SetupBus()

        # ---- write rows. The address compare ends in a register per row; the word is registered
        # beside it, so a row loads, one clock after `valid`, the word that `valid` came with
        stream_data = Signal(16)
        m.d.sync += stream_data.eq(self.wstream.data)

        def row_written(name):
            written = Signal(name=name + "_written")
            m.d.sync += written.eq(stream_word(self.wstream, ADDR[name]))
            return written

        def row_register(name, shape, init):
            register, written = Signal(shape, name=name, init=init), row_written(name)
            with m.If(written):
                m.d.sync += Cat(register).eq(stream_data)
            return register, written

        # HYPOTHESIS: 1 on ball R5 does not hold the ADC in reset; its level on a running board, or in a
        # simulation of the original FPGA image after its start, would prove it
        ctl, _ = row_register("link_ctl", LinkCtlRow, dict(link_reset=1, level_r5=1, level_r7=1, level_p7=1))
        pick, _ = row_register("lane_pick", LanePickPairedRow if capture.paired else LanePickRow, {})
        s24_lo, _ = row_register("setup24_lo", 16, 0)
        s24_hi, s24_written = row_register("setup24_hi", Setup24HiRow, {})
        s32_lo, _ = row_register("setup32_lo", 16, 0)
        s32_hi, s32_written = row_register("setup32_hi", 16, 0)
        # one clock after the high row is loaded, the word is complete
        s24_start = Signal()
        s32_start = Signal()
        m.d.sync += [s24_start.eq(s24_written), s32_start.eq(s32_written)]

        m.d.comb += [
            # ---- capture part
            capture.lanes.eq(self.lanes),
            capture.pll0_lock.eq(self.pll0_lock),
            capture.link_reset.eq(ctl.link_reset),
            capture.lane_pick.eq(Cat(pick.unused, pick.swap, pick.snap_half) if capture.paired else Cat(pick.sample, pick.swap)),
            capture.snap_word.eq(pick.snap_word),
            capture.solo.eq(self.solo),
            capture.cmd_lane_clear.eq(row_written("cmd_lane_clear")),
            capture.cmd_lane_snap.eq(row_written("cmd_lane_snap")),
            self.adc.a.eq(capture.adc.a), self.adc.b.eq(capture.adc.b),
            self.link_reset.eq(ctl.link_reset),
            self.line_r5.eq(ctl.level_r5),
            # ---- set-up buses and level lines
            setup.s24_word.eq(Cat(s24_lo, s24_hi.word_hi)), setup.s24_select.eq(s24_hi.select),
            setup.s24_start.eq(s24_start),
            setup.s32_word.eq(Cat(s32_lo, s32_hi)), setup.s32_start.eq(s32_start),
            setup.level_r7.eq(ctl.level_r7), setup.level_p7.eq(ctl.level_p7),
            *(getattr(self, line).eq(getattr(setup, line)) for line in (
                "s24_data", "s24_clock", "s24_select_n", "s32_data", "s32_clock", "s32_select_n",
                "line_r7", "line_p7")),
            # ---- status record
            Cat(self.status.pll0_locked, self.status.lock_lost, self.status.slip).eq(capture.link_status),
            self.status.s24_busy.eq(setup.s24_busy), self.status.s32_busy.eq(setup.s32_busy),
            self.status.lane_snap.eq(Cat(capture.lane_snap)),
            self.status.lane_align_a.eq(capture.lane_align_a),
            self.status.lane_align_b.eq(capture.lane_align_b),
            self.status.link_rate.eq(capture.link_rate),
        ]

        # ---- the clock of the ADC, on from power-up; link_reset does not stop it, because the
        # clock of the link is made from it
        m.d.sync += self.adc_clock_off.eq(self.sleep_adc)
        return m
