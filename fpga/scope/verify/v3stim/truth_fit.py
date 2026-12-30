"""The samples a take must hold when the ADC pads carry the co-simulation ramp (cosim_top.v: code =
(c >> sh)[7:0], c + 1 per core clock), for the rows of truth.py that judge a whole take (ROLL,
ORDER, DEEP). The model is made from the list rows and the docs alone; only the clock of the first
sample is free (one phase per take, the same in every lane), because the recorder starts at any
time. The units a take is made of: see take_unit."""


class Unit:
    """beats of one unit: `count` beats `step` clocks apart, the next unit `advance` clocks later;
    `order` = its samples"""

    def __init__(self, advance, count, step, order):
        self.advance, self.count, self.step, self.order = advance, count, step, order
        self.size = len(order)                    # samples per unit


def take_unit(clocks, fmt, zip_m1):
    """the Unit of a take of format fmt at `clocks` core clocks per sample interval, or a reason
    string (no model). A take is a row of units, each read from its beats (core clocks counted from
    the first beat of unit 0; docs/developer/32-frontend.md, docs/developer/47-record-contract.md):
      raw       one sample per interval of reload + 1 clocks (packed SINGLE: the samples of group a
                at consecutive intervals, two per element, so one per interval as well)
      PEAK      (min, max) over every clock of an interval, the minimum first
      zip pair  (max, min) over a group of zip_m1 + 1 samples; the groups start at the first sample
                of the window"""
    if fmt == "SINGLE" and clocks == 1:
        return "SINGLE at reload 0 has two samples per clock (LANESEQ judges it)"
    if fmt == "PEAK":
        return "PEAK with zip has no model" if zip_m1 else Unit(clocks, clocks, 1, ("min", "max"))
    if zip_m1:
        return Unit((zip_m1 + 1) * clocks, zip_m1 + 1, clocks, ("max", "min"))
    return Unit(clocks, 1, clocks, ("min",))


class Model:
    """expected unit of one lane: table = the 256 output codes by ramp code, sh = the ramp shift"""

    def __init__(self, table, sh, unit):
        self.table, self.sh, self.unit, self.known = table, sh, unit, {}

    def at(self, clock):
        """samples of the unit whose first beat is at `clock`"""
        u, sh = self.unit, self.sh
        if u.step <= 1 << sh:     # no code is stepped over: first and last beat give the codes
            key = (clock >> sh & 255, (clock + (u.count - 1) * u.step >> sh) - (clock >> sh))
            codes = range(key[0], key[0] + key[1] + 1)
        else:
            key = codes = tuple(clock + j * u.step >> sh & 255 for j in range(u.count))
        if key not in self.known:
            v = [self.table[c & 255] for c in codes]
            self.known[key] = tuple(min(v) if o == "min" else max(v) for o in u.order)
        return self.known[key]

    def starts(self, got):
        """the first-beat clocks (modulo the ramp period) at which some beat reads got[0]: a
        superset of the matching ones"""
        u, sh, out = self.unit, self.sh, set()
        last = (u.count - 1) * u.step
        for code in (c for c in range(256) if self.table[c] == got[0]):
            lo, hi = code << sh, code + 1 << sh
            for a, b in [(lo - last, hi)] if u.step <= 1 << sh else [(lo - j * u.step, hi - j * u.step) for j in range(u.count)]:
                out.update(c % (256 << sh) for c in range(a, b))
        return sorted(out)


def ramp_fit(lanes, tables, sh, unit, part=None):
    """(fault or None, text) of ramp_phases"""
    return ramp_phases(lanes, tables, sh, unit, part)[:2]


def ramp_phases(lanes, tables, sh, unit, part=None):
    """(fault or None, text, phases): the units part = (first, end) of every lane (default all)
    equal the model at one common phase = the clock of the ramp at the first beat of the first
    unit judged; phases = every phase that fits (modulo the ramp period). A fault names the
    first sample at which no phase is left: got, and want at a phase that fits everything
    before it."""
    first, end = part or (0, len(lanes[0]) // unit.size)
    if len(lanes) != len(tables) or not 0 <= first < end or any(len(v) < end * unit.size for v in lanes):
        return "no fit: %d lanes (want %d), units %d..%d of %s samples" % (
            len(lanes), len(tables), first, end, [len(v) for v in lanes]), "", []
    models, phases = [Model(t, sh, unit) for t in tables], None
    for g in range(first, end):
        for li, (v, m) in enumerate(zip(lanes, models)):
            at, ahead = g * unit.size, (g - first) * unit.advance
            got = tuple(v[at:at + unit.size])
            left = [p for p in (m.starts(got) if phases is None else phases) if m.at(p + ahead) == got]
            if not left:
                mid = phases[len(phases) // 2] if phases else None
                want = "no unit of the ramp" if phases is None else \
                    "%s at phase %d" % (m.at(mid + ahead), mid)
                return "lane %d sample %d: got %s, want %s" % (li, at, got, want), "", []
            phases = left
    return None, "%d %s at ramp clock %d%s" % (
        end - first, "samples" if unit.size == 1 else "pairs", phases[0],
        "" if len(phases) == 1 else " (%d phases fit)" % len(phases)), phases


def zip_wraps(v):
    """indices of the (max, min) pairs of a zip take lane that hold a ramp wrap (CENTRE row rule of
    truth.py); a wrap inside pair k also puts pair k + 1 below k's max: one wrap"""
    half, out = (max(v) - min(v)) / 2, []
    pairs = [(max(a, b), min(a, b)) for a, b in zip(v[0::2], v[1::2])]
    for k, (mx, mn) in enumerate(pairs):
        if (mx - mn > half or (k and mn < pairs[k - 1][0] - half)) and (not out or k > out[-1] + 1):
            out.append(k)
    return out
