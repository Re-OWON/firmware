# Capture part of the LVDS boards (docs/developer/50-lvds-board.md, sections 2, 3 and 5): the 16
# lanes behind their pad registers, 4 bits per clock of `lane_word`, become one sample per core
# clock and channel (AdcIn). Besides: the lane check, the snapshot of 8 words, the link status.
# Pads, PLL0 and the clock buffers are outside. `lane_word` comes from the ADC and may stop at any
# time or never run; what the core side does then stands at LvdsCapture.
from amaranth.hdl import Cat, Const, Module, Mux, Signal, signed
from amaranth.lib import wiring
from amaranth.lib.wiring import In, Out

from common.cdc import COUNT_CLOCKS, cross_count, cross_flag
from common.clocks import LOCK_STABLE
from common.eg4 import lut_ram, read_port, write_port
from .iface import AdcIn

LANES = 16              # lanes 0 to 7 = bits 0 to 7 of group A, lanes 8 to 15 = those of group B
SAMPLES = 4             # samples per lane and word, bit 0 first in time
WORD = LANES * SAMPLES  # lane n in bits 4n+3:4n, as the rows lane_snap_0 to lane_snap_3 show it

STORE_BITS = 3                    # 8 words
COUNT_BITS = STORE_BITS + 1       # the counts tell a full store from an empty one
# `lead` = write count as the core sees it - read count. The seen count is COUNT_CLOCKS - 1 = 2 to 3
# words behind the true one (4 when a flip-flop settles late), so the word at the read count is
# complete one clock before it is taken for lead >= -1 and is not yet written over for lead <= 4.
# Leads 0 to 3 are accepted: a drift is seen while the words are still good. LEAD_START has room
# for one step to each side, which is what an edge of one clock near an edge of the other gives
LEAD_START = 2                    # the writer is then 4 to 5 words ahead, half a store
LEAD_BITS = 2                     # accepted: 0 .. 2**LEAD_BITS - 1
assert COUNT_CLOCKS == 3 and 0 < LEAD_START < 2**LEAD_BITS - 1

RATE_BITS = 16          # link_rate counts over 2**RATE_BITS core clocks and is as wide, signed
# A store count of COUNT_BITS shows up to 2**COUNT_BITS - 1 words per core clock; more is no clock
# that the global nets carry
SUM_BITS = RATE_BITS + COUNT_BITS + 1
RATE_MIN, RATE_MAX = -2**(RATE_BITS - 1), 2**(RATE_BITS - 1) - 1

SNAP_BITS = 3           # the snapshot has 2**SNAP_BITS words

QUIET_BITS = 3          # `lane_word` counts as stopped after 2**QUIET_BITS core clocks without a word


def lane_check(m, group, lanes, clear):
    """The lane check of one group on `lane_word`. lanes: 8 lanes of SAMPLES bits. Returns 9 bits
    that go from 0 to 1 and stay until `clear`: [7:0] bit k = lane k XOR lane 0 changed between
    two samples (bit 0 is 0), [8] lane 0 changed"""
    last = Signal(len(lanes), name=f"last_{group}")            # the last sample of the word before
    m.d.lane_word += last.eq(Cat(lane[-1] for lane in lanes))
    # bit s: the lane changed on the way to sample s
    turns = [Cat(last[k], lane[:-1]) ^ lane for k, lane in enumerate(lanes)]
    now, found = Signal(len(lanes), name=f"check_{group}_now"), Signal(len(lanes), name=f"check_{group}_found")
    m.d.lane_word += [
        # 0 in the clear clock too: the word in front of the clear is not counted after it
        now.eq(Mux(clear, 0, Cat(*((turn ^ turns[0]).any() for turn in turns[1:]), turns[0].any()))),
        found.eq(Mux(clear, 0, found | now)),
    ]
    return Cat(Const(0, 1), found)


def rate_meter(m, new_words, rate):
    """rate: the words of `lane_word` in 2**RATE_BITS core clocks minus that number, limited to
    RATE_MIN .. RATE_MAX; a new value at the end of each window. Half the rate, a slower clock and none
    read RATE_MIN, as does the time before the first window has ended. new_words: those of one clock"""
    window = Signal(RATE_BITS, name="rate_window")
    window_end = Signal(name="rate_window_end")
    step = Signal(signed(COUNT_BITS + 1), name="rate_step", init=-1)
    total = Signal(signed(SUM_BITS), name="rate_total")
    fits = Signal(name="rate_fits")
    m.d.comb += fits.eq(total[RATE_BITS - 1:-1] == total[-1].replicate(SUM_BITS - RATE_BITS))
    m.d.sync += [
        window.eq(window + 1), window_end.eq(window == 2**RATE_BITS - 1),
        step.eq(new_words - 1),
        total.eq(Mux(window_end, 0, total) + step),
    ]
    with m.If(window_end):
        m.d.sync += rate.eq(Mux(fits, total, Mux(total[-1], RATE_MIN, RATE_MAX)))


def snapshot(m, link_up, take, word, shown, rows):
    """`take` (one clock) keeps the next 2**SNAP_BITS words of `word`, one per core clock without a gap, in LUT
    RAM of the core clock. rows: word `shown` of them, two clocks after `shown` changes; 0 while the
    words are taken, before the first `take` and from the moment the link is down"""
    memory = m.submodules.snap = lut_ram(WORD, 2**SNAP_BITS)
    place = Signal(SNAP_BITS, name="snap_place")
    taking = Signal(name="snap_taking")
    kept = Signal(name="snap_kept")
    with m.If(~link_up):
        m.d.sync += [taking.eq(0), kept.eq(0)]
    with m.Elif(take):
        m.d.sync += [taking.eq(1), kept.eq(0), place.eq(0)]
    with m.Elif(taking):
        last = place == 2**SNAP_BITS - 1
        m.d.sync += [place.eq(place + 1), taking.eq(~last), kept.eq(last)]
    write = write_port(memory, "snap_write")
    read = read_port(memory, "snap_read", domain="comb")
    m.d.comb += [write.addr.eq(place), write.data.eq(word), write.en.eq(taking), read.addr.eq(shown)]
    m.d.sync += rows.eq(Mux(kept, read.data, 0))


class LvdsCapture(wiring.Component):
    """What crosses between `lane_word` and the core, and by which rule (the one place):

    - The 64-bit words go through an 8-word store without a synchroniser. A word is read only
      while `lead` is in its range, so it is complete and at rest.
    - The write count goes to the core in Gray code (cross_count).
    - The found bits of the lane check go to the core with two flip-flops per bit. Between two
      clears each only goes from 0 to 1, so bits of different age are no wrong value.
    - A clear is a request and an answer, both levels that toggle. The core waits for the answer
      and shows 0 until then, so a clear asked for without a clock is done when the clock comes.
    - The lock of PLL0 has no clock: two flip-flops. It toggles while the loop settles, so it counts
      only after LOCK_STABLE core clocks in a row (`settled`).

    No flip-flop on `lane_word` has or needs a reset. The write count may start anywhere, because
    the core sets its read count from it, and the clear empties the lane check. It is therefore
    the same whether the clock starts before or after the release of link_reset.

    link_up = the lock is settled since link_reset fell, and words arrive. While it is 0, AdcIn and all
    lane rows are 0; only link_status and link_rate still speak. It comes back by itself when lock and clock do.
    lock_lost and slip report only what happens after the lock has settled: a start leaves them 0. They
    stay until link_reset or cmd_lane_clear."""
    def __init__(self):
        super().__init__({
            # domain lane_word: the pad registers, lane n in bits 4n+3:4n, bit 4n first in time
            "lanes": In(WORD),
            # no clock: lock output of PLL0
            "pll0_lock": In(1),
            # domain core: the rows of the window 0xE0
            "link_reset": In(1),                  # 0xE0 [0], power-up 1
            "lane_pick": In(3),                   # 0xE2 [2:0]
            "solo": In(2),                        # GenPins.adc_mux: 0b01 = only CH1 on, 0b10 = only CH2
            "snap_word": In(SNAP_BITS),           # 0xE2 [6:4]
            "cmd_lane_clear": In(1),              # 0xE3, one clock
            "cmd_lane_snap": In(1),               # 0xE8, one clock
            "link_status": Out(3),                # 0xE1 [2:0]: locked now, lock lost, slip
            "lane_snap": Out(16).array(WORD // 16),            # 0xE9 to 0xEC, word snap_word
            "lane_align_a": Out(9),               # 0xED
            "lane_align_b": Out(9),               # 0xEE
            "link_rate": Out(signed(RATE_BITS), init=RATE_MIN),    # 0xEF, whatever lock and link_reset are
            "adc": Out(AdcIn),
        })

    def elaborate(self, platform):
        m = Module()
        link_up = Signal()

        # ---- lane_word: the word register, the write side of the store
        word = Signal(WORD)
        write_count = Signal(COUNT_BITS)
        write_next = Signal(COUNT_BITS)
        m.d.comb += write_next.eq(write_count + 1)
        m.d.lane_word += [word.eq(self.lanes), write_count.eq(write_next)]
        m.submodules.store = store = lut_ram(WORD, 2**STORE_BITS)
        write = write_port(store, "store_write", domain="lane_word")
        m.d.comb += [write.addr.eq(write_count[:STORE_BITS]), write.data.eq(word), write.en.eq(1)]

        # ---- core: does the clock run, is the link up
        written = cross_count(m, "write_count", write_next, "lane_word", "sync")
        written_before = Signal(COUNT_BITS)
        new_words = Signal(COUNT_BITS)                         # a step of the count across its wrap too
        quiet = Signal(QUIET_BITS + 1, init=2**QUIET_BITS)     # top bit = stopped
        locked = Signal()
        lock_count = Signal(range(LOCK_STABLE + 1))            # core clocks in a row with lock
        settled = Signal()
        lock_lost = Signal()
        slip = Signal()
        cross_flag(m, self.pll0_lock, locked, "sync", name="lock_sync")
        m.d.sync += [
            written_before.eq(written),
            quiet.eq(Mux(written != written_before, 0, quiet + ~quiet[-1])),
            lock_count.eq(Mux(self.link_reset | ~locked, 0, lock_count + ~settled)),
            link_up.eq(settled & ~quiet[-1]),
        ]
        m.d.comb += settled.eq(lock_count[-1])                 # LOCK_STABLE is a power of two

        m.d.comb += new_words.eq(written - written_before)
        rate_meter(m, new_words, self.link_rate)

        # ---- core: the read side. While the link is down the read count follows the write count
        read_count = Signal(COUNT_BITS)
        lead = Signal(COUNT_BITS)
        lead_bad = Signal()
        m.d.comb += [lead.eq(written - read_count), lead_bad.eq(lead[LEAD_BITS:].any())]
        m.d.sync += read_count.eq(Mux(~link_up | lead_bad, written - (LEAD_START - 1), read_count + 1))
        read = read_port(store, "store_read", domain="comb")
        m.d.comb += read.addr.eq(read_count[:STORE_BITS])
        word_core = Signal(WORD)
        m.d.sync += word_core.eq(read.data)

        with m.If(self.link_reset | self.cmd_lane_clear):
            m.d.sync += [lock_lost.eq(0), slip.eq(0)]
        with m.Else():
            m.d.sync += [
                lock_lost.eq(lock_lost | (settled & ~locked)),
                slip.eq(slip | (link_up & lead_bad)),
            ]
        m.d.comb += self.link_status.eq(Cat(locked, lock_lost, slip))

        # ---- core: the samples for AdcIn. CH1 is group A, with lane_pick bit 2 set group B; CH2 is the
        # other one. Both channels on: sample lane_pick[1:0] of each group, `a` = CH1. One channel on:
        # the board has no analog switch that puts it on both groups, so `a` and `b` are the samples s
        # and s + 2 of its own group, s = lane_pick bit 0. They are 4 ns apart and `a` is the first
        solo_ch1, solo_ch2 = self.solo == 0b01, self.solo == 0b10
        upper, swap = self.lane_pick[1], self.lane_pick[2]
        first = Signal(LANES)              # sample 0 or 1 of the word
        third = Signal(LANES)              # sample 2 or 3
        choices = Cat(first[:LANES // 2], third[:LANES // 2], first[LANES // 2:], third[LANES // 2:])
        a_choice = Signal(2)               # bit 0 = third, bit 1 = group B
        b_choice = Signal(2)
        m.d.sync += [
            first.eq(Cat(word_core.word_select(n, SAMPLES)[:2].bit_select(self.lane_pick[0], 1) for n in range(LANES))),
            third.eq(Cat(word_core.word_select(n, SAMPLES)[2:].bit_select(self.lane_pick[0], 1) for n in range(LANES))),
            a_choice[0].eq(upper & ~(solo_ch1 | solo_ch2)), b_choice[0].eq(upper | solo_ch1 | solo_ch2),
            a_choice[1].eq(swap ^ solo_ch2), b_choice[1].eq(~(swap ^ solo_ch1)),
            self.adc.a.eq(Mux(link_up, choices.word_select(a_choice, LANES // 2), 0)),
            self.adc.b.eq(Mux(link_up, choices.word_select(b_choice, LANES // 2), 0)),
        ]

        snapshot(m, link_up, self.cmd_lane_snap, word_core, self.snap_word, Cat(self.lane_snap))

        # ---- the lane check and its clear
        clear_request = Signal()
        clear_request_far = Signal()
        clear_answer = Signal()
        clear_answer_near = Signal()
        clearing = Signal()
        clearing_before = Signal()
        cross_flag(m, clear_request, clear_request_far, "lane_word", name="clear_request_sync")
        cross_flag(m, clear_answer, clear_answer_near, "sync", name="clear_answer_sync")
        m.d.lane_word += clear_answer.eq(clear_request_far)
        m.d.comb += clearing.eq(clear_request != clear_answer_near)
        with m.If((self.cmd_lane_clear | ~link_up) & ~clearing):
            m.d.sync += clear_request.eq(~clear_request)
        # the found bits may arrive one clock after the answer that was sent with them
        m.d.sync += clearing_before.eq(clearing)
        for group, row in enumerate((self.lane_align_a, self.lane_align_b)):
            name = "ab"[group]
            lanes = [word.word_select(8 * group + k, SAMPLES) for k in range(LANES // 2)]
            found_core = Signal(9, name=f"check_{name}_core")
            cross_flag(m, lane_check(m, name, lanes, clear_request_far != clear_answer), found_core, "sync",
                       name=f"check_{name}_sync")
            m.d.sync += row.eq(Mux(link_up & ~clearing & ~clearing_before, found_core, 0))
        return m
