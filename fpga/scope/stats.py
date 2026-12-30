# Streaming stats (spec docs/37): on the full-rate raw stream, per channel a reciprocal frequency
# counter (rows `events_*` / `ticks_*`, 0xF2-0xF9) on own Schmitt edges whose level comes from the
# extremes of the previous 8-tick block, for a slow signal of the previous two (rows `extremes_*`,
# 0xFA / 0xFB: one block). Clock domain: core.
# Ports: raw (RawStream) from the front end, timebase from top.py; no settings;
# cmd.cmd_stats_snap (register 0xF0) latches the read rows 0xF2-0xFB (docs/developer/46-register-map.md):
# rows = last cmd_stats_snap, power-up 0 (one snapshot of every row of both channels in one clock;
# reads have no side effect). Verification: fpga/scope/verify/stats/.
from amaranth.hdl import *
from amaranth.lib import data, wiring
from amaranth.lib.wiring import In, Out

from .iface import *

TICK_BITS = 22                                # read-back tick every 2^22 clocks (33.6 ms, chosen)
# counter widths (FW reads the `events_*` / `ticks_*` rows as these widths)
EVENT_BITS, TICKS_BITS = 26, 27
# a count of the latched pairs, modulo 16: a window latches at most one pair, so a reader that looks
# again within 16 windows (1.07 s) sees every new pair, also one of the same value
LATCH_BITS = 4
# ticks per level block, a power of two (268 ms): a square wave flat for a whole block gives no edge
# level, so at 50 % duty the levels hold down to a period of 16 ticks (1.86 Hz), where the `ticks`
# counter stops as well (2^26 clocks)
LEVEL_TICKS = 8
# ticks per hold span, a power of two, at least 2 and at least LEVEL_TICKS (537 ms, the period of
# the 1.86 Hz limit): the read-back pair holds between two events; a whole span without any event
# sets it to 0 / 0 (signal gone)
SPAN_TICKS = 16
# an interval between two events is long from a level block on, counted in quarter ticks (8.4 ms): a
# count of 32 is reached by every period above 268 ms and by none below 260 ms (3.85 Hz)
LONG_QUARTERS = 4 * LEVEL_TICKS
# the span's tick count is the timebase bits above the tick bits
SPAN_BITS = SPAN_TICKS.bit_length() - 1
assert LEVEL_TICKS & (LEVEL_TICKS - 1) == 0 and SPAN_TICKS & (SPAN_TICKS - 1) == 0, "tick counts are powers of two"
assert SPAN_TICKS >= LEVEL_TICKS and SPAN_TICKS >= 2, "the hold span covers a level block and a window (2 ticks)"
# HYPOTHESIS: no signal the MCU must count swings less than 16 codes; a capture of the smallest
# such signal would prove it. The noise of an open input can reach this at the smallest ranges and
# then gives events
MIN_P2P = 16                                  # smaller swings give no events


# status of the stats block, read by the facade: the fields of the read rows, then the one-clock
# event pulses. The register table (rows_*.py) names the fields and takes width and sign from this
# struct
class StatsStatus(data.Struct):
    events_ch1: EVENT_BITS
    ticks_ch1: TICKS_BITS
    latches_ch1: LATCH_BITS
    events_ch2: EVENT_BITS
    ticks_ch2: TICKS_BITS
    latches_ch2: LATCH_BITS
    # {maximum [15:8], minimum [7:0]} of the last finished level block, signed codes
    extremes_ch1: 16
    extremes_ch2: 16


class Sample(data.Struct):
    valid: 1
    value: signed(8)


class ChannelStats(wiring.Component):
    """extremes + Schmitt edges + reciprocal counter of one channel; `samples` = the clock's
    samples in order (1 or 2)"""
    def __init__(self, n_samples):
        assert n_samples in (1, 2)
        self.n_samples = n_samples
        super().__init__({
            "samples": In(data.ArrayLayout(Sample, n_samples)),
            # last clock of a level block (tick of the last window of the block)
            "block_end": In(1),
            "window_end": In(1),                   # last clock of a counter window
            "quarter_tick": In(1),                 # one clock per quarter tick
            "span_wrapped": In(1),                 # the window end is also the end of a hold span
            "events_rb": Out(EVENT_BITS),          # read-back pair of the last finished window
            "ticks_rb": Out(TICKS_BITS),
            "latches_rb": Out(LATCH_BITS),         # pairs latched so far, changes with the pair
            "extremes": Out(16),                   # {max, min} of the last finished level block
        })

    def elaborate(self, platform):
        m = Module()
        block_end, window_end, span_wrapped = self.block_end, self.window_end, self.span_wrapped
        samples = [(s.valid, s.value) for s in self.samples]
        # ---- extremes per level block ------------------------------------------------------------
        run_max, run_min = Signal(signed(8), name="run_max", init=-128), Signal(signed(8), name="run_min", init=127)
        run_seen = Signal()
        # the clock's samples reduced first and registered (no compare chain over samples + run
        # value in one clock); the block runs one clock later as a whole (its end delayed with it),
        # so its extremes are unchanged
        beat_max, beat_min = Signal(signed(8), name="beat_max", init=-128), Signal(signed(8), name="beat_min", init=127)
        beat_seen, block_end_q = Signal(name="beat_seen"), Signal(name="block_end_q")
        # one or two samples; the pair compare runs beside the validity muxes (no compare -> mux ->
        # compare chain)
        (o0, x0), (o1, x1) = samples[0], samples[-1]
        if len(samples) == 1:
            bmx, bmn, bseen = Mux(o0, x0, -128), Mux(o0, x0, 127), o0
        else:
            # pair compares on carry chains (as LUT logic into a mux select they are too deep for
            # one clock)
            x1_above = x0 < x1
            x1_below = x1 < x0
            bmx = Mux(o0 & o1, Mux(x1_above, x1, x0), Mux(o1, x1, Mux(o0, x0, -128)))
            bmn = Mux(o0 & o1, Mux(x1_below, x1, x0), Mux(o1, x1, Mux(o0, x0, 127)))
            bseen = o0 | o1
        m.d.sync += [beat_max.eq(bmx), beat_min.eq(bmn), beat_seen.eq(bseen), block_end_q.eq(block_end)]
        # signed compares on carry chains (as LUT logic they are too deep for one clock)
        beat_above = run_max < beat_max
        beat_below = beat_min < run_min
        # no beat_seen term: an unseen beat holds -128 / 127, whose compare is never true
        # (beat_max > run_max false), so each run bit = LUT4 (block_end_q, compare, beat, run)
        # behind the carry (otherwise beat_max -> run_max needs 3 LUT levels and is too slow)
        mx = Mux(beat_above, beat_max, run_max)
        mn = Mux(beat_below, beat_min, run_min)
        seen = run_seen | beat_seen
        # block pair = the finished block's extremes, held until the next block ends; then it is the
        # pair of the block before
        block_max, block_min = Signal(signed(8), name="block_max"), Signal(signed(8), name="block_min")
        before_max, before_min = Signal.like(block_max, name="before_max"), Signal.like(block_min, name="before_min")
        with m.If(block_end_q):
            m.d.sync += [run_max.eq(-128), run_min.eq(127), run_seen.eq(0), before_max.eq(block_max), before_min.eq(block_min),
                         block_max.eq(Mux(seen, mx, 0)), block_min.eq(Mux(seen, mn, 0))]
        with m.Else():
            m.d.sync += [run_max.eq(mx), run_min.eq(mn), run_seen.eq(seen)]
        m.d.comb += self.extremes.eq(Cat(block_min, block_max))

        # ---- edge level from the finished block, or the last two ---------------------------------
        # A block shorter than the period can miss a peak of a sine; two hold a whole period down to
        # 1.86 Hz. They settle a block later, so they serve a slow signal only (two_blocks, below)
        two_blocks = Signal()
        level_max, level_min = Signal(signed(8), name="level_max"), Signal(signed(8), name="level_min")
        m.d.sync += [level_max.eq(Mux(two_blocks & (block_max < before_max), before_max, block_max)),
                     level_min.eq(Mux(two_blocks & (before_min < block_min), before_min, block_min))]
        # p2p and max + min are registered one clock after the level pair, the levels one clock
        # later (the two sums as one LUT ripple are too slow at 125 MHz). The pair
        # holds, so they hold too. The level pair always has max >= min (an unseen block holds
        # 0 / 0, a seen one folds every sample into both), so max - min is 0..255 and
        # p2p >= MIN_P2P alone says that the block has a real swing.
        p2p = Signal(8)
        sum_q = Signal(signed(9), name="max_plus_min")
        m.d.sync += [p2p.eq(level_max - level_min),
                     sum_q.eq(level_max + level_min)]
        thr_hi, thr_lo = Signal(signed(9), name="thr_hi"), Signal(signed(9), name="thr_lo")
        edges_ok = Signal()
        # a quarter of the swing inside the extremes: thr_hi = (3 max + min) >> 2 and
        # thr_lo = (max + 3 min) >> 2, made from 2 (max + min) +- p2p. Both thresholds are crossed
        # only by a swing of more than half of p2p, so noise up to that height gives no second event
        # on one edge. Each is rounded once: an extreme that moves by one code moves it by one at most
        m.d.sync += [thr_hi.eq(((sum_q << 1) + p2p) >> 2),
                     thr_lo.eq(((sum_q << 1) - p2p) >> 2),
                     edges_ok.eq(p2p >= MIN_P2P)]

        # ---- Schmitt edges through the clock's samples -------------------------------------------
        # per-sample threshold flags registered first (9-bit x > thr compares inside the Schmitt
        # chain are too slow at 125 MHz): the chain runs on 1-bit flags one clock later (thresholds
        # hold for a level block)
        flags = []
        for k, (ok, x) in enumerate(samples):
            v, above, below = Signal(name=f"edge_v{k}"), Signal(name=f"above{k}"), Signal(name=f"below{k}")
            m.d.sync += [v.eq(edges_ok & ok), above.eq(x > thr_hi), below.eq(x < thr_lo)]
            flags.append((v, above, below))
        sch = Signal()
        s = sch
        rises = []
        for k, (v, above, below) in enumerate(flags):
            r = Signal(name=f"rise{k}")
            m.d.comb += r.eq(v & ~s & above)
            rises.append(r)
            s = Mux(v, Mux(s, ~below, above), s)
        # without valid levels the state waits high: the first event after they load needs a fall
        # first, so it is a real rising edge (from a low state, a signal that is high at the load
        # would give an event in the middle of its period)
        m.d.sync += sch.eq(s | ~edges_ok)
        # edge flag registered (no compare/Schmitt chain in front of the event carry); the counter
        # below runs two clocks later as a whole (flags + event; window_end delayed with it), so its
        # counts are unchanged. At most one rise per clock: a rise in the first sample leaves the
        # Schmitt state high for the second one, which then cannot rise
        event = Signal()
        window_end_d, window_end_q = Signal(name="window_end_d"), Signal(name="window_end_q")
        m.d.sync += [event.eq(Cat(rises).any()), window_end_d.eq(window_end), window_end_q.eq(window_end_d)]

        # ---- reciprocal counter ------------------------------------------------------------------
        # It counts the clocks from the window's first event to its last one, and the events after
        # the first. Window = 2 ticks (2^23 clocks); no events after the first one -> the window
        # extends until one comes or ticks saturate at bit 26 (low frequencies): then read-back
        # 0 / 0. A window without any event keeps the read-back; only a whole hold span without one
        # clears it and restarts the counter. The span ends on a window end; span_wrapped is stable
        # around window_end_q (2 clocks after the tick).
        span_end_q = window_end_q & span_wrapped
        event_in_span = Signal()
        with m.If(span_end_q | event):
            m.d.sync += event_in_span.eq(event)
        started = Signal()
        events = Signal(EVENT_BITS)
        # events != 0 as a flag (the 26-bit OR into the window-end set / clear of ticks / last_ticks
        # / read-back is too deep for one clock): set with the first counted event, cleared with
        # events; no wrap (<= 1 event per clock over <= 2 windows of 2^23 clocks < 2^26), so
        # counted == (events != 0)
        counted = Signal()
        ticks = Signal(TICKS_BITS)
        last_ticks = Signal(TICKS_BITS)
        ticks_next = Signal(TICKS_BITS)
        m.d.comb += ticks_next.eq(ticks + 1)
        ticks_full = ticks[TICKS_BITS - 1]
        # length of the running interval, stopped at LONG_QUARTERS (its top bit). Two long pairs in
        # a row = a slow signal (a change of the front end can give a faster one a single long pair)
        quarters = Signal(range(LONG_QUARTERS + 1))
        interval_long, long_before = Signal(name="interval_long"), Signal(name="long_before")
        # nothing is counted then: the latch below copies 0 / 0
        silent_span = span_end_q & ~event_in_span
        with m.If((window_end_q & (counted | ticks_full)) | silent_span):
            m.d.sync += [self.events_rb.eq(events), self.ticks_rb.eq(last_ticks),
                         self.latches_rb.eq(self.latches_rb + 1),
                         two_blocks.eq(interval_long & long_before), long_before.eq(interval_long),
                         interval_long.eq(0), quarters.eq(0),
                         started.eq(0), events.eq(0), counted.eq(0), ticks.eq(0), last_ticks.eq(0)]
        with m.Elif(started):
            with m.If(~ticks_full):
                m.d.sync += ticks.eq(ticks_next)
            with m.If(self.quarter_tick & ~quarters[-1]):
                m.d.sync += quarters.eq(quarters + 1)
            # an event after the stop (ticks_full) is not counted: the pair keeps what was counted
            # before it, and a signal below the stop frequency reads 0 / 0 (no event after the first
            # one) instead of a wrong value
            with m.If(event & ~ticks_full):
                m.d.sync += [events.eq(events + 1), counted.eq(1), last_ticks.eq(ticks_next),
                             interval_long.eq(quarters[-1])]
        with m.Elif(event):
            m.d.sync += started.eq(1)
        return m


class Stats(wiring.Component):
    def __init__(self):
        super().__init__({
            "raw": In(RawStream),
            # shared timebase: free-running count since power-up (Top.timebase, counted in top.py)
            "timebase": In(TICK_BITS + SPAN_BITS),
            # cmd_stats_snap: latch the read rows (docs/46 0xF0)
            "cmd": In(Commands),
            "status": Out(StatsStatus),
        })

    def elaborate(self, platform):
        m = Module()
        b = self.raw.beat
        # the tick count of the hold span: the timebase bits above the tick bits
        tick_in_span = self.timebase[TICK_BITS:]
        tick = Signal()
        m.d.sync += tick.eq(self.timebase[:TICK_BITS] == 0)
        # tick_in_span is the number of the tick that ends, valid in the clock of `tick` (and to the
        # end of its period). One counter for both channels: window, level block and hold span are
        # its low bits, so their ends coincide
        window_end = tick & tick_in_span[0]                    # frequency window = 2 ticks
        block_end = tick & ((tick_in_span & (LEVEL_TICKS - 1)) == LEVEL_TICKS - 1)
        # sampled at window_end_q, 2 clocks after the tick
        span_wrapped = tick_in_span == SPAN_TICKS - 1

        # each change of the timebase bit that toggles once per quarter tick
        quarter_bit, quarter_tick = Signal(name="quarter_bit"), Signal(name="quarter_tick")
        m.d.sync += [quarter_bit.eq(self.timebase[TICK_BITS - 2]),
                     quarter_tick.eq(self.timebase[TICK_BITS - 2] ^ quarter_bit)]

        l0, l1 = b.lane[0].as_signed(), b.lane[1].as_signed()
        m.submodules.ch1 = ch1 = ChannelStats(2)
        m.submodules.ch2 = ch2 = ChannelStats(1)
        m.d.comb += [ch1.samples[0].valid.eq(1), ch1.samples[0].value.eq(l0),
                     ch1.samples[1].valid.eq(b.single), ch1.samples[1].value.eq(l1),
                     ch2.samples[0].valid.eq(~b.single), ch2.samples[0].value.eq(l1)]
        for ch in (ch1, ch2):
            m.d.comb += [ch.block_end.eq(block_end), ch.window_end.eq(window_end), ch.span_wrapped.eq(span_wrapped),
                         ch.quarter_tick.eq(quarter_tick)]

        # ---- snapshot (register 0xF0 cmd_stats_snap) ---------------------------------------------
        # The strobe is registered once (snap_q: no bus decode in front of the row enables), then
        # every row of both channels is copied in that one clock. The sources are registers that
        # load in one clock each (events_rb / ticks_rb / latches_rb of both channels at the same window end, the
        # extremes of both at the same block end), so one snapshot = one window and one block for
        # both channels and both words of a pair (no facade pair snapshot). Power-up 0 = what the rows read before the first strobe.
        snap_q = Signal(name="snap_q")
        m.d.sync += snap_q.eq(self.cmd.cmd_stats_snap)
        # plain values; packing = facade (regmap_v3.STATUS_FIELDS)
        st = self.status
        for c, ch in enumerate((ch1, ch2)):
            n = f"_ch{c + 1}"
            rows = {"events": ch.events_rb, "ticks": ch.ticks_rb, "latches": ch.latches_rb, "extremes": ch.extremes}
            for f, live in rows.items():
                snap = Signal.like(live, name="snap_" + f + n, init=0)
                with m.If(snap_q):
                    m.d.sync += snap.eq(live)
                m.d.comb += getattr(st, f + n).eq(snap)
        return m
