# Trigger reference model (S4-4 D6; spec docs/33, the type semantics in fpga/hds307s/trigger.py "stage 3 qualifier"
# and regmap_v3.py row 0x3F trig_type): a behavioural, sample-level model of the trigger types 0-5, holdoff and the
# one-event-per-arm rule. Independent of the RTL STRUCTURE only (elapsed times are beat differences, not a down-counter);
# it shares the RTL's SEMANTICS (per-sample zones, timer restart rules, the runt depth and window inside states), so
# its random vectors prove RTL = model, not RTL = intent: the intent is pinned by the directed vectors with literal
# expectations (gen_directed) and their damaged-rule counterparts (item-4 review F3).
# Generates seeded random vectors (every type x condition x DUAL / SINGLE), the expected events per clock, and writes
#   OUT/ref_clk.hex, OUT/ref_set.hex, OUT/ref_n.vh   for fpga/verify/trigger/tb_trigger_ref.v ($readmemh)
#   OUT/ref_n.vh also REF_SHORT_CLOCKS: the clocks before the LONG vectors (item-4 D4, last in the file; tb parameter LONG)
#   TXT (data only)                                  for the MCU fpga-model replay (S4-4 D7)
#   python3 -I fpga/verify/trigger/ref_model.py OUT [TXT]        (cwd hds307s/; no amaranth needed)
# Clock convention (= tb_trigger.v phase A model): clock entry t is driven before posedge t (beat, arm, cmd_force,
# settings); the event register after posedge t belongs to beat t - 3 (Trigger.LATENCY 4), with idx = (t - 3) mod 2^17.
# Settings are changed only at a vector start with arm low; each vector starts with flat / high / low samples so every
# counter of the RTL restarts under the new settings (the RTL limits settle within 3 clocks).
import os
import random
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))   # -I drops the script dir
from signs import s8                                     # noqa: E402  (fpga/verify/signs.py)

SEED = 0x5440
RUNT_DEPTH = 4              # runt: the mid stay reaches RUNT_DEPTH codes past the idle-side threshold (S4-4 runt-neg D3)
NEVER = -(1 << 40)          # "no change yet": elapsed time beyond any 32-bit limit


class Model:
    """beat-level trigger model; step() takes one clock entry and returns (ev, lane, forced) of that clock"""

    def __init__(self, depth=RUNT_DEPTH, tmo_level=True, win_depth=RUNT_DEPTH, cfg_fresh=True):
        # TODO row TRIG-TIMER-STATE: a timed end measured from a start in an earlier beat, and a due timeout, count only
        # if that start (the type's timer restart) lies at least 2 beats after the last change of the timed setting
        # (type class, '<' of types 1 / 4, slope, limit; the RTL limit register settles there) or in this beat
        # (elapsed 0); power-up has no start. False = the stale timer state before it, for the directed proof.
        self.cfg_fresh = cfg_fresh
        self.cfg = None                 # timed-setting key of the last beat
        self.chg = -2                   # beat of the last timed-setting change
        self.depth = depth              # runt depth in codes (0 = the rule before S4-4 runt-neg D2, for the dither proof)
        # window inside state: set by a mid sample at least win_depth codes inside the band, cleared by a high / low
        # sample (item-4 D1); 0 = hysteresis removed (set by any mid sample), for the directed window dither proof
        self.win_depth = win_depth
        self.inside = False             # window: the signal is in the band (power-up: outside)
        # timeout due as a level until a real fire consumes it (REVIEW-TARGETS item 3); False = the pulse rule before it
        # (one qualified beat at the expiry, lost when unarmed / in holdoff), for the directed timeout proof
        self.tmo_level = tmo_level
        self.deep = False               # the current mid stay reached the runt depth (cleared by an idle sample)
        self.above = 0                  # hysteresis state after the last sample (1 = at/above hi)
        self.zone = "M"                 # zone of the last sample (power-up: mid)
        self.last_ec = NEVER            # beat of the last hysteresis change
        self.last_zc = NEVER            # beat of the last zone change
        self.pend = 0                   # timeout pending: idle since an edge to idle, not yet delivered (type 2)
        self.q = []                     # per beat: (qualified, lane, idle stay of a due timeout or None)
        self.fired = self.arm_q = self.force = 0
        self.last_real = None           # (clock, holdoff) of the last real (not forced) event
        self.t = 0
        self.ser = SerModel()           # type 6 engine (S4-8 D7)
        self.ser_in = []                # per beat: the engine inputs (d_lvl, d_start, d_chg, c_lvl, single)
        self.ser_key = []               # per clock entry: the settings whose change drops a running frame
        self.ser_hits = []              # engine beats of the hits (the beat of the last sample)

    @staticmethod
    def zone_of(x, hi, lo):
        return "H" if x >= hi else ("M" if x > lo else "L")

    def beat(self, b, xs, s):
        """qualify beat b (samples xs = slot 0, slot 1) under settings s; returns (qualified, lane, timeout stay)"""
        ty, cond_lt, T, fall = s["type"], s["cond"], s["time"], s["slope"]
        if ty == 7:
            ty = 0                             # 6 = serial: no beat qualifies here (SerModel, through step())
        hi, lo = s["hi"], s["lo"]
        act, idl = ("L", "H") if fall else ("H", "L")
        lt = cond_lt if ty in (1, 4) else 0
        lim_t = 1 if ty == 3 else T            # runt: mid time > 1 clock (>= 2)
        key = (ty, lt, fall, 0 if ty == 3 else T)
        if key != self.cfg:
            self.cfg, self.chg = key, b

        def fresh(last):
            return not self.cfg_fresh or last == b or (last != NEVER and last >= self.chg + 2)

        def ok(e):
            return e < lim_t if lt else e > lim_t
        use_zc = ty in (3, 4)                  # the type's timer restarts at a zone change, else at an edge
        # timeout: once per idle stay, more than T beats after the edge to idle, no edge in this beat; type 2 (level rule):
        # every such beat qualifies until step() consumes the stay (a real fire of one of its beats), tagged by the
        # stay = the beat of its edge to idle
        states, zones = [], []
        st, z = self.above, self.zone
        for x in xs:
            st = 1 if x >= hi else (st if x > lo else 0)
            states.append(st)
            zones.append(self.zone_of(x, hi, lo))
        any_ec = states[0] != self.above or states[1] != states[0]
        last = self.last_zc if use_zc else self.last_ec
        t_fire = self.pend and (b - last > T) and not any_ec
        q = [False, False]
        stay = None
        if ty == 2 and t_fire and fresh(last):
            q[0] = True
            stay = last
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
            elif lo + self.win_depth <= xs[i] <= hi - self.win_depth:
                self.inside = True
            if ty == 5:                                     # window: rising = the signal leaves the band, falling = enters
                q[i] |= (self.inside and not ins_p) if fall else (ins_p and not self.inside)
            if ec:
                self.last_ec = b
                self.pend = 0 if on_i else 1
            if zc:
                self.last_zc = b
            # runt depth: rising x >= lo + depth, falling x <= hi - depth, judged in the mid zone (exact, no saturation)
            if z_i == idl:
                self.deep = False
            elif z_i == "M" and ((xs[i] <= hi - self.depth) if fall else (xs[i] >= lo + self.depth)):
                self.deep = True
            st_p, z_p = st_i, z_i
        if not any_ec and t_fire and not (ty == 2 and self.tmo_level):
            self.pend = 0
        self.above, self.zone = states[1], zones[1]
        return (q[0] or q[1], 0 if q[0] else 1, stay)

    def ser_input(self, e, s):
        """the serial engine inputs of this beat (trigger stage 3): data hysteresis state after the beat, an edge in the
        slope direction, any change; the clock channel's hysteresis state (the other lane, its own rows)"""
        src, fall = s["source"], s["slope"]
        hi, lo = (s["hi2"], s["lo2"]) if src else (s["hi1"], s["lo1"])
        xs = (e["la"], e["lb"]) if e["single"] else ((e["lb"],) * 2 if src else (e["la"],) * 2)
        st_p, ds, dc = self.ser.above, 0, 0
        for x in xs:
            st = 1 if s8(x) >= s8(hi) else (st_p if s8(x) > s8(lo) else 0)
            ds |= int((st ^ fall) == 1 and (st_p ^ fall) == 0)
            dc |= int(st != st_p)
            st_p = st
        self.ser.above = st_p
        hic, loc = (s["hi1"], s["lo1"]) if src else (s["hi2"], s["lo2"])
        xc = s8(e["la"] if src else e["lb"])
        self.ser.c_above = 1 if xc >= s8(hic) else (self.ser.c_above if xc > s8(loc) else 0)
        self.ser_in.append((st_p, ds, dc, self.ser.c_above, e["single"]))
        ty = s["type"] & 7
        self.ser_key.append((ty, s["slope"], s["cond"] if ty in (1, 4) else 0, s["time"], s.get("ser_pattern", 0),
                             s.get("ser_mask", 0), s.get("ser_cfg", 0), s.get("ser_cfg2", 0)))

    def step(self, e, s):
        """one clock entry e = dict(la, lb, single, arm, force); returns (ev, lane, forced)"""
        t = self.t
        src = s["source"]
        if e["single"]:
            xs = (e["la"], e["lb"])
        else:
            x = e["lb"] if src else e["la"]
            xs = (x, x)
        s = dict(s, hi=s["hi2"] if src else s["hi1"], lo=s["lo2"] if src else s["lo1"])
        self.q.append(self.beat(t, xs, s))
        self.ser_input(e, s)
        if t >= 2 and self.ser.step(*self.ser_in[t - 2], s, self.ser_key[t] != self.ser_key[t - 1]):
            self.ser_hits.append(t - 2)
            self.q[t] = (True, 0, None)          # trigser hit register -> `edge` with beat t: trig.idx = beat + 2 (c = 2)
        qv, ql, qstay = self.q[t - 3] if t >= 3 else (False, 1, None)
        arm = e["arm"]
        arm_rise = arm and not self.arm_q
        hold_ok = self.last_real is None or t - self.last_real[0] > self.last_real[1]
        real = qv and hold_ok
        fire = arm and (not self.fired or arm_rise) and (real or self.force)
        out = (0, 0, 0)
        if fire:
            self.fired = 1
            out = (1, int(real and ql), int(not real))
            if real:
                self.last_real = (t, s["holdoff"])
            if real and qstay is not None and self.tmo_level:
                # the timeout of this idle stay is delivered: its later beats (already qualified here) no longer qualify
                for j in range(t - 2, t + 1):
                    if self.q[j][2] == qstay:
                        self.q[j] = (False, 1, None)
                if self.last_ec == qstay:
                    self.pend = 0
        elif arm_rise:
            self.fired = 0
        self.arm_q, self.force = arm, e["force"]
        self.t += 1
        return out


class SerModel:
    """the type 6 engine (fpga/hds307s/trigser.py, docs/33 §2.2), counter-exact: per beat b it takes that beat's
    inputs and the settings of clock entry b + 2 (the clock in which the RTL's registered inputs meet its row copies
    and trig_time / type registers); a settings change between entries b + 1 and b + 2 drops the running frame and a
    last sample of beat b. step() returns the hit of beat b (it reaches `edge` together with beat b + 2)."""

    def __init__(self):
        self.above = self.c_above = 0   # hysteresis states (data, clock channel), power-up low
        self.dq = self.cq = 0           # the previous beat's levels
        self.div_i, self.idle = -1, 15  # idle grid divider (power-up negative), idle count (power-up: idle since ever)
        self.busy, self.div_f, self.nb, self.sh = 0, 0, 0, 0
        # v2 (NI10-F4): run of equal raw samples (destuff), stuff sample next, async segment pause and samples left
        self.run_bit, self.run_cnt, self.stuff_next, self.paused, self.seg_left = 0, 0, 0, 0, 0

    def step(self, dl, ds, dc, cl, sg, s, chg):
        T = s["time"]
        pat, msk, cfg = s.get("ser_pattern", 0), s.get("ser_mask", 0), s.get("ser_cfg", 0)
        cfg2 = s.get("ser_cfg2", 0)
        t_step, t_half = T - 2, (T >> 1) - 2
        nm1, mode, spi_fall, k = (cfg & 15) | (cfg2 & 3) << 4, cfg >> 4 & 3, cfg >> 6 & 1, cfg >> 7 & 15
        destuff, seg = cfg2 >> 2 & 1, cfg2 >> 3 & 63
        # map_rev 12 (ni11, review ni11-serial D4-D7): [9] resync, [10] slide (mode 0 / seg != 0 / destuff 0 only)
        resync = mode == 0 and cfg2 >> 9 & 1
        slide = mode == 0 and seg != 0 and not destuff and cfg2 >> 10 & 1
        abort = chg or (s["type"] & 7) != 6 or (sg and mode != 0)
        c_chg = cl ^ self.cq
        line_chg = c_chg if mode == 2 else dc
        idle_ok = self.idle >= k
        c_edge = c_chg and (cl ^ spi_fall)
        busy, dq, cq = self.busy, self.dq, self.cq
        start = [ds and not busy and idle_ok, dq and not dl and cq and cl, c_edge and not busy and idle_ok, 0][mode]
        take_start = bool(mode == 2 and c_edge and not busy and idle_ok)
        smp = [self.div_f < 0, cl and not cq, c_edge, 0][mode]
        gate = busy and not self.paused and smp
        take_in = bool(gate and not self.stuff_next)
        skip = bool(gate and self.stuff_next)      # a stuff sample: not taken
        resume = bool(self.paused and ds and mode == 0)
        # resync: a data edge in the slope direction of a running, unpaused frame restarts the bit grid (D5); the edge
        # adds or drops no sample, the destuff run and the idle count are untouched
        regrid = bool(resync and busy and not self.paused and ds)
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
        seg_end = mode == 0 and seg != 0 and self.seg_left == 0
        self.paused = 0 if (start or resume) else (1 if take_in and seg_end else self.paused)
        self.seg_left = (seg - 1) & 63 if (start or resume) else ((self.seg_left - 1) & 63 if take_in else self.seg_left)
        self.stuff_next = int(bool(destuff) and self.run_cnt == 5)
        # slide: the frame does not end at a compare; the count restarts so that the next compare follows `seg` samples later (D7)
        end = last and not slide
        self.busy = int(not abort and not end and not stuff_err and bool(start or busy))
        self.div_f = t_half if (start or resume or regrid) else (t_step if self.div_f < 0 else self.div_f - 1)
        self.sh = final if take else sh
        self.nb = ((nm1 + 1 - seg) & 63 if last and slide else (nb + 1) & 63) if take else nb
        if line_chg:
            self.div_i, self.idle = t_half, 0
        elif self.div_i < 0:
            self.div_i, self.idle = t_step, min(self.idle + 1, 15)
        else:
            self.div_i -= 1
        self.dq, self.cq = dl, cl
        return hit


SER_TXT = "mcu/testdata/trig_s4_8_serial.txt"
SER_LEVELS = dict(hi1=30, lo1=-30, hi2=30, lo2=-30)


def ser_settings(T, slope, pattern, mask, cfg, cfg2=0):
    """pattern / mask: 64 bits (rows 0xAE + 0xDA-0xDC / 0xAF + 0xDD-0xDF), cfg2 = row 0x90 (NI10-F4 v2)"""
    return dict(type=6, cond=0, time=T, holdoff=0, source=0, slope=slope, ser_pattern=pattern, ser_mask=mask,
                ser_cfg=cfg, ser_cfg2=cfg2, **SER_LEVELS)


def ser_clocks(pairs, single):
    """clock entries from (la, lb) pairs: arm low in the first (settings change), then armed"""
    return [dict(la=a, lb=b, single=single, arm=int(i > 0), force=0) for i, (a, b) in enumerate(pairs)]


def ser_rust_vectors(path):
    """the vectors of the Rust host test (mcu/scope-core/src/serial_rows.rs `trig_s4_8_serial_vectors`, over
    decode_patterns::PATTERNS): stimulus and the expected engine hit beats (vector-relative) of its bit-level scan"""
    out = []
    for ln in open(path):
        f = ln.split()
        if not f or f[0].startswith("#"):
            continue
        if f[0] == "V":
            single, T, slope, pat, msk, cfg = int(f[2]), int(f[3]), int(f[4]), int(f[5], 0), int(f[6], 0), int(f[7], 0)
            cfg2 = int(f[8], 0) if len(f) > 8 else 0          # NI10-F4 v2 rows (F4-MCU-A): row 0x90, absent = 0 = v1
            out.append([f[1], ser_settings(T, slope, pat, msk, cfg, cfg2), single, [], []])
        elif f[0] == "R":
            out[-1][3] += [(int(f[1]), int(f[2]))] * int(f[3])
        elif f[0] == "H":
            out[-1][4].append(int(f[1]))
    # F4-MCU-CAN: CAN comes only in the destuffed v2 layout (can11*, can29*; the MCU writes it on every caps [3]
    # image and refuses CAN without it; the v1 stuffed CAN rows are removed); the v2 rows (can*, uart2_*, i2c2_*) carry their ser_cfg2
    # in the V line, the v1 rows (uart_*, lin_*) none = ser_cfg2 0 = the v1 engine
    return [(lb, s, ser_clocks(p, sg), h) for lb, s, sg, p, h in out]


def ser_directed():
    """directed type 6 rows with literal expectations: [(label, s, clocks, hits)], hits = engine beats of the last
    sample (vector-relative); levels +-100 against thresholds +-30, DUAL source = lane a, clock channel = lane b"""
    H, L = 100, -100
    v = []

    def frame(bits, T, lead, tail):          # mode 0 line: lead high, bits (T clocks each), tail high
        return [(H, 0)] * lead + [(H if b else L, 0) for b in bits for _ in range(T)] + [(H, 0)] * tail

    def pat(bits):                            # sample 0 at bit N - 1
        return sum(b << (len(bits) - 1 - i) for i, b in enumerate(bits))
    # idle K = 3, T = 20, N = 4 (pattern 0 1 0 1): high 100, low 80 (a frame of zeros, no hit), high 2 / 4 bit periods,
    # then the start edge: gap 40 clocks is not > (T >> 1) + (K - 1) T = 50 -> no start; gap 80 -> start at 260, hit at
    # 260 + 10 + 3 x 20 = 330
    cfg_k3 = 3 | 3 << 7
    for gap, hits in ((2, []), (4, [330])):
        p = [(H, 0)] * 100 + [(L, 0)] * 80 + [(H, 0)] * (gap * 20) + frame([0, 1, 0, 1], 20, 0, 100)
        v.append(("idle_k3_gap%d" % gap, ser_settings(20, 1, pat([0, 1, 0, 1]), 15, cfg_k3), ser_clocks(p, 0), hits))
    # mask: 8 samples 0 1 1 0 1 0 0 1 (K = 1), pattern bit 3 flipped and masked out (hit) / not masked (none); start at
    # clock 60, last sample at 60 + 10 + 7 x 20 = 210
    bits = [0, 1, 1, 0, 1, 0, 0, 1]
    cfg8 = 7 | 1 << 7
    for lab, msk, hits in (("mask_bit_off", 0xF7, [210]), ("mask_bit_on", 0xFF, [])):
        v.append((lab, ser_settings(20, 1, pat(bits) ^ 8, msk, cfg8), ser_clocks(frame(bits, 20, 60, 60), 0), hits))
    # write pair (D5): A (pattern 0) has a frame running (start 60, 3 samples taken) when B (pattern = that frame's 8
    # samples 0 1 0 1 1 1 1 1) is written; the frame started under A must not fire under B; no later falling edge
    bits = [0, 1, 0, 1, 1, 1, 1, 1]
    p = frame(bits, 20, 60, 60)
    cut = 60 + 10 + 2 * 20 + 5
    v.append(("write_a", ser_settings(20, 1, 0, 0xFF, cfg8), ser_clocks(p[:cut], 0), []))
    v.append(("write_b", ser_settings(20, 1, pat(bits), 0xFF, cfg8), ser_clocks(p[cut:], 0), []))

    # I2C (mode 1): SDA = lane a, SCL = lane b; START (SDA falls, SCL high), address MSB first, data set while SCL low,
    # SCL high 6 clocks per bit; hit at the 8th rising edge beat; then STOP
    def i2c(addr):
        p = [(H, H)] * 40 + [(L, H)] * 6 + [(L, L)] * 3
        rises = []
        for i in range(8):
            d = H if addr >> (7 - i) & 1 else L
            p += [(d, L)] * 3
            rises.append(len(p))
            p += [(d, H)] * 6 + [(d, L)] * 3
        return p + [(L, L)] * 6 + [(L, H)] * 6 + [(H, H)] * 40, rises
    p, rises = i2c(0xA4)
    cfg_i2c = 7 | 1 << 4
    v.append(("i2c_a4", ser_settings(4, 1, 0xA4, 0xFF, cfg_i2c), ser_clocks(p, 0), [rises[7]]))
    v.append(("i2c_a6", ser_settings(4, 1, 0xA6, 0xFF, cfg_i2c), ser_clocks(p, 0), []))
    v.append(("i2c_single", ser_settings(4, 1, 0xA4, 0xFF, cfg_i2c), ser_clocks(p, 1), []))
    # SPI (mode 2): MOSI = lane a, SCK = lane b resting at the non-sampling level (rising: low, falling: high); K = 8,
    # T = 4: a start needs > (T >> 1) + 7 T = 30 clocks rest (60 here); 8 pulses, data set 2 clocks before the edge;
    # hit at the 8th sampling edge beat
    for fall, word in ((0, 0x3C), (1, 0xC5)):
        rest, act = (H, L) if fall else (L, H)
        p = [(L, rest)] * 60
        edges = []
        for i in range(8):
            d = H if word >> (7 - i) & 1 else L
            p += [(d, rest)] * 2
            edges.append(len(p))
            p += [(d, act)] * 4 + [(d, rest)] * 2
        p += [(L, rest)] * 60
        cfg_spi = 7 | 2 << 4 | fall << 6 | 8 << 7
        v.append(("spi_%s" % ("fall" if fall else "rise"), ser_settings(4, 0, word, 0xFF, cfg_spi), ser_clocks(p, 0),
                  [edges[7]]))
    v += ser_directed_v2(frame, pat)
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


def ser_directed_v2(frame, pat):
    """NI10-F4 engine v2 rows (review 2026-12-20-ni10-fable D3): N > 16, destuff, async seg; literal expectations
    (hit beat = start edge + (T >> 1) + line index of the last logical sample x T; I2C / SPI: the beat of the last
    sampling edge); mode 0 line level = the logical bit (idle / recessive high, start edge falling)"""
    H, L = 100, -100
    v, T, lead = [], 20, 60
    lc = 260                                      # CAN lead: K = 10 bit cells idle before SOF
    ones = lambda n: (1 << n) - 1
    bitsof = lambda x, n: [x >> (n - 1 - i) & 1 for i in range(n)]
    # CAN 29-bit ID (mode 0, destuff, N = 33: SOF, ID-A 11, SRR 1, IDE 1, ID-B 18, RTR 0), K = 10; ID 0x1F07C1E0 has
    # runs of 5 (stuff bits in the line); the pattern's ID bits 7..0 are masked and differ from the frame there
    can29 = lambda ident: [0] + bitsof(ident >> 18, 11) + [1, 1] + bitsof(ident & ones(18), 18) + [0]
    ident = 0x1F07C1E0
    logical = can29(ident)
    line, idx = can_stuff(logical)
    assert len(line) > len(logical)
    cfg = 32 % 16 | 10 << 7                       # N - 1 = 32: [3:0] 0, ser_cfg2 [1:0] 2
    cfg2 = 32 >> 4 | 1 << 2
    msk = ones(33) & ~(ones(8) << 1)              # ID bits 7..0 = pattern bits 8..1 (RTR = bit 0)
    hit = lc + T // 2 + idx[-1] * T
    v.append(("can29_masked", ser_settings(T, 1, pat(can29(ident ^ 0xA5)), msk, cfg, cfg2), ser_clocks(frame(line, T, lc, 60), 0), [hit]))
    v.append(("can29_wrong_id", ser_settings(T, 1, pat(can29(ident ^ 0x100)), msk, cfg, cfg2), ser_clocks(frame(line, T, lc, 60), 0), []))
    v.append(("can29_no_destuff", ser_settings(T, 1, pat(logical), msk, cfg, cfg2 & ~4), ser_clocks(frame(line, T, lc, 60), 0), []))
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
    v.append(("can29_stuff_error", ser_settings(T, 1, pat(dec), msk, cfg, cfg2), ser_clocks(frame(bad, T, lc, 60), 0), []))
    # CAN 11-bit ID + data byte 1 (N = 27: SOF, ID 11, RTR, IDE, r0, DLC 4 = 1, data 8), all bits compared
    can11 = lambda ident, d: [0] + bitsof(ident, 11) + [0, 0, 0] + bitsof(1, 4) + bitsof(d, 8)
    logical = can11(0x0F8, 0x83)
    line, idx = can_stuff(logical)
    assert len(line) > len(logical)
    cfg, cfg2 = 26 % 16 | 10 << 7, 26 >> 4 | 1 << 2
    hit = lc + T // 2 + idx[-1] * T
    v.append(("can11_data", ser_settings(T, 1, pat(logical), ones(27), cfg, cfg2), ser_clocks(frame(line, T, lc, 60), 0), [hit]))
    v.append(("can11_data_wrong", ser_settings(T, 1, pat(can11(0x0F8, 0x82)), ones(27), cfg, cfg2), ser_clocks(frame(line, T, lc, 60), 0), []))
    # UART 8N1 byte 1 + byte 2 across a 3-bit-time gap (mode 0, seg = 10, N = 20, K = 4): the second frame part starts at
    # the second start edge (lead + 13 T); hit at its stop bit sample. Without seg the gap is sampled (no hit)
    uart = lambda b: [0] + [b >> i & 1 for i in range(8)] + [1]
    b1, b2 = 0x4B, 0xD2
    line = uart(b1) + [1] * 3 + uart(b2)
    cfg, cfg2 = 19 % 16 | 4 << 7, 19 >> 4 | 10 << 3
    hit = lead + 13 * T + T // 2 + 9 * T
    v.append(("uart2_gap", ser_settings(T, 1, pat(uart(b1) + uart(b2)), ones(20), cfg, cfg2), ser_clocks(frame(line, T, lead, 60), 0), [hit]))
    v.append(("uart2_gap_byte2_wrong", ser_settings(T, 1, pat(uart(b1) + uart(b2 ^ 0x10)), ones(20), cfg, cfg2), ser_clocks(frame(line, T, lead, 60), 0), []))
    v.append(("uart2_gap_no_seg", ser_settings(T, 1, pat(uart(b1) + uart(b2)), ones(20), cfg, cfg2 & 3), ser_clocks(frame(line, T, lead, 60), 0), []))

    # I2C address + data byte (mode 1, N = 17: address 8, ACK 0, data 8); hit at the 17th rising edge
    def i2c(bits):
        p = [(H, H)] * 40 + [(L, H)] * 6 + [(L, L)] * 3
        rises = []
        for b in bits:
            d = H if b else L
            p += [(d, L)] * 3
            rises.append(len(p))
            p += [(d, H)] * 6 + [(d, L)] * 3
        return p + [(L, L)] * 6 + [(L, H)] * 6 + [(H, H)] * 40, rises
    bits = bitsof(0xA4, 8) + [0] + bitsof(0x5C, 8)
    p, rises = i2c(bits)
    cfg, cfg2 = 16 % 16 | 1 << 4, 16 >> 4
    v.append(("i2c_addr_data", ser_settings(4, 1, pat(bits), ones(17), cfg, cfg2), ser_clocks(p, 0), [rises[16]]))
    v.append(("i2c_addr_data_wrong", ser_settings(4, 1, pat(bits) ^ 1, ones(17), cfg, cfg2), ser_clocks(p, 0), []))
    # SPI at the fastest edge rate (one sampling edge per 2 beats), N = 40: the high chunk compare (bits 15..62, one
    # clock behind) must be current at the last edge; a mismatch only in pattern bit 36 must not hit
    word = 0x9A_5C3E_71B4
    p = [(L, L)] * 60
    edges = []
    for b in bitsof(word, 40):
        d = H if b else L
        p.append((d, L))
        edges.append(len(p))
        p.append((d, H))
    p += [(L, L)] * 60
    cfg, cfg2 = 39 % 16 | 2 << 4 | 8 << 7, 39 >> 4
    v.append(("spi_fast40", ser_settings(4, 0, word, ones(40), cfg, cfg2), ser_clocks(p, 0), [edges[-1]]))
    v.append(("spi_fast40_hi_wrong", ser_settings(4, 0, word ^ 1 << 36, ones(40), cfg, cfg2), ser_clocks(p, 0), []))
    return v


def ser_vectors():
    """type 6 vectors (S4-8 D7): the Rust PATTERNS vectors (SER_TXT, required) + the directed rows; main() checks each
    vector's SerModel hits against the Rust / literal expectation and its events (the first hit, one per arm)"""
    if not os.path.exists(SER_TXT):
        sys.exit("ref_model: %s missing (cargo test -p scope-core serial_rows writes it; gf: -i %s)" % (SER_TXT, SER_TXT))
    return ser_rust_vectors(SER_TXT) + ser_directed()


def gen_vectors(rnd):
    """(settings, clock entries) per vector: every type 0-5 x condition x DUAL / SINGLE, 3 each"""
    vecs = []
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
                    vecs.append((s, clocks))
    return vecs


class Exact(list):
    """expected real-event clocks of a directed vector, exactly (item-4 D3 / D4 boundary vectors, derived from docs/33
    alone); .disputed = a text when the hand derivation differs from the model (the vector stays, the row reports it)"""
    disputed = None


# item-4 D3 / D4 boundary vectors. Every vector: 12-clock prefix (settings restart), then scenarios, each with a 14-clock
# idle lead; hi 20 / lo -20, idle -+60, mid 0, active +-60 (falling slope: mirrored). arm is high from 4 clocks before the
# scenario's first sample change to 1 clock after the nominal event clock (beat + 3), low in between (re-arm >= 5 clocks).
# The expected clocks are hand-derived from docs/33 §2.1 (event clock = ending beat + 3; elapsed = clock difference of the
# ending and the starting sample, both slots of a clock count as that clock) and listed in BOUND_EXPECT.
BOUND_LEAD = 14


def _bound_clocks(smp, k, wins, single):
    n = len(smp) // k
    return [dict(la=smp[k * i], lb=smp[k * i + k - 1], single=single, arm=int(any(a <= i <= b for a, b in wins)), force=0)
            for i in range(n)]


def bound_vec(vecs, label, ty, cond, T, fall, single, scens, expect):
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
            wins.append((ce + 1, ce + T + 5))             # the timeout is due at beat ce + T + 1, event clock ce + T + 4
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
                wins.append((c0 - 4, c1 + 4))
                cur = c1 + 1
            else:
                e, pL, pA, jump = sc
                cL = cur + BOUND_LEAD
                sL = k * cL + pL
                sA = sL if jump else k * (cL + e) + pA
                cA = sA // k
                smp += [idl] * (sL - len(smp)) + [mid] * (sA - sL)
                smp += [act] * (k * (cA + 6) - len(smp))
                wins.append((cL - 4, cA + 4))
                cur = cA + 6
        smp += [idl] * (12 * k) + [ip] * (4 * k)
    s = dict(type=ty, cond=cond, time=T, holdoff=0, hi1=20, lo1=-20, hi2=20, lo2=-20, source=len(vecs) & 1, slope=fall)
    vecs.append((s, _bound_clocks(smp, k, wins, single), label, Exact(expect)))


def bound_matrix(vecs, expect):
    """D3: pulse (1) and slope (4) x ">" / "<" x DUAL / SINGLE x T 0..3 (rising; falling for T = 1), elapsed around T and 0;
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
                        bound_vec(vecs, label, ty, cond, T, fall, single, scens, expect.get(label, []))
    for fall, ts in ((0, (0, 1, 2)), (1, (1,))):
        for single in (0, 1):
            for T in ts:
                label = "bnd_tmo_T%d_%s_%s" % (T, "S" if single else "D", "fall" if fall else "rise")
                bound_vec(vecs, label, 2, 0, T, fall, single, [0, 1, 0] if single else [0, 0, 0], expect.get(label, []))


def bound_long(vecs, expect):
    """D4: pulse T = 65535 / 65536 / 65537, elapsed T-1, T, T+1, both conditions (DUAL, ~200k clocks per vector), and the
    SINGLE "<" T = 65536 vector with elapsed 0 (same clock) and 1 (slot 1 -> slot 0 of the next clock)"""
    for T in (65535, 65536, 65537):
        for cond in (0, 1):
            label = "bnd_long_pulse_%s_T%d" % ("lt" if cond else "gt", T)
            bound_vec(vecs, label, 1, cond, T, 0, 0, [(e, 0, 0) for e in (T - 1, T, T + 1)], expect.get(label, []))
    label = "bnd_long_pulse_lt_T65536_S_e0"
    bound_vec(vecs, label, 1, 1, 65536, 0, 1, [(0, 0, 1), (1, 1, 0), (0, 0, 1)], expect.get(label, []))


BOUND_EXPECT = {      # label -> real-event clocks (vector-relative), derived by hand from docs/33 §2.1, see above
    'bnd_long_pulse_gt_T65535': [196664],
    'bnd_long_pulse_gt_T65536': [196667],
    'bnd_long_pulse_gt_T65537': [196670],
    'bnd_long_pulse_lt_T65535': [65563],
    'bnd_long_pulse_lt_T65536': [65564],
    'bnd_long_pulse_lt_T65536_S_e0': [29, 45, 60],
    'bnd_long_pulse_lt_T65537': [65565],
    'bnd_pulse_gt_T0_D_rise': [30, 47],
    'bnd_pulse_gt_T0_S_rise': [45, 61, 77, 93],
    'bnd_pulse_gt_T1_D_fall': [47, 65],
    'bnd_pulse_gt_T1_D_rise': [47, 65],
    'bnd_pulse_gt_T1_S_fall': [110, 127, 144, 161],
    'bnd_pulse_gt_T1_S_rise': [110, 127, 144, 161],
    'bnd_pulse_gt_T2_D_rise': [65, 84],
    'bnd_pulse_gt_T2_S_rise': [179, 197, 215, 233],
    'bnd_pulse_gt_T3_D_rise': [68, 88],
    'bnd_pulse_gt_T3_S_rise': [252, 271, 290, 309],
    'bnd_pulse_lt_T0_D_rise': [],
    'bnd_pulse_lt_T0_S_rise': [],
    'bnd_pulse_lt_T1_D_fall': [],
    'bnd_pulse_lt_T1_D_rise': [],
    'bnd_pulse_lt_T1_S_fall': [29],
    'bnd_pulse_lt_T1_S_rise': [29],
    'bnd_pulse_lt_T2_D_rise': [30],
    'bnd_pulse_lt_T2_S_rise': [29, 45, 61, 77, 93],
    'bnd_pulse_lt_T3_D_rise': [31],
    'bnd_pulse_lt_T3_S_rise': [29, 45, 61, 77, 93, 110, 127, 144, 161],
    'bnd_slope_gt_T0_D_rise': [30, 52],
    'bnd_slope_gt_T0_S_rise': [50, 71, 92, 113],
    'bnd_slope_gt_T1_D_fall': [52, 75],
    'bnd_slope_gt_T1_D_rise': [52, 75],
    'bnd_slope_gt_T1_S_fall': [135, 157, 179, 201],
    'bnd_slope_gt_T1_S_rise': [135, 157, 179, 201],
    'bnd_slope_gt_T2_D_rise': [75, 99],
    'bnd_slope_gt_T2_S_rise': [224, 247, 270, 293],
    'bnd_slope_gt_T3_D_rise': [78, 103],
    'bnd_slope_gt_T3_S_rise': [317, 341, 365, 389],
    'bnd_slope_lt_T0_D_rise': [],
    'bnd_slope_lt_T0_S_rise': [],
    'bnd_slope_lt_T1_D_fall': [95],
    'bnd_slope_lt_T1_D_rise': [95],
    'bnd_slope_lt_T1_S_fall': [29, 221, 241],
    'bnd_slope_lt_T1_S_rise': [29, 221, 241],
    'bnd_slope_lt_T2_D_rise': [30, 119],
    'bnd_slope_lt_T2_S_rise': [29, 50, 71, 92, 113, 313, 333],
    'bnd_slope_lt_T3_D_rise': [31, 123],
    'bnd_slope_lt_T3_S_rise': [29, 50, 71, 92, 113, 135, 157, 179, 201, 409, 429],
    'bnd_tmo_T0_D_rise': [16, 34, 52],
    'bnd_tmo_T0_S_rise': [16, 34, 52],
    'bnd_tmo_T1_D_fall': [17, 35, 53],
    'bnd_tmo_T1_D_rise': [17, 35, 53],
    'bnd_tmo_T1_S_fall': [17, 35, 53],
    'bnd_tmo_T1_S_rise': [17, 35, 53],
    'bnd_tmo_T2_D_rise': [18, 36, 54],
    'bnd_tmo_T2_S_rise': [18, 36, 54],
}


def gen_directed():
    """S4-4 runt-neg D3 directed runt vectors (after the random ones): (settings, clock entries, label, expect) with
    expect "zero" = no real event, "dither" = no real event although the rule without depth fires, "fire" = real events.
    Sample streams: DUAL one sample per clock (both lanes), SINGLE two per clock (slot 0, slot 1), so pulse ends fall
    into both slots."""
    rnd = random.Random(SEED + 1)
    vecs = []

    def vec(label, expect, hi, lo, fall, samples, single):
        s = dict(type=3, cond=0, time=0, holdoff=0, hi1=hi, lo1=lo, hi2=hi, lo2=lo, source=len(vecs) & 1, slope=fall)
        clocks = []

        def put(a, b, arm):
            clocks.append(dict(la=a, lb=b, single=single, arm=arm, force=0))
        for _ in range(6):
            put(-128, -128, 0)
        for v in (127, 127, -128, -128, -128, -128):
            put(v, v, 0)
        pairs = [(samples[k], samples[k + 1]) for k in range(0, len(samples) - 1, 2)] if single else [(x, x) for x in samples]
        for k, (a, b) in enumerate(pairs):
            put(a, b, int(k % 12 != 0))               # re-armed every 12 clocks: every qualifying runt can show
        for _ in range(4):
            put(-128, -128, 0)
        vecs.append((s, clocks, label, expect))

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
                "dither", hi, lo, fall, smp, single)
        # shallow (3 codes past the idle threshold) vs deep (4 codes): rising / falling
        for fall in (0, 1):
            hi, lo = 40, 0
            sg = -1 if fall else 1
            thr, idle = (hi, 60) if fall else (lo, -20)
            vec("runt peak 3 codes %s %s" % ("falling" if fall else "rising", "SINGLE" if single else "DUAL"), "zero", hi, lo, fall,
                pulses(idle, [thr + sg * d for d in (1, 2, 3, 3, 2, 3)], 8, 9), single)
            vec("runt peak 4 codes %s %s" % ("falling" if fall else "rising", "SINGLE" if single else "DUAL"), "fire", hi, lo, fall,
                pulses(idle, [thr + sg * d for d in (4, 5, 10, 4, 20, 4)], 8, 9), single)
    # narrow bands (hi - lo <= 4: a sample 4 codes past the idle threshold is active, no runt) and the saturation ends
    vec("narrow band hi = lo + 3 rising", "zero", 3, 0, 0, pulses(-20, [1, 2, 3, 2, 3, 1], 6, 7), 0)
    vec("narrow band hi = lo + 4 falling", "zero", 4, 0, 1, pulses(30, [3, 2, 0, 1, -5, 2], 6, 7), 0)
    vec("band hi = lo + 5 rising: peak lo + 4 fires", "fire", 5, 0, 0, pulses(-20, [4, 4, 3, 4], 6, 7), 1)
    vec("saturated inner 127 rising (lo 124)", "zero", 127, 124, 0, pulses(100, [125, 126, 127, 126], 6, 7), 0)
    vec("saturated inner -128 falling (hi -125)", "zero", -125, -128, 1, pulses(-100, [-126, -127, -128, -127], 6, 7), 1)
    vec("inner 124 rising (lo 120): peak 124 fires", "fire", 127, 120, 0, pulses(100, [124, 123, 126], 6, 7), 0)
    vec("inner -124 falling (hi -120): peak -124 fires", "fire", -120, -127, 1, pulses(-100, [-124, -123, -126], 6, 7), 1)

    # REVIEW-TARGETS item 3 D3 / D4: timeout (type 2) due as a level. DUAL rising, hi 20 / lo -20, T = 10; the 12-clock
    # prefix as above (arm low); body from clock 12: active (60) clocks 12..17, the edge to idle at beat 18, idle (-60)
    # to the end -> due from beat 29 = stage 4 clock 32 (beat t - 3 at clock t). Expect = the vector-relative clocks of
    # the real events (level rule); the pulse rule before it loses the held one.
    def tmo(label, holdoff, active, arm_low, n, expect):
        s = dict(type=2, cond=0, time=10, holdoff=holdoff, hi1=20, lo1=-20, hi2=20, lo2=-20, source=0, slope=0)
        clocks = [dict(la=v, lb=v, single=0, arm=0, force=0) for v in [-128] * 6 + [127, 127] + [-128] * 4]
        for k in range(12, n):
            v = 60 if any(a <= k < b for a, b in active) else -60
            clocks.append(dict(la=v, lb=v, single=0, arm=int(not any(a <= k < b for a, b in arm_low)), force=0))
        clocks += [dict(la=-128, lb=-128, single=0, arm=0, force=0)] * 4
        vecs.append((s, clocks, label, expect))
    # D3 tmo_late_arm: one edge to idle, idle to the end; arm low clocks 26..36 (expiry seen at 32, +5), high from 37:
    # the timeout fires once at the first armed clock 37 (idx = beat 34)
    tmo("tmo_late_arm", 0, [(12, 18)], [(26, 37)], 80, [37])
    # D4 tmo_in_holdoff: holdoff 40; stay 1 fires at 32 (real, loads the holdoff: free from clock 73); arm low 34..35
    # only (the re-arm after that event, high otherwise); active 38..41, edge to idle at beat 42 -> due at clock 56,
    # inside the holdoff -> fires once when the holdoff ends, clock 73 (idx = beat 70)
    tmo("tmo_in_holdoff", 40, [(12, 18), (38, 42)], [(34, 36)], 100, [32, 73])

    # item-4 D2 window dither: type 5 with the minimum firmware band (13 codes: hi 6, lo -6, inner band [lo + 4, hi - 4]
    # = [-2, 2], 5 codes; mcu/scope-core acq.rs band_codes). Per vector one threshold X (hi or lo) is crossed 3 times
    # out of the band and 3 times into it, each crossing slow with +-1-code dither at X (runs of X - 1, X, X + 1 on the
    # outside side, of the mid codes between X and the inner band on the inside side). Expectation literal from the
    # construction, not from the model: rising (leave) = one event at the FIRST sample at / past X after the inner band,
    # falling (enter) = one event at the FIRST inner sample after the outside; 0 events of the other direction.
    # Clock plan: every sample change on an even body clock (DUAL: a sample held 2 clocks; SINGLE: the pair (a, b) then
    # (b, b)), arm high on odd vector clocks only, so each qualified beat b (body clock, vector clock 12 + b) fires at
    # vector clock 12 + b + 3 (arm rise there: one event per arm rise never hides a second qualified beat).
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
        smp, ev = [x + out_sign * 20] * 4, []                       # start outside on X's side (no inside: no event)
        for _ in range(3):
            for leave in (False, True):
                part, k = wcross(x, out_sign, leave)
                if leave != bool(fall):                              # rising = leave events, falling = enter events
                    ev.append(len(smp) + k)
                smp += part
        smp += [x + out_sign * 20] * (len(smp) & 1)                  # even count (SINGLE pairs)
        s = dict(type=5, cond=0, time=0, holdoff=0, hi1=W_HI, lo1=W_LO, hi2=W_HI, lo2=W_LO, source=len(vecs) & 1,
                 slope=fall)
        clocks = [dict(la=v, lb=v, single=single, arm=0, force=0) for v in [-128] * 6 + [127, 127] + [-128] * 4]
        if single:
            pairs = [(smp[k], smp[k + 1]) for k in range(0, len(smp), 2)]
            body = [p for a, b in pairs for p in ((a, b), (b, b))]
            beats = [2 * (i // 2) for i in ev]                       # sample i is in pair i // 2 at body clock 2 (i // 2)
        else:
            body = [(v, v) for v in smp for _ in (0, 1)]
            beats = [2 * i for i in ev]
        for k, (a, b) in enumerate(body):
            clocks.append(dict(la=a, lb=b, single=single, arm=(12 + k) & 1, force=0))
        clocks += [dict(la=-128, lb=-128, single=single, arm=0, force=0)] * 4
        vecs.append((s, clocks, label, ("window", [12 + b + 3 for b in beats])))
    for single in (0, 1):
        for thr in ("hi", "lo"):
            for fall in (0, 1):
                wvec("window dither +-1 at %s %s %s" % (thr, "falling (enter)" if fall else "rising (leave)",
                                                        "SINGLE" if single else "DUAL"), thr, fall, single)
    # item-4 D3-D4 boundary
    bound_matrix(vecs, BOUND_EXPECT)
    return vecs


def cfg_change_vectors():
    """TRIG-TIMER-STATE: pairs of consecutive vectors A, B on ONE model (state carries from A into B):
    [(label, (sA, clocksA), (sB, clocksB), expect = B's real event clocks, hand-derived)]. B has no prefix and other
    timed settings than A; A runs with arm low, B arms at its clock 0 (a rise); no timer restart in B's clocks 0-1.
    hi 20 / lo -20, active 60, idle -60.
    cfg_lt (stale '<', condition + limit write): A = pulse '>' 200, edge to active at A clock 6, active to A's end;
      B = pulse '<' 100: B's first edge to idle at clock 10 (elapsed 40 < 100 from the stale start) must not qualify;
      the 2nd pulse (active 20..29, edge to idle at 30, elapsed 10 < 100) = the one event, clock 33 (beat + 3).
    cfg_gt (stale '>', limit-only write): A = pulse '>' 5, edge to active at A clock 6, active 60 clocks; B = pulse
      '>' 50: B's first edge to idle at clock 10 (elapsed 64 > 50 from the stale start) must not qualify; the 2nd
      pulse (active 20..79, edge to idle at 80, elapsed 60 > 50) = the one event, clock 83.
    cfg_tmo (stale timeout, limit-only write): A = timeout T = 10, edge to idle at A clock 14, A ends at clock 19 idle
      (due at beat 25: pending, not yet due); B = timeout T = 3, idle with arm high: the stale idle stay must not fire;
      the first event is the timeout of B's own stay: edge to idle at clock 16, due at beat 16 + 3 + 1 = 20, event
      clock 23 (beat + 3, as tmo_late_arm).
    cfg_ty (stale start, type-only write: the limit T - 1 = 9 stays): A = timeout T = 10, edge to active at A clock 6,
      active to A's end; B = pulse '>' 10: B's first edge to idle at clock 10 (elapsed 40 > 10 from the stale start)
      must not qualify; the 2nd pulse (active 20..39, edge to idle at 40, elapsed 20 > 10) = the one event, clock 43."""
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
    return [("cfg_lt", lt_a, lt_b, [33]), ("cfg_gt", gt_a, gt_b, [83]), ("cfg_tmo", tm_a, tm_b, [23]),
            ("cfg_ty", ty_a, ty_b, [43])]


def cfg_change_check():
    """per pair: B's real event clocks with the fresh-start gate (= the hand-derived list) and without (a stale event)"""
    rows, fails = [], []
    for label, (sa, ca), (sb, cb), expect in cfg_change_vectors():
        at = []
        for gate in (True, False):
            m = Model(cfg_fresh=gate)
            for e in ca:
                m.step(e, sa)
            at.append([t for t, e in enumerate(cb) if (lambda r: r[0] and not r[2])(m.step(e, sb))])
        good = at[0] == expect and at[1] != at[0]
        rows.append("%s: B real events at clocks %s (stale timer state %s) %s" % (label, at[0], at[1],
                                                                                 "ok" if good else "WRONG"))
        if not good:
            fails.append(label)
    return rows, fails


def directed_check(vecs):
    """the directed vectors on fresh models with / without the runt depth: real events per vector vs the expectation"""
    fails, rows = [], []
    for s, clocks, label, expect in vecs:
        if isinstance(expect, tuple):       # window dither: exactly these real event clocks; without hysteresis more
            at = []
            for wd in (RUNT_DEPTH, 0):
                m = Model(win_depth=wd)
                at.append([t for t, e in enumerate(clocks) if (lambda r: r[0] and not r[2])(m.step(e, s))])
            good = at[0] == expect[1] and len(at[1]) > len(at[0])
            rows.append("%s: real events at clocks %s (without hysteresis %d events) %s" % (
                label, at[0], len(at[1]), "ok" if good else "WRONG expect %s" % expect[1]))
            if not good:
                fails.append(label)
            continue
        if isinstance(expect, Exact):       # item-4 D3 / D4: exactly these real event clocks, hand-derived from docs/33
            m = Model()
            at = [t for t, e in enumerate(clocks) if (lambda r: r[0] and not r[2])(m.step(e, s))]
            good = at == list(expect)
            rows.append("%s: real events at clocks %s, hand-derived %s %s" % (
                label, at if len(at) < 12 else str(at[:11])[:-1] + ", ...]", list(expect) if len(expect) < 12 else "...",
                "ok" if good else ("DISPUTED: " + expect.disputed if expect.disputed else "WRONG")))
            if not good and not expect.disputed:
                fails.append(label)
            continue
        if isinstance(expect, list):        # timeout level rule: exactly these real event clocks; the pulse rule fewer
            at = []
            for level in (True, False):
                m = Model(tmo_level=level)
                at.append([t for t, e in enumerate(clocks) if (lambda r: r[0] and not r[2])(m.step(e, s))])
            good = at[0] == expect and len(at[1]) < len(at[0])
            rows.append("%s: real events at clocks %s (pulse rule %s) %s" % (label, at[0], at[1], "ok" if good else "WRONG"))
            if not good:
                fails.append(label)
            continue
        n = []
        for depth in (RUNT_DEPTH, 0):
            m = Model(depth)
            n.append(sum(1 for e in clocks if (lambda r: r[0] and not r[2])(m.step(e, s))))
        good = {"zero": n[0] == 0, "dither": n[0] == 0 and n[1] > 0, "fire": n[0] > 0}[expect]
        rows.append("%s: %d events (without depth %d) %s" % (label, n[0], n[1], "ok" if good else "WRONG"))
        if not good:
            fails.append(label)
    return rows, fails


def main():
    out = sys.argv[1]
    txt = sys.argv[2] if len(sys.argv) > 2 else None
    os.makedirs(out, exist_ok=True)
    rnd = random.Random(SEED)
    vecs = gen_vectors(rnd)
    directed = gen_directed()
    drows, dfails = directed_check(directed)
    vecs += [(s, clocks) for s, clocks, _, _ in directed]
    crows, cfails = cfg_change_check()                    # TRIG-TIMER-STATE pairs (before the LONG vectors)
    drows += crows
    dfails += cfails
    for _, va, vb, _ in cfg_change_vectors():
        vecs += [va, vb]
    short_clocks = sum(len(c) for _, c in vecs)           # the LONG vectors (item-4 D4, ~200k clocks each) come last
    longv = []
    bound_long(longv, BOUND_EXPECT)
    lrows, lfails = directed_check(longv)
    drows += lrows
    dfails += lfails
    vecs += [(s, clocks) for s, clocks, _, _ in longv]
    serv = ser_vectors()                                  # type 6 (S4-8 D7): after the LONG vectors, a fresh model
    nser = len(vecs)                                      # (tb: one rst clock before REF_SER_START)
    vecs += [(s, clocks) for _, s, clocks, _ in serv]
    m = Model()
    sev = [[] for _ in serv]                              # type 6: event beats (vector-relative, event clock - 5)
    t0s, ser_start = [], None
    clk_hex, set_hex, lines = [], [], []
    stats = {}
    lines += ["# trigger reference vectors (S4-4 D6), generated by fpga/verify/trigger/ref_model.py (seed 0x%04X); data only" % SEED,
              "# V n t type cond(1 = '<') time holdoff source slope hi1 lo1 hi2 lo2 single : settings from clock t on (arm low)",
              "# la lb arm force : the next clock entry (t counts these lines from 0; driven before posedge t; beat idx = t mod 2^17)",
              "# E t idx lane forced : trig event after posedge t (beat t - 3, idx = (t - 3) mod 2^17); no E line = no event",
              "# replay in order from power-up (state carries across vectors); level mode absolute, sweep normal (force = the",
              "# 0x30 strobe one clock earlier), ch_enable 3; DUAL: both slots = lane a (source 0) / lane b (source 1); SINGLE:",
              "# slot 0 = la, slot 1 = lb; zone high x >= hi, low x <= lo (and not high), else mid"]
    for n, (s, clocks) in enumerate(vecs):
        if n == nser:
            ser_start, m = len(clk_hex), Model()
        if n >= nser:
            t0s.append(m.t)
        sp, sm = s.get("ser_pattern", 0), s.get("ser_mask", 0)     # 64 bits each: [15:0] at 128 / 144, [63:16] at 192 / 240
        set_hex.append("%072x" % ((sp & 0xFFFF) << 128 | (sm & 0xFFFF) << 144 | s.get("ser_cfg", 0) << 160
                                  | s.get("ser_cfg2", 0) << 172 | (sp >> 16) << 192 | (sm >> 16) << 240
                                  | (s["type"] | s["cond"] << 3) | s["time"] << 4 | s["holdoff"] << 36 | (s["hi1"] & 255) << 68
                                  | (s["lo1"] & 255) << 76 | (s["hi2"] & 255) << 84 | (s["lo2"] & 255) << 92
                                  | s["source"] << 100 | s["slope"] << 101))
        if n >= nser:                                     # type 6: hex only (the TXT is the S4-4 MCU replay)
            for e in clocks:
                t = m.t
                ev, lane, forced = m.step(e, s)
                clk_hex.append("%010x" % ((e["la"] & 255) | (e["lb"] & 255) << 8 | e["single"] << 16 | e["arm"] << 17
                                         | (t == t0s[-1]) << 19 | ev << 20 | lane << 21 | forced << 22 | n << 24))
                if ev and not forced:
                    sev[n - nser].append(t - t0s[-1] - 5)
            continue
        lines.append("V %d %d %d %d %d %d %d %d %d %d %d %d %d" % (
            n, m.t, s["type"], s["cond"], s["time"], s["holdoff"], s["source"], s["slope"], s["hi1"], s["lo1"], s["hi2"],
            s["lo2"], clocks[0]["single"]))
        key = (s["type"], s["cond"], clocks[0]["single"])
        for i, e in enumerate(clocks):
            t = m.t
            ev, lane, forced = m.step(e, s)
            w = (e["la"] & 255) | (e["lb"] & 255) << 8 | e["single"] << 16 | e["arm"] << 17 | e["force"] << 18 \
                | (i == 0) << 19 | ev << 20 | lane << 21 | forced << 22 | n << 24
            clk_hex.append("%010x" % w)
            lines.append("%d %d %d %d" % (e["la"], e["lb"], e["arm"], e["force"]))
            if ev:
                lines.append("E %d %d %d %d" % (t, (t - 3) & 0x1FFFF, lane, forced))
                r = stats.setdefault(key, [0, 0])
                r[forced] += 1
    for i, (lab, _, clocks, hits) in enumerate(serv):     # type 6: engine hits = expectation; event = the first hit
        t0 = t0s[i]
        got = [b - t0 for b in m.ser_hits if t0 <= b < t0 + len(clocks)]
        good = got == hits and sev[i] == hits[:1]
        drows.append("ser %-22s hits %s events %s exp %s %s" % (lab, got, sev[i], hits, "ok" if good else "WRONG"))
        if not good:
            dfails.append("ser " + lab)
    if len(set_hex) > 65536:                              # F4-MCU-A: 16 bit vector field (was [31:24], 256)
        sys.exit("ref_model: %d vectors > 65536 (ref_clk.hex [39:24])" % len(set_hex))
    with open(os.path.join(out, "ref_clk.hex"), "w") as f:
        f.write("\n".join(clk_hex) + "\n")
    with open(os.path.join(out, "ref_set.hex"), "w") as f:
        f.write("\n".join(set_hex) + "\n")
    with open(os.path.join(out, "ref_n.vh"), "w") as f:
        f.write("`define REF_CLOCKS %d\n`define REF_VECS %d\n`define REF_SHORT_CLOCKS %d\n`define REF_SER_START %d\n" % (
            len(clk_hex), len(set_hex), short_clocks, ser_start))
    if txt:
        with open(txt, "w") as f:
            f.write("\n".join(lines) + "\n")
    thin = [k for k in sorted(set((t, c, sg) for t in range(6) for c in (0, 1) for sg in (0, 1)))
            if stats.get(k, [0, 0])[0] < 3]
    print("ref_model: %d vectors, %d clocks, real events per (type, cond, single): %s" % (
        len(set_hex), len(clk_hex), " ".join("%d%d%d=%d/%d" % (k + tuple(v)) for k, v in sorted(stats.items()))))
    print("ref_model directed (S4-4 runt-neg D3, timeout level rule, item-4 D2 window dither, cfg change):\n  " + "\n  ".join(drows))
    if dfails:
        sys.exit("ref_model: directed vectors wrong: %s" % dfails)
    if thin:
        sys.exit("ref_model: fewer than 3 real events for (type, cond, single) %s" % thin)


if __name__ == "__main__":
    main()
