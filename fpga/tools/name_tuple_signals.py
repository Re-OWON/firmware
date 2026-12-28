# Functional signal names in the netlist: Amaranth names a Signal after its variable only for a
# single assignment target; `a, b = Signal(3), Signal(3)` leaves both without a name, which
# the emitter refuses. Adds name="<target>" to every Signal(...) call without name= in a tuple
# assignment.
# Reads the FILEs, changes them in place, prints the number of names added per file.
# Usage: python3 -I name_tuple_signals.py FILE...
# Exit: 0 = done, 1 = a call over more than one line (its file is not changed), 2 = wrong arguments
import ast
import os
import sys


def unnamed_calls(tree):
    """(target name, call) of every Signal(...) without name= in `a, b = Signal(..), Signal(..)`"""
    for node in ast.walk(tree):
        if not (isinstance(node, ast.Assign) and len(node.targets) == 1):
            continue
        target, value = node.targets[0], node.value
        if not (isinstance(target, ast.Tuple) and isinstance(value, ast.Tuple) and len(target.elts) == len(value.elts)):
            continue
        for t, v in zip(target.elts, value.elts):
            if (isinstance(t, ast.Name) and isinstance(v, ast.Call) and getattr(v.func, "id", "") == "Signal"
                    and not any(k.arg == "name" for k in v.keywords)):
                yield t.id, v


def add_names(path):
    with open(path) as f:
        source = f.read()
    lines = source.split("\n")
    calls = sorted(unnamed_calls(ast.parse(source)), key=lambda c: (c[1].lineno, c[1].col_offset), reverse=True)
    # right to left keeps the earlier columns valid
    for name, call in calls:
        if call.end_lineno != call.lineno:
            sys.exit("%s:%d: the Signal call of %s is longer than one line: name it by hand" % (path, call.lineno, name))
        line = lines[call.lineno - 1].encode()        # ast counts columns in bytes
        close = call.end_col_offset - 1
        text = '%sname="%s"' % (", " if call.args or call.keywords else "", name)
        lines[call.lineno - 1] = (line[:close] + text.encode() + line[close:]).decode()
    if calls:
        with open(path, "w") as f:
            f.write("\n".join(lines))
    print(path, len(calls))


paths = sys.argv[1:]
if not paths or not all(os.path.isfile(p) for p in paths):
    print("usage: name_tuple_signals.py FILE...", file=sys.stderr)
    sys.exit(2)
for p in paths:
    add_names(p)
