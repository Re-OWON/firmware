# XY block: the XY display's dots, computed on the FPGA (interface v3: caps bit 'xy', register window 0xD0-0xD6,
# docs/46 §4; spec of the y model: docs/38). At each compose frame toggle with xy_on: take a record on the own recorder
# reader 'xy' (scan ? FILLING : NEWEST_DONE), clear the 200 x 100 bit XY plane (20000 clocks), then one dot per
# element of the WHOLE record (start_elem .. + length, DUAL only; no window registers, no coupling to readout):
# y = (s + off) x scale >> 10 + pos per channel (docs/38 y model), dot at column
# XY_COL0 + y1, row XY_ROW0 - y2, none when either channel is outside -100..+99 (as stock); release the slot.
# SINGLE / PEAK record or a channel off -> empty plane. The plane itself (BRAM) and the XY layer stay in compose.
# Clock domain: core. Ports: slot (SlotPort, reader 'xy') + rd (StoreRead), plane (iface.XyPlane) to compose's
# xy_plane port.
# Verification: fpga/verify/xy/.
from amaranth.hdl import *
from amaranth.lib import data, wiring
from amaranth.lib.wiring import In, Out

from .iface import *
from .eg4 import carry_split, mult18
from .reader import TakenRecord, WordFetch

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
    scan: 1
    ch_enable: 2


class Xy(wiring.Component):
    def __init__(self, slots=SLOTS_MAX):
        self.slots = slots
        super().__init__({
            "slot": Out(SlotPort),
            "rd": Out(StoreRead),
            "plane": Out(XyPlane),
            "settings": In(XySettings),
        })

    def elaborate(self, platform):
        m = Module()
        st = self.settings

        # ---- settings: taken at the frame toggle; load point = the clock after the toggle in IDLE,
        # used from TAKE on (>= 1 clock later)
        xy_on = Signal(name="xy_on")
        scan = Signal(name="scan")                       # 0x13 = 1 (roll): take the FILLING record
        ch_on = Signal(2, name="ch_on")
        scale = [Signal(16, name=f"scale{c}") for c in range(2)]
        pos = [Signal(signed(16), name=f"pos{c}") for c in range(2)]
        off = [Signal(signed(16), name=f"off{c}") for c in range(2)]
        frame_seen, frame_toggle, load = Signal(name="frame_seen"), Signal(name="frame_toggle"), Signal(name="load")

        IDLE, TAKE, WAITACK, CLEAR, RUN, FINISH = range(6)
        state = Signal(range(6), name="state")
        m.d.sync += frame_seen.eq(self.plane.frame)
        m.d.comb += frame_toggle.eq(self.plane.frame != frame_seen)
        m.d.sync += load.eq((state == IDLE) & frame_toggle & ~load)
        with m.If(load):
            m.d.sync += [xy_on.eq(st.xy_on[0]), scan.eq(st.scan[0]), ch_on.eq(st.ch_enable[0:2]),
                         scale[0].eq(st.xy_scale_ch1), scale[1].eq(st.xy_scale_ch2),
                         pos[0].eq(st.xy_pos_ch1), pos[1].eq(st.xy_pos_ch2),
                         off[0].eq(st.xy_off_ch1), off[1].eq(st.xy_off_ch2)]

        # ---- record (from the take) -----------------------------------------------------------------------------------
        # the taken record (reader.TakenRecord): store geometry (iface.record_words: slot / deep / segment n),
        # word address = (wptr & r_amask) | r_abase, r_start, r_len; registered at info_due (the clock after the take's
        # ack, used from RUN on)
        rec = TakenRecord(self.slot, self.slots)
        r_start, r_len = rec.start, rec.length
        r_draw = Signal(name="r_draw")                   # DUAL record and both channels on: dots, else an empty plane
        # elements - 1 as registered carry_split stages: load point = WAITACK (r_len), used at the CLEAR end (20000 clocks
        # later); [17] = 1: an empty record (nothing drawn)
        len_m1 = carry_split(m, "len_m1", r_len, Const(1, 18), 18, subtract=True)
        plane_addr, plane_last = Signal(16, name="plane_addr"), Signal(name="plane_last")
        fin, drain = Signal(name="fin"), Signal(range(DRAIN + 1), name="drain")
        restart = Signal(name="restart")                 # the CLEAR -> RUN clock: fetch pointer, sample buffer, counter load

        rec.defaults(m, Mux(scan, TAKE_FILLING, TAKE_NEWEST_DONE))
        m.d.comb += [restart.eq(0), self.slot.seg_sel.eq(0), self.plane.xy.eq(xy_on)]
        dot_we, dot_addr = Signal(name="dot_we"), Signal(16, name="dot_addr")
        m.d.comb += [self.plane.xy_we.eq(dot_we), self.plane.xy_addr.eq(dot_addr), self.plane.xy_bit.eq(1)]
        # info_due = the clock after a take's ack (not none, first CLEAR clock): the record's info / seg_log2 / seg_idx are
        # valid (iface.SlotPort, recorder answer stage); r_* used from RUN on (>= XY_PLANE CLEAR clocks later)
        rec.load(m, lambda i: [r_draw.eq((i.fmt == FMT_DUAL) & (ch_on == 0b11))])
        with m.Switch(state):
            with m.Case(IDLE):
                with m.If(load):
                    m.d.sync += state.eq(TAKE)
            # the take (reader.TakenRecord): xy off -> no take, no claim (the plane is not shown); none = nothing
            # recorded yet: the shown plane stays
            rec.take_cases(m, state, TAKE, WAITACK, take_if=xy_on, no_take=[state.eq(IDLE)],
                           none=[state.eq(IDLE)], taken=[state.eq(CLEAR), plane_addr.eq(0), plane_last.eq(0)])
            with m.Case(CLEAR):                          # one plane bit per clock (20000 clocks << a frame)
                m.d.comb += [self.plane.xy_we.eq(1), self.plane.xy_addr.eq(plane_addr), self.plane.xy_bit.eq(0)]
                # end compare registered one clock ahead (plane_done pattern); load point = each CLEAR clock
                m.d.sync += [plane_addr.eq(plane_addr + 1),
                             plane_last.eq(plane_addr == XY_PLANE - 2)]
                with m.If(plane_last):
                    with m.If(r_draw & ~len_m1[17]):
                        m.d.comb += restart.eq(1)
                        m.d.sync += [state.eq(RUN), fin.eq(0), drain.eq(DRAIN)]
                    with m.Else():
                        m.d.sync += state.eq(FINISH)
            with m.Case(RUN):
                with m.If(fin):                          # all elements emitted: let the dot pipeline drain
                    m.d.sync += drain.eq(drain - 1)
                    with m.If(drain == 0):
                        m.d.sync += state.eq(FINISH)
            with m.Case(FINISH):
                rec.release(m)
                m.d.sync += state.eq(IDLE)

        # ---- word fetch -> samples (one fetch in flight; a word = 2 DUAL elements = CH1, CH2, CH1, CH2) ---------------
        running = Signal(name="running")                 # state == RUN as its own flop
        with m.If(restart):
            m.d.sync += running.eq(1)
        with m.Elif(state == FINISH):
            m.d.sync += running.eq(0)
        # the word fetch (reader.WordFetch, one fetcher): wptr starts at the record's first word (r_start / 2)
        fetch = WordFetch(m, rec, self.rd)
        got = fetch.got[0]
        sb = [Signal(8, name=f"sb{k}") for k in range(4)]
        si, sn = Signal(3, name="si"), Signal(3, name="sn")      # next sample / samples in the buffer
        first_q = Signal(name="first_q")
        fetch.request(m, 0, running & ~fin & (si == sn))
        fetch.run(m, restart, r_start[1:])
        emit = Signal(name="emit")                       # one sample into the y pipeline this clock
        m.d.comb += emit.eq(running & ~fin & (si != sn))
        with m.If(restart):
            m.d.sync += [si.eq(0), sn.eq(0), first_q.eq(1)]
        with m.Else():
            with m.If(got):
                # first word of an odd start element: its first element (bytes 0, 1) lies before the record
                m.d.sync += [sn.eq(4), si.eq(Mux(first_q & r_start[0], 2, 0)), first_q.eq(0)]
                m.d.sync += [sb[k].eq(self.rd.rdata[k]) for k in range(4)]
            with m.Elif(emit):
                m.d.sync += si.eq(si + 1)

        # elements left - 1 as a down counter split 9 + 9 bits (no 18-bit carry per element): `fin` turns 1 with the CH2
        # sample that takes it past -1. A CH2 sample comes every >= 2 clocks; hi changes on a lo borrow (next borrow
        # >= 512 elements later), hi_zero registered from hi
        cnt_lo, cnt_hi = Signal(9, name="cnt_lo"), Signal(9, name="cnt_hi")
        cnt_borrow, cnt_hi_zero = Signal(name="cnt_borrow"), Signal(name="cnt_hi_zero")
        cnt_lo_next = Signal(10)                         # cnt_lo - 1, bit 9 = borrow
        m.d.comb += cnt_lo_next.eq(cnt_lo - 1)
        with m.If(restart):
            m.d.sync += [cnt_lo.eq(len_m1[0:9]), cnt_hi.eq(len_m1[9:17]), cnt_hi_zero.eq(len_m1[9:17] == 0),
                         cnt_borrow.eq(0)]
        with m.Else():
            m.d.sync += [cnt_borrow.eq(0), cnt_hi_zero.eq(cnt_hi == 0)]
            with m.If(emit & si[0]):
                m.d.sync += [cnt_lo.eq(cnt_lo_next[0:9]), cnt_borrow.eq(cnt_lo_next[9])]
                with m.If(cnt_lo_next[9] & cnt_hi_zero):
                    m.d.sync += fin.eq(1)
            with m.If(cnt_borrow):
                m.d.sync += cnt_hi.eq(cnt_hi - 1)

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
