#!/usr/bin/env python3
"""Structure rules of the Amaranth design that a text check can hold (CODING.md S8, A1, A3, A5).
Host only, reads the *.py of the packages below fpga/ (PACKAGES) and fpga/README.md; run by
toolchain/check/code_gate.sh (default run), alone for the self-test. No rule has an exception list
for a fault: a file that breaks a rule is fixed. The eight rules stand above their functions.
Usage: python3 -I fpga/common/verify/structure_check.py [ROOT]      ROOT = the hds307s dir (default: the one above fpga/)
       python3 -I fpga/common/verify/structure_check.py --selftest  one damaged tree per rule, prints n/n
Last line: STRUCTURE PASS n/n | STRUCTURE FAIL <n> (<first message>); exit 0 | 1; bad option: 2."""
import ast
import os
import re
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ELABORATE_LIMIT = 150
# the packages of the design below fpga/; a tree holds one or more of them
PACKAGES = ('boards', 'common', 'scope', 'restore')
# directories of a package that hold no design: only rule 8 reads them
NO_DESIGN = ('verify', 'flow')
# Rule 8: the packages that a file of a package never imports, and the packages whose files name no
# path of `scope`
NO_IMPORT = {'boards': ('common', 'scope', 'restore'), 'common': ('scope', 'restore'), 'restore': ('scope',), 'scope': ('restore',)}
NO_SCOPE_PATH = ('common', 'restore')
# the files that hold the construct today (a new file in a list needs a reason in the commit).
# lvds_capture.py makes the falling edge of `lane_pad` a domain beside its only user: no new clock net
CORE_DOMAINS = ('sync', 'core')       # the core clock: `sync` in a block, `core` beside the core
CLOCK_DOMAIN_FILES = ('chip.py', 'clocks.py', 'lvds_capture.py', 'netlist.py', 'pads.py', 'testbank.py', 'top.py')
# the files that USE a domain other than the core one, in the forms of domain_uses(), each
# with its reason in the file: helpers with the domain as a parameter (cdc, eg4), the makers
# of the domains and of their clock and reset signals (chip, top), the reset generator in
# `ref` (clocks), the `ps`, `lcd` and `nwe` parts of the pads (pads), the write strobe that
# clocks the reload trigger (multiboot), the lcd clock part (compose), the bench domains (testbank),
# the ADC side of the crossing (lvds_capture), the switch of the ADC clock (link), the lane pads and
# the ADC clock pads (link_pads), the table of the clock crossings of a board, no logic (crossings),
# the domains that a block emitted alone gets from outside (netlist)
DOMAIN_USE_FILES = ('cdc.py', 'chip.py', 'clocks.py', 'compose.py', 'eg4.py', 'link.py', 'link_pads.py', 'lvds_capture.py', 'multiboot.py',
                    'netlist.py', 'pads.py', 'testbank.py', 'top.py', 'hds2102_ls/crossings.py', 'hds2202_ls/crossings.py',
                    'hds307s/crossings.py')
# `domain="comb"` (a memory port read) and `m.d.comb` name no clock
NO_CLOCK = ('comb',)
# Rule 5: `Instance(` (a chip primitive) only in INSTANCE_FILES (CODING.md A3: through the eg4
# wrappers and the chip top).
INSTANCE_FILES = ('clocks.py', 'eg4.py', 'link_clocks.py', 'link_pads.py', 'multiboot.py', 'pads.py')
SYNCHRONISERS = ('FFSynchronizer', 'PulseSynchronizer', 'ResetSynchronizer', 'AsyncFFSynchronizer')
ADDRESS_NAME = re.compile(r'^(r|w|rd|wr|reg|bus)?_?addr(ess)?$')
N_RULES = 8


def packages(root):
    return [p for p in PACKAGES if os.path.isdir(os.path.join(root, 'fpga', p))]


def package_files(root):
    """Every *.py of the packages, as a path below ROOT."""
    found = []
    for package in packages(root):
        for d, ds, fs in os.walk(os.path.join(root, 'fpga', package)):
            ds[:] = sorted(x for x in ds if x != '__pycache__')
            found += [os.path.relpath(os.path.join(d, f), root) for f in fs if f.endswith('.py')]
    return sorted(found)


def package_of(rel):
    return rel.split(os.sep)[1]


def own_name(rel):
    """The file name that the file lists of the rules name: the path below the package, which is the
    base name of a file that lies directly in it."""
    return os.path.join(*rel.split(os.sep)[2:])


def is_design(rel):
    return own_name(rel).split(os.sep)[0] not in NO_DESIGN


def root_name(node):
    """The Name an expression is built on (through attribute, subscript and call), or None."""
    while isinstance(node, (ast.Attribute, ast.Subscript, ast.Call)):
        node = node.func if isinstance(node, ast.Call) else node.value
    return node if isinstance(node, ast.Name) else None


def signal_like(node):
    """True for an operand that can be a signal: rooted on a lower-case name (a leading `_` does not
    make it a constant), not a constant, a list or a text."""
    if isinstance(node, (ast.Constant, ast.List, ast.Tuple, ast.Set, ast.Dict, ast.JoinedStr)):
        return False
    if isinstance(node, ast.BinOp):
        return signal_like(node.left) or signal_like(node.right)
    if isinstance(node, ast.UnaryOp):
        return signal_like(node.operand)
    name = root_name(node)
    return name is not None and not name.id.lstrip('_').isupper() and name.id.strip('_') != ''


def call_name(node):
    """The last name of what a Call calls (`Instance` for `Instance(...)` and for
    `x.Instance(...)`), else ''."""
    f = node.func
    return f.id if isinstance(f, ast.Name) else f.attr if isinstance(f, ast.Attribute) else ''


# Rule 1: no `*` between two signals: a product whose two operands are both non-constant,
# lower-case rooted expressions (`a * b`, `self.x * self.y`, `a *= b`) in a file that imports
# amaranth. A hardware multiplier goes through the wrappers of the eg4 module (CODING.md A3); a
# product of two parameters is written with constants (UPPER_CASE names).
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


# Rule 2: an `elaborate` method has at most ELABORATE_LIMIT lines (CODING.md S8).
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
    """True for an expression that is an address: a name `addr`, `waddr`, `rd_addr` ... (also as an
    attribute or an index) or a set / list of such names."""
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
    # `waddr == Const(0x12)`
    if isinstance(node, ast.Call) and call_name(node) == 'Const' and node.args:
        return integer_side(node.args[0])
    return isinstance(node, ast.Constant) and type(node.value) is int


def case_literal(node):
    """True for the pattern of a `Case` that is an integer or a bit-pattern text (or a tuple of
    them)."""
    if isinstance(node, ast.Tuple):
        return any(case_literal(e) for e in node.elts)
    return isinstance(node, ast.Constant) and type(node.value) in (int, str)


# Rule 6: a register address as a literal only in the register map and the row tables (modules
# regmap_v3 and rows_*): no comparison of an address (`addr`, `waddr`, `rd_addr`, `r.addr` ...)
# with an integer, no `Row(` call, and no `with m.Switch(<address>):` that holds a `m.Case` with
# an integer or a bit-pattern text, outside them (CODING.md A1, S2). NOT seen: a Switch on an
# alias or an expression of an address (`Cat`, a name that is no address name), a Case outside the
# `with` of its Switch.
def address_literals(rel, tree):
    if own_name(rel) == 'regmap_v3.py' or own_name(rel).startswith('rows_'):
        return []
    out = [f'{rel}:{x.lineno}: register address as a literal: {ast.unparse(x)[:60]}' for x in ast.walk(tree)
           if isinstance(x, ast.Compare) and any(address_side(p) for p in [x.left] + x.comparators)
           and any(integer_side(p) for p in [x.left] + x.comparators)]
    out += [f'{rel}:{x.lineno}: register address as a literal: {ast.unparse(x)[:60]}' for x in ast.walk(tree)
            if isinstance(x, ast.Call) and call_name(x) == 'matches' and isinstance(x.func, ast.Attribute)
            and address_side(x.func.value) and any(case_literal(a) or integer_side(a) for a in x.args)]
    out += [f'{rel}:{x.lineno}: a register row outside the rows files: {ast.unparse(x)[:50]}'
            for x in ast.walk(tree) if isinstance(x, ast.Call) and call_name(x) == 'Row']
    # `with m.Switch(waddr):` and a `m.Case(0x12)` inside it
    for x in ast.walk(tree):
        if isinstance(x, ast.With):
            for item in x.items:
                c = item.context_expr
                if isinstance(c, ast.Call) and call_name(c) == 'Switch' and c.args and address_side(c.args[0]):
                    out += [f'{rel}:{y.lineno}: address decoded by Switch / Case with a literal: {ast.unparse(y)[:50]}'
                            for b in x.body for y in ast.walk(b)
                            if isinstance(y, ast.Call) and call_name(y) == 'Case' and any(case_literal(a) for a in y.args)]
    return out


def const_text(node):
    """The text of a string constant, else None."""
    return node.value if isinstance(node, ast.Constant) and isinstance(node.value, str) else None


def is_domain_table(node):
    """`.d` of a module (`m.d`, `self.m.d`): the attribute that holds the statement lists of the
    domains."""
    return isinstance(node, ast.Attribute) and node.attr == 'd'


def known_domains(trees):
    """The names of the domains the design defines: a text given to `ClockDomain(` and the keys of
    `DOMAIN_CLOCK`."""
    names = set()
    for tree in trees:
        for x in ast.walk(tree):
            if isinstance(x, ast.Call) and call_name(x) == 'ClockDomain' and x.args and const_text(x.args[0]):
                names.add(const_text(x.args[0]))
            if isinstance(x, ast.Assign) and isinstance(x.value, ast.Dict) and \
               any(isinstance(t, ast.Name) and t.id == 'DOMAIN_CLOCK' for t in x.targets):
                names |= {const_text(k) for k in x.value.keys if const_text(k)}
    return names - set(CORE_DOMAINS)


# Rule 4 (CODING.md A5: product blocks run in the core clock): `ClockDomain(` only in
# CLOCK_DOMAIN_FILES; a USE of a domain other than the core one (CORE_DOMAINS; `comb` is no clock)
# only in DOMAIN_USE_FILES, in every form found here: `m.d.NAME`, `m.d[NAME]`, a keyword `domain=` /
# `i_domain=` / `o_domain=` (...`_domain`), `ClockSignal(NAME)`, `ResetSignal(NAME)`,
# `DomainRenamer(NAME)` or a dict of names, and the text of a domain the design defines
# (ClockDomain, DOMAIN_CLOCK) as an argument (`cross_flag(m, a, b, "lcd")`). A name that is no text
# (`m.d[domain]`, `domain=dom`) counts as a domain that can be any. NOT seen: a domain behind a
# variable that is passed positionally, an alias of `m.d`, `getattr(m.d, ...)`, a name built at
# run time.
def domain_uses(tree, known):
    """(line, form, domain) for every statement or argument of the design that names a clock domain
    other than the core one (CORE_DOMAINS; `comb` is no domain). domain is None where the name is
    not a text (a variable: it can be any)."""
    out = []

    def add(node, form, name):
        if name not in CORE_DOMAINS + NO_CLOCK:
            out.append((node.lineno, form, name))

    for x in ast.walk(tree):
        if isinstance(x, ast.Attribute) and is_domain_table(x.value) and x.attr != 'comb':
            add(x, 'm.d.NAME', x.attr)
        elif isinstance(x, ast.Subscript) and is_domain_table(x.value):
            add(x, 'm.d[NAME]', const_text(x.slice))
        elif isinstance(x, ast.keyword) and x.arg and (x.arg == 'domain' or x.arg.endswith('_domain')):
            add(x.value, x.arg + '=', const_text(x.value))
        elif isinstance(x, ast.Call) and call_name(x) in ('ClockSignal', 'ResetSignal'):
            arg = x.args[0] if x.args else next((k.value for k in x.keywords if k.arg == 'domain'), None)
            if arg is not None:
                add(x, call_name(x) + '(NAME)', const_text(arg))
        elif isinstance(x, ast.Call) and call_name(x) == 'DomainRenamer':
            arg = x.args[0] if x.args else next((k.value for k in x.keywords if k.arg == 'domains'), None)
            names = [arg] if not isinstance(arg, ast.Dict) else [e for kv in zip(arg.keys, arg.values) for e in kv]
            for e in names:
                add(x, 'DomainRenamer', const_text(e))
        elif isinstance(x, ast.Call) and call_name(x) != 'ClockDomain':
            for a in x.args:
                if const_text(a) in known:
                    add(a, 'text of a domain as an argument', const_text(a))
    return out


def domain_use_messages(rel, tree, known):
    if own_name(rel) in DOMAIN_USE_FILES:
        return []
    return [f'{rel}:{n}: a clock domain used outside its files: {form} {name if name else "(variable)"}'
            for n, form, name in domain_uses(tree, known)]


# Rule 7: a synchroniser (SYNCHRONISERS, any import of amaranth.lib.cdc) only in the cdc module
# (CODING.md A5).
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


# Rule 3: every design file of a package has a name in the first column of the module table of
# fpga/README.md, and every name there is a file (CODING.md A1). A name is `file.py`, or
# `package/file.py` where two packages have a file of that name.
def module_table(root):
    """The file names of the first column of the module table of fpga/README.md ({} when there is no
    table)."""
    path = os.path.join(root, 'fpga', 'README.md')
    if not os.path.isfile(path):
        return None
    names, in_table = set(), False
    for line in open(path, encoding='utf-8').read().split('\n'):
        if line.startswith('| module |'):
            in_table = True
        elif in_table and line.startswith('|'):
            names |= set(re.findall(r'`((?:[A-Za-z0-9_]+/)?[A-Za-z0-9_]+\.py)`', line.split('|')[1]))
        elif in_table:
            break
    return names


def readme_rows(root, files):
    table = module_table(root)
    if table is None:
        return ['fpga/README.md: not found']
    have = {f'{package_of(f)}/{os.path.basename(f)}' for f in files}
    named, out = set(), []
    for name in sorted(table):
        hits = {h for h in have if name in (h, h.split('/')[1])}
        if len(hits) == 1:
            named |= hits
        else:
            out.append(f'fpga/README.md: row of {name}, ' + (f'which can be {" or ".join(sorted(hits))}' if hits else 'no such file'))
    return [f'fpga/README.md: no row for fpga/{h}' for h in sorted(have - named)] + out


def imported_packages(rel, node):
    """The names directly below fpga/ that an import statement reaches (relative ones too)."""
    if isinstance(node, ast.Import):
        paths = [a.name.split('.') for a in node.names]
    elif isinstance(node, ast.ImportFrom):
        here = rel.split(os.sep)[1:-1]
        base = here[:max(0, len(here) - node.level + 1)] if node.level else []
        paths = [base + (node.module.split('.') if node.module else []) + [a.name] for a in node.names]
    else:
        return set()
    return {p[1] if p[0] == 'fpga' and len(p) > 1 else p[0] for p in paths}


def names_scope_path(node):
    """True for a call of open() or os.path.join() with a text in it that has the path part `scope`.
    The join of a text (`", ".join(...)`) is none."""
    if not isinstance(node, ast.Call) or call_name(node) not in ('open', 'join'):
        return False
    if call_name(node) == 'join' and isinstance(node.func, ast.Attribute) and \
       ast.unparse(node.func.value) not in ('os.path', 'path', 'posixpath'):
        return False
    return any('scope' in const_text(x).split('/') for a in node.args + [k.value for k in node.keywords]
               for x in ast.walk(a) if const_text(x))


# Rule 8: the restore image is built from `common` and `restore` alone. No file of a package, its
# benches and its flow too, imports a package that NO_IMPORT lists for it, and none of
# NO_SCOPE_PATH names a path of `scope` in open() or os.path.join() (a file read as text is an
# import too). NOT seen: a path part behind a variable, pathlib, importlib, a shell script.
def package_borders(rel, tree):
    own, out = package_of(rel), []
    reads = {}                                    # one message for `open(os.path.join(...))`
    for x in ast.walk(tree):
        out += [f'{rel}:{x.lineno}: package {own} imports {p}: {ast.unparse(x)[:60]}'
                for p in sorted(imported_packages(rel, x) & set(NO_IMPORT.get(own, ())))]
        if own in NO_SCOPE_PATH and names_scope_path(x):
            reads.setdefault(x.lineno, f'{rel}:{x.lineno}: package {own} names a path of scope: {ast.unparse(x)[:60]}')
    return out + list(reads.values())


def failures(root):
    """Messages of the failing rules on the tree ROOT, in rule order (empty = all pass)."""
    return [m for r in rule_failures(root) for m in r]


def rule_failures(root):
    """The messages of each rule on the tree ROOT: a list of N_RULES lists."""
    rules = [[] for _ in range(N_RULES)]
    every = package_files(root)
    files = [rel for rel in every if is_design(rel)]
    texts = {rel: open(os.path.join(root, rel), encoding='utf-8').read() for rel in every}
    trees = {rel: ast.parse(texts[rel], rel) for rel in every}
    known = known_domains(trees[rel] for rel in files)
    for rel in files:
        text, tree = texts[rel], trees[rel]
        if 'amaranth' in text:
            rules[0] += star_between_signals(rel, tree)
        rules[1] += long_elaborate(rel, tree)
        rules[3] += calls_outside(rel, tree, ('ClockDomain',), CLOCK_DOMAIN_FILES, 'a clock domain outside its files')
        rules[3] += domain_use_messages(rel, tree, known)
        rules[4] += calls_outside(rel, tree, ('Instance',), INSTANCE_FILES, 'a chip primitive outside its files')
        rules[5] += address_literals(rel, tree)
        rules[6] += synchronisers(rel, tree)
    rules[2] = readme_rows(root, files)
    for rel in every:
        rules[7] += package_borders(rel, trees[rel])
    return rules


# the forms that name the core clock or no clock, allowed in every file
GOOD_CORE = ('from amaranth import *\nm.d.comb += y.eq(x)\nm.d.sync += y.eq(x)\nm.d["core"] += y.eq(x)\n'
             'p = read_port(mem, "r", domain="comb")\nq = ClockSignal()\nr = DomainRenamer("core")(blk)\n'
             's = DomainRenamer({"sync": "core"})(blk)\nwith m.Switch(self.sel):\n    with m.Case(1):\n        pass\n')
# every form of a non-core domain, in a file of DOMAIN_USE_FILES
GOOD_LCD = ('m.d.lcd += x.eq(1)\nm.d["lcd"] += x.eq(1)\np = read_port(mem, "r", domain="lcd")\nq = ClockSignal("lcd")\n'
            'r = ResetSignal("lcd")\ns = DomainRenamer("lcd")(blk)\nt = DomainRenamer({"sync": "lcd"})(blk)\n'
            'cross_flag(m, a, b, "lcd")\nm.d[domain] += x.eq(1)\nu = bridge(a, b, o_domain=domain)\n')
GOOD_BLOCK = 'from amaranth import *\n\n\nclass A:\n    def elaborate(self, p):\n        return self.x * 3\n'
# a tree that holds each construct only where it is allowed
GOOD_TREE = {
    'fpga/scope/a.py': GOOD_BLOCK,
    'fpga/scope/clocks.py': 'from amaranth import *\nm.domains += ClockDomain("ref")\nm.domains += ClockDomain("lcd")\nm.domains += ClockDomain("ps")\n',
    'fpga/scope/eg4.py': 'from amaranth import *\nx = Instance("LUT4")\n',
    'fpga/scope/cdc.py': 'from amaranth.lib.cdc import FFSynchronizer\nx = FFSynchronizer(a, b)\n',
    'fpga/scope/core.py': GOOD_CORE,
    'fpga/scope/compose.py': GOOD_LCD,
    'fpga/scope/rows_x.py': 'ROWS = [Row(0x10, "x", "W")]\nif r.addr == 0x10:\n    pass\n',
    'fpga/README.md': ('| module | function |\n|---|---|\n| `a.py`, `clocks.py`, `core.py`, `compose.py` | x |\n'
                       '| `eg4.py`, `cdc.py` | y |\n| `rows_x.py` | z |\n\ntext\n'),
}


# the same in three packages: one file name in two of them, a bench that imports its own package, a
# text join and a file name that hold the word of rule 8 and are no path of the package
PACKAGE_TREE = {
    'fpga/common/eg4.py': GOOD_TREE['fpga/scope/eg4.py'],
    'fpga/common/verify/lookup.py': 'import os\nx = open(os.path.join(ROOT, "fpga", "scope.txt"))\ny = ", ".join(["scope", "common"])\n',
    'fpga/scope/chip.py': 'from common import eg4\nfrom ..common.eg4 import x\n',
    'fpga/scope/verify/chip/mk.py': 'import os\nfrom scope import chip\nx = open(os.path.join(ROOT, "fpga", "scope", "chip.py"))\n',
    'fpga/restore/chip.py': 'from common import eg4\nfrom . import text\n',
    'fpga/restore/text.py': 'LINES = []\n',
    'fpga/README.md': '| module | function |\n|---|---|\n| `eg4.py`, `text.py` | x |\n| `scope/chip.py`, `restore/chip.py` | y |\n\ntext\n',
}
PACKAGE_CASES = {
    'restore imports scope': {'fpga/restore/chip.py': 'from common import eg4\nfrom ..scope import chip\n'},
    'common reads a text of scope': {'fpga/common/eg4.py': 'import os\nx = open(os.path.join(ROOT, "fpga", "scope", "chip.py")).read()\n'},
}


def damaged(**changes):
    """GOOD_TREE with some files replaced (a text) or added."""
    return dict(GOOD_TREE, **changes)


# damaged trees of the rules 4 and 6 that the first version passed: (rule, text added to the block)
DOMAIN_CASES = {
    'domain: m.d.NAME': (4, 'm.d.lcd += x.eq(1)\n'),
    'domain: m.d[NAME]': (4, 'm.d["lcd"] += x.eq(1)\n'),
    'domain: m.d[variable]': (4, 'm.d[domain] += x.eq(1)\n'),
    'domain: domain= argument': (4, 'p = read_port(mem, "r", domain="lcd")\n'),
    'domain: domain= variable': (4, 'p = read_port(mem, "r", domain=dom)\n'),
    'domain: o_domain= argument': (4, 'x = bridge(a, b, o_domain="ps")\n'),
    'domain: ClockSignal': (4, 'q = ClockSignal("ps")\n'),
    'domain: ResetSignal': (4, 'q = ResetSignal("lcd")\n'),
    'domain: DomainRenamer text': (4, 's = DomainRenamer("lcd")(blk)\n'),
    'domain: DomainRenamer dict': (4, 's = DomainRenamer({"sync": "lcd"})(blk)\n'),
    'domain: text of a domain as an argument': (4, 'cross_flag(m, a, b, "lcd")\n'),
}
SWITCH_CASES = {
    'Switch on an address with an integer Case': (6, 'with m.Switch(waddr):\n    with m.Case(0x12):\n        pass\n'),
    'Switch on an attribute address with a pattern Case': (6, 'with m.Switch(self.bus.rd_addr[0:8]):\n    with m.Case("0001----"):\n        pass\n'),
}
ADDRESS_CASES = {
    'address .matches() with a literal': (6, 'm.d.comb += hit.eq(waddr.matches(0x12))\n'),
    'address compared with Const(literal)': (6, 'm.d.comb += hit.eq(waddr == Const(0x12))\n'),
}
NEW_CASES = {**DOMAIN_CASES, **SWITCH_CASES, **ADDRESS_CASES}
# the rule (1 .. N_RULES) of each first-version damaged tree: only it may report it (selftest)
FIRST_CASE_RULES = {
    'star between signals': 1, 'star between names with a leading underscore': 1, 'long elaborate': 2,
    'file without a README row': 3, 'README row without a file': 3, 'ClockDomain outside its files': 4,
    'Instance outside its files': 5, 'address compared with a literal': 6, 'row outside the rows files': 6,
    'synchroniser outside cdc.py': 7, 'cdc import outside cdc.py': 7,
    **{name: 8 for name in PACKAGE_CASES},
}


def selftest():
    a = 'fpga/scope/a.py'
    cases = {
        'star between signals': damaged(**{a: GOOD_BLOCK.replace('self.x * 3', 'self.x * self.y')}),
        'star between names with a leading underscore': damaged(**{a: GOOD_BLOCK + '_p = 1\n_q = 2\n_r = _p * _q\n'}),
        'long elaborate': damaged(**{a: GOOD_BLOCK + '        pass\n' * 160}),
        'file without a README row': damaged(**{'fpga/scope/b.py': 'x = 1\n'}),
        'README row without a file': damaged(**{'fpga/README.md': GOOD_TREE['fpga/README.md'].replace('| `rows_x.py`', '| `rows_x.py`, `gone.py`')}),
        'ClockDomain outside its files': damaged(**{a: GOOD_BLOCK + 'm.domains += ClockDomain("fast")\n'}),
        'Instance outside its files': damaged(**{a: GOOD_BLOCK + 'x = Instance("EG_PHY_PLL")\n'}),
        'address compared with a literal': damaged(**{a: GOOD_BLOCK + 'm.d.comb += hit.eq(waddr == 0x12)\n'}),
        'row outside the rows files': damaged(**{a: GOOD_BLOCK + 'ROWS = [Row(0x10, "x", "W")]\n'}),
        'synchroniser outside cdc.py': damaged(**{a: GOOD_BLOCK + 'x = FFSynchronizer(a, b, o_domain="sync")\n'}),
        'cdc import outside cdc.py': damaged(**{a: 'from amaranth.lib.cdc import PulseSynchronizer\n' + GOOD_BLOCK}),
    }
    # (what the message must say): a subfolder of fpga/scope is read;
    # its file names no allowed file by its base name
    sub = {'a * b in a subfolder': ('x.py', 'from amaranth import *\nz = a * b\n', 'between signals'),
           'Instance in a subfolder': ('x.py', 'x = Instance("LUT4")\n', 'chip primitive'),
           'Instance in a subfolder file named like an allowed one': ('eg4.py', 'x = Instance("LUT4")\n', 'chip primitive')}
    for name, (base, text, _) in sub.items():
        cases[name] = damaged(**{'fpga/scope/sub/' + base: text, 'fpga/README.md': GOOD_TREE['fpga/README.md'].replace('| `a.py`', '| `%s`, `a.py`' % base)})
    cases.update({name: damaged(**{a: GOOD_BLOCK + text}) for name, (rule, text) in DOMAIN_CASES.items()})
    cases.update({name: damaged(**{a: GOOD_BLOCK + text}) for name, (rule, text) in SWITCH_CASES.items()})
    cases.update({name: damaged(**{a: GOOD_BLOCK + text}) for name, (rule, text) in ADDRESS_CASES.items()})
    cases.update({name: dict(PACKAGE_TREE, **change) for name, change in PACKAGE_CASES.items()})
    clean = {'clean': GOOD_TREE, 'clean, three packages': PACKAGE_TREE}
    n_ok = 0
    with tempfile.TemporaryDirectory() as d:
        for i, (name, files) in enumerate({**clean, **cases}.items()):
            tree = os.path.join(d, str(i))
            for rel, text in files.items():
                os.makedirs(os.path.dirname(os.path.join(tree, rel)), exist_ok=True)
                open(os.path.join(tree, rel), 'w').write(text)
            msgs = failures(tree)
            good_run = (not msgs) if name in clean else any(sub[name][2] in m for m in msgs) if name in sub else bool(msgs)
            rule = NEW_CASES[name][0] if name in NEW_CASES else FIRST_CASE_RULES.get(name)
            if rule:                              # the rule it is made for, and no other
                failed = rule_failures(tree)
                good_run = bool(failed[rule - 1]) and sum(map(bool, failed)) == 1
            print(f'{"ok  " if good_run else "FAIL"} {name}: {msgs[0] if msgs else "no message"}')
            n_ok += good_run
    print(f'STRUCTURE SELFTEST {n_ok}/{len(clean) + len(cases)}')
    return 0 if n_ok == len(clean) + len(cases) else 1


def main(argv):
    if argv[1:] == ['--selftest']:
        return selftest()
    if len(argv) > 2 or (len(argv) == 2 and argv[1].startswith('-')):
        print(__doc__.split('Usage:')[1].split('Last line')[0], file=sys.stderr)
        return 2
    root = os.path.abspath(argv[1]) if len(argv) > 1 else HERE.rpartition('/fpga/')[0]
    msgs = failures(root)
    for m in msgs:
        print(f'FAIL {m}')
    print(f'STRUCTURE FAIL {len(msgs)} ({msgs[0]})' if msgs else f'STRUCTURE PASS {N_RULES}/{N_RULES}')
    return 1 if msgs else 0


if __name__ == '__main__':
    sys.exit(main(sys.argv))
