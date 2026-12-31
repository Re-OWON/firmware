# Vectors of the trigger reference model for writes of the four threshold rows, which restart nothing
# (docs/developer/33-trigger.md, "Threshold rule"). Used by ref_model.py only; `ref` = that module.
THRESHOLD_WRITES = 1200     # random writes, most of them of threshold rows only


def threshold_rows(ref):
    """writes of threshold rows only: `then` gives the clocks after the row `before` as parts (thresholds
    written at its first clock, level parts, expected beats). They restart nothing"""
    out = []
    L, M, H = -60, 0, 60

    def chain(group, label, body, first, *then, arm_low=None, **settings):
        """body: levels of the first row; literal() adds EV + 4 beats of the last level"""
        ref.literal(out, group, label + ": before", body, first, arm_low=arm_low, **settings)
        s = out[-1].settings
        for n, (new, parts, events) in enumerate(then):
            s = dict(s, thresholds_only=1, **new) if "holdoff" not in new else dict(s, thresholds_only=0)
            low = [b + ref.EV + 1 for b in events]
            clocks = [dict(la=v, lb=-v, single=0, arm=int(i not in low), force=0) for i, v in enumerate(ref.runs(*parts))]
            out.append(ref.Row(s, clocks, group, "%s, write %d" % (label, n + 1), ref.real(events)))

    # holdoff 60, its event 17 beats before the first write: the next event is due 45 beats after that
    # write. The writes of hi and lo are 10 beats apart
    hi, lo = dict(hi1=30), dict(lo1=-10)
    head = (ref.runs((L, 8), (H, 4), (L, 4)), [(8, 0)])
    chain(ref.G_THR_HOLDOFF, "thresholds written in a holdoff, edge in its last beat", *head, (hi, [(L, 10)], []),
          (lo, [(L, 10), (H, 3), (L, 21), (H, 3), (L, 3), (H, 3), (L, 12)], [40]), holdoff=60)
    chain(ref.G_THR_HOLDOFF, "thresholds written in a holdoff, edge one beat after it", *head, (hi, [(L, 10)], []),
          (lo, [(L, 10), (H, 3), (L, 22), (H, 3), (L, 12)], [35]), holdoff=60)
    chain(ref.G_THR_HOLDOFF, "threshold and then another row written in a holdoff", *head, (hi, [(L, 10)], []),
          (dict(holdoff=60), [(L, ref.SETTLE + 1), (H, 3), (L, 80)], [ref.SETTLE + 1]), holdoff=60)
    # running times: 27 beats from the start to the end, over both writes
    for T, end in ((26, [5]), (27, [])):
        for what, ty, idle, stay, last in (("pulse", 1, L, H, L), ("slope", 4, L, M, H)):
            chain(ref.G_THR_TIME, "thresholds written in a running %s > %d" % (what, T), ref.runs((idle, 8), (stay, 3)), [],
                  (hi, [(stay, 10)], []), (lo, [(stay, 5), (last, 15)], end), type=ty, time=T)
    chain(ref.G_THR_TIME, "thresholds written in a runt", ref.runs((L, 8), (M, 3)), [], (hi, [(M, 10)], []),
          (lo, [(M, 5), (L, 15)], [5]), type=3)
    # idle for 12 beats before the first write, so T = 40 is over at its beat 29
    chain(ref.G_THR_TIME, "thresholds written in a running timeout", ref.runs((H, 4), (L, 3)), [], (hi, [(L, 10)], []),
          (lo, [(L, 40)], [19]), type=2, time=40)
    # .. or at the first beat judged by the second write
    chain(ref.G_THR_TIME, "timeout due at a write", ref.runs((H, 4), (L, 3)), [], (hi, [(L, 10)], []),
          (lo, [(L, 40)], [ref.SETTLE]), type=2, time=23)
    chain(ref.G_THR_TIME, "thresholds written after a fired timeout", ref.runs((H, 4), (L, 20)), [(15, 0)], (hi, [(L, 10)], []),
          (lo, [(L, 60)], []), type=2, time=10)
    # constant levels, the write alone changes the state: no event and nothing is timed from it, but
    # the timeout of a line that becomes idle. Then one real event under the new thresholds
    for label, dc, one, two, parts, events, settings in (
            ("edge, lower level", 10, dict(hi1=5), dict(lo1=-35), [(L, 8), (H, 8)], [28], {}),
            ("falling edge, higher level", 30, dict(hi1=60), dict(lo1=40), [(70, 8), (M, 8)], [28], dict(slope=1)),
            ("window moved off the level", 0, dict(hi1=80), dict(lo1=40), [(60, 8), (M, 8)], [28], dict(type=5)),
            ("window moved onto the level", 60, dict(hi1=90), dict(lo1=30), [(M, 8), (H, 8)], [28], dict(type=5, slope=1)),
            ("pulse, lower level", 10, dict(hi1=5), dict(lo1=-35), [(L, 8), (H, 8), (L, 8)], [36], dict(type=1, time=5)),
            ("slope, idle left by the write", -30, {}, dict(lo1=-40), [(H, 8), (L, 4), (M, 8), (H, 8)], [40], dict(type=4, time=5)),
            ("runt, idle left by the write", -30, {}, dict(lo1=-40), [(L, 8), (M, 8), (L, 8)], [36], dict(type=3)),
            ("timeout, idle by the write", 30, dict(hi1=60), dict(lo1=40), [], [ref.SETTLE + 11], dict(type=2, time=10))):
        chain(ref.G_THR_DC, label + " on a constant level", [dc] * 20, [], (one, [(dc, 10)], []), (two, [(dc, 20), *parts], events),
              arm_low=range(12), **settings)
    # serial, 2 samples 8 and 24 clocks after the falling edge. The frame starts 12 beats before the
    # write and ends in it; a change of the line by the write drops it, and starts none
    ser = dict(type=6, time=16, slope=1, ser_pattern=0, ser_mask=3, ser_cfg=ref.ser_cfg(2))
    chain(ref.G_THR_SER, "thresholds written in a serial frame", ref.runs((H, 20), (L, 3)), [], (hi, [(L, 10)], []), (lo, [(L, 40)], [2]), **ser)
    free = dict(ser, ser_mask=0)
    chain(ref.G_THR_SER, "threshold ends the start bit of a serial frame", ref.runs((H, 20), (-30, 3)), [], (dict(lo1=-50), [(-30, 10)], []),
          (dict(hi1=-40), [(-30, 60)], []), **dict(free, time=40))
    chain(ref.G_THR_SER, "threshold moved over a resting serial line", ref.runs((30, 40)), [], (dict(hi1=60), [(30, 10)], []),
          (dict(lo1=40), [(30, 60)], []), arm_low=range(40), **free)
    return out


def threshold_random(ref, rnd):
    """random writes of threshold rows only between writes of other rows, of all types, at least 5 clocks
    apart, armed: the holdoff, the times and the serial frames run on across them"""
    out, v, single = [], [0, 0], 0
    s = dict(type=0, cond=0, time=3, holdoff=0, hi1=20, lo1=-20, hi2=20, lo2=-20, source=0, slope=0)
    for n in range(THRESHOLD_WRITES):
        s = dict(s, thresholds_only=int(n % 40 != 0 and rnd.random() < 0.8))
        if n % 40 == 0:
            single = rnd.randint(0, 1)
        if s["thresholds_only"]:
            ch = rnd.choice("12")
            s["hi" + ch] = max(-60, min(60, s["hi" + ch] + rnd.randint(-30, 30)))
            s["lo" + ch] = s["hi" + ch] - rnd.randint(-2, 40)
        else:
            s.update(type=rnd.randint(0, 5 if single else 6), cond=rnd.randint(0, 1), time=rnd.choice([1, 2, rnd.randint(3, 40)]),
                     holdoff=rnd.choice([0, 0, rnd.randint(1, 120)]), source=rnd.randint(0, 1), slope=rnd.randint(0, 1))
            if s["type"] == 6:
                s.update(time=rnd.randint(16, 24), ser_pattern=rnd.randint(0, 3), ser_mask=rnd.randint(0, 3),
                         ser_cfg=ref.ser_cfg(2, mode=rnd.randint(0, 1), idle=rnd.randint(0, 2)))
        clocks = []
        for _ in range(rnd.choice([5, 6, rnd.randint(8, 60)])):
            for ch in (0, 1):
                move = rnd.random()
                v[ch] = rnd.randint(-80, 80) if move < 0.06 else max(-128, min(127, v[ch] + rnd.randint(-6, 6))) if move < 0.2 else v[ch]
            clocks.append(dict(la=v[0], lb=v[1], single=single, arm=int(rnd.random() > 0.1), force=0))
        out.append(ref.Row(s, clocks, ref.G_THR_RANDOM, "", None))
    return out
