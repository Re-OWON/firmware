# Record writer: puts the elements of one record into one ring of the sample store and keeps the account of what the ring
# holds. The slot manager starts, drops and finishes the records; the writer alone finds the end of a record: the trigger
# event plus `post` elements, a stop, or a change of the element format. Contract: docs/47 sections 1 to 3 and 4.2.
# Latency: one register. What the inputs say in one clock shows at all outputs in the next, all together.
# No delay line: an element is written when it arrives, at position idx mod ring size. The event comes up to TRIG_LATENCY
# elements late, so the trigger is armed only when the ring holds that many elements more than `pre`.
# Clock domain: sync. Verification: fpga/verify/record_writer/.
from amaranth.hdl import *
from amaranth.lib import enum, wiring

from .frontend import SETTLE_CLOCKS
from .iface import FMT_PEAK, IDX_BITS, POS_BITS, STORE_ADDR_BITS, RecordExtent, RecordWriterPorts, segment_ring
from .trigger import Trigger

TRIG_LATENCY = Trigger.LATENCY      # most elements by which trig.idx is behind the newest element at the event
TRIG_AHEAD = Trigger.AHEAD          # most elements by which it is ahead: the element that is still being formed
RING_SELECT_BITS = 4                # address bits that depend on the number of rings: the smallest ring has 4096 bytes


class State(enum.Enum, shape=3):
    IDLE = 0                        # no record
    WAIT = 1                        # a record without an element: the front end settles, or no element has come yet
    FILL = 2                        # fewer elements than the trigger needs before it; a roll record stays here
    ARMED = 3                       # the trigger may come
    POST = 4                        # the event has come, elements after it are missing
    ENDED = 5                       # the last element is written, the manager has to finish the record


class RecordWriter(wiring.Component):
    def __init__(self):
        super().__init__(RecordWriterPorts)

    def elaborate(self, platform):
        m = Module()
        control, mode, progress = self.control, self.control.mode, self.progress
        valid, elem, trig = self.rec.valid, self.rec.elem, self.trig

        state = Signal(State)
        extent = Signal(RecordExtent)
        waiting = state == State.WAIT
        live = (state == State.FILL) | (state == State.ARMED) | (state == State.POST)

        # ---- what this clock does --------------------------------------------------------------------------------------
        # Stop rule: only a triggered record of the normal layout goes on. A stop and a drop win over the element and the
        # event of their clock: these are not looked at, not even for a change of the format.
        # `stop_ends_post` is one clock behind `mode`, which changes in the clock after `start`: right in POST, which comes 3
        # clocks after that at the earliest. A roll record is never in POST.
        deep = mode.n == 0
        stop_ends_post = Signal()
        m.d.sync += stop_ends_post.eq(mode.sequence | deep)
        halt = Signal()
        blind = Signal()
        settled = Signal()
        same_fmt = elem.fmt == extent.fmt
        other_fmt = Signal()        # an element of another format is there
        take = Signal()             # the element belongs to the record
        fmt_change = Signal()       # it has another format: the record ends without a result
        event = Signal()            # the trigger event belongs to the record
        m.d.comb += [
            halt.eq(control.stop & (stop_ends_post | (state != State.POST))),
            blind.eq(control.drop | halt),
            take.eq(valid & ~blind & (waiting & settled | live & same_fmt)),
            other_fmt.eq(valid & ~same_fmt),
            fmt_change.eq(other_fmt & ~blind & live),
            event.eq(trig.event & ~blind & ~fmt_change & (state == State.ARMED)),
        ]

        # ---- settling time ---------------------------------------------------------------------------------------------
        # After new settings the front end delivers old samples for SETTLE_CLOCKS clocks, the clock that finds the change
        # included, and then one element that was begun with them. The time runs with and without a record.
        settle = Signal(range(SETTLE_CLOCKS))
        with m.If(control.drop | fmt_change):
            m.d.sync += [settle.eq(SETTLE_CLOCKS - 1), settled.eq(0)]
        with m.Elif(settle != 0):
            m.d.sync += settle.eq(settle - 1)
        with m.Elif(valid):
            m.d.sync += settled.eq(1)

        # ---- place in the ring -----------------------------------------------------------------------------------------
        # A ring is a power of two, so "mod ring size" is a mask and the ring base is joined without an adder. Positions
        # count elements of 2 bytes, or 4 bytes in PEAK.
        select_mask, select_base = segment_ring(mode.n, control.ring, RING_SELECT_BITS, (1 << RING_SELECT_BITS) - 1, 0)
        low_bits = STORE_ADDR_BITS - RING_SELECT_BITS
        byte_mask = Cat(Const(-1, low_bits), select_mask[:RING_SELECT_BITS])
        ring_base = Cat(Const(0, low_bits), select_base[:RING_SELECT_BITS])

        def position_mask(fmt):
            return Mux(fmt == FMT_PEAK, byte_mask[2:], byte_mask[1:])

        elem_mask = Signal(POS_BITS)
        position = Signal(POS_BITS)     # of the element
        after = Signal(POS_BITS)        # of the element that will follow it
        m.d.comb += [
            elem_mask.eq(position_mask(elem.fmt)),
            position.eq(elem.idx & elem_mask),
            after.eq((elem.idx + 1) & elem_mask),
        ]

        # ---- store write: address and data go along with every clock, `we` picks the elements --------------------------
        peak = elem.fmt == FMT_PEAK
        m.d.sync += [
            self.store_wr.we.eq(take),
            self.store_wr.addr.eq(Mux(peak, elem.idx << 2, elem.idx << 1) & byte_mask | ring_base),
            self.store_wr.data.eq(elem.lane),
            self.store_wr.wide.eq(peak),
        ]

        # ---- trigger against the stream --------------------------------------------------------------------------------
        # The trigger block names an element close to the newest one, so the low bits of the numbers are enough. `idx` rises
        # by 1, so an element that comes with the event is the one after the newest written. Both numbers that the trigger
        # element is compared with are therefore ready before the event, and one short compare is left for its clock:
        #   extent.ref   the first element not written yet. The trigger element is before it: it is written
        #   first_open   `post` elements before that. The trigger element is before it: the last element of the record,
        #                trig.idx + post, is written, too. The compare with `end_idx` would come too late for it
        # No event comes more than TRIG_LATENCY elements late. With `post` = TRIG_LATENCY + 2 at least two elements are
        # missing after the clock of the event, and every larger `post` counts as that.
        short_post = Signal(range(TRIG_LATENCY + 3))
        near = Shape.cast(range(-TRIG_LATENCY - 1, TRIG_AHEAD + TRIG_LATENCY + 3)).width     # of trig.idx - first_open
        assert near <= IDX_BITS         # the compare on the low bits of idx has to cover both bounds of the trigger's distance
        first_open = Signal(near)

        def trig_before(idx):           # or equal to it, if this clock brings the element `idx`
            return (trig.idx[:near] - idx[:near])[near - 1] | valid & (trig.idx[:near] == idx[:near])

        # ---- elements that are missing before the trigger may be armed; counts for FILL only ---------------------------
        post = Signal(POS_BITS)
        missing = Signal(POS_BITS + 1)
        last_missing = Signal()         # in FILL: missing == 1, set by the element before
        with m.If(control.start):
            m.d.sync += [
                post.eq(self.lengths.post),
                short_post.eq(Mux(self.lengths.post > TRIG_LATENCY + 1, TRIG_LATENCY + 2, self.lengths.post)),
                missing.eq(self.lengths.pre + TRIG_LATENCY),
            ]
        with m.Elif(take):
            m.d.sync += [missing.eq(missing - 1), last_missing.eq(missing == 2)]

        # ---- the last element, trig.idx + post -------------------------------------------------------------------------
        # In POST it is still to come: a record that has it at the event, the element of that clock included, goes from ARMED
        # to ENDED. `idx` rises by 1, so the first equal one is the last element of the record:
        #   post = 0             POST only if the trigger element is ahead; then the trigger element ends the record
        #   event ahead          up to post + TRIG_AHEAD elements are missing, 1 at least
        #   wrap of idx (2^17)   both sides wrap at 2^16, which divides it. No more than 2^15 elements are missing, so 16
        #                        bits do not match too early
        end_idx = Signal(POS_BITS + 1)
        second_idx = Signal(POS_BITS + 1)       # of the second element after the newest written
        last_next = Signal()            # in POST: the next element is the last one. Set by the event, before
                                        # `end_idx` is there, with a short compare, then by each element
        with m.If(event):
            m.d.sync += end_idx.eq(trig.idx + post)
        with m.If(take):
            m.d.sync += second_idx.eq(elem.idx + 2)
        with m.If(state != State.POST):         # first_open + 1: the element that comes with the event
            m.d.sync += last_next.eq(trig.idx[:near] == (first_open + valid)[:near])
        with m.Elif(valid):                     # not taken: the record ends, `last_next` is not used any more
            m.d.sync += last_next.eq(second_idx == end_idx)

        # ---- account of the ring ---------------------------------------------------------------------------------------
        # `ref` is the position after the newest element until the event, then the position of the trigger element. If
        # that element is still to come, both are the same position, so `ref` never moves after the event.
        newest_idx = Signal(IDX_BITS)   # of the newest element written
        event_idx = Signal(IDX_BITS)    # of the trigger event
        full = Signal()
        fills_ring = Signal()           # the next element takes the last free position. Set by the element before,
                                        # which finds length = ring elements - 2: all ones but bit 0
        with m.If(control.start):
            m.d.sync += [extent.length.eq(0), extent.triggered.eq(0), full.eq(0), fills_ring.eq(0)]
        with m.If(take):
            m.d.sync += fills_ring.eq((extent.length[:POS_BITS] ^ 1 | ~elem_mask).all())
            m.d.sync += [extent.fmt.eq(elem.fmt), newest_idx.eq(elem.idx), first_open.eq(elem.idx + 1 - short_post)]
            with m.If(waiting):
                m.d.sync += extent.start.eq(position)
            with m.If(full):                                            # the oldest element was overwritten
                m.d.sync += extent.start.eq(after)
            with m.Else():
                m.d.sync += [extent.length.eq(extent.length + 1), full.eq(fills_ring)]
            with m.If(state == State.POST):                             # at the latest the first element after the event
                m.d.sync += extent.triggered.eq(1)
            with m.Else():
                m.d.sync += extent.ref.eq(after)
        with m.If(event):
            m.d.sync += [
                extent.ref.eq(trig.idx & position_mask(extent.fmt)),
                extent.triggered.eq(trig_before(extent.ref)),
                extent.lane.eq(trig.lane),
                event_idx.eq(trig.idx),
            ]

        # ---- state -----------------------------------------------------------------------------------------------------
        # The conditions stand in the order of their priority; `drop` wins over all. They are `take`, `fmt_change` and `event`
        # without the terms that their place in the table already gives, which keeps the enable of `state` short.
        after_stop = Mux(deep, State.ENDED, State.IDLE)                 # a deep record ends with what it has
        with m.Switch(state):
            with m.Case(State.IDLE):
                with m.If(control.start):
                    m.d.sync += state.eq(State.WAIT)
            with m.Case(State.WAIT):
                with m.If(halt):
                    with m.If(~mode.roll):
                        m.d.sync += state.eq(State.IDLE)
                with m.Elif(valid & settled):
                    m.d.sync += state.eq(State.FILL)
            with m.Case(State.FILL):
                with m.If(halt):
                    with m.If(~mode.roll):                              # a roll record freezes
                        m.d.sync += state.eq(after_stop)
                with m.Elif(other_fmt):
                    m.d.sync += state.eq(State.IDLE)
                with m.Elif(valid & ~mode.roll & (last_missing | fills_ring)):
                    m.d.sync += state.eq(State.ARMED)
            with m.Case(State.ARMED):
                with m.If(halt):
                    m.d.sync += state.eq(after_stop)
                with m.Elif(other_fmt):
                    m.d.sync += state.eq(State.IDLE)
                with m.Elif(trig.event):
                    m.d.sync += state.eq(Mux(trig_before(first_open), State.ENDED, State.POST))
            with m.Case(State.POST):
                with m.If(halt):
                    m.d.sync += state.eq(after_stop)
                with m.Elif(other_fmt):
                    m.d.sync += state.eq(State.IDLE)
                with m.Elif(valid & last_next):
                    m.d.sync += state.eq(State.ENDED)
            with m.Case(State.ENDED):
                with m.If(control.finish):
                    m.d.sync += state.eq(State.IDLE)
        with m.If(control.drop):
            m.d.sync += state.eq(State.IDLE)

        # ---- outputs ---------------------------------------------------------------------------------------------------
        m.d.sync += progress.event.eq(event)
        m.d.comb += [
            trig.arm.eq(state == State.ARMED),
            progress.busy.eq(state != State.IDLE),
            progress.live.eq(live),
            progress.ended.eq(state == State.ENDED),
            progress.extent.eq(extent),
            progress.extent.lane.eq(extent.lane & extent.triggered),
            self.trace.last.eq(newest_idx),
            self.trace.trig.eq(event_idx),
        ]
        return m
