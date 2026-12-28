"""list text and take helpers of truth.py: the register writes and `# seg` headers of a list, the
ramp span, the MERGE pair phase and the lane unit, none of which judges a row by itself;
scale_verdict (SCALE) and takes_differ (TRIG) are the two verdict helpers split out of truth.py
(file size gate)."""
from fractions import Fraction
import statistics


def span(v):
    return max(v) - min(v)


def merge_phase(v):
    """MERGE pair phase of one SINGLE lane (MERGE, truth.py merge_judge): 0 = sample 0 is pair
    sample a, 1 = it is pair sample b. The non-wrapping sample pairs read b - a = +bofs x gain at
    phase 0 and a(next) - b = -bofs x gain at phase 1."""
    half = span(v) / 2
    d = [y - x for x, y in zip(v[0::2], v[1::2]) if abs(y - x) <= half]
    return 0 if not d or statistics.median(d) > 0 else 1


def lane_unit(v):
    """one output code of a lane: the smallest nonzero step between neighbouring samples"""
    return min((abs(b - a) for a, b in zip(v, v[1:]) if a != b), default=1)


def list_regs(text):
    """the list's register writes 'W <reg> <value>' (hex), last write wins"""
    w = {}
    for ln in text.splitlines():
        p = ln.split()
        if len(p) == 3 and p[0] == "W":
            w[int(p[1], 16)] = int(p[2], 16)
    return w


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
    """trigger sample of a PASS take lane (window index): the sample after the single drop below
    -half span (TRIGPOS)"""
    w = [i for i in range(len(v) - 1) if v[i + 1] - v[i] < -span(v) / 2]
    if peak and len(w) == 2 and w[1] - w[0] <= 2:
        w = w[:1]
    return w[0] + 1 if len(w) == 1 else None


def rewindow_offset(text):
    """row 0x50 at the last write of cmd_rewindow 0x5B"""
    now = at = 0
    for p in (ln.split() for ln in text.splitlines()):
        if p[:2] == ["W", "50"]:
            now = int(p[2], 16)
        elif p[:2] == ["W", "5b"]:
            at = now
    return at


def scale_verdict(name, d, ref, mean_step, take_phases):
    """SCALE of one list (ok, detail): the mean step per sample of both lanes of take 0 / the `ref`
    steps (boot, same time base) within 3 % (wrap steps excluded, so the lane gain cancels; a PEAK
    pair = one interval's max and min); list `zip` (another time base, 10000 clocks a sample: steps
    of 46 codes, the clamp and the wrap bias the mean step by +6 %): every take fits the ramp model
    of its own list rows (take_phases: exact, a take at another rate fits no phase)"""
    if name == "zip":
        fits = [take_phases(d, k) for k in range(len(d["takes"]))]
        det = "; ".join(f[0] or f[1] for f in fits)
        return all(f[0] is None and f[2] for f in fits), "ramp model of the list rows: " + det
    r = [mean_step(v) / b for v, b in zip(d["takes"][0]["lanes"], ref)]
    det = "step/sample vs boot, per lane (want 2) = %s" % ", ".join("%.3f" % x for x in r)
    return len(r) == 2 and all(abs(x - 1) <= 0.03 for x in r), det


def takes_differ(d, ring_of, rate_of, k=1):
    """TRIG / FRESH: take k is a new record, not take k - 1 again: its (take_start, take_ref) or a
    lane differs. Exempt by the stimulus: the ramp period (256 << sh clocks) writes a whole number
    of rings (list `single`: 524288 elements, ring 16384), so every take starts at the same ring
    position.
    ring_of(ring_log2, fmt) / rate_of(list rows) = truth_rows.ring_elements / samples_per_clock"""
    w = list_regs(d["list"])
    t0, t1 = d["takes"][k - 1:k + 1]
    per_clock = Fraction(rate_of(w)).limit_denominator(1 << 20) / (2 if t0["fmt"] == "SINGLE" else 1)
    if (256 << d["stim"]["sh"]) * per_clock % ring_of(w.get(0x1B, 0), t0["fmt"]) == 0:
        return True
    same = (t0["take_start"], t0["take_ref"]) == (t1["take_start"], t1["take_ref"])
    return not (same and t0["lanes"] == t1["lanes"])
