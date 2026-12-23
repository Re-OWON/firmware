"""Executable model of the record and read-out contract (docs/47-record-contract.md).

Plain Python. One call of `Model.step()` is one core clock. The rules and the data path are written from the contract, with
sizes of their own. Three constants are imported from the design (so Amaranth has to be importable): SETTLE_CLOCKS of the
front end, Trigger.LATENCY and Trigger.AHEAD (sections 1 and 3). A wrong value there moves model and design together; the
benches of the front end and of the trigger check them.
The clock counts at the ports between the recorder's parts are the design's, too: one clock of CHOOSE and one of APPLY per
operation of the manager, `run`, `stop_req` and `restart` one clock later than the design gets them (section 4.2), and
the settling time that begins in the clock of a change of format. The self-test does not judge these clocks, only the
comparison of the port values (vectors.py) with the design does. The host reader's four samples per clock with zip are the
design's rate as well.

    m = Model()
    m.set.n, m.set.pre, m.set.post = 1, 100, 100      # settings; run and stop are levels
    m.set.run = True
    out = m.step(elem=Element(idx, DUAL, (ch1, ch2)))  # out.arm, out.ready, out.word, ...

Every rule that the self-test checks has a switch in `Rules`. The defaults are the contract. Switching one off gives the
faulty design that the rule prevents; selftest.py uses this to show that its rows can fail.

Next to each stored byte the model keeps a tag (idx, lane) that names the sample. Tags are not part of the contract.
They let a test compare by sample index and not only by an 8-bit value.
"""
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
# SETTLE_CLOCKS (imported above): settings write -> no old setting in the elements that follow; the front end exports it
FIFO_WORDS = 1024
READY_WORDS = 1000
XY, HOST = 0, 1                 # port numbers

Element = namedtuple("Element", "idx fmt lanes")        # lanes: 2 bytes (DUAL, SINGLE) or 4 bytes (PEAK)
Event = namedtuple("Event", "idx lane", defaults=(0,))
Record = namedtuple("Record", "info trig_idx last_idx clock")    # one line of Recorder.log
Info = namedtuple("Info", "start length ref triggered lane fmt n ring")
Out = namedtuple("Out", "arm stopped count seg_time ready word word_tags")


@dataclass
class Rules:
    """One switch per rule. True = the contract."""
    cut_start_written: bool = True      # a cut record starts at the oldest element really written
    cut_ref_fixed: bool = True          # ... and its `ref` does not move
    untriggered_ref_next: bool = True   # without a trigger, ref is the next position
    triggered_needs_element: bool = True   # `triggered` only after the trigger element is written
    end_from_trig_idx: bool = True      # end = trig.idx + post, not "post elements after the event"
    end_at_or_past: bool = True         # the end is "at or past", not "equal"
    idx_modulo: bool = True             # idx comparisons are modulo 2^17
    fmt_change_restarts: bool = True    # a change of fmt ends the record; the next START copies the settings again
    ring_wrap: bool = True              # readers wrap at the end of the ring
    margin: bool = True                 # arm at pre + TRIG_LATENCY
    lossless: bool = True               # nothing is dropped between records
    drop_after_restart: bool = True     # wait for the front end to settle after a restart
    run_off_drops: bool = True          # run 1 -> 0 without a stop request ends the record in flight: seg_count is final at once
    start_clears_valid: bool = True     # a ring being written is not a finished record
    overwrite_clears_fresh: bool = True    # an overwritten unread record is not "fresh" any more
    sequence_ring_waits: bool = True    # a running sequence does not write a ring again while a reader has it
    fresh: bool = True                  # NEXT at once if a record finished since the reader's last grant
    fresh_cleared_by_grant: bool = True    # ... and only once per record
    hold_seen_by_manager: bool = True   # hold is looked at in every clock, not only when `want` rises
    hold_ignores_fresh: bool = True     # while held, NEXT gives the newest record again
    hold_sequence_sel: bool = True      # held sequence: ring `sel`
    unshown_waits: bool = True          # a deep record waits until a reader was given the last one
    stop_drops_auto: bool = True        # stop request, normal mode: no trigger yet = dropped, also in the AUTO sweep
    stop_waits_for_finish: bool = True  # not "held" while a record that will finish is running
    stopped_after_finish: bool = True   # `stopped` only when no record in flight can still finish
    live_check_choose: bool = True      # look at `want` of this clock when an operation is chosen
    live_check_apply: bool = True       # ... and again when it is applied
    release_at_arm: bool = True         # the host lowers `want` on arm
    release_at_run_hold: bool = True    # ... and on run/hold
    release_before_grant: bool = True   # ... and a release also ends a request that is still waiting
    xy_asks_again: bool = True          # XY renews a waiting request at each frame toggle
    xy_on_at_toggle: bool = True        # `xy_on` is copied at a frame toggle only, like the other XY rows
    xy_draws_at_grant: bool = True      # XY clears and draws at the grant, also in the middle of a frame
    xy_empty_plane: bool = True         # SINGLE, PEAK or a channel off: clear the plane, no dot, release
    seg_time_without_request: bool = True  # segment time by `sel` alone
    odd_zip: bool = True                # SINGLE zip groups may have an odd number of samples
    short_full_window: bool = True      # full-ring SINGLE window one sample shorter


@dataclass
class Settings:
    """Rows written by the MCU. Copied at the start of each record, except run, stop and sel, which are levels."""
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


# ---- rows as the MCU computes them (section 7) -----------------------------------------------------------------------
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
    """The take port (section 5) and seg_sel. `grant` is a level here: its first clock is `done`, `info` is `record`"""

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
        """(signed value, tag) of one sample; `sample` counts samples per channel from ring position 0"""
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
        self.state = "IDLE"                     # IDLE, DROP, PRE, ARMED, POST, ENDED (waits for FINISH)
        self.rec = Settings()                   # settings of the record in flight
        self.ring = self.length = self.last_idx = 0
        self.fmt = None
        self.trig_got = self.trig_written = False
        self.trig_idx = self.trig_lane = self.end_idx = 0
        self.settle, self.drop_elems = 0, 0     # front end not clean yet: clocks, then elements
        self.record_no = 0                      # tells the live record's owner from an owner of an older record
        # slot manager
        self.op = None                          # operation chosen in the last clock: its strobe is 1 in this one
        self.valid, self.info = [False] * RINGS, [None] * RINGS
        self.newest, self.count = 1, 0
        self.hold = False
        self.layout = None                      # (n, sequence) of the last START
        self.sequence_running = False
        self.owned = [None, None]               # per reader: None or (ring, record_no)
        self.fresh = [False, False]
        self.unshown = False                    # a finished deep record that no reader has been given
        self.request = [(False, NEXT, 0)] * 2   # the readers' lines one clock ago
        self.held_at_rise = [False, False]
        # segment time
        self.time_zero, self.trig_time, self.time = 0, 0, [0] * RINGS
        self.run_q = self.stop_q = False
        # one-clock outputs, seen in the clock after they are set
        self.event = self.record_done = False
        self.done = [False, False]
        self.written = None                     # element at the store's write port
        self.seg_time = 0                       # of ring `sel`
        self.stopped = False
        self.vectors = None                     # vectors.PortVectors, if the port values are to be written to a file

    # ---- derived ---------------------------------------------------------------------------------------------------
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

    def _at_or_past(self, idx, mark):
        if not self.rules.idx_modulo:
            return idx >= mark
        return (idx - mark) & IDX_MASK < 1 << (IDX_BITS - 1)

    def snapshot(self):
        """record information of the record in flight as it is now"""
        cap = capacity(self.rec.n, self.fmt)
        after = self.last_idx + 1
        length = self.length
        triggered = self.trig_got and (self.trig_written or not self.rules.triggered_needs_element)
        if triggered:
            ref = self.trig_idx
        else:
            ref = after if self.rules.untriggered_ref_next else self.last_idx
        start = after - length
        if self.trig_got and not self.rules.cut_start_written:  # faulty: counted from the nominal end
            start = self.end_idx + 1 - length
        if self.trig_got and not self.rules.cut_ref_fixed:      # faulty: counted from the end that was written
            ref = self.last_idx - self.rec.post
        return Info(start % cap, length, ref % cap, triggered, self.trig_lane if triggered else 0, self.fmt,
                    self.rec.n, self.ring)

    # ---- one clock -------------------------------------------------------------------------------------------------
    def step(self, s, elem, event, arm_cmd):
        """All parts see the registers of the others as they are at the begin of the clock. So the manager comes before the
        writer, and a START takes effect after the writer has passed over this clock's element."""
        restart, drop = self._commands(s, arm_cmd)
        if self.vectors:
            self.vectors.clock(self, s, elem, event, restart, drop)
        self.seg_time = self._seg_time(self.ports[HOST].sel)
        self.stopped = self._stopped(s)
        start = self._manage(s, drop)
        self._write(s, elem, event, drop)
        if start:
            self._begin()
        self.request = [(p.want, p.kind, p.sel) for p in self.ports]
        self.run_q, self.stop_q = s.run, s.stop
        self.clock += 1

    def _seg_time(self, sel):
        """next value of `seg_time`"""
        if not self.rules.seg_time_without_request:
            host = self.owned[HOST]
            return self.time[sel] if host and host[0] == sel and sel < self.count else 0
        return self.time[sel] if sel < self.count else 0

    def _stopped(self, s):
        """next value of `stopped`. A roll record never finishes, so it does not hold the bit back"""
        if not self.rules.stopped_after_finish:                 # faulty: `hold` counts before the FINISH of an ended ring
            return self.hold or (s.stop and not self._will_finish())
        return (self.hold or s.stop) and not self._will_finish()

    # ---- commands (section 4, table) -------------------------------------------------------------------------------
    def _commands(self, s, arm_cmd):
        """what a command does to the manager; returns (restart, drop)"""
        restart = arm_cmd or (s.run and not self.run_q) or (self.stop_q and not s.stop)
        drop = restart or (self.rules.run_off_drops and self.run_q and not s.run and not s.stop)
        if self.op and (self.op[0] == "FINISH" and drop or self.op[0] == "START" and (drop or s.stop or not s.run)):
            self.op = None                                      # the design looks at the command in CHOOSE, one clock ago
        if restart:
            self.hold = self.unshown = False
            self.fresh = [False, False]
        if drop:
            self.sequence_running = False
        elif s.stop and self.sequence_running:
            self.sequence_running, self.hold = False, True
        return restart, drop

    # ---- writer (section 3) ----------------------------------------------------------------------------------------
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
        elif self.rec.n == 0:                                   # deep: ends at once with what was written
            self.state = "ENDED" if self.length else "IDLE"
        elif not self.trig_got and (self.rec.sweep != AUTO or self.rules.stop_drops_auto):
            self.state = "IDLE"                                 # with its trigger it finishes, `post` elements after it

    def _begin(self):
        """the clock of `start` is over: a record is in flight"""
        self.length, self.fmt = 0, None
        self.trig_got = self.trig_written = False
        self.trig_lane = 0
        self.record_no += 1
        self.state = "DROP" if self.settle or self.drop_elems else "PRE"

    def _write(self, s, elem, event, drop):
        self.event, self.written = False, None
        if drop:                                                # `drop` and `stop` win over the element and the event
            self.state = "IDLE"
            self._unsettled()
        elif s.stop and self.state in ("DROP", "PRE", "ARMED", "POST") and not self.rec.roll:
            self._stop()
        clean = self._clean(elem)
        if self.live and elem and not self._frozen(s) and elem.fmt != self.fmt:
            self._unsettled()                                   # change of format: the record ends without a result, and
            self.settle = max(self.settle - 1, 0)               # this clock is the first of the settling time
            if self.rules.fmt_change_restarts:
                self.state = "IDLE"                             # the next START copies the settings that belong to it
            else:                                               # faulty: starts again with the settings of the old format
                self.state, self.length, self.trig_got = "DROP", 0, False
            clean = False
        if self.state == "DROP" and clean and elem:
            self.state = "PRE"
        if self.state in ("PRE", "ARMED", "POST") and elem and not self._frozen(s):
            self._write_element(elem)
        if self.state == "PRE" and self.length and not self.rec.roll:
            margin = TRIG_LATENCY if self.rules.margin else 0
            if self.length >= min(self.rec.pre + margin, capacity(self.rec.n, self.fmt)):
                self.state = "ARMED"
                return                                          # `arm` is a register: no event before the next clock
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

    # ---- slot manager (section 4) ----------------------------------------------------------------------------------
    def _manage(self, s, drop):
        """one clock of CHOOSE or APPLY. True = `start`"""
        self.record_done, self.done = False, [False, False]
        owned = {own[0] for own in self.owned if own}           # a ring is free in the clock after its release
        for r, p in enumerate(self.ports):
            if not p.want:                                      # release
                self.owned[r], p.grant = None, False
            elif not self.request[r][0]:
                self.held_at_rise[r] = self._held(s)
        if self.op is None:
            self.op = self._choose(s, drop, owned)
            return False
        (op, *operands), self.op = self.op, None
        {"FINISH": self._finish, "GRANT": self._grant, "START": self._start}[op](s, *operands)
        return op == "START"

    def _wants(self, r):
        """the reader's request as the manager sees it in CHOOSE: (kind, sel) or None"""
        if not self.rules.live_check_choose:                    # faulty: only the lines of the clock before
            want, kind, sel = self.request[r]
        else:
            want, kind, sel = self.ports[r].want, self.ports[r].kind, self.ports[r].sel
        return (kind, sel) if want and not self.owned[r] else None

    def _choose(self, s, drop, owned):
        if self.state == "ENDED" and not drop:
            waiting = [r for r in (XY, HOST) if self._wants(r) and self._wants(r)[0] != LIVE]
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
        ask = self._wants(r)
        if ask is None:
            return None
        kind, sel = ask
        if kind == LIVE:
            return "LIVE" if self.live else None
        newest = self.newest if self.valid[self.newest] else None
        if kind == NEWEST:
            return newest
        held = self._held(s)
        if not self.rules.hold_seen_by_manager:                 # faulty: decided once, by the reader
            held = self.held_at_rise[r]
        if held:
            if self.layout and self.layout[1] and self.rules.hold_sequence_sel:
                return sel if sel < self.count else None
            if self.rules.hold_ignores_fresh:
                return newest
        return newest if self.fresh[r] and self.rules.fresh else None

    def _pick_ring(self, s, owned):
        if self.sequence_running:                               # a reader has it as LIVE if a new format ended its record
            return None if self.count in owned and self.rules.sequence_ring_waits else self.count
        assert 1 <= s.n <= 4 if s.sequence else s.n in (0, 1), "n does not fit the mode"
        if s.n == 0 and not s.roll and self.unshown:            # the only ring still holds a record that nobody was given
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
        if not self.rules.lossless:
            self.settle, self.drop_elems = 0, 35

    def _grant(self, s, r, ring):
        if not self._alive(r):
            return
        if ring == "LIVE":
            if self.live:
                self._give(r, self.ring, self.snapshot(), self.record_no)
            return
        self._give(r, ring, self.info[ring], None)
        self.unshown = False                                    # deep: there is no other ring
        if self.rules.fresh_cleared_by_grant:                   # an older ring only in a held sequence: `fresh` is not read there
            self.fresh[r] = False

    def _start(self, s, ring, chosen):
        self.unshown = False                                    # another layout or roll: the record is gone
        if not self.sequence_running:
            layout = (chosen.n, chosen.sequence)
            if chosen.sequence or self.layout != layout:
                self.valid, self.count = [False] * RINGS, 0
                self.newest = 0 if chosen.sequence or chosen.n == 0 else 1
                self.fresh = [False, False]
            self.layout = layout
            self.sequence_running = chosen.sequence
            self.rec = chosen
        self.rec.pre, self.rec.post = s.pre, s.post             # the writer copies the lengths in the clock of `start`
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
        """`port` still has last clock's grant; what is assigned to `port` here is seen by the manager next clock"""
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
        self.state = "REST"                     # REST, ASK, WAIT, HELD (only without xy_draws_at_grant), READ
        self.on, self.roll, self.ch_enable = False, False, 0b11     # the copied rows
        self.info, self.at = None, 0
        self.dots = []                          # tags and values of the record being read
        self.frames = []                        # finished records: (info, dots); an empty plane has no dots
        self.clears = 0                         # plane clears: one per record taken

    def _copy(self, s):
        self.on, self.roll, self.ch_enable = s.xy_on, s.roll, s.ch_enable

    def _clear(self):
        self.clears += 1
        self.state = "READ"

    def step(self, s, toggle):
        if not self.rules.xy_on_at_toggle and not s.xy_on:      # damaged: a look at `xy_on` in every clock
            self.port.want, self.state = False, "REST"
        elif self.state == "REST" and toggle:
            self._copy(s)
            self.state = "ASK" if self.on else "REST"
        elif self.state == "ASK":
            self.port.want, self.port.kind = True, LIVE if self.roll else NEWEST
            self.state = "WAIT"
        elif self.state == "WAIT" and self.port.grant:
            self.info, self.at, self.dots = self.port.info, 0, []
            if self.rules.xy_draws_at_grant:
                self._clear()
            else:
                self.state = "HELD"             # damaged: the ring is kept until the next frame toggle
        elif self.state == "WAIT" and toggle and self.rules.xy_asks_again:
            self.port.want = False
            self._copy(s)
            self.state = "ASK" if self.on else "REST"
        elif self.state == "HELD" and toggle:
            self._clear()
        elif self.state == "READ":
            draws = self.info.fmt == DUAL and self.ch_enable == 0b11
            if not draws and self.rules.xy_empty_plane:
                self.frames.append((self.info, []))
                self.port.want, self.state = False, "REST"
                return
            step = 1 if self.info.fmt == DUAL else 2            # one element
            sample = (self.info.start + self.at) * step
            self.dots.append(tuple(self.store.read(self.rules, self.info, sample, c) for c in (0, 1)))
            self.at += 1
            if self.at == self.info.length:
                self.frames.append((self.info, self.dots))
                self.port.want, self.state = False, "REST"


class Model:
    """Recorder, store, host read-out and XY together"""

    def __init__(self, rules=None, vectors=None):
        """vectors: see Recorder.vectors"""
        self.rules = rules or Rules()
        self.set = Settings()
        self.store = Store()
        self.ports = [SlotPort(), SlotPort()]
        self.rec = Recorder(self.rules, self.store, self.ports)
        self.rec.vectors = vectors
        self.xy = XyReader(self.rules, self.store, self.ports[XY])
        self.host = HostReader(self.rules, self.store, self.ports[HOST])

    def step(self, elem=None, event=None, arm=False, take=False, release=False, rewindow=False, pop=False,
             toggle=False, run_hold=False):
        """One clock. elem: Element or None. event: Event or None, at most one per rise of `Out.arm`. The other inputs
        are one-clock commands. `set.run` and `set.stop` are levels; the run/hold command is separate from them."""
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
