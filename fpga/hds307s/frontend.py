# Sample front end (spec docs/32): per ADC pad group offset + clamp + gain + saturation + GND select
# (the stock arithmetic, stock ADC input stage), then the element former: rec stream (DUAL / SINGLE
# / PEAK, decimation = valid low) and the raw stream (every clock) with the element index (docs/31
# §1). Clock domain: core. Ports: adc (AdcIn) in; rec (RecStream) to the recorder, raw (RawStream)
# to trigger and stats; settings = the native frontend record (register window 0x20-0x2F, docs/46
# §4); the GND select is loaded from the record into frontend-local registers and applied in the
# saturation register (a coupling / position write applies 2 clocks later); restart = the record
# start, which ends the element being formed so that a new interval starts at once. Verification:
# fpga/verify/frontend/. Three parts: gain and offset (sample_path), the acquisition low-pass
# (lowpass.py; before the trigger tap and the element former: trigger and record see the same
# samples, in packed SINGLE those of group a), and high resolution (high_resolution; only the stored
# samples).
from amaranth.hdl import *
from amaranth.lib import data, wiring
from amaranth.lib.wiring import In, Out

from .iface import *
from .eg4 import mult18
from .noreset import holds
from .lowpass import LowPass, SETTLE_CLOCKS as LOWPASS_SETTLE_CLOCKS

# pad group a = pins of 0x4B, b = 0x4C; DUAL: lane 0 = a, lane 1 = b
GROUPS = ("a", "b")
# per group, native fields: offset, clamp thresholds + values, gain, GND value, relays
REG = {
    "a": ("adc_ofs_a", "over_thr_a", "under_thr_a", "clamp_vals_a", "gain_a", "gnd_pos_a", "fe_ch1"),
    "b": ("adc_ofs_b", "over_thr_b", "under_thr_b", "clamp_vals_b", "gain_b", "gnd_pos_b", "fe_ch2"),
}
COUPLING_GND = 2                    # fe_chN coupling code (iface.FeRow): GND
# Timing the record model and the benches rely on (clocks):
REC_D = 1  # rec.valid comes this many clocks after the clock behind the element's last raw beat
# Record start (the write that applies sample_div, interleave, peak / acq_lp) -> every element that
# leaves after this has no old setting in it. Parts: the low-pass is settled (settings registers,
# stage registers, two boxcars of the longest length; an upper bound, in simulation 33 of 42), the
# sample register, the rec delay. Not in the sum: the rows of the sample path, written at least
# WRITE_GAP_MIN clocks before the start (iface.SAMPLE_PATH_CLOCKS). Simulated at acq_lp 4, two
# lanes: an offset or threshold written in the clock of the start leaves 1 old element, written 1
# clock earlier none.
SAMPLE_REGISTER_CLOCKS = 1
SETTLE_CLOCKS = LOWPASS_SETTLE_CLOCKS + SAMPLE_REGISTER_CLOCKS + REC_D
# restart -> the element being formed ends this many clocks later. It is the load point of settings
# that are new in the clock of the restart or one clock later (iface.SlotManagerPorts.restart): the
# applied copy is 2 registers behind the settings record
RESTART_LOAD_CLOCKS = 3
# restart -> rec.valid of the element that the restart cut short (not valid in packed SINGLE when
# the cut interval was the first of its pair). The first element of the new settings follows one
# element time later: its intervals, the emit register and REC_D lie between
RESTART_CLOCKS = RESTART_LOAD_CLOCKS + 1 + REC_D
# bits of the sample interval - 1: the largest reload the MCU writes, 2 x 500,000,000 - 1 (slowest
# rate, dual-channel PEAK), is below 2^30
INTERVAL_BITS = 30
# High resolution: the mean of 2^k samples, k = 0..15. The samples are added as sample x 2^(15 - k),
# so the mean always sits in bits [15:23] of the sum and needs no output shifter. The sum starts at
# half a code (2^14) for the rounding. 2^k samples of -128..127 x 2^(15 - k) + 2^14 fit 23 signed
# bits.
MEAN_LSB = 15
SUM_BITS = MEAN_LSB + 8
HALF_CODE = 1 << 14


# settings of the frontend block, handed over by the facade. Each setting is declared here and
# nowhere else: the register table (rows_*.py) names the field and takes its width, sign and place
# from this struct
class FrontendSettings(data.Struct):
    sample_div: INTERVAL_BITS
    interleave: 1
    peak: 8
    fe_ch1: 7
    fe_ch2: 7
    adc_ofs_a: signed(8)
    adc_ofs_b: signed(8)
    over_thr_a: signed(10)
    over_thr_b: signed(10)
    under_thr_a: signed(10)
    under_thr_b: signed(10)
    clamp_vals_a: 16
    clamp_vals_b: 16
    gain_a: signed(12)
    gain_b: signed(12)
    gnd_pos_a: signed(8)
    gnd_pos_b: signed(8)


class FrontEnd(wiring.Component):
    def __init__(self):
        super().__init__({
            "adc": In(AdcIn),
            "rec": Out(RecStream),
            "raw": Out(RawStream),
            "settings": In(FrontendSettings),
            # one clock, Commands.record_start: the element being formed ends RESTART_LOAD_CLOCKS
            # later and the new interval, mode and pair start there. The element index goes on
            "restart": In(1),
            # no status port: the register table has no frontend read row nor event (regmap_v3
            # STATUS_FIELDS, EVENT_BLOCKS)
        })

    def sample_path(self, m, g):
        """pad sample -> 8-bit corrected sample. Registers: pad, offset sum and compares, clamp,
        MULT18 in, MULT18 out, rounded product, saturation (sample_d). SAMPLE_PATH_CLOCKS (6) counts
        them without the pad register: that long after a write of offset, clamp or gain no sample_d
        has the old value. A coupling or position write needs 2 clocks (GND select in the
        saturation register)"""
        st = self.settings
        r_off, r_over, r_under, r_vals, r_gain, r_pos, r_fe = REG[g]
        offset = st[r_off]                           # signed 8
        # the MCU precomputes in the pad domain over_thr = min(hi, 127) - ofs and under_thr =
        # max(lo, -128) - ofs (signed 10) and clamp_vals = {clip8(hi), clip8(lo)} (docs/46 §4); for
        # every pad / ofs / hi / lo this gives the same result as clamping to [lo, hi] and then to
        # -128..127 (checked exhaustively)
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

        # product / 1024, rounded to the nearest code (a half rounds up). 10 bits: -128 x a gain
        # near -2.0 gives +256
        scaled = Signal(signed(10), name=f"scaled_{g}")
        fits = (scaled[7] == scaled[9]) & (scaled[8] == scaled[9])      # -128..127
        # GND coupling: the channel position replaces the saturated sample inside the saturation
        # register. gnd_sel and gnd_value are frontend-local copies of the record fields (the record
        # flip-flops sit in the register bank, far from this path), so a coupling / position write
        # applies 2 clocks later (copy, then saturation register)
        gnd_sel, gnd_value = Signal(name=f"gnd_sel_{g}"), Signal(signed(8), name=f"gnd_value_{g}")
        sample_d = Signal(signed(8), name=f"sample_d_{g}")               # = the saturation register
        m.d.sync += [
            gnd_sel.eq(data.View(FeRow, st[r_fe]).coupling == COUPLING_GND),
            gnd_value.eq(st[r_pos]),
            scaled.eq(product[10:20].as_signed() + product[9]),
            sample_d.eq(Mux(gnd_sel, gnd_value, Mux(fits, scaled[0:8], Mux(scaled[9], -128, 127)))),
        ]
        return sample_d

    def high_resolution(self, m, sample_in, count, elem_end, cut, log2_next, window_mask):
        """per group the rounded mean of the last 2^k samples of the element that ends, valid in the clock after
        elem_end like the PEAK min / max; k = 0: the last sample. An interval shorter than 2^k samples gives the sum
        of all its samples / 2^k, which is not their mean: the MCU writes no such k (mcu/fpgamap/src/acq.rs, HiRes).
        sample_in: the value the sample register takes; log2_next: k of the next element; window_mask: 2^k - 1
        cut: this elem_end comes from a restart, count is not 0"""
        log2_current = Signal(4, name="mean_log2")
        with m.If(elem_end):
            m.d.sync += log2_current.eq(log2_next)
        # a window starts on the beat whose count is 2^k - 1 (in general: low k bits all ones, which
        # only restarts early sums that nobody reads) and on the first beat of an element.
        # Registered one beat earlier, where these low bits are still 0; elem_end is the beat with
        # count 0, except for the one a restart forces (cut).
        window_start = Signal(init=1, name="mean_window_start")
        m.d.sync += window_start.eq(((count[0:15] & window_mask) == 0) | cut)
        # the sample taken at elem_end is already the first one of the next element
        log2_sample = Signal(4, name="mean_log2_sample")
        m.d.comb += log2_sample.eq(Mux(elem_end, log2_next, log2_current))
        mean = {}
        for g in GROUPS:
            weighted = Signal(signed(SUM_BITS), name=f"mean_weighted_{g}")
            total = Signal(signed(SUM_BITS), name=f"mean_sum_{g}")
            m.d.sync += [
                weighted.eq(sample_in[g] << (~log2_sample)[0:4]),       # 15 - k = ~k in 4 bits
                total.eq(Mux(window_start, Const(HALF_CODE, signed(SUM_BITS)), total) + weighted),
            ]
            mean[g] = total[MEAN_LSB:SUM_BITS].as_signed()
        return mean

    def next_settings(self, m, peak_row):
        """the acquisition settings behind their two register stages, as the applied copy takes them at an
        element end: (reload, reload is 0, single, peak, hires k, its 2^k - 1)"""
        st = self.settings
        # 0x20/0x21 SAMPLE_RELOAD = interval - 1 itself (docs/46 §4); the MCU builds it
        # (mcu/fpgamap AcqRegs::v3_sample_reload: 2 x div - 1 for dual PEAK, else max(div, 1) - 1),
        # so no PEAK doubling and no div - 1 carry here. One (min, max) pair per interval in PEAK.
        # shadow snapshot, registered each clock (one snapshot: reload, single, peak stay together)
        reload_reg = st.sample_div   # the two sample_reload rows, never half-written
        # stage 1 registers the value, zero chunks and modes (no reduction before the load select);
        # stage 2 = load point (>= 2 clocks after the shadow write; no register pair half-written)
        reload_s1 = Signal(INTERVAL_BITS)
        # power-up: the registered reload_next is 0, so its zero flags start at 1 (a 0 flag with
        # count 0 at the first elem_end would start a 2^30-clock element: the element former stalls)
        lo_zero = Signal(init=1, name="reload_lo_zero")
        hi_zero = Signal(init=1, name="reload_hi_zero")
        peak_s1 = Signal()
        single_s1 = Signal()
        hires_s1 = Signal(4)
        m.d.sync += [
            reload_s1.eq(reload_reg),
            lo_zero.eq(reload_reg[0:16] == 0),
            hi_zero.eq(reload_reg[16:] == 0),
            peak_s1.eq(peak_row.peak),
            single_s1.eq(st.interleave),
            hires_s1.eq(peak_row.hires_log2),
        ]
        reload_next = Signal(INTERVAL_BITS)                   # interval - 1
        reload_next_zero = Signal(init=1)  # reload_next == 0, registered with it; power-up as above
        single_next = Signal()
        peak_next = Signal()
        hires_next = Signal(4)
        # 2^k - 1 of hires_next, decoded from the stage-1 register (16-entry decode, LUT logic)
        window_mask_next = Signal(15)
        m.d.sync += [
            reload_next.eq(reload_s1),
            reload_next_zero.eq(lo_zero & hi_zero),
            single_next.eq(single_s1),
            peak_next.eq(peak_s1),
            hires_next.eq(hires_s1),
            window_mask_next.eq((Const(1, 16) << hires_s1) - 1),
        ]
        return reload_next, reload_next_zero, single_next, peak_next, hires_next, window_mask_next

    def elaborate(self, platform):
        m = Module()
        st = self.settings
        sample_d = {g: self.sample_path(m, g) for g in GROUPS}
        peak_row = data.View(PeakRow, st.peak)           # row 0x23: peak, hires_log2, acq_lp
        m.submodules.lowpass = lowpass = LowPass()
        m.d.comb += [
            lowpass.log2_samples.eq(peak_row.acq_lp),
            lowpass.single.eq(st.interleave),
            lowpass.sample[0].eq(sample_d["a"]),
            lowpass.sample[1].eq(sample_d["b"]),
        ]
        sample, sample_peak, sample_in = {}, {}, {}
        for lane, g in enumerate(GROUPS):
            # the value the sample registers take: raw, PEAK and high resolution all start from it
            d = Signal(signed(8), name=f"sample_in_{g}")
            m.d.comb += d.eq(lowpass.filtered[lane])
            sample[g] = Signal(signed(8), name=f"sample_{g}")
            # same D as sample, own register for the PEAK compare (timing: the shared register's
            # fanout to raw / rec routed into the min/max CE path); keep: yosys would merge the two
            sample_peak[g] = Signal(signed(8), name=f"sample_peak_{g}", attrs={"keep": 1})
            m.d.sync += [sample[g].eq(d), sample_peak[g].eq(d)]
            sample_in[g] = d

        # ---- acquisition settings: applied copy, loaded at an element end ------------------------
        (reload_next, reload_next_zero, single_next, peak_next, hires_next,
         window_mask_next) = self.next_settings(m, peak_row)

        single = Signal()  # 0x22 interleave: single channel (lane 0 = group a = first)
        peak = Signal()                              # 0x23 = 1
        # packed SINGLE (docs/32): interleave at a slow rate (reload_next != 0). The groups' samples
        # sit 4 ns apart there, not half an interval, so an element = two consecutive interval
        # samples of group a (lane 0 = interval n, lane 1 = n + 1), one element per 2 intervals.
        # reload_next 0 (250 MSa/s) keeps (a, b). PEAK is per group and ignores interleave (the MCU
        # never sets both). Loaded with single / peak / reload_next (same load point).
        packed = Signal(name="packed")
        count = Signal(INTERVAL_BITS)  # clocks left in the element being formed
        first = Signal(init=1)  # first beat of an element (PEAK min/max restart)
        # elem_end = (count == 0) as a register, derived from count's next value (the zero compare
        # as the count mux select missed timing on the 125 MHz capture clock)
        elem_end = Signal(init=1)
        window_mask = Signal(15)                     # 2^k - 1 of the applied k
        m.d.sync += [
            first.eq(elem_end),
            count.eq(Mux(elem_end, reload_next, count - 1)),
            elem_end.eq(Mux(elem_end, reload_next_zero, count == 1)),
        ]
        # restart: elem_end is forced RESTART_LOAD_CLOCKS after it (`cut` = that clock). Without it
        # a new interval waits for the end of the old one, up to 8 s at the slowest rate
        restart_at = Signal(RESTART_LOAD_CLOCKS, name="restart_at")
        cut = restart_at[-1]
        m.d.sync += restart_at.eq(Cat(self.restart, restart_at[:-1]))
        with m.If(restart_at[-2]):
            m.d.sync += elem_end.eq(1)
        with m.If(elem_end):                         # the applied copy loads at the element end
            m.d.sync += [single.eq(single_next), peak.eq(peak_next),
                         packed.eq(single_next & ~peak_next & ~reload_next_zero),
                         window_mask.eq(window_mask_next)]

        mean = self.high_resolution(m, sample_in, count, elem_end, cut, hires_next, window_mask)

        # ---- PEAK min/max per group over the element, including this beat ------------------------
        low, high, elem_low, elem_high = {}, {}, {}, {}
        for g in GROUPS:
            acc_low, acc_high = Signal(signed(8), name=f"acc_low_{g}"), Signal(signed(8), name=f"acc_high_{g}")
            low[g], high[g] = Signal(signed(8), name=f"low_{g}"), Signal(signed(8), name=f"high_{g}")
            s = sample_peak[g]
            # signed 8-bit compares on carry chains (as LUT logic: 6 LUT levels)
            below = s < acc_low
            above = acc_high < s
            m.d.comb += [
                low[g].eq(Mux(first | below, s, acc_low)),
                high[g].eq(Mux(first | above, s, acc_high)),
            ]
            m.d.sync += [acc_low.eq(low[g]), acc_high.eq(high[g])]
            # the element's min/max in the clock after elem_end
            elem_low[g], elem_high[g] = acc_low, acc_high
        # ---- element index; the element is emitted one clock after elem_end: then acc_low/acc_high
        #      hold its min/max including the last beat -------------------------
        idx = Signal(IDX_BITS)                       # index of the element being formed
        emit, emit_peak, emit_single = Signal(name="emit"), Signal(name="emit_peak"), Signal(name="emit_single")
        emit_idx = Signal(IDX_BITS)
        emit_packed = Signal(name="emit_packed")
        # packed: pair_second = this interval end completes the pair (toggles per interval end, 0 if
        # not packed); pair_a = group a's mean of the first interval (taken a clock after its end)
        pair_second = Signal(name="pair_second")
        pair_a = Signal(signed(8), name="pair_a")
        elem_out = Signal(name="elem_out")           # this interval end emits an element
        m.d.comb += elem_out.eq(elem_end & (~packed | pair_second))
        with m.If(elem_end):
            m.d.sync += pair_second.eq(packed & ~pair_second)
        with m.If(cut):                              # the next interval is the first of a pair
            m.d.sync += pair_second.eq(0)
        with m.If(first & pair_second):
            m.d.sync += pair_a.eq(mean["a"])
        m.d.sync += emit.eq(elem_out)
        with m.If(elem_out):
            m.d.sync += [idx.eq(idx + 1), emit_idx.eq(idx), emit_peak.eq(peak), emit_single.eq(single),
                         emit_packed.eq(packed)]
        # ---- rec stream (registered) -------------------------------------------------------------
        elem = Signal.like(self.rec.elem, name="rec_elem", reset_less=True)
        holds(elem)                                 # loads only under emit
        m.d.comb += self.rec.elem.eq(elem)
        m.d.sync += [self.rec.valid.eq(emit)]
        with m.If(emit):
            m.d.sync += [elem.idx.eq(emit_idx)]
            with m.If(emit_peak):
                m.d.sync += [elem.fmt.eq(FMT_PEAK)] + [elem.lane[i].eq(v) for i, v in enumerate(
                    (elem_low["a"], elem_high["a"], elem_low["b"], elem_high["b"]))]
            with m.Else():
                m.d.sync += [elem.fmt.eq(Mux(emit_single, FMT_SINGLE, FMT_DUAL)),
                             elem.lane[0].eq(Mux(emit_packed, pair_a, mean["a"])),
                             elem.lane[1].eq(Mux(emit_packed, mean["a"], mean["b"])),
                             elem.lane[2].eq(0), elem.lane[3].eq(0)]

        # ---- raw stream: every clock, the beat the element former takes now ----------------------
        m.d.comb += [
            self.raw.beat.idx.eq(idx), self.raw.beat.single.eq(single), self.raw.beat.packed.eq(packed),
            # pair_second can stay high for one more element after packed SINGLE ends
            self.raw.beat.second.eq(packed & pair_second),
            self.raw.beat.lane[0].eq(sample["a"]), self.raw.beat.lane[1].eq(sample["b"]),
        ]
        return m
