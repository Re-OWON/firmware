"""Self-test cases of truth_deep.py: ROLL, DEEP and the DEEP trigger phase. The phase: the sample of
the window that is the trigger sample starts 0..I-1 clocks after the event of the group a ramp (I =
reload + 1), in both takes of deep32 (DUAL) and deep64 (packed SINGLE). The takes are made by
ramp_take at the phase that puts the event `off` clocks before that sample; the event is the first
ramp code whose front-end code reaches the high threshold (a rising edge from the wrap), found here
without trigger_phases."""
from signs import s8
from truth_bench import lst
from truth_ramp import ramp_take
from truth_rows import fe_code, take_rows, trigger_index
from truth_text import list_regs

SH = 11


def deep_clock(text, k, off):
    """the ramp clock of the first beat of take k such that its trigger sample starts `off` clocks
    after the event"""
    r, w = take_rows(text)[k], list_regs(text)
    event = next(u for u in range(256) if fe_code(w, "a", u - 128) >= s8(w[0x35])) << SH
    clocks = (r[0x20] | (r[0x21] & 0x3FFF) << 16) + 1
    return (event + off - trigger_index(r) * clocks) % (256 << SH)


def roll_rows(bench):
    """ROLL (roll.lst: 7 takes of the live record, triggered 0, take_ref = the position after the
    newest element)"""
    text = lst("roll")
    rd = [ramp_take(text, 0, c) for c in (0, 100000, 200000, 200000, 300000, 400000, 500000)]
    lens = [1, 51, 52, 52, 1, 51, 67]

    def case(lens, status=0x11, ref_off=None, data=rd):
        over = lambda i, r: dict(triggered=0, take_start=0, take_len=lens[i],
                                 take_ref=lens[i] + (1 if ref_off == i else 0))
        rds = [dict(reg=0x0E, value=status, after_write_ns=100, after_takes=2)]
        return bench.lists_case("roll", {"roll": (text, data, dict(over=over, reads=rds))})[0]
    out = [bench.good("ROLL", "growing, held, stop, resume", case(lens))]
    out.append(bench.damaged("ROLL", "take_ref one off (start + len != ref)", case(lens, ref_off=3)))
    out.append(bench.damaged("ROLL", "held take still growing", case([1, 51, 52, 60, 1, 51, 67])))
    out.append(bench.damaged("ROLL", "not STOPPED after stop", case(lens, status=0x10)))
    out.append(bench.damaged("ROLL", "SCAN 0 restarted the record", case([1, 51, 52, 52, 1, 60, 50])))
    # nothing but 0 read; one wrong pair in the record; stale ring outside it
    out.append(bench.only("ROLL", "every sample of every take 0", case(lens, data=[[[0] * 600] * 2] * 7)))
    out.append(bench.only("ROLL", "newest pair of take 6 one code off", case(lens, data=rd[:6] + [[v[:-1] + [v[-1] + 1] for v in rd[6]]])))
    out.append(bench.good("ROLL", "stale ring before the record", case(lens, data=[[[7] * 588 + v[588:] for v in ln] for ln in rd])))
    out.append(bench.only("ROLL", "take 5 with 4 whole pairs", case([1, 51, 52, 52, 1, 49, 67])))
    return all(out)


def deep_cases(bench):
    """DEEP (deep32 DUAL, deep64 SINGLE: 25 clocks per sample, take 0 zipped, take 1 raw)"""
    out = []
    for name in ("deep32", "deep64"):
        text = lst(name)
        half = 16384 if name == "deep32" else 32768              # samples of half the ring

        def case(splice=(None, None), edit=lambda v: v):
            tk = [ramp_take(text, k, c, sp) for k, c, sp in ((0, deep_clock(text, 0, 14), splice[0]), (1, deep_clock(text, 1, 14), splice[1]))]
            return bench.lists_case("deep", {name: (text, [tk[0], [edit(v) for v in tk[1]]], {})})[0]
        out.append(bench.good("DEEP", name, case()))
        # top address bit of the ring stuck: the older half reads the samples half a ring later
        mid = [trigger_index(r) for r in take_rows(text)]
        out.append(bench.only("DEEP", name + " older half from half a ring later", case([(m, half * 25) for m in mid])))
        out.append(bench.only("DEEP", name + " the same in take 0 alone", case([(mid[0], half * 25), None])))
        out.append(bench.only("DEEP", name + " the same in take 1 alone", case([None, (mid[1], half * 25)])))
        out.append(bench.only("DEEP", name + " one sample dropped in take 1", case(edit=lambda v: v[:900] + v[901:] + v[-1:])))
        out.append(bench.only("DEEP", name + " take 1 constant", case(edit=lambda v: [v[0]] * len(v))))
    return all(out)


def deep_phase_cases(bench):
    """DEEP trigger phase: the edges 0 and I-1 pass; one clock before, one clock after, one sample
    (+-I) off in either take, and the recorded deep64 offsets (-2048 = one ramp code, group b
    crossing; -2000) fail the DEEP row alone; a list with relative levels (W 34 0001) fails the DEEP
    row alone with "no rule", as the acq rows refuse it"""
    out = []
    for name in ("deep32", "deep64"):
        text = lst(name)

        def case(o0, o1):
            tk = [ramp_take(text, k, deep_clock(text, k, o), None) for k, o in ((0, o0), (1, o1))]
            return bench.lists_case("deep", {name: (text, tk, {})})[0]
        out += [bench.good("DEEP", name + " trigger sample 0 clocks after the event", case(0, 0)),
                bench.good("DEEP", name + " trigger sample 24 clocks after the event", case(24, 24))]
        for label, o0, o1 in (("one clock before", -1, 12), ("25 clocks after (one sample late)", 25, 12),
                              ("one sample early (-25)", 12, -13), ("one sample late in take 1", 12, 37),
                              ("-2048 and -2000 (as recorded in deep64)", -2048, -2000)):
            out.append(bench.only("DEEP", name + " trigger sample " + label, case(o0, o1)))
        rel = text.replace("W 34 0000", "W 34 0001")
        assert rel != text
        tk = [ramp_take(rel, k, deep_clock(text, k, 0), None) for k in (0, 1)]
        res, text_out = bench.lists_case("deep", {name: (rel, tk, {})})
        out.append(bench.only("DEEP", name + " relative levels (W 34 0001): no rule", res) and "trigger phase: no rule" in text_out)
    return all(out)
