"""What the self-test cases of truth.py share: the checked-in lists (lst), made-up takes and pickles
of them (make_takes, write_pkl, ramp), the rows the judge gives a directory of pickles (run_dir) and
the table of the cases of one run (Bench). The take maker derives take_start / take_ref / take_len /
fmt / zip_m1 / triggered from the list's own rows by the record contract
(docs/developer/47-record-contract.md, "Record"): pre + trigger + post in the ring of the format."""
import contextlib
import io
import os
import pickle
import tempfile

from truth import judge
from truth_rows import ring_elements, take_rows
from truth_ui import EXP_DIR

HERE = os.path.dirname(os.path.abspath(__file__))


def lst(name):
    """the checked-in list v3/<name>.lst (written by mcu/fpgamap/src/tests.rs v3stim_scenarios)"""
    with open(os.path.join(HERE, "v3", name + ".lst")) as fh:
        return fh.read()


def fmt_of(r):
    return "PEAK" if r[0x23] & 1 else "SINGLE" if r[0x22] & 1 else "DUAL"


def make_take(r, lanes, shift=0, **over):    # take i of a run is a newer record: start i
    """one take as replay.py keeps it, made with the rows r (take_rows) the way
    docs/developer/47-record-contract.md, "Record" says: the record holds pre elements, the trigger element
    and post elements (the whole ring when they do not fit), start 0, take_ref = the element after
    the newest one's position of the trigger element; lanes = signed samples (SINGLE: one lane of 2
    n)"""
    fmt = fmt_of(r)
    ring = ring_elements(r[0x1B], fmt)
    pre, post = r[0x16], r[0x18]
    before = pre if pre + post + 1 <= ring else ring - 1 - post
    t = dict(n=len(lanes[0]) // (2 if fmt == "SINGLE" else 1), fmt=fmt, take_start=shift,
             take_ref=(before + shift) % ring, take_len=min(ring, before + 1 + post), triggered=1,
             underrun=False, zip_m1=r[0x51], t_ready_ns=5e4, lanes=lanes)
    t.update(over)
    return t


def make_takes(text, lanes_by_take, over=None):
    """the takes of the list `text` (one per T / P), lanes from lanes_by_take (the last entry
    repeats); over = dict or function(take index, rows) -> dict of fields overridden"""
    out = []
    for i, r in enumerate(take_rows(text)):
        o = over(i, r) if callable(over) else (over or {})
        out.append(make_take(r, lanes_by_take[min(i, len(lanes_by_take) - 1)], shift=i, **o))
    return out


def write_pkl(dd, name, text, takes, stim=None, **extra):
    d = dict(list=text, stim=stim if stim is not None else dict(sh=11), takes=takes, reads=[], samples=[], pops=[], lcd=[])
    d.update(extra)
    with open(os.path.join(dd, name + ".pkl"), "wb") as fh:
        pickle.dump(d, fh)


def run_dir(dd, exp_dir=EXP_DIR):
    """judge(dd, exp_dir) with its output caught: [(row, list name, ok)] of the ROW lines"""
    buf = io.StringIO()
    with contextlib.redirect_stdout(buf):
        judge(dd, exp_dir)
    res = []
    for ln in buf.getvalue().splitlines():
        p = ln.split()
        if p[:1] == ["ROW"]:
            res.append((p[1], p[2], p[3] == "PASS"))
        elif p[:1] in (["UIFRAME"], ["UISHOT"]):       # ui_rows prints these without the ROW prefix
            res.append((p[0], p[1], "PASS" in p[2:4]))
    return res, buf.getvalue()


def ramp(step, n, ph, peak=False, gain=1.0, straddle=False):
    out = []
    for k in range(n // 2):
        a = int(gain * ((ph + (2 * k + 1) * step) % 256)) - 128
        b = int(gain * ((ph + 2 * k * step) % 256)) - 128
        out += [a, b]
    # PEAK pairs over a wrap = (top, bottom); the merged a/b lanes are offset, so the wrap pair
    # and the next one straddle (e.g. peak words 119, -120, 119, -120)
    if straddle:
        for k in [k for k in range(0, len(out) - 2, 2) if out[k + 2] < out[k]]:
            out[k:k + 4] = [int(gain * 255) - 128, -128] * 2
    return out


class Bench:
    """one run of the self-test: the directory tmp its pickles go to and the table of its cases"""

    def __init__(self, tmp):
        self.tmp = tmp
        # (row, input, ok): the good input passes every row, the damaged one fails its row
        self.table = []

    def new_dir(self, tag):
        return tempfile.mkdtemp(prefix=tag + "_", dir=self.tmp)

    def lists_case(self, tag, specs):
        """specs = {list name: (list text, lanes_by_take, kwargs of make_takes / write_pkl: over=,
        stim=, extra=)}"""
        dd = self.new_dir(tag)
        for name, (text, lbt, kw) in specs.items():
            kw = dict(kw)
            over = kw.pop("over", None)
            write_pkl(dd, name, text, make_takes(text, lbt, over), **kw)
        return run_dir(dd)

    def good(self, row_name, label, res):
        """good input: the row is present, and no row at all failed"""
        ok = any(r == row_name for r, _, _ in res) and all(o for _, _, o in res)
        self.table.append((row_name, "good " + label, ok))
        return ok

    def damaged(self, row_name, label, res):
        """damaged input: the row row_name has a FAIL"""
        ok = any(r == row_name and not o for r, _, o in res)
        self.table.append((row_name, "damaged " + label, ok))
        return ok

    def only(self, row_name, label, res):
        """damaged input that no other row reports: row_name has a FAIL and every other row
        passes"""
        ok = {r for r, _, o in res if not o} == {row_name}
        self.table.append((row_name, "damaged (this row only) " + label, ok))
        return ok
