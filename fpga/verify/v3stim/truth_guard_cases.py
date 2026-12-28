"""Self-test cases of the guards of truth.py judge() (split out of truth_selftest.py): a list whose
replay gave no take, a directory without a pickle, the top_sha of the VERDICT line, and the register
literals of truth.py and its truth_*.py modules against REG_ROWS. The helpers of truth_selftest.py
are passed in (that module may run as __main__)."""
import ast
import contextlib
import glob
import io
import os

import truth
from truth_ramp import ramp_take
from truth_rows import fe_code
from truth_text import list_regs


def none_take_cases(lst, write_pkl, new_dir, table):
    """every checked-in list as a pickle whose takes are all None (the replay saw no READY): judge()
    prints a TAKES FAIL row and its VERDICT FAIL line, and no row raises (a raise = no VERDICT line,
    the rows after it lost)"""
    names = sorted(f[:-4] for f in os.listdir(os.path.join(os.path.dirname(os.path.abspath(truth.__file__)), "v3"))
                   if f.endswith(".lst"))
    bad = []
    for name in names:
        text = lst(name)
        takes = [None] * len(truth.take_rows(text))
        if not takes:                                # row_* lists read registers only: no take
            continue
        dd = new_dir("none")
        write_pkl(dd, name, text, takes)
        truth.ROWS.clear()
        buf = io.StringIO()
        try:
            with contextlib.redirect_stdout(buf):
                verdict = truth.judge(dd)
        except (TypeError, KeyError, IndexError, ValueError) as e:
            bad.append("%s raised %s" % (name, type(e).__name__))
            continue
        rows = [ln.split()[1:4] for ln in buf.getvalue().splitlines() if ln.startswith("ROW ")]
        if verdict or ["TAKES", name, "FAIL"] not in rows or " FAIL rows=" not in buf.getvalue().splitlines()[-1]:
            bad.append("%s: TAKES FAIL row / VERDICT FAIL missing" % name)
    table.append(("TAKES", "damaged every list with None takes: a FAIL row, no raise (%s)" % (bad[:3] or "%d lists" % len(names)),
                  not bad and len(names) > 0))
    return not bad and len(names) > 0


def empty_dir_case(new_dir, table):
    """a directory without a pickle: judge() returns False (the VERDICT line says FAIL rows=0/0)"""
    truth.ROWS.clear()
    with contextlib.redirect_stdout(io.StringIO()) as out:
        verdict = truth.judge(new_dir("empty"))
    ok = verdict is False and " FAIL rows=0/0" in out.getvalue()
    table.append(("VERDICT", "damaged directory without a pickle: FAIL, exit 1", ok))
    return ok


def literal_cases(table):
    """REG_ROWS names every register literal of truth.py and its modules (every truth*.py but the
    self-test's own): an index of the row dicts r / w / rows / now / applied, an argument of .get()
    and the right side of `r == ...` (the gen_list loop), as the module comment promises"""
    here = os.path.dirname(os.path.abspath(truth.__file__))
    files = sorted(set(map(os.path.basename, glob.glob(os.path.join(here, "truth*.py"))))
                   - {"truth_selftest.py", "truth_ramp.py", "truth_deep_cases.py", "truth_guard_cases.py"})
    lits, nodes = {}, []
    for name in files:
        with open(os.path.join(here, name)) as fh:
            nodes += [(name, node) for node in ast.walk(ast.parse(fh.read()))]

    def add(node):
        if isinstance(node, ast.Constant) and type(node.value) is int and node.value >= 0x10:
            lits.setdefault(node.value, "%s:%d" % (name, node.lineno))
    for name, node in nodes:
        if isinstance(node, ast.Call) and isinstance(node.func, ast.Attribute) and node.func.attr == "get" and node.args:
            add(node.args[0])
        elif isinstance(node, ast.Subscript) and isinstance(node.value, ast.Name) \
                and node.value.id in ("r", "w", "rows", "now", "applied"):
            add(node.slice)
        elif isinstance(node, ast.Compare) and isinstance(node.left, ast.Name) and node.left.id == "r":
            add(node.comparators[0])
    missing = sorted((hex(a), place) for a, place in lits.items() if a not in truth.REG_ROWS)
    ok = not missing and len(lits) > 20
    table.append(("REGMAP", "good every register literal of truth.py and its modules is a REG_ROWS key (%s)" % (missing or len(lits)), ok))
    return ok


def regmap_cases(table):
    """REG_ROWS literals against regmap_v3: the checked-in table matches; one renamed row is
    reported"""
    ok = truth.regmap_check() == []
    table.append(("REGMAP", "good checked-in table", ok))
    bad = truth.regmap_check({0x20: "sample_reload_hi", 0x21: "sample_reload_hi"}) == [(0x20, "sample_reload_hi", "sample_reload_lo")]
    table.append(("REGMAP", "damaged renamed row", bad))
    return ok and bad and literal_cases(table)


def hand_code_cases(lst, table):
    """fe_code and take_rows against numbers worked out by hand from the rows of deep32.lst (gain a
    0x3C3 = 963 / 1024, b 0x3BB = 955 / 1024, over threshold 127, under threshold -127, clamp values
    +127 / -127, offset 0, rounded to the nearest, floor on a negative sum): ramp_take builds its
    takes from the same functions, so only fixed numbers can tell their fault"""
    text = lst("deep32")
    w = list_regs(text)
    by_hand = {"a": {-128: -119, -1: -1, 0: 0, 100: 94, 127: 119}, "b": {-128: -118, -1: -1, 0: 0, 100: 93, 127: 118}}
    wrong = [(g, x, fe_code(w, g, x), c) for g, cs in by_hand.items() for x, c in cs.items() if fe_code(w, g, x) != c]
    r = truth.take_rows(text)
    rows = [(r[0][0x20], r[0][0x51], r[0][0x52], r[1][0x51], r[1][0x52]), len(r)]
    ok = not wrong and rows == [(0x18, 0x63, 0x258, 0, 0x800), 2]
    table.append(("FECODE", "good front-end codes and take rows equal the hand-worked numbers %s" % (wrong or rows), ok))
    return ok


def top_sha_cases(lst, ramp, lists_case, table):
    """REPLAY-SHA: the VERDICT line names the pickles' top; none stored = unknown, still judged"""
    def case(**extra):
        res, out = lists_case("sha", {"boot": (lst("boot"), [[ramp(0.6, 600, 10)] * 2] * 2, extra)})
        return res, out.splitlines()[-1]
    res, line = case(top_sha="0123456789abcdef")
    res_none, line_none = case()
    ok = [line.endswith(" top=0123456789abcdef"),
          line_none.endswith(" top=unknown") and len(res_none) == len(res) > 0]
    table.extend([("REPLAY-SHA", "good top_sha in the VERDICT line", ok[0]),
                  ("REPLAY-SHA", "damaged pickle without top_sha: unknown, judged", ok[1])])
    return all(ok)


def take_cases(good, damaged, lists_case, lst, ramp):
    """MONO spike, SCALE zip, TRIG / FRESH new-record cases (helpers of truth_selftest.py)"""
    boot, single, zip_txt = lst("boot"), lst("single"), lst("zip")
    ramps = [[ramp(0.6, 600, 10)] * 2] * 2
    spike = ramp(0.6, 600, 10)
    spike[100] = 127                    # lower half: rise and drop both > half the span
    again = lambda i, r: dict(take_start=0, take_ref=r[0x16]) if i == 1 else {}   # take 1 = take 0

    def zip_at(text):                   # both zip takes as the ramp model makes them
        return [ramp_take(text, 0, 469840), ramp_take(text, 1, 469664)]

    def case(**lists):
        return lists_case("take", lists)[0]
    boot_zip = lambda text: case(boot=(boot, ramps, {}), zip=(zip_txt, zip_at(text), {}))
    # SINGLE: one lane; the good FRESH rows are part of the HIRES / LANE / MERGE good cases
    one = [r[:1] for r in ramps]
    fresh = [damaged("FRESH", name + ": take 1 = take 0",
                     case(**{name: (lst(name), takes, dict(over=again, stim=dict(sh=0)))}))
             for name, takes in (("acq_hires", ramps), ("lane_single_s0", one),
                                 ("record_single", one))]
    z271 = zip_txt.replace("W 20 270f", "W 20 010e")
    return fresh + [
        damaged("MONO", "single full-scale spike (rise > half)",
                case(deep=(lst("deep"), [[spike] * 2] * 2, {}))),
        good("SCALE", "zip takes of the ramp model", boot_zip(zip_txt)),
        damaged("SCALE", "zip takes at 271 clocks a sample", boot_zip(z271)),
        damaged("TRIG", "take 1 = take 0 (same start, ref, lanes)",
                case(boot=(boot, ramps, dict(over=again)))),
        good("TRIG", "single: ramp period = 32 rings, same start by the stimulus",
             case(single=(single, [[ramp(0.6, 166, 10)]] * 2, dict(over=again)))),
    ]
