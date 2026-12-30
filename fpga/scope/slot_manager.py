# Slot manager: decides which ring of the sample store is written next and which ring a reader gets
# (contract: docs/developer/47-record-contract.md: state, ports, take port). Clock domain: core. One
# operation at a time, two clocks each (CHOOSE, then APPLY; the table above class SlotManager).
# Verification: fpga/scope/verify/slot_manager/.
from amaranth.hdl import *
from amaranth.lib import wiring

from .iface import READERS, RING_BITS, RecordMode, SlotManagerPorts, TakeKind


class State:
    """the state of the manager (docs/developer/47-record-contract.md) and the operands that CHOOSE registers
    for APPLY"""

    def __init__(self):
        # The layout is `writer.mode`, the mode of the last START; before the first one no ring is
        # valid or owned, so its power-up value does not matter.
        #
        # ring 0, 1 holds a finished record. In a sequence ring k is finished if k < seg_count,
        # and the two bits together only say that there is one
        self.valid = Signal(2)
        # the ring that finished last; no valid ring: the one that is not written
        self.newest = Signal(RING_BITS, init=1)
        self.hold = Signal()                    # no START until the next restart
        self.sequence_running = Signal()        # the next START takes the next ring of the sequence
        # the finished deep record has been given to no reader
        self.unshown = Signal()
        # per reader: a record has finished that it has not been given
        self.fresh = Signal(len(READERS))
        self.owned = Signal(len(READERS))       # per reader: it owns a ring
        # per reader: ring number bit 0; a START asks for it with two rings only
        self.owned_slot = Signal(len(READERS))
        # per reader: it was given its ring as LIVE and that record has not finished. In a running
        # sequence this is the ring that the next START would take
        self.owns_flight = Signal(len(READERS))

        # the answer to a NEXT request in the clock before
        self.next_ready = Signal(len(READERS))  # per reader: there is a ring for it
        self.by_number = Signal()               # it is ring `sel`, not the newest one
        self.sel = Signal(RING_BITS)

        # the operands count only in the clock of their strobe, so they need no enable
        # FINISH: all readers waiting for a record; GRANT: the one
        self.op_readers = Signal(len(READERS))
        self.op_live = Signal()                 # GRANT of the record in flight
        # GRANT of the finished ring op_sel, not of the newest one
        self.op_by_number = Signal()
        self.op_sel = Signal(RING_BITS)
        self.op_start_ring = Signal(RING_BITS)  # START, with the three below
        self.op_mode = Signal(RecordMode)
        self.op_single = Signal()
        self.op_new_layout = Signal()


# Operations. One at a time, two clocks each. CHOOSE picks the first possible one of FINISH, GRANT
# to XY, GRANT to the host and START and registers its operands; APPLY writes the result. Every
# clock that is not an APPLY is a CHOOSE. Commands reach the state one clock later, through `drop`
# and `stop`. Only the strobes `start` and `finish` look at the inputs themselves, so that neither
# meets `drop`:
#
#   chosen    its strobe is not set, if in this clock          then
#   FINISH    restart, or run falls without a stop request     drop in the next clock, no record
#   GRANT     (never)                                          the reader keeps its ring over every
#                                                              command
#   START     restart, or run = 0, or a stop request           the next clock is a CHOOSE again
class SlotManager(wiring.Component):
    def __init__(self):
        super().__init__(SlotManagerPorts)

    def elaborate(self, platform):
        m = Module()
        writer, progress = self.writer, self.progress
        assert len(READERS) == 2, "the choice of the reader in CHOOSE is written for two"
        # in the order of their priority
        takes = [getattr(self, f"take_{name}") for name in READERS]
        want = Cat(take.want for take in takes)
        done = Cat(take.done for take in takes)
        st = State()

        # ---- CHOOSE: the operation ---------------------------------------------------------------
        will_finish = progress.busy & ~writer.mode.roll
        run_q = Signal()
        halted = st.hold | writer.stop      # a hold or a stop request: no START
        held = Signal()                     # no FINISH can come
        m.d.comb += held.eq((halted | ~run_q) & ~will_finish)

        # FINISH: the record has ended. In the clock of `drop`, `ended` and `busy` belong to the
        # dropped record
        can_finish = progress.ended & ~writer.drop

        # GRANT: a new request that can be answered now
        asks = Signal(len(takes))
        m.d.comb += asks.eq(want & ~st.owned)
        # A held sequence answers NEXT with the ring that the MCU selects. The answer is ready one
        # clock before CHOOSE uses it: the compare of the ring number and `held` are too long for
        # the clock of CHOOSE. Only a NEXT request waits for it, and only if it meets a change of
        # the state in the clock before; the host is told by a bus read, many clocks later. An
        # answer that a restart or a START takes back is cleared in their clock
        by_number = held & writer.mode.sequence
        next_ready = Cat(Mux(by_number, self.seg_sel < self.seg_count, st.valid.any() & (held | reader_fresh))
                         for reader_fresh in st.fresh)
        m.d.sync += [
            st.next_ready.eq(next_ready & ~(self.restart | writer.start).replicate(len(takes))),
            st.by_number.eq(by_number), st.sel.eq(self.seg_sel),
        ]
        answers, waits, picks_number, is_live = [], [], [], []
        for take, next_ok in zip(takes, st.next_ready):
            is_live.append(take.kind == TakeKind.LIVE)
            picks_number.append((take.kind == TakeKind.NEXT) & st.by_number)
            waits.append(take.kind != TakeKind.LIVE)
            answers.append(Mux(take.kind == TakeKind.LIVE, progress.live,
                               Mux(take.kind == TakeKind.NEWEST, st.valid.any(), next_ok)))
        can_grant = Signal(len(takes))
        m.d.comb += can_grant.eq(asks & Cat(answers))
        reader = Signal(range(len(takes)))          # the first one that can be answered
        m.d.comb += reader.eq(~can_grant[0])

        # START: the ring, and whether it is free. A new layout or sequence and the deep ring need
        # the whole store
        new_layout = Signal()
        m.d.comb += new_layout.eq(self.mode.sequence | writer.mode.sequence | (self.mode.n != writer.mode.n))
        slot_owned = Array([(st.owned & ~st.owned_slot).any(), (st.owned & st.owned_slot).any()])
        next_ring = Signal(RING_BITS)
        ring_free = Signal()
        with m.If(st.sequence_running):
            m.d.comb += [next_ring.eq(self.seg_count), ring_free.eq(~st.owns_flight.any())]
        with m.Elif(new_layout | (self.mode.n == 0)):
            deep_waits = (self.mode.n == 0) & ~self.mode.roll & st.unshown
            m.d.comb += [next_ring.eq(0), ring_free.eq(~st.owned.any() & ~deep_waits)]
        # two rings: the older one, or the newest while a reader has the older
        with m.Else():
            older_owned = slot_owned[~st.newest[0]]
            m.d.comb += [next_ring.eq(st.newest[0] ^ ~older_owned), ring_free.eq(~(older_owned & slot_owned[st.newest[0]]))]
        can_start = ~st.hold & ~progress.busy & ~writer.drop & ring_free

        # ---- CHOOSE -> APPLY: strobes and operands -----------------------------------------------
        run_ends = run_q & ~self.run & ~self.stop_req
        # APPLY of a GRANT, as writer.finish and writer.start for the others
        grant = Signal()
        apply = writer.finish | grant | writer.start
        m.d.sync += [writer.finish.eq(0), grant.eq(0), writer.start.eq(0)]
        with m.If(~apply):
            with m.If(can_finish):
                m.d.sync += writer.finish.eq(~(self.restart | run_ends))
            with m.Elif(can_grant.any()):
                m.d.sync += grant.eq(1)
            with m.Elif(can_start):
                m.d.sync += writer.start.eq(~(self.restart | ~self.run | self.stop_req))

        m.d.sync += [
            st.op_readers.eq(Mux(can_finish, asks & Cat(waits), Cat(reader == 0, reader == 1))),
            st.op_live.eq(~can_finish & Array(is_live)[reader]),
            st.op_by_number.eq(Array(picks_number)[reader]), st.op_sel.eq(st.sel), st.op_start_ring.eq(next_ring),
            st.op_mode.eq(self.mode), st.op_single.eq(self.single_sweep), st.op_new_layout.eq(new_layout),
        ]

        # APPLY comes before the commands: of two assignments in one clock the later one wins
        grant_ring = self.apply(m, st, takes, want, done, grant)

        # ---- commands: one clock later at the state, and stronger than an operation in the same
        #      clock ---------------
        m.d.sync += [run_q.eq(self.run), writer.stop.eq(self.stop_req), writer.drop.eq(self.restart | run_ends)]
        with m.If(self.restart):
            m.d.sync += [st.hold.eq(0), st.unshown.eq(0), st.fresh.eq(0)]
        with m.If(self.restart | run_ends):
            m.d.sync += st.sequence_running.eq(0)
        with m.Elif(self.stop_req & (st.sequence_running | (writer.start & st.op_mode.sequence))):
            m.d.sync += [st.sequence_running.eq(0), st.hold.eq(1)]

        # ---- status and table --------------------------------------------------------------------
        m.d.comb += [self.table.rd_ring.eq(grant_ring), self.done_any.eq(st.valid.any())]
        # status bit for the reader: one clock after the stop or hold it reports, as every command
        # takes effect one clock later
        m.d.sync += self.stopped.eq(halted & ~will_finish)
        return m

    def apply(self, m, st, takes, want, done, grant):
        """APPLY: hands the finished or running record to the readers and books the operation of
        CHOOSE; returns the ring of a GRANT"""
        writer, progress = self.writer, self.progress

        # ---- APPLY -------------------------------------------------------------------------------
        # take port: a reader that has lowered `want` meanwhile gets nothing. `want` down is the
        # release
        given = Signal(len(takes))
        m.d.comb += given.eq(st.op_readers & want & (writer.finish | (grant & (~st.op_live | progress.live))).replicate(len(takes)))
        m.d.sync += [done.eq(given), st.owned.eq(want & (st.owned | given))]
        with m.If(writer.finish):
            m.d.sync += st.owns_flight.eq(0)
        with m.Else():
            m.d.sync += st.owns_flight.eq(want & (st.owns_flight | (given & st.op_live.replicate(len(takes)))))
        # the record comes from the writer, not from the table
        in_flight = writer.finish | st.op_live
        # the finished ring of a GRANT. Only FINISH and START write `newest`, so it is still the
        # ring of the CHOOSE
        grant_ring = Signal(RING_BITS)
        m.d.comb += grant_ring.eq(Mux(st.op_by_number, st.op_sel, st.newest))

        record = Signal.like(takes[0].record)       # one register for all readers
        m.d.sync += [
            record.extent.eq(Mux(in_flight, progress.extent, self.table.rd_extent)),
            record.ring.eq(Mux(in_flight, writer.ring, grant_ring)),
            record.n.eq(writer.mode.n),             # all rings have the layout of the last START
        ]
        m.d.comb += [take.record.eq(record) for take in takes]
        for r in range(len(takes)):
            with m.If(given[r]):
                m.d.sync += st.owned_slot[r].eq(Mux(in_flight, writer.ring[0], grant_ring[0]))

        single_sweep = Signal()                     # of the record in flight
        m.d.sync += self.record_done.eq(writer.finish)
        with m.If(writer.finish):
            m.d.sync += [
                st.valid.bit_select(writer.ring[0], 1).eq(1), st.newest.eq(writer.ring),
                st.fresh.eq(~given), st.unshown.eq((writer.mode.n == 0) & ~given.any()),
            ]
            with m.If(writer.mode.sequence):
                rings_done = self.seg_count + 1
                m.d.sync += self.seg_count.eq(rings_done)
                with m.If(rings_done == (1 << writer.mode.n)):
                    m.d.sync += [st.sequence_running.eq(0), st.hold.eq(1)]
            with m.Elif(single_sweep):
                m.d.sync += st.hold.eq(1)

        # in a held sequence it may be an older ring: `fresh` is not looked at
        with m.If(grant & ~st.op_live & given.any()):
            # there before a restart clears it
            m.d.sync += [st.fresh.eq(st.fresh & ~given), st.unshown.eq(0)]

        with m.If(writer.start):
            m.d.sync += [writer.ring.eq(st.op_start_ring), st.unshown.eq(0)]
            with m.If(~st.sequence_running):
                m.d.sync += [
                    writer.mode.eq(st.op_mode), single_sweep.eq(st.op_single), st.sequence_running.eq(st.op_mode.sequence),
                    self.seg_count.eq(0), st.valid.bit_select(st.op_start_ring[0], 1).eq(0), st.newest.eq(~st.op_start_ring[0]),
                ]
                with m.If(st.op_new_layout):
                    m.d.sync += st.valid.eq(0)
                with m.If(st.op_new_layout | (st.op_start_ring[0] == st.newest[0])):
                    m.d.sync += st.fresh.eq(0)         # the record that was not read yet is gone
        return grant_ring
