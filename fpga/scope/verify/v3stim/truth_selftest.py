"""Self-test of truth.py. Every row of truth.py gets one good input that passes and one damaged
input that the row must fail. The inputs are the checked-in lists v3/<name>.lst with made-up takes
(truth_bench.py), the lanes are synthetic ramps. No simulation: it shows that the judge can fail,
not that the chip is right. The generic rows are here; the case files: fpga/common/verify/README.md "Rows
of truth.py". Prints 'CASE <row> ok|WRONG <input>' per case, last 'SELFTEST PASS|FAIL <n> cases, <n>
wrong [(row, input) ...]'. Exit 0 = PASS, 1 = FAIL, 2 = wrong arguments. Writes only temp files.
Usage: python3 -I fpga/scope/verify/v3stim/truth_selftest.py   (or truth.py --selftest)"""
import argparse
import os
import sys
import tempfile

# -I drops the script dir from sys.path
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
# truth first: it sets the path of signs
from truth import merge_judge                                    # noqa: E402
from truth_bench import Bench, lst, ramp                         # noqa: E402
from truth_centre_cases import centre_rows_cases, lane_rows_cases, seg_rows_cases    # noqa: E402
from truth_deep_cases import deep_cases, deep_phase_cases, roll_rows                 # noqa: E402
from truth_gen_cases import gen_rows_cases, noise_rows_cases     # noqa: E402
from truth_guard_cases import (empty_dir_case, hand_code_cases,  # noqa: E402
                               none_take_cases, regmap_cases, take_cases, top_sha_cases)
from truth_ser_cases import bus_rows_cases, ser_rows_cases       # noqa: E402
from truth_status_cases import none_rows_cases                   # noqa: E402
from truth_trig_cases import acq_rows_cases, tq_rows_cases       # noqa: E402
from truth_ui_cases import span_ui_rows_cases, xy_rows_cases     # noqa: E402


def rec(n, per, hold3=False):
    # hold3: the gain < 1 holds one output code over 3 ramp codes (codes 40..42 read as 40), as seen
    # in record_single
    return [((c - (c in (41, 42)) - (c == 42) if hold3 else c) % 256) - 128 for c in (int(k / per) for k in range(n))]


def generic_rows(bench):
    """WORDS / EXTENT / MONO / ORDER / TRIG / SCALE / RATE / APPLY of the boot, peak, deep, record,
    k2_noarm lists"""
    texts = {n: lst(n) for n in ("boot", "peak", "deep", "record")}

    def base(**over):
        lanes = dict(boot=[[ramp(0.6, 600, 10)] * 2] * 2, peak=[[ramp(0.6, 600, 10)] * 2] * 2,
                     deep=[[ramp(0.6, 600, 10)] * 2] * 2, record=[[rec(1000, 2048 / 250)] * 2] * 2)
        lanes.update(over)
        return bench.lists_case("gen", {n: (texts[n], lanes[n], {}) for n in texts})[0]

    def one(name, lanes_by_take, **kw):
        return bench.lists_case("one", {name: (lst(name), lanes_by_take, kw)})[0]

    ok = bench.good("MONO", "ideal ramps", base())
    out = [ok and bench.good("TRIG", "ideal ramps", base()) and bench.good("ORDER", "ideal ramps", base())
           and bench.good("SCALE", "ideal ramps", base()) and bench.good("RATE", "ideal ramps", base())]
    out.append(bench.damaged("SCALE", "peak 2x step", base(peak=[[ramp(1.2, 600, 10)] * 2] * 2)))
    out.append(bench.good("SCALE", "peak pair over a wrap", base(peak=[[ramp(0.6, 600, 10, straddle=True)] * 2] * 2)))
    bad = ramp(0.6, 600, 10)
    bad[300] = bad[300] - 5
    out.append(bench.damaged("MONO", "falling step", base(deep=[[bad] * 2] * 2)))
    out.append(bench.good("MONO", "zip ramp of 4.9 codes a sample", one("zip", [[ramp(4.9, 600, 10)] * 2] * 2)))
    out.append(bench.damaged("MONO", "zip lane flat", one("zip", [[[7] * 600, ramp(4.9, 600, 10)]] * 2)))
    swp = ramp(0.6, 600, 10)
    a, b = swp[100], swp[101]
    swp[100], swp[101] = b - 1, a                   # min-first pair
    out.append(bench.damaged("ORDER", "min-first pair", base(peak=[[swp] * 2] * 2)))
    out.append(bench.damaged("TRIG", "take 1 phase +80", base(boot=[[ramp(0.6, 600, 10)] * 2, [ramp(0.6, 600, 90)] * 2])))
    # zip-like step for SCALE
    z = dict(peak=[[ramp(23, 600, 10)] * 2] * 2, deep=[[ramp(23, 600, 10)] * 2] * 2)
    out.append(bench.good("TRIG", "phase 4 codes", base(boot=[[ramp(23, 600, 10)] * 2, [ramp(23, 600, 6)] * 2], **z)))
    out.append(bench.damaged("TRIG", "phase 60 codes", base(boot=[[ramp(23, 600, 10)] * 2, [ramp(23, 600, 70)] * 2], **z)))
    out.append(bench.good("RATE", "3-code run", base(record=[[rec(500, 2048 / 250, hold3=True)] * 2] * 2)))
    out.append(bench.damaged("RATE", "5 % slow", base(record=[[rec(500, 1.05 * 2048 / 250, hold3=True)] * 2] * 2)))
    # WORDS: a lane one sample short; a read of an empty FIFO. EXTENT: post + 1, pre - 1 (start 1),
    # triggered 0
    ln = [[ramp(0.6, 600, 10)] * 2, [[x for x in ramp(0.6, 600, 10)]] * 2]
    out.append(bench.good("WORDS", "2 takes", base()))
    out.append(bench.good("EXTENT", "pre + trigger + post", base()))
    short = [[ramp(0.6, 600, 10), ramp(0.6, 600, 10)[:-1]]] + ln[1:]
    out.append(bench.damaged("WORDS", "lane 1 one sample short", one("boot", short)))
    out.append(bench.damaged("WORDS", "underrun", one("boot", ln, over=lambda i, r: dict(underrun=True) if i == 1 else {})))
    out.append(bench.damaged("EXTENT", "post + 1", one("boot", ln, over=lambda i, r: dict(take_len=r[0x16] + r[0x18] + 2))))
    out.append(bench.damaged("EXTENT", "pre - 1", one("boot", ln, over=lambda i, r: dict(take_start=1, take_len=r[0x16] + r[0x18]))))
    out.append(bench.damaged("EXTENT", "triggered 0", one("boot", ln, over=lambda i, r: dict(triggered=0))))
    # APPLY: k2_noarm = reload 249 take, reload 249 take (APPLY write without ARM), then the ARM:
    # reload 499
    old, new = [rec(1000, 2048 / 250)] * 2, [rec(1000, 2048 / 500)] * 2
    out.append(bench.good("APPLY", "old, old, new", one("k2_noarm", [old, old, new])))
    out.append(bench.damaged("APPLY", "applied without ARM", one("k2_noarm", [old, new, new])))
    out.append(bench.damaged("APPLY", "ARM did not apply", one("k2_noarm", [old, old, old])))
    return all(out + take_cases(bench))


def merge_rows(bench):
    """MERGE: merged CH1 stream a = ramp, b = ramp + 64 (cosim bofs), 2 samples per element, gain
    0.94 (record_single pickles: codes -119..118); phase 1 = the window starts on pair sample b; one
    lane per take (SINGLE)"""
    def case(phases, off=False, two_lanes=False, lost_b=False):
        takes = []
        for ph in phases:
            x = [int(0.94 * ((((s + ph) >> 1) + (64 if (s + ph) & 1 and not lost_b else 0)) % 256)) - 120 for s in range(4000)]
            if off:      # one element's pair broken (b - a 10 codes off)
                x[201] += 10
            takes.append(dict(lanes=[x, x] if two_lanes else [x], fmt="SINGLE"))
        return merge_judge(dict(stim=dict(sh=3, bofs=64), takes=takes, list=lst("record_single")))
    ok = case([0, 1])[0] and case([1, 0])[0] and case([0, 1])[1].count("phase 1") == 1
    bench.table.append(("MERGE", "good phases 0 / 1 and 1 / 0", ok))
    bad = not case([1, 1], off=True)[0]
    bench.table.append(("MERGE", "damaged element pair 10 codes off", bad))
    bad2 = not case([0, 1], two_lanes=True)[0]
    bench.table.append(("MERGE", "damaged two lanes", bad2))
    bad3 = not case([0, 1], lost_b=True)[0]
    bench.table.append(("MERGE", "damaged group b lost (every element = a: b - a median 0)", bad3))
    return ok and bad and bad2 and bad3


CASES = (
    generic_rows, merge_rows, roll_rows, centre_rows_cases, deep_cases, deep_phase_cases, seg_rows_cases, lane_rows_cases,
    tq_rows_cases, none_rows_cases, gen_rows_cases, span_ui_rows_cases, ser_rows_cases, acq_rows_cases, noise_rows_cases,
    bus_rows_cases, xy_rows_cases, regmap_cases, top_sha_cases, none_take_cases, empty_dir_case, hand_code_cases)


def selftest(tmp):
    bench = Bench(tmp)
    ok = all([cases(bench) for cases in CASES])
    for r, label, o in bench.table:
        print("CASE %-9s %-5s %s" % (r, "ok" if o else "WRONG", label))
    bad = [(r, label) for r, label, o in bench.table if not o]
    print("SELFTEST %s %d cases, %d wrong %s" % ("PASS" if ok and not bad else "FAIL", len(bench.table), len(bad), bad))
    return ok and not bad


def main(argv):
    """the exit code of the command line argv; argparse exits 2 on any argument"""
    argparse.ArgumentParser(prog="truth_selftest.py", allow_abbrev=False).parse_args(argv)
    with tempfile.TemporaryDirectory() as tmp:
        return 0 if selftest(tmp) else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
