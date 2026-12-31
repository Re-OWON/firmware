# Trigger (spec docs/developer/33-trigger.md): finds the trigger event of the selected type in the raw
# sample stream and reports it to the recorder, one event per rise of `arm`, with the element index
# of the beat that holds it (docs/31 section 2). Also here: the running means, the auto trigger, the
# holdoff. The stages and the settling of the settings: at the class Trigger. Clock domain: core.
# Verification: fpga/scope/verify/trigger/.
from amaranth.hdl import *
from amaranth.lib import data, enum, wiring
from amaranth.lib.wiring import In, Out

from .iface import *
from common.eg4 import down_counter
from .frontend import REC_D
from .trigser import SerialTrigger


def sat(v):
    """a signed 9-bit sum limited to -128 .. 127"""
    assert v.shape() == signed(9), v.shape()
    return Mux(v[8] ^ v[7], Mux(v[8], -128, 127), v[0:8])


def delay(m, value, clocks, name):
    """value, `clocks` clocks later"""
    for n in range(clocks):
        stage = Signal(value.shape(), name=f"{name}_{n + 1}")
        m.d.sync += stage.eq(value)
        value = stage
    return value


# settings of the trigger block, handed over by the facade. Each setting is declared here and
# nowhere else: the register table (rows_*.py) names the field and takes its width, sign and place
# from this struct
class TriggerSettings(data.Struct):
    trig_source: 1
    trig_slope: 1
    trig_sweep: 2
    trig_level_mode: 2
    trig_hi_ch1: signed(8)
    trig_lo_ch1: signed(8)
    trig_hi_ch2: signed(8)
    trig_lo_ch2: signed(8)
    ch_enable: 2
    trig_type: 6
    trig_time: 32
    trig_holdoff: 32
    ser_pattern: 64
    ser_mask: 64
    ser_cfg: 15


# status of the trigger block, read by the facade: the fields of the read rows. The register table
# (rows_*.py) names the fields and takes width and sign from this struct
class TriggerStatus(data.Struct):
    trig_seen: 1
    trig_mean_ch1: signed(16)
    trig_mean_ch2: signed(16)


class TrigSweep(enum.Enum, shape=2):
    """codes of `trig_sweep`. The trigger tells only AUTO from the rest; the recorder stops after one record in SINGLE. The code
    3 is reserved, it acts as NORMAL here"""
    AUTO = 0
    NORMAL = 1
    SINGLE = 2


class TrigLevelMode(enum.Enum, shape=2):
    """codes of `trig_level_mode`; 2 and 3 are reserved, they act as ABSOLUTE"""
    ABSOLUTE = 0
    # the levels are offsets from the running mean of their channel
    RELATIVE = 1


class TrigType(enum.Enum, shape=3):
    """the trigger types of the `type` field (docs/33); the code 7 is reserved: no signal event"""
    EDGE = 0
    PULSE = 1
    TIMEOUT = 2
    RUNT = 3
    SLOPE = 4
    WINDOW = 5
    SERIAL = 6


# packed settings row, sub-fields from bit 0 up (Row.packed in the register table); viewed with
# data.View(TrigTypeRow, value) at the use
class TrigTypeRow(data.Struct):
    type: 3
    cond: 1
    # the LevelQualifier below: the top level feeds the port `qualifier` from these two bits
    qual_on: 1
    qual_low: 1


# level qualifier of the edge type (docs/developer/33-trigger.md, "Level qualifier"): `on`, and `low` = the
# level the other channel must have (0 = high, 1 = low)
class LevelQualifier(data.Struct):
    on: 1
    low: 1


# Stages, one register between each (a beat = the one or two samples of a clock; SINGLE has two,
# DUAL and packed SINGLE the same one twice):
#   1 samples    the samples of the source channel
#   2 zones      each sample against the thresholds: high, low, inside the inner band
#   3 qualifier  the state after each sample and the event of the selected type
#   4 wait       one more clock: the serial engine (trigser.py) answers one clock after stage 3
#   5 merge      qualifier or serial engine, with the index of its beat
#   6 event      armed, not yet fired, holdoff over; or a forced event
# Settings: a write to a trigger row other than the four thresholds pulses `restart`. The rows reach their stages at different
# clocks, so the qualifier and the serial engine are blanked until all of them have settled: no
# event, and no time is measured from there. The last blanked beat is the restart beat, it enters
# SETTLE clocks after the write and is the first one judged by the new settings alone. It takes up
# the state of the signal: on an idle line the time of the timeout type starts there. Events and the
# times of the other types begin with the beat after it. The write also ends a running holdoff
# (docs/33 section 2).
# A write to a threshold row pulses `thresholds_written` and restarts nothing: the holdoff and every
# running time go on. All thresholds reach stage 2 in the same clock, so only one beat, the first one
# compared with the new value, can change its state by the write alone. It is the beat `moved`, it
# enters SETTLE clocks after the write. A change of the state there is no event, no pulse, runt or
# slope is timed from it, and it drops a running serial frame.
# Relative levels: a new running mean moves the thresholds without blanking, as blanking would cut every longer time measurement. If a constant
# signal lies between the old and the new threshold its state changes, and that can give an event
# with no edge in the record.
class Trigger(wiring.Component):
    LATENCY = 6                         # clocks from a raw beat to its event = the stages above
    # most elements by which the event's idx leads the newest rec element: the one that is still
    # being formed. The one before it is delivered (assert on REC_D below)
    AHEAD = 1
    # the restart beat enters this many clocks after a settings write
    SETTLE = 2
    # clocks from a beat's entry to stage 3, where the qualifier and the serial engine see it
    BEAT_TO_STAGE3 = 2
    # the inner band starts this many codes inside the thresholds (runt, window)
    RUNT_DEPTH = 4
    # blocks of 2^mean_bits clocks with a mean each after a change of the front end: 0.40 s, the
    # time the input takes to settle with the attenuator relay (RELAY_SETTLE_MS in
    # mcu/fpgamap/src/acquire/cold.rs). Fewer blocks: the first long mean holds a part of the move
    SETTLE_BLOCKS = 12
    # log2 of the blocks of one long mean: 2^25 clocks = 0.27 s
    LONG_BITS = 3

    def __init__(self, tick_bits=20, timeout_bits=26, mean_bits=22):
        # auto tick 2^20 clocks (8.39 ms), auto timeout 2^26 (0.537 s, counted in ticks), mean
        # block 2^22 (33.6 ms); smaller only in the testbench
        assert tick_bits <= min(mean_bits, timeout_bits)
        # an element leaves the front end REC_D + 1 clocks after its last raw beat; the event must
        # not come before it
        assert self.LATENCY >= REC_D + 1
        # The record writer takes LATENCY and AHEAD from this class: it arms with `pre` + LATENCY
        # elements and compares trig.idx with the stream on the low bits that cover both bounds (the
        # assert at `near` in record_writer.py)
        assert 0 < self.RUNT_DEPTH < 128    # threshold +- RUNT_DEPTH fits the 9 bits of sat()
        self.tick_bits, self.timeout_bits, self.mean_bits = tick_bits, timeout_bits, mean_bits
        super().__init__({
            "raw": In(RawStream),
            "trig": Out(TriggerPort),
            "debug": Out(TriggerDebug),
            "settings": In(TriggerSettings),
            "qualifier": In(LevelQualifier),
            # a trigger row was written: a threshold row, or another one. High in the first clock of
            # its new value
            "thresholds_written": In(1),
            "restart": In(1),
            # a setting that moves the input got another value; one clock
            "front_end_changed": In(1),
            "cmd": In(Commands),
            "timebase": In(mean_bits),             # free-running clock count (top.py)
            "status": Out(TriggerStatus),
        })

    def elaborate(self, platform):
        m = Module()
        beat = self.raw.beat
        mean = self._means(m, {"a": beat.lane[0].as_signed(), "b": beat.lane[1].as_signed()})
        # the restart 1 .. SETTLE + BEAT_TO_STAGE3 clocks ago; the last = with the restart beat at
        # stage 3
        restarts = Signal(self.SETTLE + self.BEAT_TO_STAGE3)
        m.d.sync += restarts.eq(Cat(self.restart, restarts[:-1]))
        # stage 3 holds a beat that enters up to SETTLE clocks after the write
        settling = restarts.any()
        # the same for a write of a threshold; the last = with the first beat judged by it at stage 3
        threshold_writes = Signal(self.SETTLE + self.BEAT_TO_STAGE3)
        m.d.sync += threshold_writes.eq(Cat(self.thresholds_written, threshold_writes[:-1]))
        moved = threshold_writes[-1]
        samples, clock_sample = self._samples(m, self.settings.trig_source)
        zones, clock_zone = self._zones(m, samples, clock_sample, mean)
        # a fired timeout ends its idle stay one clock after the event's decision (a register), and
        # the up to 4 later beats on the way are removed with it; an idle stay that is due within
        # them is lost too, which needs a time of 0 or 1 clocks (the shortest time the firmware
        # writes, 2 clocks, loses nothing)
        consumed = Signal(name="timeout_consumed")
        event, lane, serial_in, is_timeout = self._qualifier(m, zones, settling, moved, consumed)
        other_high, other_high_before = self._other_level(m, clock_zone)
        level_wrong = self._level_qualifier(m, other_high)
        serial_hit = self._serial(m, serial_in, other_high, other_high_before, settling, moved)
        # valid with `event`: it can come from the write of a threshold alone. A due timeout cannot:
        # the line stayed idle under the old and the new thresholds
        by_write = Signal(name="event_by_write")
        m.d.sync += by_write.eq(moved & ~is_timeout)
        merged, merged_lane = self._merge(m, event & ~level_wrong & ~by_write, lane, serial_hit, consumed)
        force = self._auto(m, merged, is_timeout)
        self._event(m, merged, merged_lane, force, consumed, restarts[-1], is_timeout)
        m.d.comb += [self.status.trig_mean_ch1.eq(mean["a"]), self.status.trig_mean_ch2.eq(mean["b"])]
        return m

    def _means(self, m, group):
        """running mean per channel: 8 integer and 8 fractional bits. Long: over 2^LONG_BITS blocks of
        2^mean_bits clocks. For SETTLE_BLOCKS blocks after a change of the front end: over each
        block, as the input moves and a trigger armed after the move needs the new mean"""
        nb = self.mean_bits
        period = self.timebase
        # period_end = (period == 0), the first clock of a block, as a register. The compare is made
        # ahead in two halves: low_top = the low half is all ones now, high_top = the high half is
        # (it moves only when the low half wraps), at_top = period_end comes with the next clock
        h = nb // 2
        # period[0:h] all ones (registered from "== all ones - 1")
        low_top = Signal()
        high_top = Signal(name="mean_high_top")
        at_top = low_top & high_top
        period_end = Signal(init=1)          # power-up period = 0
        m.d.sync += [low_top.eq(period[0:h] == (1 << h) - 2),
                     high_top.eq(period[h:nb] == (1 << (nb - h)) - 1),
                     period_end.eq(at_top)]
        # The mode and the count step only at a block's end. A change waits until then
        # (change_waits) and is judged one clock ahead like period_end (change_seen); one that comes
        # in between waits for the next end
        settling = Signal(init=1, name="mean_settling")
        blocks_left = Signal(range(max(self.SETTLE_BLOCKS, 1 << self.LONG_BITS)), init=self.SETTLE_BLOCKS - 1,
                             name="mean_blocks_left")
        change_waits = Signal(name="mean_change_waits")
        change_seen = Signal(name="mean_change_seen")
        m.d.sync += [change_waits.eq((change_waits & ~change_seen) | self.front_end_changed),
                     change_seen.eq(at_top & change_waits)]
        with m.If(change_seen):
            m.d.sync += [settling.eq(1), blocks_left.eq(self.SETTLE_BLOCKS - 1)]
        with m.Elif(period_end):
            m.d.sync += blocks_left.eq(blocks_left - 1)
            with m.If(blocks_left == 0):
                m.d.sync += [settling.eq(0), blocks_left.eq((1 << self.LONG_BITS) - 1)]
        # sum_end: the sums start again; mean_load: the means take them. Both are registers in the
        # clock of period_end, as they drive the Mux of both sums and the enable of both means. A
        # long sum with a change in it is dropped; a settling block is taken also then, so a row
        # written all the time (a turned knob) does not stop the mean
        sum_end = Signal(init=1, name="mean_sum_end")
        mean_load = Signal(init=1)
        last_block = blocks_left == 0
        m.d.sync += [sum_end.eq(at_top & (settling | last_block | change_waits)),
                     mean_load.eq(at_top & (settling | (last_block & ~change_waits)))]
        mean = {}
        for g in ("a", "b"):
            total = Signal(signed(nb + 8 + self.LONG_BITS), name=f"sum_{g}")
            # 8 integer + 8 fractional bits (mean_int = the high byte)
            mean[g] = Signal(signed(16), name=f"mean_{g}")
            m.d.sync += total.eq(Mux(sum_end, group[g], (total + group[g])[:len(total)]))
            # total / 2^nb * 256 = total[nb-8 : nb+8] (Cat pads the low bits with zeros when nb
            # < 8: tb builds); the long sum is 2^LONG_BITS times as large
            block_mean = Cat(Const(0, 8), total)[nb:nb + 16]
            long_mean = Cat(Const(0, 8), total)[nb + self.LONG_BITS:nb + self.LONG_BITS + 16]
            with m.If(mean_load):
                m.d.sync += mean[g].eq(Mux(settling, block_mean, long_mean))
        return mean

    def _samples(self, m, source):
        """stage 1: the source channel's samples in time order; the other channel (clock line of the
        serial types, level qualifier of the edge type).
        Packed SINGLE records group a only, so the trigger must not see group b there"""
        beat = self.raw.beat
        ch1, ch2 = beat.lane[0].as_signed(), beat.lane[1].as_signed()
        slot0_is_ch2 = ~beat.single & source
        slot1_is_ch2 = Mux(beat.single, ~beat.packed, source)
        slot0 = Signal(signed(8), name="slot0")
        slot1 = Signal(signed(8), name="slot1")
        clock_sample = Signal(signed(8), name="clock_sample")
        m.d.sync += [slot0.eq(Mux(slot0_is_ch2, ch2, ch1)),
                     slot1.eq(Mux(slot1_is_ch2, ch2, ch1)),
                     clock_sample.eq(Mux(source, ch1, ch2))]
        return (slot0, slot1), clock_sample

    def _thresholds(self, m, name, use_ch2, mean):
        """(hi, lo, inner lo, inner hi) of one channel, 3 clocks after the settings. Relative levels: level +
        mean; every sum saturates"""
        st = self.settings
        level_hi = Signal(signed(8), name=name + "_level_hi")
        level_lo = Signal(signed(8), name=name + "_level_lo")
        offset = Signal(signed(8), name=name + "_offset")
        channel_mean = Mux(use_ch2, mean["b"][8:16], mean["a"][8:16])      # integer part
        m.d.sync += [level_hi.eq(Mux(use_ch2, st.trig_hi_ch2, st.trig_hi_ch1)),
                     level_lo.eq(Mux(use_ch2, st.trig_lo_ch2, st.trig_lo_ch1)),
                     offset.eq(Mux(st.trig_level_mode == TrigLevelMode.RELATIVE, channel_mean, 0))]
        sum_hi = Signal(signed(8), name=name + "_sum_hi")
        sum_lo = Signal(signed(8), name=name + "_sum_lo")
        m.d.sync += [sum_hi.eq(sat(level_hi + offset)), sum_lo.eq(sat(level_lo + offset))]
        hi = Signal(signed(8), name=name + "_hi")
        lo = Signal(signed(8), name=name + "_lo")
        inner_lo = Signal(signed(8), name=name + "_inner_lo")
        inner_hi = Signal(signed(8), name=name + "_inner_hi")
        m.d.sync += [hi.eq(sum_hi), lo.eq(sum_lo),
                     inner_lo.eq(sat(sum_lo + self.RUNT_DEPTH)), inner_hi.eq(sat(sum_hi - self.RUNT_DEPTH))]
        return hi, lo, inner_lo, inner_hi

    def _zones(self, m, samples, clock_sample, mean):
        """stage 2: per sample four bits: hi (>= hi), lo (<= lo and not hi), from_lo (>= inner lo), to_hi (<= inner hi)"""
        source = self.settings.trig_source
        hi, lo, inner_lo, inner_hi = self._thresholds(m, "thr", source, mean)
        zones = []
        for n, sample in enumerate(samples):
            z = Signal(data.StructLayout({"hi": 1, "lo": 1, "from_lo": 1, "to_hi": 1}), name=f"zone{n}")
            m.d.sync += [z.hi.eq(sample >= hi),
                         z.lo.eq((sample <= lo) & (sample < hi)),
                         z.from_lo.eq(sample >= inner_lo),
                         z.to_hi.eq(sample <= inner_hi)]
            zones.append(z)
        clock_hi, clock_lo, _, _ = self._thresholds(m, "clock", ~source, mean)
        clock_zone = Signal(data.StructLayout({"hi": 1, "lo": 1}))
        m.d.sync += [clock_zone.hi.eq(clock_sample >= clock_hi),
                     clock_zone.lo.eq((clock_sample <= clock_lo) & (clock_sample < clock_hi))]
        return zones, clock_zone

    def _time_limit(self, m, shorter, is_runt):
        """start value of the qualifier's down-counter, 1 clock after the settings. The counter is negative once the
        elapsed time e is: "longer" e > T: T - 1; "shorter" not e < T: T - 2; runt e > 1: 0, as "longer" with T = 1.
        A load of the counter that lasts is made 4 clocks after a settings write (the last blanked one) or later"""
        limit = Signal(33, name="time_limit")
        # a Mux, not 1 + shorter: synthesis builds no carry chain for a sum of three operands
        m.d.sync += limit.eq(Mux(is_runt, 0, self.settings.trig_time - Mux(shorter, 2, 1)))
        return limit

    def _qualifier(self, m, zones, settling, moved, consumed):
        """stage 3: walks over the samples of the beat and finds the event of the selected type (docs/33 section 2.1).
        For a rising slope the high zone is `active` and the low zone `idle`, for a falling slope the reverse; `on` =
        the hysteresis state is active. Returns the event, its sample, the data line for the serial engine and whether the type
        is the timeout"""
        st = self.settings
        kind = data.View(TrigTypeRow, st.trig_type)
        shorter = kind.cond & ((kind.type == TrigType.PULSE) | (kind.type == TrigType.SLOPE))
        limit = self._time_limit(m, shorter, kind.type == TrigType.RUNT)
        decoded = Cat(*(kind.type == t for t in (TrigType.EDGE, TrigType.PULSE, TrigType.TIMEOUT, TrigType.RUNT,
                                                 TrigType.SLOPE, TrigType.WINDOW)),
                      shorter, st.trig_slope,
                      shorter & (st.trig_time != 0))
        is_edge, is_pulse, is_timeout, is_runt, is_slope, is_window, is_shorter, falling, zero_ok = \
            delay(m, decoded, 1, "type_decoded")
        # their time starts at a zone change, else at a hysteresis change
        by_zone = is_runt | is_slope

        # state after the last sample of the previous beat
        above = Signal()                             # hysteresis state
        zone_hi = Signal()
        zone_lo = Signal()
        # window: in the band (set in the inner band, cleared outside)
        inside = Signal()
        # runt: this stay between the thresholds reached the inner band
        deep = Signal()
        # the timer: loaded at a start, negative when the time is over; `timed` = started after the
        # last restart beat and not at a beat `moved`
        count = Signal(33, init=1 << 32)
        timed = Signal()
        over = count[32]
        in_time = (over ^ is_shorter) & timed

        state, was_hi, was_lo, was_inside, was_deep = above, zone_hi, zone_lo, inside, deep
        # the timer starts at an earlier sample of this beat
        started = Const(0)
        changed, start, hits, edges = Const(0), Const(0), [], Const(0)
        for z in zones:
            now = z.hi | (state & ~z.lo)
            on, was_on = now ^ falling, state ^ falling
            active = Mux(falling, z.lo, z.hi)
            idle, was_idle = Mux(falling, z.hi, z.lo), Mux(falling, was_hi, was_lo)
            between, was_between = ~z.hi & ~z.lo, ~was_hi & ~was_lo
            turn_on, turn_off = on & ~was_on, was_on & ~on
            now_inside = (z.from_lo & z.to_hi & between) | (between & was_inside)
            leave, enter = was_inside & ~now_inside, now_inside & ~was_inside
            time_ok = Mux(started | (is_slope & was_idle), zero_ok, in_time)
            hits.append((is_edge & turn_on)
                        | (is_pulse & turn_off & time_ok)
                        | (is_runt & was_between & idle & ~was_on & was_deep & time_ok)
                        | (is_slope & turn_on & time_ok)
                        | (is_window & Mux(falling, enter, leave)))
            started = Mux(by_zone, (z.hi ^ was_hi) | (z.lo ^ was_lo), now ^ state)
            start = start | started
            changed = changed | (now ^ state)
            edges = edges | turn_on
            was_deep = ~idle & (was_deep | Mux(falling, z.to_hi, z.from_lo))
            state, was_hi, was_lo, was_inside = now, z.hi, z.lo, now_inside

        # timeout: due from the end of the time to the next edge, until an event of it was fired
        # (`consumed`). idle_stay: idle since an edge to idle or the restart beat, its timeout not
        # yet consumed
        idle_stay = Signal()
        due = idle_stay & over & ~changed
        m.d.sync += [above.eq(state), zone_hi.eq(was_hi), zone_lo.eq(was_lo), inside.eq(was_inside), deep.eq(was_deep),
                     count.eq(down_counter(count, start | settling, limit)),
                     timed.eq(Mux(start, ~moved, timed)),
                     idle_stay.eq(Mux(changed, state == falling, idle_stay & ~(consumed & due)))]
        event = Signal(name="qualified")
        lane = Signal(name="qualified_lane")
        m.d.sync += [event.eq(hits[0] | hits[1] | (is_timeout & due & ~consumed)),
                     lane.eq(hits[1] & ~hits[0])]
        # up to the restart beat a change of the state can come from the write alone (a level moved
        # across a constant signal, the other channel): it is no event, and no pulse, runt or slope
        # is timed from it. The timeout asks only for an idle line: a line that is idle at the
        # restart beat, the last one here, begins its stay with that beat
        with m.If(settling):
            m.d.sync += [event.eq(0), timed.eq(0), idle_stay.eq(state == falling)]
        return event, lane, {"d_lvl": state, "level": above, "d_start": edges, "d_chg": changed}, is_timeout

    def _other_level(self, m, clock_zone):
        """the other channel's hysteresis state after the beat at stage 3 (its own thresholds) and the
        register clock_level, which follows it by one beat: 1 = high"""
        clock_level = Signal()
        clock_now = clock_zone.hi | (clock_level & ~clock_zone.lo)
        m.d.sync += clock_level.eq(clock_now)
        return clock_now, clock_level

    def _level_qualifier(self, m, other_high):
        """beside stage 3, valid with `event`: the edge type is qualified by the level of the other channel and that level
        is not the wanted one at the beat of the edge. A SINGLE beat holds no sample of the other channel: no qualifier"""
        wanted = Signal(name="level_wanted")
        is_edge = data.View(TrigTypeRow, self.settings.trig_type).type == TrigType.EDGE
        m.d.sync += wanted.eq(self.qualifier.on & is_edge & ~self.raw.beat.single)
        level_wrong = Signal()
        m.d.sync += level_wrong.eq(wanted & (other_high == self.qualifier.low))
        return level_wrong

    def _serial(self, m, serial_in, clock_now, clock_level, settling, moved):
        """the serial pattern engine beside stages 3 and 4: its hit is a register, valid with stage 4 of the same beat.
        No frame runs from the write to the restart beat"""
        st = self.settings
        serial_type = delay(m, data.View(TrigTypeRow, st.trig_type).type == TrigType.SERIAL, 1, "is_serial")
        m.submodules.serial = ser = SerialTrigger()
        longest = (1 << ser.PERIOD_BITS) - 1
        bit_time = Signal(ser.PERIOD_BITS)           # a longer time counts as the longest one
        m.d.sync += bit_time.eq(Mux(st.trig_time[ser.PERIOD_BITS:] != 0, longest, st.trig_time[:ser.PERIOD_BITS]))
        m.d.comb += [getattr(ser, name).eq(value) for name, value in serial_in.items()]
        m.d.comb += [ser.c_lvl.eq(clock_now), ser.clock_level.eq(clock_level), ser.single.eq(self.raw.beat.single),
                     ser.serial.eq(serial_type), ser.cfg_chg.eq(settling), ser.moved.eq(moved), ser.time.eq(bit_time),
                     ser.pattern.eq(st.ser_pattern), ser.mask.eq(st.ser_mask), ser.cfg.eq(st.ser_cfg)]
        return ser.hit

    def _merge(self, m, event, lane, serial_hit, consumed):
        """stages 4 and 5. A consumed timeout also removes its later beats that are on the way here"""
        waited = Signal()
        waited_lane = Signal()
        merged = Signal()
        merged_lane = Signal()
        m.d.sync += [waited.eq(event & ~consumed), waited_lane.eq(lane),
                     merged.eq((waited & ~consumed) | serial_hit), merged_lane.eq(waited_lane & ~serial_hit)]
        return merged, merged_lane

    def _auto(self, m, merged, is_timeout):
        """forced events. In auto sweep a tick forces one while no event came within the auto timeout or the source channel is
        off, and the force command is ignored; in the other sweeps only the force command does"""
        st = self.settings
        merged_before = Signal()
        tick = Signal()
        # ticks since the last event; top bit = timed out, then it holds. An event falls between two
        # ticks, so the n-th tick after it is n - 1 .. n periods away: the status falls at tick 64,
        # the next tick forces
        ticks = Signal(self.timeout_bits - self.tick_bits + 1, name="ticks_since_event")
        waiting = ~ticks[-1]
        # a due timeout stays high: only its first beat counts
        first = merged & ~(is_timeout & merged_before)
        m.d.sync += [merged_before.eq(merged),
                     ticks.eq(Mux(first, 0, ticks + (waiting & tick)))]
        auto = Signal()
        force = Signal()
        source_on = Mux(st.trig_source, st.ch_enable[1], st.ch_enable[0])
        m.d.sync += [tick.eq(self.timebase[:self.tick_bits] == 0), auto.eq(st.trig_sweep == TrigSweep.AUTO),
                     force.eq(Mux(auto, tick & ~(source_on & waiting), self.cmd.cmd_force))]
        m.d.comb += self.status.trig_seen.eq(waiting & source_on)
        return force

    def _event(self, m, merged, lane, force, consumed, restart_beat, is_timeout):
        """stage 6: the first real or forced event after a rise of `arm`. The holdoff counter starts at a real event and
        blocks the next one until it is negative: H + 1 clocks, so the next event comes H + 2 clocks later or more. With
        H = 0 that is one clock, in which `fired` blocks too: no holdoff. Forced events neither wait for the counter nor
        start it. A write to a row other than a threshold ends it: the last event of the old settings is over at the restart beat (`restart_beat`:
        the clock with it at stage 3), the first of the new ones comes later"""
        holdoff_count = Signal(33, init=1 << 32)
        real = merged & holdoff_count[32]
        armed_before = Signal()
        fired = Signal()
        arm_rise = self.trig.arm & ~armed_before
        fire = self.trig.arm & (~fired | arm_rise) & (real | force)
        idx = delay(m, self.raw.beat.idx, self.LATENCY - 1, "idx")
        # packed SINGLE: both slots are equal, so `lane` is 0 and the interval of the beat names
        # the sample of the pair
        second = delay(m, self.raw.beat.second, self.LATENCY - 1, "second")
        m.d.sync += [armed_before.eq(self.trig.arm), self.trig.event.eq(fire),
                     fired.eq(fire | (fired & ~arm_rise)),
                     holdoff_count.eq(down_counter(holdoff_count, fire & real, self.settings.trig_holdoff)),
                     consumed.eq(is_timeout & fire & real)]
        with m.If(restart_beat):
            m.d.sync += holdoff_count.eq(1 << 32)
        with m.If(fire):
            m.d.sync += [self.trig.idx.eq(idx), self.trig.lane.eq(real & (lane | second)), self.debug.forced.eq(~real)]
