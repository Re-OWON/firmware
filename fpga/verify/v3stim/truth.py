"""Stimulus-truth rows: judges the replay pickles of the v3stim lists (<V3_DIR>/<list>.pkl, written by run.sh) against the
ADC ramp of the co-simulation (cosim_top.v: value = (rca >> sh)[7:0], rca + 1 per core clock). Prints 'ROW <name> <list>
PASS|FAIL <detail>' per row (UIFRAME and UISHOT lines have their own form), last 'VERDICT v3stim-truth PASS|FAIL rows=p/n
top=<sha of the replayed top, unknown for a pickle without it>'. Writes <list>_<n>.png of every LCD capture into V3_DIR.
Usage: python3 -I fpga/verify/v3stim/truth.py [V3_DIR | --selftest]   (default fpga/build/v3stim/v3; --selftest =
truth_selftest.py). Exit 0 = every row PASS, 1 = a row FAIL or no row.
Rows and the function that states the rule of each:
  truth.py         REGMAP regmap_check, TAKES judge, WORDS words_judge, EXTENT extent_judge, MONO mono_row, ORDER order_row,
                   TRIG trig_row, FRESH fresh_row, MERGE merge_judge, RATE rates, APPLY apply_row
  truth_text.py    SCALE scale_verdict
  truth_centre.py  TRIGPOS CENTRE centre_rows, SEGCOUNT SEGPOS SEGTIME SEGREWIN seg_rows, LANE lane_row, LANESEQ lane_seq_row
  truth_deep.py    ROLL roll_row, DEEP deep_rows
  truth_trig.py    TQPOS TQHOLD tq_rows, HIRES LOWPASS acq_rows
  truth_status.py  DONEANY TRIGWAIT EVRECDONE EVUNDER TRIGMEAN CMDFORCE REFPTR STATS TAKESHORT none_rows
  truth_ui.py      UIFRAME UISHOT ui_rows, XYDOTS xy_rows, SPAN3EVENT span_rows
  truth_gen.py     GENTABLE GENBURST GENMANUAL gen_rows, GENNOISE noise_rows
  truth_ser.py     SERHIT SERMISS ser_rows, SERBUS bus_rows"""
import functools
import importlib.util
import os
import pickle
import statistics
import sys

# -I drops the script dir
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
sys.path.insert(1, os.path.dirname(os.path.abspath(__file__)))
from truth_centre import centre_rows, lane_row, lane_seq_row, seg_rows   # noqa: E402
from truth_deep import deep_rows, roll_row   # noqa: E402
from truth_gen import gen_rows, noise_rows   # noqa: E402
from truth_rows import (  # noqa: E402
    APPLY_ROWS, Report, fe_code, mean_step, reload_of, ring_elements, samples_per_clock, take_phases, take_rows)
from truth_ser import bus_rows, ser_rows   # noqa: E402
from truth_status import none_rows   # noqa: E402
from truth_text import list_regs, merge_phase, scale_verdict, span, takes_differ   # noqa: E402
from truth_trig import acq_rows, tq_rows   # noqa: E402
from truth_ui import span_rows, ui_rows   # noqa: E402


def words_judge(take):
    """WORDS of one take: None = good, else what is wrong. Every list with takes: per take 2 lanes
    of n samples (DUAL, PEAK) or 1 lane of 2 n (SINGLE), n = the words the list asks for, and no
    read of an empty FIFO (replay.py underrun; None = the event bit was set before: no judgement)."""
    want = [2 * take["n"]] if take["fmt"] == "SINGLE" else [take["n"]] * 2
    got = [len(v) for v in take["lanes"]]
    if got != want:
        return "%s take of %d words: samples per lane %s, want %s" % (take["fmt"], take["n"], got, want)
    return "a FIFO read got no valid word" if take["underrun"] else None


def falls(seq, half):
    """Faults of a ramp lane: drops that are no wrap (<= half the span), rises > half (a ramp wraps only down)."""
    return sum(1 for a, b in zip(seq, seq[1:]) if 0 < a - b <= half or b - a > half)


def rates(take, reload):
    """samples per ramp code per lane (median run length unit; a code held k ramp codes = k), one
    sample per interval: SINGLE at reload 0 has two samples per clock, so only the same pair sample
    of each element counts there; at another reload every sample is an interval of its own (docs/46
    row 0x22).
    RATE: record (raw record window, no take compression): samples per ramp code = 2^sh /
    (SAMPLE_RELOAD + 1) within 1 % (an output code held k ramp codes by the gain < 1 counts as k =
    round(run / median run); first/last run excluded)."""
    got = []
    for v in take["lanes"]:
        v = v[0::2] if take["fmt"] == "SINGLE" and reload == 0 else v
        runs = []
        s = 0
        for i in range(1, len(v) + 1):
            if i == len(v) or v[i] != v[i - 1]:
                runs.append(i - s)
                s = i
        runs = runs[1:-1]
        med = statistics.median(runs)
        codes = sum(max(1, round(r / med)) for r in runs)
        got.append(sum(runs) / codes)
    return got


def merge_judge(d):
    """MERGE of one record_single* pickle: (ok, detail). A SINGLE take (record_single: ramp bofs 64)
    is one lane, CH1 merged (a, b, a, b per element). Pair phase per take: sample 0 = pair sample a
    (phase 0) or b (phase 1): the window starts at 2 x take_ref + lane + win_offset (docs/47 section
    7.3), so either is legal and lane is in no register; the phase = the sign of the median
    non-wrapping pair difference (b - a = +bofs x gain); a phase-1 take is judged from sample 1.
    Then b - a within 2 codes of its median except at a wrap. WEAK: an a / b swap inside every
    element reads as phase 1 here (sh 3: one ramp code spans several elements), so MERGE does not
    tell the pair order; that check is the LANESEQ row (sh 0, every sample against the a, b model),
    the trigger-lane placement the LANE row's."""
    bofs = d["stim"].get("bofs", 0)
    bad, good = [], []
    w = list_regs(d["list"])
    # the b - a of one ramp code through the front end (fe_code): the median of the pairs inside a
    # ramp period must equal it (+-3 codes: gain / clamp rounding); a lost group b (all = a) reads 0
    pairs = [(fe_code(w, "a", u - 128), fe_code(w, "b", u - 128 + bofs))
             for u in range(256) if -128 <= u - 128 + bofs <= 127]
    model = [None if None in p else p[1] - p[0] for p in pairs]
    expect = statistics.median(model) if model and None not in model else None
    for k, tl in enumerate(t["lanes"] for t in d["takes"]):
        ph = merge_phase(tl[0])
        v = tl[0][ph:]
        # b - a has two groups: pairs inside one ramp period and pairs whose b sample has wrapped.
        # Each group is judged against its own median (one median over both can fall on the edge
        # value of a group: depends on the window start)
        ab = [b - a for a, b in zip(v[0::2], v[1::2])]
        half = span(tl[0]) / 2
        groups = [g for g in ([x for x in ab if abs(x) <= half], [x for x in ab if abs(x) > half]) if g]
        med = statistics.median(groups[0]) if groups else 0
        nb = sum(1 for g, m in [(g, statistics.median(g)) for g in groups] for x in g if abs(x - m) > 2)
        if len(tl) != 1 or nb or not bofs or (expect is not None and abs(med - expect) > 3):
            bad.append("t%d lanes %d (want 1), phase %d, b-a median %s (want %s +-3), off %d"
                       % (k, len(tl), ph, med, expect, nb))
        good.append("t%d phase %d b-a median %s" % (k, ph, med))
    return not bad, "; ".join(bad) if bad else "one lane = a,b merged: " + ", ".join(good)


def extent_judge(take, r):
    """EXTENT of one take made with the rows r (take_rows): (fault or None, text). Every take
    outside roll (docs/47 sections 3, 4, docs/46 rows 0x16 / 0x18 / 0x1B; the APPLY rows as the last
    APPLY event before the take left them): take_triggered (0x5D [15]) = 1; elements after the
    trigger element, take_len - 1 - (take_ref - take_start) modulo the ring, = post exactly;
    elements before it >= pre, or the ring full when pre + post + 1 is more than it holds (65536 >>
    ring_log2 bytes, 2 per element, PEAK 4). A deep record under a stop request may be cut: only 1
    <= take_len <= ring there."""
    ring = ring_elements(r[0x1B], take["fmt"])
    before = (take["take_ref"] - take["take_start"]) % ring
    after = take["take_len"] - 1 - before
    pre, post = r[0x16], r[0x18]
    text = "%d + trigger + %d of %d (pre %d post %d)" % (before, after, ring, pre, post)
    if not 1 <= take["take_len"] <= ring:
        return "take_len %d, ring %d" % (take["take_len"], ring), text
    # a deep record, cut by the stop request: any part of it is legal
    if r["stop"] and r[0x1B] == 0:
        return None, "cut deep record, %d of %d" % (take["take_len"], ring)
    if not take["triggered"]:
        return "not triggered", text
    if after != post or (before < pre if pre + post + 1 <= ring else take["take_len"] != ring):
        return text, text
    return None, text


def fresh_row(report, name, d):
    """FRESH: the lists without a TRIG row (acq_*, lane_single_*, record_single*, trig_*,
    boot_full): no take is the record of the take before it (takes_differ)."""
    n = len(d["takes"])
    again = [k for k in range(1, n) if not takes_differ(d, ring_elements, samples_per_clock, k)]
    report.row("FRESH", name, n > 1 and not again,
        "%d takes, the record of the take before: %s" % (n, again or "none"))


def mono_row(report, name, lv):
    """MONO of the lanes lv of every take: every lane follows the rising ramp: pair maxima and pair
    minima never fall except at a ramp wrap (a drop > half the lane's code span), and no rise > half
    the span; a sample = signed 8-bit code. A lane = the samples of one channel in time order
    (replay.py split_words): DUAL and PEAK two lanes with one sample per FIFO word each, SINGLE one
    lane with two samples per word (docs/47 section 7.3)."""
    bad = []
    for k, tl in enumerate(lv):
        for li, v in enumerate(tl):
            n = falls(v[0::2], span(v) / 2) + falls(v[1::2], span(v) / 2)
            if n:
                bad.append("t%d l%d %d" % (k, li, n))
            elif name == "zip" and span(v) == 0:      # zip steps ramp codes: no flat lane
                bad.append("t%d l%d flat" % (k, li))
    report.row("MONO", name, not bad, "falls " + (", ".join(bad) if bad else "0"))


def order_row(report, name, d, lv):
    """ORDER of the lanes lv of every take: PEAK lists: every pair of a ZIP take is (max, min)
    (first >= second), pairs that straddle a wrap excluded; the raw PASS take 1 of centre_peak_zip:
    every element of both lanes = (min, max) of the ramp over its interval (docs/47 section 2:
    minimum first) at one phase (take_phases), so a record without peak detection fails."""
    bad = []
    raw = name.startswith("centre_")      # take 1 = raw PASS take: the ramp model
    for k, tl in enumerate(lv[:1] if raw else lv):
        for li, v in enumerate(tl):
            half = span(v) / 2
            prs = [(a, b) for a, b in zip(v[0::2], v[1::2]) if abs(a - b) <= half]
            nb = sum(1 for a, b in prs if a < b)
            if nb:
                bad.append("t%d l%d %d/%d min-first" % (k, li, nb, len(prs)))
    fit = take_phases(d, 1)[:2] if raw and len(lv) == 2 else ("takes %d (want 2)" % len(lv) if raw else None, "")
    report.row("ORDER", name, not bad and not fit[0], "out-of-order pairs " + (", ".join(bad) if bad else "0")
        + ("; t1 (min, max) of the ramp model: %s" % (fit[0] or fit[1]) if raw else ""))


def trig_row(report, name, d, lv):
    """TRIG of the lanes lv of every take: triggered, not free-running: take 0 = take 1 within 1
    code + one sample's mean step (sampling phase) on the 9 pairs around the record centre (the
    takes start at different ramp phases, so equality needs the level trigger; take 1 = a new
    record, takes_differ); single_fast (ramp sh 3, list header '# ramp sh 3') also needs a moving
    ramp there (centre pair span > 0). Lists with a '# ramp bofs' header: n/a (INFO)."""
    cen = len(lv[0][0]) // 2 & ~1
    # a sample next to a wrap (same-lane step > 128 into or out of it, in either take) is not
    # comparable at sub-element phase (e.g. take 1 four codes after take 0, inside tol, but the wrap
    # between them: -77 wrapped vs 119 clipped);
    # >= 8 compared samples per lane
    def wrap_at(v, i):
        return any(abs(v[j] - v[j - 2]) > 128 for j in (i, i + 2) if 2 <= j < len(v))
    cmp_w = [[(a, b) for i, (a, b) in enumerate(zip(x, y)) if cen - 8 <= i < cen + 10 and not wrap_at(x, i)
              and not wrap_at(y, i)] for x, y in zip(lv[0], lv[1])]
    diffs = [max((abs(a - b) for a, b in c), default=9999) if len(c) >= 8 else 9999 for c in cmp_w]
    moving = [abs(v[cen] - v[cen + 1]) for v in lv[0][:1]]
    need_move, new = name == "single_fast", takes_differ(d, ring_elements, samples_per_clock)
    # + one element of trigger-to-sample phase
    tol = 1 + int(max(mean_step(v[0::2]) for v in lv[0]))
    ok = max(diffs) <= tol and (not need_move or moving[0] > 0) and new
    report.row("TRIG", name, ok, "take0-take1 max |diff| per lane %s (tol %d) around sample %d%s%s"
        % (diffs, tol, cen, " centre pair span %d" % moving[0] if need_move else "",
           "" if new else "; take 1 = the record of take 0"))


def apply_row(report, d):
    """APPLY of the k2_noarm pickle (docs/46 section 4 row 0x10): APPLY writes without ARM keep the
    running records old (take 2), the next ARM applies (take 3)"""
    parts = d["list"].split("\nT ")                # list text before take i = parts[0..i]
    ok, det = len(d["takes"]) == 3, []
    for i in (1, 2):
        if not ok:
            break
        # APPLY contract: the reload as of the last ARM (0x10) before take i
        pre = "\nT ".join(parts[:i + 1])
        if pre.rfind("\nW 10 ") < 0:
            ok = False
            det.append("no ARM before take %d" % (i + 1))
            break
        reload = reload_of(pre[:pre.rfind("\nW 10 ")])
        want = (1 << d["stim"]["sh"]) / (reload + 1)
        got = rates(d["takes"][i], reload)
        ok = ok and all(abs(g / want - 1) <= 0.01 for g in got)
        det.append("take %d %s want %.3f" % (i + 1, ", ".join("%.3f" % g for g in got), want))
    report.row("APPLY", "k2_noarm", ok, "; ".join(det) or "takes %d != 3" % len(d["takes"]))


def judge(dd):
    """prints the rows of every pickle in the directory dd and the VERDICT line; True = all PASS"""
    load, report = {}, Report()
    for f in sorted(os.listdir(dd)):
        if f.endswith(".pkl"):
            with open(os.path.join(dd, f), "rb") as fh:
                load[f[:-4]] = dict(pickle.load(fh), dir=dd)
    for a, want, got in regmap_check():
        report.row("REGMAP", "regmap_v3", False, "literal 0x%02X judged as %s, regmap_v3 row %s" % (a, want, got))
    tops = sorted({d.get("top_sha") or "unknown" for d in load.values()})    # replayed top(s)
    for name in [n for n, d in load.items() if any(t is None for t in d["takes"])]:
        report.row("TAKES", name, False, "BAD take in pickle")    # no row below reads a list without takes
        del load[name]
    for name, d in load.items():
        if d["takes"]:
            bad = ["t%d: %s" % (k, w) for k, w in enumerate(words_judge(t) for t in d["takes"]) if w]
            report.row("WORDS", name, not bad, "; ".join(bad) or "%d takes, %d words" % (len(d["takes"]), sum(t["n"] for t in d["takes"])))
            if bad:
                continue                          # the rows below index the lanes by the format
            ext = [extent_judge(t, r) for t, r in zip(d["takes"], take_rows(d["list"])) if not r[0x13] & 1]
            if ext:
                report.row("EXTENT", name, all(w is None for w, _ in ext), "; ".join("%s%s" % ("BAD " if w else "", w or s)
                                                                             for w, s in ext))
        if skip_reason("generic", name, d["stim"]):
            continue
        peak = any(ln.split()[:3] == ["W", "23", "0001"] for ln in d["list"].splitlines())
        lv = [t["lanes"] for t in d["takes"]]
        if name != "single":                      # single (tb 3, sh 11): ramp flat over the record
            mono_row(report, name, lv)
        if peak:
            order_row(report, name, d, lv)
        why = skip_reason("trig", name, d["stim"])
        if why:
            if why.startswith("INFO "):
                print("INFO TRIG %s n/a: %s" % (name, why[5:]))
            continue
        trig_row(report, name, d, lv)
    if "boot" in load:
        ref = [mean_step(v) for v in load["boot"]["takes"][0]["lanes"]]
        for name in ("peak", "deep", "hpos", "zip"):
            if name in load:
                report.row("SCALE", name, *scale_verdict(name, load[name], ref, mean_step, take_phases))
    # SINGLE: one lane = CH1 merged a, b, a, b (b = ramp + bofs)
    for sname in ("record_single", "record_single_full"):
        if sname in load:
            ok, det = merge_judge(load[sname])
            report.row("MERGE", sname, ok, det)
    for name in ("record", "record_single", "record_single_full"):
        if name not in load:
            continue
        d = load[name]
        want = (1 << d["stim"]["sh"]) / (reload_of(d["list"]) + 1)
        got = rates(d["takes"][0], reload_of(d["list"]))
        report.row("RATE", name, all(abs(g / want - 1) <= 0.01 for g in got),
            "samples/ramp code %s want %.3f" % (", ".join("%.3f" % g for g in got), want))
    if "k2_noarm" in load:
        apply_row(report, load["k2_noarm"])
    if "roll" in load:
        roll_row(report, load["roll"])
    for family in FAMILIES:                       # in table order; the lists of a family by name
        for name in sorted(load):
            rows = next((fn for prefix, fn in family if name.startswith(prefix)), None)
            if rows:
                rows(report, name, load[name], load)
    if any(n.startswith("lane_") for n in load):
        lane_row(report, load)
        lane_seq_row(report, load)
    p, n = sum(report.results), len(report.results)
    ok = p == n > 0
    print("VERDICT v3stim-truth %s rows=%d/%d top=%s" % ("PASS" if ok else "FAIL", p, n, ",".join(tops) or "unknown"))
    return ok


def alone(rows):
    """a rows(report, name, pickle) function as an entry of FAMILIES, which also hands over all pickles"""
    return lambda report, name, d, load: rows(report, name, d)


# The per-list row families (judge(), after the generic rows). A family = (list name prefix,
# rows(report, name, pickle, all pickles)) pairs: a list takes the first pair that matches. The roll list
# (ROLL) and the lane_ pair (LANE / LANESEQ, both lists at once) are judged apart.
FAMILIES = (
    (("centre_", lambda report, name, d, load: centre_rows(report, name, d, load.get("centre_dual_zip"))),),
    (("seg_", alone(seg_rows)),),
    (("deep32", alone(deep_rows)), ("deep64", alone(deep_rows))),
    (("trig_", alone(tq_rows)),),
    (("acq_", alone(acq_rows)),),
    (("row_gen_noise", alone(noise_rows)), ("row_gen_", alone(gen_rows)), ("row_span3", alone(span_rows)),
     ("row_", alone(none_rows))),
    (("ui_", alone(ui_rows)),),
    (("boot_full", alone(ui_rows)),),       # UIFRAME: the one captured frame of the boot list
    *(((name, alone(fresh_row)),) for name in ("acq_", "lane_single", "record_single", "trig_", "boot_full")),
    (("ser_can", alone(bus_rows)), ("ser_i2c", alone(bus_rows)), ("ser_spi", alone(bus_rows)), ("ser_", alone(ser_rows))),
)

# list prefixes that get no generic rows (their family rows only)
OWN_ONLY = ("trig_", "acq_", "row_", "lane_", "ui_", "ser_", "boot_full")

# The generic-row skips of judge() in one table: (stage, match, pattern, reason). stage "generic" =
# no MONO / ORDER / TRIG rows at all; stage "trig" = MONO / ORDER yes, TRIG pair row no. match:
# "name" = the list name is one of the patterns, "prefix" = it starts with one, "bofs" = the list's
# '# ramp bofs' stimulus is non-zero. A reason starting 'INFO ' is printed ('INFO TRIG <name> n/a:
# ...', %(bofs)d = the stimulus bofs); the others skip silently.
JUDGE_SKIPS = (
    ("generic", "name", ("roll",), "own rows only (ROLL)"),
    ("generic", "prefix", OWN_ONLY, "own rows only (FAMILIES, LANE / LANESEQ)"),
    ("generic", "name", ("deep32", "deep64"), "own row only (DEEP: both takes against the ramp model)"),
    ("trig", "prefix", ("centre_", "seg_"), "take 0 = display window, take 1 = raw record window: no TRIG pair "
                                            "(TRIGPOS / CENTRE / SEG* rows)"),
    # merged CH1 = a, b, a, b of two ramps bofs codes apart -> over ~1/4 of each ramp period one of
    # a/b is below the trigger low level and the other above the high level, so the trigger legally
    # fires as soon as it is armed (record_single_full: t0 a=-47 b=15, t1 a=98 b=-81 at the trigger
    # element). Not a TRIG list.
    ("trig", "bofs", (), "INFO bofs %(bofs)d stimulus straddles the trigger band (MERGE list)"),
)


def skip_reason(stage, name, stim):
    """The JUDGE_SKIPS reason (text) when the list `name` with stimulus dict `stim` is skipped at `stage`, else None."""
    for st, match, pats, why in JUDGE_SKIPS:
        if st == stage and (name in pats if match == "name" else name.startswith(pats) if match == "prefix"
                            else bool(stim.get("bofs", 0))):
            return why % {"bofs": stim.get("bofs", 0)}
    return None


# Register addresses judged as literals (list rows 'W aa vvvv', pickle reads r["reg"], fe_code /
# tq_window / gen rows): the judge stays an independent oracle (no address imported from the RTL
# map), but regmap_check() asserts at every judge() that each literal still names this row in
# fpga/hds307s/regmap_v3.py V3: a moved row = a REGMAP FAIL row instead of a judge reading the wrong
# register. _b rows = the CH2 / lane b copy (address + 1 in fe_code).
REG_ROWS = {
    0x01: "overlay_data", 0x03: "overlay_ptr", 0x0E: "status", 0x0F: "events", 0x10: "cmd_arm", 0x12: "run", 0x13: "roll", 0x14: "stop_req", 0x16: "pre",
    0x18: "post", 0x1A: "sequence", 0x1B: "ring_log2", 0x1C: "seg_count", 0x20: "sample_reload_lo", 0x21: "sample_reload_hi", 0x22: "interleave",
    0x23: "peak", 0x24: "adc_ofs_a", 0x25: "adc_ofs_b", 0x26: "over_thr_a", 0x27: "over_thr_b", 0x28: "under_thr_a",
    0x29: "under_thr_b", 0x2A: "clamp_vals_a", 0x2B: "clamp_vals_b", 0x2C: "gain_a", 0x2D: "gain_b",
    0x31: "trig_source", 0x32: "trig_slope", 0x34: "trig_level_mode", 0x35: "trig_hi_ch1", 0x36: "trig_lo_ch1",
    0x37: "trig_hi_ch2", 0x38: "trig_lo_ch2", 0x40: "ser_pattern_0", 0x41: "ser_pattern_1", 0x42: "ser_pattern_2",
    0x43: "ser_pattern_3", 0x44: "ser_mask_0", 0x45: "ser_mask_1", 0x46: "ser_mask_2", 0x47: "ser_mask_3", 0x48: "ser_cfg",
    0x39: "trig_time_lo", 0x3A: "trig_time_hi",
    0x3B: "trig_holdoff_lo", 0x3C: "trig_holdoff_hi", 0x3D: "trig_mean_ch1", 0x3E: "trig_mean_ch2", 0x3F: "trig_type",
    0x53: "seg_sel", 0x54: "seg_time_lo", 0x55: "seg_time_mid", 0x56: "seg_time_hi",
    0x50: "win_offset", 0x51: "zip_m1", 0x52: "win_words", 0x58: "cmd_take", 0x5A: "take_len", 0x5B: "cmd_rewindow",
    0x5C: "take_start", 0x5D: "take_ref", 0x5E: "record_fifo", 0x63: "shot_fifo", 0x80: "gen_on", 0x84: "gen_phase_lo",
    0x85: "gen_phase_mid", 0x86: "gen_phase_hi", 0x87: "gen_mode", 0x88: "gen_gain", 0x8A: "gen_burst_count",
    0x8D: "cmd_gen_restart", 0xA8: "cmd_gen_apply", 0xA9: "cmd_gen_burst",
    0x8B: "gen_burst_period_lo", 0x8C: "gen_burst_period_hi", 0x8E: "gen_data", 0x8F: "gen_offset",
    0xA0: "ch_enable", 0xA1: "fe_ch1", 0xA2: "fe_ch2", 0xD0: "xy_on", 0xD1: "xy_off_ch1", 0xD2: "xy_scale_ch1", 0xD3: "xy_pos_ch1",
    0xD4: "xy_off_ch2", 0xD5: "xy_scale_ch2", 0xD6: "xy_pos_ch2",
}


@functools.lru_cache(maxsize=1)
def regmap_v3():
    """fpga/hds307s/regmap_v3.py, loaded by path: no package import, the judge runs anywhere"""
    path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "hds307s", "regmap_v3.py")
    spec = importlib.util.spec_from_file_location("truth_regmap_v3", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def regmap_check(rows=None):
    """[(address, expected row, regmap_v3 row)] of every REG_ROWS literal whose regmap_v3.V3 row name differs, and of every
    address that is an APPLY row in only one of APPLY_ROWS and regmap_v3.APPLY"""
    rm = regmap_v3()
    return [(a, n, rm.V3.get(a, ("absent",))[0]) for a, n in sorted((rows or REG_ROWS).items())
            if rm.V3.get(a, ("absent",))[0] != n] + [
        (a, "APPLY row %s" % (a in APPLY_ROWS), "%s, APPLY row %s" % (rm.V3.get(a, ("absent",))[0], a in rm.APPLY))
        for a in sorted(set(APPLY_ROWS) ^ set(rm.APPLY))]


if __name__ == "__main__":
    if sys.argv[1:2] == ["--selftest"]:
        import tempfile
        import truth_selftest
        with tempfile.TemporaryDirectory() as tmp:
            sys.exit(0 if truth_selftest.selftest(tmp) else 1)
    sys.exit(0 if judge(sys.argv[1] if len(sys.argv) > 1 else "fpga/build/v3stim/v3") else 1)
