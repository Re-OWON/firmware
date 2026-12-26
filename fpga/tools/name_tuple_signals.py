# Functional signal names in the netlist: Amaranth names a Signal after its variable only for a
# single assignment target; `a, b = Signal(3), Signal(3)` leaves both as $signal$N in the netlist
# (unreadable in timing reports, e.g. a worst path through $signal$99). Adds name="<target>" to
# every Signal(...) call without name= in a tuple assignment of matching length.
# Usage: python3 -I name_tuple_signals.py FILE...   (edits in place; prints the count per file)
import ast, sys

for path in sys.argv[1:]:
    src = open(path).read(); lines = src.split("\n"); edits = []
    for node in ast.walk(ast.parse(src)):
        if not (isinstance(node, ast.Assign) and len(node.targets) == 1 and isinstance(node.targets[0], ast.Tuple)
                and isinstance(node.value, ast.Tuple) and len(node.targets[0].elts) == len(node.value.elts)):
            continue
        for t, v in zip(node.targets[0].elts, node.value.elts):
            if (isinstance(t, ast.Name) and isinstance(v, ast.Call) and isinstance(v.func, ast.Name) and v.func.id == "Signal"
                    and not any(k.arg == "name" for k in v.keywords)):
                # one-line calls only (all current cases)
                assert v.end_lineno == v.lineno, (path, v.lineno)
                sep = ", " if (v.args or v.keywords) else ""
                edits.append((v.end_lineno - 1, v.end_col_offset - 1, '%sname="%s"' % (sep, t.id)))
    # right to left keeps earlier offsets valid
    for ln, col, txt in sorted(edits, reverse=True):
        b = lines[ln].encode()
        assert b[col:col + 1] == b")", (path, ln + 1)
        lines[ln] = (b[:col] + txt.encode() + b[col:]).decode()
    open(path, "w").write("\n".join(lines))
    print(path, len(edits))
