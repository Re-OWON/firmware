"""Compares the replays of the same lists on two cosim models (the plain one and the activity-gated
one, fpga/scope/verify/cosim/libkey.sh): every field of the pickles of replay.py except `lib` must be
equal, times included. Reads PLAIN_DIR/<list>.pkl and GATED_DIR/<list>.pkl, writes no file. Per list
one line 'MODELS <list> equal' or 'MODELS <list> DIFFERENT <field>[<index>]..: <plain> != <gated>'
(the first difference), last line
'MODELS PASS|FAIL <equal>/<lists>'. Exit 0 only for PASS, 1 for FAIL, 2 for a wrong call.
Usage: python3 -I fpga/scope/verify/v3stim/model_compare.py PLAIN_DIR GATED_DIR LIST...
       python3 -I fpga/scope/verify/v3stim/model_compare.py --selftest"""
import copy
import os
import pickle
import sys

# what a replay observes of the model; a field without an entry in any list was not compared
OBSERVED = ("takes", "reads", "pops", "polls", "lcd")


def first_difference(a, b, path=""):
    """'<path>: <a> != <b>' of the first value that differs, None when a and b are equal"""
    if isinstance(a, dict) and isinstance(b, dict):
        for key in [*a, *(k for k in b if k not in a)]:
            name = "%s.%s" % (path, key) if path else key
            if key not in a or key not in b:
                return "%s: only in the %s replay" % (name, "first" if key in a else "second")
            found = first_difference(a[key], b[key], name)
            if found:
                return found
        return None
    if isinstance(a, list) and isinstance(b, list):
        for i, (x, y) in enumerate(zip(a, b)):
            found = first_difference(x, y, "%s[%d]" % (path, i))
            if found:
                return found
        return None if len(a) == len(b) else "%s: %d != %d entries" % (path, len(a), len(b))
    return None if a == b else "%s: %.60r != %.60r" % (path, a, b)


def replay_difference(a, b):
    """first difference of two replay pickles; `lib` names the model and its build time, so it is
    left out"""
    return first_difference(*({k: v for k, v in p.items() if k != "lib"} for p in (a, b)))


def compare(pairs):
    """pairs: list name -> (plain pickle, gated pickle). Returns (lines, passed)"""
    lines, equal = [], 0
    for name, (plain, gated) in pairs.items():
        if plain["lib"].split()[0] == gated["lib"].split()[0]:
            found = "lib: both replays ran on %s" % plain["lib"].split()[0]
        else:
            found = replay_difference(plain, gated)
        equal += not found
        lines.append("MODELS %s %s" % (name, "DIFFERENT " + found if found else "equal"))
    unseen = [f for f in OBSERVED if not any(plain[f] for plain, _ in pairs.values())]
    if unseen:
        lines.append("MODELS nothing to compare in any list: %s" % ", ".join(unseen))
    passed = equal == len(pairs) and not unseen
    lines.append("MODELS %s %d/%d" % ("PASS" if passed else "FAIL", equal, len(pairs)))
    return lines, passed


def selftest():
    def replay(lib):
        return dict(list="T 2\n", lib=lib + " 2000-01-01T00:00", reads=[dict(reg=0x0E, value=16)], polls=[dict(value=1)],
                    takes=[dict(take_len=2, triggered=1, t_ready_ns=8.0, words=[0x0102, 0x0304])],
                    pops=[dict(words=[7, 8])], lcd=[dict(clocks=2, words=[5, 6])])

    def damaged(change):
        gated = replay("gated.so")
        change(gated)
        return {"a": (replay("plain.so"), replay("gated.so")), "b": (replay("plain.so"), gated)}

    empty = [dict(replay(lib), **{f: [] for f in OBSERVED}) for lib in ("plain.so", "gated.so")]
    no_pops = [dict(replay(lib), pops=[]) for lib in ("plain.so", "gated.so")]
    # (what, pairs, text of the output, passed)
    cases = [
        ("equal", damaged(lambda g: None), "MODELS PASS 2/2", True),
        ("take word", damaged(lambda g: g["takes"][0]["words"].__setitem__(1, 0x0305)),
         "MODELS b DIFFERENT takes[0].words[1]: 772 != 773", False),
        ("read value", damaged(lambda g: g["reads"][0].update(value=17)), "b DIFFERENT reads[0].value: 16 != 17", False),
        ("pop word", damaged(lambda g: g["pops"][0]["words"].__setitem__(0, 6)), "b DIFFERENT pops[0].words[0]: 7 != 6", False),
        ("poll timeout", damaged(lambda g: g["polls"][0].update(value=None)), "b DIFFERENT polls[0].value: 1 != None", False),
        ("lcd word", damaged(lambda g: g["lcd"][0]["words"].__setitem__(1, 4)), "b DIFFERENT lcd[0].words[1]: 6 != 4", False),
        ("time", damaged(lambda g: g["takes"][0].update(t_ready_ns=16.0)), "b DIFFERENT takes[0].t_ready_ns: 8.0 != 16.0", False),
        ("take missing", damaged(lambda g: g["takes"].pop()), "b DIFFERENT takes: 1 != 0 entries", False),
        ("word missing", damaged(lambda g: g["lcd"][0]["words"].pop()), "b DIFFERENT lcd[0].words: 2 != 1 entries", False),
        ("field missing", damaged(lambda g: g.pop("pops")), "b DIFFERENT pops: only in the first replay", False),
        ("one of two lists", damaged(lambda g: g["reads"].clear()), "MODELS FAIL 1/2", False),
        ("same model twice", {"a": (replay("plain.so"), replay("plain.so"))}, "a DIFFERENT lib: both replays ran on plain.so", False),
        ("empty replays", {"a": empty}, "MODELS nothing to compare in any list: takes, reads, pops, polls, lcd", False),
        ("one field never seen", {"a": no_pops}, "MODELS nothing to compare in any list: pops", False),
        ("no list", {}, "MODELS FAIL 0/0", False),
    ]
    bad = 0
    for what, pairs, text, passed in cases:
        before = copy.deepcopy(pairs)
        lines, got = compare(pairs)
        if got != passed or not any(text in line for line in lines) or pairs != before:
            bad += 1
            print("SELFTEST case wrong: %s: %s" % (what, lines))
    print("SELFTEST %s (%d cases)" % ("FAIL" if bad else "PASS", len(cases)))
    return bad == 0


def load(directory, name):
    with open(os.path.join(directory, name + ".pkl"), "rb") as fh:
        return pickle.load(fh)


def main(args):
    if args == ["--selftest"]:
        return 0 if selftest() else 1
    if len(args) < 3 or any(a.startswith("-") for a in args):
        print(__doc__, file=sys.stderr)
        return 2
    plain, gated, *names = args
    try:
        pairs = {n: (load(plain, n), load(gated, n)) for n in names}
    except (OSError, EOFError, pickle.UnpicklingError) as err:
        print("MODELS no replay: %s\nMODELS FAIL 0/%d" % (err, len(names)))
        return 1
    lines, passed = compare(pairs)
    print("\n".join(lines))
    return 0 if passed else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
