"""What the row families of truth.py share: the rows of one run (Report: prints a row and keeps its
result), the settings a take was made with (take_rows), the rows of a list as numbers, the front end
on an ADC code (fe_code), the ramp model of a take (take_phases) and the trigger event of a ramp. No
function here judges a row by itself."""
from signs import s16, s8
from truth_fit import ramp_phases, take_unit
from truth_text import list_regs, span


class Report:
    """the rows of one run of the judge: each prints its line and adds its result to `results`"""

    def __init__(self):
        self.results = []

    def line(self, ok, text):
        """a row whose line has a form of its own (UIFRAME, UISHOT)"""
        self.results.append(ok)
        print(text)

    def row(self, name, lst, ok, detail):
        self.line(ok, "ROW %s %s %s %s" % (name, lst, "PASS" if ok else "FAIL", detail))


# STATUS 0x0E, docs/developer/46-register-map.md, "status (0x0E), events (0x0F)"
ST_DONE_ANY, ST_TRIG_WAIT = 0x02, 0x04


def mean_step(v):
    half = span(v) / 2
    # wrap steps excluded both ways: the wrap drop, and the rise after a PEAK pair that straddles
    # the wrap (max = top, min = wrapped bottom, then the next max is back near the bottom)
    st = [b - a for a, b in zip(v, v[1:]) if abs(b - a) <= half]
    return sum(st) / len(st)


def reload_of(text):
    """SAMPLE_RELOAD as last written in the list"""
    w = list_regs(text)
    return w.get(0x20, 0) | w.get(0x21, 0) << 16


# docs/developer/46-register-map.md, "Bus and write rules"; checked in regmap_check
APPLY_ROWS = (0x13, 0x16, 0x18, 0x1A, 0x1B, 0x20, 0x21, 0x22, 0x23)
# copied at a take (docs/developer/47-record-contract.md, "When a row takes effect")
WINDOW_ROWS = (0x50, 0x51, 0x52)


def take_rows(text):
    """per take of the list ('T n', or 'P n' after the list's own W 58) the settings it was made
    with (power-up 0, docs/developer/47-record-contract.md, "State after power-up"): the APPLY rows as of the
    last APPLY event (any write of 0x10, 0x12 0 -> 1, 0x14 1 -> 0), the window rows as of the take
    command, and 'stop' = the stop request at the take"""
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
    """elements of one ring (docs/developer/47-record-contract.md, "Store layout")"""
    return (65536 >> ring_log2) // (4 if fmt == "PEAK" else 2)


def trigger_index(r):
    """sample of the window that is the trigger sample (docs/developer/47-record-contract.md, "Window and
    FIFO": first sample = trigger sample + win_offset)"""
    return -s16(r[0x50])


def samples_per_clock(w):
    """samples per channel and core clock with the rows w: one per sample interval (reload + 1
    clocks), also in SINGLE; only SINGLE at reload 0 has two, group a and group b of one clock
    (docs/developer/46-register-map.md rows 0x20, 0x22)"""
    rel = w.get(0x20, 0) | w.get(0x21, 0) << 16
    return 2.0 if rel == 0 and w.get(0x22, 0) & 1 else 1 / (rel + 1)


def fe_code(w, g, x):
    """The raw-stream code of ADC pad code x on pad group g ('a' / 'b'): the trigger compares the
    `raw` stream (docs/developer/33-trigger.md, head and "New inside"), which is the front-end sample after
    offset + clamp + gain + saturation (docs/developer/32-frontend.md, "Inside", arithmetic pipeline, fpga
    frontend.py sample_path; rows docs/developer/46-register-map.md, "Block windows" / regmap_v3: 0x24/0x25
    adc_ofs, 0x26/0x27 over_thr, 0x28/0x29 under_thr (signed 10), 0x2A/0x2B clamp_vals {over [15:8],
    under [7:0]}, 0x2C/0x2D gain (signed 12, 1024 = 1.0), 0xA1/0xA2 fe_ch [1:0] = 2 GND). None = a
    GND lane or a list without the front-end rows."""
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
    # product / 1024, rounded to the nearest code
    sc = (c * sx(w.get(0x2C + i, 0), 12) + 512) >> 10
    return max(-128, min(127, sc))                   # saturate


def take_phases(d, k, part=None):
    """ramp_phases (truth_fit.py) of take k of the pickle d: (fault or None, text, phases); the
    format, the interval and the zip come from the rows of the list, the output codes from fe_code;
    part = the (first, end) units judged"""
    r, w, stim, take = take_rows(d["list"])[k], list_regs(d["list"]), d["stim"], d["takes"][k]
    fmt = "PEAK" if r[0x23] & 1 else "SINGLE" if r[0x22] & 1 else "DUAL"
    unit = take_unit((r[0x20] | (r[0x21] & 0x3FFF) << 16) + 1, fmt, r[0x51])
    a = [fe_code(w, "a", u - 128) for u in range(256)]
    b = [fe_code(w, "b", 127 - u if stim.get("binv", 0) else s8(u - 128 + stim.get("bofs", 0))) for u in range(256)]
    # packed SINGLE: group a only (docs/developer/32-frontend.md, "Contract")
    tables = [a] if fmt == "SINGLE" else [a, b]
    why = unit if isinstance(unit, str) else "take format %s, rows say %s" % (take["fmt"], fmt) if take["fmt"] != fmt else \
        "Hi-res / low-pass has no model" if r[0x23] & 0xFE else "no front-end rows or a GND lane" if any(None in t for t in tables) \
        else None
    return (why, "", []) if why else ramp_phases(take["lanes"], tables, stim["sh"], unit, part)


def reads_of(d, reg):
    return [r["value"] for r in d.get("reads", []) if r["reg"] == reg]


def hysteresis(v, hi, lo):
    """docs/developer/33-trigger.md, "Contract", hysteresis state per sample: 1 at >= hi, 0 at <= lo, else
    held (before the first of the two: the nearer level)"""
    out, st = [], int(2 * v[0] > hi + lo)
    for x in v:
        st = 1 if x >= hi else 0 if x <= lo else st
        out.append(st)
    return out


def trigger_phases(f, hi, lo, falling):
    """ramp phases u at which the edge trigger fires on the periodic sequence f (docs/developer/33-trigger.md,
    "Contract", hysteresis, slope)"""
    st = hysteresis(f * 3, hi, lo)[256:]           # the first period settles the state
    return [u for u in range(256) if st[u + 256] != st[u + 255] and st[u + 256] != falling]
