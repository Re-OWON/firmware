"""Executable model of the record and read-out contract (docs/47-record-contract.md).

Plain Python. One call of `Model.step()` is one core clock. The rules and the data path are written
from the contract, with sizes of their own. Three constants are imported from the design (so
Amaranth has to be importable): SETTLE_CLOCKS of the front end, Trigger.LATENCY and Trigger.AHEAD
(sections 1 and 3). A wrong value there moves model and design together; the benches of the front
end and of the trigger check them. The clock counts at the ports between the recorder's parts are
the design's, too: one clock of CHOOSE and one of APPLY per operation of the manager, `run`,
`stop_req` and `restart` one clock later than the design gets them (section 4.2), and the settling
time that begins in the clock of a change of format. The self-test does not judge these clocks, only
the comparison of the port values (vectors.py) with the design does. The host reader's four samples
per clock with zip are the design's rate as well.

    m = Model()
    m.set.n, m.set.pre, m.set.post = 1, 100, 100      # settings; run and stop are levels
    m.set.run = True
    out = m.step(elem=Element(idx, DUAL, (ch1, ch2)))  # out.arm, out.ready, out.word, ...

A rule whose absence is a skipped condition has a switch in `Rules`. The defaults are the contract.
Switching one off gives a faulty design; selftest.py uses this to show that its rows can fail. Its
other faulty designs are subclasses of the parts below, in selftest.py.

Next to each stored byte the model keeps a tag (idx, lane) that names the sample. Tags are not part
of the contract. They let a test compare by sample index and not only by an 8-bit value. """
import os
import sys
from collections import deque, namedtuple
from dataclasses import dataclass

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
from hds307s.frontend import SETTLE_CLOCKS
from hds307s.trigger import Trigger

DUAL, SINGLE, PEAK = 0, 1, 2                    # Element.fmt
AUTO, NORMAL, SINGLE_SWEEP = 0, 1, 2            # Settings.sweep
NEXT, NEWEST, LIVE = "NEXT", "NEWEST", "LIVE"   # SlotPort.kind

STORE_BYTES = 65536
RINGS = 16                      # most rings of a layout, n = 4
SEG_TIME_BITS = 40              # segment times are modulo 2^40 clocks
IDX_BITS = 17
IDX_MASK = (1 << IDX_BITS) - 1
ELEM_BYTES = {DUAL: 2, SINGLE: 2, PEAK: 4}
TRIG_LATENCY = Trigger.LATENCY  # clocks of the trigger block = elements at one element per clock
TRIG_AHEAD = Trigger.AHEAD      # elements by which trig.idx may lead the stream
# SETTLE_CLOCKS (imported above): clocks from a record start until no later element holds an old
# value of the rows that belong to the start (sample_div, interleave, peak, acq_lp). A row of the
# sample path (offset, thresholds, gain) must be written before the start; two bus writes are always
# WRITE_GAP_MIN clocks apart
FIFO_WORDS = 1024
READY_WORDS = 1000
XY, HOST = 0, 1                 # port numbers

# lanes: 2 bytes (DUAL, SINGLE) or 4 bytes (PEAK)
Element = namedtuple("Element", "idx fmt lanes")
Event = namedtuple("Event", "idx lane", defaults=(0,))
Record = namedtuple("Record", "info trig_idx last_idx clock")    # one line of Recorder.log
Info = namedtuple("Info", "start length ref triggered lane fmt n ring")
Out = namedtuple("Out", "arm stopped count seg_time ready word word_tags")


@dataclass(frozen=True)
class Rules:
    """Switches for the self-test. True = the contract."""
    end_from_trig_idx: bool = True      # end = trig.idx + post, not "post elements after the event"
    end_at_or_past: bool = True         # the end is "at or past", not "equal"
    idx_modulo: bool = True             # idx comparisons are modulo 2^17
    ring_wrap: bool = True              # readers wrap at the end of the ring
    margin: bool = True                 # arm at pre + TRIG_LATENCY
    drop_after_restart: bool = True     # wait for the front end to settle after a restart
    # run 1 -> 0 without a stop request ends the record in flight: seg_count is final at once
    run_off_drops: bool = True
    start_clears_valid: bool = True     # a ring being written is not a finished record
    overwrite_clears_fresh: bool = True    # an overwritten unread record is not "fresh" any more
    # a running sequence does not write a ring again while a reader has it
    sequence_ring_waits: bool = True
    # NEXT at once if a record finished since the reader's last grant
    fresh: bool = True
    fresh_cleared_by_grant: bool = True    # ... and only once per record
    hold_ignores_fresh: bool = True     # while held, NEXT gives the newest record again
    hold_sequence_sel: bool = True      # held sequence: ring `sel`
    unshown_waits: bool = True          # a deep record waits until a reader was given the last one
    # stop request, normal mode: no trigger yet = dropped, also in the AUTO sweep
    stop_drops_auto: bool = True
    stop_waits_for_finish: bool = True  # not "held" while a record that will finish is running
    # `want` is looked at again when the chosen operation is applied
    live_check_apply: bool = True
    release_at_arm: bool = True         # the host lowers `want` on arm
    release_at_run_hold: bool = True    # ... and on run/hold
    # ... and a release also ends a request that is still waiting
    release_before_grant: bool = True
    xy_asks_again: bool = True          # XY renews a waiting request at each frame toggle
    # SINGLE, PEAK or a channel off: clear the plane, no dot, release
    xy_empty_plane: bool = True
    seg_time_without_request: bool = True  # segment time by `sel` alone
    odd_zip: bool = True                # SINGLE zip groups may have an odd number of samples
    short_full_window: bool = True      # full-ring SINGLE window one sample shorter


@dataclass
class Settings:
    """Rows written by the MCU. Copied at the start of each record, except run, stop and sel, which
    are levels."""
    n: int = 1                  # 2^n rings
    sequence: bool = False
    roll: bool = False
    pre: int = 0                # elements
    post: int = TRIG_LATENCY    # elements
    sweep: int = NORMAL
    run: bool = False
    stop: bool = False          # stop request
    sel: int = 0                # ring of a held sequence, also for the segment time
    win_offset: int = 0         # samples per channel, first window sample - trigger sample
    win_words: int = 1          # FIFO words
    zip_m1: int = 0             # ratio - 1
    xy_on: bool = False
    ch_enable: int = 0b11       # channel enables, bit 0 = CH1; XY draws only with both on


def capacity(n, fmt):
    """elements in one ring"""
    return (STORE_BYTES >> n) // ELEM_BYTES[fmt]


def ring_samples(n, fmt):
    """samples per channel in one ring"""
    return capacity(n, fmt) * (1 if fmt == DUAL else 2)


# ---- rows as the MCU computes them (section 7) ---------------------------------------------------
def window_words(fmt, samples, zip_m1=0):
    """FIFO words of a window of `samples` samples per channel"""
    if zip_m1:
        return samples // (zip_m1 + 1) * (1 if fmt == SINGLE else 2)
    return (samples + 1) // 2 if fmt == SINGLE else samples


def full_single_window(n, post, rules):
    """(win_offset, samples) of the window over the whole ring of a triggered SINGLE record"""
    size = ring_samples(n, SINGLE)
    if rules.short_full_window:
        return 2 * post + 2 - size, size - 1
    return 2 * post + 1 - size, size


class SlotPort:
    """The take port (section 5) and seg_sel. `grant` is a level here: its first clock is `done`,
    `info` is `record`"""

    def __init__(self):
        self.want, self.kind, self.sel = False, NEXT, 0
        self.grant, self.info = False, None


class Store:
    def __init__(self):
        self.data = bytearray(STORE_BYTES)
        self.tag = [None] * STORE_BYTES

    def write(self, n, ring, elem):
        size = ELEM_BYTES[elem.fmt]
        at = ring * (STORE_BYTES >> n) + elem.idx % capacity(n, elem.fmt) * size
        for lane in range(size):
            self.data[at + lane] = elem.lanes[lane] & 0xFF
            self.tag[at + lane] = (elem.idx, lane)

    def read(self, rules, info, sample, channel):
        """(signed value, tag) of one sample; `sample` counts samples per channel from ring position
        0"""
        ring_bytes = STORE_BYTES >> info.n
        if rules.ring_wrap:
            sample %= ring_samples(info.n, info.fmt)
        if info.fmt == SINGLE:
            offset = sample
        elif info.fmt == DUAL:
            offset = 2 * sample + channel
        else:
            offset = 4 * (sample >> 1) + 2 * channel + (sample & 1)
        at = (info.ring * ring_bytes + offset) % STORE_BYTES
        value = self.data[at]
        return value - 256 if value > 127 else value, self.tag[at]


class Recorder:
    """Writer (section 3), slot manager (section 4) and segment time (section 6)"""

    def __init__(self, rules, store, ports):
        self.rules, self.store, self.ports = rules, store, ports
        self.clock = 0
        self.log = []                           # finished records, for tests only
        self.violations = []                    # broken promises to the readers; must stay empty
        # writer
        # IDLE, DROP, PRE, ARMED, POST, ENDED (waits for FINISH). IDLE, ARMED, POST and ENDED are
        # the states of record_writer.py of the same names. The design has WAIT and FILL where the
        # model has DROP and PRE, cut elsewhere: DROP = WAIT while the settling time runs; PRE =
        # FILL and also WAIT when no settling time runs (a record that starts clean has no DROP). So
        # no model state takes the name WAIT or FILL; see README.md, paragraph "Names in the model"
        self.state = "IDLE"
        self.rec = Settings()                   # settings of the record in flight
        self.ring = self.length = self.last_idx = 0
        self.fmt = None
        self.trig_got = self.trig_written = False
        self.trig_idx = self.trig_lane = 0
        # index of the last element of the record, trig_idx + post (docs/47 section 3). The design
        # has no such number: it counts the elements that are missing (`missing` of
        # record_writer.py) and ends the record when none is left. The model keeps the index and
        # compares it with last_idx; both reach the same element, only the ports are compared
        self.end_idx = 0
        self.settle, self.drop_elems = 0, 0     # front end not clean yet: clocks, then elements
        # tells the live record's owner from an owner of an older record
        self.record_no = 0
        # slot manager
        # operation chosen in the last clock: its strobe is 1 in this one
        self.op = None
        self.valid, self.info = [False] * RINGS, [None] * RINGS
        self.newest, self.count = 1, 0
        self.hold = False
        self.layout = None                      # (n, sequence) of the last START
        self.sequence_running = False
        self.owned = [None, None]               # per reader: None or (ring, record_no)
        self.fresh = [False, False]
        # a finished deep record that no reader has been given
        self.unshown = False
        # per reader: ring that a NEXT request can get, or None; the design finds it one clock
        # before it looks at the request
        self.next_ring = [None, None]
        # segment time
        self.time_zero, self.trig_time, self.time = 0, 0, [0] * RINGS
        self.run_q = self.stop_q = False
        # one-clock outputs, seen in the clock after they are set
        self.event = self.record_done = False
        self.done = [False, False]
        self.written = None                     # element at the store's write port
        self.seg_time = 0                       # of ring `sel`
        self.stopped = False
        # vectors.PortVectors, if the port values are to be written to a file
        self.vectors = None

    # ---- derived ---------------------------------------------------------------------------------
    @property
    def arm(self):
        return self.state == "ARMED"

    @property
    def live(self):
        """a record that has an element and has not ended"""
        return self.state in ("PRE", "ARMED", "POST") and self.length > 0

    def _in_flight(self):
        return self.state != "IDLE"

    def _frozen(self, s):
        return self.rec.roll and s.stop

    def _will_finish(self):
        return self._in_flight() and not self.rec.roll

    def _held(self, s):
        """no FINISH can come"""
        off = self.hold or not s.run or s.stop
        return off and not (self._will_finish() and self.rules.stop_waits_for_finish)

    def _held_for(self, s, r):
        """_held for a NEXT request of reader r: looked at in every clock of the request"""
        return self._held(s)

    def _at_or_past(self, idx, mark):
        if not self.rules.idx_modulo:
            return idx >= mark
        return (idx - mark) & IDX_MASK < 1 << (IDX_BITS - 1)

    def snapshot(self):
        """record information of the record in flight as it is now"""
        cap = capacity(self.rec.n, self.fmt)
        after = self.last_idx + 1
        triggered = self.trig_got and self.trig_written
        # without a trigger element: the next position
        ref = self.trig_idx if triggered else after
        return Info((after - self.length) % cap, self.length, ref % cap, triggered, self.trig_lane if triggered else 0,
                    self.fmt, self.rec.n, self.ring)

    # ---- one clock -------------------------------------------------------------------------------
    def step(self, s, elem, event, arm_cmd):
        """All parts see the registers of the others as they are at the begin of the clock. So the
        manager comes before the writer, and a START takes effect after the writer has passed over
        this clock's element."""
        restart, drop = self._commands(s, arm_cmd)
        if self.vectors:
            self.vectors.clock(self, s, elem, event, restart, drop)
        self.seg_time = self._seg_time(self.ports[HOST].sel)
        self.stopped = self._stopped(s)
        start = self._manage(s, drop)
        self._write(s, elem, event, drop)
        if start:
            self._begin()
        self.run_q, self.stop_q = s.run, s.stop
        self.clock += 1

    def _seg_time(self, sel):
        """next value of `seg_time`"""
        if not self.rules.seg_time_without_request:
            host = self.owned[HOST]
            return self.time[sel] if host and host[0] == sel and sel < self.count else 0
        return self.time[sel] if sel < self.count else 0

    def _stopped(self, s):
        """next value of `stopped`. A roll record never finishes, so it does not hold the bit
        back"""
        return (self.hold or s.stop) and not self._will_finish()

    # ---- commands (section 4, table) -------------------------------------------------------------
    def _commands(self, s, arm_cmd):
        """what a command does to the manager; returns (restart, drop)"""
        restart = arm_cmd or (s.run and not self.run_q) or (self.stop_q and not s.stop)
        drop = restart or (self.rules.run_off_drops and self.run_q and not s.run and not s.stop)
        if self.op and (self.op[0] == "FINISH" and drop or self.op[0] == "START" and (drop or s.stop or not s.run)):
            # the design looks at the command in CHOOSE, one clock ago
            self.op = None
        if restart:
            self.hold = self.unshown = False
            self.fresh = [False, False]
            self.next_ring = [None, None]
        if drop:
            self.sequence_running = False
        elif s.stop and self.sequence_running:
            self.sequence_running, self.hold = False, True
        return restart, drop

    # ---- writer (section 3) ----------------------------------------------------------------------
    def _clean(self, elem):
        """is this element free of the old settings?"""
        if self.settle:
            self.settle -= 1
            return False
        if elem and self.drop_elems:
            self.drop_elems -= 1
            return False
        return self.drop_elems == 0

    def _unsettled(self):
        self.settle, self.drop_elems = (SETTLE_CLOCKS, 1) if self.rules.drop_after_restart else (0, 0)

    def _stop(self):
        """stop rule (section 4) for a record that has not ended"""
        if self.rec.sequence:
            self.state = "IDLE"
        # deep: ends at once with what was written
        elif self.rec.n == 0:
            self.state = "ENDED" if self.length else "IDLE"
        elif not self.trig_got and (self.rec.sweep != AUTO or self.rules.stop_drops_auto):
            # with its trigger it finishes, `post` elements after it
            self.state = "IDLE"

    def _begin(self):
        """the clock of `start` is over: a record is in flight"""
        self.length, self.fmt = 0, None
        self.trig_got = self.trig_written = False
        self.trig_lane = 0
        self.record_no += 1
        self.state = "DROP" if self.settle or self.drop_elems else "PRE"

    def _change_fmt(self):
        """the element has another format than the record: the record ends without a result"""
        self._unsettled()
        # this clock is the first of the settling time
        self.settle = max(self.settle - 1, 0)
        # the next START copies the settings that belong to it
        self.state = "IDLE"

    def _write(self, s, elem, event, drop):
        self.event, self.written = False, None
        # `drop` and `stop` win over the element and the event
        if drop:
            self.state = "IDLE"
            self._unsettled()
        elif s.stop and self.state in ("DROP", "PRE", "ARMED", "POST") and not self.rec.roll:
            self._stop()
        clean = self._clean(elem)
        if self.live and elem and not self._frozen(s) and elem.fmt != self.fmt:
            self._change_fmt()
            clean = False
        if self.state == "DROP" and clean and elem:
            self.state = "PRE"
        if self.state in ("PRE", "ARMED", "POST") and elem and not self._frozen(s):
            self._write_element(elem)
        if self.state == "PRE" and self.length and not self.rec.roll:
            margin = TRIG_LATENCY if self.rules.margin else 0
            if self.length >= min(self.rec.pre + margin, capacity(self.rec.n, self.fmt)):
                self.state = "ARMED"
                # `arm` is a register: no event before the next clock
                return
        if self.state == "ARMED" and event:
            self.state, self.trig_got, self.event = "POST", True, True
            self.trig_idx, self.trig_lane = event.idx, event.lane
            base = event.idx if self.rules.end_from_trig_idx else self.last_idx
            self.end_idx = base + self.rec.post
            if self.rules.idx_modulo:
                self.end_idx &= IDX_MASK
            self.trig_written = self._at_or_past(self.last_idx, self.trig_idx)
            self.trig_time = self.clock
        if self.state == "POST" and (self._at_or_past(self.last_idx, self.end_idx) if self.rules.end_at_or_past
                                     else self.last_idx == self.end_idx):
            self.state = "ENDED"

    def _write_element(self, elem):
        for r, own in enumerate(self.owned):
            if own and own[0] == self.ring and own[1] != self.record_no:
                self.violations.append(f"clock {self.clock}: element written into the ring owned by reader {r}")
        self.fmt, self.written = elem.fmt, elem
        self.store.write(self.rec.n, self.ring, elem)
        self.length = min(self.length + 1, capacity(self.rec.n, elem.fmt))
        self.last_idx = elem.idx
        if self.trig_got and self._at_or_past(elem.idx, self.trig_idx):
            self.trig_written = True

    # ---- slot manager (section 4) ----------------------------------------------------------------
    def _manage(self, s, drop):
        """one clock of CHOOSE or APPLY. True = `start`"""
        self.record_done, self.done = False, [False, False]
        # a ring is free in the clock after its release
        owned = {own[0] for own in self.owned if own}
        # of the state before the operation of this clock; a START takes it back
        next_ring = [self._next_ring(s, r) for r in range(len(self.ports))]
        for r, p in enumerate(self.ports):
            if not p.want:                                      # release
                self.owned[r], p.grant = None, False
        if self.op is None:
            self.op = self._choose(s, drop, owned)
            self.next_ring = next_ring
            return False
        (op, *operands), self.op = self.op, None
        self.next_ring = [None, None] if op == "START" else next_ring
        {"FINISH": self._finish, "GRANT": self._grant, "START": self._start}[op](s, *operands)
        return op == "START"

    def _wants(self, r):
        """the `kind` of the reader's request as the manager sees it in CHOOSE, or None"""
        port = self.ports[r]
        return port.kind if port.want and not self.owned[r] else None

    def _choose(self, s, drop, owned):
        if self.state == "ENDED" and not drop:
            waiting = [r for r in (XY, HOST) if self._wants(r) not in (None, LIVE)]
            return "FINISH", waiting
        for r in (XY, HOST):
            ring = self._answer(s, r)
            if ring is not None:
                return "GRANT", r, ring
        if s.run and not s.stop and not self.hold and self.state == "IDLE" and not drop:
            ring = self._pick_ring(s, owned)
            if ring is not None:
                return "START", ring, Settings(**vars(s))       # ring and mode belong together
        return None

    def _answer(self, s, r):
        """ring that reader r can get now, "LIVE", or None"""
        kind = self._wants(r)
        if kind is None:
            return None
        if kind == LIVE:
            return "LIVE" if self.live else None
        if kind == NEWEST:
            return self.newest if self.valid[self.newest] else None
        return self.next_ring[r]

    def _next_ring(self, s, r):
        """ring that a NEXT request of reader r can get, or None"""
        newest, sel = self.newest if self.valid[self.newest] else None, self.ports[HOST].sel
        if self._held_for(s, r):
            if self.layout and self.layout[1] and self.rules.hold_sequence_sel:
                return sel if sel < self.count else None
            if self.rules.hold_ignores_fresh:
                return newest
        return newest if self.fresh[r] and self.rules.fresh else None

    def _pick_ring(self, s, owned):
        # a reader has it as LIVE if a new format ended its record
        if self.sequence_running:
            return None if self.count in owned and self.rules.sequence_ring_waits else self.count
        assert 1 <= s.n <= 4 if s.sequence else s.n in (0, 1), "n does not fit the mode"
        # the only ring still holds a record that nobody was given
        if s.n == 0 and not s.roll and self.unshown:
            return None
        if s.sequence or s.n == 0 or self.layout != (s.n, s.sequence):
            return None if owned else 0
        for ring in (1 - self.newest, self.newest):
            if ring not in owned:
                return ring
        return None

    def _alive(self, r):
        return self.ports[r].want or not self.rules.live_check_apply

    def _give(self, r, ring, info, record_no):
        p = self.ports[r]
        p.grant, p.info, self.done[r] = True, info, True
        self.owned[r] = (ring, record_no)

    def _finish(self, s, waiting):
        ring = self.ring
        self.record_done = True
        self.info[ring] = self.snapshot()
        self.valid[ring], self.newest = True, ring
        self.log.append(Record(self.info[ring], self.trig_idx if self.info[ring].triggered else None, self.last_idx,
                               self.clock))
        self.fresh = [True, True]
        self.unshown = self.rec.n == 0 and self.rules.unshown_waits
        for r in waiting:
            if self._alive(r):
                self.unshown = False
                self._give(r, ring, self.info[ring], self.record_no)
                self.fresh[r] = not self.rules.fresh_cleared_by_grant
        self.state = "IDLE"
        if self.rec.sequence:
            self.time[ring] = (self.trig_time - self.time_zero) % (1 << SEG_TIME_BITS) if ring else 0
            if ring == 0:
                self.time_zero = self.trig_time
            self.count = ring + 1
            if self.count == 1 << self.rec.n:
                self.sequence_running, self.hold = False, True
        elif self.rec.sweep == SINGLE_SWEEP:
            self.hold = True

    def _grant(self, s, r, ring):
        if not self._alive(r):
            return
        if ring == "LIVE":
            if self.live:
                self._give(r, self.ring, self.snapshot(), self.record_no)
            return
        self._give(r, ring, self.info[ring], None)
        self.unshown = False                                    # deep: there is no other ring
        # an older ring only in a held sequence: `fresh` is not read there
        if self.rules.fresh_cleared_by_grant:
            self.fresh[r] = False

    def _start(self, s, ring, chosen):
        # another layout or roll: the record is gone
        self.unshown = False
        if not self.sequence_running:
            layout = (chosen.n, chosen.sequence)
            if chosen.sequence or self.layout != layout:
                self.valid, self.count = [False] * RINGS, 0
                self.newest = 0 if chosen.sequence or chosen.n == 0 else 1
                self.fresh = [False, False]
            self.layout = layout
            self.sequence_running = chosen.sequence
            self.rec = chosen
        # the writer copies the lengths in the clock of `start`
        self.rec.pre, self.rec.post = s.pre, s.post
        if self.rules.start_clears_valid:
            self.valid[ring] = False
        if ring == self.newest and self.rules.overwrite_clears_fresh:
            self.fresh = [False, False]
        if ring == self.newest and self.rec.n == 1 and not self.rec.sequence and self.rules.start_clears_valid:
            self.newest = 1 - ring
        self.ring = ring


class HostReader:
    """Host read-out (section 7): window, zip, FIFO"""

    def __init__(self, rules, store, port):
        self.rules, self.store, self.port = rules, store, port
        self.state = "IDLE"                     # IDLE, ASK (want low for one clock), WAIT, OWNED
        self.info = None
        self.rows = (0, 1, 0)
        self.fifo, self.ready = deque(), False
        self.next_sample, self.group = 0, None

    def _clear(self):
        self.fifo.clear()
        self.ready, self.group = False, None

    def step(self, s, take, release, rewindow, arm_cmd, run_hold, pop):
        """`port` still has last clock's grant; what is assigned to `port` here is seen by the
        manager next clock"""
        word = self.fifo.popleft() if pop and self.fifo else None
        ends = arm_cmd and self.rules.release_at_arm or run_hold and self.rules.release_at_run_hold
        if release and self.state == "WAIT" and not self.rules.release_before_grant:
            release = False
        if take or release or ends:
            self._clear()
            self.port.want = False
            self.state = "ASK" if take else "IDLE"
            if take:
                self.rows = (s.win_offset, s.win_words, s.zip_m1)
        elif rewindow and self.state == "OWNED":
            self._clear()
            self.rows = (s.win_offset, s.win_words, s.zip_m1)
            self._place()
        elif self.state == "ASK":
            self.port.want, self.port.kind = True, LIVE if s.roll else NEXT
            self.state = "WAIT"
        elif self.state == "WAIT" and self.port.grant:
            self.info = self.port.info
            self.state = "OWNED"
            self._place()
        elif self.state == "OWNED":
            self._fetch()
            self.ready = self.ready or len(self.fifo) >= min(self.rows[1], READY_WORDS)
        self.port.sel = s.sel
        return word

    def _place(self):
        info, (offset, words, _) = self.info, self.rows
        trigger = info.ref
        if info.fmt != DUAL:
            trigger *= 2
        if info.fmt == SINGLE:
            full = 2 * words >= ring_samples(info.n, SINGLE)
            trigger += 1 if full and not self.rules.short_full_window else info.lane
        self.next_sample = (trigger + offset) % ring_samples(info.n, info.fmt)

    def _sample(self):
        """next sample of the window: a list with one entry per channel (SINGLE: one)"""
        channels = (0,) if self.info.fmt == SINGLE else (0, 1)
        got = [self.store.read(self.rules, self.info, self.next_sample, c) for c in channels]
        self.next_sample += 1
        return got

    def _push(self, low, high):
        self.fifo.append((low[0] & 0xFF | (high[0] & 0xFF) << 8, (low[1], high[1])))

    def _fetch(self):
        if len(self.fifo) > FIFO_WORDS - 2:
            return
        single, ratio = self.info.fmt == SINGLE, self.rows[2] + 1
        if ratio == 1:
            first = self._sample()
            self._push(first[0], self._sample()[0] if single else first[1])
            return
        if single and not self.rules.odd_zip:
            ratio = max(2, ratio & ~1)
        for _ in range(4):
            got = self._sample()
            if self.group is None:
                self.group = [0, got, got]
            count, high, low = self.group
            high = [max(a, b, key=lambda x: x[0]) for a, b in zip(high, got)]
            low = [min(a, b, key=lambda x: x[0]) for a, b in zip(low, got)]
            self.group = [count + 1, high, low]
            if count + 1 == ratio:
                self.group = None
                if single:
                    self._push(high[0], low[0])
                else:
                    self._push(*high)
                    self._push(*low)
                return


class XyReader:
    """XY's side of the take port (section 5): one record per frame, read from its oldest element.
    All XY rows (`xy_on`, `ch_enable`, `roll`) are copied at a frame toggle only (section 11)."""

    def __init__(self, rules, store, port):
        self.rules, self.store, self.port = rules, store, port
        # REST, ASK, WAIT, READ as docs/47 section 11; READ = CLEAR and DRAW of xy.py (`want` high)
        self.state = "REST"
        self.on, self.roll, self.ch_enable = False, False, 0b11     # the copied rows
        self.info, self.at = None, 0
        self.dots = []                          # tags and values of the record being read
        # finished records: (info, dots); an empty plane has no dots
        self.frames = []
        self.clears = 0                         # plane clears: one per record taken
        # the plane shown; the hidden plane holds a whole picture; the plane is on the screen
        self.front, self.complete, self.visible = 0, False, False

    def _copy(self, s):
        """a frame toggle in REST or WAIT: the settings, and a complete picture comes on the
        screen"""
        self.on, self.roll, self.ch_enable = s.xy_on, s.roll, s.ch_enable
        self.visible = bool(s.xy_on and (self.visible or self.complete))
        self.front, self.complete = self.front ^ self.complete, False

    def _finish(self, dots):
        self.frames.append((self.info, dots))
        self.port.want, self.state, self.complete = False, "REST", True

    def _clear(self):
        self.clears += 1
        self.state = "READ"

    def step(self, s, toggle):
        if self.state == "REST" and toggle:
            self._copy(s)
            self.state = "ASK" if self.on else "REST"
        elif self.state == "ASK":
            self.port.want, self.port.kind = True, LIVE if self.roll else NEWEST
            self.state = "WAIT"
        elif self.state == "WAIT" and self.port.grant:
            self.info, self.at, self.dots = self.port.info, 0, []
            self._clear()                       # also in the middle of a frame
        elif self.state == "WAIT" and toggle and self.rules.xy_asks_again:
            self.port.want = False
            self._copy(s)
            self.state = "ASK" if self.on else "REST"
        elif self.state == "READ":
            draws = self.info.fmt == DUAL and self.ch_enable == 0b11
            if not draws and self.rules.xy_empty_plane:
                self._finish([])
                return
            step = 1 if self.info.fmt == DUAL else 2            # one element
            sample = (self.info.start + self.at) * step
            self.dots.append(tuple(self.store.read(self.rules, self.info, sample, c) for c in (0, 1)))
            self.at += 1
            if self.at == self.info.length:
                self._finish(self.dots)


class Model:
    """Recorder, store, host read-out and XY together"""

    def __init__(self, rules=None, vectors=None, recorder=Recorder, host_reader=HostReader, xy_reader=XyReader):
        """vectors: see Recorder.vectors. The classes of the parts: the self-test gives faulty
        ones"""
        self.rules = rules or Rules()
        self.set = Settings()
        self.store = Store()
        self.ports = [SlotPort(), SlotPort()]
        self.rec = recorder(self.rules, self.store, self.ports)
        self.rec.vectors = vectors
        self.xy = xy_reader(self.rules, self.store, self.ports[XY])
        self.host = host_reader(self.rules, self.store, self.ports[HOST])

    def step(self, elem=None, event=None, arm=False, take=False, release=False, rewindow=False, pop=False,
             toggle=False, run_hold=False):
        """One clock. elem: Element or None. event: Event or None, at most one per rise of
        `Out.arm`. The other inputs are one-clock commands. `set.run` and `set.stop` are levels; the
        run/hold command is separate from them."""
        s = self.set
        lines = [(p.want, p.kind, p.sel) for p in self.ports]
        word = self.host.step(s, take, release, rewindow, arm, run_hold, pop)
        self.xy.step(s, toggle)
        # the manager sees what the readers drove before this clock
        after = [(p.want, p.kind, p.sel) for p in self.ports]
        for p, line in zip(self.ports, lines):
            p.want, p.kind, p.sel = line
        self.rec.step(s, elem, event, arm)
        for p, line in zip(self.ports, after):
            p.want, p.kind, p.sel = line
        return Out(self.rec.arm, self.rec.stopped, self.rec.count, self.rec.seg_time, self.host.ready,
                   word[0] if word else None, word[1] if word else None)
