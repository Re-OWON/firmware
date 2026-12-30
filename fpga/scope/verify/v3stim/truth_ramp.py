"""The ramp takes of the self-test cases of truth.py: a second way to the samples that truth_fit.py
expects, clock by clock and without its shortcuts, so that a fault of the model does not pass its
own test."""
from truth_rows import fe_code, take_rows
from truth_text import list_regs


def ramp_take(text, k, clock, splice=None):
    """the samples take k of the list `text` must hold when its first beat falls on ramp clock
    `clock` (sh 11), made clock by clock from docs/developer/32-frontend.md, "Contract" and
    docs/developer/47-record-contract.md, "Window and FIFO"; splice = (sample, clocks): the samples before
    that window sample were taken so many clocks later"""
    r, w = take_rows(text)[k], list_regs(text)
    fmt, every, group = "PEAK" if r[0x23] & 1 else "SINGLE" if r[0x22] & 1 else "DUAL", (r[0x20] | r[0x21] << 16) + 1, r[0x51] + 1
    n = r[0x52] * (2 if fmt == "SINGLE" else 1) * (group if group > 1 else 1)          # samples
    n = n // 2 if group > 1 else n                                               # 2 words a pair
    out = []
    for g in "a" if fmt == "SINGLE" else "ab":
        table = [fe_code(w, g, u - 128) for u in range(256)]
        beat = lambda c: table[(c >> 11) % 256]
        late = lambda f: splice[1] if splice and f < splice[0] else 0
        if fmt == "PEAK":
            v = []
            for e in range(n // 2):
                beats = [beat(clock + e * every + j + late(2 * e)) for j in range(every)]
                v += [min(beats), max(beats)]
        else:
            v = [beat(clock + f * every + late(f)) for f in range(n)]
        if group > 1:
            v = [x for i in range(0, n, group) for x in (max(v[i:i + group]), min(v[i:i + group]))]
        out.append(v)
    return out
