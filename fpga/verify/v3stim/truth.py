"""Stimulus-truth rows (light): judges the v3 replay pickles (fpga/build/v3stim/v3/<name>.pkl, run.sh) against the cosim ADC ramp itself
(cosim_top.v: value = (rca >> sh)[7:0], rca +1 per core clock), not against a stock or v2 stream. Rows:
  MONO   every lane follows the rising ramp: pair maxima and pair minima never fall except at a ramp wrap
         (a drop > half the lane's code span); a sample = signed 8-bit code after the front-end gain.
         A lane = the samples of one channel in time order (replay.py split_words): DUAL and PEAK two lanes with one
         sample per FIFO word each, SINGLE one lane with two samples per word (docs/47 section 7.3).
  WORDS  every list with takes: per take 2 lanes of n samples (DUAL, PEAK) or 1 lane of 2 n (SINGLE), n = the words the
         list asks for, and no read of an empty FIFO (replay.py underrun; None = the event bit was set before: no judgement).
  ORDER  PEAK lists: every pair of a ZIP take is (max, min) (first >= second), pairs that straddle a wrap excluded;
         the raw PASS take 1 of centre_peak_zip: every element of both lanes = (min, max) of the ramp over its interval
         (docs/47 section 2: minimum first) at one phase (take_phases), so a record without peak detection fails.
  SCALE  the horizontal scale is the time base only: mean code step per sample (wrap steps excluded, so the lane gain
         cancels) of peak / deep / hpos = boot (same tb) within 3 % (PEAK pair = one interval's max and min).
  RATE   record (raw record window, no take compression): samples per ramp code = 2^sh / (SAMPLE_RELOAD + 1) within 1 %
         (an output code held k ramp codes by the gain < 1 counts as k = round(run / median run); first/last run excluded).
  DEEP   deep32 / deep64 (tests.rs; not MONO / RATE / TRIG lists): the deep ring (ring_log2 0, docs/47 section 2) in DUAL,
         32768 samples per channel, and in SINGLE, 65536 samples of CH1 (reload 24: one sample per interval). Take 0 = display window
         over the record, take 1 = 2048 raw samples in its middle: every pair and every sample equals the ramp model at
         one phase per take, the same in both lanes (take_phases); in take 0 consecutive wraps lie one ramp period / zip apart
         within 1 pair (>= 2 wraps). So a record made of two parts of the ring that do not join fails. The ring positions of a
         window are not the list's choice (an element is at idx modulo the ring), so no row names a position.
         TRIGGER PHASE: the trigger sample t (trigger_index) starts at S = phase + t x I clocks
         (I = reload + 1); the event E = ramp code << sh of trigger_phases on the group a table
         (CH1; packed SINGLE records group a only): every fitting phase gives
         (S - E) mod 256 << sh in 0..I-1 (docs/47 section 7.3), both takes, DUAL and packed SINGLE, no tolerance beyond that.
  MERGE  record_single (ramp bofs 64): a SINGLE take is one lane, CH1 merged (a, b, a, b per element). Pair phase per
         take: sample 0 = pair sample a (phase 0) or b (phase 1): the window starts at 2 x take_ref + lane + win_offset
         (docs/47 section 7.3), so either is legal and lane is in no register; the phase = the sign of the median
         non-wrapping pair difference (b - a = +bofs x gain);
         a phase-1 take is judged from sample 1. Then b - a within 2 codes of its median except at a wrap. WEAK: an a / b swap
         inside every element reads as phase 1 here (sh 3: one ramp code spans several elements), so MERGE no longer
         tells the pair order; the pair-order check is the LANESEQ row (sh 0, every sample against the a, b model), the
         trigger-lane placement the LANE row's.
  TRIG   triggered, not free-running: take 0 = take 1 within 1 code + one sample's mean step (sampling phase) on the 9 pairs around the record centre (the takes
         start at different ramp phases, so equality needs the level trigger); single_fast (ramp sh 3, list header
         '# ramp sh 3') also needs a moving ramp there (centre pair span > 0). Lists with a '# ramp bofs' header: n/a (INFO).
  ROLL   roll (tests.rs; not a MONO / TRIG list: the window part before the record's oldest element is stale):
         every take is a LIVE snapshot of the endless record (docs/47 sections 3, 7.1): READY < 1 ms (it waits for no
         finish), take_triggered 0, take_ref = the position after the newest element = take_start + take_len modulo the ring;
         takes 0 -> 1: take_len grows; the STATUS read right after stop()'s writes stop_req 1, run 0 (<= 16 clocks =
         128 ns after the last) has STOPPED [0]; the two held takes 2, 3 (3 ms apart): equal take_len and data, take_len >=
         take 1; resume() = stop release: take 4 < take 2 (a new roll record), take 5 > take 4; roll 0 written without an
         APPLY event: take 6 > take 5 (same record). Data: every (max, min) pair wholly inside the record (take_len back from
         take_ref) equals the ramp model at one phase per take (take_phases), >= 5 such pairs in every take but 0 and 4 (a record
         just started). The phase of one take is not compared with the next one's.
  EXTENT every take outside roll (docs/47 sections 3, 4, docs/46 rows 0x16 / 0x18 / 0x1B; the APPLY rows as the last APPLY
         event before the take left them): take_triggered (0x5D [15]) = 1; elements after the trigger element,
         take_len - 1 - (take_ref - take_start) modulo the ring, = post exactly; elements before it >= pre, or the ring
         full when pre + post + 1 is more than it holds (65536 >> ring_log2 bytes, 2 per element, PEAK 4). A deep record
         under a stop request may be cut: only 1 <= take_len <= ring there.
  TRIGPOS centre_* lists (tests.rs: falling trigger on the default ramp, Normal sweep; MONO, no TRIG):
         take 1 = PASS window of raw samples across the trigger; the trigger sample is sample -win_offset of the window
         (row 0x50 as the take copied it, docs/47 section 7.3; every format). Per lane the single step below -half span
         at index w: w + 1 = -win_offset exactly: tolerance 0 for DUAL, SINGLE (W 22 0001) and
         PEAK (W 23 0001), so a take shifted by one sample fails; only the CENTRE column below keeps
         its wider tolerance. PEAK (centre_peak_zip): the
         (min, max) pair holding the wrap reads (bottom, top), so the take drops into it and out of it again: up to two
         drops within 2 samples, the first one counts.
  CENTRE centre_* lists: the wrap column in take 0 (header '# centre mode M ratio R win_len N'): ZIP = the first (max,
         min) pair with max - min > half span or whose min lies more than half span below the previous pair's max (the
         wrap on a pair boundary), column = pair x 300 / (n / 2); PASS = first point after the drop, point x 300 / n;
         INTERP (take 0 = the interp_source PASS take) = (index - 3 - SPARE) x ratio x 300 / win_len. Target column 150
         (centre_hpos: h_pos +2 div = trigger 2 div right of the centre, mcu Window::at, = 200) within max(1 column,
         1 sample in columns; SINGLE and PEAK 2 samples). centre_peak_zip = the fw's PEAK start (falling, Normal, K4,
         500 us/div: ramp period ~2097 samples < the 3000-sample display take, whose first wrap is the trigger one).
  centre_hpos_min / centre_hpos_max (DUAL, tb 13 = zip 10, h_pos at the two ends of its range: post the smallest / pre 0):
         the same TRIGPOS rule on a PASS take whose window stays inside the record, with the extra headers
         '# centre target C|none' (the trigger marker column of the display take, mcu
         Window::at; none = the trigger lies outside the shown window: then no CENTRE row, an INFO line instead) and
         '# hpos ..' (information). TRIGPOS with win_offset 0 (max: the trigger is the take's
         first sample): no wrap in the take, and the lane floor (take minimum)
         within one code of the floor of take 1 of centre_dual_zip (post-wrap bottom, same front end); WEAK: that only
         bounds the trigger to within ~1 code (~40 samples) after the wrap. The lengths are the EXTENT row's.
  SEG*   seg_dual / seg_single (tests.rs: segmented K4 DUAL 8 / SINGLE 4 segments, PASS centre list): CENTRE
         + TRIGPOS of the fill takes, SEGCOUNT, SEGPOS per hold take of a segment, SEGTIME (whole ramp periods, increasing),
         SEGREWIN (one 0x5B inside a hold claim = the same segment record); rules in seg_rows.
  TQ*    trig_pulse / trig_timeout / trig_runt / trig_slope / trig_window (tests.rs: one list per non-edge
         trigger type with a holdoff, segmented K4, fast ramp; no MONO / TRIG): TQPOS the trigger sample (window sample
         -win_offset) lies the event delay of the trigger doc after the last ramp wrap (tq_window;
         thresholds on the front-end raw code, fe_code), within 3 samples; trig_timeout EXACTLY:
         every hold take T + 1 clocks after the wrap, or H + 2 clocks after the previous segment's
         trigger (SEG_TIME gap H + 2) while inside the idle stay, the run take at a hold take's
         position. TQHOLD consecutive SEG_TIME gaps >= H + 2 (no tolerance below) and
         <= H + one ramp period + 2 x (reload + 1) + 4 clocks; rules in tq_rows.
  NONE rows row_* (tests.rs: each list = the bus log of the fpgamap function the fw uses for the row):
         DONEANY TRIGWAIT EVRECDONE EVUNDER (row_status_events), TRIGMEAN (row_trig_mean), CMDFORCE
         (row_cmd_force), REFPTR (row_ref_ptr), STATS (row_stats), TAKESHORT (row_take_short: a deep
         record cut by a stop request, then a complete one); rules in none_rows.
  SPAN row (row_span3): SPAN3EVENT; rules in span_rows (its LCD checks SPAN3EMPTY / SPAN3LANES = UIFRAME of ui_full / ui_trace).
  UI rows ui_* (tests.rs ui_lists: the fw's palette / overlay / span / screenshot writes, replay.py 'L' LCD pin
         captures + 'Q' / 'N' read-back pops; boot_full = the whole boot list, UIFRAME of its one capture): 'UIFRAME <list> <n> PASS|FAIL diff=<k>/76800 first=(x,y,rtl,exp)' per capture against
         v3/<list>_<n>.rgb565 (+ <list>_<n>.png in the pickle dir), 'UISHOT <list> PASS|FAIL popped=<n>/76800 diff=.. first=..' (ui_shot);
         rules in ui_rows.
  SER rows ser_* (tests.rs: UART 8N1 115200 frames in a generator table, replay.py 'A loop' = DAC looped
         to both ADC inputs; Normal, CH1, serial type; ser_uart = fw start() one-byte rows, ser_uart2 = two-byte rows
         with the UART pair framing): SERHIT the take completes and its trigger sample lies (T >> 1) + (F - 1) T clocks (docs/33 §2.2 async grid,
         restarted at the last segment's start edge) after the start edge of a frame (message) decoded from the take as the
         header's want bytes (ser_uart2: the two bytes any gap apart), within T / 4;
         SERMISS (table without the want message): STATUS done_any 0 after >= 3 table
         cycles, 1 after the force, and the forced take decodes the near-miss frames; rules in ser_rows.
  GEN rows row_gen_* (tests.rs: gen::Upload of a clean-jump staircase, gen::mod_hw, gen::mod_trigger;
         replay.py 'S' DAC samples decoded with gen.py PIN_OF_BIT): GENTABLE (row_gen_table), GENBURST (row_gen_burst),
         GENMANUAL (row_gen_manual); expected codes from the list's own upload + applied settings through the docs/42 §1 output
         stage, burst rules docs/42 §3; rules in gen_rows.
  LANE   lane_single_s0 / lane_single_s1 (tests.rs: SINGLE 250 MSa/s K4, CH1 falling, Normal; ramp sh 0,
         s1 '# ramp bofs 1' = the merged a, b stream of s0 one sample earlier, so the wrap edge falls on pair sample 0
         (group a) in s0 and on pair sample 1 (group b) in s1, trigger.py stage 1): both lists write the same registers,
         2 PASS takes across the trigger each. Trigger sample = 2 x take_ref + lane (docs/47 section 7.3), so the first
         sample after the wrap drop (step below -half span) is sample -win_offset of the window in all 4 (2 lists x 2
         takes; all 4 equal but off by one = FAIL), whatever its pair position. A read-out that places the window from
         the trigger element only (no lane) reads the s1 edge one index later: FAIL.
  LANESEQ the same 2 lists: every sample of both takes equals the model. Merged
         sample r (pair sample a at even r, b at odd r; cosim_top.v adc a = rv, adc b = rv + bofs) carries the pad code
         x(r) = ((r + bofs) // 2) % 256 - 128; the offset is fixed by the row win_offset, not fitted: window sample i =
         r = i + win_offset - bofs, so sample -win_offset is the first sample after the wrap (r = -bofs,
         pad code -128). Scaled as the pickles are: fe_code of the list's own 0x24..0x2D rows for the sample's pad group
         (a at even r, b at odd r; a list without those rows = the pad code). An a / b swap inside every element or a
         window one sample early / late: FAIL.
  ACQ rows acq_hires / acq_lowpass (tests.rs acq_list: K4 DUAL raw record windows, ramp sh 0 = one code per clock, so a mean
         over clocks differs from the plain sample in every code): HIRES / LOWPASS every sample of both lanes equals the docs/32
         section 2 arithmetic of the sawtooth at one common ramp phase, and the trigger sample is the element that holds the docs/33
         trigger event (HiRes: on the plain samples; low-pass: on the filtered ones); rules in acq_rows.
  GENNOISE row_gen_noise (staircase + noise level 6): docs/46 row 0x87 [4:2] noise on the docs/42 section 1 output stage; rules in
         noise_rows.
  SERBUS ser_can / ser_i2c / ser_spi (tests.rs bus: frames in a generator table, 'A loop'): the take's own waveform decoded
         by docs/33 section 2.2 (mode, N, K, framing, T from the list's rows) has the wanted message end at the trigger sample;
         SPI pause = more than 4 clock periods or more than 2^20 clocks (8.4 ms; the window start
         counts as the last edge, a shorter rest before the first edge is undecidable: that edge
         opens no frame); rules in bus_rows.
  XYDOTS ui_xy (XY view, '# ramp bofs 64'): the dots of docs/38 section 1 computed from the list's rows, drawn over the
         expected frame file (which holds no dots) where the overlay is the colour key; UIFRAME then compares the whole picture.
         Rules in xy_dots.
Prints one line per row 'ROW <name> <list> PASS|FAIL <detail>'. Last line: VERDICT v3stim-truth PASS|FAIL rows=p/n
top=<sha of the replayed top, 'unknown' for a pickle without it (REPLAY-SHA)>.
Self-test: python3 -I truth.py --selftest = truth_selftest.py (synthetic pickles per row family; cases listed there).
Usage: python3 -I fpga/verify/v3stim/truth.py [V3_DIR]"""
import os
import pickle
import statistics
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))   # -I drops the script dir
sys.path.insert(1, os.path.dirname(os.path.abspath(__file__)))
from signs import s8, s16                                       # noqa: E402  (fpga/verify/signs.py)
from truth_fit import ramp_phases, take_unit, zip_wraps            # noqa: E402

ROWS = []


def row(name, lst, ok, detail):
    ROWS.append(ok)
    print("ROW %s %s %s %s" % (name, lst, "PASS" if ok else "FAIL", detail))


def lanes(take):
    """samples per channel in time order (replay.py split_words: signed already); SINGLE = one lane"""
    return take["lanes"]


def words_judge(take):
    """WORDS (module doc) of one take: None = good, else what is wrong"""
    want = [2 * take["n"]] if take["fmt"] == "SINGLE" else [take["n"]] * 2
    got = [len(v) for v in take["lanes"]]
    if got != want:
        return "%s take of %d words: samples per lane %s, want %s" % (take["fmt"], take["n"], got, want)
    return "a FIFO read got no valid word" if take["underrun"] else None


def span(v):
    return max(v) - min(v)


def falls(seq, half):
    """Drops of a ramp-following sequence that are not wraps (drop <= half the span)."""
    return sum(1 for a, b in zip(seq, seq[1:]) if 0 < a - b <= half)


def mean_step(v):
    half = span(v) / 2
    # wrap steps excluded both ways: the wrap drop, and the rise after a PEAK pair that straddles the wrap
    # (max = top, min = wrapped bottom, then the next max is back near the bottom)
    st = [b - a for a, b in zip(v, v[1:]) if abs(b - a) <= half]
    return sum(st) / len(st)


def reload_of(text):
    w = {}
    for ln in text.splitlines():
        p = ln.split()
        if len(p) == 3 and p[0] == "W":
            w[int(p[1], 16)] = int(p[2], 16)
    return w.get(0x20, 0) | w.get(0x21, 0) << 16


def rates(take, reload):
    """samples per ramp code per lane (median run length unit; a code held k ramp codes = k), one sample per interval:
    SINGLE at reload 0 has two samples per clock, so only the same pair sample of each element counts there; at another
    reload every sample is an interval of its own (docs/46 row 0x22)"""
    got = []
    for v in lanes(take):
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


def merge_phase(v):
    """MERGE pair phase of one SINGLE lane (module doc): 0 = sample 0 is pair sample a, 1 = it is pair sample b.
    The non-wrapping sample pairs read b - a = +bofs x gain at phase 0 and a(next) - b = -bofs x gain at phase 1."""
    half = span(v) / 2
    d = [y - x for x, y in zip(v[0::2], v[1::2]) if abs(y - x) <= half]
    return 0 if not d or statistics.median(d) > 0 else 1


def merge_judge(d):
    """MERGE (module doc) of one record_single* pickle: (ok, detail)"""
    bofs = d["stim"].get("bofs", 0)
    bad, good = [], []
    w = list_rows(d["list"])
    # the b - a of one ramp code through the front end (fe_code): the median of the pairs inside a ramp period must equal it
    # (+-3 codes: gain / clamp rounding), a lost group b (every element = a) reads 0
    model = [None if None in (fe_code(w, "a", u - 128), fe_code(w, "b", u - 128 + bofs)) else
             fe_code(w, "b", u - 128 + bofs) - fe_code(w, "a", u - 128) for u in range(256) if -128 <= u - 128 + bofs <= 127]
    expect = statistics.median(model) if model and None not in model else None
    for k, tl in enumerate(lanes(t) for t in d["takes"]):
        ph = merge_phase(tl[0])
        v = tl[0][ph:]
        # b - a has two groups: pairs inside one ramp period and pairs whose b sample has wrapped. Each group is judged
        # against its own median (one median over both can fall on the edge value of a group: depends on the window start)
        ab = [b - a for a, b in zip(v[0::2], v[1::2])]
        half = span(tl[0]) / 2
        groups = [g for g in ([x for x in ab if abs(x) <= half], [x for x in ab if abs(x) > half]) if g]
        med = statistics.median(groups[0]) if groups else 0
        nb = sum(1 for g, m in [(g, statistics.median(g)) for g in groups] for x in g if abs(x - m) > 2)
        if len(tl) != 1 or nb or not bofs or (expect is not None and abs(med - expect) > 3):
            bad.append("t%d lanes %d (want 1), phase %d, b-a median %s (want %s +-3), off %d" % (k, len(tl), ph, med, expect, nb))
        good.append("t%d phase %d b-a median %s" % (k, ph, med))
    return not bad, "; ".join(bad) if bad else "one lane = a,b merged: " + ", ".join(good)


def ramp_sh(d):
    return d["stim"]["sh"]


def judge(dd):
    OUT_DIR[0] = dd
    load = {}
    for f in sorted(os.listdir(dd)):
        if f.endswith(".pkl"):
            with open(os.path.join(dd, f), "rb") as fh:
                load[f[:-4]] = pickle.load(fh)
    for a, want, got in regmap_check():
        row("REGMAP", "regmap_v3", False, "literal 0x%02X judged as %s, regmap_v3 row %s" % (a, want, got))
    tops = sorted({d.get("top_sha") or "unknown" for d in load.values()})    # replayed top(s)
    for name in [n for n, d in load.items() if any(t is None for t in d["takes"])]:
        row("TAKES", name, False, "BAD take in pickle")      # no row below reads a list without its takes
        del load[name]
    for name, d in load.items():
        if d["takes"]:
            bad = ["t%d: %s" % (k, w) for k, w in enumerate(words_judge(t) for t in d["takes"]) if w]
            row("WORDS", name, not bad, "; ".join(bad) or "%d takes, %d words" % (len(d["takes"]), sum(t["n"] for t in d["takes"])))
            if bad:
                continue                          # the rows below index the lanes by the format
            ext = [extent_judge(t, r) for t, r in zip(d["takes"], take_rows(d["list"])) if not r[0x13] & 1]
            if ext:
                row("EXTENT", name, all(w is None for w, _ in ext), "; ".join("%s%s" % ("BAD " if w else "", w or s)
                                                                             for w, s in ext))
        if skip_reason("generic", name, d["stim"]):
            continue
        peak = any(ln.split()[:3] == ["W", "23", "0001"] for ln in d["list"].splitlines())
        lv = [lanes(t) for t in d["takes"]]
        if name != "single":                      # single (tb 3, sh 11): ramp flat over the record
            bad = []
            for k, tl in enumerate(lv):
                for li, v in enumerate(tl):
                    n = falls(v[0::2], span(v) / 2) + falls(v[1::2], span(v) / 2)
                    if n:
                        bad.append("t%d l%d %d" % (k, li, n))
                    elif name == "zip" and span(v) == 0:      # zip steps several ramp codes a sample: a flat lane has no ramp
                        bad.append("t%d l%d flat" % (k, li))
            row("MONO", name, not bad, "falls " + (", ".join(bad) if bad else "0"))
        if peak:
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
            row("ORDER", name, not bad and not fit[0], "out-of-order pairs " + (", ".join(bad) if bad else "0")
                + ("; t1 (min, max) of the ramp model: %s" % (fit[0] or fit[1]) if raw else ""))
        why = skip_reason("trig", name, d["stim"])
        if why:
            if why.startswith("INFO "):
                print("INFO TRIG %s n/a: %s" % (name, why[5:]))
            continue
        cen = len(lv[0][0]) // 2 & ~1
        # a sample next to a wrap (same-lane step > 128 into or out of it, in either take) is not comparable at sub-element
        # phase (e.g. take 1 four codes after take 0, inside tol, but the wrap between them: -77 wrapped vs 119 clipped);
        # >= 8 compared samples per lane
        def wrap_at(v, i):
            return any(abs(v[j] - v[j - 2]) > 128 for j in (i, i + 2) if 2 <= j < len(v))
        cmp_w = [[(a, b) for i, (a, b) in enumerate(zip(x, y)) if cen - 8 <= i < cen + 10 and not wrap_at(x, i)
                  and not wrap_at(y, i)] for x, y in zip(lv[0], lv[1])]
        diffs = [max((abs(a - b) for a, b in c), default=9999) if len(c) >= 8 else 9999 for c in cmp_w]
        moving = [abs(v[cen] - v[cen + 1]) for v in lv[0][:1]]
        need_move = name == "single_fast"
        tol = 1 + int(max(mean_step(v[0::2]) for v in lv[0]))   # + one element of trigger-to-sample phase
        ok = max(diffs) <= tol and (not need_move or moving[0] > 0)
        row("TRIG", name, ok, "take0-take1 max |diff| per lane %s (tol %d) around sample %d%s"
            % (diffs, tol, cen, " centre pair span %d" % moving[0] if need_move else ""))
    if "boot" in load:
        ref = [mean_step(v) for v in lanes(load["boot"]["takes"][0])]
        for name in ("peak", "deep", "hpos"):
            if name in load:
                r = [mean_step(v) / b for v, b in zip(lanes(load[name]["takes"][0]), ref)]
                row("SCALE", name, len(r) == 2 and all(abs(x - 1) <= 0.03 for x in r),
                    "step/sample vs boot, per lane (want 2) = %s" % ", ".join("%.3f" % x for x in r))
    for sname in ("record_single", "record_single_full"):   # SINGLE: one lane = CH1 merged a, b, a, b (b = ramp + bofs)
        if sname in load:
            ok, det = merge_judge(load[sname])
            row("MERGE", sname, ok, det)
    for name in ("record", "record_single", "record_single_full"):
        if name not in load:
            continue
        d = load[name]
        want = (1 << ramp_sh(d)) / (reload_of(d["list"]) + 1)
        got = rates(d["takes"][0], reload_of(d["list"]))
        row("RATE", name, all(abs(g / want - 1) <= 0.01 for g in got),
            "samples/ramp code %s want %.3f" % (", ".join("%.3f" % g for g in got), want))
    # APPLY row (docs/46 §4 row 0x10): APPLY writes without ARM keep the running records old (take 2), the
    # next ARM applies (take 3)
    if "k2_noarm" in load:
        d = load["k2_noarm"]
        parts = d["list"].split("\nT ")                # list text before take i = parts[0..i]
        ok, det = len(d["takes"]) == 3, []
        for i in (1, 2):
            if not ok:
                break
            pre = "\nT ".join(parts[:i + 1])           # APPLY contract: the reload as of the last ARM (0x10) before take i
            if pre.rfind("\nW 10 ") < 0:
                ok = False
                det.append("no ARM before take %d" % (i + 1))
                break
            reload = reload_of(pre[:pre.rfind("\nW 10 ")])
            want = (1 << ramp_sh(d)) / (reload + 1)
            got = rates(d["takes"][i], reload)
            ok = ok and all(abs(g / want - 1) <= 0.01 for g in got)
            det.append("take %d %s want %.3f" % (i + 1, ", ".join("%.3f" % g for g in got), want))
        row("APPLY", "k2_noarm", ok, "; ".join(det) or "takes %d != 3" % len(d["takes"]))
    if "roll" in load:
        roll_row(load["roll"])
    for prefix, fn in FAMILIES:                   # the per-list families, in table order; lists of a family by name
        for name in sorted(n for n in load if n.startswith(prefix)):
            fn(name, load[name], load)
    if any(n.startswith("lane_") for n in load):
        lane_row(load)
        lane_seq_row(load)
    p = sum(ROWS)
    print("VERDICT v3stim-truth %s rows=%d/%d top=%s" % (
        "PASS" if ROWS and p == len(ROWS) else "FAIL", p, len(ROWS), ",".join(tops) or "unknown"))
    return bool(ROWS) and p == len(ROWS)


def centre_headers(text):
    """tests.rs centre_* list headers: '# centre mode M ratio R win_len N tb T', '# centre target C'; single = W 22 0001,
    peak = W 23 0001"""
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


APPLY_ROWS = (0x13, 0x16, 0x18, 0x1A, 0x1B, 0x20, 0x21, 0x22, 0x23)   # docs/46 section 0; checked in regmap_check
WINDOW_ROWS = (0x50, 0x51, 0x52)                                     # copied at a take (docs/47 section 7.2)


def take_rows(text):
    """per take of the list ('T n', or 'P n' after the list's own W 58) the settings it was made with (power-up 0, docs/47
    section 12): the APPLY rows as of the last APPLY event (any write of 0x10, 0x12 0 -> 1, 0x14 1 -> 0), the window rows as
    of the take command, and 'stop' = the stop request at the take"""
    now, applied, window, out = {}, dict.fromkeys(APPLY_ROWS, 0), {}, []

    def copy_window():
        window.update((a, now.get(a, 0)) for a in WINDOW_ROWS)

    for ln in text.splitlines():
        p = ln.split()
        if p[:1] == ["W"]:
            a, v = int(p[1], 16), int(p[2], 16)
            old, now[a] = now.get(a, 0), v
            if a == 0x10 or (a == 0x12 and v & 1 and not old & 1) or (a == 0x14 and old & 1 and not v & 1):
                applied = {r: now.get(r, 0) for r in APPLY_ROWS}
            elif a == 0x58:
                copy_window()
        elif p[:1] in (["T"], ["P"]):
            if p[0] == "T":
                copy_window()
            out.append({**applied, **window, "stop": now.get(0x14, 0) & 1})
    return out


def ring_elements(ring_log2, fmt):
    """elements of one ring (docs/47 section 2)"""
    return (65536 >> ring_log2) // (4 if fmt == "PEAK" else 2)


def extent_judge(take, r):
    """EXTENT (module doc) of one take made with the rows r (take_rows): (fault or None, text)"""
    ring = ring_elements(r[0x1B], take["fmt"])
    before = (take["take_ref"] - take["take_start"]) % ring
    after = take["take_len"] - 1 - before
    pre, post = r[0x16], r[0x18]
    text = "%d + trigger + %d of %d (pre %d post %d)" % (before, after, ring, pre, post)
    if not 1 <= take["take_len"] <= ring:
        return "take_len %d, ring %d" % (take["take_len"], ring), text
    if r["stop"] and r[0x1B] == 0:                # a deep record, cut by the stop request: any part of it is legal
        return None, "cut deep record, %d of %d" % (take["take_len"], ring)
    if not take["triggered"]:
        return "not triggered", text
    if after != post or (before < pre if pre + post + 1 <= ring else take["take_len"] != ring):
        return text, text
    return None, text


def trigger_index(r):
    """sample of the window that is the trigger sample (docs/47 section 7.3: first sample = trigger sample + win_offset)"""
    return -s16(r[0x50])


INTERP_SPARE = 4   # mcu/scope-core/src/trig_align.rs SPARE: the INTERP source take starts 3 + SPARE samples before win_start


def wrap_column(v, h):
    """column (0..300) of the ramp wrap in a display take lane, None = no wrap (CENTRE row rules, module doc)"""
    half, n = span(v) / 2, len(v)
    if h["mode"] == "zip":
        wraps = zip_wraps(v)
        return wraps[0] * 300 / (n / 2) if wraps else None
    for i in range(1, n):
        if v[i] - v[i - 1] < -half:
            return i * 300 / n if h["mode"] == "pass" else (i - 3 - INTERP_SPARE) * h["ratio"] * 300 / h["win_len"]
    return None


def lane_unit(v):
    """one output code of a lane: the smallest nonzero step between neighbouring samples"""
    return min((abs(b - a) for a, b in zip(v, v[1:]) if a != b), default=1)


LANE_LISTS = (("lane_single_s0", 0), ("lane_single_s1", 1))   # (list, ramp bofs) = pair sample 0 / 1


def lane_drop(v, near):
    """window index of the first sample after a wrap drop (step below -half span) nearest `near`; None = no drop"""
    half = span(v) / 2
    ds = [i + 1 for i in range(len(v) - 1) if v[i + 1] - v[i] < -half]
    return min(ds, key=lambda i: abs(i - near)) if ds else None


def lane_row(load):
    """LANE (module doc): the wrap edge on pair sample 0 (s0) and 1 (s1) sits at one window index."""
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
        ps = [lane_drop(v, i) for take, i in zip(d["takes"], near) for v in lanes(take)]
        pos += list(zip(ps, near)) if len(ps) == len(near) else [None]      # one lane per take
        det.append("%s %s (trigger sample at %s)" % (name, ps, near))
    # every edge at its own take's -win_offset (one common index alone would pass a window shifted in all 4)
    ok = bool(pos) and all(x is not None and x[0] == x[1] for x in pos)
    row("LANE", "lane_single", ok, "edge index per take: " + "; ".join(det))


def list_regs(text):
    """the list's register writes 'W <reg> <value>' (hex), last write wins"""
    w = {}
    for ln in text.splitlines():
        p = ln.split()
        if len(p) == 3 and p[0] == "W":
            w[int(p[1], 16)] = int(p[2], 16)
    return w


def lane_model(w, near, bofs, n):
    """LANESEQ (module doc): the n expected window samples of a LANE list, near = the window index of the trigger sample"""
    out = []
    for i in range(n):
        r = i - near - bofs
        x = ((r + bofs) // 2) % 256 - 128
        c = fe_code(w, "a" if r % 2 == 0 else "b", x)
        out.append(x if c is None else c)
    return out


def lane_seq_row(load):
    """LANESEQ (module doc): every sample of both takes of both LANE lists against the a, b model"""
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
            for v in lanes(take):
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
    row("LANESEQ", "lane_single", ok, "; ".join(det))


def centre_rows(name, d, ref=None):
    """TRIGPOS + CENTRE of one centre_* list (module doc); ref = the centre_dual_zip pickle (lane floors)"""
    h = centre_headers(d["list"])
    if "mode" not in h or len(d["takes"]) != 2:
        row("TRIGPOS", name, False, "headers %s, takes %d (want 2)" % (sorted(h), len(d["takes"])))
        row("CENTRE", name, False, "headers %s, takes %d (want 2)" % (sorted(h), len(d["takes"])))
        return
    t, k = trigger_index(take_rows(d["list"])[1]), 2 if h["single"] or h["peak"] else 1
    floors = [min(v) for v in lanes(ref["takes"][1])] if ref and len(ref["takes"]) == 2 else None
    ok, got = True, []
    for li, v in enumerate(lanes(d["takes"][1])):
        w = [i for i in range(len(v) - 1) if v[i + 1] - v[i] < -span(v) / 2]
        if h["peak"] and len(w) == 2 and w[1] - w[0] <= 2:   # into and out of the (bottom, top) wrap pair
            w = w[:1]
        if t == 0:   # trigger = the take's first sample: no wrap in it, its floor = the post-wrap floor of the ramp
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
    row("TRIGPOS", name, ok, "trigger = window sample %d: %s (tol 0)" % (t, ", ".join(got)))
    n = len(d["takes"][0]["lanes"][0])
    span_samples = {"zip": n / 2 * h["ratio"], "pass": n, "interp": h["win_len"] / h["ratio"]}[h["mode"]]
    tol = max(1.0, k * 300 / span_samples)
    target = h["target"] if "target" in h else 200 if name == "centre_hpos" else 150
    if target is None:
        print("INFO CENTRE %s n/a: the trigger lies outside the shown window (header '# centre target none')" % name)
        return
    cols = [wrap_column(v, h) for v in lanes(d["takes"][0])]
    ok = all(c is not None and abs(c - target) <= tol for c in cols)
    row("CENTRE", name, ok, "%s %s: wrap column %s, target %d (tol %.2f)"
        % (h["mode"], "PEAK" if h["peak"] else "SINGLE" if h["single"] else "DUAL", ["no wrap" if c is None else "%.2f" % c for c in cols],
           target, tol))


SEG_PERIOD = 1 << 19          # default ramp period in core clocks (cosim_top.v (rca >> 11)[7:0], sh 11)
TAKE_READY = 0x10             # STATUS 0x0E bit 4 take_ready (replay.py ADDR ready)


def seg_headers(text):
    """tests.rs seg_* list headers: '# seg segments N sels k ..', '# seg rewindow off O len L'"""
    h = {}
    for ln in text.splitlines():
        p = ln.split()
        if p[:3] == ["#", "seg", "segments"]:
            h["segments"], h["sels"] = int(p[3]), [int(x) for x in p[5:]]
        elif p[:3] == ["#", "seg", "rewindow"]:
            h["rw_off"], h["rw_len"] = int(p[4]), int(p[6])
    return h


def seg_reads(d):
    """the list's R ops in order, each pickle read with the SEG_SEL (W 53) written last before it"""
    out, sel = [], None
    rd = iter(d.get("reads", []))
    for ln in d["list"].splitlines():
        p = ln.split()
        if p[:2] == ["W", "53"]:
            sel = int(p[2], 16)
        elif p[:1] == ["R"]:
            r = next(rd, None)
            if r is not None:
                out.append(dict(r, sel=sel))
    return out


def seg_wrap_pos(v, peak=False):
    """trigger sample of a PASS take lane (window index): the sample after the single drop below -half span (TRIGPOS)"""
    w = [i for i in range(len(v) - 1) if v[i + 1] - v[i] < -span(v) / 2]
    if peak and len(w) == 2 and w[1] - w[0] <= 2:
        w = w[:1]
    return w[0] + 1 if len(w) == 1 else None


def seg_rows(name, d):
    """segment lists (tests.rs v3stim_scenarios seg_*: K4, falling, Normal, PASS centre list + Segments):
    CENTRE / TRIGPOS of the two fill takes (centre_rows; run-mode takes answer the next or the unread finished segment);
    SEGCOUNT the SEG_COUNT read after the sequence wait = 2^ring_log2 = the header '# seg segments N', row sequence 1;
    SEGPOS every hold take of a segment (sels header; the take gets ring seg_sel, docs/46 row 0x53) has its ramp wrap at
    sample -win_offset exactly (tolerance 0, DUAL, SINGLE and PEAK), i.e. a written, triggered record
    at the segment's ring position (an unwritten segment = flat, no wrap);
    WEAK: the ramp is periodic, so segment k's record equals any other's within the sampling phase, a wrong but
    written segment passes SEGPOS; SEGTIME separates them: SEGTIME the 40-bit SEG_TIME (0x54 lo, 0x55 mid, 0x56 hi [7:0]),
    copied at the write of SEG_SEL k (docs/47 section 7.2; the list writes 0x53 before each three reads): k = 0 reads 0;
    else a whole number m of ramp periods (every segment triggers on a ramp wrap,
    the falling level crossing) within 2 sample intervals (2 x (SAMPLE_RELOAD + 1) clocks: each trigger lands on the
    first sample after its wrap; a SINGLE element = 2 samples), m >= k, m strictly increasing with k (segments fill in
    order, one trigger each); SEGREWIN (header '# seg rewindow off O len L', O in samples, L in FIFO words): the raw
    claim's STATUS read has take_ready, the STATUS read after the 0x5B write has it again, the win_offset at 0x5B is O above
    the last hold take's, and the L words popped after the re-window equal the last hold take from sample O on (the same
    segment record, no new take)."""
    h, hc = seg_headers(d["list"]), centre_headers(d["list"])
    tk, sels = d["takes"], h.get("sels", [])
    rows = take_rows(d["list"])
    if "segments" not in h or not sels or len(tk) != 2 + len(sels):
        row("SEGCOUNT", name, False, "headers %s, takes %d (want 2 + %d hold takes)" % (sorted(h), len(tk), len(sels)))
        return
    centre_rows(name, dict(d, takes=tk[:2]))
    rd = seg_reads(d)
    cnt = [r["value"] for r in rd if r["reg"] == 0x1C]
    rings = {1 << r[0x1B] if r[0x1A] & 1 else 0 for r in rows}       # 0 = no sequence
    row("SEGCOUNT", name, cnt == [h["segments"]] and rings == {h["segments"]},
        "SEG_COUNT reads %s, rings of the sequence %s, want [%d]" % (cnt, sorted(rings), h["segments"]))
    ok, got = True, []
    for j, sel in enumerate(sels):
        t = trigger_index(rows[2 + j])
        pos = [seg_wrap_pos(v, hc["peak"]) for v in lanes(tk[2 + j])]
        ok = ok and all(p is not None and p == t for p in pos)
        got.append("seg %d %s" % (sel, ["no single wrap" if p is None else "%+d" % (p - t) for p in pos]))
    row("SEGPOS", name, ok, "wrap minus trigger sample (tol 0): %s" % "; ".join(got))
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
    row("SEGTIME", name, ok, "tol %d clocks: %s" % (tol, "; ".join(got)))
    if "rw_off" in h:
        after = [r for r in rd if r["after_takes"] == len(tk)]
        st = [r["value"] for r in after if r["reg"] == 0x0E]
        words = [r["value"] for r in after if r["reg"] == 0x5E]
        o, n, single = h["rw_off"], h["rw_len"], tk[-1]["fmt"] == "SINGLE"
        pops = [s8(w >> 8 * b) for w in words for b in (0, 1)] if single else None
        pops = [pops] if single else [[s8(w) for w in words], [s8(w >> 8) for w in words]]   # docs/47 section 7.3 FIFO
        want = [v[o:o + (2 * n if single else n)] for v in lanes(tk[-1])]
        moved = s16(rewindow_offset(d["list"]) - rows[-1][0x50])
        ok = len(st) == 2 and all(x & TAKE_READY for x in st) and moved == o and pops == want and len(words) == n > 0
        row("SEGREWIN", name, ok, "STATUS %s; win_offset moved by %d; %d re-window words %s the last hold take from sample %d on"
            % (["0x%04x" % x for x in st], moved, len(words),
               "equal" if pops == want else "differ from (%s vs %s)" % (pops, want), o))


def rewindow_offset(text):
    """row 0x50 at the last write of cmd_rewindow 0x5B"""
    now = at = 0
    for p in (ln.split() for ln in text.splitlines()):
        if p[:2] == ["W", "50"]:
            now = int(p[2], 16)
        elif p[:2] == ["W", "5b"]:
            at = now
    return at


STOP_READ_NS = 128            # 16 core clocks: the STATUS read after stop()'s RUN 0 write must see STOPPED


ROLL_PAIRS = 5                # whole pairs in every roll take but the just started 0 and 4


def roll_snapshot(d, k, r):
    """faults of take k of the roll pickle d, made with the rows r, against the LIVE snapshot rules (ROLL, module doc)"""
    take = d["takes"][k]
    ring = ring_elements(r[0x1B], take["fmt"])
    why = []
    if not r[0x13] & 1:
        why.append("take %d: roll not applied" % k)
    if take["triggered"] or not 1 <= take["take_len"] <= ring \
            or (take["take_start"] + take["take_len"] - take["take_ref"]) % ring:
        why.append("take %d: start %d + len %d, ref %d of ring %d, triggered %d" % (
            k, take["take_start"], take["take_len"], take["take_ref"], ring, take["triggered"]))
    group = r[0x51] + 1           # samples per pair; the pairs start at window sample 0
    end = trigger_index(r)        # window index of take_ref = one past the newest sample
    begin = max(0, end - take["take_len"] * (2 if take["fmt"] == "SINGLE" else 1))
    first, last = -(-begin // group), end // group            # the pairs wholly inside the record
    if last - first < ROLL_PAIRS and k not in (0, 4):
        why.append("take %d: %d whole pairs in the record (want >= %d)" % (k, last - first, ROLL_PAIRS))
    elif last > first:
        fault = take_phases(d, k, (first, last))[0]
        why += ["take %d: %s" % (k, fault)] if fault else []
    return why


def roll_row(d):
    t, why = d["takes"], []
    if len(t) != 7:
        row("ROLL", "roll", False, "takes %d != 7" % len(t))
        return
    for k, r in enumerate(take_rows(d["list"])):
        why += roll_snapshot(d, k, r)
    n = [x["take_len"] for x in t]
    slow = [k for k, x in enumerate(t) if x["t_ready_ns"] >= 1e6]
    if slow:
        why.append("READY >= 1 ms at takes %s" % slow)
    if not n[1] > n[0]:
        why.append("filling: take_len %d -> %d does not grow" % (n[0], n[1]))
    st = [r for r in d.get("reads", []) if r["reg"] == 0x0E and r["after_takes"] == 2]
    if len(st) != 1 or not st[0]["value"] & 1 or st[0]["after_write_ns"] > STOP_READ_NS:
        why.append("STATUS after stop %s" % ["0x%04x %.0f ns" % (r["value"], r["after_write_ns"]) for r in st])
    if n[2] != n[3] or t[2]["lanes"] != t[3]["lanes"] or n[2] < n[1]:
        why.append("held takes %d / %d (data %s, take 1 %d)" % (n[2], n[3], "equal" if t[2]["lanes"] == t[3]["lanes"]
                                                                  else "differ", n[1]))
    if not n[4] < n[2]:
        why.append("stop release: take_len %d not below the held %d" % (n[4], n[2]))
    if not n[5] > n[4]:
        why.append("after resume: take_len %d -> %d does not grow" % (n[4], n[5]))
    if not n[6] > n[5]:
        why.append("roll 0 without an APPLY event: take_len %d -> %d (restarted or stopped)" % (n[5], n[6]))
    row("ROLL", "roll", not why, "; ".join(why) if why else "take_len %s, STATUS 0x%04x %.0f ns after RUN 0"
        % (n, st[0]["value"], st[0]["after_write_ns"]))


def list_rows(text):
    """last written value per register row of a list ('W rr vvvv')"""
    w = {}
    for ln in text.splitlines():
        p = ln.split()
        if len(p) == 3 and p[0] == "W":
            w[int(p[1], 16)] = int(p[2], 16)
    return w


def samples_per_clock(w):
    """samples per channel and core clock with the rows w: one per sample interval (reload + 1 clocks), also in SINGLE; only
    SINGLE at reload 0 has two, group a and group b of one clock (docs/46 rows 0x20, 0x22)"""
    rel = w.get(0x20, 0) | w.get(0x21, 0) << 16
    return 2.0 if rel == 0 and w.get(0x22, 0) & 1 else 1 / (rel + 1)


def fe_code(w, g, x):
    """The raw-stream code of ADC pad code x on pad group g ('a' / 'b'): the trigger compares the `raw` stream (docs/33
    head + §2), which is the front-end sample after offset + clamp + gain + saturation (docs/32 §2 arithmetic pipeline,
    fpga frontend.py sample_path; rows docs/46 §4 / regmap_v3: 0x24/0x25 adc_ofs, 0x26/0x27 over_thr, 0x28/0x29
    under_thr (signed 10), 0x2A/0x2B clamp_vals {over [15:8], under [7:0]}, 0x2C/0x2D gain (signed 12, 1024 = 1.0),
    0xA1/0xA2 fe_ch [1:0] = 2 GND). None = a GND lane or a list without the front-end rows."""
    i = 0 if g == "a" else 1
    if 0x2C + i not in w or (w.get(0xA1 + i, 0) & 3) == 2:
        return None

    def sx(v, bits):
        v &= (1 << bits) - 1
        return v - (1 << bits) if v >> (bits - 1) else v
    vals = w.get(0x2A + i, 0)
    if x > sx(w.get(0x26 + i, 0), 10):
        c = s8(vals >> 8)
    elif x < sx(w.get(0x28 + i, 0), 10):
        c = s8(vals)
    else:
        c = s8(x + s8(w.get(0x24 + i, 0)))           # offset_sum[0:8]
    sc = (c * sx(w.get(0x2C + i, 0), 12) + 512) >> 10    # product / 1024, rounded to the nearest code
    return max(-128, min(127, sc))                   # saturate


def take_phases(d, k, part=None):
    """ramp_phases (truth_fit.py) of take k of the pickle d: (fault or None, text, phases); the format, the interval and the zip come from
    the rows of the list, the output codes from fe_code; part = the (first, end) units judged"""
    r, w, stim, take = take_rows(d["list"])[k], list_rows(d["list"]), d["stim"], d["takes"][k]
    fmt = "PEAK" if r[0x23] & 1 else "SINGLE" if r[0x22] & 1 else "DUAL"
    unit = take_unit((r[0x20] | (r[0x21] & 0x3FFF) << 16) + 1, fmt, r[0x51])
    a = [fe_code(w, "a", u - 128) for u in range(256)]
    b = [fe_code(w, "b", 127 - u if stim.get("binv", 0) else s8(u - 128 + stim.get("bofs", 0))) for u in range(256)]
    tables = [a] if fmt == "SINGLE" else [a, b]   # packed SINGLE: group a only (docs/32 section 1)
    why = unit if isinstance(unit, str) else "take format %s, rows say %s" % (take["fmt"], fmt) if take["fmt"] != fmt else \
        "Hi-res / low-pass has no model" if r[0x23] & 0xFE else "no front-end rows or a GND lane" if any(None in t for t in tables) \
        else None
    return (why, "", []) if why else ramp_phases(lanes(take), tables, stim["sh"], unit, part)


def deep_rows(name, d):
    """DEEP (module doc) of deep32 / deep64"""
    if len(d["takes"]) != 2:
        row("DEEP", name, False, "takes %d (want 2)" % len(d["takes"]))
        return
    r, fits = take_rows(d["list"])[0], [take_phases(d, k) for k in (0, 1)]
    # the ramp period in pairs of take 0
    want = (256 << ramp_sh(d)) / ((reload_of(d["list"]) + 1) * (r[0x51] + 1))
    wraps = [zip_wraps(v) for v in lanes(d["takes"][0])]
    far = [[b - a for a, b in zip(ks, ks[1:])] for ks in wraps]
    ok = not any(f for f, _, _ in fits) and all(g and all(abs(x - want) <= 1 for x in g) for g in far)
    phase = [deep_trigger(d, k, fits[k][2]) for k in (0, 1)]
    row("DEEP", name, ok and all(p[0] for p in phase), "%s; t0 wraps at pairs %s, distance want %.1f +-1; %s" % (
        "; ".join("t%d %s" % (k, f or text) for k, (f, text, _) in enumerate(fits)), wraps, want,
        "; ".join("t%d %s" % (k, p[1]) for k, p in enumerate(phase))))


def deep_trigger(d, k, phases):
    """(ok, text) TRIGGER PHASE (module doc) of take k of the deep pickle d at its fitting phases"""
    r, w, sh = take_rows(d["list"])[k], list_rows(d["list"]), d["stim"]["sh"]
    a = [fe_code(w, "a", u - 128) for u in range(256)]
    ev = trigger_phases(a, s8(w.get(0x35, 0)), s8(w.get(0x36, 0)), w.get(0x32, 0) & 1)
    clocks = (r[0x20] | (r[0x21] & 0x3FFF) << 16) + 1
    if not phases or len(ev) != 1 or w.get(0x31, 0) & 1 or w.get(0x34, 0) & 1:
        return False, "trigger phase: no rule (phases %d, events %s)" % (len(phases), ev)
    got = [(p + trigger_index(r) * clocks - (ev[0] << sh)) % (256 << sh) for p in phases]
    return all(g < clocks for g in got), "trigger sample %s clocks after the event (want 0..%d)" % (
        sorted(set(got)), clocks - 1)


def tq_window(w, sh, binv):
    """docs/33 §2.1 (types, zones, thresholds): (first, last) clock after the ramp wrap (ADC code -128) where the type's
    event lies on a rising sawtooth of 2^sh clocks per ADC code (first clock at code x = (x + 128) << sh), or a reason
    string when the rows do not fire on this stimulus. The zones compare the `raw` stream = the front-end output code
    (fe_code: offset + clamp + gain, docs/32 §2), not the ADC code: a gain < 1 (cosim lists 0x2C 0x3C3 = 0.94) moves a
    threshold crossing to a later ADC code (hi 12 -> ADC code 13: round(13 x 963 / 1024) = 12, round(12 x 963 / 1024) =
    11). Rows (fpgamap acq.rs TrigRegs write, docs/46 window 0x30-0x3F): CH1 hi 0x35, lo 0x36, slope 0x32 (1 =
    falling), time 0x39/0x3A, type word 0x3F ([2:0] type, [3] shorter). binv: SINGLE stream (a, b) of pad codes
    (x, -1 - x) (cosim ADC b = ~ramp). The ramp codes of tests.rs v3stim_scenarios tq_window are ADC codes at gain 1
    (cross-checked there against fpga_model::trigger, no front end); this rule adds the front end."""
    hi, lo = s8(w.get(0x35, 0)), s8(w.get(0x36, 0))
    time = w.get(0x39, 0) | w.get(0x3A, 0) << 16
    tw = w.get(0x3F, 0)
    kind, shorter, falling = tw & 7, bool(tw & 8), bool(w.get(0x32, 0) & 1)
    codes = range(-128, 128)
    fa = {x: fe_code(w, "a", x) for x in codes}
    fb = {x: fe_code(w, "b", -1 - x) for x in codes}
    if None in fa.values() or (binv and None in fb.values()):
        return "no front-end rows (0x2C/0x2D) or a GND lane"

    def c(x):
        return (x + 128) << sh

    def first(f, pred):
        # first ramp code whose front-end code satisfies pred (the ramp rises; gain > 0 keeps fa rising, fb falling)
        return next((x for x in codes if pred(f[x])), None)

    def cond(el):
        return el < time if shorter else el > time
    x_hi = first(fa, lambda v: v >= hi)
    if (kind, falling, binv) == (1, True, False):    # pulse width: low pulse from the wrap back to idle at >= hi
        if x_hi is None or fa[-128] > lo:
            return "no low pulse (wrap code %d, hi %d)" % (fa[-128], hi)
        return (c(x_hi), c(x_hi)) if cond(c(x_hi)) else "pulse width %d not %s %d" % (
            c(x_hi), "<" if shorter else ">", time)
    if (kind, falling, binv) == (2, False, False):   # timeout: idle from the wrap until >= hi; fires once the time has
        if x_hi is None or fa[-128] > lo:            # passed, same stay
            return "no idle stay (wrap code %d, hi %d)" % (fa[-128], hi)
        return (time, c(x_hi) - 1) if time < c(x_hi) else "idle stay %d <= time %d" % (c(x_hi), time)
    if (kind, falling, binv) == (3, False, True):    # runt: samples a, b per clock; ends at the first b <= lo; the stay
        x_e = first(fb, lambda v: v <= lo)           # since the last a <= lo must stay below hi (b at that clock, a at
        x_a = max((x for x in codes if fa[x] <= lo), default=None)   # the end clock) and reach lo + 4 (RUNT_DEPTH)
        peak = None if x_e is None or x_a is None else max(fb[x_a], fa[x_e])
        ok = peak is not None and x_a < x_e and lo + 4 <= peak < hi
        return (c(x_e), c(x_e)) if ok else "no runt (hi %d lo %d)" % (hi, lo)
    if (kind, falling, binv) == (4, False, False):   # slope: first sample above lo to the first at >= hi
        x_lo = first(fa, lambda v: v > lo)
        if x_hi is None or x_lo is None or fa[-128] > lo:
            return "no slope (wrap code %d, hi %d lo %d)" % (fa[-128], hi, lo)
        el = c(x_hi) - c(x_lo)
        return (c(x_hi), c(x_hi)) if cond(el) else "slope time %d not %s %d" % (el, "<" if shorter else ">", time)
    if (kind, falling, binv) == (5, True, False):    # window, falling: inside set at the first sample in [lo+4, hi-4]
        x_w = first(fa, lambda v: v >= lo + 4)
        ok = x_w is not None and fa[x_w] <= hi - 4 and fa[-128] < lo + 4
        return (c(x_w), c(x_w)) if ok else "band %d < 8" % (hi - lo)
    return "no docs/33 rule for type %d falling %s binv %s" % (kind, falling, binv)


def tq_rows(name, d):
    """trigger-type lists (tests.rs v3stim_scenarios tq: Normal, CH1, K4 segmented 4, ramp '# ramp sh N',
    trig_runt SINGLE '# ramp binv 1'; take 0 = run take, takes 1.. = hold takes of segments 3 0 1 2, each a PASS window
    over the whole record).
    TQPOS (docs/33 §2.1): in every take the trigger sample (window sample -win_offset, docs/47
    section 7.3) lies tq_window clocks after the last ramp wrap before it (wrap = drop > half the
    span; lane 0 in DUAL; in SINGLE at reload 0 the samples of group a, every second one: the
    window may start on either sample of an element, so group a = the half that rises, b = ~ramp
    falls), in samples (samples_per_clock), within 3 samples (sampling phase of the wrap and of
    the event, SINGLE lane). The timeout list (type word [2:0] = 2) is exact (timeout_pos_ok):
    every hold take (segments 3 0 1 2) lies T + 1 clocks after the wrap (T = time row 0x39/0x3A),
    or, when its SEG_TIME minus the previous segment's is exactly H + 2, at the previous take's
    position + H + 2 clocks modulo the ramp period and no later than the idle stay's end; the run
    take lies at the position of one hold take. TQHOLD (docs/33 §1 holdoff row, §2.1 Holdoff):
    SEG_COUNT = 4; SEG_TIME (0x54/0x55/0x56[7:0], segment 0 = 0) of consecutive segments k-1, k
    differ by at least H + 2 (the holdoff H = 0x3B/0x3C; a real event fires H + 2 clocks after
    the last one or later; no tolerance below) and at most H + one ramp period (256 << sh; the
    next qualifying event after the holdoff) + 2 x (reload + 1) + 4 clocks; the holdoff is above
    the segment re-arm (asserted in tests.rs), so without it the spacing would be <= the re-arm."""
    text, tk = d["list"], d["takes"]
    w = list_rows(text)
    sh, binv = d["stim"].get("sh", 11), bool(d["stim"].get("binv", 0))
    rel = w.get(0x20, 0) | w.get(0x21, 0) << 16
    spc = samples_per_clock(w)
    win = tq_window(w, sh, binv)
    if isinstance(win, str) or len(tk) != 5:
        row("TQPOS", name, False, "rule %s, takes %d (want 5)" % (win, len(tk)))
        return
    lo_s, hi_s = win[0] * spc - 3, win[1] * spc + 3
    rd = d.get("reads", [])
    cnt = [r["value"] for r in rd if r["reg"] == 0x1C]
    tri = [r["value"] for r in rd if r["reg"] in (0x54, 0x55, 0x56)]
    sels = [3, 0, 1, 2]
    hold = w.get(0x3B, 0) | w.get(0x3C, 0) << 16
    period, tol = 256 << sh, 2 * (rel + 1) + 4
    reads_ok = cnt == [4] and len(tri) == 12
    ts = {}
    for i, sel in enumerate(sels if reads_ok else []):
        ts[sel] = (tri[3 * i + 2] & 0xFF) << 32 | tri[3 * i + 1] << 16 | tri[3 * i]
    ok, got, offs = True, [], []
    for k, (x, r) in enumerate(zip(tk, take_rows(text))):
        t, v = trigger_index(r), lanes(x)[0]
        step = 2 if binv else 1
        first = 0 if step == 1 or mean_step(v[0::2]) > 0 else 1   # window index of 1st group a sample
        a = v[first::step]
        half = span(a) / 2
        wraps = [first + i * step for i in range(1, len(a))
                 if a[i - 1] - a[i] > half and first + i * step <= t]
        off = t - wraps[-1] if wraps and t < len(v) else None
        offs.append(off)
        ok = ok and off is not None and lo_s <= off <= hi_s
        got.append("t%d %s" % (k, "no wrap" if off is None else off))
    want = "want %.1f..%.1f" % (lo_s, hi_s)
    if w.get(0x3F, 0) & 7 == 2:
        time = w.get(0x39, 0) | w.get(0x3A, 0) << 16
        ok = timeout_pos_ok(offs, ts, sels, (time + 1) * spc, win[1] * spc, (hold + 2) * spc, period * spc)
        want = "want exactly T + 1 = %.1f, or H + 2 after the previous trigger (<= %.1f)" % (
            (time + 1) * spc, win[1] * spc)
    row("TQPOS", name, ok, "type word 0x%x: trigger %s samples after the wrap, %s" %
        (w.get(0x3F, 0), ", ".join(got), want))
    if not reads_ok:
        row("TQHOLD", name, False, "SEG_COUNT %s (want [4]), %d SEG_TIME reads (want 12)" %
            (cnt, len(tri)))
        return
    gaps = [ts[k] - ts[k - 1] for k in (1, 2, 3)]
    ok = ts[0] == 0 and all(hold + 2 <= g <= hold + period + tol for g in gaps)
    row("TQHOLD", name, ok, "holdoff %d clocks, period %d: segment gaps %s (want %d..%d, tol %d "
        "above only), seg 0 time %d" % (hold, period, gaps, hold + 2, hold + period, tol, ts[0]))


def timeout_pos_ok(offs, ts, sels, at_t, stay_end, held, period):
    """TQPOS of the timeout list: offs = trigger samples after the wrap of the run take, then the hold
    takes of segments `sels`; ts = their SEG_TIME clocks; at_t = T + 1, stay_end = the idle stay's
    last sample, held = H + 2, period = the ramp period, all in samples (docs/33 section 2.1)"""
    if len(offs) != len(sels) + 1 or None in offs:
        return False
    for i, sel in enumerate(sels):
        off = offs[1 + i]
        if off == at_t:
            continue
        if sel - 1 not in ts or ts[sel] - ts[sel - 1] != held or off > stay_end:
            return False
        if off != (offs[1 + sels.index(sel - 1)] + held) % period:
            return False
    return offs[0] in offs[1:]


# the NONE rows (tests.rs v3stim_scenarios 'row_*'; the list = the bus log of the fpgamap
# function the fw uses; R reads in list order). Bits: docs/46 section 3 (status 0x0E, events 0x0F).
ST_DONE_ANY, ST_TRIG_WAIT = 0x02, 0x04
EV_RECORD_DONE, EV_UNDERRUN, EV_OVERRUN = 0x01, 0x08, 0x10
STATS_WINDOW = 1 << 23        # docs/37 counter: window = 2 ticks = 2^23 core clocks
MEAN_RAMP = -1                # trig_mean integer part (8.8 high byte) of whole sawtooth periods (none_rows TRIGMEAN)
TRIG_LATENCY = 6              # docs/47 section 3 state PRE; the number = fpga/hds307s/trigger.py Trigger.LATENCY


def reads_of(d, reg):
    return [r["value"] for r in d.get("reads", []) if r["reg"] == reg]


def cut_wait_us(text):
    """row_take_short: the list's 'D us' between the last restart (W 10) before the first stop request (W 14 0001) and it"""
    us = 0.0
    for p in (ln.split() for ln in text.splitlines()):
        if p[:2] == ["W", "10"]:
            us = 0.0
        elif p == ["W", "14", "0001"]:
            break
        elif p[:1] == ["D"]:
            us += float(p[1])
    return us


# ---- the LCD pins of the compositor (compose.py), decoded from replay.py 'L' captures -------------------------------------
# lcd_q (cosim_top.v lcd_q) = {1'b0, de, vsync, hsync, rgb[15:0]}: rgb = bits 15:0, hsync 16, vsync 17, de 18, sync active low
# (compose.py stage 4: hsync.eq(~hs3), vsync.eq(~vs3)); a frame = the pixel clocks between two vsync falling edges, a picture
# row = one de run (compose.py: picture lines 17..256, 320 columns)


def lcd_frame(words):
    """the first complete frame of a pin capture -> rows of RGB565 (one list per de run), None when no two vsync edges"""
    v = [(w >> 17) & 1 for w in words]
    edges = [i for i in range(1, len(v)) if v[i - 1] == 1 and v[i] == 0]
    if len(edges) < 2:
        return None
    rows, run, pd = [], None, 0
    for w in words[edges[0]:edges[1]]:
        de = (w >> 18) & 1
        if de:
            if not pd:
                run = []
                rows.append(run)
            run.append(w & 0xFFFF)
        pd = de
    return rows


def span_rows(name, d):
    """row_span3 (three span words at column 150 on lanes 0..2 through span_ptr {lane [11:9], column [8:0]} + span_data,
    cmd_span_swap, two EVENTS reads around span_ptr lane 7; the LCD checks of this list are the ui_* lists, UIFRAME):
      SPAN3EVENT  EVENTS read 1 (after the swap): [2] span swap = 1, [4] stream overrun = 0; read 2 (span_ptr = lane 7):
                  [4] = 1 (docs/46 row 0x68: an absent lane sets event [4])."""
    ev = reads_of(d, 0x0F)
    row("SPAN3EVENT", name, len(ev) == 2 and ev[0] >> 2 & 1 == 1 and ev[0] >> 4 & 1 == 0 and ev[1] >> 4 & 1 == 1,
        "events after the swap / after span_ptr lane 7: %s" % ["0x%02x" % e for e in ev])


# ---- ui_* lists: the fw's own display writes (mcu/fpgamap/src/tests.rs ui_lists) replayed on the top ------------
# Expected frame of the n-th 'L' capture of <list> = EXP_DIR/<list>_<n>.rgb565 (RGB565 big-endian, 320 x 240 row-major,
# glass::compose::Layers::row over the overlay words the list wrote); PNG of the decoded LCD pins = OUT_DIR/<list>_<n>.png.
EXP_DIR = os.path.join(os.path.dirname(os.path.abspath(__file__)), "v3")
OUT_DIR = [None]
UI_W, UI_H = 320, 240


def write_png(path, rows):
    """RGB565 rows -> a truecolour PNG (stdlib zlib / struct only)"""
    import struct
    import zlib
    raw = bytearray()
    for r in rows:
        raw.append(0)
        for w in r:
            raw += bytes(((w >> 11 & 31) * 255 // 31, (w >> 5 & 63) * 255 // 63, (w & 31) * 255 // 31))

    def chunk(tag, data):
        c = struct.pack(">I", len(data)) + tag + data
        return c + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", len(rows[0]), len(rows), 8, 2, 0, 0, 0))
    with open(path, "wb") as fh:
        fh.write(png + chunk(b"IDAT", zlib.compress(bytes(raw), 6)) + chunk(b"IEND", b""))


def frame_diff(got, want):
    """(differing pixels of 76800, first (x, y, got, want) or None); got = rows (None = no frame), want = 240 rows"""
    if got is None or len(got) != UI_H or any(len(r) != UI_W for r in got):
        return UI_W * UI_H, None
    bad = [(x, y, got[y][x], want[y][x]) for y in range(UI_H) for x in range(UI_W) if got[y][x] != want[y][x]]
    return len(bad), (bad[0] if bad else None)


def first_text(first):
    return "none" if first is None else "(%d,%d,0x%04x,0x%04x)" % first


def read_expected(name, n):
    try:
        raw = open(os.path.join(EXP_DIR, "%s_%d.rgb565" % (name, n)), "rb").read()
    except OSError:
        return None
    if len(raw) != UI_W * UI_H * 2:
        return None
    w = [raw[i] << 8 | raw[i + 1] for i in range(0, len(raw), 2)]
    return [w[y * UI_W:(y + 1) * UI_W] for y in range(UI_H)]


XY_COLOUR = 0xA3DF                        # docs/39 section 1 layers: the XY dot
XY_COL, XY_ROW, XY_SIZE = 61, 19, 200     # its box: screen columns 61..260, rows 19..218


def overlay_codes(text):
    """the 320 x 240 overlay codes the list wrote (docs/39 section 1 overlay: 0x03 = word address, each 0x01 word = 4 pixels, pixel
    4 w + k = nibble k, then the address + 1, 19199 -> 0); a pixel never written = None"""
    px, ptr = [None] * (UI_W * UI_H), 0
    for p in (ln.split() for ln in text.splitlines()):
        if p[:2] == ["W", "03"]:
            ptr = int(p[2], 16)
        elif p[:2] == ["W", "01"]:
            v = int(p[2], 16)
            px[4 * ptr:4 * ptr + 4] = [v >> 4 * k & 15 for k in range(4)]
            ptr = (ptr + 1) % (UI_W * UI_H // 4)
    return px


def xy_dots(text, stim):
    """XYDOTS: the screen pixels (x, y) that show an XY dot, or a reason string when the list draws none. docs/38 section 1: per element (CH1,
    CH2) y = ((s + off) * scale >> 10) + pos per channel, a dot only when both lie in -100..99, plane column 100 + y1, row 99 - y2,
    plane bit column / 2 = 2 screen columns; docs/39 section 1: box at column 61, row 19, visible where the overlay code is 0. Samples: the
    sawtooth on both groups, b = a + bofs codes (cosim_top.v), through fe_code; the record holds a whole ramp period and at least one
    element per ramp code, so every one of the 256 code pairs is drawn."""
    w = list_rows(text)
    clocks = (w.get(0x20, 0) | w.get(0x21, 0) << 16) + 1
    if not w.get(0xD0, 0) & 1 or w.get(0xA0, 0) & 3 != 3 or w.get(0x22, 0) & 1 or w.get(0x23, 0) & 1:
        return "XY off, a channel off or not DUAL"
    if clocks > 1 << stim["sh"] or (w.get(0x16, 0) + 1 + w.get(0x18, 0)) * clocks < 256 << stim["sh"]:
        return "the record does not hold every ramp code"
    key, dots = overlay_codes(text), set()

    def y(s, ch):
        off, scale, pos = (w.get(0xD1 + 3 * ch + k, 0) for k in range(3))
        return ((s + s16(off)) * scale >> 10) + s16(pos)
    for x in range(256):
        a, b = fe_code(w, "a", s8(x)), fe_code(w, "b", s8(x + stim.get("bofs", 0)))
        if a is None or b is None:
            return "no front-end rows (0x2C/0x2D) or a GND lane"
        y1, y2 = y(a, 0), y(b, 1)
        if -100 <= y1 <= 99 and -100 <= y2 <= 99:
            sx, sy = XY_COL + 2 * ((100 + y1) // 2), XY_ROW + 99 - y2
            dots.update((c, sy) for c in (sx, sx + 1) if key[sy * UI_W + c] == 0)
    return dots or "no dot inside the box"


def xy_rows(name, d):
    """XYDOTS <list>: in every 'L' capture the pixels of the XY box with an overlay code 0 that have the dot colour are
    exactly xy_dots (missing / extra counted apart). Returns the dots for the UIFRAME expectation (empty set: none)."""
    dots, frames = xy_dots(d["list"], d["stim"]), [lcd_frame(c["words"]) for c in d.get("lcd", [])]
    if isinstance(dots, str) or not frames:
        row("XYDOTS", name, False, dots if isinstance(dots, str) else "no LCD capture")
        return set()
    key, det, ok = overlay_codes(d["list"]), [], True
    for n, f in enumerate(frames):
        if f is None or len(f) != UI_H or any(len(r) != UI_W for r in f):
            ok = False
            det.append("capture %d: no complete frame" % n)
            continue
        got = {(x, y) for y in range(XY_ROW, XY_ROW + XY_SIZE) for x in range(XY_COL, XY_COL + XY_SIZE)
               if f[y][x] == XY_COLOUR and key[y * UI_W + x] == 0}
        ok = ok and got == dots
        det.append("capture %d: %d dot pixels, %d missing %s, %d extra %s" % (
            n, len(got), len(dots - got), sorted(dots - got)[:2], len(got - dots), sorted(got - dots)[:2]))
    row("XYDOTS", name, ok, "want %d dot pixels; %s" % (len(dots), "; ".join(det)))
    return dots


def ui_rows(name, d, load=None):
    """UIFRAME <list> <n>: every 'L' capture decoded (lcd_frame) equals its expected frame file pixel for pixel; diff=<k>/76800
    and the first differing pixel (x, y, rtl, expected); the decoded frame is written as <list>_<n>.png. UISHOT <list>: the
    words popped from the 0x63 shot FIFO (replay.py 'N') are the 76800 pixels of the LCD-pin frame of the same list."""
    frames = []
    dots = xy_rows(name, d) if name == "ui_xy" else ()
    files = 0                                   # expected frame files <list>_0, _1, ... of the checked-in list
    while os.path.exists(os.path.join(EXP_DIR, "%s_%d.rgb565" % (name, files))):
        files += 1
    if files != len(d.get("lcd", [])):          # a list that lost its L op would otherwise judge no frame at all
        ROWS.append(False)
        print("UIFRAME %s - FAIL captures %d, expected frame files %d" % (name, len(d.get("lcd", [])), files))
    for n, c in enumerate(d.get("lcd", [])):
        got = lcd_frame(c["words"])
        frames.append(got)
        want = read_expected(name, n)
        for x, y in dots if want else ():          # ui_xy: the file is the picture without the dots
            want[y][x] = XY_COLOUR
        if want is None:
            diff, first = UI_W * UI_H, None
            detail = "no expected frame file %s_%d.rgb565" % (name, n)
        else:
            diff, first = frame_diff(got, want)
            detail = ""
        if got is not None and len(got) == UI_H and all(len(r) == UI_W for r in got) and OUT_DIR[0]:
            write_png(os.path.join(OUT_DIR[0], "%s_%d.png" % (name, n)), got)
        ROWS.append(diff == 0)
        print("UIFRAME %s %d %s diff=%d/76800 first=%s%s" % (name, n, "PASS" if diff == 0 else "FAIL", diff, first_text(first),
                                                              " " + detail if detail else ""))
    shot = [w for p in d.get("pops", []) if p["reg"] == 0x63 for w in p["words"]]
    if shot:
        lcd = frames[-1] if frames else None
        want = None if lcd is None or len(lcd) != UI_H or any(len(r) != UI_W for r in lcd) else lcd
        if len(shot) != UI_W * UI_H or want is None:
            diff, first = UI_W * UI_H, None
        else:
            diff, first = frame_diff([shot[y * UI_W:(y + 1) * UI_W] for y in range(UI_H)], want)
        ok = diff == 0
        ROWS.append(ok)
        print("UISHOT %s %s popped=%d/76800 diff=%d/76800 first=%s" % (name, "PASS" if ok else "FAIL", len(shot), diff,
                                                                        first_text(first)))


def none_rows(name, d):
    """row_status_events (base start, Auto, DUAL, ramp sh 11, one display take; window::ready = one STATUS read; three
    events::EventCounts::poll reads, each followed by a clear write of every defined bit):
      DONEANY   STATUS [1] done_any = 1 after the take (a finished record exists).
      TRIGWAIT  STATUS [2] = 1 (docs/46 section 3: the ramp crosses the level once per 4.2 ms period, inside the 0.537 s auto timeout).
      EVRECDONE poll 1 [0] record done = 1.
      EVUNDER   poll 2 [3] = 0 (no FIFO read since the clear), poll 3 [3] = 1 (one pop after the release = an empty FIFO).
    row_trig_mean (base start, ramp sh 11, 80 ms > two mean periods of 2^22 clocks, trigger.py mean_bits):
      TRIGMEAN  0x3D and 0x3E = 8.8 fixed point (docs/46 row 0x3D: codes x 256, mean over 2^22 clocks; the low byte is
                the fraction, Acquire::read_trig_means takes the integer part = the high byte, i16 >> 8). The mean window
                (2^22 clocks) holds 2^22 / (256 << sh) whole ramp periods, each code 2^sh clocks, so total = 2^14 x S
                whatever the phase, S = the sum of the front-end output over the 256 pad codes (fe_code: offset, clamp,
                gain of the list's 0x24..0x2D rows; bofs / binv permute the codes), and the 16-bit read = S exactly
                (list gains 0x3C3 / 0x3BB: S = -119 / -118 = 0xFF89 / 0xFF8A). Integer part (high byte) = -1 each.
      TRIGWAIT  STATUS [2] = 1 (Acquire::read_trig_state = true).
    row_cmd_force (Normal tb 3, '# ramp on 0' = flat input; the take is written before the force, 'P' pops it):
      CMDFORCE  STATUS before acquire::force_trigger: done_any 0 and trig_wait [2] = 1 (docs/33 section 1 row trig_wait: the
                source CH1's enable until the 64th auto tick after the last real event, and power-up counts as one: 2^26
                clocks = 537 ms; the read is ~2 ms after power-up); after it: done_any 1 and trig_wait still 1 (forced
                events do not restart it, same row); the
                one pending take completes with samples (no BAD take; judge()).
    row_ref_ptr (refwave::upload slot 3: span_ptr lane 6 + 300 words, the port wraps to lane 3):
      REFPTR    poll 1 [4] stream overrun = 0 (a wrap by data words never sets it), poll 2 after span_ptr lane 6 column 300 [4] = 1
                (docs/46 §3: a pointer row written beyond its stream).
    row_stats (base start DUAL, 400 ms: the second counter window after the first edge levels, 302-369 ms, docs/37; stats_regs snap + read_stats ch 0, 1 = 8 reads: events
    hi, lo, ticks hi, lo per channel):
      STATS     per channel: events in {floor(2^23 / P) - 1, floor(2^23 / P)}, ticks = events x P within 2 x (reload + 1)
                + 4 clocks (docs/37 counter), P = the ramp period 256 << sh clocks.
    row_take_short (K32 DUAL deep, tb 18 = reload 249; start::stop 53 ms after the arm, then window::take,
    start::screen_part = R 0x5D, R 0x5A, R 0x5C while the record is taken, 'P' pops; then start::resume and the same for the
    next record):
      TAKESHORT cut record (docs/47 section 4, stop request, deep: the record ends at once with what was written; section 3
                record information: stopped after its trigger element = triggered 1, take_ref does not move):
                take_triggered 1; elements after the trigger 0 < after < post; elements before it in [pre, pre + TRIG_LATENCY +
                one ramp period in elements + 1] (section 3: armed when the ring holds pre + TRIG_LATENCY elements, then the
                ramp crosses the level once per 256 << sh clocks; + 1 = the element still being formed); take_len = the list's own wait
                between the arm and the stop request in elements, - 3 (DROP: SETTLE_CLOCKS, the one element after them, the
                one in flight at the stop) .. + 2 (the bus writes). EXTENT cannot judge the cut record's lengths.
                Complete record after resume: triggered 1, the full ring, post elements after the trigger (EXTENT too).
                Both: the three reads = the 'P' take's own (docs/47 section 7.3: they hold from the grant to the next one)."""
    st, ev = reads_of(d, 0x0E), reads_of(d, 0x0F)
    if name == "row_status_events":
        if len(st) != 1 or len(ev) != 3:
            row("STATEV", name, False, "%d STATUS / %d events reads (want 1 / 3)" % (len(st), len(ev)))
            return
        s = st[0]
        evs = "events polls " + " ".join("0x%02x" % e for e in ev)
        row("DONEANY", name, s & ST_DONE_ANY != 0, "STATUS 0x%04x after the take" % s)
        row("TRIGWAIT", name, s & ST_TRIG_WAIT != 0, "STATUS 0x%04x after the take" % s)
        row("EVRECDONE", name, ev[0] & EV_RECORD_DONE != 0, evs)
        row("EVUNDER", name, ev[1] & EV_UNDERRUN == 0 and ev[2] & EV_UNDERRUN != 0, evs)
    elif name == "row_trig_mean":
        rd = reads_of(d, 0x3D) + reads_of(d, 0x3E)
        w = list_rows(d["list"])
        fe = [[fe_code(w, g, x) for x in range(-128, 128)] for g in ("a", "b")]
        want = [sum(c) if None not in c else None for c in fe]           # the 8.8 mean = S (docstring)
        ok = len(rd) == 2 and None not in want and [s16(v) for v in rd] == want \
            and [s16(v) >> 8 for v in rd] == [MEAN_RAMP, MEAN_RAMP]
        row("TRIGMEAN", name, ok, "trig_mean ch1, ch2 %s = integer %s (want %s, integer %d each)"
            % (["0x%04x" % v for v in rd], [s16(v) >> 8 for v in rd],
               ["0x%04x" % (x & 0xFFFF) if x is not None else None for x in want], MEAN_RAMP))
        row("TRIGWAIT", name, len(st) == 1 and st[0] & ST_TRIG_WAIT != 0, "STATUS %s" % ["0x%04x" % s for s in st])
    elif name == "row_cmd_force":
        ok = len(st) == 2 and st[0] & (ST_DONE_ANY | ST_TRIG_WAIT) == ST_TRIG_WAIT \
            and st[1] & (ST_DONE_ANY | ST_TRIG_WAIT) == ST_DONE_ANY | ST_TRIG_WAIT \
            and len(d["takes"]) == 1 and d["takes"][0] is not None and all(d["takes"][0]["lanes"])
        row("CMDFORCE", name, ok, "STATUS before / after the force %s, takes %d" %
            (["0x%04x" % s for s in st], len(d["takes"])))
    elif name == "row_ref_ptr":
        ok = len(ev) == 2 and ev[0] & EV_OVERRUN == 0 and ev[1] & EV_OVERRUN != 0
        row("REFPTR", name, ok, "events after the upload / after span_ptr lane 6 column 300: %s" % ["0x%02x" % e for e in ev])
    elif name == "row_take_short":
        got = list(zip(reads_of(d, 0x5D), reads_of(d, 0x5A), reads_of(d, 0x5C)))
        rows = take_rows(d["list"])
        if len(got) != 2 or len(d["takes"]) != 2:
            row("TAKESHORT", name, False, "%d TAKE_REF / TAKE_LEN / TAKE_START groups, %d takes (want 2 / 2)" %
                (len(got), len(d["takes"])))
            return
        clocks = reload_of(d["list"]) + 1                        # core clocks per element (DUAL)
        per_el = -(-(256 << d["stim"].get("sh", 11)) // clocks)
        written = cut_wait_us(d["list"]) * 125 / clocks
        why, det = [], []
        for k, ((ref, n, start), t, r) in enumerate(zip(got, d["takes"], rows)):
            ring, pre, post = ring_elements(r[0x1B], t["fmt"]), r[0x16], r[0x18]
            before = ((ref & 0x7FFF) - start) % ring
            after = n - 1 - before
            det.append("%s: take_len %d = %d + trigger + %d" % (("cut", "complete")[k], n, before, after))
            if (ref & 0x7FFF, ref >> 15, n, start) != (t["take_ref"], t["triggered"], t["take_len"], t["take_start"]):
                why.append("record %d: the reads differ from the take's own" % k)
            if not ref >> 15:
                why.append("record %d not triggered" % k)
            if k == 0 and not (r["stop"] and 0 < after < post and pre <= before <= pre + TRIG_LATENCY + per_el + 1
                               and written - 3 <= n <= written + 2):
                why.append("cut: want %d..%d before, 1..%d after, take_len %.0f - 3 .. + 2, stop request %d" % (
                    pre, pre + TRIG_LATENCY + per_el + 1, post - 1, written, r["stop"]))
            if k == 1 and not (n == ring and after == post):
                why.append("complete: want take_len %d with %d after the trigger" % (ring, post))
        row("TAKESHORT", name, not why, "; ".join(det + why))
    elif name == "row_stats":
        rd = [r["value"] for r in d.get("reads", [])]
        w = list_rows(d["list"])
        rel = w.get(0x20, 0) | w.get(0x21, 0) << 16
        per = 256 << d["stim"].get("sh", 11)
        want = STATS_WINDOW // per
        tol = 2 * (rel + 1) + 4
        if len(rd) != 8:
            row("STATS", name, False, "%d stats reads (want 8)" % len(rd))
            return
        got, ok = [], True
        for ch in (0, 1):
            h = rd[4 * ch:4 * ch + 4]
            events = (h[1] << 16 | h[0]) & ((1 << 26) - 1)       # low word first (docs/46)
            ticks = (h[3] << 16 | h[2]) & ((1 << 27) - 1)
            ok = ok and events in (want - 1, want) and abs(ticks - events * per) <= tol
            got.append("ch%d events %d ticks %d" % (ch + 1, events, ticks))
        row("STATS", name, ok, "%s (want events %d or %d, ticks = events x %d +- %d)" %
            (", ".join(got), want - 1, want, per, tol))
    else:
        row("ROWLIST", name, False, "no rule")      # a new or renamed row_* list gets no verdict from silence


# gen_rows (interface, not a run): fpga/hds307s/gen.py PIN_OF_BIT (DAC pin carrying code bit k), docs/46 rows 0x8D
# cmd_gen_restart (the next word is point 0, whatever its data) and 0x8E gen_data (address wraps at 1024), 0xA8
# cmd_gen_apply (no waveform row acts without it), docs/42 section 3 the 40-bit phase, docs/42 §1 DAC clock 125 MHz
GEN_PIN_OF_BIT = (0, 1, 7, 13, 6, 10, 5, 12, 4, 9, 3, 8, 2, 11)
GEN_POINTS, GEN_PHASE_BITS, DAC_NS = 1024, 40, 8


def gen_code(raw):
    """probe1 word (DAC register in pin order) -> 14-bit code"""
    return sum(((raw >> p) & 1) << k for k, p in enumerate(GEN_PIN_OF_BIT))


def gen_raw(code):
    return sum(((code >> k) & 1) << p for k, p in enumerate(GEN_PIN_OF_BIT))


def gen_stage(wave, gain, offset):
    """docs/42 §1 output stage: clamp(((wave - 8192) x gain) >> 16 + 8192 + offset, 0..16383)"""
    return min(16383, max(0, (((wave - 8192) * gain) >> 16) + 8192 + offset))


def gen_list(text):
    """the list's table (W 8d = point address 0, W 8e = point at the address, then + 1 mod 1024) and per 'S n gap' op:
    n, gap, the rows as of the last apply command (W a8, docs/46 row 0xA8: a row written after it has no effect yet) and
    the burst commands (W a9) since the previous S op"""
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
    """runs of equal points from point 0 in table order: [(value, points)]; None if point 0 is not a run start or the
    run values are not distinct (the order rule needs each level once per cycle)"""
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
    """one S block -> dict: runs [(level index | None, first sample, samples)], level count m, cycle P (ns), dwell (ns)
    per level, settings; expected codes = the table levels through gen_stage with the applied rows. None = not judgeable: also
    with noise on (gen_mode [4:2], docs/46 row 0x87), which moves every code, or with the ramp on (gen_mode [5]: the step and
    the gain move at every tick)"""
    lv = gen_levels(pts)
    r = b["rows"]
    gain, off = r.get(0x88, 0), r.get(0x8F, 0) & 0x3FFF
    off = off - 0x4000 if off & 0x2000 else off                         # gen_offset 14-bit signed (regmap_v3.py 0x8F)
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
                period=(r.get(0x8B, 0) | r.get(0x8C, 0) << 16) + 1)          # docs/46 row 0x8B: the row = period - 1


def gen_bursts(g, start_idle=False):
    """docs/42 §3 burst gate on one block: idle = a point-0 run longer than one played point-0 dwell (the gate holds
    phase 0); a burst = the runs between two idle runs; its start = its first non-point-0 sample - the point-0 dwell
    (a burst starts at phase 0, the idle level and its own first point-0 dwell are one run), its end = the next idle
    run's first sample. start_idle: the block continues an idle state (its first point-0 run is idle at any length).
    Returns (bursts [(start ns, end ns, full cycles, order ok)], lead samples before the first idle run, trailing
    non-idle samples after the last idle run, unknown-code samples)"""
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


def gen_rows(name, d):
    """row_gen_table (gen::Upload start / sample x 8192 / finish of the 8-level staircase tests.rs level(i), File slot,
    976.5625 kHz = phase step 2^33 = 128 DAC clocks per cycle, then 'S 300 8'):
      GENTABLE  every sample is a table level through the docs/42 §1 output stage (gain 0x88, offset 0x8F, levels =
                the uploaded points, distinct point 0), consecutive levels follow the table order (level j -> j + 1, the
                last -> point 0), every level seen, every inner run lasts its points x P / 1024 within one sample gap
                + 1 DAC clock (P = 2^40 / phase step DAC clocks), and the point-0 run starts after
                the first run lie k x P apart over the whole block within one sample gap (total period,
                2 % off fails);
                sample count = the S op's n.
    row_gen_burst (+ gen::mod_hw Burst: count N 0x8A, period - 1 0x8B/0x8C DAC clocks, gen_mode 0x87 [1:0] = 1, then the apply
    command 0xA8, docs/42 §2; 'D 2', 'S 2600 8'):
      GENBURST  docs/42 §3: the block starts idle (gate on: no plain playback left), >= 2 complete bursts, each exactly N full cycles in table order from point 0 back to the idle point-0
                level, N x P long within 2 DAC clocks + one gap; successive starts one period apart within 2 DAC clocks
                + one gap; every sample a table level; no point-0 run is missing between bursts (no idle = no burst).
    row_gen_manual (gen::mod_hw with the manual start, gen_mode 3; 'D 2', 'S 800 8'; gen::mod_trigger = one burst
    command 0xA9 before each later S block):
      GENMANUAL block 0: idle throughout (> one period: no automatic start); each later block (one
                W a9 before it, gen_mode [1:0] still 3): starts idle, exactly one burst of N cycles (as GENBURST), idle
                to the block end (no second start in more than one period)."""
    pts, blocks = gen_list(d["list"])
    sm = d.get("samples", [])
    tag = {"row_gen_table": "GENTABLE", "row_gen_burst": "GENBURST", "row_gen_manual": "GENMANUAL"}.get(name, "GEN?")
    if len(sm) != len(blocks) or any(len(s["raw"]) != b["n"] for s, b in zip(sm, blocks)):
        row(tag, name, False, "sample blocks %s, list S ops %s (replay.py S conservation)" %
            ([len(s["raw"]) for s in sm], [b["n"] for b in blocks]))
        return
    gs = [gen_block(pts, b, s["raw"]) for b, s in zip(blocks, sm)]
    if not gs or None in gs:
        row(tag, name, False, "table / applied settings not judgeable (point 0 not distinct, step 0, gen_on 0 or noise on)")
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
        row("GENTABLE", name, ok, "%d samples, %d unknown codes, level sequence %s, "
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
        row("GENBURST", name, ok, "mode %d count %d period %d clk (P %.0f ns): bursts %s, start spacing %s ns, lead %d, "
            "trailing %d, unknown %d" % (g["mode"], g["count"], g["period"], g["p_ns"], fmt(bl),
                                          [round(x) for x in sp], lead, trail, unknown))
    elif name == "row_gen_manual":
        det, ok = [], gs[0]["mode"] & 3 == 3 and len(gs) >= 2        # block 0 idle alone never sees a manual burst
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
        row("GENMANUAL", name, ok, "; ".join(det))
    else:
        row(tag, name, False, "no rule")


# ser_rows (tests.rs v3stim_scenarios ser_*): headers '# ser uart period T frame F
# want b1 [b2]', '# ser stim m1 m2 ..' (table messages, bytes joined by '+'). Lane 0 = CH1 (DUAL),
# samples_per_clock; the trigger sample = window sample -win_offset (docs/47 section 7.3). Hit point (docs/33 §2.2 mode 0): samples at (T >> 1) +
# i x T clocks after the start edge (UART pair framing: the grid restarts at each byte's start edge), the hit at the last
# sample of the last byte (i = F - 1)
# + a few clocks of pipeline; tolerance T / 4 clocks (table point quantization + pipeline + sample spacing; one bit
# cell off = T, a frame off >= F T).
def ser_headers(text):
    h = {}
    for ln in text.splitlines():
        p = ln.split()
        if p[:3] == ["#", "ser", "uart"]:
            h.update(period=int(p[4]), frame=int(p[6]), want=[int(x, 16) for x in p[8:]])
        elif p[:3] == ["#", "ser", "stim"]:
            h["stim"] = [[int(b, 16) for b in m.split("+")] for m in p[3:]]
    return h


def uart_frames(v, tb):
    """8N1 frames of one lane: [(start edge in samples, byte | None)]: a fall through the mid threshold (half way
    between the last high and the first low sample) while not inside a frame, bits read at the cell centres
    e + (k + 0.5) tb; byte None when the start bit is not low or the stop bit not high. Decoding starts after the
    first idle run of > 10 bit cells (a frame holds at most 9 high cells in a row: data ff + stop), so a take that
    begins inside a frame is not read from a data bit as a start bit (ser_uart2: '-- eb' before the sync)"""
    th = (max(v) + min(v)) / 2
    hi = [x > th for x in v]
    run, i = 0, 0
    while i < len(v) and not (run > 10 * tb and not hi[i]):
        run = run + 1 if hi[i] else 0
        i += 1
    out, i = [], max(i, 1)
    while i < len(v):
        if hi[i - 1] and not hi[i]:
            e = i - 0.5
            c = [int(round(e + (k + 0.5) * tb)) for k in range(10)]
            if c[-1] >= len(v):
                break
            b = [hi[x] for x in c]
            out.append((e, sum(b[1 + k] << k for k in range(8)) if not b[0] and b[9] else None))
            i = c[-1]
        i += 1
    return out


def ser_rows(name, d):
    text = d["list"]
    h, w = ser_headers(text), list_rows(text)
    if not {"period", "frame", "want", "stim"} <= set(h):
        row("SERHIT" if not name.endswith("_miss") else "SERMISS", name, False, "headers %s" % sorted(h))
        return
    spc = samples_per_clock(w)
    t, f, want = h["period"], h["frame"], h["want"]
    stim_bytes = {b for m in h["stim"] for b in m}
    tk = d["takes"]
    if len(tk) != 1 or tk[0] is None or not all(tk[0]["lanes"]):
        row("SERHIT" if not name.endswith("_miss") else "SERMISS", name, False, "takes %s (want one with samples)" %
            [None if x is None else x["take_len"] for x in tk])
        return
    t0 = trigger_index(take_rows(text)[0])
    fr = uart_frames(lanes(tk[0])[0], t * spc)
    got = [b for _, b in fr]
    clean = len(fr) > 0 and all(b in stim_bytes for b in got)
    if name.endswith("_miss"):
        st = [r["value"] for r in d.get("reads", []) if r["reg"] == 0x0E]
        pairs = [got[k - len(want) + 1:k + 1] for k in range(len(want) - 1, len(got))]
        ok = len(st) == 2 and st[0] & ST_DONE_ANY == 0 and st[1] & ST_DONE_ANY != 0 and clean and want not in pairs \
            and set(got) == stim_bytes
        row("SERMISS", name, ok, "STATUS before / after the force %s; forced take frames %s (stimulus %s, want %s absent)"
            % (["0x%04x" % x for x in st], " ".join("--" if b is None else "%02x" % b for b in got),
               " ".join("+".join("%02x" % b for b in m) for m in h["stim"]), "+".join("%02x" % b for b in want)))
        return
    off = ((t >> 1) + (f - 1) * t) * spc
    tol = t / 4 * spc
    k = min(range(len(fr)), key=lambda j: abs(t0 - (fr[j][0] + off))) if fr else None
    dev = None if k is None else t0 - (fr[k][0] + off)
    msg = None if k is None or k < len(want) - 1 else got[k - len(want) + 1:k + 1]
    # UART pair: after a byte the frame waits without a time limit for the next start edge, so the
    # bytes of the message may lie any gap apart (a message of one byte is one frame)
    ok = clean and k is not None and abs(dev) <= tol and msg == want
    row("SERHIT", name, ok, "trigger sample %d: message %s ends %s samples before it (frame start %s + %.1f), deviation %s "
        "(tol %.1f samples = T / 4, T %d clocks, %.4f samples per clock); take frames %s" %
        (t0, None if msg is None else "+".join("--" if b is None else "%02x" % b for b in msg),
         None if k is None else "%.1f" % (t0 - fr[k][0]), None if k is None else "%.1f" % fr[k][0], off,
         None if dev is None else "%.1f" % dev, tol, t, spc, " ".join("--" if b is None else "%02x" % b for b in got)))


def bus_headers(text):
    """'# ser bus B cell T want m1 [m2]', '# ser stim m1 m2 ..' -> (bus, wanted message, set of the table's messages), a message = its
    hex fields joined by '+'"""
    bus, want, stim = None, None, set()
    for p in (ln.split() for ln in text.splitlines()):
        if p[:3] == ["#", "ser", "bus"]:
            bus, want = p[3], "+".join(p[7:])
        elif p[:3] == ["#", "ser", "stim"]:
            stim = set(p[3:])
    return bus, want, stim


def hysteresis(v, hi, lo):
    """docs/33 section 1 hysteresis state per sample: 1 at >= hi, 0 at <= lo, else held (before the first of the two: the nearer level)"""
    out, st = [], int(2 * v[0] > hi + lo)
    for x in v:
        st = 1 if x >= hi else 0 if x <= lo else st
        out.append(st)
    return out


def can_frames(data, n, bit, active):
    """docs/33 section 2.2 mode 0 with CAN framing on the states of one line: a start edge (to the state `active`) after 6 idle cells (seen at
    their centres = 5.5 bits unchanged), samples in the cell middles, the grid restarts at every start edge, the bit after 5 equal
    ones is a stuff bit, a 6th equal one drops the frame. bit = samples per bit. [(instant of the n-th bit in samples, bits)]; the
    instant of an edge = half way between the last old and the first new sample"""
    out, i, last = [], 1, 0
    while i < len(data):
        if data[i] == data[i - 1]:
            i += 1
            continue
        rest, last = i - last, i
        if data[i] != active or rest < 5.5 * bit:
            i += 1
            continue
        t, edge, bits, run, prev = i - 0.5 + bit / 2, i, [], 0, None
        while len(bits) < n:
            e = next((j for j in range(edge + 1, min(len(data), int(t + 0.5) + 1))
                      if data[j] == active != data[j - 1]), None)
            if e is not None:                       # a start edge before the next sample: the grid starts again there
                t, edge = e - 0.5 + bit / 2, e
                continue
            k = int(round(t))
            if k >= len(data):
                return out
            stuffed, run, prev = run == 5, run + 1 if data[k] == prev else 1, data[k]
            if run == 6:
                break
            edge = max(edge, k)
            if not stuffed:
                bits.append(data[k])
            t += bit
        if len(bits) == n:
            out.append((t - bit, bits))
        i = edge + 1
        last = max((j for j in range(1, i) if data[j] != data[j - 1]), default=0)
    return out


def clocked_frames(data, clock, n, mode, falling, rest=None):
    """I2C (mode 1) and SPI (mode 2) frames: [(sample index of the n-th clock edge, data states at
    the n edges)]. I2C: a frame starts (again) where the data falls while the clock stays 1,
    samples at the rising clock edges. SPI: the first clock edge of the polarity after a pause is
    sample 0, also inside a frame. A pause = more than 4 clock periods from edge to edge (the
    period is the latest interval that was no pause, or the one after a pause that was a pause
    too; unknown until two edges are in the window) or more than `rest` samples (2^20 clocks =
    8.4 ms) since the last edge. The window start counts as the last edge before the first one:
    a rest of more than `rest` from it is a pause for certain, a shorter one is undecidable (the
    design may or may not have a pause there) and the first edge then opens no frame"""
    out, bits, last, period, paused = [], None, None, None, False
    for i in range(1, len(data)):
        if mode == 1 and data[i - 1] and not data[i] and clock[i - 1] and clock[i]:
            bits = []
        if clock[i] != clock[i - 1]:
            if clock[i] != falling:
                since = i - (0 if last is None else last)
                pause = (period is not None and last is not None and since > 4 * period) \
                    or (rest is not None and since > rest)
                if last is not None and (not pause or paused):
                    period = i - last
                last, paused = i, pause
                if mode == 2 and pause:
                    bits = []
                if bits is not None:
                    bits.append(data[i])
                    if len(bits) == n:
                        out.append((i, bits))
                        bits = None
    return out


def bus_message(bus, bits, active):
    """the message of one frame as the headers write it, None = not a frame of that kind. CAN 2.0A data frame of 1 byte: SOF 0, ID 11,
    RTR 0, IDE 0, r0 0, DLC 4 = 1, data 8 (dominant 0 = the active state); I2C: address + R/W, ACK 0, data 8; SPI: 8 bits"""
    def num(a, b):
        return int("".join(map(str, bits[a:b])), 2)
    if bus == "can":
        bits = [int(b != active) for b in bits]
        return "%x+%02x" % (num(1, 12), num(19, 27)) if len(bits) == 27 and num(0, 1) == 0 and num(12, 19) == 1 else None
    if bus == "i2c":
        return "%02x+%02x" % (num(0, 8), num(9, 17)) if len(bits) == 17 and not bits[8] else None
    return "%02x" % num(0, 8) if bus == "spi" and len(bits) == 8 else None


def bus_rows(name, d):
    """SERBUS (docs/33 section 2.2, docs/46 rows 0x40..0x48): the lanes of the one take become hysteresis states with the list's level rows (data
    = the channel of trig_source, clock of I2C / SPI = the other one with its own rows) and are decoded into frames of N samples. PASS =
    every frame is a message of the table and all of them occur (the near misses were on the wire); the frames with (samples ^ pattern) &
    mask == 0 are those with the wanted message; the trigger sample (window sample -win_offset) is the last sample of a wanted
    frame: CAN the middle of its 27th bit within T / 4, I2C / SPI the 17th / 8th clock edge within 2 samples."""
    text, tk = d["list"], d["takes"]
    bus, want, stim = bus_headers(text)
    w = list_rows(text)
    if bus not in ("can", "i2c", "spi") or not want or want not in stim or len(tk) != 1 or tk[0]["fmt"] != "DUAL":
        row("SERBUS", name, False, "bus %s want %s stim %s, takes %d (want one, DUAL)" % (bus, want, sorted(stim), len(tk)))
        return
    cfg, src, spc = w.get(0x48, 0), w.get(0x31, 0) & 1, samples_per_clock(w)
    n, mode, framing = (cfg & 63) + 1, cfg >> 6 & 3, cfg >> 13 & 3
    t = w.get(0x39, 0) | w.get(0x3A, 0) << 16
    if w.get(0x3F, 0) & 7 != 6 or w.get(0x34, 0) & 1 or (mode, framing) != dict(can=(0, 1), i2c=(1, 0), spi=(2, 0))[bus]:
        row("SERBUS", name, False, "trig_type 0x%x, level mode %d, ser_cfg 0x%04x: not the %s trigger" %
            (w.get(0x3F, 0), w.get(0x34, 0), cfg, bus))
        return
    st = [hysteresis(lanes(tk[0])[c], s8(w.get(0x35 + 2 * c, 0)), s8(w.get(0x36 + 2 * c, 0))) for c in (0, 1)]
    data, clock, active = st[src], st[1 - src], 1 - (w.get(0x32, 0) & 1)
    if bus == "can":
        # the trigger element is the one whose interval holds the instant: + 0.5 sample on average
        fr = [(x + 0.5, b) for x, b in can_frames(data, n, t * spc, active)]
        tol = t / 4 * spc
    else:
        falling = cfg >> 8 & 1 if mode == 2 else 0       # docs/46 row 0x48 [8] is the SPI clock edge; I2C samples at rising edges
        fr = clocked_frames(data, clock, n, mode, falling, SPI_REST_CLOCKS * spc)
        tol = 2
    pattern, mask = (sum(w.get(r + k, 0) << 16 * k for k in range(4)) for r in (0x40, 0x44))
    msgs = [bus_message(bus, b, active) for _, b in fr]
    hits = [(int("".join(map(str, b)), 2) ^ pattern) & mask == 0 for _, b in fr]
    t0 = trigger_index(take_rows(text)[0])
    k = min(range(len(fr)), key=lambda j: abs(t0 - fr[j][0])) if fr else None
    ok = k is not None and set(msgs) == stim and hits == [m == want for m in msgs] and msgs[k] == want \
        and abs(t0 - fr[k][0]) <= tol
    row("SERBUS", name, ok, "trigger sample %d: message %s ends at %s (tol %.2f), want %s; frames %s, table %s, rows match %s" %
        (t0, None if k is None else msgs[k], None if k is None else "%.1f" % fr[k][0], tol, want,
         " ".join("%s@%.0f" % (m or "--", x) for m, (x, _) in zip(msgs, fr)), " ".join(sorted(stim)),
         sorted({m or "--" for m, h in zip(msgs, hits) if h})))


def ser_family(name, d, load):
    (bus_rows if name in ("ser_can", "ser_i2c", "ser_spi") else ser_rows)(name, d)


def boxcar(f, length):
    """sum of the last `length` values of the periodic sequence f (one value per clock) at every clock"""
    return [sum(f[(u - j) % len(f)] for j in range(length)) for u in range(len(f))]


def acq_model(w, g, k_hires, k_lp):
    """(plain, stored) of pad group g: the 256 values per ramp phase u (pad code u - 128 at that clock, sh 0) of the `raw` stream that the
    trigger sees and of the stored lane of an element whose last beat is u. docs/32 section 2: low-pass k != 0: L = 2^k, u = (4 S1 + 2 L) >>
    k with S1 = the sum of the last L samples, out = (the sum of the last L u) >> (k + 2); Hi-res k: (the sum of the last 2^k
    samples + 2^(k-1)) >> k"""
    raw = [fe_code(w, g, u - 128) for u in range(256)]
    if None in raw:
        return None
    if k_lp:
        size = 1 << k_lp
        raw = [x >> (k_lp + 2) for x in boxcar([(4 * x + 2 * size) >> k_lp for x in boxcar(raw, size)], size)]
    return raw, [(x + (1 << k_hires >> 1)) >> k_hires for x in boxcar(raw, 1 << k_hires)]


def trigger_phases(f, hi, lo, falling):
    """ramp phases u at which the edge trigger fires on the periodic sequence f (docs/33 section 1 hysteresis, slope)"""
    st = hysteresis(f * 3, hi, lo)[256:]           # the first period settles the state
    return [u for u in range(256) if st[u + 256] != st[u + 255] and st[u + 256] != falling]


def acq_rows(name, d):
    """HIRES (acq_hires) / LOWPASS (acq_lowpass): stimulus one ramp code per clock, element i ends at clock phi + i x I (I = reload +
    1). In every take exactly one phase phi of 0..255 makes all samples of a lane equal acq_model, the same phi in both lanes. The trigger
    element (window sample -win_offset) is the one whose interval holds the trigger event of the source channel's raw stream (docs/32 section 2
    raw idx = the element being formed): (its last beat - event) mod 256 < I."""
    tag = "HIRES" if name == "acq_hires" else "LOWPASS"
    text, tk = d["list"], d["takes"]
    w, ok, det = list_rows(text), len(tk) == 2, []
    for i, (x, r) in enumerate(zip(tk, take_rows(text))):
        k_hires, k_lp = r[0x23] >> 1 & 15, min(4, r[0x23] >> 5 & 7)
        clocks, src = (r[0x20] | r[0x21] << 16) + 1, w.get(0x31, 0) & 1
        model = [acq_model(w, g, k_hires, k_lp) for g in "ab"]
        if d["stim"]["sh"] or d["stim"].get("bofs", 0) or x["fmt"] != "DUAL" or None in model or 1 << k_hires > clocks \
                or (k_hires > 0, k_lp > 0) != (tag == "HIRES", tag == "LOWPASS") or w.get(0x34, 0) & 1:
            ok = False
            det.append("t%d: rows 0x23 = 0x%04x, %s, stimulus %s: not a %s list" % (i, r[0x23], x["fmt"], d["stim"], tag))
            continue
        bad = [[sum(1 for j, v in enumerate(ln) if v != m[1][(phi + j * clocks) % 256]) for phi in range(256)]
               for ln, m in zip(lanes(x), model)]
        fits = [[phi for phi, b in enumerate(bl) if b == 0] for bl in bad]
        good = len(fits[0]) == 1 and fits[0] == fits[1]
        phi = min(range(256), key=lambda p: bad[0][p] + bad[1][p])
        events = trigger_phases(model[src][0], s8(w.get(0x35 + 2 * src, 0)), s8(w.get(0x36 + 2 * src, 0)), w.get(0x32, 0) & 1)
        at = (phi + trigger_index(r) * clocks) % 256
        trig = len(events) == 1 and (at - events[0]) % 256 < clocks
        ok = ok and good and trig
        det.append("t%d phase %d: %s samples off per lane, trigger element ends %s clocks after the event (want 0..%d)" %
                   (i, phi, [b[phi] for b in bad], [(at - e) % 256 for e in events], clocks - 1))
    row(tag, name, ok, "; ".join(det) or "takes %d (want 2)" % len(tk))


SPI_REST_CLOCKS = 1 << 20                   # an SPI clock rest above 2^20 clocks is a pause
NOISE_LAGS = 8                              # correlation distances judged (1 to 8 DAC clocks)
NOISE_PEAK, NOISE_SIGMA = 510, 148        # docs/46 row 0x87: level k = +-510 x 2^(k-7) codes, sigma 148 x 2^(k-7)


def noise_rows(name, d):
    """GENNOISE (row_gen_noise: the staircase of row_gen_table + gen_mode [4:2] = noise level k, plain playback, one DAC sample per
    clock): code = the table level through gen_stage + noise (docs/42 section 1). The nearest level of every sample: the levels follow the
    table order, all of them occur, every inner run lasts its dwell within one sample. Residual to that level (docs/46 row 0x87):
    |r| <= 510 x 2^(k-7) + 1, rms = 148 x 2^(k-7) within 10 %, |mean| <= 4 sigma / sqrt n + 1; a new word every DAC clock
    (docs/46 row 0x87 'each new 32-bit word of one 65-bit LFSR', one word per core clock: gen_core.py Noise docstring; core clock = DAC
    clock: docs/42 Clock domain), and with it |correlation at every distance of 1 to 8 samples| <= 4 / sqrt n (a word held 2
    clocks = 0.5 at 1, noise repeating every 4 clocks +a +a -a -a = -1 at 2)."""
    pts, blocks = gen_list(d["list"])
    sm, lv = d.get("samples", []), gen_levels(pts)
    r = blocks[0]["rows"] if blocks else {}
    k, step = r.get(0x87, 0) >> 2 & 7, r.get(0x84, 0) | r.get(0x85, 0) << 16 | (r.get(0x86, 0) & 0xFF) << 32
    if len(blocks) != 1 or len(sm) != 1 or len(sm[0]["raw"]) != blocks[0]["n"] or blocks[0]["gap"] != DAC_NS or lv is None \
            or not k or r.get(0x87, 0) & 3 or not step or not r.get(0x80, 0) & 1:
        row("GENNOISE", name, False, "sample blocks %s, list S ops %s, gen_mode 0x%x, step %d: not judgeable" %
            ([len(s["raw"]) for s in sm], [(b["n"], b["gap"]) for b in blocks], r.get(0x87, 0), step))
        return
    off = r.get(0x8F, 0) & 0x3FFF
    codes = [gen_stage(v, r.get(0x88, 0), off - 0x4000 if off & 0x2000 else off) for v, _ in lv]
    peak, sigma = NOISE_PEAK * 2.0 ** (k - 7), NOISE_SIGMA * 2.0 ** (k - 7)
    apart = min(abs(a - b) for i, a in enumerate(codes) for b in codes[:i])
    if apart <= 2 * (peak + 1) or min(codes) < peak or max(codes) > 16383 - peak:
        row("GENNOISE", name, False, "levels %s: the noise of +-%.0f reaches the next level or the DAC range" % (codes, peak))
        return
    got = [gen_code(x) for x in sm[0]["raw"]]
    near = [min(range(len(codes)), key=lambda j: abs(c - codes[j])) for c in got]
    res, n = [c - codes[j] for c, j in zip(got, near)], len(got)
    starts = [0] + [i for i in range(1, n) if near[i] != near[i - 1]] + [n]
    seq = [near[i] for i in starts[:-1]]
    dwell = [pt * (1 << GEN_PHASE_BITS) / step / GEN_POINTS for _, pt in lv]           # in DAC clocks = samples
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
    row("GENNOISE", name, ok, "level %d, %d samples, %d runs in table order %s, wrong dwells %s; noise max %.0f (<= %.0f), rms %.1f "
        "(want %.1f +-10 %%), mean %.2f, worst correlation %.3f at distance %d (<= %.3f)" %
        (k, n, len(seq), order, slow[:4], top, peak + 1, rms, sigma, mean, corr, corrs.index(corr) + 1, 4 / n ** 0.5))


def centre_family(name, d, load):
    centre_rows(name, d, load.get("centre_dual_zip"))


def row_family(name, d, load):
    (noise_rows if name == "row_gen_noise" else gen_rows if name.startswith("row_gen_") else span_rows if name == "row_span3" else none_rows)(name, d)


# Per-list row families (judge(), after the generic MONO / ORDER / TRIG / SCALE / MERGE / RATE / APPLY rows):
# (list name prefix, rows(name, pickle, all pickles)). The roll list (ROLL) and the lane_ pair (LANE / LANESEQ, both
# lists at once) are judged apart. OWN_ONLY: list prefixes that get no generic rows (their family rows only).
FAMILIES = (
    ("centre_", centre_family),                               # CENTRE / CENTREPEAK / TRIGPOS (centre_rows)
    ("seg_", lambda name, d, load: seg_rows(name, d)),        # SEGPOS / SEGTIME / SEGREWIN ...
    ("deep32", lambda name, d, load: deep_rows(name, d)),     # DEEP
    ("deep64", lambda name, d, load: deep_rows(name, d)),
    ("trig_", lambda name, d, load: tq_rows(name, d)),        # TQPOS / TQHOLD
    ("acq_", lambda name, d, load: acq_rows(name, d)),        # HIRES / LOWPASS
    ("row_", row_family),                                     # row_gen_* GEN rows, row_span3 SPAN, others none_rows
    ("ui_", lambda name, d, load: ui_rows(name, d, load)),    # UIFRAME / UISHOT, ui_xy XYDOTS
    ("boot_full", lambda name, d, load: ui_rows(name, d, load)),   # UIFRAME: the one captured frame of the whole boot list
    ("ser_", ser_family),                                     # SERHIT / SERMISS, ser_can / _i2c / _spi SERBUS
)
OWN_ONLY = ("trig_", "acq_", "row_", "lane_", "ui_", "ser_", "boot_full")

# The generic-row skips of judge() in one table: (stage, match, pattern, reason). stage "generic" = no MONO / ORDER / TRIG
# rows at all; stage "trig" = MONO / ORDER yes, TRIG pair row no. match: "name" = the list name is one of the patterns,
# "prefix" = it starts with one, "bofs" = the list's '# ramp bofs' stimulus is non-zero. A reason starting 'INFO ' is
# printed ('INFO TRIG <name> n/a: ...', %(bofs)d = the stimulus bofs); the others skip silently.
JUDGE_SKIPS = (
    ("generic", "name", ("roll",), "own rows only (ROLL)"),
    ("generic", "prefix", OWN_ONLY, "own rows only (FAMILIES, LANE / LANESEQ)"),
    ("generic", "name", ("deep32", "deep64"), "own row only (DEEP: both takes against the ramp model)"),
    ("trig", "prefix", ("centre_", "seg_"), "take 0 = display window, take 1 = raw record window: no TRIG pair "
                                            "(TRIGPOS / CENTRE / SEG* rows)"),
    # merged CH1 = a, b, a, b of two ramps bofs codes apart -> over ~1/4 of each ramp period one of a/b is below the
    # trigger low level and the other above the high level, so the trigger legally fires as soon as it is armed
    # (record_single_full: t0 a=-47 b=15, t1 a=98 b=-81 at the trigger element). Not a TRIG list.
    ("trig", "bofs", (), "INFO bofs %(bofs)d stimulus straddles the trigger band (MERGE list)"),
)


def skip_reason(stage, name, stim):
    """The JUDGE_SKIPS reason (text) when the list `name` with stimulus dict `stim` is skipped at `stage`, else None."""
    for st, match, pats, why in JUDGE_SKIPS:
        if st == stage and (name in pats if match == "name" else name.startswith(pats) if match == "prefix"
                            else bool(stim.get("bofs", 0))):
            return why % {"bofs": stim.get("bofs", 0)}
    return None

# Register addresses judged as literals (list rows 'W aa vvvv', pickle reads r["reg"], fe_code / tq_window / gen rows):
# the judge stays an independent oracle (no address imported from the RTL map), but regmap_check() asserts at every
# judge() that each literal still names this row in fpga/hds307s/regmap_v3.py V3: a moved row = a REGMAP FAIL
# row instead of a judge reading the wrong register. _b rows = the CH2 / lane b copy (address + 1 in fe_code).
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


_RM = []


def regmap_check(rows=None):
    """[(address, expected row, regmap_v3 row)] of every REG_ROWS literal whose regmap_v3.V3 row name differs, and of every
    address that is an APPLY row in only one of APPLY_ROWS and regmap_v3.APPLY"""
    if not _RM:                                   # loaded once (by path: no package import, the judge runs anywhere)
        import importlib.util
        p = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "hds307s", "regmap_v3.py")
        spec = importlib.util.spec_from_file_location("truth_regmap_v3", p)
        _RM.append(importlib.util.module_from_spec(spec))
        spec.loader.exec_module(_RM[0])
    rm = _RM[0]
    return [(a, n, rm.V3.get(a, ("absent",))[0]) for a, n in sorted((rows or REG_ROWS).items())
            if rm.V3.get(a, ("absent",))[0] != n] + [
        (a, "APPLY row %s" % (a in APPLY_ROWS), "%s, APPLY row %s" % (rm.V3.get(a, ("absent",))[0], a in rm.APPLY))
        for a in sorted(set(APPLY_ROWS) ^ set(rm.APPLY))]


if __name__ == "__main__":
    if sys.argv[1:2] == ["--selftest"]:
        import tempfile
        sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))   # -I drops the script dir from sys.path
        import truth_selftest
        with tempfile.TemporaryDirectory() as tmp:
            sys.exit(0 if truth_selftest.selftest(tmp) else 1)
    sys.exit(0 if judge(sys.argv[1] if len(sys.argv) > 1 else "fpga/build/v3stim/v3") else 1)
