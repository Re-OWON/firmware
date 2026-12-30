# Set-up buses of the LVDS board (docs/developer/50-lvds-board.md, "Set-up buses"): one sender of
# 24-bit words (S24, the ADC), one of 32-bit words (S32, the clock chip of the second board), and the
# three board lines that a register holds at a level. Clock domain: core; no part of it needs the
# capture clock.
# Verification: fpga/scope/verify/setup_bus/.
from amaranth.hdl import *
from amaranth.lib import wiring
from amaranth.lib.wiring import In, Out

from common.eg4 import pwm

# core clocks per half period of the bus clock: 125 MHz / 400 = 312.5 kHz, 3.2 us per bit
HALF_CLOCKS = 200


class WordSender(wiring.Component):
    """One serial bus. A word leaves high bit first; the receiver takes a bit at the rising clock edge.

    At rest: select lines 1, clock 0, data 0. A frame: the select lines of the word go low together
    with its first bit, half a period later the clock rises; the data changes at the falling edge;
    the falling edge after the last bit takes the select lines high and the data to 0. Levels and
    order of the edges: docs/reverse-engineering/devices/boards.md, "Set-up buses of the LVDS boards".

    `start` is 1 for one clock while `word` and `select` are valid; both may change after it. `busy`
    is 1 from the next clock until half a period after the select lines went high, so two frames
    are always that far apart. A start while busy is 1 is ignored. A word with no select bit is
    sent with all select lines 1: no receiver takes it."""
    def __init__(self, bits, select_lines):
        self.bits = bits
        super().__init__({
            "word": In(bits),
            "select": In(select_lines),       # 1 = this line is low during the frame
            "start": In(1),
            "data": Out(1),
            "clock": Out(1),
            "select_n": Out(select_lines, init=-1),
            "busy": Out(1),
        })

    def elaborate(self, platform):
        m = Module()
        # low and high half of each bit, then the rest between two frames; 0 = no frame
        frame_halves = 2 * self.bits + 1
        halves_left = Signal(range(frame_halves + 1), init=0)
        half_cnt = Signal(range(HALF_CLOCKS), init=0)
        half_end = Signal(init=0)        # loaded at counter HALF_CLOCKS - 2, used one clock later
        # the bit on the wire is the top one; zeros follow the word, so the data rests at 0
        shift = Signal(self.bits, init=0)
        m.d.comb += [self.data.eq(shift[-1]), self.busy.eq(halves_left != 0)]
        m.d.sync += half_end.eq(half_cnt == HALF_CLOCKS - 2)
        with m.If(self.busy):
            pwm(m, half_cnt, half_end)
            with m.If(half_end):
                m.d.sync += halves_left.eq(halves_left - 1)
                with m.If(~halves_left[0]):
                    m.d.sync += [self.clock.eq(0), shift.eq(shift << 1)]
                    with m.If(halves_left == 2):
                        m.d.sync += self.select_n.eq(-1)
                with m.Elif(halves_left != 1):
                    m.d.sync += self.clock.eq(1)
        with m.Elif(self.start):
            m.d.sync += [shift.eq(self.word), self.select_n.eq(~self.select), halves_left.eq(frame_halves)]
        return m


class SetupBus(wiring.Component):
    """Both buses and the level lines. The two senders share nothing: a frame may run on each at the
    same time"""
    def __init__(self):
        super().__init__({
            # S24: balls T4 data, P5 clock; select bit 0 = T5, bit 1 = P6
            "s24_word": In(24), "s24_select": In(2), "s24_start": In(1),
            "s24_data": Out(1), "s24_clock": Out(1), "s24_select_n": Out(2, init=0b11), "s24_busy": Out(1),
            # S32: balls E8 data, D8 clock, E7 select
            "s32_word": In(32), "s32_start": In(1),
            "s32_data": Out(1), "s32_clock": Out(1), "s32_select_n": Out(1, init=1), "s32_busy": Out(1),
            # register bits and their balls, one clock later; 1 from power-up
            "level_d6": In(1), "level_r7": In(1), "level_p7": In(1),
            "line_d6": Out(1, init=1), "line_r7": Out(1, init=1), "line_p7": Out(1, init=1),
        })

    def elaborate(self, platform):
        m = Module()
        m.submodules.s24 = s24 = WordSender(24, 2)
        m.submodules.s32 = s32 = WordSender(32, 1)
        m.d.comb += [
            s24.word.eq(self.s24_word), s24.select.eq(self.s24_select), s24.start.eq(self.s24_start),
            self.s24_data.eq(s24.data), self.s24_clock.eq(s24.clock),
            self.s24_select_n.eq(s24.select_n), self.s24_busy.eq(s24.busy),
            s32.word.eq(self.s32_word), s32.select.eq(1), s32.start.eq(self.s32_start),
            self.s32_data.eq(s32.data), self.s32_clock.eq(s32.clock),
            self.s32_select_n.eq(s32.select_n), self.s32_busy.eq(s32.busy),
        ]
        m.d.sync += [self.line_d6.eq(self.level_d6), self.line_r7.eq(self.level_r7), self.line_p7.eq(self.level_p7)]
        return m
