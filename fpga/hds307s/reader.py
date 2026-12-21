# Record reader helpers (shared by the recorder's reader blocks: readout.py (host), xy.py (xy); the decoder reader is the
# third user, docs/31 SlotPort). TakenRecord = the take on the reader's SlotPort: its port defaults, the take FSM's two
# states (TAKE offers the take, WAITACK waits for the recorder's ack), the release, and the record it took: take -> ack
# (not none) -> info_due -> one clock later the recorder's registered answer (info, slot, seg_log2, seg_idx) is valid and
# the taken record's store geometry (iface.record_words) and position (start, length) load into registers here.
# WordFetch = the reader's record word fetch on its StoreRead port: per fetcher (channel pipeline) one word in flight at
# its own record word pointer, a round-robin grant between two fetchers. What stays in the reader block: when to take
# (its command / frame), what follows none (retry or idle) and an ack (its next state), when a fetcher wants a word, and
# the sample buffer behind the word (its format handling and timing differ per reader).
# No added stage: the registers, their load clocks and the fetch latency per word are the ones both readers had
# (CA-D09 / F1-07, READER-FETCH-SHARE).
from amaranth.hdl import *

from .iface import ELEM_BITS, SLOTS_MAX, STORE_ADDR_BITS, STORE_READ_LAT, record_words


class TakenRecord:
    """The take on `slot` (the reader's SlotPort) and the record it took, for a recorder of `slots` slots. Signals
    (named as in the emitted Verilog of every reader): info_due (the clock after a take's ack, not none: set there by
    take_cases(); 0 in every other clock), amask / abase (r_amask / r_abase: word address = (word pointer & amask) |
    abase), start (r_start, RecordInfo start_elem), length (r_len, elements). info = the slot's answer record (valid at
    info_due only). Call order in the reader's elaborate: TakenRecord() where its record registers are declared,
    defaults() before the take FSM (the info_due default 0 must come before the set in take_cases()), take_cases()
    inside the reader's m.Switch(state), load() at the reader's info_due point."""

    WB = STORE_ADDR_BITS - 2                # word pointer bits (record relative; a slot record wraps in its slot)

    def __init__(self, slot, slots=SLOTS_MAX):
        self.slot, self.slots, self.info = slot, slots, slot.info
        self.amask, self.abase = Signal(self.WB, name="r_amask"), Signal(self.WB, name="r_abase")
        self.start, self.length = Signal(ELEM_BITS, name="r_start"), Signal(ELEM_BITS + 1, name="r_len")
        self.info_due = Signal(name="info_due")

    def defaults(self, m, kind):
        """the take side of the SlotPort 0 unless the reader drives it (take: take_cases(), release: release(), mark:
        the reader's own pulse), kind = the reader's take kind (iface TAKE_*), and the info_due default 0 (a default
        after the set leaves an empty nested if in the emitted Verilog, iverilog rc 4)"""
        s = self.slot
        m.d.comb += [s.take.eq(0), s.release.eq(0), s.mark.eq(0), s.kind.eq(kind)]
        m.d.sync += self.info_due.eq(0)

    def due(self):
        """the statement of the take's ack clock (not none): the answer is valid in the next clock"""
        return self.info_due.eq(1)

    def take_cases(self, m, state, TAKE, WAITACK, *, none, taken, take_if=None, no_take=()):
        """the take FSM's two states as m.Case()s of the reader's m.Switch(state). TAKE: take = 1 for one clock ->
        WAITACK (with take_if: only while take_if is 1, else the reader's statements no_take). WAITACK: at the
        recorder's ack, none -> the reader's statements `none` (its retry or idle), else due() + the reader's statements
        `taken` (its next state; the record loads at info_due, one clock later). One clock from take to WAITACK, the ack
        latency is the recorder's (iface.SlotPort), as both readers had it."""
        s = self.slot
        with m.Case(TAKE):
            if take_if is None:
                m.d.comb += s.take.eq(1)
                m.d.sync += state.eq(WAITACK)
            else:
                with m.If(take_if):
                    m.d.comb += s.take.eq(1)
                    m.d.sync += state.eq(WAITACK)
                with m.Else():
                    m.d.sync += list(no_take)
        with m.Case(WAITACK):
            with m.If(s.ack):
                with m.If(s.none):
                    m.d.sync += list(none)
                with m.Else():
                    # the record's info arrives one clock after the ack (iface.SlotPort, recorder answer stage):
                    # loaded at info_due
                    m.d.sync += [self.due()] + list(taken)

    def release(self, m):
        """release the taken record (comb, this clock)"""
        m.d.comb += self.slot.release.eq(1)

    def load(self, m, extra=None):
        """at info_due: geometry + start / length registered from the answer, then the reader's own statements
        extra(info) (RecordInfo fields it keeps, e.g. fmt), built inside the same m.If (an eg4.carry there gets its
        own submodule = an unconditional sum, as written in the reader before)"""
        i, s = self.info, self.slot
        with m.If(self.info_due):
            amask, abase = record_words(s.slot, i.deep, s.seg_log2, s.seg_idx, self.slots)
            m.d.sync += [self.amask.eq(amask), self.abase.eq(abase), self.start.eq(i.start_elem),
                         self.length.eq(i.length)] + (list(extra(i)) if extra else [])

    def byte_addr(self, wptr):
        """StoreRead address of record word `wptr` (word aligned)"""
        return Cat(Const(0, 2), (wptr & self.amask) | self.abase)


class WordFetch:
    """The record word fetch of a reader on its StoreRead port `rd`, for `n` fetchers (1: xy; 2: the readout's
    channel pipelines). Per fetcher c: wptr[c] (record word pointer, address rec.byte_addr), pend[c] (its word
    requested, not returned yet: at most one in flight), req[c] = want & ~pend[c] (request(); want = the reader's
    'buffer drained and running'), got[c] (its word on rd.rdata this clock). n = 2: grant = the fetcher offered this
    clock (both requesting: the one not granted last, round robin), the answer routed by a tag pipeline of
    STORE_READ_LAT clocks; n = 1: the answer is the word in flight (rd.rvalid & pend). run(): at restart wptr = the
    start word and pend 0, else +1 word per accepted request. Latency per word = the store's (a request offered while
    drained, the answer STORE_READ_LAT clocks after the accept, the next request after the reader drained the word),
    as both readers had it. Emitted names: wptr / pend / got (n = 1), wptr<c> / pend<c> / req<c> / got<c>, grant,
    last_grant, tag<k> (n = 2)."""

    def __init__(self, m, rec, rd, n=1):
        assert n in (1, 2)
        sfx = [""] if n == 1 else [str(c) for c in range(n)]
        self.n, self.rd = n, rd
        self.req = [Signal(name=f"req{s}") for s in sfx]
        self.pend = [Signal(name=f"pend{s}") for s in sfx]
        self.wptr = [Signal(TakenRecord.WB, name=f"wptr{s}") for s in sfx]
        self.got = [Signal(name=f"got{s}") for s in sfx]
        if n == 1:
            m.d.comb += [rd.valid.eq(self.req[0]), rd.addr.eq(rec.byte_addr(self.wptr[0])),
                         self.got[0].eq(rd.rvalid & self.pend[0])]
            self.accept = [rd.valid & rd.ready]
            return
        grant, last_grant = Signal(name="grant"), Signal(name="last_grant")
        req, wptr = self.req, self.wptr
        m.d.comb += grant.eq(Mux(req[0] & req[1], ~last_grant, req[1]))
        m.d.comb += [rd.valid.eq(req[0] | req[1]), rd.addr.eq(rec.byte_addr(Mux(grant, wptr[1], wptr[0])))]
        accept = rd.valid & rd.ready
        tag = [Signal(name=f"tag{k}") for k in range(STORE_READ_LAT)]
        m.d.sync += tag[0].eq(grant)
        for k in range(1, STORE_READ_LAT):
            m.d.sync += tag[k].eq(tag[k - 1])
        with m.If(accept):
            m.d.sync += last_grant.eq(grant)
        self.accept = [accept & (grant == c) for c in range(n)]
        m.d.comb += [self.got[c].eq(rd.rvalid & (tag[STORE_READ_LAT - 1] == c)) for c in range(n)]

    def request(self, m, c, want):
        """fetcher c requests its next word while `want` and nothing is in flight"""
        m.d.comb += self.req[c].eq(want & ~self.pend[c])

    def run(self, m, restart, start_word):
        """restart: every fetcher at start_word, pend 0; else wptr + 1 at an accepted request, pend until its word
        arrives (got)"""
        with m.If(restart):
            m.d.sync += [x for c in range(self.n) for x in (self.wptr[c].eq(start_word), self.pend[c].eq(0))]
        with m.Else():
            for c in range(self.n):
                with m.If(self.accept[c]):
                    m.d.sync += [self.pend[c].eq(1), self.wptr[c].eq(self.wptr[c] + 1)]
                with m.If(self.got[c]):
                    m.d.sync += self.pend[c].eq(0)
