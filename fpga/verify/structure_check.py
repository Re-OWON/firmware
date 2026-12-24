#!/usr/bin/env python3
"""Structure rules of the Amaranth design that a text check can hold (coding guidelines S8 / A3, FPGA plan D8). Host only,
reads fpga/hds307s/*.py; run by toolchain/check/code_gate.sh (default run), alone for the self-test.
  1 no `*` between two signals: a product whose two operands are both non-constant, lower-case rooted expressions
    (`a * b`, `self.x * self.y`, `a *= b`) in a file that imports amaranth. A hardware multiplier goes through the
    wrappers of eg4.py (guidelines A3); a product of two parameters is written with constants (UPPER_CASE names).
  2 an `elaborate` method over 150 lines is listed in ELABORATE_LONG with its size; it may grow by 10 lines, no more.
Usage: python3 -I fpga/verify/structure_check.py [ROOT]       ROOT = the hds307s dir (default: this script's ../..)
       python3 -I fpga/verify/structure_check.py --selftest   one damaged tree per rule, prints n/n
Last line: STRUCTURE PASS n/n | STRUCTURE FAIL <n> (<first message>); exit 0 | 1. An unknown option exits 2."""
import ast
import os
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ELABORATE_LIMIT = 150
ELABORATE_SLACK = 10
# the elaborate methods over the limit today: file -> lines of the longest one (a number is
# lowered with the method, never raised beyond the slack; a new entry needs a reason in the commit)
ELABORATE_LONG = {
    'fpga/hds307s/record_writer.py': 201,
    'fpga/hds307s/slot_manager.py': 162,
}
N_RULES = 2


def design_files(root):
    top = os.path.join(root, 'fpga', 'hds307s')
    return sorted(os.path.join('fpga', 'hds307s', f) for f in os.listdir(top) if f.endswith('.py')) if os.path.isdir(top) else []


def root_name(node):
    """The Name an expression is built on (through attribute, subscript and call), or None."""
    while isinstance(node, (ast.Attribute, ast.Subscript, ast.Call)):
        node = node.func if isinstance(node, ast.Call) else node.value
    return node if isinstance(node, ast.Name) else None


def signal_like(node):
    """True for an operand that can be a signal: rooted on a lower-case name, not a constant, a list or a text."""
    if isinstance(node, (ast.Constant, ast.List, ast.Tuple, ast.Set, ast.Dict, ast.JoinedStr)):
        return False
    if isinstance(node, ast.BinOp):
        return signal_like(node.left) or signal_like(node.right)
    if isinstance(node, ast.UnaryOp):
        return signal_like(node.operand)
    name = root_name(node)
    return name is not None and not name.id.isupper() and not name.id.startswith('_')


def failures(root):
    """Messages of the failing rules on the tree ROOT, in rule order (empty = all pass)."""
    stars, longs = [], []
    for rel in design_files(root):
        text = open(os.path.join(root, rel), encoding='utf-8').read()
        tree = ast.parse(text, rel)
        if 'amaranth' in text:
            for x in ast.walk(tree):
                pair = None
                if isinstance(x, ast.BinOp) and isinstance(x.op, ast.Mult):
                    pair = (x.left, x.right)
                elif isinstance(x, ast.AugAssign) and isinstance(x.op, ast.Mult):
                    pair = (x.target, x.value)
                if pair and signal_like(pair[0]) and signal_like(pair[1]):
                    stars.append(f'{rel}:{x.lineno}: `*` between signals: {ast.unparse(x)[:60]}')
        size = max([x.end_lineno - x.lineno + 1 for x in ast.walk(tree) if isinstance(x, ast.FunctionDef) and x.name == 'elaborate'],
                   default=0)
        if size > ELABORATE_LIMIT and size > ELABORATE_LONG.get(rel, 0) + (ELABORATE_SLACK if rel in ELABORATE_LONG else 0):
            longs.append(f'{rel}: elaborate has {size} lines (limit {ELABORATE_LIMIT}; table: {ELABORATE_LONG.get(rel, "not listed")})')
    return stars + longs


def selftest():
    good = {'fpga/hds307s/a.py': 'from amaranth import *\n\n\nclass A:\n    def elaborate(self, p):\n        return self.x * 3\n'}
    cases = {'star between signals': {'fpga/hds307s/a.py': good['fpga/hds307s/a.py'].replace('self.x * 3', 'self.x * self.y')},
             'long elaborate not listed': {'fpga/hds307s/a.py': good['fpga/hds307s/a.py'] + '        pass\n' * 160}}
    ok = 0
    with tempfile.TemporaryDirectory() as d:
        n_ok = 0
        for i, (name, files) in enumerate([('clean', good)] + list(cases.items())):
            tree = os.path.join(d, str(i))
            for rel, text in files.items():
                os.makedirs(os.path.dirname(os.path.join(tree, rel)), exist_ok=True)
                open(os.path.join(tree, rel), 'w').write(text)
            msgs = failures(tree)
            good_run = (not msgs) if name == 'clean' else bool(msgs)
            print(f'{"ok  " if good_run else "FAIL"} {name}: {msgs[0] if msgs else "no message"}')
            n_ok += good_run
            ok += good_run
    print(f'STRUCTURE SELFTEST {n_ok}/{1 + len(cases)}')
    return 0 if n_ok == 1 + len(cases) else 1


def main(argv):
    if argv[1:] == ['--selftest']:
        return selftest()
    if len(argv) > 2 or (len(argv) == 2 and argv[1].startswith('-')):
        print(__doc__.split('Usage:')[1].split('Last line')[0], file=sys.stderr)
        return 2
    root = os.path.abspath(argv[1]) if len(argv) > 1 else os.path.dirname(os.path.dirname(HERE))
    msgs = failures(root)
    for m in msgs:
        print(f'FAIL {m}')
    print(f'STRUCTURE FAIL {len(msgs)} ({msgs[0]})' if msgs else f'STRUCTURE PASS {N_RULES}/{N_RULES}')
    return 1 if msgs else 0


if __name__ == '__main__':
    sys.exit(main(sys.argv))
