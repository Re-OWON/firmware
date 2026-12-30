"""The rows of truth.py for the generator lists row_gen_* (GENTABLE, GENBURST, GENMANUAL,
GENNOISE)."""
from truth_text import span

# GEN_PIN_OF_BIT: the DAC pin that carries code bit k (PIN_OF_BIT of the generator block),
# docs/developer/46-register-map.md rows 0x8D cmd_gen_restart (the next word is point 0, whatever its data)
# and 0x8E gen_data (address wraps at 1024), 0xA8 cmd_gen_apply (no waveform row acts without it),
# docs/developer/42-gen.md, "Burst gate": the 40-bit phase; DAC clock = core clock, 125 MHz
GEN_PIN_OF_BIT = (0, 1, 7, 13, 6, 10, 5, 12, 4, 9, 3, 8, 2, 11)
GEN_POINTS, GEN_PHASE_BITS, DAC_NS = 1024, 40, 8


def gen_code(raw):
    """probe1 word (DAC register in pin order) -> 14-bit code"""
    return sum(((raw >> p) & 1) << k for k, p in enumerate(GEN_PIN_OF_BIT))


def gen_raw(code):
    return sum(((code >> k) & 1) << p for k, p in enumerate(GEN_PIN_OF_BIT))


def gen_stage(wave, gain, offset):
    """docs/developer/42-gen.md, "Contract", output stage: clamp(((wave - 8192) x gain) >> 16 + 8192 + offset,
    0..16383)"""
    return min(16383, max(0, (((wave - 8192) * gain) >> 16) + 8192 + offset))


def gen_list(text):
    """the list's table (W 8d = point address 0, W 8e = point at the address, then + 1 mod 1024) and
    per 'S n gap' op: n, gap, the rows as of the last apply command (W a8, docs/developer/46-register-map.md
    row 0xA8: a row written after it has no effect yet) and the burst commands (W a9) since the
    previous S op"""
    pts, addr, w, applied, blocks, bursts = [None] * GEN_POINTS, 0, {}, {}, [], 0
    for ln in text.splitlines():
        p = ln.split()
        if p[:1] == ["W"]:
            r, v = int(p[1], 16), int(p[2], 16)
            if r == 0x8D:
                addr = 0
            elif r == 0x8E:
                pts[addr], addr = v & 0x3FFF, (addr + 1) % GEN_POINTS
            bursts += r == 0xA9
            w[r] = v
            if r == 0xA8:
                applied = dict(w)
        elif p[:1] == ["S"]:
            blocks.append(dict(n=int(p[1]), gap=float(p[2]), rows=applied, bursts=bursts))
            bursts = 0
    return pts, blocks


def gen_levels(pts):
    """runs of equal points from point 0 in table order: [(value, points)]; None if point 0 is not a
    run start or the run values are not distinct (the order rule needs each level once per cycle)"""
    if None in pts or pts[-1] == pts[0]:
        return None
    lv = []
    for v in pts:
        if lv and lv[-1][0] == v:
            lv[-1][1] += 1
        else:
            lv.append([v, 1])
    return lv if len({v for v, _ in lv}) == len(lv) else None


def gen_block(pts, b, raw):
    """one S block -> dict: runs [(level index | None, first sample, samples)], level count m, cycle
    P (ns), dwell (ns) per level, settings; expected codes = the table levels through gen_stage with
    the applied rows. None = not judgeable: also with noise on (gen_mode [4:2],
    docs/developer/46-register-map.md row 0x87), which moves every code, or with the ramp on (gen_mode [5]:
    the step and the gain move at every tick)"""
    lv = gen_levels(pts)
    r = b["rows"]
    gain, off = r.get(0x88, 0), r.get(0x8F, 0) & 0x3FFF
    # gen_offset 14-bit signed (row 0x8F)
    off = off - 0x4000 if off & 0x2000 else off
    step = r.get(0x84, 0) | r.get(0x85, 0) << 16 | (r.get(0x86, 0) & 0xFF) << 32
    if lv is None or not step or not r.get(0x80, 0) & 1 or r.get(0x87, 0) >> 2 & 15:
        return None
    codes = [gen_stage(v, gain, off) for v, _ in lv]
    if len(set(codes)) != len(codes):
        return None
    of = {c: j for j, c in enumerate(codes)}
    p_ns = (1 << GEN_PHASE_BITS) / step * DAC_NS
    runs = []
    for i, x in enumerate(raw):
        j = of.get(gen_code(x))
        if runs and runs[-1][0] == j:
            runs[-1][2] += 1
        else:
            runs.append([j, i, 1])
    return dict(runs=runs, m=len(lv), p_ns=p_ns, dwell=[k * p_ns / GEN_POINTS for _, k in lv], gap=b["gap"],
                mode=r.get(0x87, 0) & 3, bursts=b["bursts"], count=r.get(0x8A, 0),
                # docs/developer/46-register-map.md row 0x8B: the row = period - 1
                period=(r.get(0x8B, 0) | r.get(0x8C, 0) << 16) + 1)


def gen_bursts(g, start_idle=False):
    """docs/developer/42-gen.md, "Burst gate", on one block: idle = a point-0 run longer than one
    played point-0 dwell (the gate holds phase 0); a burst = the runs between two idle runs; its
    start = its first non-point-0 sample - the point-0 dwell (a burst starts at phase 0, the idle
    level and its own first point-0 dwell are one run), its end = the next idle run's first sample.
    start_idle: the block continues an idle state (its first point-0 run is idle at any length).
    Returns (bursts [(start ns, end ns, full cycles, order ok)], lead samples before the first idle
    run, trailing non-idle samples after the last idle run, unknown-code samples)"""
    gap, m, runs = g["gap"], g["m"], g["runs"]
    lim = g["dwell"][0] + gap + DAC_NS
    idle = [k for k, (j, i, n) in enumerate(runs)
            if j == 0 and (n * gap > lim or (start_idle and k == 0))]
    unknown = sum(n for j, i, n in runs if j is None)
    if not idle:
        return [], sum(n for _, _, n in runs), 0, unknown
    out = []
    for a, b in zip(idle, idle[1:]):
        mid = runs[a + 1:b]
        seq = [0] + [j for j, _, _ in mid] + [0]
        order = all(j is not None for j in seq) and all(y == (x + 1) % m for x, y in zip(seq, seq[1:]))
        t0 = (runs[a + 1][1] + 1) * gap - g["dwell"][0]
        t1 = (runs[b][1] + 1) * gap
        out.append((t0, t1, sum(j == m - 1 for j, _, _ in mid), order))
    return out, runs[idle[0]][1], sum(n for _, _, n in runs[idle[-1] + 1:]), unknown


def gen_rows(report, name, d):
    """row_gen_table (gen::Upload start / sample x 8192 / finish of the 8-level staircase tests.rs
    level(i), File slot, 976.5625 kHz = phase step 2^33 = 128 DAC clocks per cycle, then 'S 300 8'):
      GENTABLE  every sample is a table level through the output stage of docs/developer/42-gen.md, "Contract"
                (gain 0x88,
                offset 0x8F, levels = the uploaded points, distinct point 0), consecutive levels
                follow the table order (level j -> j + 1, the last -> point 0), every level seen,
                every inner run lasts its points x P / 1024 within one sample gap + 1 DAC clock (P =
                2^40 / phase step DAC clocks), and the point-0 run starts after the first run lie k
                x P apart over the whole block within one sample gap (total period, 2 % off fails);
                sample count = the S op's n.
    row_gen_burst (+ gen::mod_hw Burst: count N 0x8A, period - 1 0x8B/0x8C DAC clocks, gen_mode 0x87
    [1:0] = 1, then the apply command 0xA8, docs/developer/42-gen.md, "Settings: rows and one apply command";
    'D 2', 'S 2600 8'):
      GENBURST  docs/developer/42-gen.md, "Burst gate": the block starts idle (gate on: no plain playback
                left), >= 2
                complete bursts, each exactly N full cycles in table order from point 0 back to the
                idle point-0 level, N x P long within 2 DAC clocks + one gap; successive starts one
                period apart within 2 DAC clocks + one gap; every sample a table level; no point-0
                run is missing between bursts (no idle = no burst).
    row_gen_manual (gen::mod_hw with the manual start, gen_mode 3; 'D 2', 'S 800 8';
    gen::mod_trigger = one burst command 0xA9 before each later S block):
      GENMANUAL block 0: idle throughout (> one period: no automatic start); each later block (one
                W a9 before it, gen_mode [1:0] still 3): starts idle, exactly one burst of N cycles
                (as GENBURST), idle to the block end (no second start in more than one period)."""
    pts, blocks = gen_list(d["list"])
    sm = d.get("samples", [])
    tag = {"row_gen_table": "GENTABLE", "row_gen_burst": "GENBURST", "row_gen_manual": "GENMANUAL"}.get(name, "GEN?")
    if len(sm) != len(blocks) or any(len(s["raw"]) != b["n"] for s, b in zip(sm, blocks)):
        report.row(tag, name, False, "sample blocks %s, list S ops %s (replay.py S conservation)" %
            ([len(s["raw"]) for s in sm], [b["n"] for b in blocks]))
        return
    gs = [gen_block(pts, b, s["raw"]) for b, s in zip(blocks, sm)]
    if not gs or None in gs:
        report.row(tag, name, False, "table / applied settings not judgeable (point 0 not distinct, step 0, gen_on 0 or noise on)")
        return
    tol = 2 * DAC_NS + gs[0]["gap"]

    def burst_ok(g, bl):
        return all(c == g["count"] and o and abs(t1 - t0 - g["count"] * g["p_ns"]) <= tol for t0, t1, c, o in bl)

    def fmt(bl):
        return ["%.0f+%.0f ns %d cyc%s" % (t0, t1 - t0, c, "" if o else " ORDER") for t0, t1, c, o in bl]

    if name == "row_gen_table":
        g = gs[0]
        runs, gap = g["runs"], g["gap"]
        unknown = sum(n for j, _, n in runs if j is None)
        seq = [j for j, _, _ in runs]
        order = unknown == 0 and all(y == (x + 1) % g["m"] for x, y in zip(seq, seq[1:]))
        dw = [(j, n * gap, g["dwell"][j]) for j, _, n in runs[1:-1] if j is not None]
        dwell_ok = all(abs(t - want) <= gap + DAC_NS for _, t, want in dw)
        # total period: the starts of the point-0 runs after the first run (the first is cut)
        # lie k x P apart (each start is known to one sample gap, so the span to within one gap):
        # the n cycles are judged against n x P, not only each dwell
        st = [i for j, i, _ in runs[1:] if j == 0]
        span = (st[-1] - st[0]) * gap if len(st) >= 2 else 0
        want_span = (len(st) - 1) * g["p_ns"]
        total_ok = len(st) >= 2 and abs(span - want_span) <= gap
        ok = order and dwell_ok and total_ok and set(seq) == set(range(g["m"]))
        report.row("GENTABLE", name, ok, "%d samples, %d unknown codes, level sequence %s, "
            "inner dwell ns %s (want %s), %d cycles span %.0f ns (want %.0f)" %
            (len(sm[0]["raw"]), unknown, seq[:20], sorted({round(t) for _, t, _ in dw}),
             sorted({round(x) for x in g["dwell"]}), max(len(st) - 1, 0), span, want_span))
    elif name == "row_gen_burst":
        g = gs[0]
        bl, lead, trail, unknown = gen_bursts(g, start_idle=True)
        starts = [t0 for t0, _, _, _ in bl]
        sp = [b - a for a, b in zip(starts, starts[1:])]
        mode_ok = g["mode"] & 3 == 1 and g["count"] >= 1
        ok = mode_ok and unknown == 0 and lead == 0 and len(bl) >= 2 and burst_ok(g, bl) and \
            all(abs(x - g["period"] * DAC_NS) <= tol for x in sp)
        report.row("GENBURST", name, ok, "mode %d count %d period %d clk (P %.0f ns): bursts %s, start spacing %s ns, lead %d, "
            "trailing %d, unknown %d" % (g["mode"], g["count"], g["period"], g["p_ns"], fmt(bl),
                                          [round(x) for x in sp], lead, trail, unknown))
    elif name == "row_gen_manual":
        det, ok = [], gs[0]["mode"] & 3 == 3 and len(gs) >= 2       # block 0 idle: no manual burst
        for k, g in enumerate(gs):
            bl, lead, trail, unknown = gen_bursts(g, start_idle=True)
            if k == 0:
                good = unknown == 0 and not bl and trail == 0 and lead == 0 and g["bursts"] == 0
            else:
                good = unknown == 0 and lead == 0 and trail == 0 and len(bl) == 1 and burst_ok(g, bl) and \
                    g["bursts"] == 1 and g["mode"] & 3 == 3
            ok = ok and good
            det.append("block %d mode %d commands %d: bursts %s lead %d trailing %d unknown %d%s" %
                       (k, g["mode"], g["bursts"], fmt(bl), lead, trail, unknown, "" if good else " BAD"))
        report.row("GENMANUAL", name, ok, "; ".join(det))
    else:
        report.row(tag, name, False, "no rule")


NOISE_LAGS = 8                              # correlation distances judged (1 to 8 DAC clocks)
# docs/developer/46-register-map.md row 0x87: level k = +-510 x 2^(k-7) codes, sigma 148 x 2^(k-7)
NOISE_PEAK, NOISE_SIGMA = 510, 148


def noise_rows(report, name, d):
    """GENNOISE (row_gen_noise: the staircase of row_gen_table + gen_mode [4:2] = noise level k,
    plain playback, one DAC sample per clock): code = the table level through gen_stage + noise
    (docs/developer/42-gen.md, "Contract"). The nearest level of every sample: the levels follow the table
    order, all of them occur, every inner run lasts its dwell within one sample. Residual to that
    level (docs/developer/46-register-map.md row 0x87): |r| <= 510 x 2^(k-7) + 1, rms = 148 x 2^(k-7) within
    10 %, |mean| <= 4 sigma / sqrt n + 1; a new word every DAC clock (docs/developer/46-register-map.md row
    0x87 'each new 32-bit word of one 65-bit LFSR', one word per core clock: gen_core.py Noise
    docstring; core clock = DAC clock: docs/developer/42-gen.md Clock domain), and with it |correlation at
    every distance of 1 to 8 samples| <= 4 / sqrt n (a word held 2 clocks = 0.5 at 1, noise
    repeating every 4 clocks +a +a -a -a = -1 at 2)."""
    pts, blocks = gen_list(d["list"])
    sm, lv = d.get("samples", []), gen_levels(pts)
    r = blocks[0]["rows"] if blocks else {}
    k, step = r.get(0x87, 0) >> 2 & 7, r.get(0x84, 0) | r.get(0x85, 0) << 16 | (r.get(0x86, 0) & 0xFF) << 32
    if len(blocks) != 1 or len(sm) != 1 or len(sm[0]["raw"]) != blocks[0]["n"] or blocks[0]["gap"] != DAC_NS or lv is None \
            or not k or r.get(0x87, 0) & 3 or not step or not r.get(0x80, 0) & 1:
        report.row("GENNOISE", name, False, "sample blocks %s, list S ops %s, gen_mode 0x%x, step %d: not judgeable" %
            ([len(s["raw"]) for s in sm], [(b["n"], b["gap"]) for b in blocks], r.get(0x87, 0), step))
        return
    off = r.get(0x8F, 0) & 0x3FFF
    codes = [gen_stage(v, r.get(0x88, 0), off - 0x4000 if off & 0x2000 else off) for v, _ in lv]
    peak, sigma = NOISE_PEAK * 2.0 ** (k - 7), NOISE_SIGMA * 2.0 ** (k - 7)
    apart = min(abs(a - b) for i, a in enumerate(codes) for b in codes[:i])
    if apart <= 2 * (peak + 1) or min(codes) < peak or max(codes) > 16383 - peak:
        report.row("GENNOISE", name, False, "levels %s: the noise of +-%.0f reaches the next level or the DAC range" % (codes, peak))
        return
    got = [gen_code(x) for x in sm[0]["raw"]]
    near = [min(range(len(codes)), key=lambda j: abs(c - codes[j])) for c in got]
    res, n = [c - codes[j] for c, j in zip(got, near)], len(got)
    starts = [0] + [i for i in range(1, n) if near[i] != near[i - 1]] + [n]
    seq = [near[i] for i in starts[:-1]]
    # in DAC clocks = samples
    dwell = [pt * (1 << GEN_PHASE_BITS) / step / GEN_POINTS for _, pt in lv]
    order = all(b == (a + 1) % len(lv) for a, b in zip(seq, seq[1:])) and set(seq) == set(range(len(lv)))
    slow = [(seq[i], starts[i + 1] - starts[i]) for i in range(1, len(seq) - 1)
            if abs(starts[i + 1] - starts[i] - dwell[seq[i]]) > 1]
    mean = sum(res) / n
    rms = (sum((x - mean) ** 2 for x in res) / n) ** 0.5
    corrs = [sum((a - mean) * (b - mean) for a, b in zip(res, res[lag:])) / n / rms ** 2 if rms else 1.0
             for lag in range(1, NOISE_LAGS + 1)]
    corr = max(corrs, key=abs)
    top = max(map(abs, res))
    ok = order and not slow and top <= peak + 1 and abs(rms / sigma - 1) <= 0.1 and abs(mean) <= 4 * sigma / n ** 0.5 + 1 \
        and abs(corr) <= 4 / n ** 0.5
    report.row("GENNOISE", name, ok, "level %d, %d samples, %d runs in table order %s, wrong dwells %s; noise max %.0f (<= %.0f), rms %.1f "
        "(want %.1f +-10 %%), mean %.2f, worst correlation %.3f at distance %d (<= %.3f)" %
        (k, n, len(seq), order, slow[:4], top, peak + 1, rms, sigma, mean, corr, corrs.index(corr) + 1, 4 / n ** 0.5))
