# Streaming stats (spec docs/37): on the full-rate raw stream, per channel a reciprocal frequency counter (stock 0x41-0x48; v3 `events_*` / `ticks_*` rows 0xF2-0xF9)
# on own Schmitt edges whose level comes from the extremes of the previous 8-tick block (the extremes are internal: their read
# rows had no MCU reader and went in map_rev 7). Clock domain: core. Ports: raw (RawStream) from
# the front end, timebase from top.py; no settings; cmd.cmd_stats_snap (v3 0xF0 cmd_stats_snap); read rows
# 0xF2-0xF9 of interface v3 (docs/46 §4): rows = last cmd_stats_snap, power-up 0 (one snapshot of every row of both channels in one clock; reads have no side
# effect). Verification: fpga/verify/stats/.
from amaranth.hdl import *
from amaranth.lib import data, wiring
from amaranth.lib.wiring import In, Out

from .iface import *

TICK_BITS = 22                                # read-back tick every 2^22 clocks (33.6 ms, chosen)
EVENT_BITS, TICKS_BITS = 26, 27               # counter widths (FW reads the `events_*` / `ticks_*` rows as these widths)
# ticks per level block, a power of two (268 ms): a square wave flat for a whole block gives no edge level, so at 50 % duty the
# levels hold down to a period of 16 ticks (1.86 Hz), where the `ticks` counter stops as well (2^26 clocks)
LEVEL_TICKS = 8
# ticks per hold span, a power of two, at least 2 and at least LEVEL_TICKS (537 ms, the period of the 1.86 Hz limit): the
# read-back pair holds between two events; a whole span without any event sets it to 0 / 0 (signal gone)
SPAN_TICKS = 16
assert LEVEL_TICKS & (LEVEL_TICKS - 1) == 0 and SPAN_TICKS & (SPAN_TICKS - 1) == 0, "tick counts are powers of two"
assert SPAN_TICKS >= LEVEL_TICKS and SPAN_TICKS >= 2, "the hold span covers a level block and a window (2 ticks)"
MIN_P2P = 16                                  # below: no events (HYPOTHESIS)


# status of the stats block, read by the facade: the fields of the read rows, then the one-clock event pulses. The register
# table (rows_*.py) names the fields and takes width and sign from this struct
class StatsStatus(data.Struct):
    events_ch1: EVENT_BITS
    ticks_ch1: TICKS_BITS
    events_ch2: EVENT_BITS
    ticks_ch2: TICKS_BITS


class ChannelStats:
    """extremes + Schmitt edges + reciprocal counter of one channel; `samples` = [(valid, signed 8-bit value)] in order"""
    def __init__(self, m, c, samples, block_end, window_end, span_wrapped):
        n = lambda s: f"ch{c + 1}_{s}"
        # ---- extremes per level block ---------------------------------------------------------------------------------
        run_max, run_min = Signal(signed(8), name=n("run_max"), init=-128), Signal(signed(8), name=n("run_min"), init=127)
        run_seen = Signal(name=n("run_seen"))
        # the clock's samples reduced first and registered (no compare chain over samples + run value in one
        # clock); the block runs one clock later as a whole (its end delayed with it), so its extremes are unchanged
        beat_max, beat_min = Signal(signed(8), name=n("beat_max"), init=-128), Signal(signed(8), name=n("beat_min"), init=127)
        beat_seen, block_end_q = Signal(name=n("beat_seen")), Signal(name=n("block_end_q"))
        # one or two samples; the pair compare runs beside the validity muxes (no compare -> mux -> compare chain)
        assert len(samples) in (1, 2)
        (o0, x0), (o1, x1) = samples[0], samples[-1]
        if len(samples) == 1:
            bmx, bmn, bseen = Mux(o0, x0, -128), Mux(o0, x0, 127), o0
        else:
            # pair compares on carry chains (as LUT logic into a mux select: 8 LUT levels into beat_max)
            x1_above = x0 < x1
            x1_below = x1 < x0
            bmx = Mux(o0 & o1, Mux(x1_above, x1, x0), Mux(o1, x1, Mux(o0, x0, -128)))
            bmn = Mux(o0 & o1, Mux(x1_below, x1, x0), Mux(o1, x1, Mux(o0, x0, 127)))
            bseen = o0 | o1
        m.d.sync += [beat_max.eq(bmx), beat_min.eq(bmn), beat_seen.eq(bseen), block_end_q.eq(block_end)]
        # signed compares on carry chains (as LUT logic: 10 levels into max/min, 9.1 ns)
        beat_above = run_max < beat_max
        beat_below = beat_min < run_min
        # no beat_seen term: an unseen beat holds -128 / 127, whose compare is never true (beat_max > run_max false), so each
        # run bit = LUT4 (block_end_q, compare, beat, run) behind the carry (otherwise beat_max -> run_max took 3 LUT levels
        # and missed timing)
        mx = Mux(beat_above, beat_max, run_max)
        mn = Mux(beat_below, beat_min, run_min)
        seen = run_seen | beat_seen
        # block pair = the finished block's extremes, held until the next block ends (no read row)
        block_max, block_min = Signal(signed(8), name=n("block_max")), Signal(signed(8), name=n("block_min"))
        with m.If(block_end_q):
            m.d.sync += [run_max.eq(-128), run_min.eq(127), run_seen.eq(0),
                         block_max.eq(Mux(seen, mx, 0)), block_min.eq(Mux(seen, mn, 0))]
        with m.Else():
            m.d.sync += [run_max.eq(mx), run_min.eq(mn), run_seen.eq(seen)]

        # ---- edge level from the finished block: p2p and max + min registered one clock after the block pair, the levels
        # one clock later (p2p -> mid -> level as LUT ripple in one clock took 8.8 ns); the pair holds, so they hold too
        p2p = Signal(9, name=n("p2p"))                  # max - min (>= 0 once max >= min)
        sum_q = Signal(signed(9), name=n("max_plus_min"))
        ordered = Signal(name=n("max_above_min"))
        m.d.sync += [p2p.eq(block_max - block_min),
                     sum_q.eq(block_max + block_min),
                     ordered.eq(block_min < block_max)]
        thr_hi, thr_lo = Signal(signed(9), name=n("thr_hi")), Signal(signed(9), name=n("thr_lo"))
        edges_ok = Signal(name=n("edges_ok"))
        mid = sum_q >> 1
        hyst = p2p[3:9]
        m.d.sync += [thr_hi.eq(mid + hyst),
                     thr_lo.eq(mid - hyst),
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
        # without valid levels the state waits high: the first event after they load needs a fall first, so it is a real
        # rising edge (from a low state a signal that is high at the load gave an event in the middle of its period)
        m.d.sync += sch.eq(s | ~edges_ok)
        # edge count registered (no compare/Schmitt chain in front of the event carry); the counter below runs two
        # clocks later as a whole (flags + count; window_end delayed with it), so its counts are unchanged
        n_ev = Signal(2, name=n("n_events"))
        window_end_d, window_end_q = Signal(name=n("window_end_d")), Signal(name=n("window_end_q"))
        m.d.sync += [n_ev.eq(sum(rises)), window_end_d.eq(window_end), window_end_q.eq(window_end_d)]
        event = n_ev != 0

        # ---- reciprocal counter: clocks from the window's first event to its last one, events after the first ---------
        # (own design choice). Window = 2 ticks (2^23 clocks); no events after the first one -> the window extends until
        # one comes or ticks saturate at bit 26 (low frequencies): then read-back 0 / 0. A window without any event
        # keeps the read-back; only a whole hold span without one clears it and restarts the counter.
        # The span ends on a window end; span_wrapped is stable around window_end_q (2 clocks after the tick).
        span_end_q = window_end_q & span_wrapped
        event_in_span = Signal(name=n("event_in_span"))
        with m.If(span_end_q | event):
            m.d.sync += event_in_span.eq(event)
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
        ticks_next = Signal(TICKS_BITS, name=n("ticks_next"))
        m.d.comb += ticks_next.eq(ticks + 1)
        ticks_full = ticks[TICKS_BITS - 1]
        silent_span = span_end_q & ~event_in_span      # nothing is counted then: the latch below copies 0 / 0
        with m.If((window_end_q & (counted | ticks_full)) | silent_span):
            m.d.sync += [self.events_rb.eq(events), self.ticks_rb.eq(last_ticks),
                         started.eq(0), events.eq(0), counted.eq(0), ticks.eq(0), last_ticks.eq(0)]
        with m.Elif(started):
            with m.If(~ticks_full):
                m.d.sync += ticks.eq(ticks_next)
            # an event after the stop (ticks_full) is not counted: the pair keeps what was counted before it, and a
            # signal below the stop frequency reads 0 / 0 (no event after the first one) instead of a wrong value
            with m.If(event & ~ticks_full):
                m.d.sync += [events.eq(events + n_ev), counted.eq(1), last_ticks.eq(ticks_next)]
        with m.Elif(event):
            m.d.sync += started.eq(1)


class Stats(wiring.Component):
    def __init__(self):
        super().__init__({
            "raw": In(RawStream),
            "timebase": In(TICK_BITS),             # shared timebase: free-running count since power-up (Top.timebase, counted in top.py)
            "cmd": In(Commands),                   # cmd_stats_snap: latch the read rows (docs/46 0xF0)
            "status": Out(StatsStatus),
        })

    def elaborate(self, platform):
        m = Module()
        b = self.raw.beat
        count = self.timebase                      # free-running (shared timebase, was an own counter)
        tick = Signal(name="tick")
        m.d.sync += tick.eq(count == 0)
        # one tick counter for both channels: window, level block and hold span are its low bits, so their ends coincide
        span_tick = Signal(range(SPAN_TICKS), name="span_tick")
        with m.If(tick):
            m.d.sync += span_tick.eq(span_tick + 1)
        window_end = tick & span_tick[0]                    # frequency window = 2 ticks
        block_end = tick & ((span_tick & (LEVEL_TICKS - 1)) == LEVEL_TICKS - 1)
        span_wrapped = span_tick == 0                       # true from the clock after the last tick of a span

        l0, l1 = b.lane[0].as_signed(), b.lane[1].as_signed()
        ch1 = ChannelStats(m, 0, [(Const(1), l0), (b.single, l1)], block_end, window_end, span_wrapped)
        ch2 = ChannelStats(m, 1, [(~b.single, l1)], block_end, window_end, span_wrapped)

        # ---- snapshot (docs/46 0xF0 cmd_stats_snap): the strobe registered once (snap_q, no bus decode in front of the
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
