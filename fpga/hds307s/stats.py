# Streaming stats (spec docs/37): on the full-rate raw stream, per channel a reciprocal frequency counter (stock 0x41-0x48; v3 `events_*` / `ticks_*` rows 0xF4-0xFF)
# on own Schmitt edges whose level comes from the extremes of the previous 8-tick block (the extremes are internal: their read
# rows 0xF0-0xF3 / 0xF8-0xFB had no MCU reader and went in map_rev 7). Clock domain: core. Ports: raw (RawStream) from
# the front end, timebase from top.py; no settings; cmd.cmd_stats_snap (v3 0xEF cmd_stats_snap); read rows
# 0xF4-0xF7 / 0xFC-0xFF of interface v3 (docs/46 §4): rows = last cmd_stats_snap, power-up 0 (one snapshot of every row of both channels in one clock; reads have no side
# effect). Verification: fpga/verify/stats/.
from amaranth.hdl import *
from amaranth.lib import wiring
from amaranth.lib.wiring import In, Out

from .iface import *
from .eg4 import carry, less_than

TICK_BITS = 22                                # read-back tick every 2^22 clocks (33.6 ms, chosen)
EVENT_BITS, TICKS_BITS = 26, 27               # counter widths (FW reads the `events_*` / `ticks_*` rows as these widths)
# ticks per level block, a power of two (268 ms): a square wave flat for a whole block gives no edge level, so at 50 % duty the
# levels hold down to a period of 16 ticks (1.86 Hz), where the `ticks` counter stops as well (2^26 clocks)
LEVEL_TICKS = 8
MIN_P2P = 16                                  # below: no events (HYPOTHESIS)


class ChannelStats:
    """extremes + Schmitt edges + reciprocal counter of one channel; `samples` = [(valid, signed 8-bit value)] in order"""
    def __init__(self, m, c, samples, tick, window_end, block_merge, block_first, level_load):
        n = lambda s: f"ch{c + 1}_{s}"
        # ---- extremes per tick period ---------------------------------------------------------------------------------
        run_max, run_min = Signal(signed(8), name=n("run_max"), init=-128), Signal(signed(8), name=n("run_min"), init=127)
        run_seen = Signal(name=n("run_seen"))
        # the clock's samples reduced first and registered (no compare chain over samples + run value in one
        # clock); the period runs one clock later as a whole (tick delayed with it), so its extremes are unchanged
        beat_max, beat_min = Signal(signed(8), name=n("beat_max"), init=-128), Signal(signed(8), name=n("beat_min"), init=127)
        beat_seen, tick_q = Signal(name=n("beat_seen")), Signal(name=n("tick_q"))
        # one or two samples; the pair compare runs beside the validity muxes (no compare -> mux -> compare chain)
        assert len(samples) in (1, 2)
        (o0, x0), (o1, x1) = samples[0], samples[-1]
        if len(samples) == 1:
            bmx, bmn, bseen = Mux(o0, x0, -128), Mux(o0, x0, 127), o0
        else:
            # pair compares as carry() borrows (an 8-bit LUT compare into a mux select took 8 LUT levels into beat_max)
            x1_above = less_than(m, n("x1_above"), x0, x1, 8)     # x1 > x0
            x1_below = less_than(m, n("x1_below"), x1, x0, 8)     # x1 < x0
            bmx = Mux(o0 & o1, Mux(x1_above, x1, x0), Mux(o1, x1, Mux(o0, x0, -128)))
            bmn = Mux(o0 & o1, Mux(x1_below, x1, x0), Mux(o1, x1, Mux(o0, x0, 127)))
            bseen = o0 | o1
        m.d.sync += [beat_max.eq(bmx), beat_min.eq(bmn), beat_seen.eq(bseen), tick_q.eq(tick)]
        # signed compares as the sign of a 9-bit carry difference (as LUT logic: 10 levels into max/min, 9.1 ns)
        beat_above = less_than(m, n("beat_above"), run_max, beat_max, 8)     # beat_max > run_max
        beat_below = less_than(m, n("beat_below"), beat_min, run_min, 8)     # beat_min < run_min
        # no beat_seen term: an unseen beat holds -128 / 127, whose borrow is never set (beat_max > run_max false), so each
        # run bit = LUT4 (tick_q, borrow, beat, run) behind the carry (otherwise beat_max -> run_max took 3 LUT levels
        # and missed timing)
        mx = Mux(beat_above, beat_max, run_max)
        mn = Mux(beat_below, beat_min, run_min)
        seen = run_seen | beat_seen
        # tick pair = the previous tick period's extremes (merged into the level block below; no read row)
        # stock 0xDA-0xDD = the tick pair itself, every tick, never loaded (as in the stock design on the device: stock 0xDA/0xDB
        # follow the input in WAIT with the record frozen while stock 0x62/0x63 hold)
        tick_max, tick_min = Signal(signed(8), name=n("tick_max")), Signal(signed(8), name=n("tick_min"))
        with m.If(tick_q):
            m.d.sync += [run_max.eq(-128), run_min.eq(127), run_seen.eq(0),
                         tick_max.eq(Mux(seen, mx, 0)), tick_min.eq(Mux(seen, mn, 0))]
        with m.Else():
            m.d.sync += [run_max.eq(mx), run_min.eq(mn), run_seen.eq(seen)]

        # ---- extremes of the level block: each finished tick pair merged in one clock after it (block_merge); the
        # block's first pair replaces the previous block. Both hold until the next tick's merge
        block_max, block_min = Signal(signed(8), name=n("block_max")), Signal(signed(8), name=n("block_min"))
        tick_above = less_than(m, n("tick_above"), block_max, tick_max, 8)   # tick_max > block_max
        tick_below = less_than(m, n("tick_below"), tick_min, block_min, 8)   # tick_min < block_min
        with m.If(block_merge):
            with m.If(block_first | tick_above):
                m.d.sync += block_max.eq(tick_max)
            with m.If(block_first | tick_below):
                m.d.sync += block_min.eq(tick_min)

        # ---- edge level from the finished block: p2p and max + min registered one clock after the block extremes, the
        # levels one clock later (p2p -> mid -> level as LUT ripple in one clock took 8.8 ns), loaded once per block
        # (level_load) and held for the next one
        p2p = Signal(9, name=n("p2p"))                  # max - min (>= 0 once max >= min)
        sum_q = Signal(signed(9), name=n("max_plus_min"))
        ordered = Signal(name=n("max_above_min"))
        m.d.sync += [p2p.eq(carry(m, n("p2p_next"), block_max - block_min, 9)),
                     sum_q.eq(carry(m, n("sum_next"), block_max + block_min, 9).as_signed()),
                     ordered.eq(less_than(m, n("ordered_next"), block_min, block_max, 8))]   # max > min
        thr_hi, thr_lo = Signal(signed(9), name=n("thr_hi")), Signal(signed(9), name=n("thr_lo"))
        edges_ok = Signal(name=n("edges_ok"))
        mid = sum_q >> 1
        hyst = p2p[3:9]
        thr_hi_next, thr_lo_next = carry(m, n("thr_hi_next"), mid + hyst, 9), carry(m, n("thr_lo_next"), mid - hyst, 9)
        with m.If(level_load):
            m.d.sync += [thr_hi.eq(thr_hi_next.as_signed()), thr_lo.eq(thr_lo_next.as_signed()),
                         edges_ok.eq((p2p >= MIN_P2P) & ordered)]

        # ---- Schmitt edges through the clock's samples ------------------------------------------------------------------
        # per-sample threshold flags registered first (9-bit x > thr compares inside the Schmitt chain took 10.0 ns): the
        # chain runs on 1-bit flags one clock later (thresholds hold for a level block)
        flags = []
        for k, (ok, x) in enumerate(samples):
            v, above, below = Signal(name=n(f"edge_v{k}")), Signal(name=n(f"above{k}")), Signal(name=n(f"below{k}"))
            m.d.sync += [v.eq(edges_ok & ok), above.eq(x > thr_hi), below.eq(x < thr_lo)]
            flags.append((v, above, below))
        sch = Signal(name=n("sch"))
        s = sch
        rises = []
        for k, (v, above, below) in enumerate(flags):
            r = Signal(name=n(f"rise{k}"))
            m.d.comb += r.eq(v & ~s & above)
            rises.append(r)
            s = Mux(v, Mux(s, ~below, above), s)
        m.d.sync += sch.eq(s)
        # edge count registered (no compare/Schmitt chain in front of the event carry); the counter below runs two
        # clocks later as a whole (flags + count; window_end delayed with it), so its counts are unchanged
        n_ev = Signal(2, name=n("n_events"))
        window_end_d, window_end_q = Signal(name=n("window_end_d")), Signal(name=n("window_end_q"))
        m.d.sync += [n_ev.eq(sum(rises)), window_end_d.eq(window_end), window_end_q.eq(window_end_d)]
        event = n_ev != 0

        # ---- reciprocal counter: clocks from the window's first event to its last one, events after the first ---------
        # (own design choice). Window = 2 ticks (2^23 clocks); no events after the first one -> the window extends until
        # one comes or ticks saturate at bit 26 (low frequencies); no event at all -> read-back 0 / 0.
        started = Signal(name=n("started"))
        events = Signal(EVENT_BITS, name=n("events"))
        # events != 0 as a flag (the 26-bit OR into the window-end SR/CE of ticks / last_ticks / read-back took
        # 4-5 LUT levels): set with the first counted event, cleared with events; no wrap (<= 3 events per clock over
        # <= 2 windows of 2^23 clocks < 2^26), so counted == (events != 0)
        counted = Signal(name=n("counted"))
        ticks = Signal(TICKS_BITS, name=n("ticks"))
        last_ticks = Signal(TICKS_BITS, name=n("last_ticks"))
        self.events_rb = Signal(EVENT_BITS, name=n("events_rb"))
        self.ticks_rb = Signal(TICKS_BITS, name=n("ticks_rb"))
        events_next = carry(m, n("events_next"), events + n_ev, EVENT_BITS)
        ticks_next = carry(m, n("ticks_next"), ticks + 1, TICKS_BITS)
        ticks_full = ticks[TICKS_BITS - 1]
        with m.If(window_end_q & (counted | ticks_full | ~started)):
            m.d.sync += [self.events_rb.eq(events), self.ticks_rb.eq(last_ticks),
                         started.eq(0), events.eq(0), counted.eq(0), ticks.eq(0), last_ticks.eq(0)]
        with m.Elif(started):
            with m.If(~ticks_full):
                m.d.sync += ticks.eq(ticks_next)
            with m.If(event):
                m.d.sync += [events.eq(events_next), counted.eq(1), last_ticks.eq(ticks_next)]
        with m.Elif(event):
            m.d.sync += started.eq(1)


class Stats(wiring.Component):
    def __init__(self):
        super().__init__({
            "raw": In(RawStream),
            "timebase": In(TICK_BITS),             # shared timebase: free-running count since power-up (Top.timebase, counted in top.py)
            "cmd": In(Commands),                   # cmd_stats_snap: latch the read rows (docs/46 0xEF)
            "status": Out(status_layout("stats")),
        })

    def elaborate(self, platform):
        m = Module()
        b = self.raw.beat
        count = self.timebase                      # free-running (shared timebase, was an own counter)
        tick, odd_tick = Signal(name="tick"), Signal(name="odd_tick")
        m.d.sync += tick.eq(count == 0)
        with m.If(tick):
            m.d.sync += odd_tick.eq(~odd_tick)
        window_end = tick & odd_tick                        # frequency window = 2 ticks

        # level block: LEVEL_TICKS ticks, the same for both channels. Clocks after `tick`: 1 the tick pair loads (tick_q
        # of the channel), 2 the pair merges into the block, 3 p2p / sum follow, 4 the finished block's levels load and
        # the block counter steps (so block_tick is constant over the merge and the load of one tick)
        block_tick = Signal(range(LEVEL_TICKS), name="block_tick")
        tick_delay = Signal(4, name="tick_delay")
        m.d.sync += tick_delay.eq(Cat(tick, tick_delay[:3]))
        with m.If(tick_delay[3]):
            m.d.sync += block_tick.eq(block_tick + 1)
        level_block = dict(block_merge=tick_delay[1], block_first=block_tick == 0,
                           level_load=tick_delay[3] & (block_tick == LEVEL_TICKS - 1))

        l0, l1 = b.lane[0].as_signed(), b.lane[1].as_signed()
        ch1 = ChannelStats(m, 0, [(Const(1), l0), (b.single, l1)], tick, window_end, **level_block)
        ch2 = ChannelStats(m, 1, [(~b.single, l1)], tick, window_end, **level_block)

        # ---- snapshot (docs/46 0xEF cmd_stats_snap): the strobe registered once (snap_q, no bus decode in front of the
        # row enables), then every row of both channels copied in that one clock. The sources are registers that load in
        # one clock each (events_rb / ticks_rb of both channels at the same window end), so one snapshot = one window
        # for both channels and both words of a pair (no facade pair snapshot). Power-up 0 = what the rows read before
        # the first strobe.
        snap_q = Signal(name="snap_q")
        m.d.sync += snap_q.eq(self.cmd.cmd_stats_snap)
        st = self.status                                   # plain values; packing = facade (regmap_v3.STATUS_FIELDS)
        for c, ch in enumerate((ch1, ch2)):
            n = f"_ch{c + 1}"
            rows = {"events": ch.events_rb, "ticks": ch.ticks_rb}
            for f, live in rows.items():
                snap = Signal.like(live, name="snap_" + f + n, init=0)
                with m.If(snap_q):
                    m.d.sync += snap.eq(live)
                m.d.comb += getattr(st, f + n).eq(snap)
        return m
