#!/usr/bin/env python3
"""The machine part of the coding guidelines, host only, no build. Called by code_gate.sh, which holds the usage text. Reads ROOT = the
hds307s dir (env CODE_GATE_ROOT, default: this script's ../..); the tables sizes.tsv and crate_edges.tsv lie next to this script in
ROOT/toolchain/check/. Text checks, not a parser of the language: the counters mask comments, strings and character literals, then match
braces, so they do not depend on the line layout (a later `cargo fmt` moves no function from one count to another except by the line
count itself)."""
import ast
import collections
import fnmatch
import io
import itertools
import os
import re
import shutil
import subprocess
import sys
import tempfile
import tokenize
import tomllib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # python -I: no script directory on the path
from rust_text import STEP_ID, attributes_of, brace_map, mask_rust  # noqa: E402
from rust_text import rust_functions, rust_tokens, test_functions  # noqa: E402
ROOT = os.path.abspath(os.environ.get('CODE_GATE_ROOT') or os.path.join(HERE, '..', '..'))
# The Rust trees: the embedded workspace and the RAM loader (its own workspace beside it)
RUST_TOPS = ['mcu', 'ramloader']
SKIP_DIRS = {'target', 'vendor', '__pycache__', '.git', 'node_modules'}
# S8 of the page: limits of a function, a parameter list, a file; WIDE_MAX = script line columns
FN_MAX, PARAMS_MAX, FILE_MAX, WIDE_MAX = 100, 7, 800, 160
SLACK = {'fnlines': 10, 'params': 0, 'filelines': 50, 'wide': 0, 'allow': 0}
KINDS = ['params', 'fnlines', 'filelines', 'wide', 'allow']
# (kind, path, reason): written into a new sizes.tsv; later runs keep the rows they find
SEED_EXEMPT = [
    ('filelines', 'mcu/ui/src/menu/defs.rs', 'the menu table: one entry per menu item, a new entry goes here'),
    ('allow', 'mcu/testdata/garbage.rs', 'shared test helper: each crate uses its part'),
    ('allow', 'mcu/testdata/drive.rs', 'shared test helper: each crate uses its part'),
    ('allow', 'mcu/usbd/tests/model/mod.rs', 'shared test helper: each test uses its part'),
]
# #[path] that leave their crate outside test code: (file, resolved target). The two testdata rows
# are test code the check cannot see as such: the parent declares the file `#[cfg(test)] mod`
# (app/src/lib.rs `command_tests`, fw console_cmd/mod.rs `host_harness`); other production code that
# pulls in mcu/testdata fails
LISTED_PATHS = {('mcu/app/src/command_tests/scpi_garbage.rs', 'mcu/testdata/garbage.rs'),
                ('mcu/fw/src/console_cmd/host_harness.rs', 'mcu/testdata/arb_staircase.csv')}
# the source directories of the bootloader image and the only files its code may read at build time
# (its dependencies in mcu/boot/Cargo.toml and fat, which settings links; not listed: scope-core,
# fpgamap and regs, which come in through settings and drivers)
BOOT_INPUT_DIRS = ['mcu/boot/src', 'mcu/crc32/src', 'mcu/drivers/src', 'mcu/fat/src', 'mcu/memloops/src',
                   'mcu/settings/src', 'mcu/usbd/src']
BOOT_INPUTS = ['include_str!("reset_stub.S")', '(env!("OUT_DIR"), "/app_region.rs")']
# the classes of the comment-style count of the publish lint, with `docs/NN` read as the rule says:
# docs/NN-<name>.md is a document name, a bare docs/NN is not
STYLE_PATTERNS = {
    'vendor word': r'\bstock\b|V8\.8|disassembl|decompil', 'firmware address': r'\b0x(?:0?80|200)[0-9A-F]{5}\b',
    'docs/NN': r'\bdocs/\d\d\b(?!-[\w-]+\.md)', 'script name': r'\b[\w-]+\.(?:py|sh)\b',
    # the past of the code or of a value, not the past tense: "the edge was seen" passes
    'history word': r"\b(?:formerly|former (?:value|name|limit|rule|code|version|form|layout|format|way|fw|firmware|design|place|size|default)|no longer"
                    r"|used to be|previously|before: \d+|old fw|retired)\b|\bas before\b(?! (?:an?|the|its|each|every|any|this|that)\b)"
                    r"|\(was\b|(?<!as it )\bwas:|\bwas (?:[-+]?\d|(?:slower|faster|renamed|introduced|originally)\b)",
    # not ids: names of standards (CRC-32, UTF-8), words such as AND-OR, an exponent (2^-FRAC-1)
    'work-item id': r'\bV\d{3,5}\b|\b(?<!\^-)(?!(?:CRC|UTF|FNV|SHA|SCPI|SPC|RS|AND|ASCII|HDS|PARTIAL)-)'
                    r'(?:[A-Z][A-Z0-9]+(?:-[A-Z][A-Z0-9]+)+\b|[A-Z]{2,5}-[0-9]+)|[Bb]lock review|\([A-Z]\d{1,2}\)|\(C[0-9]+|\bstep \d+\)|\bRULES\b',
    'commit hash': r'\b(?!0b[01]+\b)(?=[0-9a-f]*[0-9])(?=[0-9a-f]*[a-f])[0-9a-f]{7,40}\b',
    'bare HYPOTHESIS': r'\bHYPOTHESIS\b(?!: [^;]+;)', 'over 100 columns': r'^.{101}'}
STYLE_RE = {n: re.compile(p, re.I if n in ('vendor word', 'firmware address', 'history word') else 0) for n, p in STYLE_PATTERNS.items()}
# the classes no comment or docstring of a Python file may hold either, whatever the base
PAST_CLASSES = ('vendor word', 'history word', 'work-item id', 'commit hash')
# N2 of the page: lines of a module header; the class has no kept lines
HEADER_MAX, HEADER = 8, 'module header over 8 lines'
RS_COMMENT = re.compile(r'(?:^|[\s;{}(),])(//.*)$')
# the one table of the comment-style classes, imported by the publish lint; CODE_WORD: its class for
# names and strings outside comments. Kept lines: toolchain/publish/style_reasons.txt (not exported)
CODE_WORD = 'vendor word in code'
STYLE_CLASSES = [*STYLE_PATTERNS, CODE_WORD]


def style_reasons(text):
    """[(class, path pattern, text the line holds or '')] of the lines 'class | path | text or - | reason'; ValueError on a
    line without a reason."""
    out = []
    for n, line in enumerate(text.splitlines(), 1):
        if line.strip() and not line.startswith('#'):
            f = [x.strip() for x in line.split(' | ')]
            if len(f) != 4 or f[0] not in STYLE_CLASSES or not f[1] or not f[3]:
                raise ValueError(f"style_reasons.txt:{n}: want 'class | path | text or - | reason'")
            out.append((f[0], f[1], '' if f[2] == '-' else f[2]))
    return out


def style_kept(reasons, name, path, line):
    """True if a row of the reasons keeps this line of this class."""
    return any(c == name and fnmatch.fnmatch(path, p) and t in line for c, p, t in reasons)


def not_ignored():
    """ROOT-relative paths git tracks or would add (tool checkouts below ROOT are ignored); None = ROOT is no git tree."""
    r = subprocess.run(['git', '-C', ROOT, 'ls-files', '-z', '-co', '--exclude-standard'], capture_output=True, text=True)
    return set(r.stdout.split('\0')) if r.returncode == 0 else None


OURS = not_ignored()


class GateError(Exception):
    """A check cannot read what it checks (a missing folder): the check fails, it does not pass on nothing."""


class NotRun(Exception):
    """A check whose tool or data is not published: one line, neither passed nor failed."""


def published():
    """True in the published tree: the authors' tree has toolchain/publish/paths.txt, the published one not."""
    return not os.path.exists(os.path.join(ROOT, 'toolchain', 'publish', 'paths.txt'))


def rel_files(tops, exts):
    """ROOT-relative paths below the TOPS with one of EXTS, sorted; build, vendor, data and ignored files left out.
    A TOP that is no folder raises GateError."""
    found = []
    for top in tops:
        if not os.path.isdir(os.path.join(ROOT, top)):
            raise GateError(f'{top}: no such folder below {ROOT}')
        for d, ds, fs in os.walk(os.path.join(ROOT, top)):
            ds[:] = sorted(x for x in ds if x not in SKIP_DIRS)
            found += [os.path.relpath(os.path.join(d, f), ROOT) for f in fs if f.endswith(exts)]
    return sorted(f for f in found if OURS is None or f in OURS)


_TEXT = {}


def text_of(rel):
    if rel not in _TEXT:
        _TEXT[rel] = open(os.path.join(ROOT, rel), encoding='utf-8', errors='replace').read()
    return _TEXT[rel]


# Rust text: masking, braces and functions come from the module imported at the top


def rust_sizes(rel):
    """(functions, file lines without inline test modules); a function is (name, lines, parameters)."""
    text = text_of(rel)
    fns, masked, pair, line = rust_functions(text)
    total = text.count('\n') + (0 if text.endswith('\n') or not text else 1)
    for m in re.finditer(r'#\[cfg\(test\)\]\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*\{', masked):
        close = pair.get(m.end() - 1)
        if close is not None:
            total -= line(close) - line(m.start()) + 1
    return [(n, b - a + 1, p) for n, a, b, p in fns], total


def is_test_file(rel):
    parts = rel.split('/')
    stem = parts[-1][:-3]
    return 'tests' in parts[:-1] or 'testdata' in parts[:-1] or stem.endswith('_tests') or stem.startswith('tests') or stem == 'tests'


# ---- Python text ----
def python_functions(rel):
    """[(name, lines, parameters)]; `elaborate` of the design is held by fpga/verify/structure_check.py, its lines are not listed."""
    try:
        tree = ast.parse(text_of(rel), rel)
    except SyntaxError as e:
        raise GateError(f'{rel}: does not parse ({e.msg}, line {e.lineno}): its functions cannot be counted')
    out = []
    for x in ast.walk(tree):
        if isinstance(x, (ast.FunctionDef, ast.AsyncFunctionDef)):
            a = x.args
            names = [p.arg for p in a.posonlyargs + a.args + a.kwonlyargs]
            n = len([p for p in names if p not in ('self', 'cls')]) + (a.vararg is not None) + (a.kwarg is not None)
            out.append((x.name, 0 if x.name == 'elaborate' else x.end_lineno - x.lineno + 1, n))
    return out


# ---- tables ----
def table_path(name):
    return os.path.join(ROOT, 'toolchain', 'check', name)


def read_rows(name):
    path = table_path(name)
    if not os.path.exists(path):
        return []
    return [l.rstrip('\n').split('\t') for l in open(path, encoding='utf-8') if l.strip() and not l.startswith(('#', 'kind\t'))]


def measure():
    """{(kind, path, item): number} of every item over its limit, and {(path, 'allow'): count}: what --write-sizes lists."""
    got = {}
    for rel in rel_files(RUST_TOPS, ('.rs',)):
        fns, total = rust_sizes(rel)
        for n, lines, params in fns:
            keep(got, 'fnlines', rel, n, lines, FN_MAX)
            keep(got, 'params', rel, n, params, PARAMS_MAX)
        if not is_test_file(rel):
            keep(got, 'filelines', rel, '-', total, FILE_MAX)
        found = len(re.findall(r'#!?\[[^\]]*?\ballow\s*\(', mask_rust(text_of(rel))))
        keep(got, 'allow', rel, '-', found, 0)
    for rel in rel_files(['fpga', 'toolchain', 'mcu'], ('.py',)):
        for n, lines, params in python_functions(rel):
            keep(got, 'fnlines', rel, n, lines, FN_MAX)
            keep(got, 'params', rel, n, params, PARAMS_MAX)
        keep(got, 'filelines', rel, '-', text_of(rel).count('\n'), FILE_MAX)
    for rel in rel_files(['fpga', 'toolchain', 'mcu'], ('.py', '.sh')):
        keep(got, 'wide', rel, '-', sum(1 for l in text_of(rel).split('\n') if len(l) > WIDE_MAX), 0)
    return got


def keep(got, kind, rel, name, number, limit):
    if number > limit:
        key, copy = (kind, rel, name), 1
        while key in got:                    # a second item of one name is its own row, NAME#2
            copy += 1
            key = (kind, rel, f'{name}#{copy}')
        got[key] = number


def exempt_rows():
    rows = [tuple(r[:2] + r[2:3] + r[4:5]) for r in read_rows('sizes.tsv') if r[0] == 'exempt']
    return rows or [('exempt', p, k, why) for k, p, why in SEED_EXEMPT]


def write_sizes():
    got = measure()
    exempt = exempt_rows()
    skip = {(r[2], r[1]) for r in exempt}
    lines = ['# Sizes of the old code over the limits of the page (S8): written by `toolchain/check/code_gate.sh --write-sizes`, never by hand',
             '# (except an `exempt` row: a file that is one table, with its reason). A listed item may grow by the slack of code_gate.py',
             '# (file +50, function +10 lines, parameters +0, lines over 160 columns +0, `allow(` attributes +0) and nothing else; an',
             '# item over the limit that is not listed fails. Columns: kind, path, item, number, reason (exempt rows only).',
             'kind\tpath\titem\tnumber\treason']
    for kind in KINDS:
        lines += [f'{kind}\t{p}\t{n}\t{v}' for (k, p, n), v in sorted(got.items()) if k == kind and (kind, p) not in skip]
    lines += [f'exempt\t{p}\t{k}\t-\t{why}' for _, p, k, why in sorted(exempt, key=lambda r: (r[2], r[1]))]
    open(table_path('sizes.tsv'), 'w', encoding='utf-8').write('\n'.join(lines) + '\n')
    print_counts([r[0] for r in (l.split('\t') for l in lines[5:])])
    return 0


def print_counts(kinds):
    print('sizes.tsv rows: ' + ', '.join(f'{k} {kinds.count(k)}' for k in KINDS + ['exempt']))


# ---- checks ----
def check_sizes():
    rows = read_rows('sizes.tsv')
    listed = {(r[0], r[1], r[2]): int(r[3]) for r in rows if r[0] != 'exempt'}
    exempt = {(r[2], r[1]) for r in rows if r[0] == 'exempt'}
    msgs = []
    got = measure()
    for (kind, rel, name), top in sorted(listed.items()):
        # a row only goes down: its item is gone or back under the general limit (remove the
        # row), or smaller than listed (lower the row); --write-sizes writes the measured values
        if (kind, rel) in exempt:
            continue
        n = got.get((kind, rel, name))
        if n is None:
            msgs.append(f'{rel}: {kind} row {name} ({top}): the item is gone or not over the limit any more, remove the row')
        elif top > n:
            msgs.append(f'{rel}: {kind} row {name} lists {top}, measured {n}: lower the row')
    for (kind, rel, name), n in sorted(got.items()):
        if (kind, rel) in exempt:
            continue
        top = listed.get((kind, rel, name))
        limit = (top + SLACK[kind]) if top is not None else {'fnlines': FN_MAX, 'params': PARAMS_MAX, 'filelines': FILE_MAX}.get(kind, 0)
        if n > limit:
            msgs.append(f'{rel}: {kind} {name} is {n}, the limit is {limit}' + (f' (listed {top} + slack)' if top is not None else ' (not listed)'))
    print_counts([r[0] for r in rows])
    return msgs


def check_edges():
    rel_files(['mcu'], ())      # no mcu/ folder: GateError
    listed = {tuple(r[:3]) for r in read_rows('crate_edges.tsv')}
    return [f'mcu/{a}/Cargo.toml: edge {a} -> {b} ({k}) is not in toolchain/check/crate_edges.tsv' for a, b, k in sorted(crate_edges() - listed)]


def crate_edges():
    """{(from, to, kind)} of every path dependency of a Cargo.toml below mcu/ (vendor and target left out, so mcu/host and
    mcu/testdata/recorded too); `workspace = true` is resolved through [workspace.dependencies]; kind dep | dev | build."""
    edges, mcu = set(), os.path.join(ROOT, 'mcu')
    shared = tomllib.load(open(os.path.join(mcu, 'Cargo.toml'), 'rb')).get('workspace', {}).get('dependencies', {})
    for rel in rel_files(['mcu'], ('Cargo.toml',)):
        if not rel.endswith('/Cargo.toml') or rel == 'mcu/Cargo.toml':
            continue
        here = os.path.dirname(os.path.join(ROOT, rel))
        doc = tomllib.loads(text_of(rel))
        holders = [doc] + list(doc.get('target', {}).values())
        for holder in holders:
            for key, kind in (('dependencies', 'dep'), ('dev-dependencies', 'dev'), ('build-dependencies', 'build')):
                for name, spec in holder.get(key, {}).items():
                    if isinstance(spec, dict) and spec.get('workspace') is True:
                        spec, base = shared.get(name), mcu
                    else:
                        base = here
                    if isinstance(spec, dict) and 'path' in spec:
                        to = os.path.relpath(os.path.normpath(os.path.join(base, spec['path'])), mcu)
                        edges.add((os.path.relpath(here, mcu), to, kind))
    return edges


def write_edges():
    lines = ['# The crate edges of mcu/*/Cargo.toml (path dependencies): the list S1 of the page holds. A new edge changes the README',
             '# table and this file in one commit; written by `toolchain/check/code_gate.sh --write-edges`. Columns: from, to, kind.']
    lines += [f'{a}\t{b}\t{k}' for a, b, k in sorted(crate_edges())]
    open(table_path('crate_edges.tsv'), 'w', encoding='utf-8').write('\n'.join(lines) + '\n')
    print(f'crate_edges.tsv rows: {len(lines) - 2}')
    return 0


def test_regions(rel):
    """Line ranges of the inline `#[cfg(test)] mod` bodies of a Rust file."""
    masked = mask_rust(text_of(rel))
    pair = brace_map(masked)
    return [(m.start(), pair[m.end() - 1]) for m in re.finditer(r'#\[cfg\(test\)\]\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*\{', masked)
            if m.end() - 1 in pair]


# a file named by source: path attribute (also in cfg_attr), include!, include_str!, include_bytes!
PATH_USES = re.compile(r'#\[[^\]]*?\bpath\s*=\s*"([^"]+)"|\binclude(?:_str|_bytes)?!\s*\(\s*(?:"([^"]+)"'
                       r'|concat!\s*\(\s*env!\s*\(\s*"CARGO_MANIFEST_DIR"\s*\)\s*,\s*"([^"]+)")')


def check_paths():
    """A #[path] or include! whose target is outside its crate, outside test code, and not listed."""
    msgs = []
    for rel in rel_files(RUST_TOPS, ('.rs',)):
        if is_test_file(rel):
            continue
        text = text_of(rel)
        regions = test_regions(rel)
        mask = mask_rust(text)
        for m in PATH_USES.finditer(text):
            if mask[m.start():m.start() + 6].strip() == '':
                continue                                # inside a comment
            crate = 'ramloader/' if rel.startswith('ramloader/') else '/'.join(rel.split('/')[:2]) + '/'
            base = crate if m.group(3) else os.path.dirname(rel)    # CARGO_MANIFEST_DIR: the crate
            target = os.path.normpath(os.path.join(base, (m.group(3) or m.group(1) or m.group(2)).lstrip('/')))
            near = attributes_of(text, m)
            in_test = any(a <= m.start() <= b for a, b in regions)
            if target.startswith(crate) or 'cfg(test)' in near or in_test:
                continue
            if (rel, target) not in LISTED_PATHS:
                msgs.append(f'{rel}: {"#[path]" if m.group(1) else "include!"} leaves its crate outside test code: {target}')
    return msgs


def check_inputs():
    """The bootloader image reads project source only: in the crates it links (BOOT_INPUT_DIRS, tests apart) no
    `include_bytes!`, `.incbin`, `.include` or `#[path`, `include_str!` / `include!` only of the listed inputs (BOOT_INPUTS),
    and no build script in a crate but boot (it could bring in bytes this check does not see)."""
    msgs = []
    msgs += [f'build.rs of {d}: a build script could bring in bytes this check does not see' for d in map(os.path.dirname, BOOT_INPUT_DIRS)
             if d != 'mcu/boot' and os.path.exists(os.path.join(ROOT, d, 'build.rs'))]
    for rel in rel_files(BOOT_INPUT_DIRS, ('.rs', '.S')):
        if is_test_file(rel):
            continue                                    # host tests are not in the image
        regions = test_regions(rel) if rel.endswith('.rs') else []
        lines = text_of(rel).split('\n')
        start = 0
        for number, line in enumerate(lines, 1):
            here, start = start, start + len(line) + 1
            code = line.split('//')[0]
            if any(a <= here <= b for a, b in regions):
                continue
            if 'include_bytes!' in code or '.incbin' in code or '.include' in code:
                msgs.append(f'{rel}:{number}: binary input')
            if ('include_str!' in code or 'include!' in code) and not any(ok in code for ok in BOOT_INPUTS):
                msgs.append(f'{rel}:{number}: input not on the list')
            m = re.search(r'#\[path\s*=\s*"([^"]+)"', code)
            if m:
                target = os.path.normpath(os.path.join(os.path.dirname(rel), m.group(1)))
                if (rel, target) not in LISTED_PATHS and 'cfg(test)' not in lines[number - 2]:
                    msgs.append(f'{rel}:{number}: module outside its crate')
    return msgs


def check_allow():
    """`allow(` in an attribute: the exempt test files and the listed counts only (the listed ones are to become `expect`)."""
    rows = read_rows('sizes.tsv')
    exempt = {r[1] for r in rows if r[0] == 'exempt' and r[2] == 'allow'}
    listed = {r[1]: int(r[3]) for r in rows if r[0] == 'allow'}
    msgs = []
    for rel in rel_files(RUST_TOPS, ('.rs',)):
        n = len(re.findall(r'#!?\[[^\]]*?\ballow\s*\(', mask_rust(text_of(rel))))
        if n and rel not in exempt and n > listed.get(rel, 0):
            msgs.append(f'{rel}: {n} `allow(` attribute(s), listed {listed.get(rel, 0)}: use `#[expect(.., reason = "..")]`')
    return msgs + lint_switches()


def check_names():
    """A test function whose name starts with a step id: a test is named after the behaviour it proves (R5, N4). Only `#[test]`
    functions: elsewhere the same letters are a quantity or a type (t0, f2_limit_hz, f64_tol_codes). Not seen: a helper of a
    test, a test whose name a macro gives, an id later in the name, a module name, a step letter that is not in STEP_ID."""
    return [f'{rel}:{line}: test `{name}` starts with a step id: name it after the behaviour it proves'
            for rel in rel_files(RUST_TOPS, ('.rs',)) for name, line in test_functions(text_of(rel)) if STEP_ID.match(name)]


def lint_switches():
    """Lints switched off outside an attribute: `"allow"` in a lints table (only too_many_arguments, held by sizes.tsv), a crate
    without `[lints] workspace = true` (or, as its own workspace, a lints table), `cap-lints` or `-A` in a cargo config."""
    msgs = []
    for rel in rel_files(RUST_TOPS, ('.toml',)):
        doc = tomllib.loads(text_of(rel))
        tables = [doc.get('lints', {}), doc.get('workspace', {}).get('lints', {})]
        for tool in [t for table in tables for t in table.values() if isinstance(t, dict)]:
            msgs += [f'{rel}: lint {name} = allow (an exception is #[expect(.., reason)] at the item)'
                     for name, level in sorted(tool.items())
                     if (level == 'allow' or (isinstance(level, dict) and level.get('level') == 'allow')) and name != 'too_many_arguments']
        if 'package' in doc and rel.endswith('Cargo.toml') and doc.get('lints', {}).get('workspace') is not True \
                and not ('workspace' in doc and doc.get('lints')):
            msgs.append(f'{rel}: no `[lints] workspace = true`: the lint list of mcu/Cargo.toml does not reach this crate')
        if rel.endswith('config.toml') and re.search(r'cap-lints|(?:["\'\s])-A|--allow|-Awarnings', text_of(rel)):
            msgs.append(f'{rel}: cap-lints / -A / --allow in a cargo config switches lints off for the whole build')
    return msgs


def check_coding():
    path = os.path.join(ROOT, 'CODING.md')
    if not os.path.exists(path):
        return ['CODING.md is not in the tree']
    msgs = []
    for tok in sorted(set(re.findall(r'`([^`\s]+)`', open(path, encoding='utf-8').read()))):
        p = tok.split('::')[0].rstrip('.,;:')
        looks_like_path = re.match(r'^(?:mcu|fpga|toolchain|docs|process|work)/|\.(?:rs|py|sh|md|toml|tsv|txt)$', p)
        if '/' in p and not re.search(r'[*<>{}$|]|NN', p) and looks_like_path:
            if not os.path.exists(os.path.join(ROOT, p)):
                msgs.append(f'CODING.md names {p}: no such path')
    return msgs


def style_files():
    """Rust and assembly of RUST_TOPS, Python below fpga/, and the exported tool scripts (toolchain/ entries of paths.txt)."""
    rs = [f for f in rel_files(RUST_TOPS, ('.rs', '.S')) if not f.startswith('mcu/host/target/')]
    paths = os.path.join(ROOT, 'toolchain', 'publish', 'paths.txt')
    lines = [l.split('  #')[0].strip() for l in open(paths, encoding='utf-8')] if os.path.exists(paths) else []
    keep_ = [l for l in lines if l.startswith('toolchain/')]
    drop = [l[1:].strip() for l in lines if l.startswith('!')]
    tools = [f for f in rel_files(['toolchain'], ('.py', '.sh')) if any(f == k or f.startswith(k.rstrip('/') + '/') for k in keep_)
             and not any(fnmatch.fnmatch(f, d.replace('**', '*')) for d in drop)]
    return rs + rel_files(['fpga'], ('.py',)) + tools


def comment_lines(rel):
    """[(text of the comment, whole line)] of one file, one entry per line: Rust and assembly `//`, `/* */` (assembly also
    `@`), Python and shell `#`. Text in a string is no comment."""
    text = text_of(rel)
    lines = text.split('\n')
    out = []
    if rel.endswith(('.rs', '.S')):
        found = {}    # {line number: its comments}: two comments on a line count once
        for start, _, token in (t for t in rust_tokens(text) if t[2].startswith(('//', '/*'))):
            first = text.count('\n', 0, start)
            for k, part in enumerate(token.split('\n')):
                found[first + k] = found.get(first + k, '') + part
        if rel.endswith('.S'):
            found |= {n: l[l.index('@'):] for n, l in enumerate(lines) if re.match(r'[^"@]*@', l)}
        out = [(found[n], lines[n]) for n in sorted(found) if found[n].strip()]
    elif rel.endswith('.py'):
        try:
            for t in tokenize.generate_tokens(io.StringIO(text).readline):
                if t.type == tokenize.COMMENT:
                    out.append((t.string, lines[t.start[0] - 1]))
        except (tokenize.TokenError, IndentationError, SyntaxError):
            out += [(l.strip(), l) for l in lines if l.lstrip().startswith('#')]
    else:
        for l in lines:
            m = re.search(r'(?:^|\s)(#(?!!).*)$', l)
            if m:
                out.append((m.group(1), l))
    return out


def python_docstrings(rel):
    """[(True for the module's, first line, last line)] of the docstrings of a Python file; [] if it does not parse (check_sizes names it)."""
    try:
        tree = ast.parse(text_of(rel), rel)
    except SyntaxError:
        return []
    owners = [x for x in ast.walk(tree) if isinstance(x, (ast.Module, ast.ClassDef, ast.FunctionDef, ast.AsyncFunctionDef))]
    return [(isinstance(x, ast.Module), x.body[0].lineno, x.body[0].end_lineno) for x in owners if ast.get_docstring(x, clean=False) is not None]


def header_length(rel):
    """Lines of the module header: the first run of `//!` lines (Rust), the comment the file starts with (assembly), that
    comment and the docstring of the module (Python; the `#!` line does not count)."""
    lines = text_of(rel).split('\n')
    if rel.endswith('.rs'):
        lines = itertools.dropwhile(lambda l: not l.startswith('//!'), lines)
        return len(list(itertools.takewhile(lambda l: l.startswith('//!'), lines)))
    marks = '#' if rel.endswith('.py') else ('@', '//', '/*', ' *')
    lines = lines[1:] if lines[0].startswith('#!') else lines
    docstring = sum(b - a + 1 for module, a, b in python_docstrings(rel) if module) if rel.endswith('.py') else 0
    return docstring + len(list(itertools.takewhile(lambda l: l.startswith(marks), lines)))


def style_hits(rel):
    """[(class, line)] of one file: the comments against every class, the docstrings of Python against PAST_CLASSES, the header."""
    out = [(name, whole) for comment, whole in comment_lines(rel) for name, pat in STYLE_RE.items()
           if pat.search(whole if name == 'over 100 columns' else comment)]
    if rel.endswith('.py'):
        lines = text_of(rel).split('\n')
        numbers = sorted({n for _, a, b in python_docstrings(rel) for n in range(a, b + 1)})
        out += [(name, lines[n - 1]) for n in numbers for name in PAST_CLASSES if STYLE_RE[name].search(lines[n - 1])]
    if rel.endswith(('.rs', '.S', '.py')) and header_length(rel) > HEADER_MAX:
        out.append((HEADER, f'{header_length(rel)} lines'))
    return out


def style_counts(rel, text=None):
    """{class: lines of it} of one file (or of `text` as that file)."""
    if text is not None:
        _TEXT[rel] = text
    return collections.Counter(name for name, _ in style_hits(rel))


DEFAULT_BASE = 'master'


def branch_point():
    base = os.environ.get('GATE_BASE', DEFAULT_BASE)
    r = subprocess.run(['git', '-C', ROOT, 'merge-base', 'HEAD', base], capture_output=True, text=True)
    p = subprocess.run(['git', '-C', ROOT, 'rev-parse', '--show-prefix'], capture_output=True, text=True)
    return (r.stdout.strip(), p.stdout.strip()) if r.returncode == 0 and r.stdout.strip() else (None, '')


def renamed_paths(rev):
    """{new path: old path} (relative to ROOT) of the files git sees as moved between `rev` and the working tree.
    The working tree is read through a copy of the index (git add -A on the copy), so a moved file that is not
    committed yet counts too and nothing of the real index changes. Similarity from 30 % (a rename that rewords
    most of a small file is 43 %)."""
    r = subprocess.run(['git', '-C', ROOT, 'rev-parse', '--git-path', 'index'], capture_output=True, text=True)
    if r.returncode != 0:
        return {}
    index = os.path.join(ROOT, r.stdout.strip())
    fd, tmp = tempfile.mkstemp(prefix='code_gate_index_')
    os.close(fd)
    try:
        if os.path.exists(index):
            shutil.copyfile(index, tmp)
        env = dict(os.environ, GIT_INDEX_FILE=tmp)
        subprocess.run(['git', '-C', ROOT, 'add', '-A', '--', '.'], capture_output=True, env=env)
        out = subprocess.run(['git', '-C', ROOT, 'diff', '--cached', '-M30%', '--name-status', '-z', '--relative', rev, '--', '.'],
                             capture_output=True, text=True, errors='replace', env=env).stdout
    finally:
        os.unlink(tmp)
    fields, moved, i = out.split('\0'), {}, 0
    while i < len(fields) - 1:
        if fields[i].startswith(('R', 'C')) and i + 2 < len(fields):
            if fields[i].startswith('R'):
                moved[fields[i + 2]] = fields[i + 1]
            i += 3
        else:
            i += 2
    return moved


def on_first_parent_line(head):
    """True if `head` is on the first-parent line of master: the commit a new branch is made
    from is; the tip of a branch merged with --no-ff is not (the second parent of the merge)."""
    r = subprocess.run(['git', '-C', ROOT, 'rev-list', '--first-parent', DEFAULT_BASE], capture_output=True, text=True)
    return r.returncode == 0 and head in r.stdout.split()


def kept_style_lines():
    """The kept lines of the comment-style classes: None in the published tree (it has no toolchain/publish/style_reasons.txt)."""
    path = os.path.join(ROOT, 'toolchain', 'publish', 'style_reasons.txt')
    if not os.path.exists(path):
        return None
    try:
        return style_reasons(open(path, encoding='utf-8').read())
    except ValueError as e:
        raise GateError(str(e))


def absolute(rel, name):
    """True if no line of this class may be in this file, whatever the base: every class in Rust and assembly, PAST_CLASSES and
    the header in Python."""
    return rel.endswith(('.rs', '.S')) or (rel.endswith('.py') and name in (*PAST_CLASSES, HEADER))


def absolute_style_msgs(kept):
    """The lines of the absolute classes that have no row in style_reasons.txt."""
    return [f'{rel}: class "{name}" (a kept line has a row in toolchain/publish/style_reasons.txt): {whole.strip()[:90]}'
            for rel in style_files() for name, whole in style_hits(rel) if absolute(rel, name) and not style_kept(kept, name, rel, whole)]


def check_style():
    """The comment-style classes (the --style option of the publish lint) and the module headers. The classes `absolute` names: no
    line outside style_reasons.txt, whatever the base (the published tree has no such file: there they are compared like the
    others). The others: no file ends with more hits than at the branch point."""
    kept = kept_style_lines()
    return (absolute_style_msgs(kept) if kept is not None else []) + compare_style(kept is not None)


def compare_style(absolute_judged):
    """The per-file comparison with the branch point; the classes `absolute` names only if they are not judged already."""
    rev, prefix = branch_point()
    if rev is None:
        if published():
            raise NotRun('no git branch point (GATE_BASE, default master): nothing to compare with')
        print('INFO style: no git branch point (GATE_BASE, default master): not compared')
        return []
    head = subprocess.run(['git', '-C', ROOT, 'rev-parse', 'HEAD'], capture_output=True, text=True).stdout.strip()
    dirty = subprocess.run(['git', '-C', ROOT, 'status', '--porcelain', '--', '.'], capture_output=True, text=True).stdout.strip()
    branch = subprocess.run(['git', '-C', ROOT, 'symbolic-ref', '--short', '-q', 'HEAD'], capture_output=True, text=True).stdout.strip()
    # a branch with no commit of its own yet (the gate runs before the first commit) is judged on
    # its uncommitted changes against HEAD; master with commits is told from it by the branch name,
    # a branch that is merged already (its tip is not on master's first-parent line) by its place
    own_work = dirty and 'GATE_BASE' not in os.environ and branch and branch != DEFAULT_BASE and on_first_parent_line(head)
    if rev == head and not own_work and published() and not dirty:
        raise NotRun('the base is HEAD and nothing is uncommitted: nothing to compare (set GATE_BASE to the commit before a change)')
    if rev == head and not own_work:
        # with a dirty tree the commits of the branch go uncompared too (only the uncommitted
        # files differ from the base), so a dirty tree is no way around the hint
        why = ': the commits are not compared, only the uncommitted files' if dirty \
            else ' and nothing is uncommitted: each file would be compared with itself'
        return [f'the base {rev[:10]} is HEAD{why} (set GATE_BASE to the commit before the change)']
    msgs, saved, moved = [], dict(_TEXT), renamed_paths(rev)
    for rel in style_files():
        now = {name: n for name, n in style_counts(rel).items() if not (absolute_judged and absolute(rel, name))}
        if not now:
            continue
        # a moved file is compared with its old path; a file that is really new has no base (0 hits)
        old = subprocess.run(['git', '-C', ROOT, 'show', f'{rev}:{prefix}{moved.get(rel, rel)}'], capture_output=True, text=True, errors='replace')
        before = style_counts(rel, old.stdout) if old.returncode == 0 else {}
        _TEXT.clear()
        _TEXT.update(saved)
        msgs += [f'{rel}: {n} line(s) of class "{name}", {before.get(name, 0)} at the branch point'
                 for name, n in sorted(now.items()) if n > before.get(name, 0)]
    return msgs


def check_structure():
    r = subprocess.run([sys.executable, '-I', os.path.join(HERE, '..', '..', 'fpga', 'verify', 'structure_check.py'), ROOT], capture_output=True, text=True)
    return [l for l in r.stdout.splitlines() if l.startswith('FAIL')] or ([] if r.returncode == 0 else [r.stdout + r.stderr])


# the checks of the architecture gate that need no release ELF (2 to 5)
ARCH_CHECKS = 4


def check_arch():
    r = subprocess.run(['bash', os.path.join(ROOT, 'toolchain', 'check', 'mcu_arch.sh'), '--no-elf'], capture_output=True, text=True)
    if r.returncode != 0:
        return [l for l in r.stdout.splitlines() if 'FAIL' in l or l.startswith('    ')][:8] or [r.stdout + r.stderr]
    passed, skipped = r.stdout.count(': PASS'), 'CHECK 6 placement on the release ELF: SKIP' in r.stdout
    return [] if passed == ARCH_CHECKS and skipped else [f'mcu_arch.sh: want {ARCH_CHECKS} checks as PASS and check 6 as SKIP:\n{r.stdout}']


def manual_missing():
    """Why the manual check cannot run in the published tree (manual_cover.py and the manual are the authors'), else None."""
    manual = os.environ.get('MANUAL_COVER_MANUAL') or os.path.join(ROOT, '..', 'work', 'manual', 'v3-additions.md')
    have = os.path.exists(os.path.join(HERE, 'manual_cover.py')) and os.path.exists(manual)
    return None if have or not published() else 'manual_cover.py and the manual of the authors are not published'


def check_manual():
    """toolchain/check/manual_cover.py: every label of the UI sources is a word of the manual addendum (env MANUAL_COVER_MANUAL
    names another manual file; the self-test copy has none of its own). Not run in the published tree (it has neither)."""
    why = manual_missing()
    if why:
        raise NotRun(why)
    r = subprocess.run([sys.executable, '-I', os.path.join(HERE, 'manual_cover.py'), ROOT], capture_output=True, text=True)
    lines = [l for l in r.stdout.splitlines() if l.startswith(('MISSING', 'STALE-INTERNAL', 'HEADING-ID', 'PENDING-MISMATCH'))]
    return lines or ([] if r.returncode == 0 else [r.stdout + r.stderr])


CHECKS = {'sizes': check_sizes, 'edges': check_edges, 'paths': check_paths, 'inputs': check_inputs, 'allow': check_allow, 'names': check_names,
          'coding': check_coding, 'style': check_style, 'structure': check_structure, 'arch': check_arch, 'manual': check_manual}


def check_fmt():
    """`cargo fmt --check` on the workspace, on mcu/host and on ramloader (vendor/rustfmt.toml leaves the vendored crates out)."""
    home = os.path.expanduser('~/.cargo/bin/cargo')
    cargo = home if os.path.exists(home) else 'cargo'
    msgs = []
    for manifest in ('mcu/Cargo.toml', 'mcu/host/Cargo.toml', 'ramloader/Cargo.toml'):
        r = subprocess.run([cargo, 'fmt', '--manifest-path', os.path.join(ROOT, manifest), '--check', '--', '-l'],
                           capture_output=True, text=True, cwd=os.path.join(ROOT, manifest.split('/')[0]))
        if r.returncode:
            msgs += [f'not formatted: {os.path.relpath(l, ROOT)}' for l in r.stdout.splitlines() if l.startswith('/')] or [r.stdout + r.stderr]
    return msgs


def cargo_bin():
    home = os.path.expanduser('~/.cargo/bin/cargo')
    return home if os.path.exists(home) else 'cargo'


def cargo_findings(cwd, args, env=None, command='clippy'):
    """`cargo COMMAND ARGS` in `cwd`: every `warning` / `error` line once, with a position (`file:line:col:`) or without (a
    manifest or a build message); a failed run without such a line gives its output."""
    r = subprocess.run([cargo_bin(), command, *args, '--message-format', 'short', '--color', 'never'], capture_output=True, text=True, cwd=cwd,
                       env=dict(os.environ, **(env or {})))
    found = sorted(set(l for l in r.stdout.splitlines() + r.stderr.splitlines()
                       if re.match(r'(?:\S+:\d+:\d+: )?(warning|error)\b', l) and not re.search(r'generated \d+ warnings?\b', l)))
    if r.returncode and not found:
        found = [f'cargo {command} failed: ' + ' '.join(args) + '\n' + (r.stdout + r.stderr)[-600:]]
    return found


def host_triple():
    rustc = os.path.expanduser('~/.cargo/bin/rustc')
    out = subprocess.run([rustc if os.path.exists(rustc) else 'rustc', '-vV'], capture_output=True, text=True,
                         cwd=os.path.join(ROOT, 'mcu')).stdout
    return next(l.split()[1] for l in out.splitlines() if l.startswith('host:'))


def clippy_runs():
    """[(name, cwd, cargo args)] of check_clippy."""
    mcu, loader = os.path.join(ROOT, 'mcu'), os.path.join(ROOT, 'ramloader')
    host = ['--target', host_triple()]
    return [('host', mcu, ['--workspace', '--exclude', 'hds307s-fw', '--all-targets'] + host),
            ('fw tests', mcu, ['-p', 'hds307s-fw', '--tests'] + host),
            ('thumb', mcu, ['--workspace', '--exclude', 'fpga-model']),
            ('mcu/host', os.path.join(mcu, 'host'), ['--all-targets']),
            ('ramloader host', loader, ['--workspace', '--all-targets'] + host),
            ('ramloader thumb', loader, [])]


def check_clippy():
    """Any clippy warning fails: the host target of the workspace (tests included), the test code of fw (its host
    harness; the thumb build has none), the thumb target of fw and boot, and
    mcu/host and ramloader (own workspaces, host and thumb). The lint list is `[workspace.lints]` of mcu/Cargo.toml (copied into each)."""
    msgs = []
    for name, cwd, args in clippy_runs():
        msgs += [f'{name}: {m}' for m in cargo_findings(cwd, args)]
    return msgs


def check_rescue_set():
    """The rescue command set only (no `debug-cmds`), which no other build has: the fw compiles without a warning and the host
    tests of console pass."""
    mcu, rescue = os.path.join(ROOT, 'mcu'), ['--no-default-features']
    return (cargo_findings(mcu, ['-p', 'hds307s-fw', *rescue], command='check')
            + cargo_findings(mcu, ['-p', 'console', *rescue, '--target', host_triple()], command='test'))


def check_regdoc():
    """The generated tables of docs/46-register-map.md are the ones regmap_v3.py writes."""
    r = subprocess.run([sys.executable, '-I', '-B', 'fpga/hds307s/regmap_v3.py'], capture_output=True, text=True, cwd=ROOT)
    current = r.returncode == 0 and 'DOCS docs/46 tables current' in r.stdout
    return [] if current else [f'regmap_v3.py, exit {r.returncode} (--write-docs rewrites the tables): {(r.stdout + r.stderr)[-600:]}']


FULL_CHECKS = {'regdoc': check_regdoc, 'fmt': check_fmt, 'clippy': check_clippy, 'rescue-set': check_rescue_set}


def run(names):
    bad = 0
    for name in names:
        try:
            msgs = (CHECKS | FULL_CHECKS)[name]()
        except GateError as e:
            msgs = [str(e)]
        except NotRun as e:
            print(f'CHECK {name}: NOT RUN ({e})')
            continue
        print(f'CHECK {name}: ' + ('PASS' if not msgs else f'FAIL ({len(msgs)})'))
        for m in msgs[:10]:
            print('    ' + m)
        bad += bool(msgs)
    print('CODE-GATE ' + ('PASS' if not bad else f'FAIL {bad} of {len(names)} checks'))
    return 1 if bad else 0


def usage():
    lines = open(os.path.join(HERE, 'code_gate.sh'), encoding='utf-8').read().split('\n')[1:]
    return '\n'.join(l[2:] for l in lines if l.startswith('# ') or l == '#')


def main(argv):
    args = argv[1:]
    if args in (['-h'], ['--help']):
        print(usage())
        return 0
    if args == ['--full']:
        return run(list(CHECKS | FULL_CHECKS))
    if args == ['--write-sizes']:
        return write_sizes()
    if args == ['--write-edges']:
        return write_edges()
    if args == ['--selftest']:
        import code_gate_selftest
        return code_gate_selftest.selftest(sys.modules[__name__])
    if len(args) == 2 and args[0] == '--only' and args[1] in CHECKS | FULL_CHECKS:
        return run([args[1]])
    if args:
        print(f'code_gate.sh: unknown argument {" ".join(args)}\n{usage()}', file=sys.stderr)
        return 2
    return run(list(CHECKS))


if __name__ == '__main__':
    sys.exit(main(sys.argv))
