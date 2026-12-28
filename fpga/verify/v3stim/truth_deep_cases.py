"""Self-test cases of the DEEP trigger phase of truth.py (TRUTH-DEEP-PHASE, split out of
truth_selftest.py): the sample of the window that is the trigger sample starts 0..I-1 clocks after
the event of the group a ramp (I = reload + 1), in both takes of deep32 (DUAL) and deep64 (packed
SINGLE). The takes are made by ramp_take at the phase that puts the event `off` clocks before that
sample; the event is the first ramp code whose front-end code reaches the high threshold (a rising
edge from the wrap), found here without trigger_phases."""
from signs import s8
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


def deep_phase_cases(lst, lists_case, good, only):
    """DEEP trigger phase: the edges 0 and I-1 pass; one clock before, one clock after, one sample
    (+-I) off in either take, and the recorded deep64 offsets (-2048 = one ramp code, group b
    crossing; -2000) fail the DEEP row alone; a list with relative levels (W 34 0001) fails the DEEP
    row alone with "no rule", as the acq rows refuse it"""
    out = []
    for name in ("deep32", "deep64"):
        text = lst(name)

        def case(o0, o1):
            tk = [ramp_take(text, k, deep_clock(text, k, o), None) for k, o in ((0, o0), (1, o1))]
            return lists_case("deep", {name: (text, tk, {})})[0]
        out += [good("DEEP", name + " trigger sample 0 clocks after the event", case(0, 0)),
                good("DEEP", name + " trigger sample 24 clocks after the event", case(24, 24))]
        for label, o0, o1 in (("one clock before", -1, 12), ("25 clocks after (one sample late)", 25, 12),
                              ("one sample early (-25)", 12, -13), ("one sample late in take 1", 12, 37),
                              ("-2048 and -2000 (as recorded in deep64)", -2048, -2000)):
            out.append(only("DEEP", name + " trigger sample " + label, case(o0, o1)))
        rel = text.replace("W 34 0000", "W 34 0001")
        assert rel != text
        tk = [ramp_take(rel, k, deep_clock(text, k, 0), None) for k in (0, 1)]
        res, text_out = lists_case("deep", {name: (rel, tk, {})})
        out.append(only("DEEP", name + " relative levels (W 34 0001): no rule", res) and "trigger phase: no rule" in text_out)
    return all(out)
