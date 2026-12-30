"""Self-test cases of truth_trig.py: TQPOS / TQHOLD, HIRES / LOWPASS."""
from signs import s8
from truth_bench import fmt_of, lst
from truth_rows import fe_code, samples_per_clock, take_rows, trigger_index
from truth_text import list_regs
from truth_trig import tq_window


def tq_rows_cases(bench):
    """TQPOS / TQHOLD of the trigger-type lists: lane value = the cosim ramp pad code ((clock >> sh)
    % 256) - 128 with the last wrap tq_window clocks before the trigger sample (docs/developer/33-trigger.md,
    "Types and holdoff"); SINGLE (trig_runt): one lane of a, b (b = -1 - a) per clock, 2 samples per
    clock, the window starting on sample a or b; SEG_TIME gaps = k ramp periods > the holdoff H
    (0x3B / 0x3C), at most H + one period (tests.rs tq holdoff model)"""
    def headers(text):
        sh, binv = 11, 0
        for ln in text.splitlines():
            p = ln.split()
            if p[:3] == ["#", "ramp", "sh"]:
                sh = int(p[3])
            elif p[:3] == ["#", "ramp", "binv"]:
                binv = int(p[3])
        return sh, binv

    def case(name, shift=0, first=0, good_cnt=4, judge_time=None, gaps=None, offs=None):
        """judge_time = the time row (0x39) of the list the pickle is judged with (the lanes keep
        the recorded 250); gaps = the three SEG_TIME gaps in clocks (segments 0 -> 1 -> 2 -> 3);
        offs = per take (run, then the hold takes of segments 3 0 1 2) the trigger's samples after
        the wrap; the timeout lists put it T + 1 after the wrap (docs/developer/33-trigger.md, "Types and
        holdoff", Timeout: T + 1 beats after the restart beat; tq_window gives T)"""
        text = lst(name)
        w = list_regs(text)
        sh, binv = headers(text)
        win = tq_window(w, sh, bool(binv))
        assert not isinstance(win, str), (name, win)
        spc = samples_per_clock(w)
        t = trigger_index(take_rows(text)[0])
        base = int(win[0] * spc) + (1 if name == "trig_timeout" else 0)
        w0s = [t - (base if offs is None else offs[i]) + shift for i in range(5)]
        n = {"DUAL": 4000, "SINGLE": 2 * 2000}[fmt_of(take_rows(text)[0])]
        lbt = []
        for w0 in w0s:
            if binv:
                w0 += (w0 - first) % 2                   # the wrap sample is a group a sample
                lane = [(((i - w0) // 2 >> sh) % 256 - 128) if (i - w0) % 2 == 0
                        else -1 - (((i - w0) // 2 >> sh) % 256 - 128) for i in range(n)]
                lbt.append([lane])
            else:
                lane = [(((i - w0) >> sh) % 256) - 128 for i in range(n)]
                lbt.append([lane, lane])
        hold = w.get(0x3B, 0) | w.get(0x3C, 0) << 16
        period = 256 << sh
        gl = gaps or [(hold // period + 1) * period] * 3
        tsd = {0: 0, 1: gl[0], 2: gl[0] + gl[1], 3: gl[0] + gl[1] + gl[2]}
        reads = [dict(reg=0x1C, value=good_cnt, after_write_ns=100, after_takes=1)]
        for i, sel in enumerate([3, 0, 1, 2]):
            ts = tsd[sel]
            reads += [dict(reg=r, value=v, after_write_ns=100, after_takes=1 + i)
                      for r, v in ((0x54, ts & 0xFFFF), (0x55, ts >> 16 & 0xFFFF), (0x56, ts >> 32))]
        jt = text if judge_time is None else text.replace("W 39 00fa", "W 39 %04x" % judge_time)
        assert jt != text or judge_time is None
        kw = dict(stim=dict(sh=sh, binv=binv), reads=reads)
        return bench.lists_case("tq", {name: (jt, lbt, kw)})[0]
    out = []
    for nm in ("trig_pulse", "trig_slope", "trig_timeout", "trig_window", "trig_runt"):
        r = case(nm)
        out.append(bench.good("TQPOS", nm + " at the rule's clock", r) and bench.good("TQHOLD", nm + " gaps in H .. H + period", r))
    out.append(bench.damaged("TQPOS", "trig_pulse trigger 8 samples later after the wrap", case("trig_pulse", shift=-8)))
    out.append(bench.damaged("TQPOS", "trig_pulse at the ADC-code position (no front-end gain)", case("trig_pulse", shift=8)))
    out.append(bench.good("TQPOS", "trig_runt SINGLE, window starts on b", case("trig_runt", first=1)))
    out.append(bench.damaged("TQPOS", "trig_runt SINGLE, window starts on a, 8 samples off", case("trig_runt", shift=-8)))
    out.append(bench.damaged("TQPOS", "trig_runt SINGLE, window starts on b, 8 samples off", case("trig_runt", shift=8, first=1)))
    out.append(bench.damaged("TQHOLD", "trig_pulse 3-period gaps (holdoff not acting)", case("trig_pulse", gaps=[3 * 2048] * 3)))
    out.append(bench.damaged("TQHOLD", "trig_pulse 8-period gaps", case("trig_pulse", gaps=[8 * 2048] * 3)))
    out.append(bench.damaged("TQHOLD", "trig_pulse SEG_COUNT 3", case("trig_pulse", good_cnt=3)))
    # the timeout is exact. Recorded trig_timeout.pkl: positions 251 / 677 / 251 / 677 / 251 (run,
    # then segments 3 0 1 2), SEG_TIME gaps 25002 = H + 2, 26198, 25002 (H = 25000, period 2048,
    # stay ends at 679); rule docs/developer/33-trigger.md:31 and :68-71
    rec_offs = [251, 677, 251, 677, 251]
    rec_gaps = [25002, 26198, 25002]
    r = case("trig_timeout", offs=rec_offs, gaps=rec_gaps)
    out.append(bench.good("TQPOS", "trig_timeout as recorded: T + 1, then H + 2 after the previous trigger", r)
               and bench.good("TQHOLD", "trig_timeout as recorded: gaps H + 2 and above", r))
    out.append(bench.only("TQPOS", "trig_timeout judged with time row 62 (recorded 250)",
                    case("trig_timeout", judge_time=62)))
    out.append(bench.only("TQPOS", "trig_timeout held take 1 sample after H + 2",
                    case("trig_timeout", offs=[251, 678, 251, 677, 251], gaps=rec_gaps)))
    out.append(bench.only("TQHOLD", "trig_timeout gap H + 1 (one clock under the rule)",
                    case("trig_timeout", gaps=[25001, 26198, 25002])))
    return all(out)


def acq_rows_cases(bench):
    """HIRES / LOWPASS: a clock-by-clock front end (docs/developer/32-frontend.md, "Inside" written as a
    stream, not acq_model): pad code = clock mod 256 - 128 through fe_code, two running boxcars, the
    mean of the last 2^k clocks at each element end; the trigger = the first clock after `warm` at
    which the raw stream crosses the level in the slope direction; the record is cut around that
    element"""
    def case(name, k_hires=None, k_lp=None, stages=2, late=0, start=77, lane_b_late=0):
        text = lst(name)
        w = list_regs(text)
        r = take_rows(text)[0]
        size = 1 << (r[0x23] >> 5 & 7 if k_lp is None else k_lp)
        mean = 1 << (r[0x23] >> 1 & 15 if k_hires is None else k_hires)
        clocks, near = r[0x20] + 1, trigger_index(r)
        hi, lo, falling = s8(w[0x35]), s8(w[0x36]), w[0x32]
        lanes_, trig = [], None
        warm = 520 * clocks
        for g in "ab":
            x = [fe_code(w, g, (start + c) % 256 - 128) for c in range(warm + 600 * clocks + 1200)]
            if size > 1:
                shift = size.bit_length() - 1
                x = [(4 * sum(x[max(0, c - size + 1):c + 1]) + 2 * size) >> shift for c in range(len(x))]
                if stages == 2:
                    x = [sum(x[max(0, c - size + 1):c + 1]) >> (shift + 2) for c in range(len(x))]
                else:
                    x = [v >> 2 for v in x]
            if trig is None:
                trig = next(c for c in range(warm, len(x)) if (x[c - 1] > lo >= x[c] if falling else x[c - 1] < hi <= x[c]))
            first = trig // clocks - near + late + (lane_b_late if g == "b" else 0)
            ends = [(first + i) * clocks + clocks - 1 for i in range(1000)]
            lanes_.append([(sum(x[e - mean + 1:e + 1]) + mean // 2) // mean for e in ends])
        return bench.lists_case("acq", {name: (text, [lanes_], dict(stim=dict(sh=0, bofs=0)))})[0]
    out = [bench.good("HIRES", "mean of the last 16 clocks", case("acq_hires")),
           bench.good("HIRES", "another ramp phase", case("acq_hires", start=200)),
           bench.damaged("HIRES", "plain samples (k ignored)", case("acq_hires", k_hires=0)),
           bench.damaged("HIRES", "mean of 8 clocks", case("acq_hires", k_hires=3)),
           bench.damaged("HIRES", "window one element late", case("acq_hires", late=1)),
           bench.damaged("HIRES", "lane b one element late", case("acq_hires", lane_b_late=1)),
           bench.good("LOWPASS", "two boxcars of 16", case("acq_lowpass")),
           bench.damaged("LOWPASS", "filter off", case("acq_lowpass", k_lp=0)),
           bench.damaged("LOWPASS", "one boxcar", case("acq_lowpass", stages=1)),
           bench.damaged("LOWPASS", "k 3", case("acq_lowpass", k_lp=3)),
           bench.damaged("LOWPASS", "window one sample late", case("acq_lowpass", late=1))]
    return all(out)
