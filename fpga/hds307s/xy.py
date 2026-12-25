# XY block (contract: docs/47 section 11; rows: docs/46 window 0xD0; y model: docs/38): one dot per element of a DUAL record
# into a 200 x 100 bit XY plane of compose. A frame toggle asks for a record; at the grant it clears
# the hidden plane, draws the whole record there and gives the ring back. The next toggle shows it.
#   y = ((sample + off) x scale >> 10) + pos per channel, dot at column XY_COL0 + y1, row XY_ROW0 - y2
# SINGLE / PEAK record or a channel off: the plane stays empty. The plane RAMs and the picture are in compose.
# Clock domain: core. Verification: fpga/verify/xy/.
from amaranth.hdl import *
from amaranth.lib import data, wiring
from amaranth.lib.wiring import In, Out

from .iface import *
from .eg4 import mult18
from .reader import WordFetch

Y_LIMIT = 100                                   # trace area -100..+99 rows around the centre (docs/38 y row)
Y_TOP = 99                                      # stock simulation: the stock design clips the top at row 20 = y +99 (bottom row 219 = -100)
XY_COL0 = 100                                   # XY column = XY_COL0 + y1: CH1 up -> right (as the stock design on the device)
XY_ROW0 = 99                                    # XY row = XY_ROW0 - y2: CH2 up -> higher row (as stock); screen row = 19 + XY row (box 19-218)

Y_LAT = 7                           # emitted sample -> y / clip registered (s + off reg, sum, 2 DSP stages, shift, + pos, clip)
DRAIN = 15                          # clocks after the last sample: Y_LAT + 3 dot address stages + write, rounded up


# settings of the xy block, handed over by the facade. Each setting is declared here and nowhere else: the register
# table (rows_*.py) names the field and takes its width, sign and place from this struct
class XySettings(data.Struct):
    xy_on: 1
    xy_off_ch1: signed(16)
    xy_scale_ch1: 16
    xy_pos_ch1: signed(16)
    xy_off_ch2: signed(16)
    xy_scale_ch2: 16
    xy_pos_ch2: signed(16)
    roll: 1
    ch_enable: 2


class Xy(wiring.Component):
    def __init__(self):
        super().__init__({
            "take": Out(TakePort),
            "rd": Out(StoreRead),
            "plane": Out(XyPlane),
            "settings": In(XySettings),
        })

    def elaborate(self, platform):
        m = Module()
        st = self.settings

        # ---- settings: copied together at a frame toggle in REST or WAIT
        settings = Signal(XySettings)
        scale = [settings.xy_scale_ch1, settings.xy_scale_ch2]
        pos = [settings.xy_pos_ch1, settings.xy_pos_ch2]
        off = [settings.xy_off_ch1, settings.xy_off_ch2]
        frame_seen, frame_toggle = Signal(name="frame_seen"), Signal(name="frame_toggle")
        m.d.sync += frame_seen.eq(self.plane.frame)
        m.d.comb += frame_toggle.eq(self.plane.frame != frame_seen)

        # ---- the two planes: a complete picture is shown from a frame toggle on, so no LCD frame
        # shows a part of one. After `xy_on` rises nothing is shown before the first new picture:
        # the planes still hold the last ones
        front = Signal(name="front")                     # the plane shown
        complete = Signal(name="complete")               # the hidden plane holds a whole picture
        visible = Signal(name="visible")
        new_frame = [settings.eq(self.settings), front.eq(front ^ complete), complete.eq(0),
                     visible.eq(self.settings.xy_on & (visible | complete))]
        m.d.comb += [self.plane.xy.eq(visible), self.plane.front.eq(front)]

        # ---- take: ASK keeps `want` low for the one clock between two requests. While it waits, each frame toggle withdraws the
        # request and asks again with the new settings; a grant wins over a toggle in its clock
        REST, ASK, WAIT, CLEAR, DRAW = range(5)
        state = Signal(range(5))
        want, kind = Signal(name="want"), Signal(TakeKind, name="kind")
        record = Signal(RecordDesc)
        start, length = record.extent.start, record.extent.length
        m.d.comb += [self.take.want.eq(want), self.take.kind.eq(kind)]
        # used after CLEAR, 20000 clocks after the grant
        dots, len_m1 = Signal(name="dots"), Signal(16, name="len_m1")
        m.d.sync += [dots.eq((record.extent.fmt == FMT_DUAL) & (settings.ch_enable == 0b11)), len_m1.eq(length - 1)]

        plane_addr, plane_last = Signal(16, name="plane_addr"), Signal(name="plane_last")
        fin, drain = Signal(name="fin"), Signal(range(DRAIN + 1), name="drain")
        running = Signal(name="running")                 # state == DRAW as its own flop
        restart = Signal(name="restart")                 # the last clock of CLEAR: sample buffer and counter load
        dot_we, dot_addr = Signal(name="dot_we"), Signal(16, name="dot_addr")
        m.d.comb += [self.plane.xy_we.eq(dot_we), self.plane.xy_addr.eq(dot_addr), self.plane.xy_bit.eq(1)]
        with m.Switch(state):
            with m.Case(REST):
                with m.If(frame_toggle):
                    m.d.sync += [state.eq(ASK), *new_frame]
            with m.Case(ASK):
                m.d.sync += [state.eq(Mux(settings.xy_on, WAIT, REST)), want.eq(settings.xy_on),
                             kind.eq(Mux(settings.roll, TakeKind.LIVE, TakeKind.NEWEST))]
            with m.Case(WAIT):
                with m.If(self.take.done):
                    m.d.sync += [state.eq(CLEAR), record.eq(self.take.record), plane_addr.eq(0), plane_last.eq(0)]
                with m.Elif(frame_toggle):
                    m.d.sync += [state.eq(ASK), want.eq(0), *new_frame]
            with m.Case(CLEAR):                          # one plane bit per clock
                m.d.comb += [self.plane.xy_we.eq(1), self.plane.xy_addr.eq(plane_addr), self.plane.xy_bit.eq(0)]
                # end compare registered one clock ahead
                m.d.sync += [plane_addr.eq(plane_addr + 1), plane_last.eq(plane_addr == XY_PLANE - 2)]
                with m.If(plane_last):
                    with m.If(dots):
                        m.d.comb += restart.eq(1)
                        m.d.sync += [state.eq(DRAW), running.eq(1), fin.eq(0), drain.eq(DRAIN)]
                    with m.Else():                       # the empty plane is the picture
                        m.d.sync += [state.eq(REST), want.eq(0), complete.eq(1)]
            with m.Case(DRAW):
                with m.If(fin):                          # all elements sent: the dot pipeline runs empty
                    m.d.sync += drain.eq(drain - 1)
                    with m.If(drain == 0):
                        m.d.sync += [state.eq(REST), want.eq(0), running.eq(0), complete.eq(1)]

        # ---- store words -> samples (a word = 2 elements = CH1, CH2, CH1, CH2) ----------------------------------------
        m.submodules.fetch = fetch = WordFetch()
        sb = [Signal(8, name=f"sb{k}") for k in range(4)]
        si, sn = Signal(3, name="si"), Signal(3, name="sn")      # next sample / samples in the buffer
        first_q = Signal(name="first_q")
        m.d.comb += [
            fetch.n.eq(record.n), fetch.ring.eq(record.ring), fetch.start_word.eq(start[1:]),
            fetch.run.eq(running), fetch.space.eq(~fin & (si == sn)),
            self.rd.valid.eq(fetch.rd.valid), self.rd.addr.eq(fetch.rd.addr), fetch.rd.ready.eq(self.rd.ready),
            fetch.rd.rvalid.eq(self.rd.rvalid), fetch.rd.rdata.eq(self.rd.rdata),
        ]
        emit = Signal(name="emit")                       # one sample into the y pipeline this clock
        m.d.comb += emit.eq(running & ~fin & (si != sn))
        with m.If(restart):
            m.d.sync += [si.eq(0), sn.eq(0), first_q.eq(1)]
        with m.Elif(fetch.word_valid):
            # an odd start: the first element of the first word (bytes 0, 1) lies before the record
            m.d.sync += [sn.eq(4), si.eq(Mux(first_q & start[0], 2, 0)), first_q.eq(0)]
            m.d.sync += [sb[k].eq(fetch.word[k]) for k in range(4)]
        with m.Elif(emit):
            m.d.sync += si.eq(si + 1)

        # elements left - 1 as one 16-bit down counter; `fin` turns 1 with the CH2 sample that takes it past -1. The zero
        # flag is registered from the counter: a CH2 sample comes every >= 2 clocks, so the flag has caught up with the
        # last decrement before the next sample reads it
        cnt, cnt_zero = Signal(16, name="cnt"), Signal(name="cnt_zero")
        with m.If(restart):
            m.d.sync += [cnt.eq(len_m1), cnt_zero.eq(len_m1 == 0)]
        with m.Else():
            m.d.sync += cnt_zero.eq(cnt == 0)
            with m.If(emit & si[0]):
                m.d.sync += cnt.eq(cnt - 1)
                with m.If(cnt_zero):
                    m.d.sync += fin.eq(1)

        # ---- y pipeline: sample + off -> MULT18 (2 stages) -> >> 10 -> + pos -> clip (docs/38 y model) ------------------
        v = Signal(Y_LAT, name="v")                      # valid per stage
        sel = Signal(Y_LAT, name="sel")                  # channel per stage (sample index bit 0: CH1 = 0, CH2 = 1)
        m.d.sync += [v.eq(Cat(emit, v[:-1])), sel.eq(Cat(si[0], sel[:-1]))]
        # stage 0: the sample and its channel offset registered (no mux in front of the 18-bit carry)
        s0, off0 = Signal(signed(8), name="s0"), Signal(signed(16), name="off_sel")
        m.d.sync += [s0.eq(Array(sb)[si[0:2]].as_signed()), off0.eq(Mux(si[0], off[1], off[0]))]
        s_off_q = Signal(signed(18), name="s_off_q")
        m.d.sync += s_off_q.eq(s0 + off0)
        p = mult18(m, "y_mult", s_off_q, Cat(Mux(sel[1], scale[1], scale[0]), Const(0, 2)), signed=True)
        # the whole product is kept: s_off (18 bit signed) x scale (16 bit unsigned) fits 34 bits, so a dot far outside
        # the box (large offset and scale) is clipped, never wrapped back onto the screen
        p_shift = Signal(signed(24), name="p_shift")
        m.d.sync += p_shift.eq(p.as_signed()[10:34])
        y_sum_q = Signal(signed(25), name="y_sum_q")
        m.d.sync += y_sum_q.eq(p_shift + Mux(sel[4], pos[1], pos[0]))
        y, y_clip = Signal(signed(8), name="y"), Signal(name="y_clip")   # y_clip: outside -Y_LIMIT..Y_TOP -> no dot (as stock)
        m.d.sync += [y.eq(y_sum_q[0:8]), y_clip.eq((y_sum_q > Y_TOP) | (y_sum_q < -Y_LIMIT))]
        y_valid, y_ch = v[-1], sel[-1]

        # ---- dots (docs/38 xy): CH1 y -> column XY_COL0 + y1, CH2 y -> row XY_ROW0 - y2, addr = row x 100 + column / 2
        xy_col, xy_row, xy_c1 = Signal(8, name="xy_col"), Signal(8, name="xy_row"), Signal(8, name="xy_c1")
        clip1 = Signal(name="clip1")                     # this element's CH1 sample was outside the box
        xy_d = Signal(3, name="xy_d")                    # dot valid per address stage
        m.d.sync += xy_d.eq(Cat(y_valid & y_ch & ~y_clip & ~clip1, xy_d[:-1]))
        with m.If(y_valid & ~y_ch):
            m.d.sync += [xy_col.eq(XY_COL0 + y), clip1.eq(y_clip)]
        with m.If(y_valid & y_ch):
            m.d.sync += [xy_row.eq(XY_ROW0 - y), xy_c1.eq(xy_col)]
        xy_a, xy_b = Signal(16, name="xy_a"), Signal(16, name="xy_b")
        m.d.sync += [xy_a.eq((xy_row << 6) + (xy_row << 5)),
                     xy_b.eq((xy_row << 2) + xy_c1[1:8])]
        m.d.sync += dot_addr.eq(xy_a + xy_b)
        m.d.comb += dot_we.eq(xy_d[2])
        return m
