# Serial pattern trigger engine (docs/33 section 2.2), trigger type 6. A frame starts at a start
# condition, takes N samples of the data line's hysteresis state and hits at the N-th iff (samples ^
# pattern) & mask == 0. Sample i is compared with pattern bit N - 1 - i. The hit is a register,
# valid one clock after the last sample's beat was at the inputs' register. The line and frame
# types, idle count, the limits and the timing: at the class SerialTrigger. Clock domain: core.
# Owner: trigger.py.
from amaranth.hdl import *
from amaranth.lib import data, wiring
from amaranth.lib.wiring import In, Out

from common.eg4 import down_counter

ASYNC, I2C, SPI = range(3)              # ser_cfg.mode
PLAIN, CAN, UART_PAIR = range(3)        # ser_cfg.framing


# packed settings row, sub-fields from bit 0 up (Row.packed in the register table); viewed with
# data.View(SerCfgRow, value) at the use
class SerCfgRow(data.Struct):
    n_minus_1: 6
    mode: 2
    spi_falling: 1
    idle: 4
    framing: 2


CFG_BITS = SerCfgRow.as_shape().size       # the ser_cfg row


# Line type (ser_cfg.mode):
#   ASYNC  start = a data edge in the slope direction after K idle bit cells; samples at T/2 + i T
#          clocks after it
#   I2C    start = data falls while the clock is high (also inside a frame); samples at the rising
#          clock edges
#   SPI    start = the first clock edge of the selected polarity after a pause, also inside a frame;
#          it is sample 0, the next N - 1 edges of that polarity follow
# Frame type (ser_cfg.framing), for ASYNC:
#   PLAIN      N samples one bit period apart
#   CAN        bit stuffing: the sample after 5 equal ones is not taken, a 6th equal one drops the
#              frame. Every start edge inside the frame restarts the bit grid. K is CAN_IDLE, more
#              than stuffing allows inside a frame
#   UART_PAIR  two UART bytes of F = N / 2 bits. After each byte the frame waits for the next start
#              edge, which restarts the bit grid. From the second byte on the latest two bytes are
#              compared at the end of every byte; the frame never ends
# Idle count (ASYNC): steps T/2 + i T clocks after the last change of the data line, saturates at
#   15. A settings write counts as such a change: rest seen under the old settings opens no frame.
# SPI pause: more than 4 clock periods between two selected edges, or more than 2^20 clocks (8.4 ms)
#   since the last one or the settings write. The period is measured between edges: the latest
#   interval that was no pause, or the latest one when the one before it was a pause too (a clock
#   that became slower). Until one is in, the 8.4 ms count alone. A clock slower than 119 Hz
#   restarts at every edge and never completes a frame.
# Limits, kept by the firmware (serial_rows.rs): T >= MIN_PERIOD for ASYNC; I2C and SPI use neither
# T nor K; 2 <= N <= 64; the mask is 0 above bit N - 1; N even for UART_PAIR.
# Timing: two samples are at least 2 clocks apart (I2C, SPI: one clock edge of a polarity per 2
# beats), so the compare of the earlier samples and the decodes of the sample counter each have a
# clock of their own. ASYNC samples are at least MIN_PERIOD / 2 clocks apart, also around a restart
# of the bit grid: the stuff-bit decision has a clock more. Settings: every value derived from a row
# is one register behind it. `cfg_chg` stops the engine from the clock after a write until these
# registers have settled, so no frame and no hit mixes old and new values. A frame starts at the
# earliest with the beat after the restart beat: a change of the line at that beat can come from the
# write alone. A write of a threshold does not stop the engine: only if the data line (I2C, SPI:
# or the clock line) changes at the first beat judged by it (`moved`), the engine stops for the next
# clock, as that change can come from the write alone.
class SerialTrigger(wiring.Component):
    PERIOD_BITS = 20                    # T < 2^20 clocks (8.4 ms per bit, >= 120 baud)
    MIN_PERIOD = 16                     # ASYNC: T >= 16 clocks
    FRAME_BITS = 64                     # N <= 64
    CAN_IDLE = 6                        # K of CAN
    STUFF_RUN = 5                       # equal CAN samples before a stuff bit
    INTERVAL_BITS = 20                  # SPI: an interval above 2^20 clocks (8.4 ms) is a pause
    # SPI: .. and one above 2^2 clock periods (GAP_PERIODS in mcu/scope-core/src/decode/spi.rs)
    PAUSE_SHIFT = 2

    def __init__(self):
        super().__init__({
            # stage 3, comb
            "d_lvl": In(1), "d_start": In(1), "d_chg": In(1), "c_lvl": In(1), "single": In(1),
            # registers: d_lvl, c_lvl of the clock before
            "level": In(1), "clock_level": In(1),
            "serial": In(1),            # type 6 selected
            # high from the clock after a settings write to the restart beat (trigger.py)
            "cfg_chg": In(1),
            # this beat is the first one judged by a written threshold (trigger.py)
            "moved": In(1),
            "time": In(self.PERIOD_BITS), "cfg": In(CFG_BITS),
            "pattern": In(self.FRAME_BITS), "mask": In(self.FRAME_BITS),
            "hit": Out(1),
        })

    def elaborate(self, platform):
        m = Module()
        width = self.PERIOD_BITS + 1        # down-counters: the top bit = negative = expired

        # ---- settings ----------------------------------------------------------------------------
        cfg = data.View(SerCfgRow, self.cfg)
        is_async, is_i2c, is_spi = Signal(name="is_async"), Signal(name="is_i2c"), Signal(name="is_spi")
        # the frame types exist for ASYNC only
        framing = Mux(cfg.mode == ASYNC, cfg.framing, PLAIN)
        is_can, is_pair = Signal(name="is_can"), Signal(name="is_pair")
        clock_falling = Signal()
        idle_min = Signal(4)                 # K
        n_last = Signal(6)                   # N - 1
        period = Signal(width)               # T - 2: the counter is negative every T clocks
        # T/2 - 3: load, expiry and the sample register take 3 clocks
        half_period = Signal(width)
        # pattern / mask bit 0: the last sample
        first_bit, first_care = Signal(name="first_bit"), Signal(name="first_care")
        m.d.sync += [is_async.eq(cfg.mode == ASYNC), is_i2c.eq(cfg.mode == I2C), is_spi.eq(cfg.mode == SPI),
                     is_can.eq(framing == CAN), is_pair.eq(framing == UART_PAIR),
                     clock_falling.eq(cfg.spi_falling),
                     idle_min.eq(Mux(framing == CAN, self.CAN_IDLE, cfg.idle)),
                     n_last.eq(cfg.n_minus_1),
                     period.eq(self.time - 2), half_period.eq(self.time[1:] - 3),
                     first_bit.eq(self.pattern[0]), first_care.eq(self.mask[0])]
        byte_last = n_last[1:]               # UART_PAIR: F - 1
        single_bad = Signal()                # I2C, SPI need both channels
        m.d.sync += single_bad.eq(self.single & ~is_async)
        clock_changes = self.c_lvl ^ self.clock_level
        line_moved = Signal()                # the write of a threshold changed a line
        m.d.sync += line_moved.eq(self.moved & (self.d_chg | (clock_changes & ~is_async)))
        abort = self.cfg_chg | ~self.serial | single_bad | line_moved

        # ---- the line ----------------------------------------------------------------------------
        line_changed = Signal()              # the data line, or the engine was stopped
        open_edge = Signal()                 # ASYNC, SPI: an edge that can start a frame
        i2c_start = Signal()
        spi_edge = is_spi & clock_changes & (self.c_lvl ^ clock_falling)
        i2c_edge = is_i2c & clock_changes & self.c_lvl
        m.d.sync += [line_changed.eq(self.d_chg | abort),
                     open_edge.eq(~abort & ((is_async & self.d_start) | spi_edge)),
                     i2c_start.eq(~abort & is_i2c & self.level & ~self.d_lvl & self.clock_level & self.c_lvl)]

        # ---- idle count --------------------------------------------------------------------------
        idle_timer = Signal(width, init=-1)
        idle_step = Signal()
        idle = Signal(4)
        idle_ok = Signal()
        idle_count = Mux(idle_step & (idle != 15), idle + 1, idle)
        m.d.sync += [idle_timer.eq(down_counter(idle_timer, line_changed, half_period, reload=period)),
                     idle_step.eq(idle_timer[-1] & ~line_changed),
                     idle.eq(Mux(line_changed, 0, idle_count)),
                     idle_ok.eq(is_async & Mux(line_changed, idle_min == 0, idle_count >= idle_min))]

        # ---- SPI: the pause between two selected clock edges -----------------------------------
        # clocks since the last edge or stop; holds at its top bit
        interval = Signal(self.INTERVAL_BITS + 1)
        clock_period = Signal(self.INTERVAL_BITS + 1)
        pause = Signal()                     # the edge of `open_edge` ends a pause
        after_pause = Signal()               # the interval before the running one was a pause
        edge_seen = Signal()                 # since the last stop
        # `clock_period` is an interval between two edges since then
        period_known = Signal()
        # two edges are at least 2 clocks apart: the period is in before the next compare.
        # At the compare `interval` is one short of the full interval: >= here is > of the interval
        shorter = (interval[self.PAUSE_SHIFT:] - clock_period)[-1]
        m.d.sync += [interval.eq(interval + ~interval[-1]),
                     pause.eq(is_spi & (interval[-1] | (period_known & ~shorter)))]
        with m.If(open_edge):
            m.d.sync += [interval.eq(1), after_pause.eq(pause), edge_seen.eq(1)]
            with m.If(~pause | after_pause):
                m.d.sync += [clock_period.eq(interval), period_known.eq(edge_seen)]
        with m.If(abort):
            # the restart beat, the last one here, counts as an edge that gives no period
            m.d.sync += [interval.eq(0), edge_seen.eq(0), period_known.eq(0)]

        # ---- frame -------------------------------------------------------------------------------
        running = Signal()                   # samples are taken
        # UART_PAIR: a byte is complete, waiting for the next start edge
        between = Signal()
        start = i2c_start | (open_edge & (pause | (~running & (between | idle_ok))))

        # bit grid and sample strobe. While no frame runs the grid is free, nobody reads its samples
        bit_timer = Signal(width)
        sample = Signal()
        restart_grid = open_edge & (is_can | ~running)
        m.d.sync += [bit_timer.eq(down_counter(bit_timer, restart_grid, half_period, reload=period)),
                     sample.eq((is_async & bit_timer[-1] & ~restart_grid) | spi_edge | i2c_edge)]

        # CAN: run of equal samples; the first sample of a frame makes the count 1 whatever its
        # level
        run_level = Signal()
        run_length = Signal(3)
        stuff_bit = Signal()                 # the next sample is a stuff bit
        equal = self.level == run_level
        m.d.sync += stuff_bit.eq(is_can & (run_length == self.STUFF_RUN))
        with m.If(~running):
            m.d.sync += run_length.eq(0)
        with m.Elif(sample):
            m.d.sync += [run_level.eq(self.level), run_length.eq(Mux(equal, run_length + 1, 1))]

        # samples left after the next one; its decodes are current at the next sample, 2 clocks
        # after the last
        left = Signal(6)
        at_last = Signal()                   # the next sample completes the N samples
        at_end = Signal()                    # .. or the first byte of a pair
        take = sample & ~stuff_bit & (running | pause)
        m.d.sync += [at_last.eq(left == 0),
                     at_end.eq((left == 0) | (is_pair & (left == byte_last + 1)))]
        with m.If(take):
            # UART_PAIR: the next compare is a byte later. SPI: sample 0 is taken with the pause
            m.d.sync += left.eq(Mux(at_last & ~pause, byte_last, Mux(pause, n_last, left) - 1))
        with m.Elif(i2c_start | ~(running | between)):
            m.d.sync += left.eq(n_last)

        stop = sample & Mux(stuff_bit, equal, at_end)
        m.d.sync += [running.eq(~abort & (start | (running & ~stop))),
                     between.eq(~abort & ((is_pair & running & stop) | (between & ~open_edge)))]

        # ---- compare -----------------------------------------------------------------------------
        # the samples before the last one; older frames sit above bit N - 2, where the mask is 0
        samples = Signal(self.FRAME_BITS - 1)
        with m.If(take):
            m.d.sync += samples.eq(Cat(self.level, samples))
        wrong = (samples ^ self.pattern[1:]) & self.mask[1:]
        mismatch = Signal(4)                 # one bit per 16 samples
        m.d.sync += [mismatch.eq(Cat(wrong[16 * k:16 * k + 16].any() for k in range(4))),
                     self.hit.eq(~abort & running & sample & ~stuff_bit & at_last & ~pause & ~mismatch.any()
                                 & ~((self.level ^ first_bit) & first_care))]
        return m
