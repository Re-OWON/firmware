"""The rows of truth.py for the trigger types trig_* (TQPOS, TQHOLD) and the sample filters acq_*
(HIRES, LOWPASS)."""
from signs import s8
from truth_rows import fe_code, mean_step, samples_per_clock, take_rows, trigger_index, trigger_phases
from truth_text import list_regs, span


def tq_window(w, sh, binv):
    """docs/developer/33-trigger.md, "Types and holdoff" (types, zones, thresholds): (first, last) clock after
    the ramp wrap (ADC code -128) where the type's event lies on a rising sawtooth of 2^sh clocks
    per ADC code (first clock at code x = (x + 128) << sh), or a reason string when the rows do not
    fire on this stimulus. The zones compare the `raw` stream = the front-end output code (fe_code:
    offset + clamp + gain, docs/developer/32-frontend.md, "Inside"), not the ADC code: a gain < 1 (cosim lists
    0x2C 0x3C3 = 0.94) moves a threshold crossing to a later ADC code (hi 12 -> ADC code 13:
    round(13 x 963 / 1024) = 12, round(12 x 963 / 1024) = 11). Rows (fpgamap acq.rs TrigRegs write,
    docs/developer/46-register-map.md window 0x30-0x3F): CH1 hi 0x35, lo 0x36, slope 0x32 (1 = falling), time
    0x39/0x3A, type word 0x3F ([2:0] type, [3] shorter). binv: SINGLE stream (a, b) of pad codes (x,
    -1 - x) (cosim ADC b = ~ramp). The ramp codes of tests.rs v3stim_scenarios tq_window are ADC
    codes at gain 1 (cross-checked there against fpga_model::trigger, no front end); this rule adds
    the front end."""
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
        # first ramp code whose front-end code satisfies pred (the ramp rises; gain > 0 keeps fa
        # rising, fb falling)
        return next((x for x in codes if pred(f[x])), None)

    def cond(el):
        return el < time if shorter else el > time
    x_hi = first(fa, lambda v: v >= hi)
    # pulse width: low pulse from the wrap back to idle at >= hi
    if (kind, falling, binv) == (1, True, False):
        if x_hi is None or fa[-128] > lo:
            return "no low pulse (wrap code %d, hi %d)" % (fa[-128], hi)
        return (c(x_hi), c(x_hi)) if cond(c(x_hi)) else "pulse width %d not %s %d" % (
            c(x_hi), "<" if shorter else ">", time)
    # timeout: idle from the wrap until >= hi; fires once the time has
    if (kind, falling, binv) == (2, False, False):
        if x_hi is None or fa[-128] > lo:            # passed, same stay
            return "no idle stay (wrap code %d, hi %d)" % (fa[-128], hi)
        return (time, c(x_hi) - 1) if time < c(x_hi) else "idle stay %d <= time %d" % (c(x_hi), time)
    # runt: samples a, b per clock; ends at the first b <= lo; the stay
    if (kind, falling, binv) == (3, False, True):
        # since the last a <= lo must stay below hi (b at that clock, a at
        x_e = first(fb, lambda v: v <= lo)
        # the end clock) and reach lo + 4 (RUNT_DEPTH)
        x_a = max((x for x in codes if fa[x] <= lo), default=None)
        peak = None if x_e is None or x_a is None else max(fb[x_a], fa[x_e])
        ok = peak is not None and x_a < x_e and lo + 4 <= peak < hi
        return (c(x_e), c(x_e)) if ok else "no runt (hi %d lo %d)" % (hi, lo)
    # slope: first sample above lo to the first at >= hi
    if (kind, falling, binv) == (4, False, False):
        x_lo = first(fa, lambda v: v > lo)
        if x_hi is None or x_lo is None or fa[-128] > lo:
            return "no slope (wrap code %d, hi %d lo %d)" % (fa[-128], hi, lo)
        el = c(x_hi) - c(x_lo)
        return (c(x_hi), c(x_hi)) if cond(el) else "slope time %d not %s %d" % (el, "<" if shorter else ">", time)
    # window, falling: inside set at the first sample in [lo+4, hi-4]
    if (kind, falling, binv) == (5, True, False):
        x_w = first(fa, lambda v: v >= lo + 4)
        ok = x_w is not None and fa[x_w] <= hi - 4 and fa[-128] < lo + 4
        return (c(x_w), c(x_w)) if ok else "band %d < 8" % (hi - lo)
    return "no docs/33 rule for type %d falling %s binv %s" % (kind, falling, binv)


def tq_rows(report, name, d):
    """trigger-type lists (tests.rs v3stim_scenarios tq: Normal, CH1, K4 segmented 4, ramp '# ramp
    sh N', trig_runt SINGLE '# ramp binv 1'; take 0 = run take, takes 1.. = hold takes of segments 3
    0 1 2, each a PASS window over the whole record). TQPOS (docs/developer/33-trigger.md, "Types and
    holdoff"): in every take the trigger sample (window sample -win_offset,
    docs/developer/47-record-contract.md, "Window and FIFO") lies tq_window clocks after the last ramp wrap
    before it (wrap = drop > half the span; lane 0 in DUAL; in SINGLE at reload 0 the samples of
    group a, every second one: the window may start on either sample of an element, so group a = the
    half that rises, b = ~ramp falls), in samples (samples_per_clock), within 3 samples (sampling
    phase of the wrap and of the event, SINGLE lane). The timeout list (type word [2:0] = 2) is
    exact (timeout_pos_ok): every hold take (segments 3 0 1 2) lies T + 1 clocks after the wrap (T =
    time row 0x39/0x3A), or, when its SEG_TIME minus the previous segment's is exactly H + 2, at the
    previous take's position + H + 2 clocks modulo the ramp period and no later than the idle stay's
    end; the run take lies at the position of one hold take. TQHOLD (docs/developer/33-trigger.md, "Contract",
    holdoff row, and "Types and holdoff"): SEG_COUNT = 4; SEG_TIME (0x54/0x55/0x56[7:0], segment 0 =
    0) of consecutive segments k-1, k differ by at least H + 2 (the holdoff H = 0x3B/0x3C; a real
    event fires H + 2 clocks after the last one or later; no tolerance below) and at most H + one
    ramp period (256 << sh; the next qualifying event after the holdoff) + 2 x (reload + 1) + 4
    clocks; the holdoff is above the segment re-arm (asserted in tests.rs), so without it the
    spacing would be <= the re-arm."""
    text, tk = d["list"], d["takes"]
    w = list_regs(text)
    sh, binv = d["stim"].get("sh", 11), bool(d["stim"].get("binv", 0))
    rel = w.get(0x20, 0) | w.get(0x21, 0) << 16
    spc = samples_per_clock(w)
    win = tq_window(w, sh, binv)
    if isinstance(win, str) or len(tk) != 5:
        report.row("TQPOS", name, False, "rule %s, takes %d (want 5)" % (win, len(tk)))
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
        t, v = trigger_index(r), x["lanes"][0]
        step = 2 if binv else 1
        # window index of 1st group a sample
        first = 0 if step == 1 or mean_step(v[0::2]) > 0 else 1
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
    report.row("TQPOS", name, ok, "type word 0x%x: trigger %s samples after the wrap, %s" %
        (w.get(0x3F, 0), ", ".join(got), want))
    if not reads_ok:
        report.row("TQHOLD", name, False, "SEG_COUNT %s (want [4]), %d SEG_TIME reads (want 12)" %
            (cnt, len(tri)))
        return
    gaps = [ts[k] - ts[k - 1] for k in (1, 2, 3)]
    ok = ts[0] == 0 and all(hold + 2 <= g <= hold + period + tol for g in gaps)
    report.row("TQHOLD", name, ok, "holdoff %d clocks, period %d: segment gaps %s (want %d..%d, tol %d "
        "above only), seg 0 time %d" % (hold, period, gaps, hold + 2, hold + period, tol, ts[0]))


def timeout_pos_ok(offs, ts, sels, at_t, stay_end, held, period):
    """TQPOS of the timeout list: offs = trigger samples after the wrap of the run take, then the
    hold takes of segments `sels`; ts = their SEG_TIME clocks; at_t = T + 1, stay_end = the idle
    stay's last sample, held = H + 2, period = the ramp period, all in samples (docs/developer/33-trigger.md,
    "Types and holdoff")."""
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


def boxcar(f, length):
    """sum of the last `length` values of the periodic sequence f (one value per clock) at every
    clock"""
    return [sum(f[(u - j) % len(f)] for j in range(length)) for u in range(len(f))]


def acq_model(w, g, k_hires, k_lp):
    """(plain, stored) of pad group g: the 256 values per ramp phase u (pad code u - 128 at that
    clock, sh 0) of the `raw` stream that the trigger sees and of the stored lane of an element
    whose last beat is u. docs/developer/32-frontend.md, "Inside": low-pass k != 0: L = 2^k, u = (4 S1 + 2 L)
    >> k with S1 = the sum of the last L samples, out = (the sum of the last L u) >> (k + 2); Hi-res
    k: (the sum of the last 2^k samples + 2^(k-1)) >> k"""
    raw = [fe_code(w, g, u - 128) for u in range(256)]
    if None in raw:
        return None
    if k_lp:
        size = 1 << k_lp
        raw = [x >> (k_lp + 2) for x in boxcar([(4 * x + 2 * size) >> k_lp for x in boxcar(raw, size)], size)]
    return raw, [(x + (1 << k_hires >> 1)) >> k_hires for x in boxcar(raw, 1 << k_hires)]


def acq_rows(report, name, d):
    """HIRES (acq_hires) / LOWPASS (acq_lowpass): stimulus one ramp code per clock, element i ends
    at clock phi + i x I (I = reload + 1). In every take exactly one phase phi of 0..255 makes all
    samples of a lane equal acq_model, the same phi in both lanes. The trigger element (window
    sample -win_offset) is the one whose interval holds the trigger event of the source channel's
    raw stream (docs/developer/32-frontend.md, "Inside", raw idx = the element being formed): (its last beat -
    event) mod 256 < I."""
    tag = "HIRES" if name == "acq_hires" else "LOWPASS"
    text, tk = d["list"], d["takes"]
    w, ok, det = list_regs(text), len(tk) == 2, []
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
               for ln, m in zip(x["lanes"], model)]
        fits = [[phi for phi, b in enumerate(bl) if b == 0] for bl in bad]
        good = len(fits[0]) == 1 and fits[0] == fits[1]
        phi = min(range(256), key=lambda p: bad[0][p] + bad[1][p])
        events = trigger_phases(model[src][0], s8(w.get(0x35 + 2 * src, 0)), s8(w.get(0x36 + 2 * src, 0)), w.get(0x32, 0) & 1)
        at = (phi + trigger_index(r) * clocks) % 256
        trig = len(events) == 1 and (at - events[0]) % 256 < clocks
        ok = ok and good and trig
        det.append("t%d phase %d: %s samples off per lane, trigger element ends %s clocks after the event (want 0..%d)" %
                   (i, phi, [b[phi] for b in bad], [(at - e) % 256 for e in events], clocks - 1))
    report.row(tag, name, ok, "; ".join(det) or "takes %d (want 2)" % len(tk))
