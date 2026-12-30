"""The rows of truth.py for the lists with a raw take across the trigger: centre_* (TRIGPOS,
CENTRE), seg_* (SEGCOUNT, SEGPOS, SEGTIME, SEGREWIN) and lane_single_* (LANE, LANESEQ)."""
from signs import s16, s8
from truth_fit import zip_wraps
from truth_rows import fe_code, reload_of, take_rows, trigger_index
from truth_text import lane_unit, list_regs, rewindow_offset, seg_headers, seg_reads, seg_wrap_pos, span


def centre_headers(text):
    """tests.rs centre_* list headers: '# centre mode M ratio R win_len N tb T', '# centre target
    C'; single = W 22 0001, peak = W 23 0001"""
    h = dict(single=False, peak=False)
    for ln in text.splitlines():
        p = ln.split()
        if p[:3] == ["#", "centre", "target"]:
            h["target"] = None if p[3] == "none" else float(p[3])
        elif p[:2] == ["#", "centre"]:
            kv = dict(zip(p[2::2], p[3::2]))
            h.update(mode=kv["mode"], ratio=int(kv["ratio"]), win_len=int(kv["win_len"]))
        elif p[:3] == ["W", "22", "0001"]:
            h["single"] = True
        elif p[:3] == ["W", "23", "0001"]:
            h["peak"] = True
    return h


# mcu/scope-core/src/trig_align.rs SPARE: the INTERP source take starts 3 + SPARE samples before
# win_start
INTERP_SPARE = 4


def wrap_column(v, h):
    """column (0..300) of the ramp wrap in a display take lane, None = no wrap (CENTRE,
    centre_rows)"""
    half, n = span(v) / 2, len(v)
    if h["mode"] == "zip":
        wraps = zip_wraps(v)
        return wraps[0] * 300 / (n / 2) if wraps else None
    for i in range(1, n):
        if v[i] - v[i - 1] < -half:
            return i * 300 / n if h["mode"] == "pass" else (i - 3 - INTERP_SPARE) * h["ratio"] * 300 / h["win_len"]
    return None


def centre_rows(report, name, d, ref=None):
    """TRIGPOS and CENTRE of one centre_* list; ref = the centre_dual_zip pickle (lane floors).
    TRIGPOS: centre_* lists (tests.rs: falling trigger on the default ramp, Normal sweep; MONO, no
    TRIG): take 1 = PASS window of raw samples across the trigger; the trigger sample is sample
    -win_offset of the window (row 0x50 as the take copied it, docs/developer/47-record-contract.md, "Window
    and FIFO"; every format). Per lane the single step below -half span at index w: w + 1 =
    -win_offset exactly: tolerance 0 for DUAL, SINGLE (W 22 0001) and PEAK (W 23 0001), so a take
    shifted by one sample fails; only the CENTRE column below keeps its wider tolerance. PEAK
    (centre_peak_zip): the (min, max) pair holding the wrap reads (bottom, top), so the take drops
    into it and out of it again: up to two drops within 2 samples, the first one counts. CENTRE:
    centre_* lists: the wrap column in take 0 (header '# centre mode M ratio R win_len N'): ZIP =
    the first (max, min) pair with max - min > half span or whose min lies more than half span below
    the previous pair's max (the wrap on a pair boundary), column = pair x 300 / (n / 2); PASS =
    first point after the drop, point x 300 / n; INTERP (take 0 = the interp_source PASS take) =
    (index - 3 - SPARE) x ratio x 300 / win_len. Target column 150 (centre_hpos: h_pos +2 div =
    trigger 2 div right of the centre, mcu Window::at, = 200) within max(1 column, 1 sample in
    columns; SINGLE and PEAK 2 samples). centre_peak_zip = the fw's PEAK start (falling, Normal, K4,
    500 us/div: ramp period ~2097 samples < the 3000-sample display take, whose first wrap is the
    trigger one). centre_hpos_min / centre_hpos_max (DUAL, tb 13 = zip 10, h_pos at the two ends of
    its range: post the smallest / pre 0): the same TRIGPOS rule on a PASS take whose window stays
    inside the record, with the extra headers '# centre target C|none' (the trigger marker column of
    the display take, mcu Window::at; none = the trigger lies outside the shown window: then no
    CENTRE row, an INFO line instead) and '# hpos ..' (information). TRIGPOS with win_offset 0 (max:
    the trigger is the take's first sample): no wrap in the take, and the lane floor (take minimum)
    within one code of the floor of take 1 of centre_dual_zip (post-wrap bottom, same front end);
    Weak point: that only bounds the trigger to within ~1 code (~40 samples) after the wrap. The
    lengths are the EXTENT row's."""
    h = centre_headers(d["list"])
    if "mode" not in h or len(d["takes"]) != 2:
        report.row("TRIGPOS", name, False, "headers %s, takes %d (want 2)" % (sorted(h), len(d["takes"])))
        report.row("CENTRE", name, False, "headers %s, takes %d (want 2)" % (sorted(h), len(d["takes"])))
        return
    t, k = trigger_index(take_rows(d["list"])[1]), 2 if h["single"] or h["peak"] else 1
    floors = [min(v) for v in ref["takes"][1]["lanes"]] if ref and len(ref["takes"]) == 2 else None
    ok, got = True, []
    for li, v in enumerate(d["takes"][1]["lanes"]):
        w = [i for i in range(len(v) - 1) if v[i + 1] - v[i] < -span(v) / 2]
        # into and out of the (bottom, top) wrap pair
        if h["peak"] and len(w) == 2 and w[1] - w[0] <= 2:
            w = w[:1]
        # trigger = the take's first sample: no wrap in it, its floor = the post-wrap floor of the
        # ramp
        if t == 0:
            if floors is None or w:
                ok = False
                got.append("l%d %d wraps, %s" % (li, len(w), "no centre_dual_zip floor" if floors is None else "want 0"))
                continue
            dv = abs(min(v) - floors[li])
            ok = ok and dv <= lane_unit(v)
            got.append("l%d floor %+d codes off centre_dual_zip" % (li, min(v) - floors[li]))
            continue
        if len(w) != 1:
            ok = False
            got.append("l%d %d wraps" % (li, len(w)))
            continue
        pos = w[0] + 1
        ok = ok and pos == t
        got.append("l%d wrap at sample %d (%+d)" % (li, pos, pos - t))
    report.row("TRIGPOS", name, ok, "trigger = window sample %d: %s (tol 0)" % (t, ", ".join(got)))
    n = len(d["takes"][0]["lanes"][0])
    span_samples = {"zip": n / 2 * h["ratio"], "pass": n, "interp": h["win_len"] / h["ratio"]}[h["mode"]]
    tol = max(1.0, k * 300 / span_samples)
    target = h["target"] if "target" in h else 200 if name == "centre_hpos" else 150
    if target is None:
        print("INFO CENTRE %s n/a: the trigger lies outside the shown window (header '# centre target none')" % name)
        return
    cols = [wrap_column(v, h) for v in d["takes"][0]["lanes"]]
    ok = all(c is not None and abs(c - target) <= tol for c in cols)
    report.row("CENTRE", name, ok, "%s %s: wrap column %s, target %d (tol %.2f)"
        % (h["mode"], "PEAK" if h["peak"] else "SINGLE" if h["single"] else "DUAL", ["no wrap" if c is None else "%.2f" % c for c in cols],
           target, tol))


# default ramp period in core clocks (cosim_top.v (rca >> 11)[7:0], sh 11)
SEG_PERIOD = 1 << 19
TAKE_READY = 0x10             # STATUS 0x0E bit 4 take_ready


def seg_rows(report, name, d):
    """segment lists (tests.rs v3stim_scenarios seg_*: K4, falling, Normal, PASS centre list +
    Segments): CENTRE / TRIGPOS of the two fill takes (centre_rows; run-mode takes answer the next
    or the unread finished segment); SEGCOUNT the SEG_COUNT read after the sequence wait =
    2^ring_log2 = the header '# seg segments N', row sequence 1; SEGPOS every hold take of a segment
    (sels header; the take gets ring seg_sel, docs/developer/46-register-map.md row 0x53) has its ramp wrap at
    sample -win_offset exactly (tolerance 0, DUAL, SINGLE and PEAK), i.e. a written, triggered
    record at the segment's ring position (an unwritten segment = flat, no wrap); weak point: the
    ramp is periodic, so segment k's record equals any other's within the sampling phase, a wrong
    but written segment passes SEGPOS; SEGTIME separates them: SEGTIME the 40-bit SEG_TIME (0x54 lo,
    0x55 mid, 0x56 hi [7:0]), copied at the write of SEG_SEL k (docs/developer/47-record-contract.md, "When a
    row takes effect"; the list writes 0x53 before each three reads): k = 0 reads 0; else a whole
    number m of ramp periods (every segment triggers on a ramp wrap, the falling level crossing)
    within 2 sample intervals (2 x (SAMPLE_RELOAD + 1) clocks: each trigger lands on the first
    sample after its wrap; a SINGLE element = 2 samples), m >= k, m strictly increasing with k
    (segments fill in order, one trigger each); SEGREWIN (header '# seg rewindow off O len L', O in
    samples, L in FIFO words): the raw claim's STATUS read has take_ready, the STATUS read after the
    0x5B write has it again, the win_offset at 0x5B is O above the last hold take's, and the L words
    popped after the re-window equal the last hold take from sample O on (the same segment record,
    no new take)."""
    h, hc = seg_headers(d["list"]), centre_headers(d["list"])
    tk, sels = d["takes"], h.get("sels", [])
    rows = take_rows(d["list"])
    if "segments" not in h or not sels or len(tk) != 2 + len(sels):
        report.row("SEGCOUNT", name, False, "headers %s, takes %d (want 2 + %d hold takes)" % (sorted(h), len(tk), len(sels)))
        return
    centre_rows(report, name, dict(d, takes=tk[:2]))
    rd = seg_reads(d)
    cnt = [r["value"] for r in rd if r["reg"] == 0x1C]
    rings = {1 << r[0x1B] if r[0x1A] & 1 else 0 for r in rows}       # 0 = no sequence
    report.row("SEGCOUNT", name, cnt == [h["segments"]] and rings == {h["segments"]},
        "SEG_COUNT reads %s, rings of the sequence %s, want [%d]" % (cnt, sorted(rings), h["segments"]))
    ok, got = True, []
    for j, sel in enumerate(sels):
        t = trigger_index(rows[2 + j])
        pos = [seg_wrap_pos(v, hc["peak"]) for v in tk[2 + j]["lanes"]]
        ok = ok and all(p is not None and p == t for p in pos)
        got.append("seg %d %s" % (sel, ["no single wrap" if p is None else "%+d" % (p - t) for p in pos]))
    report.row("SEGPOS", name, ok, "wrap minus trigger sample (tol 0): %s" % "; ".join(got))
    tol = 2 * (reload_of(d["list"]) + 1)
    tri = [r for r in rd if r["reg"] in (0x54, 0x55, 0x56)]
    ok, got, ms = len(tri) == 3 * len(sels) and len(tri) > 0, [], {}
    for i in range(0, len(tri) - 2, 3):
        lo, mid, hi = tri[i:i + 3]
        sel = lo["sel"]
        if [lo["reg"], mid["reg"], hi["reg"]] != [0x54, 0x55, 0x56] or not (lo["sel"] == mid["sel"] == hi["sel"]):
            ok = False
            got.append("bad read triple at %d" % i)
            continue
        val = (hi["value"] & 0xFF) << 32 | mid["value"] << 16 | lo["value"]
        m = round(val / SEG_PERIOD)
        res = val - m * SEG_PERIOD
        good = val == 0 if sel == 0 else (abs(res) <= tol and m >= sel)
        ok = ok and good
        ms[sel] = m
        got.append("seg %d %d clocks = %d periods %+d" % (sel, val, m, res))
    order = [ms[s] for s in sorted(ms)]
    if any(b <= a for a, b in zip(order, order[1:])):
        ok = False
        got.append("periods not increasing with the segment")
    report.row("SEGTIME", name, ok, "tol %d clocks: %s" % (tol, "; ".join(got)))
    if "rw_off" in h:
        after = [r for r in rd if r["after_takes"] == len(tk)]
        st = [r["value"] for r in after if r["reg"] == 0x0E]
        words = [r["value"] for r in after if r["reg"] == 0x5E]
        o, n, single = h["rw_off"], h["rw_len"], tk[-1]["fmt"] == "SINGLE"
        pops = [s8(w >> 8 * b) for w in words for b in (0, 1)] if single else None
        # docs/developer/47-record-contract.md, "Window and FIFO"
        pops = [pops] if single else [[s8(w) for w in words], [s8(w >> 8) for w in words]]
        want = [v[o:o + (2 * n if single else n)] for v in tk[-1]["lanes"]]
        moved = s16(rewindow_offset(d["list"]) - rows[-1][0x50])
        ok = len(st) == 2 and all(x & TAKE_READY for x in st) and moved == o and pops == want and len(words) == n > 0
        report.row("SEGREWIN", name, ok, "STATUS %s; win_offset moved by %d; %d re-window words %s the last hold take from sample %d on"
            % (["0x%04x" % x for x in st], moved, len(words),
               "equal" if pops == want else "differ from (%s vs %s)" % (pops, want), o))


# (list, ramp bofs) = pair sample 0 / 1
LANE_LISTS = (("lane_single_s0", 0), ("lane_single_s1", 1))


def lane_drop(v, near):
    """window index of the first sample after a wrap drop (step below -half span) nearest `near`;
    None = no drop"""
    half = span(v) / 2
    ds = [i + 1 for i in range(len(v) - 1) if v[i + 1] - v[i] < -half]
    return min(ds, key=lambda i: abs(i - near)) if ds else None


def lane_row(report, load):
    """LANE: lane_single_s0 / lane_single_s1 (tests.rs: SINGLE 250 MSa/s K4, CH1 falling, Normal;
    ramp sh 0, s1 '# ramp bofs 1' = the merged a, b stream of s0 one sample earlier, so the wrap
    edge falls on pair sample 0 (group a) in s0 and on pair sample 1 (group b) in s1, trigger.py
    stage 1): both lists write the same registers, 2 PASS takes across the trigger each. Trigger
    sample = 2 x take_ref + lane (docs/developer/47-record-contract.md, "Window and FIFO"), so the first
    sample after the wrap drop (step below -half span) is sample -win_offset of the window in all 4
    (2 lists x 2 takes; all 4 equal but off by one = FAIL), whatever its pair position. A read-out
    that places the window from the trigger element only (no lane) reads the s1 edge one index
    later: FAIL."""
    det, pos = [], []
    for name, bofs in LANE_LISTS:
        d = load.get(name)
        if d is None or any(t is None for t in d["takes"]) or len(d["takes"]) != 2:
            det.append("%s missing / BAD take" % name)
            pos.append(None)
            continue
        if d["stim"].get("sh") != 0 or d["stim"].get("bofs", 0) != bofs:
            det.append("%s stimulus sh %s bofs %s (want sh 0 bofs %d)" % (name, d["stim"].get("sh"), d["stim"].get("bofs"), bofs))
            pos.append(None)
            continue
        near = [trigger_index(r) for r in take_rows(d["list"])]
        ps = [lane_drop(v, i) for take, i in zip(d["takes"], near) for v in take["lanes"]]
        pos += list(zip(ps, near)) if len(ps) == len(near) else [None]      # one lane per take
        det.append("%s %s (trigger sample at %s)" % (name, ps, near))
    # every edge at its own take's -win_offset (one common index alone would pass a window shifted
    # in all 4)
    ok = bool(pos) and all(x is not None and x[0] == x[1] for x in pos)
    report.row("LANE", "lane_single", ok, "edge index per take: " + "; ".join(det))


def lane_model(w, near, bofs, n):
    """LANESEQ (lane_seq_row): the n expected window samples of a LANE list, near = the window index
    of the trigger sample"""
    out = []
    for i in range(n):
        r = i - near - bofs
        x = ((r + bofs) // 2) % 256 - 128
        c = fe_code(w, "a" if r % 2 == 0 else "b", x)
        out.append(x if c is None else c)
    return out


def lane_seq_row(report, load):
    """LANESEQ: the same 2 lists: every sample of both takes equals the model. Merged sample r (pair
    sample a at even r, b at odd r; cosim_top.v adc a = rv, adc b = rv + bofs) carries the pad code
    x(r) = ((r + bofs) // 2) % 256 - 128; the offset is fixed by the row win_offset, not fitted:
    window sample i = r = i + win_offset - bofs, so sample -win_offset is the first sample after the
    wrap (r = -bofs, pad code -128). Scaled as the pickles are: fe_code of the list's own 0x24..0x2D
    rows for the sample's pad group (a at even r, b at odd r; a list without those rows = the pad
    code). An a / b swap inside every element or a window one sample early / late: FAIL."""
    det, ok = [], True
    for name, bofs in LANE_LISTS:
        d = load.get(name)
        if d is None or len(d["takes"]) != 2 or any(t is None for t in d["takes"]) \
                or d["stim"].get("sh") != 0 or d["stim"].get("bofs", 0) != bofs:
            det.append("%s missing / BAD take / stimulus" % name)
            ok = False
            continue
        w = list_regs(d["list"])
        part = []
        for k, (take, r) in enumerate(zip(d["takes"], take_rows(d["list"]))):
            near = trigger_index(r)
            for v in take["lanes"]:
                e = lane_model(w, near, bofs, len(v))
                bad = [i for i in range(len(v)) if v[i] != e[i]]
                if bad or not v:
                    ok = False
                    i = bad[0] if bad else 0
                    part.append("t%d %d/%d off, first sample %d got %s want %s" % (
                        k, len(bad), len(v), i, v[i:i + 4], e[i:i + 4]))
                else:
                    part.append("t%d %d samples from pair sample %s" % (k, len(v), "ab"[(-near - bofs) % 2]))
        det.append("%s: %s" % (name, ", ".join(part)))
    report.row("LANESEQ", "lane_single", ok, "; ".join(det))
