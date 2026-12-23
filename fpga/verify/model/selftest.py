#!/usr/bin/env python3
"""Self-test of record_model.py: one row per rule of docs/47-record-contract.md, section 10.1.

    python3 selftest.py            all rows
    python3 selftest.py -v         also show the check that finds each fault
    python3 selftest.py --vectors DIR [ROW ...]    write the port values of each clock to DIR/<row>.<n>.vec (vectors.py),
                                   one file per Bench of the row; without ROW all rows and the runs in PORT_RUNS

Each row runs once with the contract's rules and must pass. Then it runs again with each of its faults, a rule switched off
or a faulty part (FAULTY_PARTS), and must fail with the check that ROWS names; another check or any other exception is a bad
row, too. The runs in PORT_RUNS must pass; the random ones must reach every case in REACH. Last line:
RESULT model ok=<n> bad=<n>. The exit code is 0 only if bad = 0, the number of runs is as expected, and every fault belongs
to a row.
"""
import os
import random
import sys
from collections import Counter
from dataclasses import dataclass, fields

import vectors
from record_model import (AUTO, DUAL, ELEM_BYTES, HOST, IDX_MASK, LIVE, NEWEST, NEXT, NORMAL, PEAK, SETTLE_CLOCKS, SINGLE,
                          SINGLE_SWEEP, TRIG_AHEAD, TRIG_LATENCY, XY, Element, Event, HostReader, Model, Recorder, Rules, XyReader,
                          capacity, full_single_window, window_words)

EXPECTED_ROWS = 43              # rows with the contract's rules
EXPECTED_FAULTS = 44            # the same rows, each with a fault
EXPECTED_RUNS = 6               # PORT_RUNS


# elements between two records at one element per clock and without a waiting reader: CHOOSE and APPLY of the FINISH, then
# the same of the START
MAX_GAP = 4

vector_file = None              # with --vectors: returns the vectors.PortVectors for the next Bench


class CheckFailed(Exception):
    pass


def check(ok, text):
    if not ok:
        raise CheckFailed(text)


def byte(idx, lane):
    """test signal: neighbouring samples differ"""
    x = (idx * 4 + lane) * 0x9E3779B1 & 0xFFFFFFFF
    return x >> 13 & 0xFF


def signed(value):
    return value - 256 if value > 127 else value


class Bench:
    """A model with an element stream and a trigger. `behind`: distance from the newest delivered element back to the
    trigger element (-1 = the element that is still being formed). The event comes `wait` clocks after the rise of arm.
    In every row the trigger index of each finished record must be the one that the bench has sent, so rows may use it."""

    def __init__(self, design, fmt=DUAL, period=1, idx=1000, behind=2, wait=3, lane=0, fire=True, **settings):
        self.m = Model(design.rules, vector_file and vector_file(), design.recorder, design.host_reader, design.xy_reader)
        self.fmt, self.period, self.idx = fmt, period, idx
        self.behind, self.wait, self.lane, self.fire = behind, wait, lane, fire
        for name, value in settings.items():
            assert hasattr(self.m.set, name), name
            setattr(self.m.set, name, value)
        self.set, self.rec, self.host, self.xy = self.m.set, self.m.rec, self.m.host, self.m.xy
        self.clock = self.armed_for = 0
        self.fired = False
        self.events = []                # clocks
        self.sent = None                # last Event
        self.judged = 0                 # finished records whose trigger index was compared
        self.delivered = {}             # idx -> clock
        self.out = self.m.step()

    def step(self, **commands):
        elem = event = None
        if self.clock % self.period == self.period - 1:
            self.idx = self.idx + 1 & IDX_MASK
            elem = Element(self.idx, self.fmt, [byte(self.idx, k) for k in range(ELEM_BYTES[self.fmt])])
            self.delivered[self.idx] = self.clock
        if not self.out.arm:
            self.armed_for, self.fired = 0, False
        elif not self.fired:
            self.armed_for += 1
            # an event that is ahead cannot come in the clock of a delivery and still be early: wait for a free clock
            if self.fire and self.armed_for > self.wait and not (self.behind < 0 and elem):
                self.fired = True
                self.sent = event = Event(self.idx - self.behind & IDX_MASK, self.lane)
                self.events.append(self.clock)
        self.out = self.m.step(elem, event, **commands)
        self.clock += 1
        check(not self.rec.violations, "; ".join(self.rec.violations[:1]))
        for rec in self.rec.log[self.judged:]:      # its FINISH is before the next arm: the last event is its own
            self.judged += 1
            check(not rec.info.triggered or rec.trig_idx == self.sent.idx, "the record has the trigger index of the event")
        return self.out

    def run(self, clocks):
        for _ in range(clocks):
            self.step()

    def until(self, condition, limit, what):
        for _ in range(limit):
            if condition():
                return
            self.step()
        check(condition(), f"not within {limit} clocks: {what}")

    def finished(self, count, limit=3000):
        """run until `count` records have finished; returns the last one"""
        self.until(lambda: len(self.rec.log) >= count, limit, f"record {count} finishes")
        return self.rec.log[count - 1]

    def granted(self):
        return self.m.ports[HOST].grant and self.host.state == "OWNED"

    def take(self, limit=10):
        """take and wait for the grant; returns the record information"""
        self.step(take=True)
        self.until(self.granted, limit, "host request granted")
        return self.host.info

    def no_grant(self, clocks, what):
        for _ in range(clocks):
            self.step()
            check(not self.m.ports[HOST].grant, what)

    def words(self, count):
        """the first words of the window: [(value, tags)]"""
        self.until(lambda: self.out.ready, 4000, "ready")
        got = []
        for _ in range(8 * count + 100):
            out = self.step(pop=True)
            if out.word is not None:
                got.append((out.word, out.word_tags))
                if len(got) == count:
                    return got
        raise CheckFailed(f"only {len(got)} of {count} FIFO words")

    def samples(self, count):
        """[(value, (idx, lane))] of a window without zip: CH1 of a DUAL record, or SINGLE"""
        single = self.host.info.fmt == SINGLE
        got = []
        for word, tags in self.words((count + 1) // 2 if single else count):
            pair = [(signed(word & 0xFF), tags[0]), (signed(word >> 8), tags[1])]
            got += pair if single else pair[:1]
        return got[:count]


def check_record(rec, pre, post):
    """trigger and last element exact, at least `pre` elements before the trigger"""
    check(rec.info.triggered, "record has a trigger")
    after = rec.last_idx - rec.trig_idx & IDX_MASK
    check(after == post, f"{after} elements after the trigger, not {post}")
    before = rec.info.length - 1 - after
    check(before >= pre, f"{before} elements before the trigger, less than {pre}")


def check_sequence(samples, first, what, lane=0):
    """DUAL samples of one channel (lane 0 = CH1), consecutive elements from idx `first` on"""
    for k, (value, tag) in enumerate(samples):
        idx = first + k & IDX_MASK
        check(tag == (idx, lane), f"{what}: sample {k} is {tag}, not lane {lane} of element {idx}")
        check(value == signed(byte(idx, lane)), f"{what}: sample {k} has the wrong value")


def check_dots(dots, first, what):
    """XY dots of consecutive elements from idx `first` on: CH1 and CH2 of one element each"""
    for channel in (0, 1):
        check_sequence([dot[channel] for dot in dots], first, what, lane=channel)


def check_xy(b, rec, limit):
    """XY draws exactly the elements of the finished record"""
    seen = len(b.xy.frames)
    b.step(toggle=True)
    b.until(lambda: len(b.xy.frames) > seen, limit, "XY frame")
    info, dots = b.xy.frames[-1]
    check(info.length == rec.info.length, "XY has the length of the record")
    check_dots(dots, rec.last_idx + 1 - info.length, "XY")


# ---- faulty designs --------------------------------------------------------------------------------------------------
@dataclass(frozen=True)
class Design:
    """What a Bench runs. The defaults are the contract"""
    rules: Rules = Rules()
    recorder: type = Recorder
    host_reader: type = HostReader
    xy_reader: type = XyReader


class StartFromNominalEnd(Recorder):
    """the start of a cut record is counted from the end that it would have had"""
    def snapshot(self):
        info = super().snapshot()
        start = self.end_idx + 1 - self.length
        return info._replace(start=start % capacity(info.n, info.fmt)) if self.trig_got else info


class RefFromWrittenEnd(Recorder):
    """the trigger of a cut record is counted back from the end that was written"""
    def snapshot(self):
        info = super().snapshot()
        ref = self.last_idx - self.rec.post
        return info._replace(ref=ref % capacity(info.n, info.fmt)) if self.trig_got else info


class RefAtLastElement(Recorder):
    """without a trigger, `ref` is the last element and not the position after it"""
    def snapshot(self):
        info = super().snapshot()
        return info if info.triggered else info._replace(ref=self.last_idx % capacity(info.n, info.fmt))


class TriggeredWithEvent(Recorder):
    """`triggered` does not wait until the trigger element is written"""
    def snapshot(self):
        self.trig_written = self.trig_got
        return super().snapshot()


class FormatKeepsSettings(Recorder):
    """after a change of the format the writer goes on with the settings of the old one"""
    def _change_fmt(self):
        super()._change_fmt()
        self.state, self.length, self.trig_got = "DROP", 0, False


class LongGap(Recorder):
    """elements are dropped after each FINISH as after a restart"""
    def _finish(self, s, waiting):
        super()._finish(s, waiting)
        self.settle, self.drop_elems = 0, 4 * MAX_GAP


class StoppedBeforeFinish(Recorder):
    """`hold` alone sets `stopped`, also while an ended ring waits for its FINISH"""
    def _stopped(self, s):
        return self.hold or super()._stopped(s)


class HeldOnlyAtRise(Recorder):
    """a NEXT request looks at hold only in the clock in which `want` rises"""
    def __init__(self, *args):
        super().__init__(*args)
        self.wanted, self.held_at_rise = [False, False], [False, False]

    def _manage(self, s, drop):
        for r, port in enumerate(self.ports):
            if port.want and not self.wanted[r]:
                self.held_at_rise[r] = self._held(s)
            self.wanted[r] = port.want
        return super()._manage(s, drop)

    def _held_for(self, s, r):
        return self.held_at_rise[r]


class RequestOneClockLate(Recorder):
    """an operation is chosen from the request lines of the clock before"""
    def __init__(self, *args):
        super().__init__(*args)
        self.lines = self.lines_before = [(False, NEXT, 0)] * 2

    def _manage(self, s, drop):
        self.lines_before, self.lines = self.lines, [(p.want, p.kind, p.sel) for p in self.ports]
        return super()._manage(s, drop)

    def _wants(self, r):
        want, kind, sel = self.lines_before[r]
        return (kind, sel) if want and not self.owned[r] else None


class PeakLanesMixed(HostReader):
    """PEAK: the second half of CH1 and the first half of CH2 are exchanged"""
    def _sample(self):
        at, got = self.next_sample, super()._sample()
        if self.info.fmt != PEAK:
            return got
        other = self.store.read(self.rules, self.info, at ^ 1, at % 2)
        return [got[0], other] if at % 2 == 0 else [other, got[1]]


class RewindowKeepsZip(HostReader):
    """a rewindow takes the new offset and not the new zip ratio"""
    def step(self, s, take, release, rewindow, arm_cmd, run_hold, pop):
        ratio = self.rows[2]
        word = super().step(s, take, release, rewindow, arm_cmd, run_hold, pop)
        if rewindow and not take:
            self.rows = (*self.rows[:2], ratio)
        return word


class XyOnlyFirstChannel(XyReader):
    """both coordinates of a dot are CH1"""
    def step(self, s, toggle):
        super().step(s, toggle)
        self.dots[-1:] = [(dot[0], dot[0]) for dot in self.dots[-1:]]


class XyOffAtOnce(XyReader):
    """`xy_on` = 0 works in every clock and not only at a frame toggle"""
    def step(self, s, toggle):
        if s.xy_on:
            super().step(s, toggle)
        else:
            self.port.want, self.state = False, "REST"


class XyDrawsAtToggle(XyReader):
    """a granted record is kept until the next frame toggle and drawn then"""
    def step(self, s, toggle):
        if self.state != "HELD":
            super().step(s, toggle)
        elif toggle:
            super()._clear()

    def _clear(self):
        self.state = "HELD"


# name of the fault -> the part that has it. The other faults are the switches of Rules, by the name of the rule
FAULTY_PARTS = {
    "start_from_nominal_end": dict(recorder=StartFromNominalEnd),
    "ref_from_written_end": dict(recorder=RefFromWrittenEnd),
    "ref_at_last_element": dict(recorder=RefAtLastElement),
    "triggered_with_event": dict(recorder=TriggeredWithEvent),
    "format_keeps_settings": dict(recorder=FormatKeepsSettings),
    "long_gap": dict(recorder=LongGap),
    "stopped_before_finish": dict(recorder=StoppedBeforeFinish),
    "held_only_at_rise": dict(recorder=HeldOnlyAtRise),
    "request_one_clock_late": dict(recorder=RequestOneClockLate),
    "peak_lanes_mixed": dict(host_reader=PeakLanesMixed),
    "rewindow_keeps_zip": dict(host_reader=RewindowKeepsZip),
    "xy_only_first_channel": dict(xy_reader=XyOnlyFirstChannel),
    "xy_off_at_once": dict(xy_reader=XyOffAtOnce),
    "xy_draws_at_toggle": dict(xy_reader=XyDrawsAtToggle),
}


def faulty(name):
    return Design(**FAULTY_PARTS[name]) if name in FAULTY_PARTS else Design(Rules(**{name: False}))


# ---- rows ------------------------------------------------------------------------------------------------------------
def cut_record(design):
    """deep record stopped after its trigger: common part of the two rows below"""
    b = Bench(design, n=0, pre=50, post=3000, run=True, xy_on=True)
    b.until(lambda: b.rec.state == "POST", 300, "trigger")
    b.run(200)
    b.set.stop = True
    rec = b.finished(1, 10)
    check(rec.info.length < 400 and rec.info.triggered, "the record is cut after its trigger")
    return b, rec


def row_cut_record_xy(design):
    check_xy(*cut_record(design), 1000)


def row_cut_record_window(design):
    b, rec = cut_record(design)
    b.set.win_offset, b.set.win_words = -20, 40
    b.take()
    check_sequence(b.samples(40), rec.trig_idx - 20, "window")


def row_stop_before_trigger(design):
    b = Bench(design, n=0, pre=50, post=3000, run=True, fire=False)
    b.run(300)
    b.set.stop = True
    rec = b.finished(1, 10)
    check(not rec.info.triggered, "no trigger")
    b.set.win_offset, b.set.win_words = -10, 10
    b.take()
    check_sequence(b.samples(10), rec.last_idx - 9, "newest samples")


def row_stop_before_trigger_element(design):
    b = Bench(design, n=0, pre=5, post=300, run=True, period=16, behind=-1)
    b.until(lambda: b.rec.state == "POST", 2000, "trigger")
    b.set.stop = True
    rec = b.finished(1, 5)
    check(not rec.info.triggered, "the trigger element was never written: triggered = 0")
    check(rec.info.ref == (rec.last_idx + 1) % capacity(0, DUAL), "ref is the next position")


def row_event_ahead(design):
    for fmt in (DUAL, PEAK):
        b = Bench(design, fmt=fmt, period=8, behind=-1, pre=20, post=30, run=True)
        check_record(b.finished(1), 20, 30)


def row_xy_waits_in_roll(design):
    b = Bench(design, pre=10, post=10, run=True, xy_on=True, fire=False)
    b.step(toggle=True)
    b.run(200)
    check(b.xy.state == "WAIT", "XY waits, nothing has finished")
    b.set.roll = True
    b.step(arm=True)
    b.run(150)
    b.step(toggle=True)
    b.until(lambda: b.xy.frames, 2000, "XY frame in roll")
    info, dots = b.xy.frames[0]
    check(not info.triggered, "a roll record has no trigger")
    check_dots(dots, dots[0][0][1][0], "XY in roll")


def row_xy_on_in_read(design):
    """`xy_on` = 0 written in the middle of a record: read to its end, then XY rests at the next frame toggle for good"""
    b, rec = cut_record(design)
    b.step(toggle=True)
    b.until(lambda: b.xy.state == "READ", 20, "XY reads")
    b.run(5)
    b.set.xy_on = False
    b.run(1)
    check(b.xy.state == "READ" and b.m.ports[XY].want, "the write changes nothing while the record is read")
    b.until(lambda: b.xy.frames, 1000, "XY frame")
    info, dots = b.xy.frames[-1]
    check(len(dots) == rec.info.length, "the whole record is read")
    b.run(3)
    check(b.xy.state == "REST" and not b.m.ports[XY].want, "at the end of READ: rest, `want` low")
    b.step(toggle=True)
    b.run(30)
    check(b.xy.state == "REST" and not b.m.ports[XY].want, "after the toggle XY asks no more")
    check(b.rec.owned[XY] is None, "the ring is free")


def row_xy_on_waiting(design):
    """`xy_on` = 0 written while XY waits: `want` falls at the next frame toggle, not before"""
    b = Bench(design, pre=10, post=10, run=True, xy_on=True, fire=False)
    b.step(toggle=True)
    b.run(200)
    check(b.xy.state == "WAIT", "XY waits, nothing has finished")
    b.set.xy_on = False
    b.run(50)
    check(b.xy.state == "WAIT" and b.m.ports[XY].want, "the write changes nothing before the frame toggle")
    b.step(toggle=True)
    b.run(5)
    check(b.xy.state == "REST" and not b.m.ports[XY].want, "the renewal lowers `want` and XY asks no more")


def row_xy_draws_at_grant(design):
    """a record that finishes in the middle of a frame is cleared and drawn at once, without a frame toggle"""
    b = Bench(design, pre=10, post=10, run=True, xy_on=True, fire=False)
    b.step(toggle=True)
    b.run(200)
    check(b.xy.state == "WAIT", "XY waits, nothing has finished")
    b.fire = True
    b.until(lambda: b.xy.frames, 2000, "XY frame without a toggle")
    check(b.xy.clears == 1 and len(b.xy.frames[0][1]) == b.xy.frames[0][0].length, "cleared and drawn once")


def row_xy_empty_plane(design):
    """SINGLE, PEAK, DUAL with a channel off: the plane is cleared, no dot, the ring is released; DUAL, both on: dots"""
    for fmt, enable in ((SINGLE, 3), (PEAK, 3), (DUAL, 1), (DUAL, 2), (DUAL, 0), (DUAL, 3)):
        b = Bench(design, fmt=fmt, period=8, pre=20, post=30, run=True, xy_on=True, ch_enable=enable)
        rec = b.finished(1)
        b.step(toggle=True)
        b.until(lambda: b.xy.frames, 1000, f"XY frame, fmt {fmt}, enable {enable}")
        info, dots = b.xy.frames[0]
        check(info == rec.info and b.xy.clears == 1, "XY took the record and cleared the plane")
        if fmt == DUAL and enable == 3:
            check(len(dots) == info.length > 0, "both channels on: one dot per element")
        else:
            check(not dots, f"no dot (fmt {fmt}, enable {enable})")
        b.run(3)
        check(b.xy.state == "REST" and not b.m.ports[XY].want, "XY lowered `want`")
        check(b.rec.owned[XY] is None, "the ring is released")


def owned_record(design):
    b = Bench(design, pre=10, post=100, run=True)
    b.finished(1)
    b.fire = False
    b.set.win_offset, b.set.win_words = -5, 20
    b.take()
    b.words(5)
    return b


def check_released(b):
    b.run(3)
    port = b.m.ports[HOST]
    check(not port.want and not port.grant, "want and grant are low")
    check(b.rec.owned[HOST] is None, "the ring is free")
    check(not b.out.ready, "ready is low")
    for _ in range(20):
        check(b.step(pop=True).word is None, "no further FIFO word")


def row_release_at_arm(design):
    b = owned_record(design)
    b.step(arm=True)
    check_released(b)


def row_release_at_run_hold(design):
    b = owned_record(design)
    b.set.run = False
    b.step()
    check(b.granted(), "the level alone takes nothing away")
    b.step(run_hold=True)
    check_released(b)


def row_release_before_grant(design):
    b = Bench(design, pre=10, post=10, run=True, fire=False)
    b.step(take=True)
    b.run(100)
    b.step(release=True)
    b.run(2)
    b.fire = True
    before = len(b.rec.log)
    b.no_grant(300, "a released request gets no record")
    check(len(b.rec.log) > before, "a record finished meanwhile")


def one_read(design, **settings):
    """one record finished and read by the host, which has released it; the next record waits for its trigger"""
    b = Bench(design, **{"pre": 10, "post": 10, "run": True, **settings})
    b.finished(1)
    b.fire = False
    first = b.take()
    b.step(release=True)
    b.until(lambda: b.out.arm, 300, "next record armed")
    check(len(b.rec.log) == 1, "one record")
    return b, first


def row_fresh(design):
    b = Bench(design, pre=10, post=10, run=True)
    rec = b.finished(1)
    b.fire = False
    b.run(200)
    check(b.take() == rec.info, "the record that finished while the host was busy is given at once")


def row_fresh_once(design):
    b, _ = one_read(design)
    b.step(take=True)
    b.no_grant(300, "the same record is not given twice")
    b.fire = True
    b.until(b.granted, 300, "granted with the next FINISH")
    check(b.host.info == b.rec.log[1].info, "the second record")


def row_fresh_after_overwrite(design):
    b = Bench(design, pre=10, post=10, run=True)
    b.finished(1)
    first = b.take()
    b.finished(2)
    b.fire = False
    b.until(lambda: b.out.arm, 300, "third record armed")
    check(b.rec.ring != first.ring and len(b.rec.log) == 2, "the third record overwrites the second")
    b.step(take=True)
    b.no_grant(300, "no record is new")
    b.fire = True
    b.until(b.granted, 300, "granted with the next FINISH")
    check(b.host.info == b.rec.log[2].info, "the third record")


def row_fresh_other_ring_owned(design):
    """XY reads the first record for a long time, the host has asked for nothing yet. The third record has to overwrite the
    second, the newest one. Then no record is new: the host must not get the older ring that XY owns"""
    b = Bench(design, pre=3000, post=10, run=True, xy_on=True)
    b.step(toggle=True)
    b.until(lambda: b.out.arm, 4000, "first record armed")
    b.set.pre = 10
    b.finished(2, 300)
    b.fire = False
    b.until(lambda: b.out.arm, 300, "third record armed")
    check(b.xy.state == "READ" and b.xy.info == b.rec.log[0].info, "XY owns the first record")
    check(b.rec.ring == b.rec.log[1].info.ring, "the third record overwrites the second")
    b.step(take=True)
    b.no_grant(300, "no record is new")
    b.fire = True
    b.until(b.granted, 300, "granted with the next FINISH")
    check(b.host.info == b.rec.log[2].info and b.xy.state == "READ", "the third record, while XY still reads the first")


def row_start_clears_valid(design):
    b = Bench(design, n=0, pre=10, post=10, run=True, xy_on=True)
    b.finished(1)
    b.fire = False
    b.take()                                                    # a deep record waits until the last one was given
    b.step(release=True)
    b.until(lambda: b.out.arm, 300, "second record armed")
    b.step(toggle=True)
    b.run(300)
    check(b.xy.state == "WAIT", "the ring in flight is not a finished record")
    b.fire = True
    b.until(lambda: b.xy.frames, 2000, "XY frame")
    check(b.xy.frames[0][0] == b.rec.log[1].info, "the second record")


def row_next_stop_request(design):
    b, first = one_read(design)
    b.step(take=True)
    b.no_grant(100, "NEXT waits while the acquisition runs")
    b.set.stop = True
    b.until(b.granted, 10, "granted after the stop request")
    check(b.host.info == first and b.out.stopped, "the newest record, stopped")


def row_next_run_off(design):
    b, first = one_read(design)
    b.step(take=True)
    b.no_grant(100, "NEXT waits while the acquisition runs")
    b.set.run = False
    b.until(b.granted, 10, "granted after run 1 -> 0")
    check(b.host.info == first, "the newest record")


def row_next_want_in_hold(design):
    b, first = one_read(design)
    b.set.stop = True
    b.run(20)
    check(b.take() == first, "the newest record is given again while held")


def row_next_held_sequence(design):
    b = Bench(design, n=2, sequence=True, pre=10, post=10, run=True)
    b.finished(4)
    b.until(lambda: b.out.stopped, 10, "held")
    for sel in (2, 0, 3, 1):
        b.set.sel = sel
        check(b.take() == b.rec.log[sel].info, f"ring {sel} of the sequence")
    b = Bench(design, n=2, sequence=True, pre=10, post=10, run=True, sel=3)
    b.finished(2)
    b.set.stop = True
    b.run(10)
    check(b.out.count == 2 and b.out.stopped, "stopped with two rings")
    b.step(take=True)
    b.no_grant(100, "sel >= count waits")
    b.set.sel = 1
    b.until(b.granted, 10, "granted after sel is changed")
    check(b.host.info == b.rec.log[1].info, "ring 1")


def row_sequence_live_ring(design):
    """each reader takes a ring of a running sequence as LIVE. A change of the format ends that record, and the sequence
    waits for the ring. If the record finishes, the next ring begins although the reader keeps this one. The lines are
    driven by hand"""
    for reader in (XY, HOST):
        b = Bench(design, n=2, sequence=True, pre=10, post=10, run=True)
        port = b.m.ports[reader]

        def take_live(ring):
            b.until(lambda: b.rec.live and b.rec.ring == ring, 300, f"ring {ring} in flight")
            port.want, port.kind = True, LIVE
            b.until(lambda: port.grant, 10, "the record in flight")
            check(port.info.ring == ring, "the ring in flight")
        take_live(1)
        b.fmt = SINGLE
        b.run(200)
        check(b.rec.state == "IDLE" and b.out.count == 1, "no record while the reader has the ring")
        port.want = False
        b.finished(2)
        check(b.rec.log[1].info.ring == 1 and b.rec.log[1].info.fmt == SINGLE, "ring 1 written again after the release")
        take_live(2)
        b.finished(4)
        check(port.grant and b.out.count == 4, "ring 3 is recorded while the reader has ring 2")


def live_check(design):
    """a NEWEST request that is taken back after one clock and renewed as NEXT. The lines are driven by hand"""
    b, _ = one_read(design)
    b.run(5)
    port = b.m.ports[HOST]
    port.want, port.kind = True, NEWEST
    b.step()
    check(not port.grant, "not granted yet")
    port.want = False
    b.step()
    port.want, port.kind = True, NEXT
    for _ in range(50):
        b.step()
        check(not port.grant, "the NEXT request got the answer of the NEWEST request")


def row_live_check_choose(design):
    """without the rule CHOOSE takes the request of the clock before, in the clock in which `want` is low"""
    live_check(design)


def row_live_check_apply(design):
    """CHOOSE takes the request in its first clock, `want` is low in APPLY"""
    live_check(design)


def row_stop_wait(design):
    b = Bench(design, pre=10, post=500, run=True)
    b.finished(1)
    b.take()
    b.step(release=True)
    b.until(lambda: b.rec.state == "POST", 300, "second record has its trigger")
    b.set.stop = True
    b.step(take=True)
    b.no_grant(200, "waits for the record that will still finish")
    b.until(b.granted, 600, "granted with the FINISH")
    check(b.host.info == b.rec.log[1].info, "the second record")
    check(b.out.stopped, "stopped")


def row_stopped_after_finish(design):
    """`stopped` = 1 is final: no record finishes after it. A stop meets ring 1 when it has ended but waits for its FINISH,
    because the manager is busy with a grant; `lead` moves the host's request through that clock"""
    for lead in range(10):
        b = Bench(design, n=2, sequence=True, pre=10, post=20, run=True)
        b.finished(1)
        b.until(lambda: b.rec.state == "POST" and b.rec.end_idx - b.rec.last_idx == 12, 300, "ring 1 is about to end")
        b.run(lead)
        b.step(take=True)
        b.until(lambda: b.rec.state == "ENDED", 20, "ring 1 has ended")
        b.set.stop = True
        b.step()
        b.until(lambda: b.out.stopped, 10, "stopped")
        check(b.out.count == 2, f"request {lead} clocks later: stopped = 1 with seg_count = {b.out.count}, ring 1 is missing")
        b.run(20)
        check(b.out.stopped and b.out.count == 2 and len(b.rec.log) == 2, "nothing changes after stopped = 1")
    # a roll record never finishes: it stays in flight, frozen, and does not hold `stopped` back
    b = Bench(design, roll=True, run=True)
    b.run(200)
    check(b.rec.length and not b.out.stopped, "roll is running")
    b.set.stop = True
    b.until(lambda: b.out.stopped, 2, "a frozen roll record counts as stopped")
    last = b.rec.last_idx
    info = b.take()
    b.run(20)
    check(info.length and b.rec.last_idx == last and b.out.stopped, "the live record stays readable and does not grow")


def row_run_off_count(design):
    """run 1 -> 0 without a stop request, then a stop request in the next clock (the abandon form of the firmware). The run
    falls from 4 clocks before to 4 clocks after the first clock in which ring 1 shows `ended`. The record in flight is
    dropped, so the count is final at once: it is the same 8 clocks after the write, and at `stopped` (which a record
    that can still finish would hold back), and 40 clocks after. The ring is counted if and only if its FINISH was
    applied before the fall; both outcomes occur"""
    def start():
        b = Bench(design, n=2, sequence=True, pre=10, post=20, run=True)
        b.finished(1)
        b.until(lambda: b.rec.state == "POST" and b.rec.end_idx - b.rec.last_idx == 12, 300, "ring 1 is about to end")
        return b

    b = start()
    b.until(lambda: b.rec.state == "ENDED", 20, "ring 1 has ended")
    ended = b.clock - start().clock                             # clocks from the start to the first clock of `ended`
    counts = []
    for offset in range(-4, 5):
        b = start()
        b.run(ended + offset)
        finished = len(b.rec.log) == 2                          # ring 1 is in the table before the fall
        b.set.run = False
        b.step()
        b.set.stop = True
        b.step()
        b.until(lambda: b.out.stopped, 10, f"run off at {offset}: stopped")
        at_stopped = b.out.count
        check(at_stopped == (2 if finished else 1), f"run off at {offset}: seg_count {at_stopped} at `stopped`, ring 1 finished before: {finished}")
        b.run(8)
        check(b.out.count == at_stopped, f"run off at {offset}: seg_count {at_stopped} at `stopped`, {b.out.count} 8 clocks later")
        b.run(40)
        check(b.out.count == at_stopped, f"run off at {offset}: seg_count {at_stopped} at `stopped`, {b.out.count} later")
        counts.append(at_stopped)
    check(counts[0] == 1 and counts[-1] == 2, f"the ring is lost at the earliest and counted at the latest fall: {counts}")


def row_unshown_request(design):
    b = Bench(design, n=0, pre=10, post=10, run=True)
    rec = b.finished(1)
    b.run(500)                                                  # the host is busy, the trigger keeps firing
    check(len(b.rec.log) == 1, "the next deep record waits")
    check(b.take() == rec.info, "the host gets the record that finished while it was busy")
    b.run(200)
    check(len(b.rec.log) == 1, "the host owns the only ring")
    b.step(release=True)
    b.finished(2, 300)
    # nobody can be given a record any more: a restart and roll both end the waiting
    b.step(arm=True)
    b.finished(3, 300)
    b.set.roll = True
    b.until(lambda: b.rec.state == "PRE" and b.rec.length > 20, 300, "roll starts")


def row_unshown_stop(design):
    for stop, run in ((True, True), (False, False)):
        b = Bench(design, n=0, pre=100, post=1000, run=True)
        rec = b.finished(1)
        b.run(20)
        b.set.stop, b.set.run = stop, run
        b.run(20)
        check(len(b.rec.log) == 1, "no short record takes the place of the finished one")
        check(b.rec.valid[0] and b.take() == rec.info, "the finished record is still there after the stop")


def row_stop_auto(design):
    b = Bench(design, pre=10, post=100, sweep=AUTO, run=True)
    rec = b.finished(1)
    b.take()
    b.step(release=True)
    b.fire = False
    b.until(lambda: b.out.arm, 300, "second record armed")
    b.set.stop = True
    b.run(5)
    check(b.out.stopped, "a record without a trigger is dropped, also in the AUTO sweep")
    check(b.take() == rec.info, "the last finished record")
    b = Bench(design, pre=10, post=100, sweep=AUTO, run=True)
    b.until(lambda: b.rec.state == "POST", 300, "trigger")
    b.set.stop = True
    b.finished(1, 100 + TRIG_AHEAD)                             # one element per clock: the bound of the wait
    b.run(1)
    check(b.out.stopped, "stopped")


def row_odd_zip(design):
    for ratio in (3, 5):
        for lane, offset in ((0, -21), (1, -20), (1, -21)):
            b = Bench(design, fmt=SINGLE, lane=lane, pre=100, post=100, run=True,
                      win_offset=offset, win_words=10, zip_m1=ratio - 1)
            rec = b.finished(1)
            b.take()
            first = 2 * rec.trig_idx + lane + offset
            for k, (word, _) in enumerate(b.words(10)):
                group = [signed(byte(x >> 1, x & 1)) for x in range(first + k * ratio, first + (k + 1) * ratio)]
                got = signed(word & 0xFF), signed(word >> 8)
                check(got == (max(group), min(group)), f"ratio {ratio}, group {k}: {got}")


def row_window_two_channels(design):
    """DUAL and PEAK: which channel and which half of an element each byte of a FIFO word is, without zip and with a ratio
    of 3, first after the grant, then after a rewindow to another offset and the other ratio. The expected words come from
    the test signal and the index of the event alone"""
    words = 12
    for fmt, lanes in ((DUAL, 1), (PEAK, 2)):                   # lanes: samples per channel in one element
        for ratios in ((1, 3), (3, 1)):
            b = Bench(design, fmt=fmt, pre=100, post=100, run=True, win_words=words)
            b.finished(1)
            for ratio, offset in zip(ratios, (-21, 14)):
                b.set.win_offset, b.set.zip_m1 = offset, ratio - 1
                if ratio == ratios[0]:
                    b.take()
                else:
                    b.step(rewindow=True)
                samples = [[signed(byte(f // lanes, channel * lanes + f % lanes)) for channel in (0, 1)]
                           for f in range(b.sent.idx * lanes + offset, b.sent.idx * lanes + offset + words * ratio)]
                want = samples
                if ratio > 1:
                    groups = [list(zip(*samples[k:k + ratio])) for k in range(0, len(samples), ratio)]
                    want = [[pick(channel) for channel in group] for group in groups for pick in (max, min)]
                for k, (word, _) in enumerate(b.words(words)):
                    got = [signed(word & 0xFF), signed(word >> 8)]
                    check(got == want[k], f"fmt {fmt}, ratio {ratio}, offset {offset}: word {k} is {got}, not {want[k]}")


def row_lossless(design):
    b = Bench(design, pre=30, post=30, run=True)
    b.finished(5)
    for old, new in zip(b.rec.log, b.rec.log[1:]):
        lost = new.last_idx - new.info.length - old.last_idx & IDX_MASK
        check(lost <= MAX_GAP, f"{lost} elements lost between two records")


def row_drop_after_restart(design):
    for period in (1, 8, 100):
        b = Bench(design, period=period, pre=10, post=10, run=True)
        b.finished(1, 6000)
        count = len(b.rec.log)
        restart = b.clock
        b.step(arm=True)
        rec = b.finished(count + 1, 6000)
        first = rec.last_idx + 1 - rec.info.length
        formed_from = b.delivered[first] - period + 1           # first clock whose sample is in this element
        check(formed_from >= restart + SETTLE_CLOCKS, f"period {period}: an element with old settings in the record")
        check(formed_from <= restart + SETTLE_CLOCKS + 2 * period, f"period {period}: too much is dropped")


def row_margin(design):
    for behind in (0, TRIG_LATENCY):
        b = Bench(design, behind=behind, wait=0, pre=100, post=50, run=True)
        check_record(b.finished(1), 100, 50)


def row_fmt_change(design):
    b = Bench(design, pre=100, post=100, run=True, fire=False)
    b.until(lambda: b.out.arm, 400, "armed")
    b.run(20)
    b.set.pre, b.set.post, b.fmt, b.fire = 40, 50, SINGLE, True # the MCU writes the new lengths, then the new format comes
    change = b.idx + 1
    b.until(lambda: b.rec.log, 600, "record after the change of the format")
    rec = b.rec.log[0]
    check(rec.info.fmt == SINGLE, "the record has the new format")
    check(rec.last_idx - rec.info.length + 1 >= change, "no element from before the change")
    check_record(rec, 40, 50)


def row_small_post(design):
    b = Bench(design, behind=TRIG_LATENCY, pre=20, post=0, run=True, win_offset=-10, win_words=11)
    rec = b.finished(1, 300)
    check(rec.last_idx - rec.trig_idx <= TRIG_LATENCY, "at most TRIG_LATENCY elements late")
    b.take()
    check_sequence(b.samples(11), rec.trig_idx - 10, "window")


def row_idx_wrap(design):
    b = Bench(design, idx=IDX_MASK - 120, pre=20, post=60, run=True, xy_on=True)
    rec = b.finished(1, 2000)
    check(rec.trig_idx > rec.last_idx, "idx wraps between the trigger and the end")
    check_record(rec, 20, 60)
    check_xy(b, rec, 1000)


def row_ring_wrap(design):
    settings = dict(pre=20, post=20, run=True)
    probe = Bench(design, **settings).finished(1)
    first = probe.last_idx + 1 - probe.info.length
    b = Bench(design, idx=1000 + capacity(1, DUAL) - 1 - first, xy_on=True, win_offset=-20, win_words=40, **settings)
    rec = b.finished(1)
    b.fire = False
    check(rec.info.start == capacity(1, DUAL) - 1, "the record starts at the last position")
    check_xy(b, rec, 1000)
    b.take()
    check_sequence(b.samples(40), rec.trig_idx - 20, "window")


def row_segment_time(design):
    """clocks from the trigger of ring 0 to the trigger of ring `sel`, modulo 2^40"""
    b = Bench(design, n=2, sequence=True, pre=10, post=10, run=True)
    for k in range(4):
        b.wait = 10 + 37 * k
        if k == 2:                                              # ring 2 comes 2^40 clocks later: not seen in its time
            b.rec.clock += 1 << 40
        b.finished(k + 1)
    b.until(lambda: b.out.stopped, 10, "held")
    for sel in range(4):
        b.set.sel = sel
        b.run(2)
        check(b.out.seg_time == b.events[sel] - b.events[0], f"segment time {sel}: {b.out.seg_time}")
    b.set.sel = 4
    b.run(2)
    check(b.out.seg_time == 0, "sel >= count: 0")


def full_window(design, lane):
    """a window over the whole ring of a SINGLE record: (index of the trigger, all samples are in order)"""
    post, size = 8000, capacity(1, SINGLE)
    b = Bench(design, fmt=SINGLE, lane=lane, pre=size - post - 1, post=post, run=True)
    rec = b.finished(1, 40000)
    check(rec.info.length == size, "the ring is full")
    b.set.win_offset, count = full_single_window(1, post, b.m.rules)
    b.set.win_words = window_words(SINGLE, count)
    b.fire = False
    b.take()
    tags = [2 * idx + half for _, (idx, half) in b.samples(count)]
    return tags.index(2 * rec.trig_idx + lane), all(b - a == 1 for a, b in zip(tags, tags[1:]))


def row_full_single_window(design):
    (index0, whole0), (index1, whole1) = full_window(design, 0), full_window(design, 1)
    check(whole0 and whole1, "only samples of the record, in order")
    check(index0 == index1, f"the trigger is at sample {index0} or {index1}")


def row_full_single_window_off(design):
    """what the switch is for: without it the window has the full length and the trigger moves by one sample"""
    design = Design(Rules(short_full_window=False))
    (index0, whole0), (index1, whole1) = full_window(design, 0), full_window(design, 1)
    check(whole0 and whole1, "only samples of the record, in order")
    check(index1 - index0 == 1, f"the trigger is at sample {index0} or {index1}")


# row -> {fault: part of the text of the check that must find it}
ROWS = {
    row_sequence_live_ring: {"sequence_ring_waits": "element written into the ring owned by reader 0"},
    row_cut_record_xy: {"start_from_nominal_end": "XY: sample 0 is None", "xy_only_first_channel": "not lane 1 of element"},
    row_cut_record_window: {"ref_from_written_end": "window: sample 0 is None"},
    row_stop_before_trigger: {"ref_at_last_element": "newest samples: sample 0 is"},
    row_stop_before_trigger_element: {"triggered_with_event": "the trigger element was never written: triggered = 0"},
    row_event_ahead: {"end_from_trig_idx": "29 elements after the trigger, not 30"},
    row_xy_waits_in_roll: {"xy_asks_again": "XY frame in roll"},
    row_xy_on_in_read: {"xy_off_at_once": "the write changes nothing while the record is read"},
    row_xy_on_waiting: {"xy_off_at_once": "the write changes nothing before the frame toggle"},
    row_xy_draws_at_grant: {"xy_draws_at_toggle": "XY frame without a toggle"},
    row_xy_empty_plane: {"xy_empty_plane": "no dot (fmt 1, enable 3)"},
    row_release_at_arm: {"release_at_arm": "want and grant are low"},
    row_release_at_run_hold: {"release_at_run_hold": "want and grant are low"},
    row_release_before_grant: {"release_before_grant": "a released request gets no record"},
    row_fresh: {"fresh": "host request granted"},
    row_fresh_once: {"fresh_cleared_by_grant": "the same record is not given twice"},
    row_fresh_after_overwrite: {"overwrite_clears_fresh": "no record is new"},
    row_fresh_other_ring_owned: {"overwrite_clears_fresh": "no record is new"},
    row_start_clears_valid: {"start_clears_valid": "element written into the ring owned by reader 0"},
    row_next_stop_request: {"held_only_at_rise": "granted after the stop request"},
    row_next_run_off: {"held_only_at_rise": "granted after run 1 -> 0"},
    row_next_want_in_hold: {"hold_ignores_fresh": "host request granted"},
    row_next_held_sequence: {"hold_sequence_sel": "ring 2 of the sequence"},
    row_live_check_choose: {"request_one_clock_late": "the NEXT request got the answer of the NEWEST request"},
    row_live_check_apply: {"live_check_apply": "the NEXT request got the answer of the NEWEST request"},
    row_stop_wait: {"stop_waits_for_finish": "waits for the record that will still finish"},
    row_stopped_after_finish: {"stopped_before_finish": "stopped = 1 with seg_count = 1, ring 1 is missing"},
    row_run_off_count: {"run_off_drops": "seg_count 2 at `stopped`, ring 1 finished before: False"},
    row_unshown_request: {"unshown_waits": "the next deep record waits"},
    row_unshown_stop: {"unshown_waits": "no short record takes the place of the finished one"},
    row_stop_auto: {"stop_drops_auto": "a record without a trigger is dropped, also in the AUTO sweep"},
    row_odd_zip: {"odd_zip": "ratio 3, group 0"},
    row_window_two_channels: {"peak_lanes_mixed": "fmt 2, ratio 1, offset -21: word 0",
                              "rewindow_keeps_zip": "fmt 0, ratio 3, offset 14: word 0"},
    row_lossless: {"long_gap": "elements lost between two records"},
    row_drop_after_restart: {"drop_after_restart": "period 1: an element with old settings in the record"},
    row_margin: {"margin": "elements before the trigger, less than 100"},
    row_fmt_change: {"format_keeps_settings": "100 elements after the trigger, not 50"},
    row_small_post: {"end_at_or_past": "record 1 finishes"},
    row_idx_wrap: {"idx_modulo": "record 1 finishes"},
    row_ring_wrap: {"ring_wrap": "XY: sample 1 is None"},
    row_segment_time: {"seg_time_without_request": "segment time 1: 0"},
    row_full_single_window: {"short_full_window": "the trigger is at sample 16766 or 16767"},
    row_full_single_window_off: {},
}


# ---- runs of all commands and requests -----------------------------------------------------------------------------------
LAYOUTS = (dict(n=1), dict(n=2, sequence=True), dict(n=0), dict(n=0, roll=True))


def port_commands():
    """each command in each clock from 12 before to 12 after a FINISH, so also in CHOOSE and in the clocks of `start` and
    `finish`; then a new layout. The two readers wait for a record"""
    for layout, following in zip(LAYOUTS, LAYOUTS[1:] + LAYOUTS[:1]):
        for command in ("arm", "run_off", "stop", "run_off_stop"):
            b = Bench(Design(), pre=8, post=12, run=True, xy_on=True, **layout)
            for offset in range(-12, 13):
                b.step(arm=True)
                b.until(lambda: b.rec.state == "POST" or b.set.roll and b.rec.length > 60, 300, "record is about to end")
                b.step(take=True, toggle=True)
                b.run(offset + 12)
                if command == "arm":
                    b.step(arm=True)
                b.set.run, b.set.stop = "run_off" not in command, "stop" in command
                b.run(15)
                if b.set.roll and b.set.stop:                   # a frozen roll record does not look at the format
                    b.fmt = SINGLE if b.fmt == DUAL else DUAL
                b.run(15)
                for name, value in (dict(n=1, sequence=False, roll=False) | (following if offset % 2 else layout)).items():
                    setattr(b.set, name, value)
                b.run(10)                                       # the new layout without a command first
                b.set.run, b.set.stop = True, False
                b.run(60)


def port_restart():
    """a restart in the clock before, in, and after the clock of each `start` and `finish`, with and without readers that wait
    for the record, in a running and in a SINGLE sweep. The sequence has two rings, so `hold` is set in this clock, too"""
    for layout in (dict(n=1), dict(n=1, sequence=True), dict(n=0), dict(n=0, roll=True)):
        for strobe in ("START",) if "roll" in layout else ("START", "FINISH"):
            for sweep in (NORMAL, SINGLE_SWEEP):
                for waiting in (False, True):
                    b = Bench(Design(), pre=8, post=12, run=True, xy_on=True, sweep=sweep, **layout)
                    for late in (0, 1, 2) * 4:
                        b.step(release=True)
                        b.step(arm=True)
                        for _ in range(1 if "sequence" in layout else 0):    # go on to its second, last ring
                            b.until(lambda: b.rec.op and b.rec.op[0] == strobe, 400, strobe)
                            b.step()
                        if waiting:
                            b.step(take=True, toggle=True)
                        b.until(lambda: b.rec.op and b.rec.op[0] == strobe, 400, strobe)
                        b.run(late)                             # the design gets the restart one clock before the model
                        b.step(arm=True)
                        b.run(3)
                        b.step(take=True, toggle=True)          # what is new after the restart?
                        b.run(60)


def layout_name(settings):
    """the kind of a ring layout"""
    if settings.roll:
        return "roll"
    return "sequence" if settings.sequence else "deep" if settings.n == 0 else "two rings"


# what each random run must reach, each case at least MIN_REACH times
MIN_REACH = 2
REACH = ("START roll", "START sequence", "START deep", "START two rings", "FINISH sequence", "FINISH deep", "FINISH two rings",
         "FINISH with a waiting reader", "GRANT xy NEWEST", "GRANT xy LIVE", "GRANT host NEXT", "GRANT host LIVE",
         "START cancelled by a command", "FINISH cancelled by a command", "both readers own a ring", "restart in IDLE",
         "restart in DROP", "restart in PRE", "restart in ARMED", "restart in POST")


def reached(b, command):
    """one clock of a random run; returns the cases of REACH in it"""
    rec, s = b.rec, b.set
    op, *operands = rec.op or (None,)
    kinds = [port.kind for port in b.m.ports]
    state, record_no, layout = rec.state, rec.record_no, layout_name(rec.rec)
    restart = command.get("arm") or s.run and not rec.run_q or rec.stop_q and not s.stop
    b.step(**command)
    cases = [f"restart in {state}"] if restart else []
    if op == "START":
        cases.append(f"START {layout_name(rec.rec)}" if rec.record_no > record_no else "START cancelled by a command")
    elif op == "FINISH":
        cases.append(f"FINISH {layout}" if rec.record_done else "FINISH cancelled by a command")
        if rec.record_done and any(rec.done):
            cases.append("FINISH with a waiting reader")
    elif op == "GRANT" and rec.done[operands[0]]:
        cases.append(f"GRANT {('xy', 'host')[operands[0]]} {kinds[operands[0]]}")
    if all(rec.owned):
        cases.append("both readers own a ring")
    return cases


def port_random(seed, clocks=20000):
    """commands, settings, requests and changes of the format at random clocks. A restart comes more often while a record has
    its trigger, and in the clock of a START or FINISH: these are short. Off, stop and a silent trigger last a shorter time"""
    cases = Counter()
    rnd = random.Random(seed)
    b = Bench(Design(), pre=8, post=12, run=True, xy_on=True)
    s, wait = b.set, 0
    for _ in range(clocks):
        b.fire = b.fire if rnd.randrange(400 if b.fire else 100) else not b.fire
        command = {}
        if wait:
            wait -= 1
        else:
            wait = rnd.choice((1, 2, 3, 5, 10, 20, 40, 100))
            action = rnd.choice(("take", "take", "release", "toggle", "toggle", "sel", "sel", "arm", "run", "stop", "layout", "lengths",
                                 "stream", "fmt"))
            if not (s.run and not s.stop) and rnd.randrange(4) == 0:
                s.run, s.stop = True, False                     # so that records finish
            elif action in ("take", "release", "toggle", "arm"):
                command[action] = True
            elif action == "sel":
                s.sel = rnd.randrange(16) if rnd.randrange(4) == 0 else rnd.randrange(4)
            elif action == "run":
                s.run = not s.run or rnd.randrange(3) == 0
            elif action == "stop":
                s.stop = not s.stop and rnd.randrange(2) == 0
            elif action == "layout":
                s.n, s.sequence, s.roll = rnd.choice(((1, 0, 0), (1, 0, 0), (0, 0, 0), (0, 0, 0), (0, 0, 1), (1, 0, 1),
                                                      (1, 1, 0), (2, 1, 0), (4, 1, 0)))
                s.sweep = rnd.randrange(3)
            elif action == "lengths":
                s.pre, s.post = rnd.randrange(60), rnd.randrange(TRIG_LATENCY, 60)
            elif action == "stream":
                b.period, b.wait = rnd.choice((1, 1, 2, 7)), rnd.randrange(12)
                b.behind = rnd.randrange(-TRIG_AHEAD if b.period > 1 else 0, TRIG_LATENCY // b.period + 1)
                b.lane = rnd.randrange(2)
            elif rnd.randrange(3) == 0:
                b.fmt = rnd.choice((DUAL, SINGLE, PEAK))
        if b.rec.state == "POST" and not rnd.randrange(200) or b.rec.op and b.rec.op[0] != "GRANT" and not rnd.randrange(8):
            command["arm"] = True
        cases.update(reached(b, command))
    missed = [f"{case} ({cases[case]})" for case in REACH if cases[case] < MIN_REACH]
    check(not missed, f"seed {seed} reaches less than {MIN_REACH} times: {', '.join(missed)}")


PORT_RUNS = {"port_commands": port_commands, "port_restart": port_restart,
             **{f"port_random_{k}": lambda k=k: port_random(k) for k in range(4)}}


def write_vectors(folder, names):
    """the rows with the contract's rules, each Bench with a file of its own"""
    global vector_file
    runs = {row.__name__[4:]: lambda row=row: row(Design()) for row in ROWS} | PORT_RUNS
    unknown = [name for name in names if name not in runs]
    if unknown:
        print(f"no such row: {' '.join(unknown)}; known: {' '.join(runs)}")
        return 2
    os.makedirs(folder, exist_ok=True)
    total = 0
    for name in names or runs:
        files = []

        def vector_file():
            files.append(vectors.PortVectors(os.path.join(folder, f"{name}.{len(files)}.vec")))
            return files[-1]
        runs[name]()
        for f in files:
            f.close()
            total += f.number
        print(f"{name}: {len(files)} files, {sum(f.number for f in files)} clocks")
    print(f"RESULT vectors clocks={total}")
    return 0


def attempt(row, *design):
    """None = passed, else (kind, text)"""
    try:
        row(*design)
    except CheckFailed as e:
        return "check", str(e)
    except Exception as e:                                      # a crash is never the expected failure
        return "crash", f"{type(e).__name__}: {e}"
    return None


def main():
    if sys.argv[1:2] == ["--vectors"]:
        if len(sys.argv) < 3:
            print(__doc__)
            return 2
        return write_vectors(sys.argv[2], sys.argv[3:])
    verbose = "-v" in sys.argv[1:]
    ok = bad = faults = 0

    def count(good, text):
        nonlocal ok, bad
        ok, bad = ok + good, bad + (not good)
        if not good or text.startswith("ok "):
            print(text if good else f"BAD {text.removeprefix('ok  ')}")

    for row, needed in ROWS.items():
        name = row.__name__[4:]
        result = attempt(row, Design())
        count(result is None, f"ok  {name}" + (f": {result[0]}: {result[1]}" if result else ""))
        for fault, expected in needed.items():
            faults += 1
            result = attempt(row, faulty(fault))
            found = result is not None and result[0] == "check" and expected in result[1]
            text = f"{name} with fault {fault}: " + (f"{result[0]}: {result[1]}" if result else "still passes")
            count(found, text)
            if verbose and found:
                print(f"      {text}")
    for name, run in PORT_RUNS.items():
        result = attempt(run)
        count(result is None, f"ok  {name}" + (f": {result[0]}: {result[1]}" if result else ""))
    ran, expected = (len(ROWS), faults, len(PORT_RUNS)), (EXPECTED_ROWS, EXPECTED_FAULTS, EXPECTED_RUNS)
    if ran != expected:
        bad += 1
        print(f"BAD rows, faults, port runs: {ran}, expected {expected}")
    unused = {f.name for f in fields(Rules)} | set(FAULTY_PARTS)
    unused -= {fault for needed in ROWS.values() for fault in needed}
    if unused:
        bad += 1
        print(f"BAD faults without a row: {', '.join(sorted(unused))}")
    print(f"RESULT model ok={ok} bad={bad}")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
