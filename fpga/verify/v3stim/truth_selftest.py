"""Self-test of truth.py (local, light; split out of truth.py). Every row of truth.py gets one good input that passes
(no FAIL row at all) and one damaged input that the row catches (that row FAIL). The inputs are the checked-in lists
v3/<name>.lst (what the replay ran) with made-up takes: the take maker derives take_start / take_ref / take_len / fmt /
zip_m1 / triggered from the list's own rows by the contract of docs/47 section 7 (take_rows of truth.py: pre + trigger +
post in the ring of the format), the lanes are synthetic cosim ramps. Cases: WORDS (lane one short, underrun), EXTENT
(post + 1, pre - 1, triggered 0), MONO, ORDER, TRIG, SCALE, RATE, APPLY, MERGE, ROLL, TRIGPOS / CENTRE, DEEP, SEG*, LANE / LANESEQ,
TQPOS / TQHOLD, the row_* lists (TAKESHORT ...), GEN*, SPAN, UIFRAME / UISHOT, SERHIT / SERMISS,
HIRES / LOWPASS, GENNOISE, SERBUS, XYDOTS, REGMAP. Last line:
SELFTEST PASS|FAIL [(row, input, ok) ...]; the table of every case above it.
Usage: python3 -I fpga/verify/v3stim/truth_selftest.py   (or truth.py --selftest)"""
import contextlib
import io
import os
import pickle
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)                                         # -I drops the script dir from sys.path
import truth                                                     # noqa: E402
from truth import *                                              # noqa: E402,F401,F403  (the row helpers judged here)
from truth_ramp import ramp_take                                 # noqa: E402
from truth_deep_cases import deep_clock, deep_phase_cases        # noqa: E402
from truth_guard_cases import empty_dir_case, literal_cases, none_take_cases   # noqa: E402

TMP = [None]
TABLE = []          # (row, input, ok): the good input passes every row, the damaged one fails its row


def lst(name):
    """the checked-in list v3/<name>.lst (written by mcu/fpgamap/src/tests.rs v3stim_scenarios)"""
    with open(os.path.join(HERE, "v3", name + ".lst")) as fh:
        return fh.read()


def fmt_of(r):
    return "PEAK" if r[0x23] & 1 else "SINGLE" if r[0x22] & 1 else "DUAL"


def make_take(r, lanes, **over):
    """one take as replay.py keeps it, made with the rows r (take_rows) the way docs/47 section 7 says: the record holds
    pre elements, the trigger element and post elements (the whole ring when they do not fit), start 0, take_ref = the
    element after the newest one's position of the trigger element; lanes = signed samples (SINGLE: one lane of 2 n)"""
    fmt = fmt_of(r)
    ring = ring_elements(r[0x1B], fmt)
    pre, post = r[0x16], r[0x18]
    before = pre if pre + post + 1 <= ring else ring - 1 - post
    t = dict(n=len(lanes[0]) // (2 if fmt == "SINGLE" else 1), fmt=fmt, take_start=0, take_ref=before % ring,
             take_len=min(ring, before + 1 + post), triggered=1, underrun=False, zip_m1=r[0x51], t_ready_ns=5e4,
             lanes=lanes)
    t.update(over)
    return t


def make_takes(text, lanes_by_take, over=None):
    """the takes of the list `text` (one per T / P), lanes from lanes_by_take (the last entry repeats); over = dict or
    function(take index, rows) -> dict of fields overridden"""
    out = []
    for i, r in enumerate(take_rows(text)):
        o = over(i, r) if callable(over) else (over or {})
        out.append(make_take(r, lanes_by_take[min(i, len(lanes_by_take) - 1)], **o))
    return out


def write_pkl(dd, name, text, takes, stim=None, **extra):
    d = dict(list=text, stim=stim if stim is not None else dict(sh=11), takes=takes, reads=[], samples=[], pops=[], lcd=[])
    d.update(extra)
    with open(os.path.join(dd, name + ".pkl"), "wb") as fh:
        pickle.dump(d, fh)


def run_dir(dd):
    """judge(dd) with its output caught: [(row, list name, ok)] of the ROW lines"""
    ROWS.clear()
    buf = io.StringIO()
    with contextlib.redirect_stdout(buf):
        judge(dd)
    res = []
    for ln in buf.getvalue().splitlines():
        p = ln.split()
        if p[:1] == ["ROW"]:
            res.append((p[1], p[2], p[3] == "PASS"))
        elif p[:1] in (["UIFRAME"], ["UISHOT"]):       # ui_rows prints these without the ROW prefix
            res.append((p[0], p[1], "PASS" in p[2:4]))
    return res, buf.getvalue()


def new_dir(tag):
    return tempfile.mkdtemp(prefix=tag + "_", dir=TMP[0])


def lists_case(tag, specs):
    """specs = {list name: (list text, lanes_by_take, kwargs of make_takes / write_pkl: over=, stim=, extra=)}"""
    dd = new_dir(tag)
    for name, (text, lbt, kw) in specs.items():
        kw = dict(kw)
        over = kw.pop("over", None)
        write_pkl(dd, name, text, make_takes(text, lbt, over), **kw)
    return run_dir(dd)


def good(row_name, label, res, rows=None):
    """good input: the row is present, and no row at all failed"""
    ok = any(r == row_name for r, _, _ in res) and all(o for _, _, o in res)
    TABLE.append((row_name, "good " + label, ok))
    return ok


def only(row_name, label, res):
    """damaged input that fails its own row alone: row_name has a FAIL and no other row failed"""
    ok = (any(r == row_name and not o for r, _, o in res)
          and all(o for r, _, o in res if r != row_name))
    TABLE.append((row_name, "damaged " + label, ok))
    return ok


def damaged(row_name, label, res):
    """damaged input: the row row_name has a FAIL"""
    ok = any(r == row_name and not o for r, _, o in res)
    TABLE.append((row_name, "damaged " + label, ok))
    return ok


def only(row_name, label, res):
    """damaged input that no other row reports: row_name has a FAIL and every other row passes"""
    ok = {r for r, _, o in res if not o} == {row_name}
    TABLE.append((row_name, "damaged (this row only) " + label, ok))
    return ok


def ramp(step, n, ph, peak=False, gain=1.0, straddle=False):
    out = []
    for k in range(n // 2):
        a = int(gain * ((ph + (2 * k + 1) * step) % 256)) - 128
        b = int(gain * ((ph + 2 * k * step) % 256)) - 128
        out += [a, b]
    if straddle:    # PEAK pairs over a wrap = (top, bottom); the merged a/b lanes are offset, so the wrap pair
        # and the next one straddle (e.g. peak words 119, -120, 119, -120)
        for k in [k for k in range(0, len(out) - 2, 2) if out[k + 2] < out[k]]:
            out[k:k + 4] = [int(gain * 255) - 128, -128] * 2
    return out


def rec(n, per, hold3=False):
    # hold3: the gain < 1 holds one output code over 3 ramp codes (codes 40..42 read as 40), as seen in record_single
    return [((c - (c in (41, 42)) - (c == 42) if hold3 else c) % 256) - 128 for c in (int(k / per) for k in range(n))]


def generic_rows():
    """WORDS / EXTENT / MONO / ORDER / TRIG / SCALE / RATE / APPLY of the boot, peak, deep, record, k2_noarm lists"""
    texts = {n: lst(n) for n in ("boot", "peak", "deep", "record")}

    def base(**over):
        lanes = dict(boot=[[ramp(0.6, 600, 10)] * 2] * 2, peak=[[ramp(0.6, 600, 10)] * 2] * 2,
                     deep=[[ramp(0.6, 600, 10)] * 2] * 2, record=[[rec(1000, 2048 / 250)] * 2] * 2)
        lanes.update(over)
        return lists_case("gen", {n: (texts[n], lanes[n], {}) for n in texts})[0]

    def one(name, lanes_by_take, **kw):
        return lists_case("one", {name: (lst(name), lanes_by_take, kw)})[0]

    ok = good("MONO", "ideal ramps", base())
    out = [ok and good("TRIG", "ideal ramps", base()) and good("ORDER", "ideal ramps", base())
           and good("SCALE", "ideal ramps", base()) and good("RATE", "ideal ramps", base())]
    out.append(damaged("SCALE", "peak 2x step", base(peak=[[ramp(1.2, 600, 10)] * 2] * 2)))
    out.append(good("SCALE", "peak pair over a wrap", base(peak=[[ramp(0.6, 600, 10, straddle=True)] * 2] * 2)))
    bad = ramp(0.6, 600, 10)
    bad[300] = bad[300] - 5
    out.append(damaged("MONO", "falling step", base(deep=[[bad] * 2] * 2)))
    out.append(good("MONO", "zip ramp of 4.9 codes a sample", one("zip", [[ramp(4.9, 600, 10)] * 2] * 2)))
    out.append(damaged("MONO", "zip lane flat", one("zip", [[[7] * 600, ramp(4.9, 600, 10)]] * 2)))
    swp = ramp(0.6, 600, 10)
    a, b = swp[100], swp[101]
    swp[100], swp[101] = b - 1, a                   # min-first pair
    out.append(damaged("ORDER", "min-first pair", base(peak=[[swp] * 2] * 2)))
    out.append(damaged("TRIG", "take 1 phase +80", base(boot=[[ramp(0.6, 600, 10)] * 2, [ramp(0.6, 600, 90)] * 2])))
    z = dict(peak=[[ramp(23, 600, 10)] * 2] * 2, deep=[[ramp(23, 600, 10)] * 2] * 2)   # zip-like step for SCALE
    out.append(good("TRIG", "phase 4 codes", base(boot=[[ramp(23, 600, 10)] * 2, [ramp(23, 600, 6)] * 2], **z)))
    out.append(damaged("TRIG", "phase 60 codes", base(boot=[[ramp(23, 600, 10)] * 2, [ramp(23, 600, 70)] * 2], **z)))
    out.append(good("RATE", "3-code run", base(record=[[rec(500, 2048 / 250, hold3=True)] * 2] * 2)))
    out.append(damaged("RATE", "5 % slow", base(record=[[rec(500, 1.05 * 2048 / 250, hold3=True)] * 2] * 2)))
    # WORDS: a lane one sample short; a read of an empty FIFO. EXTENT: post + 1, pre - 1 (start 1), triggered 0
    ln = [[ramp(0.6, 600, 10)] * 2, [[x for x in ramp(0.6, 600, 10)]] * 2]
    out.append(good("WORDS", "2 takes", base()))
    out.append(good("EXTENT", "pre + trigger + post", base()))
    short = [[ramp(0.6, 600, 10), ramp(0.6, 600, 10)[:-1]]] + ln[1:]
    out.append(damaged("WORDS", "lane 1 one sample short", one("boot", short)))
    out.append(damaged("WORDS", "underrun", one("boot", ln, over=lambda i, r: dict(underrun=True) if i == 1 else {})))
    out.append(damaged("EXTENT", "post + 1", one("boot", ln, over=lambda i, r: dict(take_len=r[0x16] + r[0x18] + 2))))
    out.append(damaged("EXTENT", "pre - 1", one("boot", ln, over=lambda i, r: dict(take_start=1, take_len=r[0x16] + r[0x18]))))
    out.append(damaged("EXTENT", "triggered 0", one("boot", ln, over=lambda i, r: dict(triggered=0))))
    # APPLY: k2_noarm = reload 249 take, reload 249 take (APPLY write without ARM), then the ARM: reload 499
    old, new = [rec(1000, 2048 / 250)] * 2, [rec(1000, 2048 / 500)] * 2
    out.append(good("APPLY", "old, old, new", one("k2_noarm", [old, old, new])))
    out.append(damaged("APPLY", "applied without ARM", one("k2_noarm", [old, new, new])))
    out.append(damaged("APPLY", "ARM did not apply", one("k2_noarm", [old, old, old])))
    return all(out)


def wrapped(n, at):
    """rising lane with one wrap: index `at` = the first sample after the drop (None: no wrap)"""
    return [(100 + k // 50 if at is None or k < at else -120 + (k - at) // 50) for k in range(n)]


def merge_rows():
    """MERGE: merged CH1 stream a = ramp, b = ramp + 64 (cosim bofs), 2 samples per element, gain 0.94 (record_single
    pickles: codes -119..118); phase 1 = the window starts on pair sample b; one lane per take (SINGLE)"""
    def case(phases, off=False, two_lanes=False, lost_b=False):
        takes = []
        for ph in phases:
            x = [int(0.94 * ((((s + ph) >> 1) + (64 if (s + ph) & 1 and not lost_b else 0)) % 256)) - 120 for s in range(4000)]
            if off:      # one element's pair broken (b - a 10 codes off)
                x[201] += 10
            takes.append(dict(lanes=[x, x] if two_lanes else [x], fmt="SINGLE"))
        return merge_judge(dict(stim=dict(sh=3, bofs=64), takes=takes, list=lst("record_single")))
    ok = case([0, 1])[0] and case([1, 0])[0] and case([0, 1])[1].count("phase 1") == 1
    TABLE.append(("MERGE", "good phases 0 / 1 and 1 / 0", ok))
    bad = not case([1, 1], off=True)[0]
    TABLE.append(("MERGE", "damaged element pair 10 codes off", bad))
    bad2 = not case([0, 1], two_lanes=True)[0]
    TABLE.append(("MERGE", "damaged two lanes", bad2))
    bad3 = not case([0, 1], lost_b=True)[0]
    TABLE.append(("MERGE", "damaged group b lost (every element = a: b - a median 0)", bad3))
    return ok and bad and bad2 and bad3


def roll_rows():
    """ROLL (roll.lst: 7 takes of the live record, triggered 0, take_ref = the position after the newest element)"""
    text = lst("roll")
    rd = [ramp_take(text, 0, c) for c in (0, 100000, 200000, 200000, 300000, 400000, 500000)]
    lens = [1, 51, 52, 52, 1, 51, 67]

    def case(lens, status=0x11, ref_off=None, data=rd):
        over = lambda i, r: dict(triggered=0, take_start=0, take_len=lens[i],
                                 take_ref=lens[i] + (1 if ref_off == i else 0))
        rds = [dict(reg=0x0E, value=status, after_write_ns=100, after_takes=2)]
        return lists_case("roll", {"roll": (text, data, dict(over=over, reads=rds))})[0]
    out = [good("ROLL", "growing, held, stop, resume", case(lens))]
    out.append(damaged("ROLL", "take_ref one off (start + len != ref)", case(lens, ref_off=3)))
    out.append(damaged("ROLL", "held take still growing", case([1, 51, 52, 60, 1, 51, 67])))
    out.append(damaged("ROLL", "not STOPPED after stop", case(lens, status=0x10)))
    out.append(damaged("ROLL", "SCAN 0 restarted the record", case([1, 51, 52, 52, 1, 60, 50])))
    # nothing but 0 read; one wrong pair in the record; stale ring outside it
    out.append(only("ROLL", "every sample of every take 0", case(lens, data=[[[0] * 600] * 2] * 7)))
    out.append(only("ROLL", "newest pair of take 6 one code off", case(lens, data=rd[:6] + [[v[:-1] + [v[-1] + 1] for v in rd[6]]])))
    out.append(good("ROLL", "stale ring before the record", case(lens, data=[[[7] * 588 + v[588:] for v in ln] for ln in rd])))
    out.append(only("ROLL", "take 5 with 4 whole pairs", case([1, 51, 52, 52, 1, 49, 67])))
    return all(out)


def centre_rows_cases():
    """TRIGPOS / CENTRE of the centre_* lists: the wrap sits at the trigger element of take 1 (window sample = trigger
    index from row 0x50), take 0 shows it in column 150 of 300"""
    def pk(late=0):
        # take 0 = 300 (max, min) pairs (ratio 10) of a rising ramp with the wrap at pair 150;
        # take 1 = the ramp's own PEAK elements, its wrap 100 clocks into the element at window
        # sample 500 + late
        code = lambda k: 100 + k // 50 if k < 1500 else -120 + (k - 1500) // 50
        z = [x for p in range(300) for x in (code(10 * p + 9), code(10 * p))]
        return [[z] * 2, ramp_take(lst("centre_peak_zip"), 1, (1 << 19) - 100 - (500 + late) // 2 * 500)]

    def case(name, lbt, extra=()):
        specs = {name: (lst(name), lbt, {})}
        for e in extra:
            specs[e] = (lst(e), [[wrapped(300 if e == "x" else 600, 150)] * 2, [wrapped(1000, 500)] * 2], {})
        return lists_case("centre", specs)[0]
    out = [good("CENTRE", "dual pass, wrap at 150 / 500", case("centre_dual_pass", [[wrapped(300, 150)] * 2, [wrapped(1000, 500)] * 2]))]
    out.append(good("TRIGPOS", "dual pass, wrap at the trigger", case("centre_dual_pass", [[wrapped(300, 150)] * 2, [wrapped(1000, 500)] * 2])))
    out.append(damaged("CENTRE", "dual pass, wrap 3 columns off", case("centre_dual_pass", [[wrapped(300, 153)] * 2, [wrapped(1000, 500)] * 2])))
    out.append(damaged("TRIGPOS", "dual pass, trigger 5 samples late", case("centre_dual_pass", [[wrapped(300, 150)] * 2, [wrapped(1000, 505)] * 2])))
    out.append(damaged("CENTRE", "dual pass, no wrap in take 0", case("centre_dual_pass", [[wrapped(300, None)] * 2, [wrapped(1000, 500)] * 2])))
    out.append(damaged("TRIGPOS", "dual pass, no wrap in take 1", case("centre_dual_pass", [[wrapped(300, 150)] * 2, [wrapped(1000, None)] * 2])))
    # TRIGPOS tolerance 0: the recorded centre_* lists all read +0
    late1 = [[wrapped(300, 150)] * 2, [wrapped(1000, 501)] * 2]
    out.append(only("TRIGPOS", "dual pass, trigger 1 sample late", case("centre_dual_pass", late1)))
    out.append(only("TRIGPOS", "peak zip, trigger 2 samples late", case("centre_peak_zip", pk(2))))
    k64 = [[[x for x in wrapped(300, 150) for _ in (0, 1)]], [wrapped(1000, 501)]]
    out.append(only("TRIGPOS", "k64 zip (single), trigger 1 late", case("centre_k64_zip", k64)))
    out.append(good("CENTRE", "peak zip, pair 150 / sample 500", case("centre_peak_zip", pk())))
    out.append(good("TRIGPOS", "peak zip, wrap pair at 500", case("centre_peak_zip", pk())))
    out.append(damaged("TRIGPOS", "peak zip, trigger 4 samples late", case("centre_peak_zip", pk(4))))
    # no peak detection: one sample of the interval stored twice; then the order turned round
    z, r = pk()
    out.append(good("ORDER", "peak zip, take 1 = (min, max) of every interval", case("centre_peak_zip", pk())))
    out.append(only("ORDER", "peak zip, both samples of every pair equal", case("centre_peak_zip", [
        z, [[x for a in v[0::2] for x in (a, a)] for v in r]])))
    out.append(damaged("ORDER", "peak zip, take 1 max first", case("centre_peak_zip", [
        z, [[x for a, b in zip(v[0::2], v[1::2]) for x in (b, a)] for v in r]])))
    # hpos: trigger near the window's edges, take 1 starts 993 samples before the trigger / at it
    zref = [[wrapped(600, 300)] * 2, [wrapped(1000, 500)] * 2]
    rise = [(-120 + k // 50) for k in range(1000)]
    mn = lambda w: case("centre_hpos_min", [[wrapped(600, None)] * 2, [wrapped(1000, w)] * 2])
    out.append(good("TRIGPOS", "hpos min, wrap at 993", lists_case("centre", {
        "centre_hpos_min": (lst("centre_hpos_min"), [[wrapped(600, None)] * 2, [wrapped(1000, 993)] * 2], {})})[0]))
    out.append(damaged("TRIGPOS", "hpos min, trigger 3 samples late", mn(996)))
    mx = lambda v: lists_case("centre", {"centre_hpos_max": (lst("centre_hpos_max"), [[wrapped(600, None)] * 2, [v] * 2], {}),
                                          "centre_dual_zip": (lst("centre_dual_zip"), zref, {})})[0]
    out.append(good("TRIGPOS", "hpos max, no wrap, floor = the zip floor", mx(rise)))
    out.append(damaged("TRIGPOS", "hpos max, a wrap inside the take", mx(wrapped(1000, 300))))
    return all(out)


def deep_cases():
    """DEEP (deep32 DUAL, deep64 SINGLE: 25 clocks per sample, take 0 zipped, take 1 raw)"""
    out = []
    for name in ("deep32", "deep64"):
        text = lst(name)
        half = 16384 if name == "deep32" else 32768              # samples of half the ring

        def case(splice=(None, None), edit=lambda v: v):
            tk = [ramp_take(text, k, c, sp) for k, c, sp in ((0, deep_clock(text, 0, 14), splice[0]), (1, deep_clock(text, 1, 14), splice[1]))]
            return lists_case("deep", {name: (text, [tk[0], [edit(v) for v in tk[1]]], {})})[0]
        out.append(good("DEEP", name, case()))
        # top address bit of the ring stuck: the older half reads the samples half a ring later
        mid = [trigger_index(r) for r in take_rows(text)]
        out.append(only("DEEP", name + " older half from half a ring later", case([(m, half * 25) for m in mid])))
        out.append(only("DEEP", name + " the same in take 0 alone", case([(mid[0], half * 25), None])))
        out.append(only("DEEP", name + " the same in take 1 alone", case([None, (mid[1], half * 25)])))
        out.append(only("DEEP", name + " one sample dropped in take 1", case(edit=lambda v: v[:900] + v[901:] + v[-1:])))
        out.append(only("DEEP", name + " take 1 constant", case(edit=lambda v: [v[0]] * len(v))))
    return all(out)


def list_reads(text, value_of):
    """pickle reads for the list's R ops, in list order: value_of(reg, sel, takes so far) with sel = the SEG_SEL (W 53) last
    written; the takes so far = the T / P ops before the read (replay.py: after_takes)"""
    out, sel, nt = [], 0, 0
    for ln in text.splitlines():
        p = ln.split()
        if p[:2] == ["W", "53"]:
            sel = int(p[2], 16)
        elif p[:1] in (["T"], ["P"]):
            nt += 1
        elif p[:1] == ["R"]:
            reg = int(p[1], 16)
            out.append(dict(reg=reg, value=value_of(reg, sel, nt), after_write_ns=100, after_takes=nt))
    return out


def seg_rows_cases():
    """SEGCOUNT / SEGPOS / SEGTIME / SEGREWIN (and the fill takes' TRIGPOS / CENTRE) of seg_dual: the two fill takes (pass window of
    300 / 1000, wrap at the trigger), three hold takes of segments 7, 0, 5 (wrap `late` samples after the trigger), SEG_COUNT
    8, SEG_TIME of segment k = k ramp periods + 1 clock of sampling phase (segment 0 = 0; the trigger lands on the first
    sample after its wrap, within 2 x (reload + 1) = 2 clocks, docs/47 section 7.2 SEG_TIME), STATUS take_ready, and the
    re-window pops = the last hold take from sample 400 on (`rw_shift` samples later = a damage)"""
    text = lst("seg_dual")

    def case(count=8, late=0, time_off=0, rw_shift=0):
        hold = [((i - 500 - late) % 2000 // 8 - 128) for i in range(1000)]   # 1 code per 8 samples: a shift shows
        words = [(a & 0xFF) | (b & 0xFF) << 8 for a, b in zip(hold[400 + rw_shift:], hold[400 + rw_shift:])]
        pops = iter(words)

        def val(reg, sel, nt):
            ts = 0 if sel == 0 else sel * SEG_PERIOD + 1 + (time_off if sel == 5 else 0)
            return {0x1C: count, 0x54: ts & 0xFFFF, 0x55: ts >> 16 & 0xFFFF, 0x56: ts >> 32, 0x0E: TAKE_READY}.get(
                reg) if reg != 0x5E else next(pops)
        lbt = [[wrapped(300, 150)] * 2, [wrapped(1000, 500)] * 2] + [[hold] * 2] * 3
        return lists_case("seg", {"seg_dual": (text, lbt, dict(reads=list_reads(text, val)))})[0]
    out = [good("SEGCOUNT", "8 segments", case()), good("SEGPOS", "wrap at the trigger", case()),
           good("SEGTIME", "periods + 1 clock", case()), good("SEGREWIN", "pops = the hold take from 400", case())]
    out.append(damaged("SEGCOUNT", "SEG_COUNT 7", case(count=7)))
    out.append(damaged("SEGPOS", "hold takes 2 samples late", case(late=2)))
    out.append(only("SEGPOS", "hold takes 1 sample late (tolerance 0)", case(late=1)))
    out.append(damaged("SEGTIME", "segment 5 at 4 periods", case(time_off=-SEG_PERIOD)))
    out.append(damaged("SEGTIME", "103 clocks off a whole period", case(time_off=100)))
    out.append(damaged("SEGREWIN", "pops one sample later (SEGREWIN shift)", case(rw_shift=1)))
    return all(out)


def lane_rows_cases():
    """LANE / LANESEQ of lane_single_s0 / _s1 (SINGLE, one lane of 1000 samples per take, trigger at window sample 500): window
    sample i = merged sample r = i - trigger - bofs + shift, pad code ((r + stim_b) // 2) % 256 - 128 on group a (even r) /
    b (odd r) through fe_code (the list's own 0x24..0x2D rows); swap = the groups exchanged; blind = lane-blind readout
    (the s1 window one sample early)"""
    both = ("lane_single_s0", "lane_single_s1")

    def case(shift=0, stim_b1=1, swap=(), blind=False):
        specs = {}
        for name, bofs in LANE_LISTS:
            text = lst(name)
            w = list_regs(text)
            near = trigger_index(take_rows(text)[0])
            sb = stim_b1 if bofs else 0
            s = shift - (1 if blind and bofs else 0)

            def code(i):
                r = i - near - bofs + s
                g = "ab"[(r & 1) ^ (name in swap)]
                return fe_code(w, g, (((r + sb) // 2) % 256) - 128)
            v = [code(i) for i in range(1000)]
            specs[name] = (text, [[v]], dict(stim=dict(sh=0, bofs=sb)))
        return lists_case("lane", specs)[0]
    pick = lambda res, row_name: [o for r, _, o in res if r == row_name]
    out = [good("LANE", "edges at the trigger", case()), good("LANESEQ", "every sample on the model", case())]
    out.append(damaged("LANE", "lane-blind s1 window", case(blind=True)))
    out.append(damaged("LANE", "all 8 edges one sample late", case(shift=1)))
    out.append(damaged("LANE", "s1 stimulus not one sample earlier", case(stim_b1=0)))
    out.append(damaged("LANESEQ", "a / b swapped in both lists", case(swap=both)))
    r = case(swap=both[:1])
    out.append(pick(r, "LANE") == [True] and pick(r, "LANESEQ") == [False])
    TABLE.append(("LANESEQ", "damaged swap in s0 alone (LANE passes)", out[-1]))
    out.append(damaged("LANESEQ", "window one sample early", case(shift=-1)))
    return all(out)


def tq_rows_cases():
    """TQPOS / TQHOLD of the trigger-type lists: lane value = the cosim ramp pad code ((clock >> sh) % 256) - 128 with the
    last wrap tq_window clocks before the trigger sample (docs/33 section 2.1); SINGLE (trig_runt): one lane of a, b
    (b = -1 - a) per clock, 2 samples per clock, the window starting on sample a or b; SEG_TIME gaps = k ramp periods > the
    holdoff H (0x3B / 0x3C), at most H + one period (tests.rs tq holdoff model)"""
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
        the wrap; the timeout lists put it T + 1 after the wrap (docs/33 section 2.1 Timeout:
        T + 1 beats after the restart beat; tq_window gives T)"""
        text = lst(name)
        w = list_rows(text)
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
        return lists_case("tq", {name: (jt, lbt, kw)})[0]
    out = []
    for nm in ("trig_pulse", "trig_slope", "trig_timeout", "trig_window", "trig_runt"):
        r = case(nm)
        out.append(good("TQPOS", nm + " at the rule's clock", r) and good("TQHOLD", nm + " gaps in H .. H + period", r))
    out.append(damaged("TQPOS", "trig_pulse trigger 8 samples later after the wrap", case("trig_pulse", shift=-8)))
    out.append(damaged("TQPOS", "trig_pulse at the ADC-code position (no front-end gain)", case("trig_pulse", shift=8)))
    out.append(good("TQPOS", "trig_runt SINGLE, window starts on b", case("trig_runt", first=1)))
    out.append(damaged("TQPOS", "trig_runt SINGLE, window starts on a, 8 samples off", case("trig_runt", shift=-8)))
    out.append(damaged("TQPOS", "trig_runt SINGLE, window starts on b, 8 samples off", case("trig_runt", shift=8, first=1)))
    out.append(damaged("TQHOLD", "trig_pulse 3-period gaps (holdoff not acting)", case("trig_pulse", gaps=[3 * 2048] * 3)))
    out.append(damaged("TQHOLD", "trig_pulse 8-period gaps", case("trig_pulse", gaps=[8 * 2048] * 3)))
    out.append(damaged("TQHOLD", "trig_pulse SEG_COUNT 3", case("trig_pulse", good_cnt=3)))
    # the timeout is exact. Recorded trig_timeout.pkl: positions 251 / 677 / 251 / 677 / 251 (run,
    # then segments 3 0 1 2), SEG_TIME gaps 25002 = H + 2, 26198, 25002 (H = 25000, period 2048,
    # stay ends at 679); rule docs/33-trigger.md:31 and :68-71
    rec_offs = [251, 677, 251, 677, 251]
    rec_gaps = [25002, 26198, 25002]
    r = case("trig_timeout", offs=rec_offs, gaps=rec_gaps)
    out.append(good("TQPOS", "trig_timeout as recorded: T + 1, then H + 2 after the previous trigger", r)
               and good("TQHOLD", "trig_timeout as recorded: gaps H + 2 and above", r))
    out.append(only("TQPOS", "trig_timeout judged with time row 62 (recorded 250)",
                    case("trig_timeout", judge_time=62)))
    out.append(only("TQPOS", "trig_timeout held take 1 sample after H + 2",
                    case("trig_timeout", offs=[251, 678, 251, 677, 251], gaps=rec_gaps)))
    out.append(only("TQHOLD", "trig_timeout gap H + 1 (one clock under the rule)",
                    case("trig_timeout", gaps=[25001, 26198, 25002])))
    return all(out)


def none_rows_cases():
    """row_* lists (none_rows): the list's R reads with made-up values (values in list order), the list's own takes (P / T
    ops: 4 samples per lane, only the take count matters here)"""
    def case(name, values, takes=None, over=None):
        text = lst(name)
        regs = [int(ln.split()[1], 16) for ln in text.splitlines() if ln.startswith("R ")]
        assert len(regs) == len(values), (name, regs)
        nt = len([1 for ln in text.splitlines() if ln[:2] in ("T ", "P ")])
        k = nt if takes is None else takes
        rd = [dict(reg=r, value=v, after_write_ns=100, after_takes=k) for r, v in zip(regs, values)]
        lanes = [[0] * 4] if nt and fmt_of(take_rows(text)[0]) == "SINGLE" else [[0] * 4, [0] * 4]   # one lane in SINGLE
        specs = {name: (text, [lanes], dict(reads=rd, over=over))}
        dd = new_dir("none")
        for nm, (tx, lbt, kw) in specs.items():
            kw = dict(kw)
            tks = make_takes(tx, lbt, kw.pop("over"))[:k]
            write_pkl(dd, nm, tx, tks, **kw)
        return run_dir(dd)[0]
    out = []
    se = [0x06, 0x01, 0x01, 0x0000, 0x09]        # STATUS, events polls 0x0F x 2, pop 0x5E, poll
    r = case("row_status_events", se)
    out.append(all(good(x, "status / events", r) for x in ("DONEANY", "TRIGWAIT", "EVRECDONE", "EVUNDER")))
    out.append(damaged("DONEANY", "done_any 0", case("row_status_events", [0x04] + se[1:])))
    out.append(damaged("EVUNDER", "the pop sets no underrun", case("row_status_events", se[:4] + [0x01])))
    out.append(damaged("EVRECDONE", "no record done", case("row_status_events", [0x06, 0x00] + se[2:])))
    out.append(damaged("TRIGWAIT", "trig_wait 0", case("row_status_events", [0x02] + se[1:])))
    # 0xFF89 / 0xFF8A: the sums of the front-end codes over the 256 pad codes of the list's gains 0x3C3 / 0x3BB (fe_code)
    # at 2^14 x S, the integer part (high byte) -1
    out.append(good("TRIGMEAN", "S = 0xFF89 / 0xFF8A", case("row_trig_mean", [0xFF89, 0xFF8A, 0x04])))
    out.append(damaged("TRIGMEAN", "low byte -1 (integer 0)", case("row_trig_mean", [0x00FF, 0x00FF, 0x04])))
    out.append(damaged("TRIGMEAN", "clean ramp, front end ignored", case("row_trig_mean", [0xFF80, 0xFF80, 0x04])))
    out.append(damaged("TRIGMEAN", "ch1 / ch2 swapped", case("row_trig_mean", [0xFF8A, 0xFF89, 0x04])))
    # STATUS before / after the force: 0x04 = trig_wait inside the power-up timeout, 0x06 = + done_any (docs/46 section 3)
    out.append(good("CMDFORCE", "0x04 -> 0x06, one take", case("row_cmd_force", [0x04, 0x06])))
    out.append(damaged("CMDFORCE", "force without effect", case("row_cmd_force", [0x04, 0x04])))
    out.append(damaged("CMDFORCE", "trig_wait 0 at power-up", case("row_cmd_force", [0x00, 0x02])))
    out.append(damaged("CMDFORCE", "the pending take never READY", case("row_cmd_force", [0x04, 0x06], takes=0)))
    out.append(good("REFPTR", "overrun after span_ptr lane 6 column 300", case("row_ref_ptr", [0x00, 0x10])))
    out.append(damaged("REFPTR", "overrun of a REF lane not wired", case("row_ref_ptr", [0x00, 0x00])))
    # 16 periods of 2^19 clocks per 2^23 window; ticks = 15 x 2^19 + 3 (low word first, docs/46 rows 0xF2..0xF9)
    stv = [16, 0, 0, 0x80, 15, 0, 3, 0x78]
    out.append(good("STATS", "events 16 / 15, ticks x period + 3", case("row_stats", stv)))
    out.append(damaged("STATS", "high word first", case("row_stats", [0, 16, 0x80, 0, 0, 15, 0x78, 3])))
    out.append(damaged("STATS", "counter dead", case("row_stats", [0] * 8)))
    out.append(damaged("STATS", "ticks off by 1024", case("row_stats", stv[:6] + [0x403, 0x78])))
    # row_take_short: record 0 = cut deep record (stop request): triggered, before the trigger in pre .. pre + TRIG_LATENCY + one
    # ramp period in elements + 1, 0 < after < post, take_len = the list's wait (cut_wait_us) in elements -3 .. +2; record 1 =
    # complete: the whole ring (32768) with post elements after the trigger, start 100 (ref 16484 = start + pre)
    text = lst("row_take_short")
    written = cut_wait_us(text) * 125 / (reload_of(text) + 1)
    n0 = round(written)
    cut = dict(take_start=0, take_ref=17000, take_len=n0, triggered=1)
    full = dict(take_start=100, take_ref=16484, take_len=32768, triggered=1)

    def ts(a, b, reads=None):
        rd = reads or [a["take_ref"] | a["triggered"] << 15, a["take_len"], a["take_start"],
                       b["take_ref"] | b["triggered"] << 15, b["take_len"], b["take_start"]]
        return case("row_take_short", rd, over=lambda i, r: (a, b)[i])
    out.append(good("TAKESHORT", "cut record + complete record", ts(cut, full)))
    out.append(damaged("TAKESHORT", "cut record not triggered", ts(dict(cut, triggered=0), full)))
    out.append(damaged("TAKESHORT", "cut record 50 elements too long", ts(dict(cut, take_len=n0 + 50), full)))
    out.append(damaged("TAKESHORT", "cut record 4 elements too short", ts(dict(cut, take_len=n0 - 4), full)))
    out.append(damaged("TAKESHORT", "record 0 not cut (nothing after the trigger)", ts(dict(cut, take_len=17001), full)))
    out.append(damaged("TAKESHORT", "complete record 64 short", ts(cut, dict(full, take_len=32768 - 64, take_start=164))))
    rd = [17000 | 0x8000, n0, 0, 16484 | 0x8000, 32768, 100]
    out.append(damaged("TAKESHORT", "TAKE_LEN read differs from the take", ts(cut, full, reads=rd[:1] + [n0 + 5] + rd[2:])))
    return all(out)


def gen_rows_cases():
    """GEN* rows: synthetic DAC streams of the checked-in lists from the docs/42 model: plain playback = table point (phase >>
    30) of the staircase (clean jumps: a segment plays its lower point, gen_core.py weight 0 at jump position 7) through
    gen_stage; burst gate = phase held at 0 outside [start, start + N x P) (docs/42 section 3)"""
    def case(name, blocks, pts_fix=None, n_cut=0, gain_fix=None, text_fix=None, step_fix=None):
        text = lst(name)
        text = text_fix(text) if text_fix else text
        pts, bl = gen_list(text)
        if pts_fix:
            pts = [pts_fix(k, v) for k, v in enumerate(pts)]
        sm = []
        for b, spec in zip(bl, blocks):
            r = b["rows"]
            step = r[0x84] | r[0x85] << 16 | (r[0x86] & 0xFF) << 32
            gain = r[0x88] if gain_fix is None else gain_fix
            step = step_fix(step) if step_fix else step
            per, ncyc = (1 << 40) // step, spec.get("ncyc", r.get(0x8A, 0))
            raw = []
            for i in range(b["n"] - (n_cut if not sm else 0)):
                t = (i + 1) * int(b["gap"]) // DAC_NS
                if spec.get("mid"):
                    raw.append(gen_raw(0x2000))
                    continue
                if t < spec.get("lead", 0) or "starts" not in spec:
                    ph = (spec.get("phase0", 0) + spec.get("dir", 1) * t * step) % (1 << 40)
                else:
                    s0 = [x for x in spec["starts"] if x <= t < x + ncyc * per]
                    ph = (t - s0[0]) * step % (1 << 40) if s0 else 0
                raw.append(gen_raw(gen_stage(pts[ph >> 30], gain, 0)))
            sm.append(dict(gap_ns=b["gap"], raw=raw, first_after_write_ns=b["gap"], after_writes=0))
        dd = new_dir("gen")
        write_pkl(dd, name, text, [], stim={}, samples=sm)
        return run_dir(dd)[0]
    out = []
    tb = [dict(phase0=0x1234567890)]
    r = case("row_gen_table", tb)
    out.append(good(r[-1][0], "table playback", r))
    names = sorted({x for x, _, _ in r})
    TABLE.append(("GEN*", "rows %s" % "/".join(names), True))
    gen_fail = lambda res: any(not o for _, _, o in res)
    dmg = []

    def d(label, res):
        ok = gen_fail(res)
        TABLE.append(("GEN*", "damaged " + label, ok))
        dmg.append(ok)
    d("table: one DAC sample missing", case("row_gen_table", tb, n_cut=1))
    d("table: gain not applied", case("row_gen_table", tb, gain_fix=0xFFFF))
    d("table: played backwards", case("row_gen_table", [dict(phase0=0x1234567890, dir=-1)]))
    d("table: one level 64 codes off", case("row_gen_table", tb, pts_fix=lambda k, v: v + 64 if 384 <= k < 512 else v))
    dmg.append(only("GENTABLE", "table: frequency 2 % high (every dwell within 2 clocks)",
                    case("row_gen_table", tb, step_fix=lambda st: st * 102 // 100)))
    d("table: mid code (never on)", case("row_gen_table", [dict(mid=1)]))
    # row_gen_burst: the block starts 2 us = 250 clocks after the gen_mode write (idle), starts one period (625 clocks) apart
    bb = dict(starts=[375, 1000, 1625, 2250])
    rb = case("row_gen_burst", [bb])
    out.append(good(rb[-1][0], "burst", rb))
    d("burst: N + 1 cycles", case("row_gen_burst", [dict(bb, ncyc=4)]))
    d("burst: no idle (plain playback)", case("row_gen_burst", [dict(phase0=5)]))
    d("burst: period 665", case("row_gen_burst", [dict(bb, starts=[375, 1040, 1705])]))
    d("burst: gate on late", case("row_gen_burst", [dict(bb, lead=70, phase0=0x2345678901)]))
    # row_gen_manual: block 0 idle, one burst after each burst command (start 70 clocks into the block)
    mb = [dict(starts=[]), dict(starts=[70]), dict(starts=[70])]
    rm = case("row_gen_manual", mb)
    out.append(good(rm[-1][0], "manual burst", rm))
    d("manual: automatic repeat", case("row_gen_manual", [mb[0], dict(starts=[70, 695]), mb[2]]))
    d("manual: command ignored", case("row_gen_manual", [mb[0], dict(starts=[]), mb[2]]))
    d("manual: burst untriggered", case("row_gen_manual", [dict(mb[0], starts=[300]), mb[1], mb[2]]))
    d("manual: two commands, one burst", case("row_gen_manual", mb,
                                              text_fix=lambda t: t.replace("W a9 0001\n", "W a9 0001\n" * 2, 1)))
    d("manual: only block 0 (no burst command in the list)", case("row_gen_manual", mb[:1], text_fix=lambda t: t[:t.index("W a9 0001")]))
    return all(out) and all(dmg)


def lcd_words(colour_at, offset):
    """a synthetic LCD capture of the compositor pins: pin word layout cosim_top.v lcd_q; frame 375 clocks x 264 lines, hsync hpos
    1..4, vsync lines 1..4, picture hpos 52..371 x lines 17..256, sync active low (compose.py H_TOTAL / V_TOTAL / H_START /
    V_START); the capture starts mid frame (offset) and holds two frame periods + 1 (replay.py 'L 198000')"""
    out = []
    for i in range(198000):
        k = (i + offset) % (375 * 264)
        line, hpos = divmod(k, 375)
        de = 17 <= line <= 256 and 52 <= hpos <= 371
        rgb = colour_at(line - 17, hpos - 52) if de else 0
        out.append(rgb | (0 if 1 <= hpos <= 4 else 1) << 16 | (0 if 1 <= line <= 4 else 1) << 17 | de << 18)
    return out


def span_ui_rows_cases():
    """SPAN (row_span3: the two events polls), UIFRAME / UISHOT (an expected frame file, the same frame as LCD pins and as
    the 0x63 shot pops: every row PASS; one pixel flipped in the pins: UIFRAME FAIL naming it; one in the pops: UISHOT FAIL)"""
    def span3(ev):
        dd = new_dir("span3")
        write_pkl(dd, "row_span3", "# v3stim row_span3 selftest\n", [], stim={},
                  reads=[dict(reg=0x0F, value=e, after_write_ns=0, after_takes=0) for e in ev])
        return run_dir(dd)[0]
    out = [good("SPAN3EVENT", "lane 7 event [4]", span3((0x04, 0x14))), damaged("SPAN3EVENT", "lane 7 without event [4]", span3((0x04, 0x04)))]
    frame = [[(r * 7 + c * 13) & 0xFFFF for c in range(320)] for r in range(240)]
    expdir = new_dir("uiexp")
    with open(os.path.join(expdir, "ui_selftest_0.rgb565"), "wb") as fh:
        fh.write(b"".join(w.to_bytes(2, "big") for r in frame for w in r))
    truth.EXP_DIR = expdir

    def ui(lcd_flip=None, shot_flip=None):
        pins = [r[:] for r in frame]
        if lcd_flip:
            pins[lcd_flip[1]][lcd_flip[0]] ^= 0x0020
        pops = [w for r in frame for w in r]
        if shot_flip:
            pops[shot_flip[1] * 320 + shot_flip[0]] ^= 0x0001
        dd = new_dir("ui")
        write_pkl(dd, "ui_selftest", "# v3stim ui_selftest\n", [], stim={},
                  lcd=[dict(clocks=198000, words=lcd_words(lambda r, c: pins[r][c], 41000), after_writes=3)],
                  pops=[dict(reg=0x63, words=pops, after_writes=3)])
        res, txt = run_dir(dd)
        return res, txt, os.path.exists(os.path.join(dd, "ui_selftest_0.png"))
    res, txt, png = ui()
    ok = good("UIFRAME", "frame = file", res) and good("UISHOT", "pops = file", res) and png \
        and "UIFRAME ui_selftest 0 PASS diff=0/76800 first=none" in txt \
        and "UISHOT ui_selftest PASS popped=76800/76800 diff=0/76800" in txt
    res, txt, _ = ui(lcd_flip=(123, 45))
    d1 = damaged("UIFRAME", "pin (123,45) flipped", res) and "UIFRAME ui_selftest 0 FAIL diff=1/76800 first=(123,45," in txt
    res, txt, _ = ui(shot_flip=(7, 200))
    d2 = damaged("UISHOT", "pop (7,200) flipped", res) and "UIFRAME ui_selftest 0 PASS" in txt \
        and "UISHOT ui_selftest FAIL popped=76800/76800 diff=1/76800 first=(7,200," in txt
    dd = new_dir("ui")                       # the list lost its L op: no capture, but its expected frame file exists
    saved = truth.EXP_DIR
    truth.EXP_DIR = new_dir("uiexp")
    with open(os.path.join(truth.EXP_DIR, "ui_selftest_0.rgb565"), "wb") as fh:
        fh.write(bytes(320 * 240 * 2))
    write_pkl(dd, "ui_selftest", "# v3stim ui_selftest\n", [], stim={})
    d3 = damaged("UIFRAME", "no L capture, one expected frame file", run_dir(dd)[0])
    truth.EXP_DIR = saved
    dd = new_dir("rowx")
    write_pkl(dd, "row_unlisted", "# v3stim row_unlisted\n", [], stim={})
    d4 = damaged("ROWLIST", "row_* list that no branch names", run_dir(dd)[0])
    return all(out) and ok and d1 and d2 and d3 and d4


def uart_lane(n, frames, tb, idle=100, low=-100):
    """a lane of n samples: idle high, 8N1 frames [(first low sample, byte)], cell k = [s - 0.5 + k tb, s - 0.5 + (k + 1) tb)"""
    v = [idle] * n
    for s, b in frames:
        bits = [0] + [(b >> k) & 1 for k in range(8)] + [1]
        for i in range(s, min(n, int(s + 10 * tb))):
            v[i] = idle if bits[min(9, int((i - (s - 0.5)) / tb))] else low
    return v


def ser_rows_cases():
    """SERHIT / SERMISS: the UART frames of the lists (ser_uart: one byte a7 after a6, 27; ser_uart2: the two bytes a7, 5a),
    period 1085 clocks per bit, 8N1; hit: the message ends where the trigger sample lies (the last frame's start + (T / 2 +
    9 T) x samples per clock before it); miss: the forced take shows the stimulus bytes, never the wanted message"""
    def hit(name, msgs, shift=0, last_bytes=None, pause=0):
        text = lst(name)
        w = list_rows(text)
        h = ser_headers(text)
        spc = samples_per_clock(w)
        tb, t0 = h["period"] * spc, trigger_index(take_rows(text)[0])
        off = ((h["period"] >> 1) + (h["frame"] - 1) * h["period"]) * spc
        frames, e = [], round(t0 - off + 0.5) + shift      # the last frame's first low sample
        flat = [b for m in msgs for b in m]
        # frames back to back (11 cells apart) inside a message, 30 cells between messages, from the last backwards
        pos, k = [], len(flat) - 1
        for m in reversed(msgs):
            for i, b in reversed(list(enumerate(m))):
                pos.append((e, b if not last_bytes or k else last_bytes))
                e -= round((11 + (pause if i == 1 else 0)) * tb)
                k -= 1
            e -= round(19 * tb)
        n = 4000
        lane = uart_lane(n, pos, tb)
        return lists_case("ser", {name: (text, [[lane, [100] * n]], {})})[0]

    def miss(name, bytes_, st=(0x04, 0x06)):
        text = lst(name)
        w = list_rows(text)
        tb = ser_headers(text)["period"] * samples_per_clock(w)
        frames = [(round(700 + i * 11 * tb), b) for i, b in enumerate(bytes_)]
        lane = uart_lane(4000, frames, tb)
        rd = [dict(reg=0x0E, value=v, after_write_ns=100, after_takes=0) for v in st]
        return lists_case("ser", {name: (text, [[lane, [100] * 4000]], dict(reads=rd))})[0]
    out = [good("SERHIT", "ser_uart message a7 at the trigger", hit("ser_uart", [[0xA6], [0x27], [0xA7]])),
           good("SERHIT", "ser_uart2 message a7 5a at the trigger", hit("ser_uart2", [[0xA6, 0x5A], [0xA7, 0x5A]])),
           good("SERHIT", "ser_uart2 message a7 5a with 40 idle cells between the bytes (docs/33: no time limit)",
                hit("ser_uart2", [[0xA6, 0x5A], [0xA7, 0x5A]], pause=40)),
           damaged("SERHIT", "ser_uart2 a7 11 with 40 idle cells between the bytes",
                   hit("ser_uart2", [[0xA6, 0x5A], [0xA7, 0x11]], pause=40)),
           damaged("SERHIT", "ser_uart last byte 27, not a7", hit("ser_uart", [[0xA6], [0x27]])),
           damaged("SERHIT", "ser_uart 12 samples late", hit("ser_uart", [[0xA6], [0x27], [0xA7]], shift=12)),
           damaged("SERHIT", "ser_uart2 message a7 11 (5a missing)", hit("ser_uart2", [[0xA6, 0x5A], [0xA7, 0x11]]))]
    out += [good("SERMISS", "ser_uart a6 27 26", miss("ser_uart_miss", [0xA6, 0x27, 0x26])),
            good("SERMISS", "ser_uart2 a7 11 a6 5a a7 5b", miss("ser_uart2_miss", [0xA7, 0x11, 0xA6, 0x5A, 0xA7, 0x5B])),
            damaged("SERMISS", "ser_uart message a7 present", miss("ser_uart_miss", [0xA6, 0x27, 0xA7])),
            damaged("SERMISS", "ser_uart2 message a7 5a present", miss("ser_uart2_miss", [0xA7, 0x11, 0xA6, 0x5A, 0xA7, 0x5A])),
            damaged("SERMISS", "ser_uart no done_any after the force", miss("ser_uart_miss", [0xA6, 0x27, 0x26], st=(0x04, 0x04)))]
    return all(out)


def acq_rows_cases():
    """HIRES / LOWPASS: a clock-by-clock front end (docs/32 section 2 written as a stream, not truth.acq_model): pad code = clock mod 256 -
    128 through fe_code, two running boxcars, the mean of the last 2^k clocks at each element end; the trigger = the first clock after
    `warm` at which the raw stream crosses the level in the slope direction; the record is cut around that element"""
    def case(name, k_hires=None, k_lp=None, stages=2, late=0, start=77, lane_b_late=0):
        text = lst(name)
        w = list_rows(text)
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
        return lists_case("acq", {name: (text, [lanes_], dict(stim=dict(sh=0, bofs=0)))})[0]
    out = [good("HIRES", "mean of the last 16 clocks", case("acq_hires")),
           good("HIRES", "another ramp phase", case("acq_hires", start=200)),
           damaged("HIRES", "plain samples (k ignored)", case("acq_hires", k_hires=0)),
           damaged("HIRES", "mean of 8 clocks", case("acq_hires", k_hires=3)),
           damaged("HIRES", "window one element late", case("acq_hires", late=1)),
           damaged("HIRES", "lane b one element late", case("acq_hires", lane_b_late=1)),
           good("LOWPASS", "two boxcars of 16", case("acq_lowpass")),
           damaged("LOWPASS", "filter off", case("acq_lowpass", k_lp=0)),
           damaged("LOWPASS", "one boxcar", case("acq_lowpass", stages=1)),
           damaged("LOWPASS", "k 3", case("acq_lowpass", k_lp=3)),
           damaged("LOWPASS", "window one sample late", case("acq_lowpass", late=1))]
    return all(out)


def noise_rows_cases():
    """GENNOISE: the list's staircase (one level per 16 DAC clocks) + noise words from Python's generator: 4 random bytes summed, - 510, >>
    (7 - level) (docs/46 row 0x87)"""
    import random

    def case(level=6, hold=1, level_fix=None, cut=0, repeat4=False):
        text = lst("row_gen_noise")
        pts, bl = gen_list(text)
        r, rnd = bl[0]["rows"], random.Random(5)
        step = r[0x84] | r[0x85] << 16 | r[0x86] << 32
        raw, noise = [], 0
        for i in range(bl[0]["n"] - cut):
            if i % hold == 0:
                noise = (sum(rnd.randrange(256) for _ in range(4)) - 510) >> (7 - level) if level else 0
            v = pts[(i + 5) * step % (1 << 40) >> 30]
            if repeat4:                                # +a +a -a -a, a = the level's sigma
                noise = (148 << level >> 7) * (1, 1, -1, -1)[i % 4]
            raw.append(gen_raw(gen_stage(level_fix(v) if level_fix else v, r[0x88], 0) + noise))
        dd = new_dir("noise")
        write_pkl(dd, "row_gen_noise", text, [], stim={}, samples=[dict(gap_ns=8.0, raw=raw)])
        return run_dir(dd)[0]
    return all([good("GENNOISE", "level 6", case()), damaged("GENNOISE", "no noise", case(level=0)),
                damaged("GENNOISE", "level 5", case(level=5)), damaged("GENNOISE", "level 7", case(level=7)),
                damaged("GENNOISE", "a word held for 2 clocks", case(hold=2)),
                damaged("GENNOISE", "one level 200 codes off", case(level_fix=lambda v: v + 200 if v == 0x1388 else v)),
                damaged("GENNOISE", "one DAC sample missing", case(cut=1)),
                only("GENNOISE", "noise +a +a -a -a (lag 1 right)", case(repeat4=True))])


def bus_rows_cases():
    """SERBUS: the lanes = the list's own generator table (gen_list) through the docs/42 output stage, the loop back (code >> 6) - 128
    (replay.py 'A loop') and fe_code, one sample per interval; the trigger instant is placed by hand from the cell numbers of
    the table (tests.rs table(): the cell of the last sample of a message)"""
    def case(name, move=0, flat=False, text_fix=None):
        text = text_fix(lst(name)) if text_fix else lst(name)
        w, (pts, bl) = list_rows(text), gen_list(text + "\nS 1 8\n")
        r = bl[0]["rows"]
        step = r[0x84] | r[0x85] << 16 | r[0x86] << 32
        period = (1 << 40) / step                     # clocks per table cycle
        n_cells = {"ser_can": 256, "ser_i2c": 256, "ser_spi": 128}[name]
        cell = period / n_cells
        lv = [pts[1024 // n_cells * c + 1] for c in range(n_cells)]
        # cell where the wanted message starts = after the last idle gap: counted back from the list's own table
        gap = {"ser_can": 10, "ser_i2c": 12, "ser_spi": 14}[name]
        idle = lv[0]
        runs = [c for c in range(gap, n_cells) if all(x == idle for x in lv[c - gap:c]) and lv[c] != idle]
        s = runs[2]
        if name == "ser_can":                         # 27 bits and the stuff bits (after 5 equal cells) of the cells themselves
            c, run, taken = s, 0, 0
            while True:
                stuffed = run == 5
                run = run + 1 if c > s and lv[c] == lv[c - 1] else 1
                taken += not stuffed
                if taken == 27:
                    break
                c += 1
            clock = (c + 0.5) * cell
        else:                                         # edge k of a message: tests.rs bit() = clock 0, then clock 1 (I2C: after the START cell s; SPI: s = the first clock 1)
            clock = (s + (2 + 2 * 16 if name == "ser_i2c" else 2 * 7)) * cell
        i_clk, near = (w[0x20] | w[0x21] << 16) + 1, trigger_index(take_rows(text)[0])
        ends = [(i - near + move) * i_clk + clock + 0.4 * i_clk for i in range(4000)]     # last beat of each element
        code = [gen_stage(idle if flat else pts[int(e % period / period * 1024)], r[0x88], 0) for e in ends]
        ln = [[fe_code(w, g, (c >> 6) - 128) for c in code] for g in "ab"]
        return lists_case("bus", {name: (text, [ln], {})})[0]
    out = []
    out.append(good("SERBUS", "ser_i2c with ser_cfg [8] set (the SPI clock edge: I2C samples at rising edges)", case(
        "ser_i2c", text_fix=lambda t: t.replace("W 48 0050", "W 48 0150"))))
    for name in ("ser_can", "ser_i2c", "ser_spi"):
        out.append(good("SERBUS", name + " wanted message at the trigger", case(name)))
        out.append(damaged("SERBUS", name + " trigger 5 samples late", case(name, move=5)))
        out.append(damaged("SERBUS", name + " trigger on a near miss",
                           case(name, move={"ser_can": -330, "ser_i2c": -261, "ser_spi": -384}[name])))
        out.append(damaged("SERBUS", name + " pattern bit 1 wrong", case(name, text_fix=lambda t: "\n".join(
            "W 40 %04x" % (int(x.split()[2], 16) ^ 2) if x.startswith("W 40 ") else x for x in t.splitlines()))))
        out.append(damaged("SERBUS", name + " flat line", case(name, flat=True)))
    return all(out + spi_rest_cases())


def spi_rest_cases():
    """SERBUS ser_spi, the 8.4 ms rest rule: reload 1023 = 1024 clocks a sample, 2^20 clocks = 1024 samples;
    the table is the word a7 (8 edges `period` samples apart, the 8th at the trigger sample), lanes by hand"""
    def case(pre_edges, first, period, trig=2000, byte=0xA7):
        text = lst("ser_spi").replace("W 20 0009", "W 20 03ff").replace("# ser stim a6 27 a7", "# ser stim a7")
        for old, new in (("W 16 07d0", trig), ("W 18 07cf", 3999 - trig), ("W 50 f830", -trig & 0xFFFF)):
            text = text.replace(old, old[:5] + "%04x" % new)
        clk, dat = [-100] * 4000, [-100] * 4000
        edges = list(pre_edges) + [first + k * period for k in range(8)]
        for e, b in zip(edges, [0] * len(pre_edges) + [(byte >> (7 - k)) & 1 for k in range(8)]):
            clk[e:e + 4], dat[e - 3:e + 5] = [100] * 4, [100 if b else -100] * 8
        assert edges[-1] == trig, (edges[-1], trig)
        return lists_case("spi_rest", {"ser_spi": (text, [[clk, dat]], {})})[0]
    return [good("SERBUS", "ser_spi window starts in the 8.4 ms rest, then the word", case([], 1944, 8)),
            good("SERBUS", "ser_spi 8.4 ms rest between the first and the second edge", case([100], 1944, 8)),
            good("SERBUS", "ser_spi period > 2^18 clocks, rest 8.4 ms < 4 periods",
                 case([100, 360], 1392, 260, trig=3212)),
            damaged("SERBUS", "ser_spi window starts 7.4 ms before the word: undecidable",
                    case([], 900, 8, trig=956))]


def xy_rows_cases():
    """XYDOTS and the UIFRAME of ui_xy: the checked-in expected picture with the dots of a sampled record (elements walk along
    the ramp, docs/38 section 1 on each) as LCD pins"""
    text, saved = lst("ui_xy"), truth.EXP_DIR
    truth.EXP_DIR = os.path.join(HERE, "v3")
    w, key = list_rows(text), overlay_codes(text)

    def case(bofs=64, swap=False, down=False, dots=True, flip=None):
        px = read_expected("ui_xy", 0)
        for i in range(w[0x16] + 1 + w[0x18] if dots else 0):
            c = i * (w[0x20] + 1) >> 11
            y = [fe_code(w, "a", c % 256 - 128), fe_code(w, "b", (c + bofs) % 256 - 128)]        # scale 1024 = 1.0, off and pos 0
            y1, y2 = y[::-1] if swap else y
            if min(y) >= -100 and max(y) <= 99:
                col, line = 61 + (100 + y1) // 2 * 2, 19 + (100 + y2 if down else 99 - y2)
                for x in (col, col + 1):
                    if key[line * 320 + x] == 0:
                        px[line][x] = 0xA3DF
        if flip:
            px[flip[1]][flip[0]] ^= 0x0020
        dd = new_dir("xy")
        write_pkl(dd, "ui_xy", text, [], stim=dict(sh=11, bofs=64),
                  lcd=[dict(clocks=198000, words=lcd_words(lambda r, c: px[r][c], 41000), after_writes=3)])
        return run_dir(dd)[0]
    r = case()
    out = [good("XYDOTS", "every code pair a dot", r), good("UIFRAME", "ui_xy picture + dots", r),
           damaged("XYDOTS", "axes exchanged", case(swap=True)), damaged("XYDOTS", "Y down", case(down=True)),
           damaged("XYDOTS", "no dots", case(dots=False)), damaged("XYDOTS", "CH2 = CH1", case(bofs=0)),
           damaged("UIFRAME", "ui_xy one pixel outside the dots", case(flip=(5, 5)))]
    truth.EXP_DIR = saved
    return all(out)


def top_sha_cases():
    """REPLAY-SHA: the VERDICT line names the pickles' top; none stored = unknown, still judged"""
    def case(**extra):
        res, out = lists_case("sha", {"boot": (lst("boot"), [[ramp(0.6, 600, 10)] * 2] * 2, extra)})
        return res, out.splitlines()[-1]
    res, line = case(top_sha="0123456789abcdef")
    res_none, line_none = case()
    ok = [line.endswith(" top=0123456789abcdef"),
          line_none.endswith(" top=unknown") and len(res_none) == len(res) > 0]
    TABLE.extend([("REPLAY-SHA", "good top_sha in the VERDICT line", ok[0]),
                  ("REPLAY-SHA", "damaged pickle without top_sha: unknown, judged", ok[1])])
    return all(ok)


def regmap_cases():
    # REG_ROWS literals vs regmap_v3: the checked-in table matches; one renamed row is reported
    ok = regmap_check() == []
    TABLE.append(("REGMAP", "good checked-in table", ok))
    bad = regmap_check({0x20: "sample_reload_hi", 0x21: "sample_reload_hi"}) == [(0x20, "sample_reload_hi", "sample_reload_lo")]
    TABLE.append(("REGMAP", "damaged renamed row", bad))
    return ok and bad and literal_cases(TABLE)


def selftest(tmp):
    TMP[0] = tmp
    del TABLE[:]
    ok = all([generic_rows(), merge_rows(), roll_rows(), centre_rows_cases(), deep_cases(), deep_phase_cases(lst, lists_case, good, only), seg_rows_cases(),
              lane_rows_cases(), tq_rows_cases(), none_rows_cases(), gen_rows_cases(), span_ui_rows_cases(), ser_rows_cases(), acq_rows_cases(),
              noise_rows_cases(), bus_rows_cases(), xy_rows_cases(), regmap_cases(),
              top_sha_cases(), none_take_cases(lst, write_pkl, new_dir, TABLE), empty_dir_case(new_dir, TABLE)])
    for r, label, o in TABLE:
        print("CASE %-9s %-5s %s" % (r, "ok" if o else "WRONG", label))
    bad = [(r, label) for r, label, o in TABLE if not o]
    print("SELFTEST %s %d cases, %d wrong %s" % ("PASS" if ok and not bad else "FAIL", len(TABLE), len(bad), bad))
    return ok and not bad


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        sys.exit(0 if selftest(tmp) else 1)
