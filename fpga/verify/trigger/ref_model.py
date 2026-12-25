# Trigger reference model (docs/33): a sample-level model of the trigger types 0-6, the holdoff and the rule of one event
# per arm, and the vectors for it.
# What a match of RTL and model shows:
#   types 0-5  `Model` has another structure than the RTL (elapsed times are beat differences, not a down-counter) but the
#              same rules (zones per sample, start of the timer, runt depth, window band): random vectors show RTL = model
#   type 6     `SerModel` works at counter level, with the dividers and flags of fpga/hds307s/trigser.py. What it and the RTL
#              do with a random vector is compared with `ser_scan`, which reads the frames off the line by the rules of
#              docs/33 section 2.2: beat numbers, no counters
# That the rules are the wanted ones is shown by the rows with written expectations, and for type 6 also by the vectors of
# the Rust host test (SER_TXT).
# Not modelled, checked by tb_trigger.v: relative levels, running means, auto sweep, `trig_wait`.
# Every generator appends rows to one list (class Row): the settings, the clock entries, the check group and, where they are
# written down, the expected events. main() replays the list on one model, whose state carries over from row to row as in the
# RTL, stops when a written expectation is not met, and writes
#   ref_clk.hex, ref_set.hex, ref_n.vh in the directory OUT   for fpga/verify/trigger/tb_trigger_ref.v ($readmemh)
#   ref_n.vh also REF_SHORT_CLOCKS: the clocks before the LONG vectors (tb parameter LONG)
#   TXT (data only)                                  for the MCU fpga-model replay
#   python3 -I fpga/verify/trigger/ref_model.py OUT [TXT [SEED]]        (cwd = the tree root; no amaranth needed)
# SEED: another set of random vectors. checks.tsv and the stored TXT belong to the default one.
# Clock convention: clock entry t is driven before posedge t (beat, arm, cmd_force, settings). Every expected trigger
# position is the index of a sample (beat); its event is seen after posedge beat + EV, with idx = beat mod 2^17. EV comes
# from the one constant LATENCY below: a trigger with another latency needs only that number changed (for tb_trigger.v
# too, through ref_n.vh). The MCU file TXT follows the same EV (its E lines name the beat EV clocks back).
# Settings change at the start of a row. The random and the directed rows of the types 0-5 change them with arm low and then
# drive flat / high / low samples; armed_writes(), restart_rows(), cfg_change_rows() and the random serial rows change them
# next to an edge or inside a frame, with arm high. Two writes are at least 5 clocks apart here. In the chip they are at
# least 10 clocks apart (iface.WRITE_GAP_MIN), so that a write inside the blanking of the one before it does not occur.
import bisect
import os
import random
import sys
from collections import namedtuple

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))   # -I drops the script dir
from signs import s8                                     # noqa: E402  (fpga/verify/signs.py)

SEED = 0x5440
RUNT_DEPTH = 4              # runt: the mid stay reaches RUNT_DEPTH codes past the idle-side threshold
LATENCY = 6                 # clocks from a sample at the trigger's input to its event at the output (Trigger.LATENCY)
EV = LATENCY - 1            # clock entry of the event - clock entry of its sample
SER_RANDOM_EACH = 14        # random serial vectors per line / frame type
SER_RANDOM_FLOOR = (15, 8)  # the least number of compared frames and of hits in them, per line / frame type
ARMED_WRITES = 1200         # random settings writes of the types 0 - 5 while armed
SETTLE = 2                  # the restart beat enters this many clocks after a settings write (Trigger.SETTLE)
SER_LAG = 2                 # the serial engine looks at beat b in clock entry b + SER_LAG (no effect on the position)
SER_T_MAX = (1 << 20) - 1   # the longest bit time of the serial engine; a longer one counts as this
FRAMING_PLAIN, FRAMING_CAN, FRAMING_UART_PAIR = range(3)     # ser_cfg [14:13]
SPI_PAUSE = 4               # SPI: an interval above this many clock periods is a pause
SPI_LONGEST = 1 << 20       # .. and one above this many beats
CAN_IDLE = 6                # idle bits before a CAN frame, fixed in the engine
FORCE_DELAY = 1             # clock entry of a forced event - clock entry of the force strobe (it belongs to no sample)
RUNT_ARM_PHASE = 3          # the directed runt rows are armed again every 12 beats, at this phase of their beats
NEVER = -(1 << 40)          # "no change yet": elapsed time beyond any 32-bit limit

# one row of the replay. clocks: the clock entries dict(la, lb, single, arm, force); group: 0 or the check group G_*;
# expect: the events (beat in the row, lane or None = any, forced), or None = nothing written down, the model decides
Row = namedtuple("Row", "settings clocks group label expect")


def real(beats):
    """expected events at these beats, not forced, of any lane"""
    return [(b, None, 0) for b in beats]


def meets(events, expect):
    return len(events) == len(expect) and all(
        e[0] == w[0] and w[1] in (None, e[1]) and e[2] == w[2] for e, w in zip(events, expect))


class Model:
    """beat-level trigger model; step() takes one clock entry and returns (ev, lane, forced) of that clock"""

    def __init__(self):
        # restart beat of the last write = the first beat judged by the new settings alone. It and the beats before it
        # back to the one that entered in the clock before the write are no event; a time counts only from a later beat,
        # but for the timeout of a line that is idle at the restart beat: from that beat
        self.chg = -1
        self.last_s = None              # the settings of the last clock entry; another object = a write
        # settings of the clock entries; before the first one no type is set
        self.entries = [dict(type=-1, cond=0, time=0, holdoff=0, hi1=0, lo1=0, hi2=0, lo2=0, source=0, slope=0)] * SETTLE
        self.writes = []                # clock entries of the writes
        # window inside state: set by a mid sample at least RUNT_DEPTH codes inside the band, cleared by a high / low sample
        self.inside = False             # window: the signal is in the band (power-up: outside)
        self.deep = False               # the current mid stay reached the runt depth (cleared by an idle sample)
        self.above = 0                  # hysteresis state after the last sample (1 = at/above hi)
        self.zone = "M"                 # zone of the last sample (power-up: mid)
        self.last_ec = NEVER            # beat of the last hysteresis change
        self.last_zc = NEVER            # beat of the last zone change
        self.pend = 0                   # timeout pending: an idle stay runs, its timeout not yet delivered (type 2)
        self.stay = NEVER               # beat the idle stay began with: an edge to idle, or the restart beat on an idle line
        self.q = []                     # per beat: (qualified, lane, idle stay of a due timeout or None)
        self.fired = self.arm_q = self.force = 0
        self.last_real = None           # (clock, holdoff) of the last real (not forced) event
        self.t = 0
        self.ser = SerModel()           # type 6 engine
        self.ser_in = []                # per beat: the engine inputs (d_lvl, d_start, d_chg, c_lvl, single)

    @staticmethod
    def zone_of(x, hi, lo):
        return "H" if x >= hi else ("M" if x > lo else "L")

    def beat(self, b, xs, s):
        """qualify beat b (samples xs = slot 0, slot 1) under settings s; returns (qualified, lane, timeout stay)"""
        ty, cond_lt, T, fall = s["type"], s["cond"], s["time"], s["slope"]      # 6 = serial: no beat qualifies here (SerModel)
        hi, lo = s["hi"], s["lo"]
        act, idl = ("L", "H") if fall else ("H", "L")
        lt = cond_lt if ty in (1, 4) else 0
        lim_t = 1 if ty == 3 else T            # runt: mid time > 1 clock (>= 2)

        def fresh(last):
            return last > self.chg

        def ok(e):
            return e < lim_t if lt else e > lim_t
        use_zc = ty in (3, 4)                  # the type's timer restarts at a zone change, else at an edge
        # timeout: once per idle stay, more than T beats after the stay began, no edge in this beat; type 2 (level rule):
        # every such beat qualifies until step() consumes the stay (a real fire of one of its beats), tagged by the
        # stay = the beat it began with
        states, zones = [], []
        st, z = self.above, self.zone
        for x in xs:
            st = 1 if x >= hi else (st if x > lo else 0)
            states.append(st)
            zones.append(self.zone_of(x, hi, lo))
        any_ec = states[0] != self.above or states[1] != states[0]
        t_fire = self.pend and (b - self.stay > T) and not any_ec
        q = [False, False]
        stay = None
        if ty == 2 and t_fire:
            q[0] = True
            stay = self.stay
        st_p, z_p = self.above, self.zone
        for i in (0, 1):
            st_i, z_i = states[i], zones[i]
            on_p, on_i = st_p ^ fall, st_i ^ fall
            ec, zc = st_i != st_p, z_i != z_p
            edge = on_i and not on_p
            if ty == 0:
                q[i] |= edge
            elif ty == 1 and ec and not on_i:               # pulse: the edge back to idle
                q[i] |= ok(b - self.last_ec) and fresh(self.last_ec)
            elif ty == 3 and z_p == "M" and z_i == idl and not on_p and self.deep:   # runt: deep mid (from idle) back to idle
                q[i] |= ok(b - self.last_zc) and fresh(self.last_zc)
            elif ty == 4 and edge:                          # slope: edge to active; a jump from idle = 0 beats
                q[i] |= ok(0) if z_p == idl else (ok(b - self.last_zc) and fresh(self.last_zc))
            # window inside state (every type, as in the RTL): exact thresholds lo + d <= x <= hi - d in the mid zone
            ins_p = self.inside
            if z_i != "M":
                self.inside = False
            elif lo + RUNT_DEPTH <= xs[i] <= hi - RUNT_DEPTH:
                self.inside = True
            if ty == 5:                                     # window: rising = the signal leaves the band, falling = enters
                q[i] |= (self.inside and not ins_p) if fall else (ins_p and not self.inside)
            if ec:
                self.last_ec = b
                self.pend, self.stay = 0 if on_i else 1, b
            if zc:
                self.last_zc = b
            # runt depth: rising x >= lo + RUNT_DEPTH, falling x <= hi - RUNT_DEPTH, judged in the mid zone (exact, no saturation)
            if z_i == idl:
                self.deep = False
            elif z_i == "M" and ((xs[i] <= hi - RUNT_DEPTH) if fall else (xs[i] >= lo + RUNT_DEPTH)):
                self.deep = True
            st_p, z_p = st_i, z_i
        self.above, self.zone = states[1], zones[1]
        if b <= self.chg:                       # the last of these beats is the restart beat
            self.pend, self.stay = 0 if states[1] ^ fall else 1, b
            return (False, 1, None)
        return (q[0] or q[1], 0 if q[0] else 1, stay)

    def ser_input(self, e, s):
        """the serial engine inputs of this beat (trigger stage 3): data hysteresis state after the beat, an edge in the
        slope direction, any change; the clock channel's hysteresis state (the other lane, its own rows)"""
        src, fall, hi, lo = s["lanes"], s["slope"], s["hi"], s["lo"]
        xs = (e["la"], e["lb"]) if e["single"] else ((e["lb"],) * 2 if src else (e["la"],) * 2)
        st_p, ds, dc = self.ser.above, 0, 0
        for x in xs:
            st = 1 if s8(x) >= s8(hi) else (st_p if s8(x) > s8(lo) else 0)
            ds |= int((st ^ fall) == 1 and (st_p ^ fall) == 0)
            dc |= int(st != st_p)
            st_p = st
        self.ser.above = st_p
        hic, loc = (s["hi1"], s["lo1"]) if s["source"] else (s["hi2"], s["lo2"])
        xc = s8(e["la"] if src else e["lb"])
        self.ser.c_above = 1 if xc >= s8(hic) else (self.ser.c_above if xc > s8(loc) else 0)
        self.ser_in.append((st_p, ds, dc, self.ser.c_above, e["single"]))

    def step(self, e, s):
        """one clock entry e = dict(la, lb, single, arm, force); returns (ev, lane, forced)"""
        t = self.t
        written = s                                   # the serial rows and the holdoff: read later in the pipeline
        if s is not self.last_s:
            self.last_s = s
            self.writes.append(t)
            self.chg = t + SETTLE
            if t:
                self.q[t - 1] = (False, 1, None)
        self.entries.append(s)
        s = self.entries.pop(0)                       # all other settings: of the clock entry SETTLE clocks ago
        src = written["source"]                       # selects the samples at once, the levels with the other settings
        if e["single"]:
            xs = (e["la"], e["lb"])
        else:
            x = e["lb"] if src else e["la"]
            xs = (x, x)
        s = dict(s, hi=s["hi2"] if s["source"] else s["hi1"], lo=s["lo2"] if s["source"] else s["lo1"], lanes=src)
        self.q.append(self.beat(t, xs, s))
        self.ser_input(e, s)
        # a write stops the serial engine from the write to the restart beat
        stopped = any(0 <= t - w <= SETTLE + 1 for w in self.writes[-4:])
        if t >= SER_LAG and self.ser.step(*self.ser_in[t - SER_LAG], written, stopped):
            self.q[t - SER_LAG] = (True, 0, None)     # the beat of the last sample
        qv, ql, qstay = self.q[t - EV] if t >= EV else (False, 1, None)
        arm = e["arm"]
        arm_rise = arm and not self.arm_q
        if t - EV - SETTLE in self.writes[-8:]:  # a write ends the holdoff, also when the next one follows at once
            self.last_real = None
        hold_ok = self.last_real is None or t - self.last_real[0] > self.last_real[1] + 1
        real = qv and hold_ok
        fire = arm and (not self.fired or arm_rise) and (real or self.force)
        out = (0, 0, 0)
        if fire:
            self.fired = 1
            out = (1, int(real and ql), int(not real))
            if real:
                self.last_real = (t, written["holdoff"])
            if real and qstay is not None:
                # the timeout of this idle stay is delivered: its later beats no longer qualify. The trigger knows it
                # one clock after the event, so a next stay that is due within those clocks is lost with it
                stays = {self.q[j][2] for j in range(t - EV, t)} - {None}
                for j in range(t - EV + 1, t + 1):
                    if self.q[j][2] in stays:
                        self.q[j] = (False, 1, None)
                if self.stay in stays:
                    self.pend = 0
        elif arm_rise:
            self.fired = 0
        self.arm_q, self.force = arm, e["force"]
        self.t += 1
        return out


class SpiPause:
    """SPI: is a selected clock edge the first one after a pause? No counters, docs/33
    section 2.2. stop(b) = a settings write with the restart beat b, edge(b) = an edge at beat b"""

    def __init__(self, b=0):
        self.stop(b)

    def stop(self, b):
        self.last, self.edge_seen, self.period, self.was_pause = b, False, None, False

    def edge(self, b):
        interval = b - self.last
        pause = interval > SPI_LONGEST or bool(self.period and interval > SPI_PAUSE * self.period)
        if self.edge_seen and (not pause or self.was_pause):   # not the time from a write
            self.period = interval
        self.last, self.edge_seen, self.was_pause = b, True, pause
        return pause


class SerModel:
    """the type 6 engine (fpga/hds307s/trigser.py, docs/33 §2.2) at counter level: per beat b it takes that beat's
    inputs and the rows of clock entry b + SER_LAG; chg = a write stops the engine: no frame, no hit.
    step() returns the hit of beat b."""

    def __init__(self):
        self.above = self.c_above = 0   # hysteresis states (data, clock channel), power-up low
        self.dq = self.cq = 0           # the previous beat's levels
        self.div_i, self.idle = -1, 0   # idle grid divider (power-up negative), idle count
        self.b, self.spi = 0, SpiPause()
        self.aborted = True             # the engine was stopped at the last beat: this beat counts as a change of the line
        self.busy, self.div_f, self.nb, self.sh = 0, 0, 0, 0
        # CAN: run of equal samples, stuff bit next. UART pair: waiting for the next byte, samples left in this byte
        self.run_bit, self.run_cnt, self.stuff_next, self.paused, self.byte_left = 0, 0, 0, 0, 0

    def step(self, dl, ds, dc, cl, sg, s, chg):
        T = min(s["time"], SER_T_MAX)
        pat, msk, cfg = s.get("ser_pattern", 0), s.get("ser_mask", 0), s.get("ser_cfg", 0)
        t_step, t_half = T - 2, (T >> 1) - 2
        nm1, mode, spi_fall, k = cfg & 63, cfg >> 6 & 3, cfg >> 8 & 1, cfg >> 9 & 15
        framing = cfg >> 13 & 3 if mode == 0 else FRAMING_PLAIN      # the frame types exist for the async mode only
        can, pair = framing == FRAMING_CAN, framing == FRAMING_UART_PAIR
        if can:
            k = CAN_IDLE
        byte = (nm1 + 1) // 2                      # UART pair: samples per byte
        abort = chg or (s["type"] & 7) != 6 or (sg and mode != 0)
        c_chg = cl ^ self.cq
        line_chg = dc
        idle_ok = self.idle >= k
        c_edge = c_chg and (cl ^ spi_fall)
        fresh = not self.aborted                   # a change of the line at the restart beat can come from the write
        self.b += 1
        if abort or not fresh:
            self.spi.stop(self.b)
        # after a pause also inside a frame, which is dropped
        spi_start = bool(mode == 2 and fresh and not abort and c_edge and self.spi.edge(self.b))
        busy, dq, cq = self.busy and not spi_start, self.dq, self.cq
        start = fresh and [ds and not busy and idle_ok, dq and not dl and cq and cl, spi_start, 0][mode]
        take_start = bool(mode == 2 and start)
        smp = [self.div_f < 0, cl and not cq, c_edge, 0][mode]
        gate = busy and not self.paused and smp
        take_in = bool(gate and not self.stuff_next)
        skip = bool(gate and self.stuff_next)      # a stuff bit: not taken
        resume = bool(self.paused and ds)          # the start edge of the next byte
        # CAN: an edge in the slope direction inside a frame restarts the bit grid. It adds or drops no sample; the run of
        # equal samples and the idle count do not change
        regrid = bool(can and busy and ds)
        take = take_start or take_in
        nb = 0 if start else self.nb
        sh = 0 if start else self.sh
        final = (sh << 1 | dl) & (1 << 64) - 1
        last = take and nb == nm1
        hit = bool(last and not ((final ^ pat) & msk) and not abort)
        stuff_err = skip and dl == self.run_bit
        if take_in:
            self.run_cnt = self.run_cnt + 1 if dl == self.run_bit and self.run_cnt else 1
        elif start:
            self.run_cnt = int(take_start)
        elif skip:
            self.run_cnt = 1
        if take or skip:
            self.run_bit = dl
        byte_end = pair and take_in and self.byte_left == 0
        self.paused = int(not (start or resume) and bool(byte_end or self.paused))
        self.byte_left = byte - 1 if (start or resume) else self.byte_left - take_in
        self.stuff_next = int(can and self.run_cnt == 5)
        # a pair frame does not end at a compare: the count goes back by one byte, the next compare follows a byte later
        end = last and not pair
        self.busy = int(not abort and not end and not stuff_err and bool(start or busy))
        self.div_f = t_half if (start or resume or regrid) else (t_step if self.div_f < 0 else self.div_f - 1)
        self.sh = final if take else sh
        self.nb = (nm1 + 1 - byte if last and pair else nb + 1) if take else nb
        if line_chg or self.aborted:
            self.div_i, self.idle = t_half, 0
        elif self.div_i < 0:
            self.div_i, self.idle = t_step, min(self.idle + 1, 15)
        else:
            self.div_i -= 1
        self.dq, self.cq, self.aborted = dl, cl, abort
        return hit


SER_TXT = "mcu/testdata/trigger_serial.txt"
SER_LEVELS = dict(hi1=30, lo1=-30, hi2=30, lo2=-30)
SER_HIGH, SER_LOW = 100, -100


def bits_of(value, n):
    """the n low bits of value, the highest first"""
    return [value >> (n - 1 - i) & 1 for i in range(n)]


def word(bits):
    """bits to a number, the first one highest (sample 0 = pattern bit N - 1)"""
    return sum(b << (len(bits) - 1 - i) for i, b in enumerate(bits))


def uart(byte):
    """the line bits of an 8N1 byte: start 0, data with the lowest bit first, stop 1"""
    return [0] + [byte >> i & 1 for i in range(8)] + [1]


def frame(bits, T, lead, tail):
    """an async line, idle high: `lead` clocks of rest, the bits with T clocks each, `tail` clocks of rest"""
    return [(SER_HIGH, 0)] * lead + [(SER_HIGH if b else SER_LOW, 0) for b in bits for _ in range(T)] + [(SER_HIGH, 0)] * tail


def i2c_line(bits):
    """data / clock pairs of a START, the bits (data set while the clock is low, clock high for 6 clocks) and a STOP; and the
    beats of the rising clock edges"""
    H, L = SER_HIGH, SER_LOW
    p, rises = [(H, H)] * 40 + [(L, H)] * 6 + [(L, L)] * 3, []
    for b in bits:
        d = H if b else L
        p += [(d, L)] * 3
        rises.append(len(p))
        p += [(d, H)] * 6 + [(d, L)] * 3
    return p + [(L, L)] * 6 + [(L, H)] * 6 + [(H, H)] * 40, rises


def ser_cfg(n, mode=0, falling=0, idle=0, framing=FRAMING_PLAIN):
    """row 0x48 for frames of `n` samples; mode 0 async, 1 I2C, 2 SPI"""
    return n - 1 | mode << 6 | falling << 8 | idle << 9 | framing << 13


def ser_settings(T, slope, pattern, mask, cfg):
    """pattern / mask: 64 bits (rows 0x40-0x43 / 0x44-0x47), cfg = row 0x48 (ser_cfg)"""
    return dict(type=6, cond=0, time=T, holdoff=0, source=0, slope=slope, ser_pattern=pattern, ser_mask=mask,
                ser_cfg=cfg, **SER_LEVELS)


def ser_clocks(pairs, single):
    """clock entries from (la, lb) pairs: arm low in the first (settings change), then armed"""
    return [dict(la=a, lb=b, single=single, arm=int(i > 0), force=0) for i, (a, b) in enumerate(pairs)]


def ser_row(group, label, s, clocks, hits):
    """a row whose events are the hits = the beats of the last samples; arm is low for one clock after each"""
    for b in hits:
        if b + EV + 1 < len(clocks):
            clocks[b + EV + 1]["arm"] = 0
    return Row(s, clocks, group, "ser " + label, [(b, 0, 0) for b in hits])


def ser_rust_vectors(path):
    """the vectors of the Rust host test (mcu/scope-core/src/serial_rows.rs `serial_trigger_vectors`, over
    decode_patterns::PATTERNS): stimulus and the expected engine hit beats (vector-relative) of its bit-level scan"""
    out = []
    for ln in open(path):
        f = ln.split()
        if not f or f[0].startswith("#"):
            continue
        if f[0] == "V":
            single, T, slope, pat, msk, cfg = int(f[2]), int(f[3]), int(f[4]), int(f[5], 0), int(f[6], 0), int(f[7], 0)
            out.append([f[1], ser_settings(T, slope, pat, msk, cfg), single, [], []])
        elif f[0] == "R":
            out[-1][3] += [(int(f[1]), int(f[2]))] * int(f[3])
        elif f[0] == "H":
            out[-1][4].append(int(f[1]))
    return [ser_row(0, label, s, ser_clocks(p, single), hits) for label, s, single, p, hits in out]


def ser_directed():
    """directed type 6 rows with written hits = the beats of the last samples; levels +-100 against thresholds +-30, DUAL source = lane a, clock channel = lane b"""
    H, L = 100, -100
    v = []
    # idle K = 3, T = 20, N = 4 (pattern 0 1 0 1): high 100, low 80 (a frame of zeros, no hit), high 2 / 4 bit periods,
    # then the start edge: gap 40 clocks is not > (T >> 1) + (K - 1) T = 50 -> no start; gap 80 -> start at 260, hit at
    # 260 + 10 + 3 x 20 = 330
    cfg_k3 = ser_cfg(4, idle=3)
    for gap, hits in ((2, []), (4, [330])):
        p = [(H, 0)] * 100 + [(L, 0)] * 80 + [(H, 0)] * (gap * 20) + frame([0, 1, 0, 1], 20, 0, 100)
        v.append(ser_row(0, "idle_k3_gap%d" % gap, ser_settings(20, 1, word([0, 1, 0, 1]), 15, cfg_k3), ser_clocks(p, 0), hits))
    # mask: 8 samples 0 1 1 0 1 0 0 1 (K = 1), pattern bit 3 flipped and masked out (hit) / not masked (none); start at
    # clock 60, last sample at 60 + 10 + 7 x 20 = 210
    bits = [0, 1, 1, 0, 1, 0, 0, 1]
    cfg8 = ser_cfg(8, idle=1)
    for lab, msk, hits in (("mask_bit_off", 0xF7, [210]), ("mask_bit_on", 0xFF, [])):
        v.append(ser_row(0, lab, ser_settings(20, 1, word(bits) ^ 8, msk, cfg8), ser_clocks(frame(bits, 20, 60, 60), 0), hits))
    # write pair: A (pattern 0) has a frame running (start 60, 3 samples taken) when B (pattern = that frame's 8
    # samples 0 1 0 1 1 1 1 1) is written; the frame started under A must not fire under B; no later falling edge
    bits = [0, 1, 0, 1, 1, 1, 1, 1]
    p = frame(bits, 20, 60, 60)
    cut = 60 + 10 + 2 * 20 + 5
    v.append(ser_row(0, "write_a", ser_settings(20, 1, 0, 0xFF, cfg8), ser_clocks(p[:cut], 0), []))
    v.append(ser_row(0, "write_b", ser_settings(20, 1, word(bits), 0xFF, cfg8), ser_clocks(p[cut:], 0), []))

    # I2C (mode 1): SDA = lane a, SCL = lane b; address MSB first; hit at the 8th rising edge beat
    p, rises = i2c_line(bits_of(0xA4, 8))
    cfg_i2c = ser_cfg(8, mode=1)
    v.append(ser_row(0, "i2c_a4", ser_settings(4, 1, 0xA4, 0xFF, cfg_i2c), ser_clocks(p, 0), [rises[7]]))
    v.append(ser_row(0, "i2c_a6", ser_settings(4, 1, 0xA6, 0xFF, cfg_i2c), ser_clocks(p, 0), []))
    # the framing field acts in the async mode only: the pair framing changes nothing here, nor CAN framing for SPI below
    v.append(ser_row(0, "i2c_a4_pair_framing", ser_settings(4, 1, 0xA4, 0xFF, cfg_i2c | FRAMING_UART_PAIR << 13), ser_clocks(p, 0), [rises[7]]))
    v.append(ser_row(0, "i2c_single", ser_settings(4, 1, 0xA4, 0xFF, cfg_i2c), ser_clocks(p, 1), []))
    # SPI (mode 2): MOSI = lane a, SCK = lane b resting at the non-sampling level (rising: low,
    # falling: high); two pulses that show the clock period (8), a pause, 8 pulses, data set 2 clocks before the edge;
    # hit at the 8th sampling edge beat
    for fall, value, framing in ((0, 0x3C, FRAMING_PLAIN), (1, 0xC5, FRAMING_PLAIN), (0, 0x7C, FRAMING_CAN)):
        rest, act = (H, L) if fall else (L, H)
        p = [(L, rest)] * 20 + ([(L, act)] * 4 + [(L, rest)] * 4) * 2 + [(L, rest)] * 60
        edges = []
        for i in range(8):
            d = H if value >> (7 - i) & 1 else L
            p += [(d, rest)] * 2
            edges.append(len(p))
            p += [(d, act)] * 4 + [(d, rest)] * 2
        p += [(L, rest)] * 60
        cfg_spi = ser_cfg(8, mode=2, falling=fall, idle=8)
        v.append(ser_row(0, "spi_%s%s" % ("fall" if fall else "rise", "_can_framing" if framing else ""),
                  ser_settings(4, 0, value, 0xFF, cfg_spi | framing << 13), ser_clocks(p, 0),
                  [edges[7]]))
    v += ser_directed_long()
    return v


def can_stuff(bits):
    """CAN bit stuffing (ISO 11898-1): after 5 equal line bits the opposite bit is inserted (it starts the next run);
    returns the line bits and, per logical bit, its line index"""
    line, idx, run_bit, run = [], [], None, 0
    for b in bits:
        if run == 5:
            line.append(1 - run_bit)
            run_bit, run = 1 - run_bit, 1
        idx.append(len(line))
        line.append(b)
        run = run + 1 if b == run_bit else 1
        run_bit = b
    return line, idx


def ser_directed_long():
    """rows with N > 16, CAN framing, UART pair framing and the shortest I2C / SPI times; literal expectations
    (hit beat = start edge + (T >> 1) + line index of the last logical sample x T; I2C / SPI: the beat of the last
    sampling edge); mode 0 line level = the logical bit (idle / recessive high, start edge falling)"""
    H, L = 100, -100
    v, T = [], 20
    lc = 260                                      # CAN lead: 13 idle bits before SOF
    ones = lambda n: (1 << n) - 1
    # CAN 29-bit ID (N = 33: SOF, ID-A 11, SRR 1, IDE 1, ID-B 18, RTR 0); ID 0x1F07C1E0 has
    # runs of 5 (stuff bits in the line); the pattern's ID bits 7..0 are masked and differ from the frame there
    can29 = lambda ident: [0] + bits_of(ident >> 18, 11) + [1, 1] + bits_of(ident & ones(18), 18) + [0]
    ident = 0x1F07C1E0
    logical = can29(ident)
    line, idx = can_stuff(logical)
    assert len(line) > len(logical)
    cfg = ser_cfg(33, framing=FRAMING_CAN)
    msk = ones(33) & ~(ones(8) << 1)              # ID bits 7..0 = pattern bits 8..1 (RTR = bit 0)
    hit = lc + T // 2 + idx[-1] * T
    v.append(ser_row(0, "can29_masked", ser_settings(T, 1, word(can29(ident ^ 0xA5)), msk, cfg), ser_clocks(frame(line, T, lc, 60), 0), [hit]))
    v.append(ser_row(0, "can29_wrong_id", ser_settings(T, 1, word(can29(ident ^ 0x100)), msk, cfg), ser_clocks(frame(line, T, lc, 60), 0), []))
    # plain framing takes the stuff bits as data
    v.append(ser_row(0, "can29_plain_framing", ser_settings(T, 1, word(logical), msk, ser_cfg(33, idle=CAN_IDLE)), ser_clocks(frame(line, T, lc, 60), 0), []))
    bad = list(line)                              # the first stuff bit made equal to its run: 6 equal = stuff error
    s0 = next(i for i in range(len(line)) if i not in idx)
    bad[s0] = 1 - bad[s0]
    # pattern = the bad line read with the stuff samples skipped but no error drop: only the drop keeps it from hitting
    dec, run_bit, run, k = [], None, 0, 0
    while len(dec) < 33:
        b = bad[k]
        if run == 5:
            run_bit, run = b, 1
        else:
            dec.append(b)
            run, run_bit = (run + 1 if b == run_bit else 1), b
        k += 1
    v.append(ser_row(0, "can29_stuff_error", ser_settings(T, 1, word(dec), msk, cfg), ser_clocks(frame(bad, T, lc, 60), 0), []))
    # CAN 11-bit ID + data byte 1 (N = 27: SOF, ID 11, RTR, IDE, r0, DLC 4 = 1, data 8), all bits compared
    can11 = lambda ident, d: [0] + bits_of(ident, 11) + [0, 0, 0] + bits_of(1, 4) + bits_of(d, 8)
    logical = can11(0x0F8, 0x83)
    line, idx = can_stuff(logical)
    assert len(line) > len(logical)
    cfg = ser_cfg(27, framing=FRAMING_CAN)
    hit = lc + T // 2 + idx[-1] * T
    v.append(ser_row(0, "can11_data", ser_settings(T, 1, word(logical), ones(27), cfg), ser_clocks(frame(line, T, lc, 60), 0), [hit]))
    v.append(ser_row(0, "can11_data_wrong", ser_settings(T, 1, word(can11(0x0F8, 0x82)), ones(27), cfg), ser_clocks(frame(line, T, lc, 60), 0), []))
    # CAN idle time: 12 dominant bits (dropped as a stuff error), a recessive gap, the frame. The engine counts the bit
    # centres of the gap: 5 are one too few, 6 start the frame
    for gap in (5, 6):
        p = frame([0] * 12 + [1] * gap + line, T, lc, 60)
        v.append(ser_row(0, "can11_idle_%d" % gap, ser_settings(T, 1, word(logical), ones(27), cfg), ser_clocks(p, 0),
                  [hit + (12 + gap) * T] if gap == 6 else []))
    # UART 8N1 byte 1 + byte 2 across a 3-bit-time gap (UART pair, N = 20, K = 4): the second byte starts at the second
    # start edge (lead + 13 T); hit at its stop bit sample. Plain framing samples the gap (no hit). The lead is a rest
    # of more than (T >> 1) + 3 T = 70 clocks: rest before the settings write does not count
    lead = 100
    b1, b2 = 0x4B, 0xD2
    line = uart(b1) + [1] * 3 + uart(b2)
    cfg = ser_cfg(20, idle=4, framing=FRAMING_UART_PAIR)
    hit = lead + 13 * T + T // 2 + 9 * T
    v.append(ser_row(0, "uart2_gap", ser_settings(T, 1, word(uart(b1) + uart(b2)), ones(20), cfg), ser_clocks(frame(line, T, lead, 60), 0), [hit]))
    v.append(ser_row(0, "uart2_gap_byte2_wrong", ser_settings(T, 1, word(uart(b1) + uart(b2 ^ 0x10)), ones(20), cfg), ser_clocks(frame(line, T, lead, 60), 0), []))
    v.append(ser_row(0, "uart2_gap_plain_framing", ser_settings(T, 1, word(uart(b1) + uart(b2)), ones(20), ser_cfg(20, idle=4)), ser_clocks(frame(line, T, lead, 60), 0), []))
    # I2C address + data byte (mode 1, N = 17: address 8, ACK 0, data 8); hit at the 17th rising edge
    bits = bits_of(0xA4, 8) + [0] + bits_of(0x5C, 8)
    p, rises = i2c_line(bits)
    cfg = ser_cfg(17, mode=1)
    v.append(ser_row(0, "i2c_addr_data", ser_settings(4, 1, word(bits), ones(17), cfg), ser_clocks(p, 0), [rises[16]]))
    v.append(ser_row(0, "i2c_addr_data_wrong", ser_settings(4, 1, word(bits) ^ 1, ones(17), cfg), ser_clocks(p, 0), []))
    # I2C at the fastest edge rate, every level 1 clock: START, 3 bits, a repeated START, then the address byte; T = 0 as
    # the firmware writes it. Only the repeated START puts the address into the 8 samples
    p = [(H, H)] * 40 + [(L, H)]
    for b in (1, 0, 1):
        p += [(H if b else L, L), (H if b else L, H)]
    p += [(L, H)]                                 # SDA falls while SCL is high
    for b in bits_of(0xA4, 8):
        p += [(H if b else L, L), (H if b else L, H)]
    v.append(ser_row(0, "i2c_fast_repeated_start", ser_settings(0, 1, 0xA4, 0xFF, ser_cfg(8, mode=1)), ser_clocks(p + [(L, L)] * 40, 0), [len(p) - 1]))
    # SPI at the fastest edge rate (one sampling edge per 2 beats), N = 40: the compare of the earlier samples (one clock
    # behind) must be current at the last edge; a mismatch only in pattern bit 36 must not hit
    value = 0x9A_5C3E_71B4
    p = [(L, L)] * 20 + [(L, L), (L, H)] * 2 + [(L, L)] * 60
    edges = []
    for b in bits_of(value, 40):
        d = H if b else L
        p.append((d, L))
        edges.append(len(p))
        p.append((d, H))
    p += [(L, L)] * 60
    cfg = ser_cfg(40, mode=2, idle=8)
    v.append(ser_row(0, "spi_fast40", ser_settings(4, 0, value, ones(40), cfg), ser_clocks(p, 0), [edges[-1]]))
    v.append(ser_row(0, "spi_fast40_hi_wrong", ser_settings(4, 0, value ^ 1 << 36, ones(40), cfg), ser_clocks(p, 0), []))
    # SPI pause before a word: more than 4 clock periods from edge to edge. 8 zeros, the clock at
    # rest, the word, 1 + 1 clocks per bit: rest + 1 = 8 clocks from edge to edge are no pause, 9 are
    for rest in (7, 8):
        p = [(L, L)] * 60 + [(L, L), (L, H)] * 8 + [(L, L)] * rest
        first = len(p)
        for b in bits_of(0x9A, 8):
            p += [(H if b else L, H), (H if b else L, L)]
        v.append(ser_row(0, "spi_rest_%d" % rest, ser_settings(4, 0, 0x9A, 0xFF, ser_cfg(8, mode=2, idle=8)), ser_clocks(p + [(L, L)] * 10, 0),
                  [first + 14] if rest == 8 else []))
    return v + ser_spi_pauses()


def ser_spi_pauses():
    """SPI rows with written hits: a cut word, a clock that becomes slower, a settings write"""
    H, L = SER_HIGH, SER_LOW
    v = []

    def pulses(value, n, low, high):
        """n clock pulses, `low` clocks then `high` clocks with the clock up, data = the bits of value"""
        return [(H if b else L, c) for b in bits_of(value, n) for c in [L] * low + [H] * high]
    cfg, rest = ser_cfg(8, mode=2), [(L, L)] * 40
    # a word cut after 7 bits: the first edge after the pause is not its 8th sample
    p = rest + pulses(0, 2, 1, 1) + rest + pulses(0x4D, 7, 1, 1) + rest
    v.append(ser_row(0, "spi_cut7", ser_settings(0, 0, 0x9A, 0xFF, cfg), ser_clocks(p + pulses(0x06, 8, 1, 1) + rest, 0), []))
    # the clock becomes 10 times slower: the second slow edge is a pause too, then the new period holds
    p = rest + pulses(0, 4, 1, 1) + rest
    v.append(ser_row(0, "spi_slower_clock", ser_settings(0, 0, 0x9A, 0xFF, cfg), ser_clocks(p + pulses(0x9A, 9, 10, 10) + rest, 0), [len(p) + 10 + 8 * 20]))
    # the edges before a settings write give no period: the first interval after it is no pause
    v.append(ser_row(0, "spi_write_a", ser_settings(0, 0, 0x9A, 0xFF, cfg), ser_clocks(rest + pulses(0, 4, 1, 1), 0), []))
    p = [(L, L)] * 4 + pulses(0, 1, 1, 1) + rest + pulses(0x9A, 8, 1, 1)
    v.append(ser_row(0, "spi_write_b", ser_settings(0, 0, 0x9A, 0xFF, cfg), ser_clocks(p + rest + pulses(0x9A, 8, 1, 1) + rest, 0), [len(p) + 40 + 15]))
    return v


def ser_vectors():
    """type 6 rows: the Rust PATTERNS vectors (SER_TXT, required) and the directed ones"""
    if not os.path.exists(SER_TXT):
        sys.exit("ref_model: %s missing (cargo test -p scope-core serial_rows writes it)" % SER_TXT)
    return ser_rust_vectors(SER_TXT) + ser_directed()


def gen_vectors(plan, rnd):
    """random rows: every type 0-5 x condition x DUAL / SINGLE, 3 each"""
    for ty in range(6):
        for cond in (0, 1):
            for single in (0, 1):
                for rep in range(3):
                    hi1, hi2 = rnd.randint(-40, 40), rnd.randint(-40, 40)
                    lo1, lo2 = hi1 - rnd.randint(4, 30), hi2 - rnd.randint(4, 30)
                    if rnd.random() < 0.08:
                        lo1, lo2 = hi1 + 5, hi2 + 5                  # lo > hi: no mid zone
                    T = rnd.choice([0, 1, 2, 3] + [rnd.randint(4, 24)] * 6)
                    s = dict(type=ty, cond=cond, time=T, holdoff=rnd.choice([0] * 5 + [1, 2, rnd.randint(3, 60)] * 1),
                             hi1=hi1, lo1=lo1, hi2=hi2, lo2=lo2, source=rnd.randint(0, 1), slope=rnd.randint(0, 1))
                    hi, lo = (hi2, lo2) if s["source"] else (hi1, lo1)
                    clocks = []

                    def put(a, b, arm=0, force=0):
                        clocks.append(dict(la=a, lb=b, single=single, arm=arm, force=force))
                    for _ in range(6):
                        put(-128, -128)
                    for v in (127, 127, -128, -128, -128, -128):
                        put(v, v)
                    # body: segments at levels above hi / inside / below lo / at the thresholds, ramps, noise
                    arm, arm_left = 0, 0
                    v, up = -100, 1
                    n = 0
                    while n < 360:
                        kind = 5 if ty == 4 and rnd.random() < 0.5 else rnd.randrange(6)   # slope: more slow ramps
                        dur = rnd.randint(1, 2 * T + 6)
                        for k in range(dur):
                            if kind == 0:
                                level = rnd.choice([hi + rnd.randint(0, 40), lo - rnd.randint(1, 40),
                                                    (hi + lo) // 2, hi, lo, lo + 1, hi - 1])
                                a = b = max(-128, min(127, level))
                            elif kind == 1:
                                v = max(-128, min(127, v + rnd.choice([-1, 1]) * rnd.randint(1, 12)))
                                a, b = v, max(-128, min(127, v + rnd.randint(-6, 6)))
                            elif kind == 2:
                                a, b = rnd.randint(-128, 127), rnd.randint(-128, 127)
                            elif kind == 3:
                                c = rnd.choice([hi, lo])
                                a, b = max(-128, min(127, c + rnd.randint(-3, 3))), max(-128, min(127, c + rnd.randint(-3, 3)))
                            elif kind == 5:   # slow ramp through the band (slope '>' times), bouncing outside it
                                v = max(-128, min(127, v + up * rnd.randint(0, 2)))
                                if (up > 0 and v > hi + 15) or (up < 0 and v < lo - 15):
                                    up = -up
                                a = b = v
                            else:   # runt-like excursions: idle -> mid -> idle / to active
                                ph = k % 8
                                top = rnd.choice([(hi + lo) // 2, hi + 5])
                                base = lo - 20 if not s["slope"] else hi + 20
                                a = b = max(-128, min(127, base if ph < 4 else top))
                            if arm_left == 0:
                                arm = 1 - arm
                                arm_left = rnd.randint(6, 50) if arm else rnd.randint(1, 12)
                            else:
                                arm_left -= 1
                            put(a, b, arm, int(rnd.random() < 0.01))
                            n += 1
                    for _ in range(4):
                        put(-128, -128)
                    plan.append(Row(s, clocks, 0, "", None))


# Boundary vectors. Every vector: 12-clock prefix (settings restart), then scenarios, each with a 14-clock
# idle lead; hi 20 / lo -20, idle -+60, mid 0, active +-60 (falling slope: mirrored). arm is high from 4 clocks before the
# scenario's first sample change to 1 clock after the nominal event clock (beat + EV), low in between (re-arm >= 5 clocks).
# The expected beats are hand-derived from docs/33 §2.1 (the event belongs to the ending beat; elapsed = clock difference of the
# ending and the starting sample, both slots of a clock count as that clock) and listed in BOUND_EXPECT.
BOUND_LEAD = 14


def _bound_clocks(smp, k, wins, single):
    n = len(smp) // k
    return [dict(la=smp[k * i], lb=smp[k * i + k - 1], single=single, arm=int(any(a <= i <= b for a, b in wins)), force=0)
            for i in range(n)]


def bound_vec(plan, label, ty, cond, T, fall, single, scens):
    """type 1 pulse: scens (e, p0, p1) = active from slot p0 of clock c0 until slot p1 of clock c0 + e (elapsed e);
    type 4 slope: (e, pL, pA, jump) = leaves idle in slot pL of clock cL (jump: that sample is already active), first
    active sample in slot pA of clock cL + e (elapsed e; a jump = elapsed 0); type 2 timeout: scens = [pe, ...] the slot of
    the edge to idle of each active / idle cycle (idle stay 12 clocks)"""
    k = 2 if single else 1
    idl, act, mid = (60, -60, 0) if fall else (-60, 60, 0)
    ip, ap = (127, -128) if fall else (-128, 127)
    wins = []
    if ty == 2:
        smp = [ip] * (6 * k) + [ap] * (6 * k)
        ce = 12
        for pe in scens:
            smp += [act] * (k * ce + pe - len(smp))
            ca = ce + 12
            smp += [idl] * (k * ca - len(smp))
            wins.append((ce + 1, ce + T + 2 + EV))        # the timeout is due at beat ce + T + 1
            ce = ca + 6
        smp += [ip] * (4 * k)
    else:
        smp = [ip] * (6 * k) + [ap] * (2 * k) + [ip] * (4 * k)
        cur = 12
        for sc in scens:
            if ty == 1:
                e, p0, p1 = sc
                c0 = cur + BOUND_LEAD
                c1 = c0 + e
                smp += [idl] * (k * c0 + p0 - len(smp)) + [act] * (k * c1 + p1 - (k * c0 + p0))
                smp += [idl] * (k * (c1 + 1) - len(smp))
                wins.append((c0 - 4, c1 + EV + 1))
                cur = c1 + 1
            else:
                e, pL, pA, jump = sc
                cL = cur + BOUND_LEAD
                sL = k * cL + pL
                sA = sL if jump else k * (cL + e) + pA
                cA = sA // k
                smp += [idl] * (sL - len(smp)) + [mid] * (sA - sL)
                smp += [act] * (k * (cA + 6) - len(smp))
                wins.append((cL - 4, cA + EV + 1))
                cur = cA + 6
        smp += [idl] * (12 * k) + [ip] * (4 * k)
    s = dict(type=ty, cond=cond, time=T, holdoff=0, hi1=20, lo1=-20, hi2=20, lo2=-20, source=len(plan) & 1, slope=fall)
    plan.append(Row(s, _bound_clocks(smp, k, wins, single), 0, label, real(BOUND_EXPECT[label])))


def bound_matrix(plan):
    """pulse (1) and slope (4) x ">" / "<" x DUAL / SINGLE x T 0..3 (rising; falling for T = 1), elapsed around T and 0;
    timeout (2) T 0..2 DUAL / SINGLE"""
    names = {1: "pulse", 4: "slope"}
    for ty in (1, 4):
        for fall, ts in ((0, (0, 1, 2, 3)), (1, (1,))):
            for cond in (0, 1):
                for single in (0, 1):
                    for T in ts:
                        label = "bnd_%s_%s_T%d_%s_%s" % (names[ty], "lt" if cond else "gt", T, "S" if single else "D",
                                                         "fall" if fall else "rise")
                        if not single:
                            es = sorted(x for x in {T - 1, T, T + 1, T + 2} if x >= 1)
                            scens = [(e, 0, 0) if ty == 1 else (e, 0, 0, 0) for e in es]
                            if ty == 4:
                                scens.append((0, 0, 0, 1))                           # jump idle -> active
                        else:
                            es = sorted(x for x in {0, 1, T - 1, T, T + 1} if x >= 0)
                            scens = []
                            for e in es:
                                for p0, p1 in (((0, 1),) if e == 0 else ((0, 0), (1, 0), (0, 1), (1, 1))):
                                    scens.append((e, p0, p1) if ty == 1 else (e, p0, p1, 0))
                            if ty == 4:
                                scens += [(0, 0, 0, 1), (0, 1, 0, 1)]               # jumps: slot 0 -> 1, slot 1 -> 0 of the next clock
                        bound_vec(plan, label, ty, cond, T, fall, single, scens)
    for fall, ts in ((0, (0, 1, 2)), (1, (1,))):
        for single in (0, 1):
            for T in ts:
                label = "bnd_tmo_T%d_%s_%s" % (T, "S" if single else "D", "fall" if fall else "rise")
                bound_vec(plan, label, 2, 0, T, fall, single, [0, 1, 0] if single else [0, 0, 0])


def bound_long(plan):
    """pulse T = 65535 / 65536 / 65537, elapsed T-1, T, T+1, both conditions (DUAL, ~200k clocks per vector), and the
    SINGLE "<" T = 65536 vector with elapsed 0 (same clock) and 1 (slot 1 -> slot 0 of the next clock); the pulse ">" at
    T = 131073 (above 2^17) with elapsed T (no event) and T + 1 only"""
    for T in (65535, 65536, 65537):
        for cond in (0, 1):
            label = "bnd_long_pulse_%s_T%d" % ("lt" if cond else "gt", T)
            bound_vec(plan, label, 1, cond, T, 0, 0, [(e, 0, 0) for e in (T - 1, T, T + 1)])
    label = "bnd_long_pulse_lt_T65536_S_e0"
    bound_vec(plan, label, 1, 1, 65536, 0, 1, [(0, 0, 1), (1, 1, 0), (0, 0, 1)])
    label = "bnd_long_pulse_gt_T131073"
    bound_vec(plan, label, 1, 0, 131073, 0, 0, [(e, 0, 0) for e in (131073, 131074)])


BOUND_EXPECT = {      # label -> beats of the real events (vector-relative), derived by hand from docs/33 §2.1, see above
    'bnd_long_pulse_gt_T131073': [262188],
    'bnd_long_pulse_gt_T65535': [196661],
    'bnd_long_pulse_gt_T65536': [196664],
    'bnd_long_pulse_gt_T65537': [196667],
    'bnd_long_pulse_lt_T65535': [65560],
    'bnd_long_pulse_lt_T65536': [65561],
    'bnd_long_pulse_lt_T65536_S_e0': [26, 42, 57],
    'bnd_long_pulse_lt_T65537': [65562],
    'bnd_pulse_gt_T0_D_rise': [27, 44],
    'bnd_pulse_gt_T0_S_rise': [42, 58, 74, 90],
    'bnd_pulse_gt_T1_D_fall': [44, 62],
    'bnd_pulse_gt_T1_D_rise': [44, 62],
    'bnd_pulse_gt_T1_S_fall': [107, 124, 141, 158],
    'bnd_pulse_gt_T1_S_rise': [107, 124, 141, 158],
    'bnd_pulse_gt_T2_D_rise': [62, 81],
    'bnd_pulse_gt_T2_S_rise': [176, 194, 212, 230],
    'bnd_pulse_gt_T3_D_rise': [65, 85],
    'bnd_pulse_gt_T3_S_rise': [249, 268, 287, 306],
    'bnd_pulse_lt_T0_D_rise': [],
    'bnd_pulse_lt_T0_S_rise': [],
    'bnd_pulse_lt_T1_D_fall': [],
    'bnd_pulse_lt_T1_D_rise': [],
    'bnd_pulse_lt_T1_S_fall': [26],
    'bnd_pulse_lt_T1_S_rise': [26],
    'bnd_pulse_lt_T2_D_rise': [27],
    'bnd_pulse_lt_T2_S_rise': [26, 42, 58, 74, 90],
    'bnd_pulse_lt_T3_D_rise': [28],
    'bnd_pulse_lt_T3_S_rise': [26, 42, 58, 74, 90, 107, 124, 141, 158],
    'bnd_slope_gt_T0_D_rise': [27, 49],
    'bnd_slope_gt_T0_S_rise': [47, 68, 89, 110],
    'bnd_slope_gt_T1_D_fall': [49, 72],
    'bnd_slope_gt_T1_D_rise': [49, 72],
    'bnd_slope_gt_T1_S_fall': [132, 154, 176, 198],
    'bnd_slope_gt_T1_S_rise': [132, 154, 176, 198],
    'bnd_slope_gt_T2_D_rise': [72, 96],
    'bnd_slope_gt_T2_S_rise': [221, 244, 267, 290],
    'bnd_slope_gt_T3_D_rise': [75, 100],
    'bnd_slope_gt_T3_S_rise': [314, 338, 362, 386],
    'bnd_slope_lt_T0_D_rise': [],
    'bnd_slope_lt_T0_S_rise': [],
    'bnd_slope_lt_T1_D_fall': [92],
    'bnd_slope_lt_T1_D_rise': [92],
    'bnd_slope_lt_T1_S_fall': [26, 218, 238],
    'bnd_slope_lt_T1_S_rise': [26, 218, 238],
    'bnd_slope_lt_T2_D_rise': [27, 116],
    'bnd_slope_lt_T2_S_rise': [26, 47, 68, 89, 110, 310, 330],
    'bnd_slope_lt_T3_D_rise': [28, 120],
    'bnd_slope_lt_T3_S_rise': [26, 47, 68, 89, 110, 132, 154, 176, 198, 406, 426],
    'bnd_tmo_T0_D_rise': [13, 31, 49],
    'bnd_tmo_T0_S_rise': [13, 31, 49],
    'bnd_tmo_T1_D_fall': [14, 32, 50],
    'bnd_tmo_T1_D_rise': [14, 32, 50],
    'bnd_tmo_T1_S_fall': [14, 32, 50],
    'bnd_tmo_T1_S_rise': [14, 32, 50],
    'bnd_tmo_T2_D_rise': [15, 33, 51],
    'bnd_tmo_T2_S_rise': [15, 33, 51],
}


def gen_directed(plan):
    """directed runt, timeout and window rows. The expected beats are derived by hand from the pulse ends (see each row).
    Sample streams: DUAL one sample per clock (both lanes), SINGLE two per clock (slot 0, slot 1), so pulse ends fall
    into both slots."""
    rnd = random.Random(SEED + 1)

    def vec(label, expect, hi, lo, fall, samples, single):
        s = dict(type=3, cond=0, time=0, holdoff=0, hi1=hi, lo1=lo, hi2=hi, lo2=lo, source=len(plan) & 1, slope=fall)
        clocks = []

        def put(a, b, arm):
            clocks.append(dict(la=a, lb=b, single=single, arm=arm, force=0))
        for _ in range(6):
            put(-128, -128, 0)
        for v in (127, 127, -128, -128, -128, -128):
            put(v, v, 0)
        pairs = [(samples[k], samples[k + 1]) for k in range(0, len(samples) - 1, 2)] if single else [(x, x) for x in samples]
        for k, (a, b) in enumerate(pairs):
            put(a, b, int((k - EV + RUNT_ARM_PHASE) % 12 != 0))   # re-armed every 12 clocks: every qualifying runt can show
        for _ in range(4):
            put(-128, -128, 0)
        plan.append(Row(s, clocks, 0, label, real(expect)))

    def pulses(idle, peaks, mid_len, gap):
        """idle, then per peak: mid_len samples ramping to the peak and back, gap idle samples"""
        out = [idle] * 8
        for pk in peaks:
            out += [pk] * mid_len + [idle] * gap
        return out
    for single in (0, 1):
        # +-1-code dither at the idle threshold (runs of 1..24 samples at thr - 1, thr, thr + 1), both polarities
        for fall in (0, 1):
            hi, lo = 40, 0
            thr = hi if fall else lo
            idle = 60 if fall else -20
            smp = [idle] * 8
            while len(smp) < 400:
                smp += [thr + rnd.choice((-1, 0, 1))] * rnd.randint(1, 24)
            vec("dither +-1 at the idle threshold %s %s" % ("falling" if fall else "rising", "SINGLE" if single else "DUAL"),
                [], hi, lo, fall, smp, single)
        # shallow (3 codes past the idle threshold) vs deep (4 codes): rising / falling
        for fall in (0, 1):
            hi, lo = 40, 0
            sg = -1 if fall else 1
            thr, idle = (hi, 60) if fall else (lo, -20)
            vec("runt peak 3 codes %s %s" % ("falling" if fall else "rising", "SINGLE" if single else "DUAL"), [], hi, lo, fall,
                pulses(idle, [thr + sg * d for d in (1, 2, 3, 3, 2, 3)], 8, 9), single)
            vec("runt peak 4 codes %s %s" % ("falling" if fall else "rising", "SINGLE" if single else "DUAL"),
                [20, 28, 37, 54] if single else [28, 62, 79, 96, 113], hi, lo, fall,
                pulses(idle, [thr + sg * d for d in (4, 5, 10, 4, 20, 4)], 8, 9), single)
    # narrow bands (hi - lo <= 4: a sample 4 codes past the idle threshold is active, no runt) and the saturation ends
    vec("narrow band hi = lo + 3 rising", [], 3, 0, 0, pulses(-20, [1, 2, 3, 2, 3, 1], 6, 7), 0)
    vec("narrow band hi = lo + 4 falling", [], 4, 0, 1, pulses(30, [3, 2, 0, 1, -5, 2], 6, 7), 0)
    vec("band hi = lo + 5 rising: peak lo + 4 fires", [19, 25], 5, 0, 0, pulses(-20, [4, 4, 3, 4], 6, 7), 1)
    vec("saturated inner 127 rising (lo 124)", [], 127, 124, 0, pulses(100, [125, 126, 127, 126], 6, 7), 0)
    vec("saturated inner -128 falling (hi -125)", [], -125, -128, 1, pulses(-100, [-126, -127, -128, -127], 6, 7), 1)
    vec("inner 124 rising (lo 120): peak 124 fires", [26, 52], 127, 120, 0, pulses(100, [124, 123, 126], 6, 7), 0)
    vec("inner -124 falling (hi -120): peak -124 fires", [19], -120, -127, 1, pulses(-100, [-124, -123, -126], 6, 7), 1)

    # Timeout (type 2) due as a level. DUAL rising, hi 20 / lo -20, T = 10; the 12-clock
    # prefix as above (arm low); body from clock 12: active (60) clocks 12..17, the edge to idle at beat 18, idle (-60)
    # to the end -> due from beat 29. Expect = the vector-relative beats of the real events
    def tmo(label, holdoff, active, arm_low, n, expect):
        s = dict(type=2, cond=0, time=10, holdoff=holdoff, hi1=20, lo1=-20, hi2=20, lo2=-20, source=0, slope=0)
        clocks = [dict(la=v, lb=v, single=0, arm=0, force=0) for v in [-128] * 6 + [127, 127] + [-128] * 4]
        for k in range(12, n):
            v = 60 if any(a <= k < b for a, b in active) else -60
            clocks.append(dict(la=v, lb=v, single=0, arm=int(not any(a <= k < b for a, b in arm_low)), force=0))
        clocks += [dict(la=-128, lb=-128, single=0, arm=0, force=0)] * 4
        plan.append(Row(s, clocks, 0, label, real(expect)))
    # tmo_late_arm: one edge to idle, idle to the end; arm low until 5 clocks after the expiry's event clock:
    # the timeout fires once at the first armed clock, for the beat that is there then (34)
    tmo("tmo_late_arm", 0, [(12, 18)], [(23 + EV, 34 + EV)], 80, [34])
    # tmo_in_holdoff: holdoff 40; stay 1 fires for beat 29 (real, loads the holdoff: free from 42 beats later); arm
    # low for 2 clocks after that event (the re-arm, high otherwise); active 38..41, edge to idle at beat 42 -> due at
    # beat 53, inside the holdoff -> fires once when the holdoff ends, beat 71
    tmo("tmo_in_holdoff", 40, [(12, 18), (38, 42)], [(31 + EV, 33 + EV)], 100, [29, 71])

    # window dither: type 5 with the minimum firmware band (13 codes: hi 6, lo -6, inner band [lo + 4, hi - 4]
    # = [-2, 2], 5 codes; mcu/scope-core acq.rs band_codes). Per vector one threshold X (hi or lo) is crossed 3 times
    # out of the band and 3 times into it, each crossing slow with +-1-code dither at X (runs of X - 1, X, X + 1 on the
    # outside side, of the mid codes between X and the inner band on the inside side). Expectation literal from the
    # construction, not from the model: rising (leave) = one event at the FIRST sample at / past X after the inner band,
    # falling (enter) = one event at the FIRST inner sample after the outside; 0 events of the other direction.
    # Clock plan: every sample change on an even body clock (DUAL: a sample held 2 clocks; SINGLE: the pair (a, b) then
    # (b, b)), arm high on every other clock, the one in which an even beat is decided (arm rise there: one event per arm
    # rise never hides a second qualified beat).
    wrnd = random.Random(SEED + 2)
    W_HI, W_LO = 6, -6

    def wcross(x, out_sign, leave):
        """samples of one slow crossing of threshold x and the index (in this list) of its event sample; out_sign = +1
        for hi (outside above), -1 for lo; leave = inner -> outside, else outside -> inner"""
        mid_side = [x - out_sign * k for k in (1, 2, 3)]            # mid codes between x and the inner band (not inner)
        dith = [x - out_sign, x, x + out_sign]                       # +-1 code at x (x - out_sign is mid)
        inner_edge = x - out_sign * 4                                # hi - 4 / lo + 4: first inner code
        far = x + out_sign * 20
        if leave:
            pre = [0, inner_edge] + [wrnd.choice(mid_side) for _ in range(wrnd.randint(3, 9))]
            post = [wrnd.choice(dith) for _ in range(wrnd.randint(6, 16))] + [far] * 4
            return pre + [x] + post, len(pre)
        pre = [far] * 4 + [wrnd.choice(dith) for _ in range(wrnd.randint(6, 16))] + [wrnd.choice(mid_side) for _ in range(wrnd.randint(3, 9))]
        return pre + [inner_edge, 0, 0], len(pre)

    def wvec(label, thr, fall, single):
        out_sign = 1 if thr == "hi" else -1
        x = W_HI if thr == "hi" else W_LO
        smp, at = [x + out_sign * 20] * 4, []                       # start outside on X's side (no inside: no event)
        for _ in range(3):
            for leave in (False, True):
                part, k = wcross(x, out_sign, leave)
                if leave != bool(fall):                              # rising = leave events, falling = enter events
                    at.append(len(smp) + k)
                smp += part
        smp += [x + out_sign * 20] * (len(smp) & 1)                  # even count (SINGLE pairs)
        s = dict(type=5, cond=0, time=0, holdoff=0, hi1=W_HI, lo1=W_LO, hi2=W_HI, lo2=W_LO, source=len(plan) & 1,
                 slope=fall)
        clocks = [dict(la=v, lb=v, single=single, arm=0, force=0) for v in [-128] * 6 + [127, 127] + [-128] * 4]
        if single:
            pairs = [(smp[k], smp[k + 1]) for k in range(0, len(smp), 2)]
            body = [p for a, b in pairs for p in ((a, b), (b, b))]
            beats = [2 * (i // 2) for i in at]                       # sample i is in pair i // 2 at body clock 2 (i // 2)
        else:
            body = [(v, v) for v in smp for _ in (0, 1)]
            beats = [2 * i for i in at]
        for k, (a, b) in enumerate(body):
            clocks.append(dict(la=a, lb=b, single=single, arm=(12 + k + EV + 1) & 1, force=0))
        clocks += [dict(la=-128, lb=-128, single=single, arm=0, force=0)] * 4
        plan.append(Row(s, clocks, 0, label, real(12 + b for b in beats)))
    for single in (0, 1):
        for thr in ("hi", "lo"):
            for fall in (0, 1):
                wvec("window dither +-1 at %s %s %s" % (thr, "falling (enter)" if fall else "rising (leave)",
                                                        "SINGLE" if single else "DUAL"), thr, fall, single)
    bound_matrix(plan)


def cfg_change_rows(plan):
    """timer state across a settings change: pairs of consecutive rows A, B. A has no event, those of B are written. B has no prefix and other
    timed settings than A; A runs with arm low, B arms at its clock 0 (a rise); no timer restart in B's clocks 0-1.
    hi 20 / lo -20, active 60, idle -60.
    cfg_lt (stale '<', condition + limit write): A = pulse '>' 200, edge to active at A clock 6, active to A's end;
      B = pulse '<' 100: B's first edge to idle at clock 10 (elapsed 40 < 100 from the stale start) must not qualify;
      the 2nd pulse (active 20..29, edge to idle at 30, elapsed 10 < 100) = the one event, beat 30.
    cfg_gt (stale '>', limit-only write): A = pulse '>' 5, edge to active at A clock 6, active 60 clocks; B = pulse
      '>' 50: B's first edge to idle at clock 10 (elapsed 70 > 50 from the stale start) must not qualify; the 2nd
      pulse (active 20..79, edge to idle at 80, elapsed 60 > 50) = the one event, beat 80.
    cfg_tmo (stale timeout, limit-only write): A = timeout T = 10, edge to idle at A clock 14, A ends at clock 19 idle
      (due at beat 25: pending, not yet due); B = timeout T = 3, idle with arm high: the stale idle stay must not fire
      (it would at beat 3); B's own stay begins with the restart beat 2, due at beat 2 + 3 + 1 = 6. Arm stays high: one event.
    cfg_ty (stale start, type-only write: the limit T - 1 = 9 stays): A = timeout T = 10, edge to active at A clock 6,
      active to A's end; B = pulse '>' 10: B's first edge to idle at clock 10 (elapsed 40 > 10 from the stale start)
      must not qualify; the 2nd pulse (active 20..39, edge to idle at 40, elapsed 20 > 10) = the one event, beat 40."""
    def clocks(levels, arm):
        return [dict(la=v, lb=v, single=0, arm=arm, force=0) for v in levels]
    sa = dict(type=1, cond=0, time=200, holdoff=0, hi1=20, lo1=-20, hi2=20, lo2=-20, source=0, slope=0)
    lt_a, lt_b = (sa, clocks([-128] * 6 + [60] * 30, 0)), \
        (dict(sa, cond=1, time=100), clocks([60] * 10 + [-60] * 10 + [60] * 10 + [-60] * 10 + [-128] * 4, 1))
    ga = dict(sa, time=5)
    gt_a, gt_b = (ga, clocks([-128] * 6 + [60] * 60, 0)), \
        (dict(ga, time=50), clocks([60] * 10 + [-60] * 10 + [60] * 60 + [-60] * 10 + [-128] * 4, 1))
    ta = dict(sa, type=2, time=10)
    tm_a, tm_b = (ta, clocks([-128] * 6 + [60] * 8 + [-60] * 5, 0)), \
        (dict(ta, time=3), clocks([-60] * 10 + [60] * 6 + [-60] * 40 + [-128] * 4, 1))
    ty_a, ty_b = (ta, clocks([-128] * 6 + [60] * 30, 0)), \
        (dict(ta, type=1), clocks([60] * 10 + [-60] * 10 + [60] * 20 + [-60] * 10 + [-128] * 4, 1))
    for label, a, b, beat in (("cfg_lt", lt_a, lt_b, 30), ("cfg_gt", gt_a, gt_b, 80), ("cfg_tmo", tm_a, tm_b, 6),
                              ("cfg_ty", ty_a, ty_b, 40)):
        plan += [Row(*a, 0, label + ": before", []), Row(*b, 0, label, real([beat]))]


# ---- literal rows: check groups with written-out expected events --------------------------------------------------
# The expected beats and lanes below are written down from the stimulus, never taken from Model. A mismatch prints
# "BAD group <number>" besides the "BAD ref type" line.
G_EDGE, G_LANE, G_FORCE, G_RUNT, G_HOLDOFF, G_SLOPE, G_LONG_T, G_SLOW, G_SER_NEXT, G_RESYNC, G_SLIDE, G_HOLD_MAX, \
    G_RESTART, G_RESTART_SER, G_APPLY, G_SER_LONG, G_TIMEOUT_ONCE, G_SER_IDLE, G_WRITE_DC, G_WRITE_HOLDOFF, \
    G_WRITE_I2C, G_SER_RANDOM, G_WRITE_IDLE = range(1, 24)
LIT_LEAD = 9 + EV         # entries before the body, arm low: low, high, low long enough that this edge is over before arm


def literal(out, group, label, body, expect, single=0, arm_low=None, force=(), quiet=0, **settings):
    """append a row. body: per beat one level (DUAL, on the source's lane; the
    other lane carries the inverted signal) or a pair (SINGLE). expect: [(body beat, lane)] of real events or
    [(body beat, lane, 1)] of forced ones. arm is high over the body and low for one clock after each expected event
    (arm_low: these body clocks instead), so every further event would show. quiet: clocks added at the end."""
    s = dict(type=0, cond=0, time=0, holdoff=0, hi1=20, lo1=-20, hi2=20, lo2=-20, source=0, slope=0)
    s.update(settings)
    events = [(LIT_LEAD + e[0], e[1], e[2] if len(e) > 2 else 0) for e in expect]
    low = [b + EV + 1 for b, _, _ in events] if arm_low is None else [LIT_LEAD + k for k in arm_low]
    levels = [-128] * 6 + [127, 127] + [-128] * (LIT_LEAD - 8) + list(body) + [body[-1]] * (EV + 4 + quiet)
    clocks = []
    for i, v in enumerate(levels):
        a, b = v if isinstance(v, tuple) else ((v, v) if single or i < LIT_LEAD else ((-v, v) if s["source"] else (v, -v)))
        clocks.append(dict(la=a, lb=b, single=single, arm=int(i >= LIT_LEAD and i not in low),
                           force=int(i - LIT_LEAD in force)))
    out.append(Row(s, clocks, group, label, events))


def runs(*parts):
    """a body from (level or pair, number of beats) parts"""
    return [v for v, n in parts for _ in range(n)]


def literal_rows():
    out = []
    forced = lambda f: (f + FORCE_DELAY - EV, 0, 1)       # the forced event of a strobe in body clock f
    # hysteresis edge, thresholds 20 / -20: 19 is not high, 20 is; -19 does not re-arm the edge, -20 does
    for src in (0, 1):
        for fall in (0, 1):
            sg = -1 if fall else 1
            lv = lambda *parts: runs(*((sg * v, n) for v, n in parts))
            head = [(60, 4)] if fall else []               # falling: the prefix ends low, so go high first (no event)
            o = 4 * fall
            body = runs(*head) + lv((-60, 4), (60, 6), (-60, 6), (19, 4), (20, 4), (-19, 4), (20, 4), (-20, 4), (20, 4))
            literal(out, G_EDGE, "edge source %d %s" % (src, "falling" if fall else "rising"), body,
                    [(o + 4, 0), (o + 20, 0), (o + 36, 0)], source=src, slope=fall)
    # lane = the slot of the sample that ends the event (SINGLE)
    I, A, M = -60, 60, 0
    for sg in (1, -1):
        pr = lambda *parts: runs(*(((sg * a, sg * b), n) for a, b, n in parts))
        fall = int(sg < 0)
        lead = [(60, 60)] * 4 if fall else []
        o = len(lead)
        literal(out, G_LANE, "lane edge", lead + pr((I, I, 4), (A, A, 4), (I, I, 4), (I, A, 1), (A, A, 3), (I, I, 4), (A, I, 1), (I, I, 4)),
                [(o + 4, 0), (o + 12, 1), (o + 20, 0)], single=1, slope=fall)
        # pulse "> 2": ends in slot 0 / in slot 1. Falling: the lead-in ends low (more than 2 clocks), so the first
        # high sample ends a low pulse
        literal(out, G_LANE, "lane pulse", lead + pr((I, I, 4), (A, A, 6), (I, I, 4), (A, A, 6), (A, I, 1), (I, I, 4)),
                [(0, 0)] * fall + [(o + 10, 0), (o + 20, 1)], single=1, slope=fall, type=1, time=2)
        # slope "> 2": reaches active in slot 0 / in slot 1
        literal(out, G_LANE, "lane slope", lead + pr((I, I, 4), (M, M, 5), (A, A, 3), (I, I, 4), (M, M, 5), (M, A, 1), (A, A, 3)),
                [(o + 9, 0), (o + 21, 1)], single=1, slope=fall, type=4, time=2)
    # window: leaves the band in slot 1 / in slot 0; enters it in slot 1 / in slot 0
    literal(out, G_LANE, "lane window leave", runs(((A, A), 4), ((M, M), 4), ((M, A), 1), ((A, A), 3), ((M, M), 4), ((A, A), 4)),
            [(8, 1), (16, 0)], single=1, type=5)
    literal(out, G_LANE, "lane window enter", runs(((A, A), 4), ((A, M), 1), ((M, M), 3), ((A, A), 4), ((M, M), 4)),
            [(4, 1), (12, 0)], single=1, type=5, slope=1)
    # slope: the time runs from the last leaving of idle. First edge: idle left at beat 4, back at 12, left again at 16,
    # active at 21 = 5 clocks; second edge: 28 to 40 = 12 clocks
    for fall in (0, 1):
        sg, lead = (-1, [60] * 4) if fall else (1, [])         # falling: the prefix ends low, so go high first (no event)
        body = lead + runs(*((sg * v, n) for v, n in ((I, 4), (M, 8), (I, 4), (M, 5), (A, 3), (I, 4), (M, 12), (A, 3))))
        for cond, at in ((0, 40), (1, 21)):
            literal(out, G_SLOPE, "slope %s 10, idle left twice, %s" % ("<" if cond else ">", "falling" if fall else "rising"),
                    body, [(len(lead) + at, 0)], type=4, cond=cond, time=10, slope=fall)
    # forced event: one per arm, none while arm is low, lane 0
    literal(out, G_FORCE, "force", [I] * 50, [forced(10), forced(22), forced(36)], force=(10, 14, 22, 30, 36),
            arm_low=[20, 28, 29, 30, 31, 32, 33])
    # force and a real event in the same clock: the event is the real one
    literal(out, G_FORCE, "force with edge", runs(((I, I), 10), ((I, A), 1), ((A, A), 10)), [(10, 1)], single=1,
            force=(10 + EV - FORCE_DELAY,))
    # a forced event passes the holdoff (40) and does not restart it: 35 beats after the real event is too early, 42 is not
    literal(out, G_FORCE, "force in holdoff", runs((I, 10), (A, 3), (I, 32), (A, 3), (I, 4), (A, 3), (I, 5)),
            [(10, 0), forced(26), (52, 0)], force=(26,), holdoff=40, quiet=40)
    # runt: the stay between the thresholds must last 2 clocks
    for sg in (1, -1):
        fall = int(sg < 0)
        lead = [60] * 4 if fall else []
        o = len(lead)
        literal(out, G_RUNT, "runt width", lead + runs(*((sg * v, n) for v, n in (
            (I, 4), (M, 1), (I, 5), (M, 2), (I, 6), (M, 3), (I, 5), (M, 2), (A, 3), (I, 4)))),
            [(o + 12, 0), (o + 21, 0)], type=3, slope=fall)
        pr = lambda *parts: runs(*(((sg * a, sg * b), n) for a, b, n in parts))
        # SINGLE: slot 1 of clock 4 to slot 0 of clock 6 (2 clocks); 12 to 13 (1); 20 to slot 1 of 22 (2); within 28 (0)
        literal(out, G_RUNT, "runt width SINGLE", [(60, 60)] * o + pr(
            (I, I, 4), (I, M, 1), (M, M, 1), (I, I, 6), (M, M, 1), (M, I, 1), (I, I, 6), (M, M, 2), (M, I, 1), (I, I, 5),
            (M, I, 1), (I, I, 4)), [(o + 6, 0), (o + 22, 1)], single=1, type=3, slope=fall)
    # pulse width = from reaching the upper threshold to reaching the lower one: beats 7 to 16 = 9
    for T, ev in ((8, [(16, 0)]), (9, [])):
        literal(out, G_SLOW, "pulse with slow edges > %d" % T, runs((I, 4), (M, 3), (A, 4), (M, 5), (I, 5)), ev, type=1, time=T)
    # long time limits, short signals: "shorter than" fires, "longer than" and timeout do not
    for T in (1 << 17, 1 << 20, 1 << 24, 1 << 31, (1 << 32) - 1):
        for cond in (1, 0):
            literal(out, G_LONG_T, "pulse T %d cond %d" % (T, cond), runs((I, 4), (A, 6), (I, 10)), [(10, 0)] if cond else [],
                    type=1, cond=cond, time=T)
            literal(out, G_LONG_T, "slope T %d cond %d" % (T, cond), runs((I, 4), (M, 5), (A, 10)), [(9, 0)] if cond else [],
                    type=4, cond=cond, time=T)
        literal(out, G_LONG_T, "timeout T %d" % T, runs((I, 4), (A, 6), (I, 30)), [], type=2, time=T)
    # a fired timeout stays due for the beats that are already on the way to the event; the arm that rises again two clocks
    # after the event must not take one of them
    for T in (10, 11):
        literal(out, G_TIMEOUT_ONCE, "timeout T %d, armed again two clocks after the event" % T, runs((I, 4), (A, 6), (I, 40)),
                [(10 + T + 1, 0)], type=2, time=T)
    # holdoff: an edge in every clock (slot 1): the next event comes H + 2 beats later; H = 0 is no holdoff, as
    # arm must go low once between two events
    for H, gap in ((0, 2), (1, 3), (2, 4), (3, 5), (17, 19), (300, 302), (5000, 5002)):
        literal(out, G_HOLDOFF, "holdoff %d" % H, runs(((I, I), 8), ((I, A), 3 * gap + 1), ((I, I), 1)),
                [(8 + n * gap, 1) for n in range(4)], single=1, holdoff=H, quiet=H)
    return out


def restart_rows():
    """a write in clock 0 of the second vector of each pair; beat SETTLE = 2 is the restart beat. An edge at beat
    k = 0 .. 4 = two and one beats before that beat, at it, and one and two after it: only the last two count"""
    out = []
    base = dict(type=0, cond=0, time=0, holdoff=0, hi1=20, lo1=-20, hi2=20, lo2=-20, source=0, slope=0)

    def pair(group, label, before, settings, body, events, other=-60, rest=20):
        literal(out, group, label + ": before", runs((before, rest)), [], arm_low=range(rest + 20), **dict(settings[0]))
        s = dict(base, **settings[1])
        clocks = [dict(la=other if s["source"] else v, lb=v if s["source"] else other, single=0, arm=1, force=0) for v in body]
        out.append(Row(s, clocks + [dict(clocks[-1], arm=0)] * 8, group, label, [(b, 0, 0) for b in events]))

    L, H = -60, 60
    for k in range(5):
        new = k > SETTLE
        # the same values are written again: only a pulse / a frame that starts after the write counts.
        # The line that is idle at the restart beat (k <= SETTLE) starts its time there
        t10 = dict(type=1, time=10)
        pair(G_RESTART, "restart, pulse starts at %d" % k, L, (t10, t10), runs((L, k), (H, 20), (L, 12)), [k + 20] * new)
        t10 = dict(type=2, time=10)
        pair(G_RESTART, "restart, idle stay starts at %d" % k, H, (t10, t10), runs((H, k), (L, 24)), [max(k, SETTLE) + 11])
        ser = dict(type=6, time=16, slope=1, ser_pattern=0, ser_mask=3, ser_cfg=ser_cfg(2))       # 2 samples: 8, 24
        pair(G_RESTART_SER, "restart, serial frame starts at %d" % k, H, (ser, ser), runs((H, k), (L, 44)), [k + 24] * new)
        # each setting changes at the same beat
        pair(G_APPLY, "slope written, falling edge at %d" % k, H, ({}, dict(slope=1)), runs((H, k), (L, 16)), [k] * new)
        pair(G_APPLY, "level raised, peak at %d" % k, L, ({}, dict(hi1=50)), runs((L, k), (30, 1), (L, 16)), [])
        pair(G_APPLY, "source written, CH2 peak at %d" % k, L, ({}, dict(source=1)), runs((L, k), (H, 1), (L, 16)), [k] * new)
    # a write while armed on constant levels: the state changes by the write alone, that is no event and no time counts from
    # it, but for the timeout: the level write makes the line idle, so it fires T after the restart beat. The signal moves only
    # at the end, with one real event of the new settings in all the other rows
    def on_dc(label, dc, new, body, events, **before):
        """levels: CH1 = dc, CH2 = -dc; body: levels of the new source after 20 beats of its constant level"""
        literal(out, G_WRITE_DC, label + ": before", runs((dc, 20)), [], arm_low=range(10), **before)
        s = dict(base, **dict(before, **new))
        v = -dc if s["source"] else dc
        levels = [v] * 20 + body + [body[-1]] * 8
        out.append(Row(s, [dict(la=dc if s["source"] else x, lb=x if s["source"] else -dc, single=0, arm=1, force=0) for x in levels],
                    G_WRITE_DC, label, [(20 + b, 0, 0) for b in events]))
    on_dc("source write on DC levels", -60, dict(source=1), runs((-60, 8), (60, 8)), [8])
    on_dc("lower level on a DC level", 10, dict(hi1=5, lo1=-35), runs((-60, 8), (60, 8)), [8])
    on_dc("higher level on a DC level", 30, dict(hi1=60, lo1=40), runs((70, 8), (0, 8)), [8], slope=1)
    on_dc("window moved off a DC level", 0, dict(hi1=80, lo1=40), runs((60, 8), (0, 8)), [8], type=5)
    on_dc("window moved onto a DC level", 60, dict(hi1=90, lo1=30), runs((0, 8), (60, 8)), [8], type=5, slope=1)
    on_dc("timeout, higher level on a DC level", 30, dict(hi1=60, lo1=40), runs((70, 4), (0, 20)), [SETTLE + 11 - 20], type=2, time=10)
    on_dc("pulse, lower level on a DC level", 10, dict(hi1=5, lo1=-35), runs((-60, 8), (60, 8), (-60, 4)), [16], type=1, time=5)
    # a write ends a running holdoff: the first edge after the restart beat fires, and the new holdoff counts from there
    for label, new in (("holdoff rewritten while running", dict(holdoff=10)), ("the running holdoff written again", {}),
                       ("level written in a holdoff", dict(hi1=30))):
        old = dict(holdoff=1 << 31)
        literal(out, G_WRITE_HOLDOFF, label + ": before", runs((L, 8), (H, 4), (L, 4)), [(8, 0)], **old)
        s = dict(base, **dict(old, **new))
        first = SETTLE + 1
        body = runs((L, first), (H, 2), (L, 2), (H, 2), (L, 6), (H, 3), (L, 12))      # edges at 3, 7 and 15
        events = [first] + [first + 12] * (s["holdoff"] == 10)
        out.append(Row(s, [dict(la=v, lb=0, single=0, arm=int(i != first + EV + 1), force=0) for i, v in enumerate(body)],
                    G_WRITE_HOLDOFF, label, [(b, 0, 0) for b in events]))
    # the long holdoff written last ends here
    pair(G_WRITE_HOLDOFF, "holdoff off", L, ({}, {}), runs((L, 6), (H, 4), (L, 12)), [6])
    # K = 3: the line rests for 200 clocks before the write, but only its rest from beat SETTLE on counts. It has to be
    # longer than (T >> 1) + (K - 1) T = 40 clocks: a frame that starts at beat SETTLE + 41 is the first one taken
    ser = dict(type=6, time=16, slope=1, ser_pattern=0, ser_mask=3, ser_cfg=ser_cfg(2, idle=3))
    for k in (10, SETTLE + 40, SETTLE + 41):
        pair(G_SER_IDLE, "rest before a write, serial frame starts at %d" % k, H, (ser, ser), runs((H, k), (L, 44)),
             [k + 24] * (k > SETTLE + 40), rest=200)
    # I2C: a level write makes the constant data line low while the clock is high. That is no start: the two clock edges
    # after it complete no frame. The start at beat 30 is one, its second clock edge is at beat 48
    old = dict(base, type=6, ser_pattern=0, ser_mask=3, ser_cfg=ser_cfg(2, mode=1), hi1=5, lo1=-35)
    i2c = lambda arm, *parts: [dict(la=a, lb=b, single=0, arm=arm, force=0) for a, b, n in parts for _ in range(n)]
    out.append(Row(old, i2c(0, (10, H, 20)), G_WRITE_I2C, "I2C, level write on a constant line: before", []))
    out.append(Row(dict(old, hi1=60, lo1=40), i2c(1, (10, H, 8), (10, L, 4), (10, H, 4), (10, L, 4), (10, H, 4), (70, H, 6), (0, H, 6),
                                               (0, L, 4), (0, H, 4), (0, L, 4), (0, H, 12)),
                G_WRITE_I2C, "I2C, level write on a constant line", [(48, 0, 0)]))
    # a bit time of 2^20 clocks counts as 2^20 - 1: no sample comes soon after the start
    long_bit = dict(type=6, time=1 << 20, slope=1, ser_pattern=0, ser_mask=3, ser_cfg=ser_cfg(2))
    pair(G_SER_LONG, "serial, bit time 2^20", H, (long_bit, long_bit), runs((H, 10), (L, 200)), [])
    # timeout on a line that is idle at the write: it fires for beat SETTLE + T + 1, once per stay (armed again after it),
    # and again after a second write. No event when the line is not idle at the restart beat; an edge ends the stay
    I, A = -60, 60

    def on_idle(label, body, events, writes=1, single=0, **settings):
        s = dict(base, type=2, **settings)
        literal(out, G_WRITE_IDLE, label + ": before", runs((body[0], 60)), [], arm_low=range(80), **s)
        for n in range(writes):
            low = [*range(EV), *(b + EV + 1 for b in events)]     # the old stay was due while unarmed: it is over at clock EV
            out.append(Row(dict(s), [dict(la=v, lb=v if single else 0, single=single, arm=int(i not in low), force=0)
                                  for i, v in enumerate(body)] + [dict(la=body[-1], lb=body[-1] if single else 0, single=single, arm=0,
                                                                                  force=0)] * 8,
                        G_WRITE_IDLE, "%s, write %d" % (label, n + 1), [(b, 0, 0) for b in events]))
    for T in (0, 2, 10, 40):
        on_idle("timeout on a constant idle line fires T = %d after the write" % T, runs((I, T + 60)), [SETTLE + T + 1], writes=2, time=T)
    on_idle("timeout on a constant idle line, falling slope", runs((A, 60)), [SETTLE + 11], slope=1, time=10)
    on_idle("timeout on a constant idle line, SINGLE", runs((I, 60)), [SETTLE + 11], single=1, time=10)
    on_idle("timeout, the line is not idle at the write", runs((A, 60)), [], writes=2, time=10)
    on_idle("timeout, falling slope, the line is not idle at the write", runs((I, 60)), [], slope=1, time=10)
    on_idle("timeout, the line leaves idle before the time is over", runs((I, SETTLE + 11), (A, 4), (I, 40)), [SETTLE + 11 + 4 + 11], time=10)
    on_idle("timeout, idle from the write and once more after an edge", runs((I, 30), (A, 4), (I, 40)), [SETTLE + 11, 34 + 11], time=10)
    return out


def literal_last():
    """holdoff 2^32 - 1: only the first of eight edges fires. It blocks every later event, so it is the last vector"""
    out = []
    literal(out, G_HOLD_MAX, "holdoff 2^32 - 1", runs(((-60, -60), 8), *(((-60, 60), 1), ((-60, -60), 7)) * 8), [(8, 1)],
            single=1, holdoff=(1 << 32) - 1)
    return out


def ser_rows():
    """serial rows with several frames per vector; hits = the beats of the last samples = start edge + T // 2 + (samples since that edge) * T"""
    H, L = 100, -100
    v = []

    def line(frames, Tb, lead):
        """frames = [(bits, pause in bit periods)] -> (samples, start edge of each frame)"""
        smp, at = [H] * lead, []
        for b, pause in frames:
            at.append(len(smp))
            smp += [H if x else L for x in b for _ in range(Tb)] + [H] * (pause * Tb)
        return [(x, 0) for x in smp + [H] * (2 * Tb)], at
    # one event per matching byte, none for the byte in between; 63 clocks per bit = 2 Mbaud, the shortest in use
    T = 63
    p, at = line([(uart(b), g) for b, g in ((0xA5, 0), (0xA5, 0), (0x3C, 0), (0xA5, 1))], T, 200)
    v.append(ser_row(G_SER_NEXT, "uart 4 bytes", ser_settings(T, 1, word(uart(0xA5)), 0x3FF, ser_cfg(10, idle=1)), ser_clocks(p, 0),
              [at[i] + T // 2 + 9 * T for i in (0, 1, 3)]))
    # CAN 11-bit frames, a sender 5 % slow or fast. Every falling edge restarts the bit grid, so the last sample counts
    # from the last falling edge
    logical = [0] + bits_of(0x0F8, 11) + [0, 0, 0] + bits_of(1, 4) + bits_of(0x83, 8)
    stuffed, idx = can_stuff(logical)
    last = idx[-1]
    j = max(i for i in range(1, last + 1) if stuffed[i] == 0 and stuffed[i - 1] == 1)      # last falling edge
    cfg = ser_cfg(27, framing=FRAMING_CAN)
    # the same frame at the shortest bit period, 16 clocks: a sample is 8 clocks from the restart of the grid
    for T, Tb in ((63, 66), (63, 60), (16, 16)):
        p, at = line([(stuffed, 12), (stuffed, 12)], Tb, 900)
        v.append(ser_row(G_RESYNC, "can sender %d clocks per bit" % Tb,
                  ser_settings(T, 1, word(logical), (1 << 27) - 1, cfg), ser_clocks(p, 0),
                  [a + j * Tb + T // 2 + (last - j) * T for a in at]))
    # UART pair: the byte pair 0x4B 0xD2 anywhere in a byte stream (bytes 1-2 and 4-5 of 0-5): every byte is compared
    # together with the one before it. At 63 and at the shortest bit period, 16 clocks
    stream = [(uart(b), g) for b, g in ((0x33, 2), (0x4B, 0), (0xD2, 2), (0x33, 1), (0x4B, 2), (0xD2, 2))]
    cfg = ser_cfg(20, idle=1, framing=FRAMING_UART_PAIR)
    for T in (63, 16):
        p, at = line(stream, T, 200)
        v.append(ser_row(G_SLIDE, "uart pair in a byte stream, %d clocks per bit" % T,
                  ser_settings(T, 1, word(uart(0x4B) + uart(0xD2)), (1 << 20) - 1, cfg),
                  ser_clocks(p, 0), [at[i] + T // 2 + 9 * T for i in (2, 5)]))
    return v


def ser_scan(s, clocks):
    """the frames of a serial row, read off the line by docs/33 section 2.2 in beat numbers: [(beat of the last sample, match)]
    of every frame that gets all its samples inside the row. It shares no code with SerModel"""
    T, cfg = s["time"], s["ser_cfg"]
    N, mode, spi_falling, K, framing = (cfg & 63) + 1, cfg >> 6 & 3, cfg >> 8 & 1, cfg >> 9 & 15, cfg >> 13 & 3
    half, end, single = T // 2, len(clocks), clocks[0]["single"]

    def states(lanes):
        """per beat the hysteresis states before and after each of its samples"""
        out, state = [], 0
        for e in clocks:
            walk = [state]
            for lane in lanes:
                state = 1 if e[lane] >= SER_LEVELS["hi1"] else 0 if e[lane] <= SER_LEVELS["lo1"] else state
                walk.append(state)
            out.append(walk)
        return out

    def edges(line, level):
        """beats with a change of the line to `level`. The changes up to the restart beat come from the settings write"""
        return [b for b in range(SETTLE + 1, end) if any(p != level and q == level for p, q in zip(line[b], line[b][1:]))]

    def rested(line):
        """beat -> has the line been unchanged for more than half + (K - 1) T clocks? The restart beat counts as a change"""
        changes = sorted({SETTLE, *edges(line, 0), *edges(line, 1)})
        return lambda b: K == 0 or b - changes[bisect.bisect_left(changes, b) - 1] > half + (K - 1) * T
    own, other = ("lb", "la") if s["source"] else ("la", "lb")
    data, clock = states(("la", "lb") if single else (own,)), states((other,))
    value = lambda b: data[b][-1]
    match = lambda bits: not (word(bits) ^ s["ser_pattern"]) & s["ser_mask"]
    found, free = [], SETTLE                                    # free: a frame may start after this beat
    if mode != 0 and single:
        return []                                               # no clock line
    if mode == 1:
        # START = the data falls while the clock is high in this beat and the one before; it also restarts a frame
        starts = [b for b in edges(data, 0) if value(b - 1) and clock[b - 1][-1] and clock[b][-1]]
        rises = edges(clock, 1)
        for b, following in zip(starts, starts[1:] + [end]):
            at = [r for r in rises if b < r < following][:N]
            if len(at) == N:
                found.append((at[-1], match([value(r) for r in at])))
    elif mode == 2:
        # the clock edges of one polarity; the first after a pause of the clock is sample 0
        takes, pause = edges(clock, 1 - spi_falling), SpiPause(SETTLE)
        firsts = [i for i, b in enumerate(takes) if pause.edge(b)]
        for i, following in zip(firsts, firsts[1:] + [len(takes)]):
            if i + N <= following:                              # else cut by the next pause or the end of the row
                found.append((takes[i + N - 1], match([value(r) for r in takes[i:i + N]])))
    else:
        starts = edges(data, 1 - s["slope"])
        if framing == FRAMING_CAN:
            K = CAN_IDLE
        ready = rested(data)
        if framing == FRAMING_UART_PAIR:
            # every byte has its own start edge, only the first one asks for a rest; compared with the byte before it
            F, before = N // 2, None
            for b in starts:
                if b > free and (before is not None or ready(b)):
                    free = b + half + (F - 1) * T
                    if free >= end:
                        break
                    byte = [value(b + half + i * T) for i in range(F)]
                    if before:
                        found.append((free, match(before + byte)))
                    before = byte
        elif framing == FRAMING_CAN:
            restarts = set(starts)
            for b in starts:
                if b <= free or not ready(b):
                    continue
                bits, run, take = [], [], b + half              # run: the equal samples up to now, take: the next sample
                for free in range(b + 1, end):
                    if free == take:
                        take, bit = free + T, value(free)
                        stuff = len(run) == 5
                        if stuff and bit == run[0]:
                            break                               # six equal samples: no frame
                        run = run + [bit] if run and bit == run[0] else [bit]
                        if not stuff:
                            bits.append(bit)
                        if len(bits) == N:
                            found.append((free, match(bits)))
                            break
                    if free in restarts:
                        take = free + half
        else:
            for b in starts:
                if b > free and ready(b):
                    free = b + half + (N - 1) * T
                    if free >= end:
                        break
                    found.append((free, match([value(b + half + i * T) for i in range(N)])))
    return found


def ser_random(rnd):
    """random serial vectors of every line and frame type: the rows, and per type the number of compared frames and of hits.
    Frames with the pattern, with a wrong bit and with random bits, pauses around the K idle bits, bit times off by up to 1/8,
    short glitches, slow edges, frames cut off (also by the next vector = a settings write inside a frame, armed). The
    limits of trigser.py hold. The expected events are the matches of `ser_scan`. The settings of the firmware are drawn too:
    I2C with T = 0, SPI with T = 0 and K = 0, one async vector with K = 1 and T >= 1085 (115.2 kbaud), I2C / SPI in SINGLE
    (no clock line: no event)."""
    judged = {}
    out = []
    for n, kind in enumerate(("async", "can", "pair", "i2c", "spi") * SER_RANDOM_EACH):
        mode = {"i2c": 1, "spi": 2}.get(kind, 0)
        T = rnd.randint(4, 24) if kind == "spi" else rnd.choice([16, 17, rnd.randint(18, 30)])
        N = rnd.choice([rnd.randint(2, 12), rnd.randint(2, 12), rnd.randint(8, 24), rnd.randint(2, 64)])
        if kind == "pair":
            N = 2 * rnd.randint(4, 11)
        slope, spi_falling, single = rnd.randint(0, 1), rnd.randint(0, 1), int(rnd.random() < (0.4 if mode == 0 else 0.25))
        K = rnd.randint(int(kind == "spi"), 4)
        single = single or n in (8, 9)                          # the second I2C and SPI vector: SINGLE
        if kind == "i2c" and rnd.random() < 0.7:
            T = 0                                               # the firmware writes T = 0 for I2C
        firmware_spi = kind == "spi" and (n == 4 or rnd.random() < 0.25)
        if firmware_spi:
            T, K, N = 125, 8, rnd.randint(2, 12)                # the pace of the line: 1 MHz
        if n == 0:
            T, K, N = 1085 + rnd.randint(0, 40), 1, rnd.randint(2, 8)   # one async vector at 115.2 kbaud
        Tl = T or 16                                            # the pace of the line; an I2C line does not use T
        idle, steps = slope, 2 if single else 1                 # async: rest level; samples per clock
        bits = [rnd.randint(0, 1) for _ in range(N)]
        for i in {"async": (0,), "can": (0,), "pair": (0, N // 2)}.get(kind, ()):
            bits[i] = 1 - idle                                  # start bits
            if kind == "pair":
                bits[i + N // 2 - 1] = idle                     # stop bits
        mask = (1 << N) - 1
        if rnd.random() < 0.5:
            mask &= rnd.getrandbits(N) | rnd.getrandbits(N)
        framing = {"can": FRAMING_CAN, "pair": FRAMING_UART_PAIR}.get(kind, FRAMING_PLAIN)
        s = dict(ser_settings(T, slope, sum(b << (N - 1 - i) for i, b in enumerate(bits)), mask,
                              ser_cfg(N, mode, spi_falling, K, framing)), source=rnd.randint(0, 1))
        line = []                                               # (data, clock) levels, one per sample

        def hold(d, c, clocks):
            line.extend([(d, c)] * max(1, int(clocks * steps)))
        jitter = rnd.choice([0, 0, 0, T // 16, T // 8])
        cell = lambda: T + rnd.randint(-jitter, jitter) + rnd.choice([0, 0.5]) * (jitter > 0)
        rest = 1 - spi_falling if kind == "spi" and rnd.random() < 0.3 else spi_falling
        hold(idle if mode == 0 else 1, rest if kind == "spi" else 1, (K + 8) * Tl)
        length = (rnd.randint(2, 3) if T >= 1000 else rnd.randint(4, 8)) * (N + 4) * steps * (10 if kind == "i2c" else T)
        while len(line) < length:
            b = list(bits)
            what = rnd.random()
            if what < 0.2:
                b[rnd.randrange(1, N)] ^= 1
            elif what < 0.35:
                b[1:] = [rnd.randint(0, 1) for _ in b[1:]]
            if kind == "can":
                b = can_stuff(b)[0]
            if rnd.random() < 0.15:
                b = b[:rnd.randint(1, len(b))]
            if kind == "i2c":
                half = lambda: rnd.randint(2, 7)
                hold(1, 1, half()), hold(0, 1, half())          # start
                for d in b:
                    hold(line[-1][0], 0, 1), hold(d, 0, half()), hold(d, 1, half())
                hold(line[-1][0], 0, 1), hold(rnd.randint(0, 1), 0, half())     # the clock low, then a stop or a new start
                hold(line[-1][0], 1, half()), hold(1, 1, half())
            elif kind == "spi":
                half = lambda: rnd.randint(1, max(1, T // 2))
                for d in b:                                     # data settle on the edge that is not taken
                    hold(d, spi_falling, half()), hold(d, 1 - spi_falling, half())
                hold(rnd.randint(0, 1), rest, rnd.choice([1, K + 1, K + 2, K + 2]) * T + rnd.randint(0, T))
            else:
                for n, d in enumerate(b):
                    hold(d, 1, cell())
                    if kind == "pair" and n == N // 2 - 1:
                        hold(idle, 1, rnd.choice([1, rnd.randint(1, 3 * T)]))
                hold(idle, 1, rnd.choice([1, rnd.randint(1, (K + 3) * T)] + [((CAN_IDLE if kind == "can" else K) + 2) * T] * 3))
        level = lambda v: rnd.randint(30, 100) if v else rnd.randint(-100, -30)      # thresholds included
        data = [level(d) for d, _ in line]
        clock = [level(c) for _, c in line]
        for _ in range(len(line) // (40 * Tl) if rnd.random() < 0.4 else 0):          # glitches
            at, target = rnd.randrange(len(line)), rnd.choice([data, clock])
            for i in range(at, min(at + rnd.randint(1, 3), len(line))):
                target[i] = level(target[i] < 0)
        for i in range(1, len(line)):                           # slow edges: a sample between the thresholds changes nothing
            if rnd.random() < 0.1:
                data[i] = rnd.randint(-29, 29)
        if single:
            pairs = list(zip(data[::2], data[1::2]))
        else:
            pairs = [(c, d) if s["source"] else (d, c) for d, c in zip(data, clock)]
        if firmware_spi:                                        # it writes no bit time and no idle count for SPI
            s = dict(s, time=0, ser_cfg=ser_cfg(N, mode, spi_falling, 0, framing))
        clocks = ser_clocks(pairs[:rnd.randint(len(pairs) // 2, len(pairs))], single)
        clocks[0]["arm"] = rnd.randint(0, 1)
        found = ser_scan(s, clocks)
        while any(hit and b + EV + 1 >= len(clocks) for b, hit in found):      # its event, or the end of arm after it, would
            clocks = clocks[:max(b for b, hit in found if hit)]                 # come in the next row: end before this sample
            found = ser_scan(s, clocks)
        hits = [b for b, hit in found if hit]
        count = judged.setdefault(kind, [0, 0])
        count[0] += len(found)
        count[1] += len(hits)
        out.append(ser_row(G_SER_RANDOM, "random %d %s" % (len(out), kind), s, clocks, hits))
    return out, judged


def armed_writes(plan, rnd):
    """random settings writes of the types 0 - 5 while armed, at least 5 clocks apart: one or more settings change, or the
    old ones are written again, at any place of the signal. The signal and the state run on across the writes"""
    s = dict(type=0, cond=0, time=3, holdoff=0, hi1=20, lo1=-20, hi2=20, lo2=-20, source=0, slope=0)
    v, single = [0, 0], 0
    for n in range(ARMED_WRITES):
        s = dict(s)
        single = rnd.randint(0, 1) if n % 40 == 0 else single
        for name in rnd.sample(("type", "cond", "time", "holdoff", "levels", "source", "slope"), rnd.choice([0, 1, 1, 1, 2, 7])):
            if name == "levels":
                for ch in "12":
                    s["hi" + ch] = rnd.randint(-40, 40)
                    s["lo" + ch] = s["hi" + ch] - rnd.randint(-2, 40)
            else:
                s[name] = {"type": rnd.randint(0, 5), "time": rnd.choice([0, 1, 2, rnd.randint(3, 16)]),
                           "holdoff": rnd.choice([0, 0, 0, 1, rnd.randint(2, 40), 1 << 20])}.get(name, rnd.randint(0, 1))
        clocks = []
        for _ in range(rnd.choice([5, 6, 7, rnd.randint(8, 80)])):
            for ch in (0, 1):
                move = rnd.random()                             # most samples stay: constant levels, steps, small noise
                v[ch] = rnd.randint(-70, 70) if move < 0.15 else max(-128, min(127, v[ch] + rnd.randint(-6, 6))) if move < 0.4 else v[ch]
            clocks.append(dict(la=v[0], lb=v[1], single=single, arm=int(rnd.random() > 0.1), force=int(rnd.random() < 0.004)))
        plan.append(Row(s, clocks, 0, "", None))


def write_txt(path, plan, seed):
    """the replay file of the MCU's fpga-model: the rows of the types 0-5 without a check group, and the restart rows that
    need no serial engine (the types the model there has); events EV clocks after their beat. Every V line is a write to a trigger row: the replay raises
    the restart pulse in its first clock"""
    lines = ["# trigger reference vectors, generated by fpga/verify/trigger/ref_model.py (seed 0x%04X); data only" % seed,
             "# V n t type cond(1 = '<') time holdoff source slope hi1 lo1 hi2 lo2 single : settings from clock t on",
             "# la lb arm force : the next clock entry (t counts these lines from 0; driven before posedge t; beat idx = t mod 2^17)",
             "# E t idx lane forced : trig event after posedge t (beat t - %d, idx = (t - %d) mod 2^17); no E line = no event" % (EV, EV),
             "# a V line = a write to a trigger row: restart = 1 in the first clock of its new value (trigger_restart)",
             "# replay in order from power-up (state carries across vectors); level mode absolute, sweep normal (force = the",
             "# 0x30 strobe one clock earlier), ch_enable 3; DUAL: both slots = lane a (source 0) / lane b (source 1); SINGLE:",
             "# slot 0 = la, slot 1 = lb; zone high x >= hi, low x <= lo (and not high), else mid"]
    m = Model()
    rows = [r for r in plan if r.group in (0, G_RESTART, G_APPLY) and r.settings["type"] < 6]
    for n, (s, clocks, *_) in enumerate(rows):
        lines.append("V %d %d %d %d %d %d %d %d %d %d %d %d %d" % (
            n, m.t, s["type"], s["cond"], s["time"], s["holdoff"], s["source"], s["slope"], s["hi1"], s["lo1"], s["hi2"],
            s["lo2"], clocks[0]["single"]))
        for e in clocks:
            t = m.t
            ev, lane, forced = m.step(e, s)
            lines.append("%d %d %d %d" % (e["la"], e["lb"], e["arm"], e["force"]))
            if ev:
                lines.append("E %d %d %d %d" % (t, (t - EV) & 0x1FFFF, lane, forced))
    with open(path, "w") as f:
        f.write("\n".join(lines) + "\n")


def set_word(s, group):
    return "%074x" % (group << 288 | s.get("ser_pattern", 0) << 128 | s.get("ser_mask", 0) << 192 | s.get("ser_cfg", 0) << 256
                      | (s["type"] | s["cond"] << 3) | s["time"] << 4 | s["holdoff"] << 36 | (s["hi1"] & 255) << 68
                      | (s["lo1"] & 255) << 76 | (s["hi2"] & 255) << 84 | (s["lo2"] & 255) << 92
                      | s["source"] << 100 | s["slope"] << 101)


def main():
    out = sys.argv[1]
    os.makedirs(out, exist_ok=True)
    seed = int(sys.argv[3], 0) if len(sys.argv) > 3 else SEED
    plan = []
    gen_vectors(plan, random.Random(seed))
    gen_directed(plan)
    cfg_change_rows(plan)
    armed_writes(plan, random.Random(seed + 3))
    plan += literal_rows() + restart_rows()
    short_clocks = sum(len(r.clocks) for r in plan)       # LONG = 0 goes on from here with the serial rows
    bound_long(plan)                                      # ~200k clocks each
    nser = len(plan)                                      # these start from a fresh model (one rst clock in the testbench)
    plan += ser_vectors() + ser_rows()
    rows, judged = ser_random(random.Random(seed + 4))
    plan += rows
    plan += literal_last()
    written, wrong = [], []
    m = Model()
    ser_start, clk_hex, set_hex, stats, group_events, total = None, [], [], {}, {}, 0
    for n, (s, clocks, group, label, expect) in enumerate(plan):
        if n == nser:
            ser_start, m = len(clk_hex), Model()
        t0, got = m.t, []
        set_hex.append(set_word(s, group))
        key = (s["type"], s["cond"], clocks[0]["single"])
        for i, e in enumerate(clocks):
            ev, lane, forced = m.step(e, s)
            clk_hex.append("%010x" % ((e["la"] & 255) | (e["lb"] & 255) << 8 | e["single"] << 16 | e["arm"] << 17
                                      | e["force"] << 18 | (i == 0) << 19 | ev << 20 | lane << 21 | forced << 22 | n << 24))
            if ev:
                got.append((i - EV, lane, forced))
                if group == 0 and s["type"] < 6:
                    stats.setdefault(key, [0, 0])[forced] += 1
        total += len(got)
        group_events[group] = group_events.get(group, 0) + len(got)
        if expect is not None:
            good = meets(got, expect)
            show = lambda ev: "[%s]" % ", ".join("%d/%s%s" % (b, "*" if l is None else l, "f" if f else "") for b, l, f in ev)
            if group != G_SER_RANDOM or not good:
                written.append("%s: events (beat/lane) %s, written %s %s" % (label, show(got), show(expect), "ok" if good else "WRONG"))
            if not good:
                wrong.append(label)
    if len(set_hex) > 65536:                              # 16 bit vector field
        sys.exit("ref_model: %d vectors > 65536 (ref_clk.hex [39:24])" % len(set_hex))
    with open(os.path.join(out, "ref_clk.hex"), "w") as f:
        f.write("\n".join(clk_hex) + "\n")
    with open(os.path.join(out, "ref_set.hex"), "w") as f:
        f.write("\n".join(set_hex) + "\n")
    with open(os.path.join(out, "ref_n.vh"), "w") as f:
        f.write("`define REF_CLOCKS %d\n`define REF_VECS %d\n`define REF_SHORT_CLOCKS %d\n`define REF_SER_START %d\n"
                "`define REF_LATENCY %d\n" % (len(clk_hex), len(set_hex), short_clocks, ser_start, LATENCY))
    if len(sys.argv) > 2:
        write_txt(sys.argv[2], plan, seed)
    thin = [k for k in sorted(set((t, c, sg) for t in range(6) for c in (0, 1) for sg in (0, 1)))
            if stats.get(k, [0, 0])[0] < 3]
    print("ref_model: %d vectors, %d clocks, real events per (type, cond, single): %s" % (
        len(set_hex), len(clk_hex), " ".join("%d%d%d=%d/%d" % (k + tuple(v)) for k, v in sorted(stats.items()))))
    print("ref_model rows with written expectations:\n  " + "\n  ".join(written))
    print("ref_model: %d expected events = the checks of the full ref run; per group %s" % (
        total, " ".join("%d=%d" % g for g in sorted(group_events.items()))))
    print("ref_model: seed 0x%X, random serial vectors against ser_scan, compared frames / hits: %s; together %d / %d" % (
        seed, ", ".join("%s %d / %d" % (k, *c) for k, c in judged.items()), *map(sum, zip(*judged.values()))))
    if len(judged) < 5 or any(c < floor for count in judged.values() for c, floor in zip(count, SER_RANDOM_FLOOR)):
        sys.exit("ref_model: a kind of random serial vectors has fewer than %d compared frames or %d hits" % SER_RANDOM_FLOOR)
    if wrong:
        sys.exit("ref_model: the model does not meet the written events of %s" % wrong)
    if thin:
        sys.exit("ref_model: fewer than 3 real events for (type, cond, single) %s" % thin)


if __name__ == "__main__":
    main()
