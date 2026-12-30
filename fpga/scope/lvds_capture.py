# Capture part of the LVDS boards (docs/developer/50-lvds-board.md, sections 2, 3 and 5): the 16
# lanes behind their pad registers, 4 or 8 bits per clock of `lane_word`, become one sample per core
# clock and channel (AdcIn). Besides: the lane check, the snapshot of 8 words, the link status.
# Pads, PLL0 and the clock buffers are outside. `lane_word` comes from the ADC and may stop at any
# time or never run; what the core side does then stands at LvdsCapture. 8 samples a word
# (docs/developer/51-lvds-board-2202.md, Capture part): two pad words of `lane_pad` make one word.
from amaranth.hdl import Cat, ClockDomain, ClockSignal, Const, Module, Mux, Signal, signed
from amaranth.lib import wiring
from amaranth.lib.wiring import In, Out

from common.cdc import COUNT_CLOCKS, cross_count, cross_flag
from common.clocks import LOCK_STABLE
from common.eg4 import lut_ram, read_port, write_port
from .iface import AdcIn

LANES = 16              # lanes 0 to 7 = bits 0 to 7 of group A, lanes 8 to 15 = those of group B
SAMPLES = 4             # samples per lane and pad word, bit 0 first in time
WORD = LANES * SAMPLES  # a pad word: lane n in bits 4n+3:4n, as the rows lane_snap_0 to 3 show it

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

RATE_WINDOW_BITS = 15   # link_rate counts over 2**RATE_WINDOW_BITS core clocks
RATE_BITS = 16          # its width: up to twice the rate of the core clock
RATE_MAX = 2**RATE_BITS - 1
# A store count of COUNT_BITS shows up to 2**COUNT_BITS - 1 words per core clock; more is no clock
# that the global nets carry
SUM_BITS = RATE_WINDOW_BITS + COUNT_BITS

SNAP_BITS = 3           # the snapshot has 2**SNAP_BITS words

# ---- 8 samples a word: the two clocks drift, and the read position follows in steps of one sample.
# `fine` = SAMPLES_PAIRED * lead - place of the sample in its word: how far the writer is ahead, in
# samples. It moves by a whole word when an edge of one clock passes an edge of the other, and jumps
# to and fro by one word while the two are close. No step while FINE_LOW <= fine <= FINE_HIGH
SAMPLES_PAIRED = 2 * SAMPLES
PLACE_BITS = 3                    # place of the sample in a word of SAMPLES_PAIRED
STEP_WAIT_BITS = 8                # one step in 2**STEP_WAIT_BITS core clocks: follows 1 / (256 * 8) = 488 ppm
FINE_LOW, FINE_HIGH = 4, 13
PLACE_START = 7                   # fine = 9 at LEAD_START
FINE_MIN, FINE_MAX = 1 - SAMPLES_PAIRED, SAMPLES_PAIRED * (2**LEAD_BITS - 1)   # of the accepted leads
assert SAMPLES_PAIRED == 2**PLACE_BITS
# the band holds a value and the one a word further, so a count seen to and fro gives no step
assert FINE_HIGH - FINE_LOW > SAMPLES_PAIRED
# a word passes: `fine` leaves the band by one word and is still an accepted lead
assert FINE_MIN <= FINE_LOW - SAMPLES_PAIRED and FINE_HIGH + SAMPLES_PAIRED <= FINE_MAX
assert FINE_LOW <= SAMPLES_PAIRED * LEAD_START - PLACE_START <= FINE_HIGH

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
    """rate: the words of `lane_word` in 2**RATE_WINDOW_BITS core clocks, limited to RATE_MAX; a new value
    at the end of each window. 0 = no word, as before the first window has ended. new_words: those of
    one clock"""
    window = Signal(RATE_WINDOW_BITS, name="rate_window")
    window_end = Signal(name="rate_window_end")
    step = Signal(COUNT_BITS, name="rate_step")
    total = Signal(SUM_BITS, name="rate_total")
    m.d.sync += [
        window.eq(window + 1), window_end.eq(window == 2**RATE_WINDOW_BITS - 1),
        step.eq(new_words),
        total.eq(Mux(window_end, 0, total) + step),
    ]
    with m.If(window_end):
        m.d.sync += rate.eq(Mux(total[RATE_BITS:].any(), RATE_MAX, total))


def snapshot(m, link_up, take, word, shown, half, rows):
    """`take` (one clock) keeps the next 2**SNAP_BITS words of `word`, one per core clock without a gap, in LUT
    RAM of the core clock. rows: word `shown` of them, two clocks after `shown` changes; 0 while the
    words are taken, before the first `take` and from the moment the link is down. half: None, or
    the pad word of the two in `word` that the rows show, 0 = the earlier one"""
    memory = m.submodules.snap = lut_ram(len(word), 2**SNAP_BITS)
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
    read_rows = read.data if half is None else read.data.word_select(half, WORD)
    m.d.sync += rows.eq(Mux(kept, read_rows, 0))


def drifting_read(m, restart, written, lead):
    """The read position of a word of SAMPLES_PAIRED samples: the read count with the place of the
    sample in the word as its lowest digit. It goes on by one word per core clock, and by one sample
    more or less when `fine` is outside its band, at most once in 2**STEP_WAIT_BITS clocks. Over the
    end of a word the count then skips a word or reads one again. Returns the read count and the place.

    A step takes two clocks, the band and then the position, so `fine` is one clock old in it. The
    step before is far longer ago and thus counted. Only a restart in the clock between can be
    followed by a step for the lead it has ended: one sample, which stays inside the band"""
    position = Signal(COUNT_BITS + PLACE_BITS, name="read_position")
    place = position[:PLACE_BITS]
    fine = Signal(signed(PLACE_BITS + LEAD_BITS + 1), name="fine")
    step_wait = Signal(STEP_WAIT_BITS, name="step_wait")
    step_now = Signal(name="step_now")
    above, below = Signal(name="fine_above"), Signal(name="fine_below")     # the band
    ahead, behind = Signal(name="step_ahead"), Signal(name="step_behind")
    m.d.comb += [
        fine.eq(Cat(Const(0, PLACE_BITS), lead[:LEAD_BITS]) - place),
        ahead.eq(step_now & above), behind.eq(step_now & below),
    ]
    # the lead is LEAD_START in the clock after the start
    start = Cat(Const(PLACE_START, PLACE_BITS), (written + (1 - LEAD_START))[:COUNT_BITS])
    m.d.sync += [
        above.eq(fine > FINE_HIGH), below.eq(fine < FINE_LOW),
        step_wait.eq(step_wait + 1), step_now.eq(step_wait == 2**STEP_WAIT_BITS - 1),
        position.eq(Mux(restart, start, position + Mux(ahead, SAMPLES_PAIRED + 1,
                                                       Mux(behind, SAMPLES_PAIRED - 1, SAMPLES_PAIRED)))),
    ]
    return position[PLACE_BITS:], place


class LvdsCapture(wiring.Component):
    """What crosses between `lane_word` and the core, and by which rule (the one place):

    - The words go through an 8-word store without a synchroniser. A word is read only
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
    stay until link_reset or cmd_lane_clear.

    samples = SAMPLES_PAIRED: the pad registers are on `lane_pad`, a clock of PLL0 at twice the rate
    of `lane_word` whose every second rising edge is one of `lane_word`. Two pad words go to one
    register of `lane_word`, the earlier one in the low half, with no store between (pair_words).
    The clock of the ADC is not that of the core, so the read position drifts (drifting_read) and
    `slip` tells only a drift that the steps do not follow. `solo` chooses the group alone: `a` and
    `b` are the same sample."""
    def __init__(self, samples=SAMPLES):
        if samples not in (SAMPLES, SAMPLES_PAIRED):
            raise ValueError("samples per word: %d or %d" % (SAMPLES, SAMPLES_PAIRED))
        self.paired = samples == SAMPLES_PAIRED
        super().__init__({
            # the pad registers, lane n in bits 4n+3:4n, bit 4n first in time; domain lane_word, of
            # paired words lane_pad
            "lanes": In(WORD),
            # no clock: lock output of PLL0
            "pll0_lock": In(1),
            # domain core: the rows of the window 0xE0
            "link_reset": In(1),                  # 0xE0 [0], power-up 1
            # 0xE2 [2:0]; paired words [3:0]: [2] the groups swapped, [3] the pad word of lane_snap,
            # [1:0] no function
            "lane_pick": In(4 if self.paired else 3),
            "solo": In(2),                        # GenPins.adc_mux: 0b01 = only CH1 on, 0b10 = only CH2
            "snap_word": In(SNAP_BITS),           # 0xE2 [6:4]
            "cmd_lane_clear": In(1),              # 0xE3, one clock
            "cmd_lane_snap": In(1),               # 0xE8, one clock
            "link_status": Out(3),                # 0xE1 [2:0]: locked now, lock lost, slip
            # 0xE9 to 0xEC, word snap_word; paired words: its pad word lane_pick [3], 0 = the earlier
            "lane_snap": Out(16).array(WORD // 16),
            "lane_align_a": Out(9),               # 0xED
            "lane_align_b": Out(9),               # 0xEE
            "link_rate": Out(RATE_BITS),          # 0xEF, whatever lock and link_reset are
            "adc": Out(AdcIn),
        })

    def elaborate(self, platform):
        m = Module()
        link_up = Signal()

        # ---- lane_word: the word register, the write side of the store
        arriving = self.pair_words(m) if self.paired else self.lanes
        word = Signal(len(arriving))
        write_count = Signal(COUNT_BITS)
        write_next = Signal(COUNT_BITS)
        m.d.comb += write_next.eq(write_count + 1)
        m.d.lane_word += [word.eq(arriving), write_count.eq(write_next)]
        m.submodules.store = store = lut_ram(len(word), 2**STORE_BITS)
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
        lead = Signal(COUNT_BITS)
        lead_bad = Signal()
        if self.paired:
            read_count, place = drifting_read(m, ~link_up | lead_bad, written, lead)
        else:
            read_count = Signal(COUNT_BITS)
            m.d.sync += read_count.eq(Mux(~link_up | lead_bad, written - (LEAD_START - 1), read_count + 1))
        m.d.comb += [lead.eq(written - read_count), lead_bad.eq(lead[LEAD_BITS:].any())]
        read = read_port(store, "store_read", domain="comb")
        m.d.comb += read.addr.eq(read_count[:STORE_BITS])
        word_core = Signal(len(word))
        m.d.sync += word_core.eq(read.data)

        with m.If(self.link_reset | self.cmd_lane_clear):
            m.d.sync += [lock_lost.eq(0), slip.eq(0)]
        with m.Else():
            m.d.sync += [
                lock_lost.eq(lock_lost | (settled & ~locked)),
                slip.eq(slip | (link_up & lead_bad)),
            ]
        m.d.comb += self.link_status.eq(Cat(locked, lock_lost, slip))

        if self.paired:
            self.pick_place(m, link_up, word_core, place)
        else:
            self.pick_fixed(m, link_up, word_core)
        snapshot(m, link_up, self.cmd_lane_snap, word_core, self.snap_word,
                 self.lane_pick[3] if self.paired else None, Cat(self.lane_snap))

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
            lanes = [self.lane_samples(word, 8 * group + k) for k in range(LANES // 2)]
            found_core = Signal(9, name=f"check_{name}_core")
            cross_flag(m, lane_check(m, name, lanes, clear_request_far != clear_answer), found_core, "sync",
                       name=f"check_{name}_sync")
            m.d.sync += row.eq(Mux(link_up & ~clearing & ~clearing_before, found_core, 0))
        return m

    def pair_words(self, m):
        """Two pad words of `lane_pad` as one value for a register of `lane_word`, the earlier one
        in the low half. The rising edges of the two clocks that belong together are apart by a
        phase of PLL0 (fpga/common/clock_table.py, edge_window) and which one is late is not known,
        so nothing crosses at such an edge:

        - `word_turn` changes at every edge of `lane_word` and is taken at the falling edges of
          `lane_pad`, a quarter of a word before and after: half a clock of `lane_pad` less that phase on each side.
        - The falling edge that finds it changed is the first one of a word. From it `load_pair`
          is 1 in the clock of `lane_pad` that ends at the rising edge between two edges of
          `lane_word`, and `pair` changes only there: a clock of `lane_pad` less that phase on each side.

        The edge is found again in every word, with no state that could keep a wrong one: a clock
        that starts, stops or comes back in the other order is followed after two clocks of
        `lane_pad`. Without `lane_word` nothing is loaded. The one path of half a clock inside
        `lane_pad` goes from `near_common` to `load_pair`, register to register."""
        m.domains += ClockDomain("lane_pad_fall", clk_edge="neg", reset_less=True)
        m.d.comb += ClockSignal("lane_pad_fall").eq(ClockSignal("lane_pad"))
        word_turn = Signal()
        turn_seen, turn_before = Signal(name="turn_seen"), Signal(name="turn_before")
        near_common = Signal()           # 1 from the falling edge before a common rising edge
        load_pair = Signal()
        pad_before = Signal(WORD)
        pair = Signal(2 * WORD)
        m.d.lane_word += word_turn.eq(~word_turn)
        m.d.lane_pad_fall += [turn_seen.eq(word_turn), turn_before.eq(turn_seen),
                              near_common.eq(turn_seen ^ turn_before)]
        m.d.lane_pad += [load_pair.eq(near_common), pad_before.eq(self.lanes)]
        with m.If(load_pair):
            m.d.lane_pad += pair.eq(Cat(pad_before, self.lanes))
        return pair

    def lane_samples(self, word, lane):
        """the samples of one lane in a word, in the order of time"""
        if not self.paired:
            return word.word_select(lane, SAMPLES)
        return Cat(word.word_select(LANES * pad_word + lane, SAMPLES) for pad_word in range(2))

    def one_channel(self):
        """(only CH1 on, only CH2 on)"""
        return self.solo == 0b01, self.solo == 0b10

    def pick_place(self, m, link_up, word_core, place):
        """The samples for AdcIn from paired words: the sample at `place` (of the clock before
        word_core) of each group. CH1 is group A, with lane_pick bit 2 set group B; CH2 is the other
        one. One channel on: `a` and `b` are both the sample of its own group"""
        solo_ch1, solo_ch2 = self.one_channel()
        swap = self.lane_pick[2]
        place_core = Signal(PLACE_BITS)
        picked = Signal(LANES)
        a_group, b_group = Signal(name="a_group"), Signal(name="b_group")     # 1 = group B
        m.d.sync += [
            place_core.eq(place),
            picked.eq(Cat(self.lane_samples(word_core, n).bit_select(place_core, 1) for n in range(LANES))),
            a_group.eq(swap ^ solo_ch2), b_group.eq(~(swap ^ solo_ch1)),
            self.adc.a.eq(Mux(link_up, picked.word_select(a_group, LANES // 2), 0)),
            self.adc.b.eq(Mux(link_up, picked.word_select(b_group, LANES // 2), 0)),
        ]

    def pick_fixed(self, m, link_up, word_core):
        """The samples for AdcIn from words of SAMPLES. CH1 is group A, with lane_pick bit 2 set group B;
        CH2 is the other one. Both channels on: sample lane_pick[1:0] of each group, `a` = CH1. One
        channel on: the board has no analog switch that puts it on both groups, so `a` and `b` are the
        samples s and s + 2 of its own group, s = lane_pick bit 0. They are 4 ns apart and `a` is the first"""
        solo_ch1, solo_ch2 = self.one_channel()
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
