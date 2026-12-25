"""Stimulus and expected results of the three benches of the read-out (docs/47 sections 7 and 11), made by the readers of the
record model (record_model.HostReader, XyReader).

    python3 readers.py BLOCK DIR         BLOCK = prefetch, readout or xy

Files written to DIR:
image.hex       the store: 16384 words of 4 random bytes. The bench writes them through the write port of the store
bench.txt       one step per line, `row NAME` before the steps of a row. The steps are described in tb_BLOCK.v in the directory of the block
ports.vh        widths and places of the fields at the ports of the block, from its structures in fpga/hds307s/

A clock is prescribed only where the contract does it: `want`, `kind` and everything a command does. When a word or `ready`
comes is free (docs/47 section 8); of these the bench checks the order, the values and a generous limit.

The places in ports.vh and bench.txt come from the package of the design, so a field that moves there moves here too and these
three benches do not notice. Other benches hold the places as literal numbers: facade/rows.tsv (tb_rows.py) the register, word,
lsb and width of every setting, command and status field that the MCU uses, with the bit of `record_ready` in `events`;
slot_manager/tb_slot_manager.v (`race take`) the order ring, n, extent of RecordDesc. The places inside `extent` and inside
Commands, ReadoutSettings and XySettings are internal: the blocks on both sides take them from the same structure by name.

The last line printed is `RESULT checks=<n>`: the checks of the undamaged run, the number for checks.tsv.
"""
import os
import random
import sys

sys.path[:0] = [os.path.join(os.path.dirname(os.path.abspath(__file__)), *path) for path in ((), ("..", ".."))]
from amaranth.hdl import Shape
from amaranth.lib import data
from hds307s.iface import Commands, RecordDesc
from hds307s.readout import ReadoutSettings
from hds307s.regrecords import read_groups, status_fields
from hds307s.xy import XySettings
from record_model import (DUAL, LIVE, NEWEST, NEXT, PEAK, READY_WORDS, SINGLE, HostReader, Info, Rules, Settings, SlotPort,
                          Store, XyReader, capacity, full_single_window, ring_samples, window_words)

KIND = {NEXT: 0, NEWEST: 1, LIVE: 2}            # iface.TakeKind
FMT = {DUAL: 0, SINGLE: 1, PEAK: 2}             # iface.FMT_*
WORD_CLOCKS = 8                                 # docs/47 section 8: at least one store word per 8 clocks
XY_WORD_CLOCKS = 16                             # docs/47 section 11: about 5 clocks per element today, 2 elements per word
XY_PLANE = 20000
GREEDY = 0xFFFF                                 # `words`: pop is 1 in every clock, also while there is no word


def pack(layout, **fields):
    """the bits of a structure as one number"""
    number = 0
    for name, value in fields.items():
        field = data.Layout.cast(layout)[name]
        width = Shape.cast(field.shape).width
        number |= (int(value) & (1 << width) - 1) << field.offset
    return number


STATUS_ROWS = sorted(address for rows, _ in read_groups("readout") for address in rows)


def read_words(**fields):
    """status fields as emit.py shows them at the port `status` of a block: the read rows of the register table in address
    order, 16 bits each"""
    number, places = 0, {name: (rows, lsb, bits) for name, rows, lsb, bits, _ in status_fields("readout")}
    for name, value in fields.items():
        rows, lsb, bits = places[name]
        assert len(rows) == 1 and lsb + bits <= 16, "a field over two rows"
        number |= (int(value) & (1 << bits) - 1) << 16 * STATUS_ROWS.index(rows[0]) + lsb
    return number


def width(layout):
    return Shape.cast(layout).width


def record_bits(info):
    extent = pack(RecordDesc["extent"].shape, start=info.start, length=info.length, ref=info.ref, triggered=info.triggered,
                  lane=info.lane, fmt=FMT[info.fmt])
    return pack(RecordDesc, extent=extent, n=info.n, ring=info.ring)


def record(fmt=DUAL, n=1, ring=0, ref=100, lane=0, triggered=True, start=None, length=None):
    """a record; without `start` and `length` the full ring"""
    size = capacity(n, fmt)
    return Info(start if start is not None else (ref + 1) % size, length or size, ref, triggered, lane, fmt, n, ring)


class Bench:
    def __init__(self):
        self.rnd, self.lines, self.checks = random.Random(47), [], 0
        self.store, self.rules, self.port, self.set = Store(), Rules(), SlotPort(), Settings()
        self.store.data[:] = self.rnd.randbytes(len(self.store.data))

    def row(self, name):
        self.lines.append(f"row {name}")

    def put(self, checks, *fields):
        self.checks += checks
        self.lines.append(" ".join(f if isinstance(f, str) else f"{int(f):x}" for f in fields))

    def noise(self, layout, **fixed):
        """random bits for a structure except the given fields"""
        bits = self.rnd.getrandbits(width(layout))
        for name, value in fixed.items():
            bits = bits & ~pack(layout, **{name: -1}) | pack(layout, **{name: value})
        return bits

    # ---- FIFO words of the host read-out
    def store_clocks(self, words, fmt, zip_m1):
        """clocks in which the store delivers what `words` FIFO words need"""
        per_word = 4 if fmt == SINGLE else 2
        samples = words * (zip_m1 + 1) if zip_m1 and fmt == SINGLE else (words + 1) // 2 * (zip_m1 + 1) if zip_m1 else \
            words * 2 if fmt == SINGLE else words
        return WORD_CLOCKS * (samples // per_word + 2) + 40

    def words(self, count, burst=0, gap=0):
        """the next `count` words of the FIFO. The first `burst` are there without waiting"""
        host, got = self.host, []
        while len(got) < count:
            word = host.step(self.set, False, False, False, False, False, pop=bool(host.fifo))
            if word is not None:
                got.append(word[0])
        self.put(count + (burst > 0), "words", count, burst, gap, self.store_clocks(2, host.info.fmt, host.rows[2]), *got)


# ---- prefetch --------------------------------------------------------------------------------------------------------
class PrefetchBench(Bench):
    def window(self, info, offset=0, zip_m1=0, low=4):
        """`run` is 0 for `low` clocks, then the block reads this window. low = 1: only for the window that is there already"""
        self.host = host = HostReader(self.rules, self.store, self.port)
        host.info, host.rows, host.state = info, (offset, 1, zip_m1), "OWNED"
        host._place()
        self.put(1, "window", low, info.n, info.ring, FMT[info.fmt], host.next_sample, zip_m1)

    def idle(self, clocks):
        self.put(0, "idle", clocks)

    def full(self):
        """no word is read until the FIFO is full"""
        self.put(1, "full", 2 * self.store_clocks(1024, self.host.info.fmt, self.host.rows[2]))


def prefetch_rows(b):
    names = {DUAL: "dual", SINGLE: "single", PEAK: "peak"}
    # every start in a store word, the first word at the end of the ring, so the window goes round it
    for fmt in (DUAL, SINGLE, PEAK):
        for start in range(4 if fmt == SINGLE else 2):
            b.row(f"{names[fmt]}_start{start}")
            b.window(record(fmt, n=2, ring=2, ref=0), start - 8)
            b.words(40)
    # ring size and base of every layout; the first and the last ring, round the end
    for n in range(5):
        for fmt in (DUAL, SINGLE, PEAK):
            b.row(f"ring_n{n}_{names[fmt]}")
            for ring in (0, (1 << n) - 1):
                b.window(record(fmt, n=n, ring=ring, ref=5), -21)
                b.words(30)
    # zip: both parities of the group and of the start. In SINGLE a group ends in the middle of an element
    for fmt in (DUAL, SINGLE, PEAK):
        for ratio in (2, 3, 4, 5, 7, 10, 100, 257):
            b.row(f"zip_{names[fmt]}_{ratio}")
            for start in range(4 if ratio < 10 else 2):
                b.window(record(fmt, n=3, ring=6, ref=0), start - 4, ratio - 1)
                b.words(24 if ratio < 10 else 6)
    b.row("zip_65536")
    b.window(record(SINGLE, n=0, ref=0), 3, 0xFFFF)
    b.words(1)
    # full: nothing is lost and nothing is written over; then it fills up again
    for fmt, zip_m1 in ((DUAL, 0), (SINGLE, 0), (PEAK, 0), (DUAL, 1), (DUAL, 2), (SINGLE, 1)):
        b.row(f"full_{names[fmt]}_{zip_m1 + 1}")
        b.window(record(fmt, n=0, ref=1000), -500, zip_m1)
        b.full()
        b.words(1000, burst=1000)
        b.full()
        b.words(300, burst=300, gap=3)
        b.words(1500)
    # empty: the reader is faster than the store and pops also while there is no word
    for fmt, zip_m1 in ((DUAL, 0), (SINGLE, 0), (PEAK, 0), (DUAL, 2), (SINGLE, 4)):
        for gap in (GREEDY, 0, 1, 2, 3):
            b.row(f"empty_{names[fmt]}_{zip_m1 + 1}" + ("_greedy" if gap == GREEDY else f"_gap{gap}"))
            b.window(record(fmt, n=1, ring=1, ref=50), 1, zip_m1)
            b.words(60, gap=gap)
    # flush: `run` falls in each clock of the first store words, for one clock only (a word is on its way) and for more
    for fmt, zip_m1 in ((DUAL, 0), (SINGLE, 0), (PEAK, 0), (DUAL, 2), (SINGLE, 2)):
        for low in (1, 2, 3, 6):
            b.row(f"flush_{names[fmt]}_{zip_m1 + 1}_low{low}")
            for clocks in range(1, 36):
                info = record(fmt, n=2, ring=clocks % 4, ref=clocks)
                b.window(info, 1, zip_m1)
                b.idle(clocks)
                if low > 1:
                    info = record(fmt, n=3, ring=clocks % 8, ref=3 * clocks)
                b.window(info, 1, zip_m1, low)
                b.words(9)
    # flush of a full FIFO
    b.row("flush_full")
    b.window(record(n=0), 0)
    b.full()
    b.window(record(n=0), 0, low=1)
    b.words(50)


# ---- host read-out ---------------------------------------------------------------------------------------------------
class ReadoutBench(Bench):
    COMMANDS = ("take", "release", "rewindow", "arm", "run_hold")

    def __init__(self):
        super().__init__()
        self.host = HostReader(self.rules, self.store, self.port)

    def outputs(self):
        """what the block shows in the clock after the last step"""
        held = self.host.info
        status = held and read_words(take_start=held.start, take_len=held.length, take_ref=held.ref, take_triggered=held.triggered)
        return self.port.want, KIND[self.port.kind], not self.host.fifo, status or 0

    def step(self, command=None, grant=None, **rows):
        """one clock. Only in the clock of the command do the window rows hold the window"""
        for name, value in rows.items():
            setattr(self.set, name, value)
        s = self.set
        self.port.grant, self.port.info = grant is not None, grant
        fixed = dict(roll=s.roll)
        if rows:
            fixed.update(win_offset=s.win_offset, win_words=s.win_words, zip_m1=s.zip_m1)
        settings = self.noise(ReadoutSettings, **fixed)
        self.host.step(s, *(command == name for name in self.COMMANDS), pop=False)
        self.port.grant = False
        self.put(1, "clock", pack(Commands, **({f"cmd_{command}": 1} if command else {})), settings, grant is not None,
                 record_bits(grant) if grant else self.noise(RecordDesc), *self.outputs())

    def idle(self, clocks):
        assert self.host.state != "ASK"
        for _ in range(clocks):
            self.host.step(self.set, False, False, False, False, False, False)
        if clocks:
            self.put(1, "idle", clocks, self.host.state != "OWNED")

    def take(self, info, wait=2, **rows):
        self.step("take", **{**dict(win_offset=0, win_words=4, zip_m1=0, roll=False), **rows})
        self.step()
        self.idle(wait)
        self.step(grant=info)

    def ready(self):
        host = self.host
        while not host.ready:
            host.step(self.set, False, False, False, False, False, False)
        self.put(1, "ready", self.store_clocks(self.burst(), host.info.fmt, host.rows[2]))

    def burst(self):
        return min(self.host.rows[1], READY_WORDS)

    def read(self, count=None, gap=0):
        """wait for `ready`; the promised words are there, more follow"""
        self.ready()
        self.words(count or self.burst(), burst=self.burst(), gap=gap)


def readout_rows(b):
    # window placement: trigger sample + offset, modulo the ring
    for name, info, offset in (
            ("dual_even", record(DUAL, 1, 1, ref=4000), -300), ("dual_odd", record(DUAL, 1, 0, ref=4001), 6),
            ("dual_wrap", record(DUAL, 2, 3, ref=8100), 85), ("dual_before", record(DUAL, 4, 9, ref=3), -30),
            ("dual_lane", record(DUAL, 1, 0, ref=77, lane=1), 0),
            ("deep_dual", record(DUAL, 0, 0, ref=32700), 40), ("deep_single", record(SINGLE, 0, 0, ref=32760, lane=1), -65500),
            ("single_lane0", record(SINGLE, 1, 1, ref=900, lane=0), -11), ("single_lane1", record(SINGLE, 1, 1, ref=900, lane=1), -11),
            ("peak", record(PEAK, 1, 1, ref=701), -9), ("peak_lane", record(PEAK, 3, 5, ref=702, lane=1), 4),
            ("untriggered", record(SINGLE, 1, 0, ref=600, triggered=False, start=0, length=600), -80)):
        b.row(name)
        b.take(info, win_offset=offset, win_words=40)
        b.read(60)
        b.step("release")
        b.idle(40)                              # start, length, ref and triggered stay
    for lane in (0, 1):
        b.row(f"full_ring_lane{lane}")          # the trigger is at the same place of the window, whatever `lane` is
        offset, samples = full_single_window(4, 700, b.rules)
        b.take(record(SINGLE, 4, 7, ref=50, lane=lane), win_offset=offset, win_words=window_words(SINGLE, samples))
        b.read(window_words(SINGLE, samples))
    for fmt, name in ((DUAL, "dual"), (SINGLE, "single"), (PEAK, "peak")):
        b.row(f"zip_{name}")
        for ratio in (2, 3, 20):
            b.take(record(fmt, 2, 2, ref=333, lane=fmt == SINGLE), win_offset=-51, win_words=30, zip_m1=ratio - 1)
            b.read(50)
    # `ready`: the words are there, at most READY_WORDS
    for words in (1, 2, 3, 999, 1000, 1001, 32768):
        b.row(f"ready_{words}")
        for fmt in (DUAL, SINGLE):
            b.take(record(fmt, 1, 0, ref=9), win_offset=1, win_words=words)
            b.read(max(words % 4096, 1100))
    b.row("slow_reader")
    b.take(record(DUAL, 1, 1, ref=9), win_offset=-5, win_words=2000)
    b.idle(9000)
    b.read(2500, gap=2)
    # take: kind; a change of `roll` after `want` has risen does nothing
    b.row("roll")
    b.take(record(DUAL, 0, 0, ref=500, triggered=False, start=0, length=500), wait=30, roll=True, win_offset=-20, win_words=20)
    b.set.roll = False
    b.read(20)
    b.take(record(DUAL, 0, 0, ref=800), wait=30, win_offset=-20, win_words=20)
    b.read(20)
    # re-window: the same record, the new rows, each format
    for fmt, name in ((DUAL, "dual"), (SINGLE, "single"), (PEAK, "peak")):
        b.row(f"rewindow_{name}")
        b.take(record(fmt, 1, 1, ref=2000), win_offset=-100, win_words=50)
        for offset, words, zip_m1 in ((3, 5, 0), (-7777, 30, 4), (0, 1, 1), (12345, 60, 0)):
            b.read()
            b.step("rewindow", win_offset=offset, win_words=words, zip_m1=zip_m1)
        b.read()
    # each command in each clock around the grant: 1 = ASK, 2.. = WAIT, 6 = the clock of the grant, 7 = the clock after it. A
    # grant that comes with or right after the end of the request is void
    first, second = record(DUAL, 2, 1, ref=1200), record(SINGLE, 2, 2, ref=2100, lane=1)
    for command in ReadoutBench.COMMANDS:
        b.row(f"grant_{command}")
        for at in range(1, 8):
            b.step("take", win_offset=-10, win_words=4, zip_m1=0, roll=False)
            for clock in range(1, 9):
                rows = dict(win_offset=31, win_words=6, zip_m1=0) if clock == at else {}
                late = clock == at + 1 and at < 6       # the manager had decided before `want` fell
                gives = late and not b.port.want or clock == 6 and b.port.want
                b.step(command if clock == at else None, first if gives else None, **rows)
            if b.host.state == "WAIT":
                b.step(grant=second)
            if b.host.state == "OWNED":
                b.read(12)
            else:
                b.idle(40)
    # each command in each clock of the fetch and around the rise of `ready`: a word of the store that arrives after it
    # belongs to the window before and must not get into the FIFO
    for command in ReadoutBench.COMMANDS:
        b.row(f"late_{command}")
        for clocks in range(44):
            b.take(first, win_offset=clocks, win_words=4)
            b.idle(clocks)
            b.step(command, win_offset=-3 * clocks, win_words=6, zip_m1=0)
            if command == "take":
                b.step()
                b.idle(1)
                b.step(grant=second)
            elif command != "rewindow":
                b.idle(12)
                b.take(second, win_offset=5, win_words=6)
            b.read(12)
    b.row("rewindow_twice")                     # the second one comes while the window is being placed
    for clocks in range(8):
        b.step("rewindow", win_offset=40, win_words=4, zip_m1=0)
        b.idle(clocks)
        b.step("rewindow", win_offset=-41, win_words=6, zip_m1=0)
        b.read(12)


# ---- XY --------------------------------------------------------------------------------------------------------------
class XyBench(Bench):
    PLAIN = dict(xy_off_ch1=2, xy_scale_ch1=0x200, xy_pos_ch1=11, xy_off_ch2=-4, xy_scale_ch2=0x180, xy_pos_ch2=-9)   # no clip
    NAMES = {"xy_on", "roll", "ch_enable"}      # rows that the model reader has, too

    def __init__(self):
        super().__init__()
        self.xy = XyReader(self.rules, self.store, self.port)
        self.rows = dict(self.PLAIN, xy_on=1, roll=0, ch_enable=0b11)
        self.copied = self.rows

    def step(self, toggle=False, grant=None, **rows):
        """one clock. Only in the clock of a frame toggle do the settings hold what is wanted"""
        self.rows = self.rows | rows
        for name in self.NAMES:
            setattr(self.set, name, int(self.rows[name]))
        copies = toggle and (self.xy.state == "REST" or self.xy.state == "WAIT" and grant is None)
        self.port.grant, self.port.info = grant is not None, grant
        self.xy.step(self.set, toggle)
        self.port.grant = False
        if copies:
            self.copied = self.rows
        self.put(1, "clock", toggle, pack(XySettings, **self.rows) if toggle and copies else self.noise(XySettings), grant is not None,
                 record_bits(grant) if grant else self.noise(RecordDesc), self.port.want, KIND[self.port.kind],
                 int(self.xy.visible), int(self.xy.front))

    def idle(self, clocks):
        assert self.xy.state in ("REST", "WAIT")
        self.put(1, "idle", clocks)

    def plane(self, dots):
        """section 11: the plane as one number per row, bit = xy_addr mod 100"""
        rows, c = [0] * 200, self.copied
        for ch1, ch2 in dots:
            y1, y2 = ((sample[0] + c[f"xy_off_ch{k}"]) * c[f"xy_scale_ch{k}"] // 1024 + c[f"xy_pos_ch{k}"]
                      for k, sample in ((1, ch1), (2, ch2)))
            if -100 <= y1 <= 99 and -100 <= y2 <= 99:
                rows[99 - y2] |= 1 << (100 + y1 >> 1)
        return rows

    def draw(self, period=0):
        """the reader keeps the ring until the plane is complete. period: a frame toggle every so many clocks meanwhile"""
        info = self.xy.info
        while self.xy.state == "READ":
            self.xy.step(self.set, False)
        _, dots = self.xy.frames[-1]
        limit = XY_PLANE + 200 + XY_WORD_CLOCKS * (info.length // 2 + 1 if dots else 0)
        self.put(2, "draw", limit, period, *self.plane(dots))
        self.idle(60)                           # a toggle during the drawing is ignored, not remembered

    def frame(self, info, period=0, wait=3, **rows):
        self.step(toggle=True, **rows)
        self.step()
        self.idle(wait)
        self.step(grant=info)
        self.draw(period)


def xy_rows(b):
    plain = XyBench.PLAIN
    xy = lambda **k: record(DUAL, ref=0, **k)
    for name, info in (
            ("wrap", xy(n=1, ring=1, start=16000, length=5000)), ("odd", xy(n=1, ring=1, start=16001, length=777)),
            ("one_even", xy(n=1, start=4, length=1)), ("one_odd", xy(n=1, start=3, length=1)), ("two_odd", xy(n=1, start=7, length=2)),
            ("length_511", xy(n=1, start=0, length=511)), ("length_512", xy(n=1, start=0, length=512)),
            ("length_513", xy(n=1, start=1, length=513)), ("length_1025", xy(n=1, start=0, length=1025)),
            ("ring_n2", xy(n=2, ring=3, start=8176, length=33)), ("ring_n3", xy(n=3, ring=5, start=4080, length=32)),
            ("ring_n4", xy(n=4, ring=13, start=2031, length=32)), ("ring_n4_full", xy(n=4, ring=2, start=9, length=2048)),
            ("deep_full", xy(n=0, start=30001, length=32768))):
        b.row(name)
        b.frame(info, **plain)
    # clip: the dot is left out if either channel is outside; a far value never comes back into the picture
    some = xy(n=1, ring=1, start=100, length=3000)
    unit = dict(xy_off_ch1=0, xy_scale_ch1=0x400, xy_pos_ch1=0, xy_off_ch2=0, xy_scale_ch2=0x400, xy_pos_ch2=0)
    far = dict(xy_scale=0xFFFF)
    for name, rows in (("clip_right", dict(xy_pos_ch1=60)), ("clip_left", dict(xy_pos_ch1=-60)), ("clip_top", dict(xy_pos_ch2=60)),
                       ("clip_bottom", dict(xy_pos_ch2=-60)),
                       *((f"far_ch{c}_{off}", {f"xy_off_ch{c}": off, f"xy_scale_ch{c}": far["xy_scale"]})
                         for c in (1, 2) for off in (16384, -16384, 32767, -32768))):
        b.row(name)
        b.frame(some, **{**unit, **rows})
    # no dots: the plane is cleared, the ring goes back
    for name, info, rows in (("single", record(SINGLE, ref=0), {}), ("peak", record(PEAK, ref=0), {}),
                             ("only_ch1", some, dict(ch_enable=0b01)), ("only_ch2", some, dict(ch_enable=0b10))):
        b.row(name)
        b.frame(some, **{**plain, "ch_enable": 0b11})
        b.frame(info, **rows)
    b.row("after_empty")                        # the last empty picture is shown, too
    b.step(toggle=True)
    b.step()
    b.rows = b.rows | dict(ch_enable=0b11) | plain
    # a frame toggle while the plane is cleared and drawn: no new request, no new settings, the ring stays until the finish
    for period in (1, 2, 1001):
        b.row(f"toggle_in_draw_{period}")
        b.frame(xy(n=1, start=501, length=1500), period=period)
        b.frame(xy(n=1, ring=1, start=501, length=100), period=period)
    b.row("roll")
    b.frame(xy(n=0, start=0, length=2500, triggered=False), roll=1)
    b.frame(xy(n=0, start=0, length=2600), roll=0)
    # waiting: each frame toggle withdraws the request and asks again with the new settings
    b.row("ask_again")
    b.step(toggle=True)
    for roll, late in ((0, None), (1, None), (1, some), (0, some), (1, None)):
        b.step()                                # want rises
        b.idle(20)
        b.step(toggle=True, roll=roll, xy_pos_ch1=20 + roll)
        if late:                                # the manager had decided before `want` fell: void
            b.step(grant=late)
            b.idle(5)
            b.step(toggle=True)
    b.step()
    b.step(grant=xy(n=2, ring=2, start=77, length=300))
    b.draw()
    b.row("grant_and_toggle")                   # the grant wins, the settings stay
    b.step(toggle=True, roll=0, **plain)
    b.step()
    b.idle(9)
    b.step(toggle=True, grant=xy(n=2, ring=1, start=78, length=301), xy_pos_ch1=-30, xy_scale_ch2=0x100)
    b.draw()
    b.row("off")                                # at a toggle in WAIT and in REST
    b.step(toggle=True, **plain)
    b.step()
    b.idle(9)
    b.step(toggle=True, xy_on=0)
    b.idle(300)
    for _ in range(3):
        b.step(toggle=True)
        b.idle(300)
    # on again: nothing is shown before the first new picture is complete
    b.row("on_again")
    b.step(toggle=True, xy_on=1)
    for _ in range(3):
        b.step()
        b.idle(9)
        b.step(toggle=True)
    b.step()
    b.step(grant=some)
    b.draw()
    b.step(toggle=True)
    b.step()


BLOCKS = {"prefetch": (PrefetchBench, prefetch_rows), "readout": (ReadoutBench, readout_rows), "xy": (XyBench, xy_rows)}


def ports_header(block):
    """ports.vh"""
    ready = read_words(take_ready=1)
    status_w = 16 * len(STATUS_ROWS)
    sizes = {"RECORD_W": width(RecordDesc), "SETTINGS_W": width(XySettings if block == "xy" else ReadoutSettings),
             "COMMANDS_W": width(Commands), "STATUS_W": status_w, "READY_BIT": ready.bit_length() - 1,
             "HELD_MASK": f"{status_w}'h{(1 << status_w) - 1 & ~ready:x}"}
    commands = data.Layout.cast(Commands)
    sizes |= {f"BIT_{name.upper()}": commands[f"cmd_{name}"].offset for name in ReadoutBench.COMMANDS}
    return f"// made by fpga/verify/model/readers.py {block}\n" + "".join(f"`define {k} {v}\n" for k, v in sizes.items())


def main():
    if len(sys.argv) != 3 or sys.argv[1] not in BLOCKS:
        print(__doc__)
        return 2
    block, folder = sys.argv[1:]
    if os.path.isdir(folder) and os.listdir(folder):
        print(f"{folder} is not empty")
        return 2
    make, rows = BLOCKS[block]
    b = make()
    rows(b)
    os.makedirs(folder, exist_ok=True)
    image = bytes(b.store.data)
    for name, text in (("image.hex", "".join(f"{int.from_bytes(image[k:k + 4], 'little'):08x}\n" for k in range(0, len(image), 4))),
                       ("ports.vh", ports_header(block)), ("bench.txt", "\n".join(b.lines) + "\nend\n")):
        with open(os.path.join(folder, name), "w") as out:
            out.write(text)
    print(f"RESULT checks={b.checks}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
