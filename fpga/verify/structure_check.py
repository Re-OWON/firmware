#!/usr/bin/env python3
"""Structure rules of the Amaranth design that a text check can hold (coding guidelines S8 / A1 / A3 / A5, FPGA plan D8).
Host only, reads fpga/hds307s/*.py and fpga/README.md; run by toolchain/check/code_gate.sh (default run), alone for the
self-test. No rule has an exception list for a fault: a file that breaks a rule is fixed.
  1 no `*` between two signals: a product whose two operands are both non-constant, lower-case rooted expressions
    (`a * b`, `self.x * self.y`, `a *= b`) in a file that imports amaranth. A hardware multiplier goes through the
    wrappers of eg4.py (guidelines A3); a product of two parameters is written with constants (UPPER_CASE names).
  2 an `elaborate` method has at most 150 lines (guidelines S8).
  3 every fpga/hds307s/*.py has a name in the first column of the module table of fpga/README.md, and every name there
    is a file.
  4 `ClockDomain(` only in the files of CLOCK_DOMAIN_FILES (guidelines A5: product blocks run in the core clock).
  5 `Instance(` (a chip primitive) only in the files of INSTANCE_FILES (guidelines A3: through eg4.py, the chip top).
  6 a register address as a literal only in regmap_v3.py and rows_*.py: no comparison of an address (`addr`, `waddr`,
    `rd_addr`, `r.addr` ...) with an integer, and no `Row(` call, outside them (guidelines A1, S2).
  7 a synchroniser (FFSynchronizer, PulseSynchronizer, ResetSynchronizer, AsyncFFSynchronizer, any import of
    amaranth.lib.cdc) only in cdc.py (guidelines A5).
Usage: python3 -I fpga/verify/structure_check.py [ROOT]       ROOT = the hds307s dir (default: this script's ../..)
       python3 -I fpga/verify/structure_check.py --selftest   one damaged tree per rule, prints n/n
Last line: STRUCTURE PASS n/n | STRUCTURE FAIL <n> (<first message>); exit 0 | 1. An unknown option exits 2."""
import ast
import os
import re
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ELABORATE_LIMIT = 150
DESIGN = 'fpga/hds307s'
# the files that hold the construct today (a new file in a list needs a reason in the commit)
CLOCK_DOMAIN_FILES = ('chip.py', 'clocks.py', 'pads.py', 'testbank.py', 'top.py')
INSTANCE_FILES = ('clocks.py', 'eg4.py', 'multiboot.py', 'pads.py')
SYNCHRONISERS = ('FFSynchronizer', 'PulseSynchronizer', 'ResetSynchronizer', 'AsyncFFSynchronizer')
ADDRESS_NAME = re.compile(r'^(r|w|rd|wr|reg|bus)?_?addr(ess)?$')
N_RULES = 7


def design_files(root):
    top = os.path.join(root, 'fpga', 'hds307s')
    found = []
    for d, ds, fs in os.walk(top):
        ds[:] = sorted(x for x in ds if x != '__pycache__')
        found += [os.path.relpath(os.path.join(d, f), root) for f in fs if f.endswith('.py')]
    return sorted(found)


def own_name(rel):
    """The file name that the file lists of the rules name: the base name of a file of fpga/hds307s, the whole path below it."""
    return os.path.relpath(rel, os.path.join('fpga', 'hds307s'))


def root_name(node):
    """The Name an expression is built on (through attribute, subscript and call), or None."""
    while isinstance(node, (ast.Attribute, ast.Subscript, ast.Call)):
        node = node.func if isinstance(node, ast.Call) else node.value
    return node if isinstance(node, ast.Name) else None


def signal_like(node):
    """True for an operand that can be a signal: rooted on a lower-case name (a leading `_` does not make it a
    constant), not a constant, a list or a text."""
    if isinstance(node, (ast.Constant, ast.List, ast.Tuple, ast.Set, ast.Dict, ast.JoinedStr)):
        return False
    if isinstance(node, ast.BinOp):
        return signal_like(node.left) or signal_like(node.right)
    if isinstance(node, ast.UnaryOp):
        return signal_like(node.operand)
    name = root_name(node)
    return name is not None and not name.id.lstrip('_').isupper() and name.id.strip('_') != ''


def call_name(node):
    """The last name of what a Call calls (`Instance` for `Instance(...)` and for `x.Instance(...)`), else ''."""
    f = node.func
    return f.id if isinstance(f, ast.Name) else f.attr if isinstance(f, ast.Attribute) else ''


def star_between_signals(rel, tree):
    out = []
    for x in ast.walk(tree):
        pair = None
        if isinstance(x, ast.BinOp) and isinstance(x.op, ast.Mult):
            pair = (x.left, x.right)
        elif isinstance(x, ast.AugAssign) and isinstance(x.op, ast.Mult):
            pair = (x.target, x.value)
        if pair and signal_like(pair[0]) and signal_like(pair[1]):
            out.append(f'{rel}:{x.lineno}: `*` between signals: {ast.unparse(x)[:60]}')
    return out


def long_elaborate(rel, tree):
    size = max([x.end_lineno - x.lineno + 1 for x in ast.walk(tree) if isinstance(x, ast.FunctionDef) and x.name == 'elaborate'],
               default=0)
    return [f'{rel}: elaborate has {size} lines (limit {ELABORATE_LIMIT})'] if size > ELABORATE_LIMIT else []


def calls_outside(rel, tree, names, allowed, what):
    """Messages for every call of one of `names` in a file whose base name is not in `allowed`."""
    if own_name(rel) in allowed:
        return []
    return [f'{rel}:{x.lineno}: {what}: {ast.unparse(x)[:50]}' for x in ast.walk(tree)
            if isinstance(x, ast.Call) and call_name(x) in names]


def address_side(node):
    """True for an expression that is an address: a name `addr`, `waddr`, `rd_addr` ... (also as an attribute or an
    index) or a set / list of such names."""
    if isinstance(node, (ast.SetComp, ast.ListComp, ast.GeneratorExp)):
        return address_side(node.elt)
    while isinstance(node, ast.Subscript):
        node = node.value
    last = node.id if isinstance(node, ast.Name) else node.attr if isinstance(node, ast.Attribute) else ''
    return bool(ADDRESS_NAME.match(last))


def integer_side(node):
    """True for an integer literal, or a set / list / tuple that holds one."""
    if isinstance(node, (ast.Set, ast.List, ast.Tuple)):
        return any(integer_side(e) for e in node.elts)
    return isinstance(node, ast.Constant) and type(node.value) is int


def address_literals(rel, tree):
    if own_name(rel) == 'regmap_v3.py' or own_name(rel).startswith('rows_'):
        return []
    out = [f'{rel}:{x.lineno}: register address as a literal: {ast.unparse(x)[:60]}' for x in ast.walk(tree)
           if isinstance(x, ast.Compare) and any(address_side(p) for p in [x.left] + x.comparators)
           and any(integer_side(p) for p in [x.left] + x.comparators)]
    return out + [f'{rel}:{x.lineno}: a register row outside the rows files: {ast.unparse(x)[:50]}'
                  for x in ast.walk(tree) if isinstance(x, ast.Call) and call_name(x) == 'Row']


def synchronisers(rel, tree):
    if own_name(rel) == 'cdc.py':
        return []
    out = calls_outside(rel, tree, SYNCHRONISERS, (), 'a synchroniser outside cdc.py')
    for x in ast.walk(tree):
        if (isinstance(x, ast.ImportFrom) and x.module == 'amaranth.lib.cdc') or \
           (isinstance(x, ast.ImportFrom) and x.module == 'amaranth.lib' and any(a.name == 'cdc' for a in x.names)) or \
           (isinstance(x, ast.Import) and any(a.name == 'amaranth.lib.cdc' for a in x.names)):
            out.append(f'{rel}:{x.lineno}: amaranth.lib.cdc imported outside cdc.py')
    return out


def module_table(root):
    """The file names of the first column of the module table of fpga/README.md ({} when there is no table)."""
    path = os.path.join(root, 'fpga', 'README.md')
    if not os.path.isfile(path):
        return None
    names, in_table = set(), False
    for line in open(path, encoding='utf-8').read().split('\n'):
        if line.startswith('| module |'):
            in_table = True
        elif in_table and line.startswith('|'):
            names |= set(re.findall(r'`([A-Za-z0-9_]+\.py)`', line.split('|')[1]))
        elif in_table:
            break
    return names


def readme_rows(root, files):
    table = module_table(root)
    if table is None:
        return ['fpga/README.md: not found']
    have = {os.path.basename(f) for f in files}
    return [f'fpga/README.md: no row for {DESIGN}/{n}' for n in sorted(have - table)] + \
           [f'fpga/README.md: row of {n}, no file {DESIGN}/{n}' for n in sorted(table - have)]


def failures(root):
    """Messages of the failing rules on the tree ROOT, in rule order (empty = all pass)."""
    rules = [[] for _ in range(N_RULES)]
    files = design_files(root)
    for rel in files:
        text = open(os.path.join(root, rel), encoding='utf-8').read()
        tree = ast.parse(text, rel)
        if 'amaranth' in text:
            rules[0] += star_between_signals(rel, tree)
        rules[1] += long_elaborate(rel, tree)
        rules[3] += calls_outside(rel, tree, ('ClockDomain',), CLOCK_DOMAIN_FILES, 'a clock domain outside its files')
        rules[4] += calls_outside(rel, tree, ('Instance',), INSTANCE_FILES, 'a chip primitive outside its files')
        rules[5] += address_literals(rel, tree)
        rules[6] += synchronisers(rel, tree)
    rules[2] = readme_rows(root, files)
    return [m for r in rules for m in r]


GOOD_BLOCK = 'from amaranth import *\n\n\nclass A:\n    def elaborate(self, p):\n        return self.x * 3\n'
# a tree that holds each construct only where it is allowed
GOOD_TREE = {
    'fpga/hds307s/a.py': GOOD_BLOCK,
    'fpga/hds307s/clocks.py': 'from amaranth import *\nm.domains += ClockDomain("ref")\n',
    'fpga/hds307s/eg4.py': 'from amaranth import *\nx = Instance("LUT4")\n',
    'fpga/hds307s/cdc.py': 'from amaranth.lib.cdc import FFSynchronizer\nx = FFSynchronizer(a, b)\n',
    'fpga/hds307s/rows_x.py': 'ROWS = [Row(0x10, "x", "W")]\nif r.addr == 0x10:\n    pass\n',
    'fpga/README.md': '| module | function |\n|---|---|\n| `a.py`, `clocks.py` | x |\n| `eg4.py`, `cdc.py` | y |\n| `rows_x.py` | z |\n\ntext\n',
}


def damaged(**changes):
    """GOOD_TREE with some files replaced (a text) or added."""
    return dict(GOOD_TREE, **changes)


def selftest():
    a = 'fpga/hds307s/a.py'
    cases = {
        'star between signals': damaged(**{a: GOOD_BLOCK.replace('self.x * 3', 'self.x * self.y')}),
        'star between names with a leading underscore': damaged(**{a: GOOD_BLOCK + '_p = 1\n_q = 2\n_r = _p * _q\n'}),
        'long elaborate': damaged(**{a: GOOD_BLOCK + '        pass\n' * 160}),
        'file without a README row': damaged(**{'fpga/hds307s/b.py': 'x = 1\n'}),
        'README row without a file': damaged(**{'fpga/README.md': GOOD_TREE['fpga/README.md'].replace('| `rows_x.py`', '| `rows_x.py`, `gone.py`')}),
        'ClockDomain outside its files': damaged(**{a: GOOD_BLOCK + 'm.domains += ClockDomain("fast")\n'}),
        'Instance outside its files': damaged(**{a: GOOD_BLOCK + 'x = Instance("EG_PHY_PLL")\n'}),
        'address compared with a literal': damaged(**{a: GOOD_BLOCK + 'm.d.comb += hit.eq(waddr == 0x12)\n'}),
        'row outside the rows files': damaged(**{a: GOOD_BLOCK + 'ROWS = [Row(0x10, "x", "W")]\n'}),
        'synchroniser outside cdc.py': damaged(**{a: GOOD_BLOCK + 'x = FFSynchronizer(a, b, o_domain="ps")\n'}),
        'cdc import outside cdc.py': damaged(**{a: 'from amaranth.lib.cdc import PulseSynchronizer\n' + GOOD_BLOCK}),
    }
    # (what the message must say): a subfolder of fpga/hds307s is read;
    # its file names no allowed file by its base name
    sub = {'a * b in a subfolder': ('x.py', 'from amaranth import *\nz = a * b\n', 'between signals'),
           'Instance in a subfolder': ('x.py', 'x = Instance("LUT4")\n', 'chip primitive'),
           'Instance in a subfolder file named like an allowed one': ('eg4.py', 'x = Instance("LUT4")\n', 'chip primitive')}
    for name, (base, text, _) in sub.items():
        cases[name] = damaged(**{'fpga/hds307s/sub/' + base: text, 'fpga/README.md': GOOD_TREE['fpga/README.md'].replace('| `a.py`', '| `%s`, `a.py`' % base)})
    n_ok = 0
    with tempfile.TemporaryDirectory() as d:
        for i, (name, files) in enumerate([('clean', GOOD_TREE)] + list(cases.items())):
            tree = os.path.join(d, str(i))
            for rel, text in files.items():
                os.makedirs(os.path.dirname(os.path.join(tree, rel)), exist_ok=True)
                open(os.path.join(tree, rel), 'w').write(text)
            msgs = failures(tree)
            good_run = (not msgs) if name == 'clean' else any(sub[name][2] in m for m in msgs) if name in sub else bool(msgs)
            print(f'{"ok  " if good_run else "FAIL"} {name}: {msgs[0] if msgs else "no message"}')
            n_ok += good_run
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
