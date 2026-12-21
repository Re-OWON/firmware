# Sample front end (spec docs/32): per ADC pad group offset + clamp + gain + saturation + GND select (the stock
# arithmetic, ../docs/14 'ADC input stage'), then the element former: rec stream (DUAL / SINGLE / PEAK, decimation =
# valid low) and the raw stream (every clock) with the element index (docs/31 §1).
# Clock domain: core. Ports: adc (AdcIn) in; rec (RecStream) to the recorder, raw (RawStream) to trigger and stats;
# settings = the native frontend record (register window 0x20-0x2F, docs/46 §4); the GND select is loaded from the record
# into frontend-local registers and applied in the saturation register (a coupling / position write applies 2 clocks later). Verification: fpga/verify/frontend/.
# Hi-res (S4-7 D2-D4, docs/32 §2): row 0x23 [4:1] hires_log2 = k; outside PEAK each stored sample is the rounded mean of
# the last 2^k corrected samples of its interval; the raw stream is the plain sample for every k.
# Acquisition low-pass (NI10 D5, docs/32): row 0x23 [7:5] acq_lp = k (caps [2] acq_lp); k != 0 passes the corrected
# samples through two cascaded 2^k-sample boxcars before the trigger tap (raw) and the element former (rec, PEAK, hi-res),
# so trigger and record see the same samples and shift by the same count. SINGLE: the taps run over the 250 MSa/s
# sequence a0 b0 a1 b1 .. (both lanes), DUAL: per lane at 125 MSa/s. k = 0: bypassed (clock-for-clock the ni9 path).
from amaranth.hdl import *
from amaranth.lib import wiring
from amaranth.lib.wiring import In, Out

from .iface import *
from .eg4 import carry, less_than, mult18

GROUPS = ("a", "b")                 # pad group a = pins of 0x4B, b = 0x4C (../docs/14); DUAL: lane 0 = a, lane 1 = b
REG = {                             # per group, native fields: offset, clamp thresholds + values, gain, GND value, relays
    "a": ("adc_ofs_a", "over_thr_a", "under_thr_a", "clamp_vals_a", "gain_a", "gnd_pos_a", "fe_ch1"),
    "b": ("adc_ofs_b", "over_thr_b", "under_thr_b", "clamp_vals_b", "gain_b", "gnd_pos_b", "fe_ch2"),
}
COUPLING_GND = 2                    # fe_chN coupling code (regmap_v3.FE_FIELDS): GND
# hi-res accumulator: the sample enters pre-scaled by 2^(15 - k), the accumulator restarts at 2^14 (= the rounding
# half 2^(k-1) at that scale), so the rounded mean (sum + 2^(k-1)) >> k is bits [15:23] (no output shift mux; signed:
# 2^k samples x -128..127 x 2^(15-k) + 2^14 fits 23 bits)
HIRES_W, HIRES_TOP = 23, 15
HIRES_ROUND = 1 << 14
# acquisition low-pass: per boxcar 4 add stages, stage j adds the sample 2^j samples back (j < k) or doubles (j >= k), so
# a boxcar's gain is 16 for every k (no output shift mux). Widest tap first: the narrowest operands carry the deepest
# delay lines. Stage 1 input = 2x + 1 (+1/2 code: the final rounding); its 13-bit sum (units 1/32 code) is truncated to
# units 1/4 code (10 bits) for boxcar 2, whose 14-bit sum / 64 is the output (units 1 code, rounded):
#   u_n = (4 S1_n + 2L) >>> k,  out_n = (sum of the last L u) >>> (k + 2),  S1_n = sum of the last L = 2^k samples.
# Latency: 8 clocks (one register per stage), then the filter's group delay L - 1 samples (k = 0: bypassed, 0 clocks).
ACQ_LP_TAPS = (3, 2, 1, 0)          # log2 of the tap distance in samples, stage order inside one boxcar
ACQ_LP_LATENCY = 8                  # clocks: 2 boxcars x 4 stage registers


class FrontEnd(wiring.Component):
    def __init__(self):
        super().__init__({
            "adc": In(AdcIn),
            "rec": Out(RecStream),
            "raw": Out(RawStream),
            "settings": In(settings_layout("frontend")),
            # no status port: the register table has no frontend read row nor event (regmap_v3 STATUS_FIELDS,
            # EVENT_SOURCES)
        })

    def sample_path(self, m, g):
        """pad sample -> 8-bit corrected sample D: 6 clocks (in reg, offset, clamp, MULT18 in + out, product, saturation),
        GND select inside the saturation register (loaded from the record: a coupling / position write applies 2 clocks later);
        the 7th clock is the sample register (elaborate, behind the acquisition low-pass)"""
        st = self.settings
        r_off, r_over, r_under, r_vals, r_gain, r_pos, r_fe = REG[g]
        offset = st[r_off]                           # signed 8
        # the MCU precomputes in the pad domain over_thr = min(hi, 127) - ofs and under_thr = max(lo, -128) - ofs
        # (signed 10) and clamp_vals = {clip8(hi), clip8(lo)} (docs/46 §4); for every pad / ofs / hi / lo this gives the
        # same result as clamping to [lo, hi] and then to -128..127 (checked exhaustively)
        over_thr, under_thr = st[r_over], st[r_under]   # signed 10
        over_val, under_val = st[r_vals][8:16].as_signed(), st[r_vals][0:8].as_signed()

        pad = Signal(signed(8), name=f"pad_{g}")
        offset_sum = Signal(signed(9), name=f"offset_sum_{g}")
        clamped = Signal(signed(8), name=f"clamped_{g}")
        over, under = Signal(name=f"over_{g}"), Signal(name=f"under_{g}")
        m.d.sync += [
            pad.eq(getattr(self.adc, g)),
            offset_sum.eq(pad + offset),
            over.eq(pad > over_thr), under.eq(pad < under_thr),
            clamped.eq(Mux(over, over_val, Mux(under, under_val, offset_sum[0:8]))),
        ]
        clamped_18, gain_18 = Signal(signed(18), name=f"clamped18_{g}"), Signal(signed(18), name=f"gain18_{g}")
        m.d.comb += [clamped_18.eq(clamped), gain_18.eq(st[r_gain])]   # signed 12, 1024 = 1.0
        product = mult18(m, f"gain_mult_{g}", clamped_18, gain_18, signed=True)

        scaled = Signal(signed(9), name=f"scaled_{g}")                   # product bits 18:10
        overflow = scaled[8] != scaled[7]
        # GND coupling: the channel position replaces the saturated sample inside the saturation register. gnd_sel and
        # gnd_value are frontend-local copies of the record fields (the record flip-flops sit in the register bank, far
        # from this path), so a coupling / position write applies 2 clocks later (copy, then saturation register)
        gnd_sel, gnd_value = Signal(name=f"gnd_sel_{g}"), Signal(signed(8), name=f"gnd_value_{g}")
        sample_d = Signal(signed(8), name=f"sample_d_{g}")               # = the saturation register
        m.d.sync += [
            gnd_sel.eq(unpack(st[r_fe], r_fe).coupling == COUPLING_GND),
            gnd_value.eq(st[r_pos]),
            scaled.eq(product[10:19]),
            sample_d.eq(Mux(gnd_sel, gnd_value, Mux(overflow, Mux(scaled[8], -128, 127), scaled[0:8]))),
        ]
        return sample_d

    def acq_lowpass(self, m, x):
        """acquisition low-pass of the corrected sample D values x {group: signed 8} (header: ACQ_LP_TAPS); returns
        ({group: signed 8 filtered}, on): on = k != 0, the select of the sample registers' D"""
        st = self.settings
        # settings: stage 1 registers the shadow, stage 2 the decoded selects (static between writes; a k / mode
        # change settles within ACQ_LP_LATENCY + 2 L clocks)
        k_s1, single_s1 = Signal(3, name="acq_lp_s1"), Signal(name="acq_lp_single_s1")
        m.d.sync += [k_s1.eq(unpack(st.peak, "peak").acq_lp), single_s1.eq(st.interleave)]
        on, single = Signal(name="acq_lp_on"), Signal(name="acq_lp_single")
        adds = Signal(4, name="acq_lp_adds")          # bit j: the 2^j-sample tap stages add (j < k; k 5..7 = 4)
        m.d.sync += [on.eq(k_s1 != 0), single.eq(single_s1), adds.eq(Cat(k_s1 > j for j in range(4)))]

        def delayed(name, value, depth):
            """value 1..depth clocks back (list index d - 1 = d clocks back)"""
            line = []
            for d in range(1, depth + 1):
                r = Signal(value.shape(), name=f"{name}_d{d}")
                m.d.sync += r.eq(line[-1] if line else value)
                line.append(r)
            return line

        cur = dict(x)                                 # stage input per group (boxcar 1 stage 1: x, the +1/2 LSB below)
        half = lambda v: Cat(Const(1, 1), v).as_signed()   # 2v + 1
        widen = half
        for b in range(2):
            for j in ACQ_LP_TAPS:
                # history of the stage input: DUAL needs 2^j clocks, SINGLE 2^(j-1) (j = 0: 1, the other lane)
                hist = {g: delayed(f"acq_lp{b}_t{j}_{g}", cur[g], 1 << j) for g in GROUPS}
                nxt = {}
                for g in GROUPS:
                    other = GROUPS[1 - GROUPS.index(g)]
                    if j == 0:
                        # SINGLE: the sample before a_t is b_(t-1), the one before b_t is a_t
                        tap_single = hist[other][0] if g == "a" else cur[other]
                    else:
                        tap_single = hist[g][(1 << (j - 1)) - 1]
                    tap_dual = hist[g][(1 << j) - 1]
                    operand = Mux(adds[j], Mux(single, widen(tap_single), widen(tap_dual)), widen(cur[g]))
                    w = len(widen(cur[g])) + 1
                    r = Signal(signed(w), name=f"acq_lp{b}_sum{j}_{g}")
                    m.d.sync += r.eq(carry(m, f"acq_lp{b}_add{j}_{g}", widen(cur[g]) + operand, w))
                    nxt[g] = r
                cur, widen = nxt, (lambda v: v)
            if b == 0:
                # boxcar 1 sum: 13 bits, units 1/32 code (incl. the +1/2 code) -> units 1/4 code for boxcar 2
                cur = {g: cur[g][3:].as_signed() for g in GROUPS}
        # boxcar 2 sum: 14 bits, units 1/64 code; the rounding offset rode in from the input
        return {g: cur[g][6:14].as_signed() for g in GROUPS}, on

    def elaborate(self, platform):
        m = Module()
        st = self.settings
        sample_d = {g: self.sample_path(m, g) for g in GROUPS}
        filtered, lp_on = self.acq_lowpass(m, sample_d)
        sample, sample_peak, sample_in = {}, {}, {}
        for g in GROUPS:
            # the sample register's D: corrected sample, or the low-pass output (k != 0); raw, PEAK and hi-res take it
            d = Signal(signed(8), name=f"sample_in_{g}")
            m.d.comb += d.eq(Mux(lp_on, filtered[g], sample_d[g]))
            sample[g] = Signal(signed(8), name=f"sample_{g}")
            # same D as sample, own register for the PEAK compare (timing: the shared register's fanout to raw / rec
            # routed into the min/max CE path); keep: yosys would merge the two
            sample_peak[g] = Signal(signed(8), name=f"sample_peak_{g}", attrs={"keep": 1})
            m.d.sync += [sample[g].eq(d), sample_peak[g].eq(d)]
            sample_in[g] = d

        # ---- acquisition settings: applied copy, loaded at an element end ------------------------------------------
        # 0x20/0x21 SAMPLE_RELOAD = interval - 1 itself (docs/46 §4); the MCU builds it
        # (mcu/fpgamap AcqRegs::v3_sample_reload: 2 x div - 1 for dual PEAK, else max(div, 1) - 1), so no PEAK doubling
        # and no div - 1 carry here.
        # One (min, max) pair per interval in PEAK; PEAK + SINGLE one pair per interval as well.
        # snapshot of the shadow, registered each clock (one snapshot: reload, single and peak always belong together)
        reload_reg = st.sample_div                   # COMMIT group 0x20/0x21: never half-written
        peak_row = unpack(st.peak, "peak")           # 0x23 peak, hires_log2 = k (MAP_REV 9; regmap_v3.PEAK_FIELDS)
        peak_shadow = peak_row.peak
        hires_shadow = peak_row.hires_log2
        # stage 1 registers the value, its zero chunks and the modes (no reductions in front of the load select);
        # stage 2 = the load point (>= 2 clocks after the shadow write; COMMIT groups are never half-written, D-ONE-VERSION c4b)
        reload_s1 = Signal(32, name="reload_s1")
        # power-up: the registered reload_next is 0, so its zero flags start at 1 (a 0 flag with count 0 at the first
        # elem_end would start a 2^33-clock element: the element former stalls)
        lo_zero, hi_zero = Signal(init=1, name="reload_lo_zero"), Signal(init=1, name="reload_hi_zero")
        peak_s1, single_s1 = Signal(name="peak_s1"), Signal(name="single_s1")
        hires_s1 = Signal(4, name="hires_s1")
        m.d.sync += [reload_s1.eq(reload_reg), lo_zero.eq(reload_reg[0:16] == 0), hi_zero.eq(reload_reg[16:32] == 0),
                     peak_s1.eq(peak_shadow), single_s1.eq(st.interleave), hires_s1.eq(hires_shadow)]
        reload_next = Signal(33)                     # interval - 1
        reload_next_zero = Signal(init=1)            # reload_next == 0 (registered with it; power-up as above)
        single_next, peak_next = Signal(name="single_next"), Signal(name="peak_next")
        hires_next = Signal(4, name="hires_next")
        # window mask 2^k - 1 of hires_next, decoded from the stage-1 register (16-entry decode, LUT logic)
        win_mask_next = Signal(15, name="win_mask_next")
        m.d.sync += [reload_next.eq(reload_s1),
                     reload_next_zero.eq(lo_zero & hi_zero),
                     single_next.eq(single_s1), peak_next.eq(peak_s1),
                     hires_next.eq(hires_s1), win_mask_next.eq((Const(1, 16) << hires_s1) - 1)]

        single = Signal()                            # 0x22 interleave: single channel (lane 0 = group a = first)
        peak = Signal()                              # 0x23 = 1
        # packed SINGLE (deep-depth review D19, docs/32): interleave at a slow rate (reload_next != 0). The groups' samples
        # sit 4 ns apart there, not half an interval, so an element = two consecutive interval samples of group a
        # (lane 0 = interval n, lane 1 = n + 1), one element per 2 intervals. reload_next 0 (250 MSa/s) keeps (a, b); PEAK +
        # SINGLE keeps its min/max over both groups. Loaded with single / peak / reload_next (same load point).
        packed = Signal(name="packed")
        count = Signal(33)                           # clocks left in the element being formed
        first = Signal(init=1)                       # first beat of an element (PEAK min/max restart)
        # elem_end = (count == 0) as a register, derived from count's next value (the 33-bit zero compare as the
        # count mux select missed timing on the 125 MHz capture clock)
        elem_end = Signal(init=1)
        hires = Signal(4, name="hires")              # applied k (with peak / single / reload_next)
        win_mask = Signal(15, name="win_mask")       # 2^k - 1 of the applied k
        count_dec = carry(m, "count_dec", count - 1, 33)
        m.d.sync += [
            first.eq(elem_end),
            count.eq(Mux(elem_end, reload_next, count_dec)),
            elem_end.eq(Mux(elem_end, reload_next_zero, count == 1)),
        ]
        with m.If(elem_end):                         # the applied copy loads at the element end
            m.d.sync += [single.eq(single_next), peak.eq(peak_next),
                         packed.eq(single_next & ~peak_next & ~reload_next_zero),
                         hires.eq(hires_next), win_mask.eq(win_mask_next)]

        # ---- hi-res mean per group over the last 2^k beats of the interval (window end = the element's sample instant,
        # 0 clocks before it: the elem_end beat is the window's last sample) ------------------------------------------
        # win_restart = this beat is the window's first: its count has the low k bits all ones (count = 2^k - 1, the
        # last such beat before count 0), or it is the element's first beat (interval < 2^k: the window = the whole
        # interval). Registered from the previous beat: count - 1 has the low k bits all ones iff count's low k bits are
        # 0 (count >= 1 off elem_end; at elem_end count = 0, so the first beat restarts). k = 0: every beat restarts.
        win_restart = Signal(init=1, name="win_restart")
        m.d.sync += win_restart.eq((count[0:15] & win_mask) == 0)
        # the pre-scale shift uses the k of the element the beat belongs to: the beat registered at elem_end is the
        # next element's first (its k = hires_next, applied at the same edge)
        k_beat = Signal(4, name="hires_k_beat")
        m.d.comb += k_beat.eq(Mux(elem_end, hires_next, hires))
        mean = {}
        for g in GROUPS:
            # registered with sample (same D, same clock): sample << (15 - k), sign-extended to 23 bits
            prescaled = Signal(signed(HIRES_W), name=f"hires_in_{g}")
            m.d.sync += prescaled.eq(sample_in[g] << (~k_beat)[0:4])
            hires_acc = Signal(signed(HIRES_W), name=f"hires_acc_{g}")
            acc_sum = carry(m, f"hires_sum_{g}",
                            Mux(win_restart, Const(HIRES_ROUND, signed(HIRES_W)), hires_acc) + prescaled, HIRES_W)
            m.d.sync += hires_acc.eq(acc_sum)
            # the element's rounded mean in the clock after elem_end (as the PEAK min/max); k = 0: = the last sample
            mean[g] = hires_acc[HIRES_TOP:HIRES_W].as_signed()

        # ---- PEAK min/max per group over the element, including this beat ---------------------------------------------
        low, high, elem_low, elem_high = {}, {}, {}, {}
        for g in GROUPS:
            acc_low, acc_high = Signal(signed(8), name=f"acc_low_{g}"), Signal(signed(8), name=f"acc_high_{g}")
            low[g], high[g] = Signal(signed(8), name=f"low_{g}"), Signal(signed(8), name=f"high_{g}")
            s = sample_peak[g]
            # signed 8-bit compares as the sign of a 9-bit difference on a carry chain (as LUT logic: 6 LUT levels)
            below = less_than(m, f"peak_below_{g}", s.as_signed(), acc_low, 8)      # s < acc_low
            above = less_than(m, f"peak_above_{g}", acc_high, s.as_signed(), 8)     # s > acc_high
            m.d.comb += [
                low[g].eq(Mux(first | below, s, acc_low)),
                high[g].eq(Mux(first | above, s, acc_high)),
            ]
            m.d.sync += [acc_low.eq(low[g]), acc_high.eq(high[g])]
            elem_low[g], elem_high[g] = acc_low, acc_high   # the element's min/max in the clock after elem_end
        # ---- element index; the element is emitted one clock after elem_end: then acc_low/acc_high hold its
        # min/max including the last beat, so the PEAK+SINGLE pick below starts from registers -------------------------
        idx = Signal(IDX_BITS)                       # index of the element being formed
        emit, emit_peak, emit_single = Signal(name="emit"), Signal(name="emit_peak"), Signal(name="emit_single")
        emit_idx = Signal(IDX_BITS)
        emit_packed = Signal(name="emit_packed")
        # packed: pair_second = the interval ending now completes the pair (toggles per interval end, 0 while not
        # packed); pair_a = group a's mean of the pair's first interval (taken in the clock after its end)
        pair_second = Signal(name="pair_second")
        pair_a = Signal(signed(8), name="pair_a")
        elem_out = Signal(name="elem_out")           # this interval end emits an element
        m.d.comb += elem_out.eq(elem_end & (~packed | pair_second))
        with m.If(elem_end):
            m.d.sync += pair_second.eq(packed & ~pair_second)
        with m.If(first & pair_second):
            m.d.sync += pair_a.eq(mean["a"])
        m.d.sync += emit.eq(elem_out)
        with m.If(elem_out):
            m.d.sync += [idx.eq(idx + 1), emit_idx.eq(idx), emit_peak.eq(peak), emit_single.eq(single),
                         emit_packed.eq(packed)]
        # PEAK + SINGLE (HYPOTHESIS, docs/32): both groups are the one channel -> min/max over both, lanes 2/3 = copies
        # signed compares as the sign of a 9-bit difference on a carry chain (as LUT logic: 4 levels into the rec
        # lanes, which missed timing)
        a_below_b = less_than(m, "peak_ab_below", elem_low["a"], elem_low["b"], 8)      # low a < low b
        a_above_b = less_than(m, "peak_ab_above", elem_high["b"], elem_high["a"], 8)    # high a > high b
        low_ab = Mux(a_below_b, elem_low["a"], elem_low["b"])
        high_ab = Mux(a_above_b, elem_high["a"], elem_high["b"])

        # ---- rec stream (registered) ------------------------------------------------------------------------------
        m.d.sync += [self.rec.valid.eq(emit)]
        with m.If(emit):
            m.d.sync += [self.rec.elem.idx.eq(emit_idx)]
            with m.If(emit_peak & emit_single):
                m.d.sync += [self.rec.elem.fmt.eq(FMT_PEAK)] + [
                    self.rec.elem.lane[i].eq(v) for i, v in enumerate((low_ab, high_ab, low_ab, high_ab))]
            with m.Elif(emit_peak):
                m.d.sync += [self.rec.elem.fmt.eq(FMT_PEAK)] + [self.rec.elem.lane[i].eq(v) for i, v in enumerate(
                    (elem_low["a"], elem_high["a"], elem_low["b"], elem_high["b"]))]
            with m.Else():
                m.d.sync += [self.rec.elem.fmt.eq(Mux(emit_single, FMT_SINGLE, FMT_DUAL)),
                             self.rec.elem.lane[0].eq(Mux(emit_packed, pair_a, mean["a"])),
                             self.rec.elem.lane[1].eq(Mux(emit_packed, mean["a"], mean["b"])),
                             self.rec.elem.lane[2].eq(0), self.rec.elem.lane[3].eq(0)]

        # ---- raw stream: every clock, the beat the element former takes now ----------------------------------------
        m.d.comb += [
            self.raw.beat.idx.eq(idx), self.raw.beat.single.eq(single),
            self.raw.beat.lane[0].eq(sample["a"]), self.raw.beat.lane[1].eq(sample["b"]),
        ]
        return m
