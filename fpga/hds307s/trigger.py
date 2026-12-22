# Trigger (spec docs/33): hysteresis edge on the raw stream (source group, absolute or mean-relative levels, DUAL /
# SINGLE), the S4-4 types pulse width / timeout / runt / slope / window with one timer + holdoff (rows 0x39-0x3C, 0x3F),
# auto tick + timeout, 0x30 force, one event per arm rise with the qualifying element's idx (docs/31 §2);
# running means (read 0x3D/0x3E) and the event-within-timeout state (status 0x0E [3:2]).
# Scan: the recorder's arm excludes scan, so no type and no holdoff acts there (the holdoff counter loads at a fire).
# Clock domain: core. Ports: raw (RawStream) from the front end, trig (TriggerPort) to the recorder, settings = the
# native trigger record (register window 0x30-0x3F, docs/46 §4), timebase from top.py. Verification:
# fpga/verify/trigger/.
from amaranth.hdl import *
from amaranth.lib import wiring
from amaranth.lib.wiring import In, Out

from .iface import *
from .eg4 import carry_split, down_counter
from .frontend import REC_D
from .trigser import SerialTrigger


class Trigger(wiring.Component):
    LATENCY = 4                         # raw beat -> trig.event (clocks); docs/31 §2
    RUNT_DEPTH = 4                      # runt: the mid stay must reach this many codes past the idle-side threshold;
                                        # window: the inside state sets this many codes inside the band (item-4 D1)

    def __init__(self, tick_bits=20, timeout_bits=26, mean_bits=22):
        # stock: tick 2^20 clocks (8.39 ms), auto timeout 2^26 (0.537 s), mean period 2^22; smaller only in the tb build
        assert tick_bits <= mean_bits and self.LATENCY <= TRIG_LATENCY_MAX
        # the event of a raw beat comes LATENCY clocks after the beat; at interval 1 the element with that beat leaves the
        # front end REC_D + 1 clocks after it, so the event is not earlier than its element: the record model's
        # TRIG_AHEAD = 1 (trig.idx ahead of the element stream by at most one element) holds
        assert self.LATENCY >= REC_D + 1
        assert 0 < self.RUNT_DEPTH < 128    # thr -+ RUNT_DEPTH stays signed(9) for sat() (item-4 D6)
        self.tick_bits, self.timeout_bits, self.mean_bits = tick_bits, timeout_bits, mean_bits
        super().__init__({
            "raw": In(RawStream),
            "trig": Out(TriggerPort),
            "settings": In(settings_layout("trigger")),
            "cmd": In(Commands),
            "timebase": In(mean_bits),             # shared timebase: free-running count since power-up (Top.timebase, counted in top.py)
            "status": Out(status_layout("trigger")),
        })

    def elaborate(self, platform):
        m = Module()
        st, beat = self.settings, self.raw.beat
        group = {"a": beat.lane[0].as_signed(), "b": beat.lane[1].as_signed()}

        # ---- configuration copies (quasi-static; native record: source, slope, sweep, level mode) ----------------------
        # source: the stock firmware writes W[16:14] (W = the 32-bit trigger word 0x31) = trigger source 0 = CH1,
        # 1 = CH2 (../docs/10)
        # -> W14 = CH2 = group b (DUAL lane 1), else CH1 = group a (lane 0); W15/W16 never written (stock simulation rows
        # with them are not firmware states; HYPOTHESIS for them: ignored)
        src_b = Signal()
        falling = Signal()                   # trig_slope (stock W[0])
        auto = Signal()                      # trig_sweep == 0 (stock W[13:12])
        relative = Signal()                  # trig_level_mode == 1 (stock 0x2F[1:0])
        m.d.sync += [src_b.eq(st.trig_source), falling.eq(st.trig_slope),
                     auto.eq(st.trig_sweep == 0), relative.eq(st.trig_level_mode == 1)]
        # no trig_settle (edges / auto ticks muted): no firmware user (docs/46 §5)

        # ---- running means per group: sum over 2^mean_bits clocks, mean = sum >> mean_bits (kept with 8 fractional bits) ------------------------
        nb = self.mean_bits
        period = self.timebase                   # free running (shared timebase); also the auto tick (low tick_bits == 0)
        # period_end = (period == 0) as a register (the 22-bit equality into the sum Mux selects / mean CE, fanout 76,
        # was the worst path on the 125 MHz capture clock). Load point: period wraps to 0; two chunks, each compared one
        # clock ahead:
        # low_top = low half all ones now, period_end = whole count all ones one clock ago = period is 0 now.
        h = nb // 2
        low_top = Signal()                   # period[0:h] all ones (registered from "== all ones - 1")
        period_end = Signal(init=1)          # power-up period = 0
        m.d.sync += [low_top.eq(period[0:h] == (1 << h) - 2),
                     period_end.eq(low_top & (period[h:nb] == (1 << (nb - h)) - 1))]
        mean = {}
        for g in ("a", "b"):
            total = Signal(signed(nb + 8), name=f"sum_{g}")
            mean[g] = Signal(signed(16), name=f"mean_{g}")      # 8 integer + 8 fractional bits (mean_int = the high byte)
            m.d.sync += total.eq(Mux(period_end, group[g], (total + group[g])[:nb + 8]))
            with m.If(period_end):
                # total / 2^nb * 256 = total[nb-8 : nb+8] (Cat pads the low bits with zeros when nb < 8: tb builds)
                m.d.sync += mean[g].eq(Cat(Const(0, 8), total)[nb:nb + 16])

        # ---- thresholds of the source: the stock firmware writes source 0 (CH1) to 0x33 / 0x34, source 1 (CH2) to 0x35 / 0x36
        # (stock firmware table: 33 35 34 36) --------------------------------------------------------------------------
        level_hi = Mux(src_b, st.trig_hi_ch2, st.trig_hi_ch1)        # signed 8 (ADC codes)
        level_lo = Mux(src_b, st.trig_lo_ch2, st.trig_lo_ch1)
        # relative levels and the AC reference use the integer part (floor of the mean, as before the fraction bits)
        mean_src = Mux(src_b, mean["b"][8:16].as_signed(), mean["a"][8:16].as_signed())
        thr_hi, thr_lo = Signal(signed(8), name="thr_hi"), Signal(signed(8), name="thr_lo")
        # relative levels: type 0 wraps at 8 bits (stock); the other types saturate to -128..127 (S4-4 D4: level +-
        # band + mean must not wrap to hi < lo); band_sat = type != edge (set below)
        band_sat = Signal(name="band_sat")
        rel_hi, rel_lo = level_hi + mean_src, level_lo + mean_src                   # signed 9
        def sat(v):
            # exact only for a signed(9) sum (bit 8 = sign, bit 7 = the 8-bit result's sign); an unsigned regmap row
            # would make the sum signed(10) silently (item-4 D6)
            assert v.shape() == signed(9), v.shape()
            return Mux(v[8] ^ v[7], Mux(v[8], -128, 127), v[0:8])
        m.d.sync += [thr_hi.eq(Mux(relative, Mux(band_sat, sat(rel_hi), rel_hi[0:8]), level_hi)),   # 8-bit wrap (stock)
                     thr_lo.eq(Mux(relative, Mux(band_sat, sat(rel_lo), rel_lo[0:8]), level_lo))]
        # inner thresholds RUNT_DEPTH codes inside the band, thr_lo + 4 and thr_hi - 4, saturated to -128..127: the runt
        # depth (S4-4 runt-neg D2; rising uses thr_lo + 4, falling thr_hi - 4) and the window inside state (item-4 D1;
        # both). The saturation is exact for the mid zone (lo < x < hi): a saturated value (127 / -128) is never reached
        # by a mid sample, nor is the true one, so a band with hi - lo < 8 has no inner sample. Load-boundary registers
        # from thr_hi / thr_lo (load point: those registers; valid 1 clock after them = 2 clocks after a settings write,
        # 1 clock after a relative-level mean update), used by the stage 2 compares.
        thr_in_lo, thr_in_hi = Signal(signed(8), name="thr_in_lo"), Signal(signed(8), name="thr_in_hi")
        m.d.sync += [thr_in_lo.eq(sat(thr_lo + self.RUNT_DEPTH)), thr_in_hi.eq(sat(thr_hi - self.RUNT_DEPTH))]
        # serial trigger clock channel (type 6 modes 1 / 2, S4-8 D4) = the other channel, its own hi / lo rows, the
        # level mode; relative levels saturate (as types 1-6)
        clk_hi = Mux(src_b, st.trig_hi_ch1, st.trig_hi_ch2)
        clk_lo = Mux(src_b, st.trig_lo_ch1, st.trig_lo_ch2)
        mean_clk = Mux(src_b, mean["a"][8:16].as_signed(), mean["b"][8:16].as_signed())
        thr_hi_c, thr_lo_c = Signal(signed(8), name="ser_thr_hi_c"), Signal(signed(8), name="ser_thr_lo_c")
        m.d.sync += [thr_hi_c.eq(Mux(relative, sat(clk_hi + mean_clk), clk_hi)),
                     thr_lo_c.eq(Mux(relative, sat(clk_lo + mean_clk), clk_lo))]

        # ---- stage 1: the two slot samples (DUAL: slot 1 = slot 0) -----------------------------------------------
        slot0, slot1 = Signal(signed(8), name="slot0"), Signal(signed(8), name="slot1")
        idx1, idx2, idx3 = Signal(IDX_BITS, name="idx1"), Signal(IDX_BITS, name="idx2"), Signal(IDX_BITS, name="idx3")
        src_sample = Mux(src_b, group["b"], group["a"])
        m.d.sync += [slot0.eq(Mux(beat.single, group["a"], src_sample)),
                     slot1.eq(Mux(beat.single, group["b"], src_sample)), idx1.eq(beat.idx)]
        slot_c = Signal(signed(8), name="ser_slot_c")    # serial clock channel (DUAL lane of the other channel)
        m.d.sync += slot_c.eq(Mux(src_b, group["a"], group["b"]))

        # ---- stage 2: compares (high inclusive, low exclusive: state 1 at >= hi, 0 at <= lo) ---------------------
        at_hi0, above_lo0, at_hi1, above_lo1 = Signal(name="at_hi0"), Signal(name="above_lo0"), Signal(name="at_hi1"), Signal(name="above_lo1")
        m.d.sync += [at_hi0.eq(slot0 >= thr_hi), above_lo0.eq(slot0 > thr_lo),
                     at_hi1.eq(slot1 >= thr_hi), above_lo1.eq(slot1 > thr_lo), idx2.eq(idx1)]
        c_at_hi, c_above_lo = Signal(name="ser_c_at_hi"), Signal(name="ser_c_above_lo")
        m.d.sync += [c_at_hi.eq(slot_c >= thr_hi_c), c_above_lo.eq(slot_c > thr_lo_c)]
        # inner compares (inclusive): runt depth = rising sample >= thr_lo + 4, falling sample <= thr_hi - 4; window
        # inner = thr_lo + 4 <= sample <= thr_hi - 4 (the two compares shared)
        deep_in0, deep_in1 = Signal(name="runt_in0"), Signal(name="runt_in1")
        inner0, inner1 = Signal(name="win_inner0"), Signal(name="win_inner1")
        in_lo0, in_hi0, in_lo1, in_hi1 = slot0 >= thr_in_lo, slot0 <= thr_in_hi, slot1 >= thr_in_lo, slot1 <= thr_in_hi
        m.d.sync += [deep_in0.eq(Mux(falling, in_hi0, in_lo0)), deep_in1.eq(Mux(falling, in_hi1, in_lo1)),
                     inner0.eq(in_lo0 & in_hi0), inner1.eq(in_lo1 & in_hi1)]

        # ---- stage 3: hysteresis over slot 0 then slot 1, edge in the selected polarity --------------------------
        above = Signal()                     # hysteresis state after the last sample
        state0 = at_hi0 | (above_lo0 & above)
        state1 = at_hi1 | (above_lo1 & state0)
        edge0 = (state0 ^ falling) & ~(above ^ falling)
        edge1 = (state1 ^ falling) & ~(state0 ^ falling)

        # ---- stage 3 qualifier (S4-4 D2): trigger types from the same two comparator bits per slot ----------------
        # zone per sample: high = at hi, low = not above lo (and not high: hi wins when lo >= hi), mid = between;
        # "active" zone = high (rising) / low (falling), "idle" = the other outside zone. A type's event is decided at
        # the sample that ends it (that beat's idx / lane, so LATENCY stays 4 for every type):
        #   1 pulse width: the edge back to idle; time since the edge to active "<" / ">" the limit
        #   2 timeout:     hysteresis state idle for more than the limit since the edge to idle (once per idle stay);
        #                  due as a level until consumed: an expiry while unarmed / in holdoff fires at the first armed /
        #                  holdoff-free clock (idx = that beat)
        #   3 runt:        mid entered from idle returns to idle without reaching active; mid time >= 2 clocks, and
        #                  the mid stay reached the inner threshold (RUNT_DEPTH codes past the idle-side threshold:
        #                  rising >= thr_lo + 4, falling <= thr_hi - 4; S4-4 runt-neg D2: idle-threshold dither of a slow
        #                  edge is no runt)
        #   4 slope:       the edge to active coming from idle through mid; time since leaving idle "<" / ">" the limit
        #   5 window:      the inside state (depth hysteresis, item-4 D1) changes: rising = it clears (the signal
        #                  leaves the band), falling = it sets (enters the band)
        #   0 (and 7):     the hysteresis edge (unchanged)
        #   6 serial:      the serial pattern engine (trigser.py, S4-8), one OR term into `edge`
        # Times in clocks (8 ns, the raw clock at every timebase): ONE 33-bit down-counter `qual_cnt` reloaded at every
        # relevant change (types 1/2: hysteresis change, 3/4: zone change) with `qual_lim`, tested on its top bit only;
        # a start and end inside one clock (SINGLE slots, or a jump idle -> active) is elapsed time 0 (`qual_zero_ok`).
        t_edge = Signal(init=1)              # type 0 / 7 (power-up: the edge trigger)
        t_serial = Signal(name="t_serial")   # type 6
        t_pulse, t_timeout, t_runt, t_slope, t_window = (Signal(name=n) for n in
                                                       ("t_pulse", "t_timeout", "t_runt", "t_slope", "t_window"))
        q_lt = Signal()                      # condition "<" on a timed type (1 pulse, 4 slope); else ">"
        q_ldz = Signal()                     # counter restarts at a zone change (runt, slope), else at a hysteresis change
        tt = unpack(st.trig_type, "trig_type")
        ty = tt.type
        # trigger type decode: ONE register -> next-value table (the registers `cfg_ty_chg` compares D with Q);
        # `falling` is the trig_slope copy of the configuration block above (set there, only compared here)
        timed_lt = tt.cond & ((ty == 1) | (ty == 4))       # "<" condition counts for the timed types 1 / 4 only
        ty_decode = {                                      # name: (register, next value)
            "t_edge": (t_edge, (ty == 0) | (ty == 7)),
            "t_pulse": (t_pulse, ty == 1),
            "t_timeout": (t_timeout, ty == 2),
            "t_runt": (t_runt, ty == 3),
            "t_slope": (t_slope, ty == 4),
            "t_window": (t_window, ty == 5),
            "q_lt": (q_lt, timed_lt),
            "falling": (falling, st.trig_slope),
            "q_ldz": (q_ldz, (ty == 3) | (ty == 4)),         # not in the change compare
            "t_serial": (t_serial, ty == 6),
        }
        chg_cmp = [rn for k, rn in ty_decode.items() if k != "q_ldz"]
        m.d.sync += [r.eq(n) for r, n in ty_decode.values() if r is not falling]
        m.d.comb += band_sat.eq(~t_edge)
        # limit (load-boundary value in registers, quasi-static: the firmware writes time, then type, then arms;
        # valid 3 clocks after the write): ">" e > T <=> T - 1 - (e - 1) < 0 -> load T - 1; "<" e < T <=> T - 2 -
        # (e - 1) >= 0 -> load T - 2; runt = "> 1 clock" -> load 0. qual_cnt one clock after the load = the limit, then
        # - 1 per clock, held once negative (top bit).
        t_ext, t_sub = Signal(33, name="qual_t"), Signal(33, name="qual_t_sub")
        # subtrahend 1 + "<" (the condition bit counts for the timed types 1 / 4 only; timeout and runt: ">")
        m.d.comb += [t_ext.eq(st.trig_time), t_sub.eq(1 + timed_lt)]
        lim_raw = carry_split(m, "qual_lim_raw", t_ext, t_sub, 33, lo=16, subtract=True)
        lim = Signal(33, name="qual_lim")
        lim_next = Mux(t_runt, 0, lim_raw)
        m.d.sync += lim.eq(lim_next)
        # Row TRIG-TIMER-STATE (item-4 F6, built here, TODO_done): qual_cnt and timeout_pend run on across a write of the type /
        # condition / time / slope and start at power-up without a start, so the next timed end or timeout would be
        # judged against a start under the old setting (or none). Gate on a fresh start: `qual_fresh` = the timer
        # restarted (a `load`) since the last change of the setting it times; a timed end whose start lies in an
        # earlier clock (the qual_cnt path) and a due timeout count only while it is set. A start and end inside one
        # clock (elapsed 0, zero_ok) is fresh by itself; the edge and window types have no timer (never gated).
        # Change detect on the registers the setting already passes (no copy of it): `cfg_ty_chg` = the decoded type /
        # condition / slope registers take a new value (registered compare of their D and Q: high in the first clock
        # that shows the new type, 1 clock after the write), `cfg_lim_chg` = `qual_lim` takes a new value (three
        # registered 11-bit D / Q compares: high in the first clock of the new limit, 3 clocks after the write). A load
        # in a change clock does not count (it may load the old limit). Levels / source are not covered (their
        # change moves the hysteresis state, which restarts the timer at its next edge).
        ty_chg = Signal(name="cfg_ty_chg")
        lim_chg = Signal(3, name="cfg_lim_chg")
        m.d.sync += [ty_chg.eq(Cat(*[n for _, n in chg_cmp]) != Cat(*[r for r, _ in chg_cmp]))] + \
                    [lim_chg[i].eq(lim_next[11 * i:11 * i + 11] != lim[11 * i:11 * i + 11]) for i in range(3)]
        cfg_chg = ty_chg | lim_chg.any()
        fresh = Signal(name="qual_fresh")    # power-up 0: the counter starts expired without a start
        fresh_ok = fresh & ~cfg_chg
        # elapsed 0 qualifies only for "<" with a limit >= 1 (timed types 1 / 4); T != 0 in two registered chunks
        t_nz_lo, t_nz_hi, zero_ok = Signal(name="qual_t_nz_lo"), Signal(name="qual_t_nz_hi"), Signal(name="qual_zero_ok")
        m.d.sync += [t_nz_lo.eq(st.trig_time[0:16] != 0), t_nz_hi.eq(st.trig_time[16:32] != 0),
                     zero_ok.eq(q_lt & (t_nz_lo | t_nz_hi))]

        cnt = Signal(33, name="qual_cnt", init=1 << 32)   # power-up: expired
        cnt_neg = cnt[32]
        cnt_ok = cnt_neg ^ q_lt              # ">": elapsed beyond the limit; "<": not yet beyond
        zq_hi, zq_lo = Signal(name="zone_hi"), Signal(name="zone_lo")   # zone of the last sample (power-up: mid)
        to_pend = Signal(name="timeout_pend")  # idle since an edge to idle, timeout not yet delivered (type 2) / reached
        # timeout due as a LEVEL (REVIEW-TARGETS item 3): in type 2 to_pend stays set after the expiry until the event is
        # consumed (a real fire at stage 4) or an edge ends the idle stay, so an expiry while unarmed / fired / in holdoff
        # fires at the first armed, holdoff-free clock (once per idle stay). Consume path: stage 4 sees the previous
        # beat's `edge` in the clock in which stage 3 qualifies the next beat; `to_consumed` (comb from stage 4 = that
        # beat's real fire, type 2 only) masks this beat's t_fire and clears to_pend in the same clock, so no second
        # event of the stay is in flight (the stage 3 and stage 4 views of the stay stay equal). Depth: fire (6 register
        # inputs) -> to_consumed -> t_fire -> q0 -> edge register, LUT logic only.
        to_consumed = Signal(name="timeout_consumed")
        hi0, hi1 = at_hi0, at_hi1
        lo0, lo1 = ~above_lo0 & ~at_hi0, ~above_lo1 & ~at_hi1
        act0, act1 = Mux(falling, lo0, hi0), Mux(falling, lo1, hi1)
        idl_p0 = Mux(falling, zq_hi, zq_lo)                  # zone before slot 0 = the previous clock's last zone
        idl_p1 = Mux(falling, hi0, lo0)                      # zone before slot 1 = slot 0
        mid_p0, mid_p1 = ~zq_hi & ~zq_lo, ~hi0 & ~lo0
        mid0, mid1 = ~hi0 & ~lo0, ~hi1 & ~lo1
        on_p0, on0, on1 = above ^ falling, state0 ^ falling, state1 ^ falling
        ec0, ec1 = state0 ^ above, state1 ^ state0                       # hysteresis change
        zc0 = (hi0 ^ zq_hi) | (lo0 ^ zq_lo)                              # zone change
        zc1 = (hi1 ^ hi0) | (lo1 ^ lo0)
        idl0, idl1 = Mux(falling, hi0, lo0), Mux(falling, hi1, lo1)
        # runt depth flag: the current mid stay (since the last idle sample) reached the inner threshold. Cleared by an
        # idle sample, set by a sample beyond the inner threshold (never an idle one). No mid term needed: a sample in
        # the active zone sets the hysteresis state (on), which blocks the runt end until the next idle sample clears
        # the flag. runt_deep = after the last sample of the previous clock (power-up 0), deep_s0 = after slot 0.
        deep = Signal(name="runt_deep")
        deep_s0 = ~idl0 & (deep | deep_in0)
        rd0, rd1 = deep, deep_s0                                         # depth reached before slot 0 / slot 1
        # ends with a time test (pulse: edge to idle; runt: mid -> idle while idle; slope: the edge to active)
        end0 = (t_pulse & ec0 & ~on0) | (t_runt & mid_p0 & idl0 & ~on_p0 & rd0) | (t_slope & edge0)
        end1 = (t_pulse & ec1 & ~on1) | (t_runt & mid_p1 & idl1 & ~on0 & rd1) | (t_slope & edge1)
        z0 = t_slope & idl_p0                                            # slope jump idle -> active: elapsed 0
        z1 = Mux(q_ldz, zc0, ec0) | (t_slope & idl_p1)                   # the start was slot 0 of this clock
        # window inside state (item-4 D1): set by a sample in [thr_lo + 4, thr_hi - 4] (win_inner), cleared by a high or
        # low sample, held in the rest of mid (power-up 0 = outside); runs always. A +-1-code dither at hi / lo never
        # reaches the inner band, so a slow noisy crossing changes it once. win_inside = after the last sample of the
        # previous clock, ins0 = after slot 0, ins1 = after slot 1.
        inside = Signal(name="win_inside")
        win_set0, win_set1 = inner0, inner1
        ins0 = win_set0 | (mid0 & inside)
        ins1 = win_set1 | (mid1 & ins0)
        win0 = Mux(falling, ins0 & ~inside, inside & ~ins0)
        win1 = Mux(falling, ins1 & ~ins0, ins0 & ~ins1)
        t_fire = to_pend & cnt_neg & ~ec0 & ~ec1 & ~to_consumed          # timeout due, no edge in this clock, not consumed
        q0 = ((t_edge & edge0) | (end0 & Mux(z0, zero_ok, cnt_ok & fresh_ok)) | (t_window & win0)
              | (t_timeout & t_fire & fresh_ok))
        q1 = (t_edge & edge1) | (end1 & Mux(z1, zero_ok, cnt_ok & fresh_ok)) | (t_window & win1)
        load = Mux(q_ldz, zc0 | zc1, ec0 | ec1)
        m.d.sync += [fresh.eq(~cfg_chg & (fresh | load)),
                     cnt.eq(down_counter(cnt, load, lim)),
                     zq_hi.eq(hi1), zq_lo.eq(lo1), deep.eq(~idl1 & (deep_s0 | deep_in1)), inside.eq(ins1),
                     to_pend.eq(Mux(ec1, ~on1, Mux(ec0, ~on0, to_pend & ~(to_consumed | (t_fire & ~t_timeout)))))]

        # serial pattern engine (type 6, S4-8): this beat's stage 3 values in, a registered hit out; the hit of the beat
        # holding the last sample reaches `edge` 2 clocks after that beat's q0 / q1 would (trig.idx = that beat + 2)
        c_above = Signal(name="ser_c_above")  # clock channel hysteresis state (DUAL: one sample per beat)
        c_state = c_at_hi | (c_above_lo & c_above)
        m.d.sync += c_above.eq(c_state)
        m.submodules.serial = ser = SerialTrigger()
        m.d.comb += [ser.d_lvl.eq(state1), ser.d_start.eq(edge0 | edge1), ser.d_chg.eq(ec0 | ec1),
                     ser.c_lvl.eq(c_state), ser.single.eq(beat.single), ser.serial.eq(t_serial), ser.cfg_chg.eq(cfg_chg),
                     ser.time.eq(st.trig_time), ser.pattern.eq(st.ser_pattern), ser.mask.eq(st.ser_mask),
                     ser.cfg.eq(st.ser_cfg), ser.cfg2.eq(st.ser_cfg2),
                     ser.pattern_hi.eq(Cat(st.ser_pattern_1, st.ser_pattern_2, st.ser_pattern_3)),
                     ser.mask_hi.eq(Cat(st.ser_mask_1, st.ser_mask_2, st.ser_mask_3))]
        edge, edge_lane = Signal(name="edge"), Signal(name="edge_lane")   # edge = the qualified event of the type
        edge_q = Signal(name="edge_q")       # edge one clock ago (type 2: inside a run of due beats)
        m.d.sync += [above.eq(state1), idx3.eq(idx2),
                     edge.eq(q0 | q1 | ser.hit), edge_q.eq(edge),
                     edge_lane.eq(~q0 & ~ser.hit)]

        # ---- auto trigger: tick unless the source channel is on and a qualified event came within the timeout -------
        # (S4-4 D4: reset by the qualified event `edge`, not the raw hysteresis edge; type 0: the same)
        # Type 2: `edge` is high for every beat while the timeout is due and not consumed (a run that starts at the
        # expiry beat; runs of two stays are apart by the edge beat, a consumed run ends at once). Only the first beat
        # of a run restarts the count = the expiry instant, as with the one-clock timeout pulse before the level rule:
        # auto ticks and 0x0E [3:2] unchanged (an unarmed STOP with an idle signal still reads 0 after the timeout).
        tb = self.timeout_bits
        since_edge = Signal(tb + 1)          # top bit = timed out (held)
        waiting = ~since_edge[tb]
        m.d.sync += since_edge.eq(Mux(edge & ~(t_timeout & edge_q), 0,
                                      Mux(since_edge[tb], since_edge, (since_edge + 1)[:tb + 1])))
        tick = Signal()
        m.d.sync += tick.eq(period[0:self.tick_bits] == 0)
        src_on = Mux(src_b, st.ch_enable[1], st.ch_enable[0])   # ch_enable bit 0 = CH1 (source 0), bit 1 = CH2 (source 1)
        force = Signal()
        m.d.sync += force.eq(Mux(auto, tick & ~(src_on & waiting), self.cmd.cmd_force))

        # ---- holdoff (S4-4 D5): a second 33-bit down-counter loaded with H - 1 at each real (not forced) event; a
        # qualified event fires only once it is negative = more than H clocks after the last real event; forced events
        # are not gated. H = 0: never gates (power-up expired). Limit in registers (2 clocks after the write).
        h_ext = Signal(33, name="holdoff_h")
        m.d.comb += h_ext.eq(st.trig_holdoff)
        h_lim = carry_split(m, "holdoff_lim", h_ext, 1, 33, lo=16, subtract=True)
        h_cnt = Signal(33, name="holdoff_cnt", init=1 << 32)
        h_ok = h_cnt[32]
        real = Signal(name="edge_ok")
        m.d.comb += real.eq(edge & h_ok)

        # ---- stage 4: one event per arm rise ------------------------------------------------------------------------
        arm_q, fired = Signal(name="arm_q"), Signal(name="fired")
        arm_rise = self.trig.arm & ~arm_q
        fire = self.trig.arm & (~fired | arm_rise) & (real | force)
        m.d.comb += to_consumed.eq(t_timeout & fire & real)
        m.d.sync += [arm_q.eq(self.trig.arm), self.trig.event.eq(fire),
                     h_cnt.eq(down_counter(h_cnt, fire & real, h_lim))]
        with m.If(fire):
            m.d.sync += [fired.eq(1), self.trig.idx.eq(idx3), self.trig.lane.eq(real & edge_lane),
                         self.trig.forced.eq(~real)]
        with m.Elif(arm_rise):
            m.d.sync += fired.eq(0)

        m.d.comb += [
            # stock 0x3C (stock simulation: 3 before 536.9 ms = 2^26 clocks after power-up, 0 after, without edges):
            # the source channel's enable while a real edge came within the timeout (power-up counts), not per event;
            # no scan term (stock RTL interface: wait_a/wait_b = auto_waiting & enable; on the device the stock design
            # shows 3 in roll, then 0 from 20 s; a stock 3 seen 50-135 ms after power-up is inside the power-up timeout).
            # Both bits = the source channel's enable
            # (stock simulation: CH2 off, source CH1 -> 3; stock RTL interface wait_a/wait_b single-source)
            self.status.trig_wait.eq(Mux(waiting, src_on.replicate(2), 0)),
            self.status.trig_mean_ch1.eq(mean["a"]),         # R 0x3D / 0x3E (plain signed; facade packs)
            self.status.trig_mean_ch2.eq(mean["b"]),
        ]
        return m
