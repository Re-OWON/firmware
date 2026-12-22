# Serial pattern trigger engine (S4-8 D2-D5, v2 NI10-F4; spec docs/33 §2.2): trigger type 6. One generic bit-pattern
# engine: a frame starts at a start condition, takes N <= 64 logical samples of the data line's hysteresis state, and
# at the N-th hits iff (shift ^ ser_pattern) & ser_mask == 0 (64 bits: rows 0xAE / 0xDA-0xDC pattern, 0xAF / 0xDD-0xDF
# mask; N - 1 = Cat(ser_cfg [3:0], ser_cfg2 [1:0])). Modes (ser_cfg.mode):
#   0 async: start = the data hysteresis edge in the trig_slope direction while no frame runs and the idle count >= K;
#            samples at (T >> 1) + i x T clocks after the start clock (T = trig_time, the bit period in 8 ns clocks;
#            T >= 2, T < 2^PERIOD_BITS)
#   1 I2C:   start = data falls while the clock channel is high (this clock and the one before; a repeated START
#            restarts the frame); samples at clock rising edges (DUAL only)
#   2 SPI:   start = the first clock edge of polarity ser_cfg.spi_falling (0 rising, 1 falling) with no frame running and the
#            idle count (on clock changes) >= K; that edge is sample 0, the next N - 1 edges of that polarity follow
#            (DUAL only)
# v2 (ser_cfg2, 0 = the v1 engine clock for clock):
#   destuff (any mode): after 5 equal samples (raw, stuff samples included) the next sample is a stuff sample: not
#            taken (no shift, no count); equal to the 5 = stuff error, the frame is dropped (no hit); else it starts the
#            next run (CAN bit stuffing)
#   seg (mode 0, 0 = off): after seg logical samples since the frame / segment start the frame pauses (samples off,
#            still busy: no new start) until the next data start edge, which restarts the bit grid there ((T >> 1) + i x T)
#            and the next segment (UART bytes across a gap: seg = 10 for 8N1 = start, 8 data, stop)
#   resync (ser_cfg2 [9], mode 0; map_rev 12): a start edge inside a running, unpaused frame restarts the bit grid only
#            (next sample (T >> 1) clocks after it, a sample due in its clock taken first); needs T >= 4 (CAN)
#   slide (ser_cfg2 [10], mode 0, seg != 0, destuff 0): no end at a compare; after the first N samples every further
#            seg samples compares the latest N (pauses at each segment end as seg; UART byte pairs, docs/33 §2.2)
# Idle count: steps at the sample grid of the line, (T >> 1) + i x T clocks after its last change (data in modes 0 / 1,
# clock in mode 2), saturates at 15; a start needs count >= K (ser_cfg.idle) = the line unchanged over K bit cells
# seen at their centres (>= (K - 0.5) periods). Bit order: sample i lands at pattern bit N - 1 - i.
# Inputs per clock = the trigger's stage 3 values of one beat (data hysteresis state after the beat, its start edge,
# any change; the clock channel's state), registered here; the hit is a register (beat of the last sample + 2 clocks
# at trigger.edge: c = 2, docs/33), for every N / destuff / seg (v2 adds no latency). A changed pattern / mask / cfg (own
# copies, registered chunk compares), type or time (trigger cfg_chg) drops the running frame in the first clock that
# uses the new value, a last sample in that clock included (no frame started before the write fires). SINGLE beats:
# modes 1 / 2 never run.
# Timing (v2): two samples of a frame are >= 2 clocks apart (mode 0: T >= 2, with resync T >= 4; modes 1 / 2: one clock edge of a polarity
# per 2 beats), so the mismatch of the shift register's bits 15..62 is OR-ed in registered 16-bit chunks (hi_bad, one
# clock behind the per-bit register mis_vec) and is current again at the next sample; bits 0..14 stay comb as in v1.
# Clock domain: core. Owner: trigger.py (one OR term into `edge`).
from amaranth.hdl import *
from amaranth.lib import data, wiring
from amaranth.lib.wiring import In, Out

from .eg4 import down_counter, keep_reg



# packed W row (see regrecords.ROW_STRUCTS): sub-fields from bit 0 up, tiling the stored width; viewed with data.View(SerCfgRow, value) at the use
class SerCfgRow(data.Struct):
    n_minus_1: 4
    mode: 2
    spi_falling: 1
    idle: 4


# packed W row (see regrecords.ROW_STRUCTS): sub-fields from bit 0 up, tiling the stored width; viewed with data.View(SerCfg2Row, value) at the use
class SerCfg2Row(data.Struct):
    n_minus_1_hi: 2
    destuff: 1
    seg: 6
    resync: 1
    slide: 1


CFG_BITS = SerCfgRow.as_shape().size       # the ser_cfg row
CFG2_BITS = SerCfg2Row.as_shape().size    # the ser_cfg2 row


class SerialTrigger(wiring.Component):
    PERIOD_BITS = 20                    # T < 2^20 clocks (8.4 ms per bit, >= 120 baud)
    FRAME_BITS = 64                     # N <= 64

    def __init__(self):
        pb = self.PERIOD_BITS
        super().__init__({
            "d_lvl": In(1), "d_start": In(1), "d_chg": In(1), "c_lvl": In(1), "single": In(1),   # stage 3, comb
            "serial": In(1),            # type 6 selected (trigger register t_serial)
            "cfg_chg": In(1),           # trigger type / time changed (trigger registers ty_chg | lim_chg)
            "time": In(pb), "pattern": In(16), "mask": In(16), "cfg": In(CFG_BITS),
            "pattern_hi": In(48), "mask_hi": In(48), "cfg2": In(CFG2_BITS),   # v2 rows 0xDA-0xDC, 0xDD-0xDF, 0x90
            "hit": Out(1),
        })

    def elaborate(self, platform):
        m = Module()
        w = self.PERIOD_BITS + 1        # signed down-counters: bit w - 1 = negative
        nf = self.FRAME_BITS

        # ---- registered inputs --------------------------------------------------------------------------------------
        d_lvl_r, d_start_r, d_chg_r, c_lvl_r, single_r = (Signal(name=n) for n in ("ser_d_lvl", "ser_d_start", "ser_d_chg", "ser_c_lvl", "ser_single"))
        d_lvl_q, c_lvl_q = Signal(name="ser_d_q"), Signal(name="ser_c_q")       # the previous beat's levels
        m.d.sync += [d_lvl_r.eq(self.d_lvl), d_start_r.eq(self.d_start), d_chg_r.eq(self.d_chg), c_lvl_r.eq(self.c_lvl),
                     single_r.eq(self.single), d_lvl_q.eq(d_lvl_r), c_lvl_q.eq(c_lvl_r)]
        # own copies of the rows (load point: the settings record; the copy and its change flag show the new value in
        # the same clock: 1 clock after the record); chunk compares <= 16 bit, registered
        pat_rec, msk_rec = Cat(self.pattern, self.pattern_hi), Cat(self.mask, self.mask_hi)
        pattern_q, mask_q = Signal(nf, name="ser_pat"), Signal(nf, name="ser_msk")
        cfg, cfg2 = Signal(CFG_BITS, name="ser_cfg"), Signal(CFG2_BITS, name="ser_cfg2")
        rows_chg = Signal(10, name="ser_rows_chg")
        m.d.sync += [pattern_q.eq(pat_rec), mask_q.eq(msk_rec), cfg.eq(self.cfg), cfg2.eq(self.cfg2),
                     rows_chg.eq(Cat(*(pat_rec[16 * k:16 * k + 16] != pattern_q[16 * k:16 * k + 16] for k in range(4)),
                                     *(msk_rec[16 * k:16 * k + 16] != mask_q[16 * k:16 * k + 16] for k in range(4)),
                                     self.cfg != cfg, self.cfg2 != cfg2))]
        # load-boundary period values (load point: trig_time in the record; 1 clock to the copy, used from the next
        # clock on, so the first clock of a new T also sees cfg_chg): T - 2 (a grid step), (T >> 1) - 2 (the half step)
        t_ext, h_ext = Signal(w, name="ser_t"), Signal(w, name="ser_h")
        m.d.comb += [t_ext.eq(self.time), h_ext.eq(self.time[1:])]
        t_step, t_half = Signal(w, name="ser_t_step"), Signal(w, name="ser_t_half")
        m.d.sync += [t_step.eq(t_ext - 2),
                     t_half.eq(h_ext - 2)]
        cfg2_f = data.View(SerCfg2Row, cfg2)      # ser_cfg: decodes below
        rec_f, rec2_f = data.View(SerCfgRow, self.cfg), data.View(SerCfg2Row, self.cfg2)   # the record (= the copies' D)
        # ---- decodes of the record and the inputs as registers (NI10-SERLAST, review ni10-pnr3 F2 (b)) -------------
        # Built like idle_ok below: each D = the decode of what the cfg copies (D = the record) and the registered
        # inputs (D = the ports) show next clock, so each register equals the old comb decode of the copies / inputs in
        # every clock (load point: the record / the stage 3 inputs; 1 clock to the copy / input register = the clock of
        # the use, min clocks to the use 0 after the copy). Power-up: cfg 0 (mode 0, seg 0), levels 0 -> the inits.
        # This keeps ser_cfg [6:4] and the mode / edge decode levels out of start / take / hit / busy / at_last.
        mode_async = Signal(name="ser_mode_async", init=1)  # mode == 0 (mode 1 sits in i2c_start / ser_smp)
        mode_spi = Signal(name="ser_mode_spi")              # mode == 2
        seg_on = Signal(name="ser_seg_on")                   # (mode == 0) & (seg != 0)
        resync_on = Signal(name="ser_resync_on")             # (mode == 0) & resync (ser_cfg2 [9])
        slide_on = Signal(name="ser_slide_on")               # (mode == 0) & (seg != 0) & ~destuff & slide (ser_cfg2 [10])
        c_chg_next = self.c_lvl ^ c_lvl_r                    # = c_chg next clock
        # sample_edge_next = the mode 1 / 2 sample clock edge next clock (mode 1: the rise; mode 2: the edge of polarity
        # spi_falling; 0 in modes 0 / 3): one term of the ser_smp register's D below
        c_edge = Signal(name="ser_c_edge")                   # mode 2 clock edge of the selected polarity; 0 in modes 0 / 1 / 3
        i2c_start = Signal(name="ser_i2c_start")             # mode 1: data falls while the clock is high (this beat and the one before)
        rec_spi = rec_f.mode == 2
        c_edge_next = rec_spi & c_chg_next & (self.c_lvl ^ rec_f.spi_falling)   # = c_edge next clock
        sample_edge_next = ((rec_f.mode == 1) | rec_spi) & c_chg_next & (self.c_lvl ^ (rec_f.spi_falling & rec_spi))
        m.d.sync += [mode_async.eq(rec_f.mode == 0), mode_spi.eq(rec_spi),
                     seg_on.eq((rec_f.mode == 0) & (rec2_f.seg != 0)),
                     resync_on.eq((rec_f.mode == 0) & rec2_f.resync),
                     slide_on.eq((rec_f.mode == 0) & (rec2_f.seg != 0) & ~rec2_f.destuff & rec2_f.slide),
                     c_edge.eq(c_edge_next),
                     i2c_start.eq((rec_f.mode == 1) & d_lvl_r & ~self.d_lvl & c_lvl_r & self.c_lvl)]
        # K (idle): idle_ok below; N - 1: n_is0 / n_is1 / n_m1 / n_m2 below
        # single_bad = single_r & ~mode_async as one register (NI10-SERGATE: one abort input less; D = the ports / record
        # that single_r / mode_async show next clock, so equal in every clock; power-up 0)
        single_bad = Signal(name="ser_single_bad")
        m.d.sync += single_bad.eq(self.single & (rec_f.mode != 0))
        abort = self.cfg_chg | rows_chg.any() | ~self.serial | single_bad

        # ---- idle count on the line's sample grid ---------------------------------------------------------------------
        c_chg = c_lvl_r ^ c_lvl_q
        line_chg = Mux(mode_spi, c_chg, d_chg_r)
        idle_div = Signal(w, name="ser_idle_div", init=(1 << w) - 1)
        idle = Signal(4, name="ser_idle", init=15)      # power-up: idle since ever
        idle_inc = idle_div[w - 1] & (idle != 15)
        m.d.sync += [idle_div.eq(down_counter(idle_div, line_chg, t_half, reload=t_step)),
                     idle.eq(Mux(line_chg, 0, Mux(idle_inc, idle + 1, idle)))]
        # idle_ok = idle >= K as a register (pnr289 cap125: the compare sat in front of start / take / hit): its D =
        # the compare of this clock's idle D against the K the cfg copy shows next clock (the record = the copy's D),
        # so idle_ok equals the old comb compare `idle >= k_idle` in every clock (power-up: idle 15 >= any K)
        idle_ok = Signal(name="ser_idle_ok", init=1)
        k_next = rec_f.idle
        m.d.sync += idle_ok.eq(Mux(line_chg, k_next == 0, Mux(idle_inc, (idle + 1) >= k_next, idle >= k_next)))

        # ---- frame -------------------------------------------------------------------------------------------------
        # (pnr289 cap125: the old cone start -> shift_reg_cur / n_taken_cur -> 16-bit mismatch OR / n_taken compare -> hit
        # was ~9 LUT levels; the D of hit / busy / ser_left / shift_reg below compute the same functions in the same clock,
        # split by the two ways a sample is taken:
        #   take_start = take & start: the frame's start sample (mode 2 only: start => take there; modes 0 / 1 start
        #          without a take) -> n_taken_cur 0, shift_reg_cur 0
        #   take_inner = take & ~start: a sample inside a running frame (busy; no start in that clock: modes 0 / 2 start
        #          only while idle, a mode 1 start needs the clock high in both beats, its take a rise)
        #          -> n_taken_cur n_taken, shift_reg_cur shift_reg
        # (n_taken = the logical samples taken; since NI10-SERLAST it exists only as ser_left = N - 1 - n_taken mod 64)
        busy = Signal(name="ser_busy")
        # v2 sample gates as registers (D from busy's D): take_ok = busy & ~paused & ~stuff_next (= busy with
        # destuff = seg = 0), stuff_ok = busy & ~paused & stuff_next (the sample is a stuff sample)
        take_ok, stuff_ok = Signal(name="ser_take_ok"), Signal(name="ser_stuff_ok")
        frame_div = Signal(w, name="ser_frame_div")
        left = Signal(6, name="ser_left")                    # N - 1 - n_taken (mod 64): 0 = the next take is the last
        shift_reg = Signal(nf - 1, name="ser_shift")         # bit 63 of the frame never meets a pattern bit above it
        # start = Mux(mode == 0, d_start_r & ~busy & idle_ok, Mux(mode == 1, i2c start, Mux(mode == 2, c_edge & ~busy &
        # idle_ok, 0))), written as the OR of the one-hot mode terms (the mode decode sits in the registers above)
        take_start = c_edge & ~busy & idle_ok                # = the mode 2 start (its start is its sample 0)
        start = (mode_async & d_start_r & ~busy & idle_ok) | i2c_start | take_start
        # take (a sample this clock) = Mux(mode == 0, busy & frame_div [w - 1], Mux(mode == 1, busy & c_lvl_r & ~c_lvl_q, Mux(mode == 2,
        # c_edge & (busy | idle_ok), 0))), used only as its two cases:
        # smp = (mode_async & frame_div [w - 1]) | sample_edge (sample_edge 0 outside modes 1 / 2) as the register ser_smp,
        # D below; read only as take_ok & smp / stuff_ok & smp (and their complements)
        smp = Signal(name="ser_smp")
        # kept copies of take_ok / stuff_ok / smp, each with the same D as its original (below, via the *_d wires): they are
        # read only by go_take / take_go / stuff_go / busy_go, so the originals drive take_inner / skip and the frame
        # registers alone (fanout split for the clk_adc125 capture)
        take_ok_d, stuff_ok_d, smp_d = Signal(name="ser_take_ok_d"), Signal(name="ser_stuff_ok_d"), Signal(name="ser_smp_d")
        take_ok_k = keep_reg(m, "ser_take_ok_k", take_ok_d)
        stuff_ok_k = keep_reg(m, "ser_stuff_ok_k", stuff_ok_d)
        smp_k = keep_reg(m, "ser_smp_k", smp_d)
        take_inner = take_ok & smp
        skip = stuff_ok & smp                                # a stuff sample (destuff): not taken
        # shift_reg D = Mux(take, Cat(d_lvl_r, shift_reg_cur [0:62]), shift_reg_cur), shift_reg_cur = Mux(start, 0,
        # shift_reg) (sample i at bit N - 1 - i once N samples are in), written per case so start (the deepest select) is
        # the last mux: take_inner shifts, take_start = Cat(d_lvl_r, 0),
        # a start without a take clears, else hold
        shift_reg_start = Cat(d_lvl_r & take_start, Const(0, nf - 2))
        shift_reg_next = Mux(take_inner, Cat(d_lvl_r, shift_reg[0:nf - 2]), Mux(start, shift_reg_start, shift_reg))
        # N decodes and load values of the frame counter (NI10-SERLAST, review ni10-pnr3 F2 (a); load point: N - 1 in
        # the record (ser_cfg [3:0], ser_cfg2 [1:0]); 1 clock to these registers = the clock of the cfg copies, used from
        # that clock on (min clocks to the use 0 after the copy), so each equals the decode of the copies in every clock
        # (the pattern of seg_m1 / one_bit_ok). Power-up: N - 1 = 0.
        n_last_next = Cat(rec_f.n_minus_1, rec2_f.n_minus_1_hi)    # N - 1 in the record (= the copy next clock)
        n_is0, n_is1 = Signal(name="ser_n_is0", init=1), Signal(name="ser_n_is1")   # N - 1 == 0 / == 1
        n_m1 = Signal(6, name="ser_n_m1")                    # N - 1: ser_left at a start without a take (n_taken_cur 0)
        n_m2 = Signal(6, name="ser_n_m2", init=63)           # N - 2 (mod 64): ser_left after a take_start (n_taken 1)
        m.d.sync += [n_is0.eq(n_last_next == 0), n_is1.eq(n_last_next == 1),
                     n_m1.eq(n_last_next), n_m2.eq(n_last_next - 1)]
        # ser_left counts down where n_taken counted up: D = Mux(take_inner, left - 1, Mux(start, Mux(take_start, N - 2,
        # N - 1), left)) = N - 1 - (n_taken D) mod 64 while N is unchanged. at_last = (n_taken == N - 1) = (left == 0) as
        # a register: D = (left's D == 0) per case: take_inner -> left == 1 (a constant compare of a register), start ->
        # the registered n_is1 / n_is0, else hold. No copy bit and no variable compare in its D cone.
        # Equivalence with the old at_last (D = n_taken D == the record's N - 1, every clock): both are read only under
        # take_inner (last, n_ok); take_inner needs take_ok, i.e. busy, and every busy frame begins with a start that
        # loads ser_left from n_m1 / n_m2 (= the copy's N in that clock); a changed N changes the cfg / cfg2 copy, so
        # rows_chg aborts in the first clock that shows it (hit 0, busy 0 next): in every clock where at_last can reach
        # busy or hit, N has been constant since the frame's start and both forms agree. While idle at_last may be
        # stale (never read).
        # seg - 1 and its zero decode (load point: the record, = the copy's clock; min clocks to the use 0 after the
        # copy): seg_m1_is0 = (seg_m1 == 0) in every clock (seg 6 bit: seg - 1 mod 64 == 0 iff seg == 1; power-up seg_m1
        # 0 -> 1)
        seg_m1, seg_m1_is0 = Signal(6, name="ser_seg_m1"), Signal(name="ser_seg_m1_is0", init=1)
        m.d.sync += [seg_m1.eq(rec2_f.seg - 1), seg_m1_is0.eq(rec2_f.seg == 1)]
        # slide (review ni11-serial D7): the compare take (take_inner & at_last) does not end the frame; ser_left reloads
        # seg - 1 (seg_m1, at_last from seg_m1_is0), so the next compare is seg logical samples later, on the latest N
        # samples (the shift register keeps shifting; the MCU's mask is 0 above N). at_end = at_last & ~slide_on: the take
        # that ends the frame (slide_on is constant in every busy clock without abort, as the N decodes).
        at_last = Signal(name="ser_at_last", init=1)          # power-up: n_taken 0, N - 1 = 0
        at_end = Signal(name="ser_at_end", init=1)
        slide_cmp = slide_on & at_last                        # under take_inner: a compare that the frame survives
        at_last_next = Mux(take_inner, Mux(slide_cmp, seg_m1_is0, left == 1), Mux(start, Mux(take_start, n_is1, n_is0), at_last))
        m.d.sync += [at_last.eq(at_last_next), at_end.eq(at_last_next & ~slide_on)]
        last = (take_start & n_is0) | (take_inner & at_end)   # = the take that ends the frame (no slide: n_taken_cur == N - 1)

        # ---- v2: destuff (run of equal raw samples) and seg (async pause) ----------------------------------------------
        run_bit, run_cnt = Signal(name="ser_run_bit"), Signal(3, name="ser_run_cnt")   # run_cnt 0 = no sample yet
        same = (d_lvl_r == run_bit) & (run_cnt != 0)
        run_cnt_next = Mux(take_inner, Mux(same, run_cnt + 1, 1), Mux(start, take_start, Mux(skip, 1, run_cnt)))
        stuff_bad = d_lvl_r == run_bit                       # at a stuff sample: a 6th equal sample (stuff error)
        stuff_err = skip & stuff_bad                          # 6 equal samples: the frame is dropped
        seg_left, paused = Signal(6, name="ser_seg_left"), Signal(name="ser_paused")
        # seg_zero = (seg_left == 0) as a register (NI10-SERGATE, review ni10-pnr4 F2; the ser_at_last pattern): D =
        # (seg_left's D == 0) per case: start / resume -> the registered seg_m1_is0, take_inner -> seg_left == 1 (a
        # constant compare of a register), else hold. Equal to seg_left == 0 in every clock (power-up: seg_left 0 -> 1),
        # so seg_end and the pause it drives are unchanged clock for clock; no 6-bit compare in the take_ok cone.
        seg_zero = Signal(name="ser_seg_zero", init=1)
        resume = paused & d_start_r & mode_async             # the next start edge of a paused frame
        # resync (review ni11-serial D5 / D6): a start edge inside a running, unpaused mode 0 frame restarts the bit grid
        # only (frame_div: next sample (T >> 1) clocks after the edge clock, then every T); a sample due in the edge's
        # clock is still taken (smp reads frame_div before the reload). Samples stay >= 2 clocks apart for T >= 4.
        resync = resync_on & busy & ~paused & d_start_r
        seg_end = seg_on & seg_zero                          # this take ends a segment
        paused_next = Mux(start | resume, 0, Mux(take_inner & seg_end, 1, paused))
        # busy's D (the definition; written per state as Mux(abort, 0, busy_go) below): busy_next = ~abort & ~last &
        # ~stuff_err & (start | busy)
        # stuff_next = destuff & (run_cnt_next == 5), written per case of run_cnt_next's mux (NI10-SERGATE, review
        # ni10-pnr4 F2): take_inner -> Mux(same, run_cnt + 1, 1) == 5 iff same & run_cnt == 4 (same holds run_cnt != 0);
        # start -> take_start (0 / 1) != 5; skip -> 1 != 5; else run_cnt == 5. The same function in every clock with no
        # increment and no compare of a computed value in the take_ok / stuff_ok cone.
        # Retime (review ni11-serial D1 (a)): the registers stuff_arm = destuff & (run_cnt == 4) and stuff_pend = destuff &
        # (run_cnt == 5), both written per case of run_cnt_next's mux as above (stuff_pend's D = stuff_next's definition), so
        # the take_ok / stuff_ok D below read no run_cnt compare and no start / take_inner select.
        # (each bit is ANDed with destuff on its own: `destuff & Cat(a, b)` zero-extends destuff to 2 bits, which makes
        # stuff_pend a constant 0 that synth removes, so a resume after a run of 5 that ended a segment would take the stuff
        # sample as data)
        # Each register equals the definition above in every clock where it is read, with no start in its D:
        #   stuff_arm is read only under take_inner (run_full), i.e. take_ok, i.e. busy. Its D replaces ~start by
        #   busy & ~i2c_start: busy -> start = i2c_start (mode 0 / 2 starts need ~busy); ~busy -> 0, which differs from
        #   ~start only without a start, and then busy is 0 next clock (busy's D for ~busy = a start), so no read.
        #   stuff_pend is read only under held = busy & paused (wait_take, stuff_go). paused is set only by a take
        #   (take_inner & seg_end), where stuff_pend's D is the take_inner case; while paused, a busy frame takes no
        #   sample (take_ok = stuff_ok = 0), has no start (mode 0, busy) and no skip, so run_cnt and with it the
        #   definition hold. D = Mux(paused, hold, the take_inner case): equal in every held clock (paused is cleared by
        #   every start, so each pause of a frame begins with its own take).
        stuff_arm, stuff_pend = Signal(name="ser_stuff_arm"), Signal(name="ser_stuff_pend")
        stuff_next = Cat(cfg2_f.destuff & Mux(take_inner, (d_lvl_r == run_bit) & (run_cnt == 3), busy & ~i2c_start & ~skip & (run_cnt == 4)),
                         Mux(paused, stuff_pend, cfg2_f.destuff & (d_lvl_r == run_bit) & (run_cnt == 4)))
        # take_ok / stuff_ok D as one-hot frame states (start / take_inner are not mux selects in front of paused_next /
        # stuff_next). Exact invariants,
        # every clock: take_ok, stuff_ok => busy & ~paused and busy & ~paused => take_ok ^ stuff_ok (both registers
        # are busy_next & ~paused_next gated); stuff_ok = stuff_pend there. In every clock without abort (the cfg copies
        # unchanged since the frame's start): busy & paused => mode 0 (paused is set only at a seg end, seg_on => mode 0)
        # so resume = d_start_r there and i2c_start = 0; i2c_start excludes smp (its clock is high in both beats); mode 0 /
        # 1 / 2 decodes are exclusive. Per state (old D = busy_next & ~paused_next & (~)stuff_next):
        #   idle (~busy): a start that is not its own last take (take_start & n_is0) -> take; never stuff
        #   take_ok: no sample -> hold; a sample -> take unless it ends the frame (at_last), ends the segment
        #            (seg_end) or makes the run of 5 (same & stuff_arm: the next is a stuff sample -> stuff_ok)
        #   stuff_ok: no sample -> hold; the stuff sample -> take unless it is a stuff error (stuff_bad: the frame drops)
        #   busy & paused: the resume edge -> take, or stuff if the run of 5 ended the segment (stuff_pend)
        #   i2c_start (mode 1, any state): a repeated START -> take
        same_bit = d_lvl_r == run_bit
        run_full = same_bit & stuff_arm                      # this sample makes the run of 5 (destuff only)
        held = busy & paused
        # abort and the start / resume term:
        # (1) abort is the synchronous clear of the three registers (Mux(abort, 0, D): yosys opt_dff makes it the flip-flop's
        #     SR, like the run_cnt / seg registers' clears), so the abort leaves are in no D cone; the D below is the plain D
        #     wherever abort = 0, and 0 = ~abort & .. where abort = 1: equal every clock.
        # (2) start_async = mode_async & d_start_r and spi_go = c_edge & ~n_is0 are registers (D = what the copies / inputs
        #     show next clock: the record decode and the ports, as the decodes above; power-up 0 = 1 & 0 / 0 & ..), so the
        #     frame-opening edge is one 2-leaf OR (go_edge) and the start / resume term has 7 leaves.
        # Per state, in every clock without abort (plain D = ~abort & ..; invariants above; mode 0 / 1 / 2
        # decodes exclusive; held => mode_async, so d_start_r = start_async and spi_go = 0 there):
        #   take_ok D = i2c_start | go_edge & wait_take | go_take | stuff_ok & smp & ~stuff_bad, wait_take =
        #     Mux(busy, paused & ~stuff_pend, idle_ok): ~busy -> the idle go term (take_start & n_is0 = mode 2
        #     c_edge & n_is0 is excluded by spi_go); busy & paused -> its resume term; busy & ~paused -> 0 (a mode 0
        #     start edge inside a running frame is a resync, no take; spi_go needs ~busy)
        #   stuff_ok D = ~i2c_start & (take_ok & smp & ~at_end & ~seg_end & run_full | stuff_ok & ~smp | held &
        #     start_async & stuff_pend)   (d_start_r = start_async under held)
        #   busy D = Mux(busy, ~(smp & (take_ok & at_end | stuff_ok & stuff_bad)), i2c_start | idle_ok & go_edge):
        #     busy: start | busy = 1, take_start = 0, last = take_inner & at_end, stuff_err = skip & stuff_bad;
        #     ~busy: take_ok = stuff_ok = 0 (take_inner = skip = 0), start & ~(take_start & n_is0) = i2c_start |
        #     idle_ok & (mode_async & d_start_r | c_edge & ~n_is0) (i2c_start and c_edge exclusive)
        # The shared nodes are registers or level-1 functions of registers:
        # (1) smp is the register ser_smp (D = smp next clock, below), so take_inner = take_ok & smp and skip = stuff_ok & smp
        #     are 2-leaf functions of registers.
        # (2) spi_go's D reads the copy decodes spi_rise_go / spi_fall_go (registers), not the record decode of c_edge and the
        #     6-bit N - 1 != 0 (below).
        # (3) stuff_arm / stuff_pend have no start in their D (above).
        start_async, spi_go = Signal(name="ser_start_async"), Signal(name="ser_spi_go")
        # spi_rise_go / spi_fall_go: decodes of the record (= the copy next clock; load point: the record, 1 clock to the
        # copy and to these, min clocks to the use 0 after the copy; power-up: mode 0 -> 0): mode 2, N - 1 != 0, polarity
        # rise (spi_falling 0) / fall (1). spi_go D = the mode 2 clock edge of the copy's polarity with N - 1 != 0 next
        # clock as seen by the copy of this clock: equal to the record-decode form c_edge_next & (n_last_next != 0) in every clock
        # where the copy does not change next clock; a change shows as rows_chg there, and spi_go is read only in
        # take_go / busy_go, which that abort clears (take_ok / busy 0 next), so take_ok / busy are unchanged.
        spi_rise_go, spi_fall_go = Signal(name="ser_spi_rise_go"), Signal(name="ser_spi_fall_go")
        m.d.sync += [spi_rise_go.eq(rec_spi & ~rec_f.spi_falling & (n_last_next != 0)),
                     spi_fall_go.eq(rec_spi & rec_f.spi_falling & (n_last_next != 0))]
        m.d.sync += [start_async.eq((rec_f.mode == 0) & self.d_start),
                     spi_go.eq(Mux(self.c_lvl, ~c_lvl_r & spi_rise_go, c_lvl_r & spi_fall_go))]
        go_edge = start_async | spi_go                       # an edge that opens a frame with a take to come (mode 0 / 2)
        wait_take = Mux(busy, paused & ~stuff_pend, idle_ok)  # the state takes at go_edge: idle and K met, or paused
        go_take = take_ok_k & ~(smp_k & (at_end | seg_end | run_full))
        take_go = i2c_start | (go_edge & wait_take) | go_take | (stuff_ok_k & smp_k & ~stuff_bad)
        stuff_go = ~i2c_start & ((take_ok_k & smp_k & ~at_end & ~seg_end & run_full) | (stuff_ok_k & ~smp_k)
                                 | (held & start_async & stuff_pend))
        busy_go = Mux(busy, ~(smp_k & ((take_ok_k & at_end) | (stuff_ok_k & stuff_bad))), i2c_start | (idle_ok & go_edge))
        # frame_div = down_counter(frame_div, start | resume | resync, t_half, reload=t_step), written
        # out so ser_smp's D can read the decrement's sign bit (one adder).
        # ser_smp D = smp next clock = (mode_async & frame_div [w - 1] | sample_edge) of next clock: the record decodes
        # (= mode_async / the old sample_edge register next clock: sample_edge_next) and frame_div's D sign bit =
        # Mux(fd_load, t_half [w - 1], Mux(frame_div [w - 1], t_step [w - 1], frame_dec [w - 1])) with fd_load in place of
        # start | resume | resync. smp is read only as take_ok & smp / stuff_ok & smp (take_inner, skip, the gates), i.e.
        # only in clocks with busy (take_ok, stuff_ok => busy, both registers gated alike), so ser_smp equals smp in every
        # clock that reads it, abort clocks included (the take there still steers paused / the frame registers as before):
        #   start | resume | resync = i2c_start | ~busy & idle_ok & (start_async | c_edge) | start_async & paused |
        #   start_async & resync_on & busy & ~paused (mode 0 starts: mode_async & d_start_r = start_async; mode 2: take_start
        #   = c_edge & ~busy & idle_ok; resume = paused & start_async; resync_on => mode 0, so resync = resync_on & busy &
        #   ~paused & start_async). fd_load drops idle_ok and ~paused: it differs only with ~busy & ~idle_ok and no i2c
        #   start / resume, i.e. no start, and then busy is 0 next clock (busy's D for ~busy = a start), so no read.
        # Power-up: frame_div 0, sample_edge 0 -> smp 0 (init 0).
        frame_dec = Signal(w, name="ser_frame_dec")
        m.d.comb += frame_dec.eq(frame_div - 1)
        rec_async = rec_f.mode == 0
        fd_load = i2c_start | (~busy & (c_edge | start_async)) | (start_async & (paused | resync_on))
        smp_dec = rec_async & ~fd_load & ~frame_div[w - 1]          # next clock's sign = the decrement's sign bit
        smp_rest = (rec_async & Mux(fd_load, t_half[w - 1], frame_div[w - 1] & t_step[w - 1])) | sample_edge_next
        # the copies have no reset of their own: the domain reset (never driven in the chip, driven by the eq bench) is
        # one term of their D, so a copy equals its original in every clock, also during and after a reset
        rst = ResetSignal()
        m.d.comb += [take_ok_d.eq(Mux(abort | rst, 0, take_go)), stuff_ok_d.eq(Mux(abort | rst, 0, stuff_go)),
                     smp_d.eq(~rst & ((smp_dec & frame_dec[w - 1]) | smp_rest))]
        m.d.sync += [busy.eq(Mux(abort, 0, busy_go)),       # = busy_next in every clock
                     take_ok.eq(Mux(abort, 0, take_go)),
                     stuff_ok.eq(Mux(abort, 0, stuff_go)),
                     Cat(stuff_arm, stuff_pend).eq(stuff_next),
                     paused.eq(paused_next),
                     seg_left.eq(Mux(start | resume, seg_m1, Mux(take_inner, seg_left - 1, seg_left))),
                     seg_zero.eq(Mux(start | resume, seg_m1_is0, Mux(take_inner, seg_left == 1, seg_zero))),
                     run_cnt.eq(run_cnt_next),
                     run_bit.eq(Mux(take_inner | take_start | skip, d_lvl_r, run_bit)),
                     frame_div.eq(Mux(start | resume | resync, t_half, Mux(frame_div[w - 1], t_step, frame_dec))),
                     smp.eq((smp_dec & frame_dec[w - 1]) | smp_rest),
                     shift_reg.eq(shift_reg_next),
                     left.eq(Mux(take_inner, Mux(slide_cmp, seg_m1, left - 1), Mux(start, Mux(take_start, n_m2, n_m1), left)))]

        # ---- hit = last & no masked mismatch of Cat(d_lvl_r, shift_reg_cur [0:63]) & ~abort -------------------------
        # take_start: shift_reg_cur 0 -> pattern & mask 0 above bit 0 and N = 1 = the registered decode one_bit_ok
        # (bits 1..15) & no pm_nz chunk (bits 16..63) (load point: the record, the clock of the pattern / mask / cfg
        # copies, so they equal the comb decode of the copies in every clock);
        # take_inner: the register mis_vec [i] = (shift_reg [i] ^ pattern [i + 1]) & mask [i + 1], D from the shift
        # register's D and the copies: one clock behind a pattern / mask write = the clock rows_chg aborts (hit 0
        # there), so mis_vec equals the comb terms in every clock that can hit (power-up: shift_reg 0, mask 0 -> 0).
        # Bits 0..14 OR in the hit cone (v1); bits 15..62 in the registered chunk ORs hi_bad [k] (D = mis_vec's chunk,
        # or at a start the chunk of the cleared shift register = pm_nz [k]): one clock behind mis_vec, current at the
        # next sample (>= 2 clocks after the one that changed mis_vec). Bit 0 (d_lvl_r) in the last LUT.
        one_bit_ok = Signal(name="ser_one_ok")
        m.d.sync += one_bit_ok.eq((n_last_next == 0) & ~(self.pattern[1:16] & self.mask[1:16]).any())
        pm_nz = Signal(3, name="ser_pm_nz")                  # (pattern & mask) [16k + 16 .. 16k + 31] != 0, k = 0..2
        m.d.sync += pm_nz.eq(Cat(*((self.pattern_hi[16 * k:16 * k + 16] & self.mask_hi[16 * k:16 * k + 16]).any()
                                   for k in range(3))))
        def mis(v):                                     # masked mismatch of 63 shift_reg bits against pattern [63:1]
            return (v ^ pattern_q[1:nf]) & mask_q[1:nf]
        mis_vec = Signal(nf - 1, name="ser_mis_vec")    # = mis(shift_reg_next), the same three cases as shift_reg
        m.d.sync += mis_vec.eq(Mux(take_inner, mis(Cat(d_lvl_r, shift_reg[0:nf - 2])), Mux(start, mis(shift_reg_start), mis(shift_reg))))
        hi_bad = Signal(3, name="ser_hi_bad")
        m.d.sync += hi_bad.eq(Mux(start, pm_nz, Cat(*(mis_vec[15 + 16 * k:31 + 16 * k].any() for k in range(3)))))
        n_ok = at_last & ~hi_bad.any() & ~mis_vec[0:15].any()
        b0_ok = ~((d_lvl_r ^ pattern_q[0]) & mask_q[0])
        m.d.sync += self.hit.eq(~abort & b0_ok & ((take_start & one_bit_ok & ~pm_nz.any()) | (take_inner & n_ok)))
        return m
