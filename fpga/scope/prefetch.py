# Prefetch of the host read-out: from a window position in a taken record to a FIFO of 1024 words
# of 16 bits (docs/developer/47-record-contract.md, prefetch). Every store word is fetched once: both
# channels of an element travel together through the zip stage into the same FIFO word. WordFetch
# (reader.py) -> WindowSamples -> HeadFifo. `run` = 0 empties everything and stands at `first`;
# nothing asked for before that gets into the FIFO after it. There is no hold line between the
# stages: a word is asked for only if the FIFO has room for all that is under way. Clock domain:
# core. Verification: fpga/scope/verify/prefetch/.
from amaranth.hdl import *
from amaranth.lib import data, wiring
from amaranth.lib.wiring import In, Out, connect, flipped

from .iface import FMT_PEAK, FMT_SINGLE, RING_BITS, SEG_LOG2_MAX, STORE_ADDR_BITS, STORE_READ_LAT, FifoRead, StoreRead
from common.eg4 import block_ram, read_port, write_port
from .noreset import holds, read_under
from .reader import WORD_BITS, WordFetch

FIFO_DEPTH = 1024
# `space` falls when the FIFO has room for this many words only
FIFO_MARGIN = 8
# What can still come then: a store word gives at most 2 FIFO words, and it is under way from its
# accept until `level` counts the last of them. That is STORE_READ_LAT clocks to `word_valid` and at
# most 8 more: unpacked (1), three more samples (3), a register per sample (1), maximum and minimum
# (1), FIFO word (1), level (1). The accept in the clock in which `level` reaches the limit is still
# allowed, because `space` is one clock old. Two accepts are STORE_READ_LAT + 1 clocks apart
WORDS_UNDER_WAY = -(-(STORE_READ_LAT + 8) // (STORE_READ_LAT + 1))      # rounded up
assert FIFO_MARGIN >= 2 * WORDS_UNDER_WAY


class WindowSamples(wiring.Component):
    """store words -> FIFO words. DUAL and PEAK: one sample of both channels per clock, FIFO word =
    (CH1, CH2). SINGLE: one sample per clock, FIFO word = two samples in a row. Zip: each group of
    zip_m1 + 1 samples gives its maximum, then its minimum; in SINGLE both in one FIFO word"""

    def __init__(self):
        super().__init__({
            "run": In(1),                           # 0: forget everything
            "fmt": In(2), "zip_m1": In(16),         # stable from 2 clocks before `run` rises
            # samples of the first word that lie before the window
            "skip": In(2),
            "word_valid": In(1), "word": In(data.ArrayLayout(8, 4)),
            "o_valid": Out(1), "o_data": Out(16),
        })

    def elaborate(self, platform):
        m = Module()
        single, zip_on = Signal(name="single"), Signal(name="zip_on")
        m.d.sync += [single.eq(self.fmt == FMT_SINGLE), zip_on.eq(self.zip_m1 != 0)]

        # ---- unpack: the sample at the bottom goes out, the rest moves down. The next word comes
        #      at least STORE_READ_LAT + 1
        # clocks after this one, a word has at most 4 samples
        assert STORE_READ_LAT + 1 >= 4
        b = self.word
        rest = Signal(32, reset_less=True)
        holds(rest)
        # samples in `rest`; of these the first `skip_left` are dropped
        left, skip_left = Signal(3, name="left"), Signal(2, name="skip_left")
        sample_valid = Signal()
        m.d.comb += sample_valid.eq((left != 0) & (skip_left == 0))
        with m.If(~self.run):
            m.d.sync += [left.eq(0), skip_left.eq(self.skip)]
        with m.Elif(self.word_valid):
            m.d.sync += [
                left.eq(Mux(single, 4, 2)),
                # pairs (CH1, CH2), minimum first
                rest.eq(Mux(self.fmt == FMT_PEAK, Cat(b[0], b[2], b[1], b[3]), b)),
            ]
        with m.Elif(left != 0):
            m.d.sync += [left.eq(left - 1), rest.eq(Mux(single, rest[8:], rest[16:]))]
            with m.If(skip_left != 0):
                m.d.sync += skip_left.eq(skip_left - 1)

        # ---- one sample per lane, with its place in the group
        valid, first, last = Signal(name="valid"), Signal(name="first"), Signal(name="last")
        lane = [Signal(signed(8), name=f"lane{c}", reset_less=True) for c in range(2)]
        read_under(valid, *lane)
        group_left = Signal(16)                     # samples of the group after this one
        # the next sample is the first / last one (zip on)
        group_start, group_end = Signal(init=1, name="group_start"), Signal(name="group_end")
        m.d.sync += [valid.eq(sample_valid & self.run), first.eq(group_start), last.eq(group_end)]
        m.d.sync += [lane[c].eq(rest[8 * c:8 * c + 8]) for c in range(2)]
        with m.If(~self.run):
            m.d.sync += [group_left.eq(self.zip_m1), group_start.eq(1), group_end.eq(0)]
        with m.Elif(sample_valid):
            with m.If(group_end):
                m.d.sync += [group_left.eq(self.zip_m1), group_start.eq(1), group_end.eq(0)]
            with m.Else():
                m.d.sync += [group_left.eq(group_left - 1), group_start.eq(0), group_end.eq(group_left == 1)]

        # ---- maximum and minimum of the group
        top, bottom = ([Signal(signed(8), name=f"{n}{c}", reset_less=True) for c in range(2)] for n in ("top", "bottom"))
        holds(*top, *bottom)
        with m.If(valid):
            for c in range(2):
                m.d.sync += [top[c].eq(Mux(first | (top[c] < lane[c]), lane[c], top[c])),
                             bottom[c].eq(Mux(first | (lane[c] < bottom[c]), lane[c], bottom[c]))]
        # the clock after the last sample: top and bottom are final. `bottom` is copied, the next
        # group may begin at once
        group_done, bottom_due = Signal(name="group_done"), Signal(name="bottom_due")
        bottom_kept = Signal(16, reset_less=True)
        holds(bottom_kept)

        # ---- FIFO words
        # SINGLE without zip: the first sample of the pair is kept
        half = Signal()
        kept = Signal(8, reset_less=True)
        holds(kept)
        m.d.sync += [self.o_valid.eq(0), group_done.eq(self.run & zip_on & valid & last), bottom_due.eq(0)]
        with m.If(~self.run):
            m.d.sync += half.eq(0)
        with m.Elif(zip_on):
            with m.If(group_done):
                m.d.sync += [self.o_valid.eq(1), self.o_data.eq(Cat(top[0], Mux(single, bottom[0], top[1]))),
                             bottom_kept.eq(Cat(*bottom)), bottom_due.eq(~single)]
            with m.Elif(bottom_due):
                m.d.sync += [self.o_valid.eq(1), self.o_data.eq(bottom_kept)]
        with m.Elif(valid):
            m.d.sync += [kept.eq(lane[0]), half.eq(single & ~half), self.o_valid.eq(~single | half),
                         self.o_data.eq(Mux(single, Cat(kept, lane[0]), Cat(*lane)))]
        return m


class HeadFifo(wiring.Component):
    """FIFO in one block RAM whose oldest word already stands at the output: a pop shows the next
    word in the next clock. Written by hand because the buffered FIFO of the Amaranth library has
    no input that empties it, which `run` = 0 has to do in one clock, and because it compares the
    count of its words in the clock of the pop: `nonempty` and `one` are registers here"""

    def __init__(self):
        super().__init__({
            "run": In(1),                           # 0: empty
            # a write into a full FIFO is not caught: the user keeps FIFO_MARGIN
            "w_valid": In(1), "w_data": In(16),
            "level": Out(range(FIFO_DEPTH + 1)),
            "fifo": Out(FifoRead),
        })

    def elaborate(self, platform):
        m = Module()
        m.submodules.mem = mem = block_ram(16, FIFO_DEPTH)
        wr, rd = write_port(mem, "fifo_write"), read_port(mem, "fifo_read")
        tail, head = Signal(range(FIFO_DEPTH), name="tail"), Signal(range(FIFO_DEPTH), name="head")
        head_plus1 = Signal(range(FIFO_DEPTH), init=1)
        level = Signal(range(FIFO_DEPTH + 1))
        # comparisons with `level` as registers, nonempty == (level != 0) and one == (level == 1):
        # behind the count the loop pop -> level -> valid -> pop would be too slow at 125 MHz
        nonempty, one = Signal(name="nonempty"), Signal(name="one")
        popped = self.fifo.pop & self.fifo.valid
        write = self.w_valid & self.run
        next_head = Mux(popped, head_plus1, head)
        # the RAM output shows mem[head] one clock after the address. `fresh`: it was read in the
        # clock of its write, so the word is undefined (eg4.block_ram) and is not given out; the
        # next clock reads it again. head and tail differ by `level`, so no address compare
        shown, fresh = Signal(name="shown"), Signal(name="fresh")
        m.d.sync += [shown.eq(nonempty), fresh.eq(write & Mux(popped, one, ~nonempty))]
        m.d.comb += [
            wr.addr.eq(tail), wr.data.eq(self.w_data), wr.en.eq(write), rd.addr.eq(next_head),
            self.level.eq(level), self.fifo.data.eq(rd.data), self.fifo.valid.eq(shown & nonempty & ~fresh & self.run),
        ]
        with m.If(~self.run):
            m.d.sync += [tail.eq(0), head.eq(0), head_plus1.eq(1), level.eq(0), nonempty.eq(0), one.eq(0), shown.eq(0)]
        with m.Else():
            m.d.sync += [tail.eq(tail + write), head.eq(next_head),
                         level.eq(level + Mux(write == popped, 0, Mux(write, 1, -1)))]
            with m.If(popped):
                m.d.sync += head_plus1.eq(head_plus1 + 1)
            with m.If(write & ~popped):
                m.d.sync += [nonempty.eq(1), one.eq(~nonempty)]
            with m.Elif(popped & ~write):
                m.d.sync += [nonempty.eq(~one), one.eq(level == 2)]
        return m


class Prefetch(wiring.Component):
    def __init__(self):
        super().__init__({
            # 0: FIFO empty, stands at `first`. Low for at least one clock
            "run": In(1),
            # the record and the window, stable from 2 clocks before `run` rises until it falls;
            # `first` from 1 clock before
            "n": In(range(SEG_LOG2_MAX + 1)), "ring": In(RING_BITS), "fmt": In(2),
            # first sample of the window in the ring, counted per channel; modulo the ring
            "first": In(STORE_ADDR_BITS),
            "zip_m1": In(16),                       # group size - 1; 0: samples as they are
            "level": Out(range(FIFO_DEPTH + 1)),    # words in the FIFO
            "fifo": Out(FifoRead), "rd": Out(StoreRead),
        })

    def elaborate(self, platform):
        m = Module()
        m.submodules.fetch = fetch = WordFetch()
        m.submodules.samples = samples = WindowSamples()
        m.submodules.store = store = HeadFifo()
        single = self.fmt == FMT_SINGLE             # 4 samples per word, else 2 per channel
        space = Signal()
        m.d.sync += space.eq(store.level < FIFO_DEPTH - FIFO_MARGIN)
        m.d.comb += [
            fetch.n.eq(self.n), fetch.ring.eq(self.ring), fetch.run.eq(self.run), fetch.space.eq(space),
            fetch.start_word.eq(Mux(single, self.first[2:], self.first[1:1 + WORD_BITS])),
            samples.run.eq(self.run), samples.fmt.eq(self.fmt), samples.zip_m1.eq(self.zip_m1),
            samples.skip.eq(Mux(single, self.first[:2], self.first[0])),
            samples.word_valid.eq(fetch.word_valid), samples.word.eq(fetch.word),
            store.run.eq(self.run), store.w_valid.eq(samples.o_valid), store.w_data.eq(samples.o_data),
            self.level.eq(store.level),
        ]
        connect(m, fetch.rd, flipped(self.rd))
        connect(m, store.fifo, flipped(self.fifo))
        return m
