# Word fetch of a record reader (readout.py through prefetch.py, xy.py): reads the store words of one record in order, one
# word in flight, round the record's ring without an end. The reader owns the take port and the copy of the record.
# Clock domain: core. Verification: fpga/verify/prefetch/ and fpga/verify/xy/.
from amaranth.hdl import *
from amaranth.lib import data, wiring
from amaranth.lib.wiring import In, Out

from .iface import RING_BITS, SEG_LOG2_MAX, STORE_ADDR_BITS, StoreRead

WORD_BITS = STORE_ADDR_BITS - 2         # word position in a ring: the largest ring has 16384 words of 4 bytes


class WordFetch(wiring.Component):
    """While `run` is 0 the fetch stands at `start_word`; n and ring are stable from 2 clocks before `run` rises,
    start_word from 1 clock before.
    A word that was asked for before `run` fell is never shown, also if `run` was low for one clock only"""

    def __init__(self):
        super().__init__({
            "n": In(range(SEG_LOG2_MAX + 1)), "ring": In(RING_BITS),    # RecordDesc: ring base in bytes = ring * (65536 >> n)
            "start_word": In(WORD_BITS),
            "run": In(1),
            "space": In(1),                         # the reader can take one more word (may be one clock old)
            "word_valid": Out(1),                   # one clock per word; the reader must take it
            "word": Out(data.ArrayLayout(8, 4)),
            "rd": Out(StoreRead),
        })

    def elaborate(self, platform):
        m = Module()
        # ring geometry: registered, no shifter in front of the store address
        mask, base = Signal(WORD_BITS, name="mask"), Signal(WORD_BITS, name="base")
        with m.Switch(self.n):
            for n in range(SEG_LOG2_MAX + 1):
                with m.Case(n):
                    m.d.sync += [mask.eq((1 << (WORD_BITS - n)) - 1), base.eq(Cat(Const(0, WORD_BITS - n), self.ring[:n]))]

        position = Signal(WORD_BITS)
        pending = Signal()                          # a word is on its way: accepted, not returned
        stale = Signal()                            # ... and `run` has fallen since
        accept = self.rd.valid & self.rd.ready
        m.d.comb += [
            self.rd.valid.eq(self.run & self.space & ~pending),
            self.rd.addr.eq(Cat(Const(0, 2), (position & mask) | base)),
            self.word.eq(self.rd.rdata), self.word_valid.eq(self.rd.rvalid & self.run & ~stale),
        ]
        with m.If(~self.run):
            m.d.sync += position.eq(self.start_word)
        with m.Elif(accept):
            m.d.sync += position.eq(position + 1)
        with m.If(self.rd.rvalid):
            m.d.sync += [pending.eq(0), stale.eq(0)]
        with m.Else():
            m.d.sync += [pending.eq(pending | accept), stale.eq(stale | (pending & ~self.run))]
        return m
