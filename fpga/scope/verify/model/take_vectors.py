"""Vectors of the host's take port for the firmware's host tests: record_model.py run through bus
writes. mcu/fpga-model/src/take.rs replays the file, so one executable form of
docs/developer/47-record-contract.md judges the design and the register model that the firmware is tested on.
The facade is added here: the APPLY rows wait for an apply event (regmap_v3). The line format is in
the docstring of `main`. Exit code 2: wrong arguments. From the tree root:

    PYTHONPATH=fpga python3 fpga/scope/verify/model/take_vectors.py mcu/testdata/take_vectors.txt """
import os
import random
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from scope import regmap_v3
from record_model import (DUAL, ELEM_BYTES, FIFO_WORDS, HOST, IDX_MASK, LIVE, NORMAL, PEAK, SINGLE, SINGLE_SWEEP, Element, Event, Model,
                          capacity, ring_samples)

ROW = {r.name: r.addr for r in regmap_v3.ROWS}
FIELD = {"run": "run", "stop_req": "stop", "roll": "roll", "sequence": "sequence", "ring_log2": "n", "pre": "pre", "post": "post",
         # row -> Settings
         "seg_sel": "sel", "win_offset": "win_offset", "win_words": "win_words", "zip_m1": "zip_m1"}
COMMAND = {"cmd_arm": "arm", "cmd_take": "take", "cmd_release": "release", "cmd_rewindow": "rewindow", "cmd_run_hold": "run_hold"}
# clocks between two bus accesses: more than SETTLE_CLOCKS and than any grant
WRITE_CLOCKS = 200
READY, UNDERRUN = (1 << regmap_v3.EVENTS[name] for name in ("record_ready", "fifo_underrun"))


def value(idx, lane):
    """byte of one lane of an element"""
    return (idx * 37 + (idx >> 6) * 5 + lane * 91) & 0xFF


class Bus:
    """the model behind the facade; every action is written to `lines`"""

    def __init__(self, lines, name, fmt=DUAL):
        self.m, self.lines, self.fmt = Model(), lines, fmt
        # the FPGA field win_words has no reset; the model's default 1 is not the unit's
        self.m.set.win_words = 0
        self.pending, self.idx = {}, random.randrange(IDX_MASK)
        self.events, self.popped, self.ready = 0, 0, False
        self.live = None                        # the record in flight as last written to `lines`
        lines.append(f"case {name}")

    # ---- clocks ----------------------------------------------------------------------------------
    def clock(self, elem=None, event=None, **command):
        rec = self.m.rec
        done, hold, before = len(rec.log), rec.hold, (rec.last_idx, rec.length)
        out = self.m.step(elem, event, **command)
        if rec.done[HOST] and self.m.ports[HOST].kind == LIVE:
            self._live_line(*before)            # the snapshot of the grant
        if out.ready and not self.ready:
            self.events |= READY
        self.ready = out.ready
        for record in rec.log[done:]:
            info = record.info
            first = record.last_idx + 1 - info.length
            trigger = -1 if record.trig_idx is None else record.trig_idx - first & IDX_MASK
            self.lines.append(f"finish {info.fmt} {info.n} {first & IDX_MASK} {info.length} {trigger} {info.lane}")
            if rec.hold and not hold:
                self.lines.append("hold")
        return out

    def _live_line(self, last_idx, length):
        rec = self.m.rec
        if (last_idx, length) != self.live:
            self.live = last_idx, length
            self.lines.append(f"live {rec.fmt} {rec.rec.n} {last_idx + 1 - length & IDX_MASK} {length}")

    def settle(self, until_ready=False):
        """time passes until the FIFO is full; `until_ready`: only until take_ready rises"""
        host, clocks = self.m.host, 0
        while clocks < WRITE_CLOCKS or host.state == "OWNED" and len(host.fifo) <= FIFO_WORDS - 2:
            if until_ready and self.ready:
                return
            self.clock()
            clocks += 1

    # ---- actions ---------------------------------------------------------------------------------
    def write(self, **rows):
        for row, v in rows.items():
            self.lines.append(f"w {row} {v & 0xFFFF}")
            command = {}
            old = getattr(self.m.set, FIELD[row]) if row in FIELD else None
            if ROW[row] in regmap_v3.APPLY:
                self.pending[FIELD[row]] = v
            elif row in FIELD:
                setattr(self.m.set, FIELD[row], v)
            else:
                command[COMMAND[row]] = True
            edge = regmap_v3.APPLY_EVENTS.get(ROW[row], "no event")
            if edge is None or edge == "rise" and v and not old or edge == "fall" and old and not v:
                for field, waiting in self.pending.items():
                    setattr(self.m.set, field, waiting)
                self.pending = {}
            if row in ("cmd_take", "cmd_rewindow"):
                # the FPGA field has no reset: the MCU writes it before the first take
                assert self.m.set.win_words, f"{row} before the first win_words write"
                self.popped = 0
            self.clock(**command)
            for _ in range(WRITE_CLOCKS):
                self.clock()

    def feed(self, count, trigger=True, lane=0):
        """`count` elements of the front end, one per clock; `trigger`: an event as soon as the
        recorder is armed. Then a check."""
        rec = self.m.rec
        for _ in range(count):
            elem = Element(self.idx, self.fmt, [value(self.idx, i) for i in range(ELEM_BYTES[self.fmt])])
            event = Event(self.idx, lane if self.fmt == SINGLE else 0) if trigger and rec.arm else None
            self.clock(elem, event)
            if event and rec.state == "POST" and not rec.rec.sequence:
                self.lines.append("finishing")
            self.idx = self.idx + 1 & IDX_MASK
        for _ in range(WRITE_CLOCKS):
            self.clock()
        self.check()

    def check(self, until_ready=False):
        """what the host reads now. `until_ready`: the fetch has not gone on after take_ready"""
        self.settle(until_ready)
        host = self.m.host
        if until_ready:
            self.fetched()
        info = host.info
        rows = (info.length, info.start, info.ref | info.triggered << 15) if info else (0, 0, 0)
        self.lines.append(f"= {int(host.ready)} {self.events} " + " ".join(map(str, rows)))
        self.events = 0
        rec = self.m.rec
        # after the read: a take that was granted while elements came has its own snapshot
        if rec.live and rec.rec.roll:
            self._live_line(rec.last_idx, rec.length)

    def fetched(self):
        self.lines.append(f"fetched {self.popped + len(self.m.host.fifo)}")

    def pop(self, count):
        words = []
        for _ in range(count):
            known = self._known(self.popped)
            out = self.clock(pop=True)
            if out.word is None:
                words.append("-")
                self.events |= UNDERRUN
            else:
                words.append(str(out.word) if known else "?")
                self.popped += 1
        self.lines.append("pop " + " ".join(words))

    def _known(self, k):
        """are all samples of word `k` of the window samples of the granted record?"""
        host = self.m.host
        info, (offset, _, zip_m1) = host.info, host.rows
        per = 1 if info.fmt == DUAL else 2
        if zip_m1:
            group = k if info.fmt == SINGLE else k // 2
            span = range(group * (zip_m1 + 1), (group + 1) * (zip_m1 + 1))
        else:
            span = range(2 * k, 2 * k + 2) if info.fmt == SINGLE else range(k, k + 1)
        base = info.ref * per + (info.lane if info.fmt == SINGLE else 0) + offset - info.start * per
        size = ring_samples(info.n, info.fmt)
        return all((base + s) % size < info.length * per for s in span)

    # ---- the MCU's sequences ---------------------------------------------------------------------
    def start(self, **rows):
        """settings, then run and an arm"""
        self.write(**rows)
        self.write(run=1, cmd_arm=0)

    def take(self, offset=0, words=1, zip_m1=0):
        self.write(win_offset=offset, win_words=words, zip_m1=zip_m1, cmd_take=0)
        self.check()


# ---- cases ---------------------------------------------------------------------------------------
def fresh(b):
    b.start(ring_log2=1, pre=20, post=30)
    b.take(-5, 8)                                       # waits for the first record
    b.feed(60)
    b.pop(12)
    b.take()                                            # not the same record again
    b.write(cmd_release=0)
    # records that finish while the host does not ask
    b.feed(150)
    b.take(-20, 10)
    b.pop(10)
    b.write(cmd_release=0)
    b.check()


def arm(b):
    b.start(ring_log2=1, pre=20, post=30)
    b.feed(130)
    b.write(cmd_arm=0)
    # an old record is not given out after the arm
    b.take()
    b.write(stop_req=1)
    b.check()                                           # ... but when none can come any more
    b.pop(1)
    b.write(cmd_arm=0)                                  # the stop request goes on
    b.take(-3, 4)
    b.pop(4)
    b.write(cmd_release=0, stop_req=0)
    b.take()
    b.feed(60)
    b.pop(1)


def roll(b):
    b.start(ring_log2=1, pre=20, post=30)
    b.write(roll=1)                                     # without an arm: still the normal mode
    b.feed(10, trigger=False)
    b.take()
    b.write(cmd_arm=0)
    b.take(-20, 20)                                     # no element yet
    b.feed(50)
    b.pop(20)
    b.feed(50)
    b.write(roll=0)                                     # without an arm: still LIVE
    b.take(-30, 30)
    b.pop(30)
    b.write(stop_req=1)
    b.take(-10, 10)                                     # a stopped roll stays readable
    b.pop(10)
    b.write(cmd_arm=0)
    b.take()


def sequence(b):
    b.start(ring_log2=1, pre=20, post=30)
    b.feed(60)
    b.write(sequence=1, ring_log2=2, seg_sel=0, stop_req=1)
    b.take(-1, 2)                                       # not a sequence yet: the newest record
    b.pop(2)
    b.write(cmd_release=0, stop_req=0)                  # an apply event
    b.take()
    b.feed(80)                                           # the first ring that finished
    b.feed(50)
    b.write(seg_sel=0)
    # the sequence still runs: the unread record, not ring seg_sel
    b.take()
    b.pop(1)
    b.write(cmd_take=0)
    # rings 2 and 3, hold; the waiting take gets ring 2
    b.feed(200)
    b.pop(1)
    for ring in (3, 0, 2, 1):
        b.write(seg_sel=ring)
        b.take(-20, 5)
        b.pop(5)
    b.write(seg_sel=9)
    b.take()                                            # no such ring: waits
    b.write(seg_sel=1)
    b.check()
    b.pop(1)
    b.write(sequence=0, ring_log2=1, seg_sel=0)         # without an arm: still the held sequence
    b.take()
    b.pop(1)
    b.write(cmd_arm=0)
    b.take()
    b.write(cmd_release=0, stop_req=1)
    b.take()                                            # the START of the new layout took all rings


def last_ring(b):
    b.start(ring_log2=1, sequence=1, pre=20, post=30, seg_sel=0)
    b.feed(60)
    b.take()
    b.write(cmd_take=0)
    # waited at the last FINISH: that ring, not seg_sel
    b.feed(60)
    b.pop(1)
    b.take()
    b.pop(1)


def stopped_sequence(b):
    b.start(ring_log2=3, sequence=1, pre=20, post=30)
    b.feed(130)
    b.write(stop_req=1, seg_sel=1)
    b.take(-2, 3)
    b.pop(3)
    b.write(seg_sel=2)
    b.take()                                            # the ring in flight was dropped
    # a new sequence takes the rings of the old one
    b.write(stop_req=0)
    b.write(seg_sel=0)
    b.check()
    b.feed(60)
    b.pop(1)


def owned_ring(b):
    b.start(ring_log2=1, pre=20, post=30)
    b.feed(60)
    b.take()
    b.write(ring_log2=2, sequence=1, stop_req=1)
    # a new layout, but the host has a ring: no START
    b.write(stop_req=0)
    b.write(stop_req=1)
    b.take()                                            # so the record is still there
    b.pop(1)
    b.write(stop_req=0, cmd_release=0)
    b.write(stop_req=1)
    b.take()                                            # after the release it is not


def stop_after_the_trigger(b):
    b.start(ring_log2=1, pre=20, post=200)
    b.feed(250)
    b.feed(60)                                          # the next record has its trigger
    # the window rows before the first take, as the MCU writes them (the field has no reset)
    b.write(win_offset=0, win_words=1, zip_m1=0, cmd_take=0)
    b.check()
    b.write(cmd_take=0, stop_req=1)
    b.check()                                           # waits for the record that still finishes
    b.feed(200)
    b.pop(1)
    b.write(stop_req=0)
    b.write(cmd_release=0)
    b.feed(60)
    b.take()
    b.write(run=0)                                      # drops the record in flight
    b.check()
    b.pop(1)
    b.write(run=1)
    b.take()


def single_sweep(b):
    b.m.set.sweep = SINGLE_SWEEP
    b.start(ring_log2=1, pre=20, post=30)
    b.feed(100)
    b.take()
    b.pop(1)
    b.take(3, 2)                                        # held: the same record again
    b.pop(2)
    b.write(run=1)                                      # no edge
    b.take()
    b.write(cmd_arm=0)
    b.take()
    b.feed(60)
    b.pop(1)


def deep_stop(b):
    b.start(ring_log2=0, pre=20, post=30)
    b.feed(15, trigger=False)
    b.write(stop_req=1)
    # no trigger: counts from the position after the newest element
    b.take(-15, 15)
    b.pop(15)
    b.write(stop_req=0)
    b.write(cmd_release=0, stop_req=1)
    b.take()                                            # the next deep record took the only ring


def deep_finished(b):
    """docs/developer/47-record-contract.md, "Record", record information: a deep record that finishes holds
    its trigger element"""
    b.start(ring_log2=0, pre=20, post=30)
    b.feed(70)
    b.take(-5, 8)                                       # triggered, ref = the trigger element
    b.pop(8)


def deep_cut_after_trigger(b):
    """docs/developer/47-record-contract.md, "Record", record information: stopped after the trigger element,
    before all post elements"""
    b.start(ring_log2=0, pre=20, post=200)
    b.feed(40)                                          # the trigger element and part of the post
    b.write(stop_req=1)
    b.take(-5, 8)                                       # triggered, ref = trigger, shorter
    b.pop(8)


def rows(b):
    b.start(ring_log2=1, pre=20, post=30)
    b.take(-4, 3)
    b.write(win_offset=7, win_words=2, cmd_rewindow=0)  # the waiting take keeps its rows
    b.check()
    b.feed(60)
    b.pop(3)
    b.write(win_offset=-9)
    b.pop(2)
    b.write(cmd_rewindow=0)
    b.check()
    b.pop(4)
    b.write(cmd_run_hold=0, cmd_rewindow=0)
    b.check()


def underrun(b):
    """zip of 40 samples: one word needs 10 clocks, a read here one"""
    b.start(ring_log2=1, pre=600, post=600)
    b.feed(1300, lane=1)
    b.write(win_offset=-1190, win_words=5, zip_m1=39, cmd_take=0)
    b.check(until_ready=True)
    while b.m.host.fifo:
        b.pop(1)
        b.fetched()
    b.pop(1)
    b.check(until_ready=True)
    for _ in range(40):
        b.clock()
    b.check(until_ready=True)
    b.pop(3)


def walk(b):
    """random commands; the windows lie inside the record, except for a few of their samples"""
    active = dict(ring_log2=1, sequence=0, roll=0)
    b.start(ring_log2=1, sequence=0, roll=0, pre=20, post=30)
    for _ in range(40):
        do = random.choice(("feed", "feed", "take", "take", "take", "rewindow", "release", "run_hold", "settings", "arm", "stop", "run", "sel"))
        if do == "feed":
            # two rings: a record that finishes while the host owns one is overwritten at once (not
            # modelled in take.rs)
            if not (b.m.rec.rec.sequence or b.m.rec.rec.roll) and b.m.host.state == "OWNED":
                b.write(cmd_release=0)
            b.feed(random.randrange(5, 90), trigger=random.random() < 0.8, lane=random.randrange(2))
        elif do in ("take", "rewindow"):
            b.write(win_offset=random.randrange(-25, 20), win_words=random.randrange(1, 12), zip_m1=random.choice((0, 0, 1, 2, 4)))
            b.write(**{"cmd_" + do: 0})
        elif do in ("release", "run_hold"):
            b.write(**{"cmd_" + do: 0})
        elif do == "settings":
            seq = random.randrange(2)
            active = dict(ring_log2=random.randrange(1, 4) if seq else 1, sequence=seq, roll=0 if seq else random.randrange(2))
            b.write(**active)
        elif do == "arm":
            b.write(cmd_arm=0)
        elif do == "stop":
            b.write(stop_req=0 if b.m.set.stop else 1)
        elif do == "run":
            b.write(run=0 if b.m.set.run else 1)
        elif do == "sel":
            b.write(seg_sel=random.randrange(4))
        if do != "feed":
            b.check()
        if b.ready:
            b.pop(random.randrange(1, 6))
            b.check()


CASES = (fresh, arm, roll, sequence, last_ring, stopped_sequence, owned_ring, stop_after_the_trigger, single_sweep, deep_stop, rows, underrun)
DEEP_CASES = (deep_finished, deep_cut_after_trigger)   # after the walks: other lines stay
NAMES = {DUAL: "dual", SINGLE: "single", PEAK: "peak"}


def main(path):
    """Writes the file, one line per action, numbers decimal:

    case NAME                                power-up
    w ROW VALUE                              bus write
    finish FMT N FIRST LENGTH TRIGGER LANE   a record finished; TRIGGER = its element in the record,
                                             -1 = none
    live FMT N FIRST LENGTH                  the record in flight (roll) as it is now
    finishing                                the record in flight has its trigger and ends without a
                                             further one
    hold                                     single sweep or full sequence: no record starts
    fetched COUNT                            words the fetch has delivered since the window was
                                             placed
    = READY EVENTS LENGTH START REF          what the host reads then: take_ready, the event bits 1
                                             and 3 since the last line of this kind, the rows
                                             take_len, take_start, take_ref
    pop WORD...                              FIFO reads; ? = a word with a byte outside the record,
                                             - = underrun

    FMT is the number of record_model.py. FIRST is the index of the record's oldest element; its
    ring position is FIRST modulo the ring, and lane L of element I holds the byte value(I, L)."""
    random.seed(47)
    lines = ["# written by fpga/scope/verify/model/take_vectors.py, which explains the format; do not edit"]
    for case in CASES:
        for fmt in (SINGLE,) if case is underrun else (DUAL, SINGLE, PEAK):
            case(Bus(lines, f"{case.__name__} {NAMES[fmt]}", fmt))
    for k in range(60):
        walk(Bus(lines, f"walk {k}", k % 3))
    for case in DEEP_CASES:
        for fmt in (DUAL, SINGLE, PEAK):
            case(Bus(lines, f"{case.__name__} {NAMES[fmt]}", fmt))
    with open(path, "w", encoding="utf-8") as file:
        file.write("\n".join(lines) + "\n")
    print(f"{path}: {sum(line.startswith('case') for line in lines)} cases, {len(lines)} lines")


if __name__ == "__main__":
    if len(sys.argv) != 2 or sys.argv[1].startswith("-"):
        print(__doc__)
        sys.exit(2)
    main(sys.argv[1])
