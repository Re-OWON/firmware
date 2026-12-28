"""Self-test of code_gate: a copy of the sources in a fresh directory, damaged once per check; each damaged run must exit 1
(an unknown argument 2), the clean copy passes every check but style. The style cases run on a small tree of their own, so
a hit in the sources decides none of them. All trees and the nm lists are made below one temporary directory that the run
removes at its end."""
import os
import re
import shutil
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
SMALL_RS = 'mcu/dmm/src/lib.rs'
KEPT_LINES = 'toolchain/publish/style_reasons.txt'
REGISTER_DOC = 'docs/46-register-map.md'
# exit code the harness gives a gate run whose stderr has a Python traceback (it also exits 1)
CRASHED = 70


def git_common():
    """The shared .git folder of the checkout this script is in (the main checkout's, from a worktree), absolute."""
    common = subprocess.run(['git', '-C', HERE, 'rev-parse', '--git-common-dir'], capture_output=True, text=True).stdout.strip()
    return os.path.abspath(os.path.join(HERE, common))


def manual_path():
    """The manual the copy is judged against (it has none of its own): work/manual of this tree, else (a worktree: work/ is
    gitignored) of the main checkout beside the shared .git folder, else the first path (the gate then says it is missing)."""
    mine = os.path.join(HERE, '..', '..', '..', 'work', 'manual', 'v3-additions.md')
    shared = os.path.join(git_common(), '..', 'work', 'manual', 'v3-additions.md')
    return next((p for p in (mine, shared) if os.path.exists(p)), mine)


MANUAL = manual_path()
# the cases left out in the published tree (they need a file of the authors' tree), one line each
NOT_RUN = []
CODING_FIXTURE = 'Fixture of the page: `mcu/dmm/src/lib.rs`, `toolchain/check/code_gate.sh`.\n'
# (check, text appended to a file, file or None = SMALL_RS): each breaks that check and no other one
PROBES = [
    ('sizes', 'fn gate_probe_long() {\n' + '    let _ = 0;\n' * 105 + '}\n', None),
    ('sizes', 'fn gate_probe_args(a: u8, b: u8, c: u8, d: u8, e: u8, f: u8, g: u8, h: u8) {}\n', None),
    ('sizes', 'const GATE_PROBE: u8 = 0;\n' * 850, None),
    ('sizes', '\n# ' + 'x' * 170 + '\n', 'toolchain/check/code_gate.sh'),
    ('edges', "\n[target.'cfg(unix)'.dependencies]\nfw = { path = \"../fw\" }\n", 'mcu/dmm/Cargo.toml'),
    ('paths', '#[path = "../../drivers/src/clock.rs"]\nmod gate_probe;\n', None),
    ('inputs', 'static GATE_PROBE: &[u8] = include_bytes!("gate_probe.bin");\n', 'mcu/boot/src/lib.rs'),
    ('allow', '#[allow(dead_code)]\nfn gate_probe() {}\n', None),
    ('coding', '`mcu/nothing/src/gate_probe.rs`\n', 'CODING.md'),
    ('structure', 'def gate_probe(a, b):\n    return a * b\n', 'AMARANTH'),
    ('arch', 'use cortex_m::interrupt;\n', None),
    # a label that is not in the manual
    ('manual', 'const GATE_PROBE: &str = "Zzyzx gate label";\n', 'mcu/ui/src/softkeys.rs'),
    ('manual', 'const GATE_PROBE: &str = "Zzyzx gate/label";\n', 'mcu/ui/src/softkeys.rs'),
]


# a file of each place the style check reads, for a text of the cases below
IN_RS, IN_TESTS, IN_HOST = 'mcu/dmm/src/gate_case.rs', 'mcu/dmm/tests/gate_case.rs', 'mcu/host/src/gate_case.rs'
IN_LOADER, IN_ASM, IN_PY = 'ramloader/src/gate_case.rs', 'mcu/boot/src/gate_case.S', 'fpga/hds307s/gate_case.py'
# (class that refuses the text, None = it passes; file; the text of the whole file)
STYLE_CASES = [
    ('history word', IN_RS, '// this was slower\n'),
    *[('history word', IN_RS, f'// {text}\n') for text in (
        'the same as before', 'as before, 4 steps', 'the limit was 8191', 'at 3 V (was 5 V)', 'dBA. (Was: dBV)', 'Was: dBV', 'it was faster',
        'it was renamed', 'the row was introduced for it', 'it was originally a byte', 'formerly a byte', 'the former limit',
        'it used to be a byte', 'previously a byte', 'before: 12', 'the table is retired')],
    (None, IN_RS, '// the pass in which the bit was read; an edge was seen; it was not 1\n// the file as it was: its bytes\n'),
    (None, IN_RS, '// the levels as before the selection\n// ended as before a power-off\n'),
    (None, IN_PY, '# the element former stalls. The former makes the elements\n'),
    ('history word', IN_RS, '// the old fw reads it\n'),
    ('history word', IN_RS, 'fn a() {} // no longer used\n'),
    (None, IN_RS, '// it wastes no clock; the bold fwd key\nlet was = "this was the old fw, as before";\n'),
    ('work-item id', IN_RS, '// TRIG-12 asks for it\n'),
    ('work-item id', IN_RS, '// one entry (C123: two)\n'),
    ('work-item id', IN_RS, '// FRAC-1 is open\n'),
    (None, IN_RS, '// CRC-32 and CRC-16 of a UTF-8 text, FNV-1a, SCPI-99, RS-232; an AND-OR of SGM41511 and W25Q64\n'),
    (None, IN_RS, '// within 2^(k - 1) + 2^-FRAC-1 of the exact value\n'),
    (None, IN_RS, 'let s = "TRIG-12 (C123)";\n'),
    ('commit hash', IN_RS, '// recorded on 6c5ae591a\n'),
    (None, IN_RS, '// 1234567 clocks, key 0x6c5ae591, mask 0b1010101, defaced\nlet s = "6c5ae591a";\n'),
    ('vendor word', IN_RS, '// like stock\n'),
    ('vendor word', IN_RS, '/* one\n   stock disassembly */\n'),
    (None, IN_RS, '// the stocks of two\nlet stock = "stock";\n'),
    ('over 100 columns', IN_RS, '// ' + 'x' * 98 + '\n'),
    (None, IN_RS, '// ' + 'x' * 97 + '\n'),
    ('history word', IN_TESTS, '// this was slower\n'),
    ('history word', IN_HOST, '// this was slower\n'),
    ('history word', IN_LOADER, '// this was slower\n'),
    ('history word', IN_ASM, '    nop  @ this was slower\n'),
    ('commit hash', IN_ASM, '// recorded on 6c5ae591a\n'),
    (None, IN_ASM, '    .ascii "this was @ stock"  @ the banner\n'),
    ('history word', IN_PY, '# this was slower\n'),
    ('work-item id', IN_PY, 'def f():\n    """TRIG-12 asks for it"""\n'),
    ('commit hash', IN_PY, 'class A:\n    """One line.\n\n    Recorded on 6c5ae591a."""\n'),
    ('vendor word', IN_PY, '"""Like stock."""\n'),
    (None, IN_PY, 'def f():\n    """The CRC-32 of a UTF-8 text."""\n    return "this was stock, TRIG-12, 6c5ae591a"\n'),
    ('module header over 8 lines', IN_RS, '//! a\n' * 9),
    (None, IN_RS, '//! a\n' * 8 + '\n// b\n'),
    ('module header over 8 lines', IN_ASM, '@ a\n' * 9),
    (None, IN_ASM, '@ a\n' * 8 + '    nop\n'),
    ('module header over 8 lines', IN_PY, '#!/usr/bin/env python3\n' + '# a\n' * 3 + '"""b\n' + 'b\n' * 4 + 'b"""\n'),
    (None, IN_PY, '#!/usr/bin/env python3\n' + '# a\n' * 3 + '"""b\n' + 'b\n' * 3 + 'b"""\n'),
]


def not_run(name, why):
    """A case that cannot run in the published tree: its line says so; it is neither ok nor FAIL."""
    NOT_RUN.append(name)
    print(f'NOT RUN {name}: {why}')


def published():
    """The same mark as code_gate.published: the authors' tree has toolchain/publish/paths.txt."""
    return not os.path.exists(os.path.join(HERE, '..', 'publish', 'paths.txt'))


def copy_tree(dest, cg):
    files = cg.rel_files(cg.RUST_TOPS, ('.rs', '.toml', '.x', '.S', '.py')) + cg.rel_files(['fpga'], ('.py', '.sh'))
    files += cg.rel_files(['toolchain'], ('.py', '.sh', '.tsv', '.txt'))
    files += ['fpga/README.md', REGISTER_DOC]   # read by the structure check and by regdoc
    for rel in files:
        os.makedirs(os.path.dirname(os.path.join(dest, rel)), exist_ok=True)
        shutil.copy2(os.path.join(cg.ROOT, rel), os.path.join(dest, rel))
    open(os.path.join(dest, 'CODING.md'), 'w').write(CODING_FIXTURE)
    git = ['git', '-C', dest, '-c', 'user.name=gate', '-c', 'user.email=gate@example.invalid']
    subprocess.run(git + ['init', '-q'], check=True)
    subprocess.run(git + ['add', '-A'], check=True)
    subprocess.run(git + ['commit', '-q', '-m', 'copy'], check=True)
    # the second commit is the change under test: GATE_BASE = HEAD~1
    subprocess.run(git + ['commit', '-q', '--allow-empty', '-m', 'change'], check=True)


def style_tree(top):
    """A git tree with one small source per folder that check_style reads, none with a hit; in the authors' tree with the export
    list and the kept lines too. Two commits, as copy_tree."""
    tree = tempfile.mkdtemp(prefix='code_gate_style_', dir=top)
    files = {SMALL_RS: 'fn gate_small() {}\n', 'ramloader/src/main.rs': 'fn main() {}\n', 'fpga/hds307s/gate_block.py': 'A = 1\n',
             'toolchain/gate_tool.py': 'A = 1\n', 'toolchain/gate_private.py': 'A = 1\n'}
    if not published():
        files |= {'toolchain/publish/paths.txt': 'toolchain/gate_tool.py  # exported\n', KEPT_LINES: '# class | path | text | reason\n'}
    for rel, text in files.items():
        os.makedirs(os.path.dirname(os.path.join(tree, rel)), exist_ok=True)
        open(os.path.join(tree, rel), 'w').write(text)
    subprocess.run(['git', '-C', tree, 'init', '-q'], check=True)
    git_commit(tree, 'copy')
    git_commit(tree, 'change')
    return tree


def git_commit(tree, message):
    git = ['git', '-C', tree, '-c', 'user.name=gate', '-c', 'user.email=gate@example.invalid']
    subprocess.run(git + ['add', '-A'], check=True)
    subprocess.run(git + ['commit', '-q', '--allow-empty', '-m', message], check=True)


def wrong_tree(tree, check, edits, base='HEAD~1', moves=(), committed=False):
    """Run one check on the tree with `edits` {rel: new text} (a new file is renamed to *.off
    afterwards) and `moves` [(from, to)] applied; `committed` puts the damage into a commit first.
    The tree is put back; returns the exit code."""
    before = {rel: (open(os.path.join(tree, rel)).read() if os.path.exists(os.path.join(tree, rel)) else None) for rel in edits}
    for a, b in moves:
        os.rename(os.path.join(tree, a), os.path.join(tree, b))
    for rel, text in edits.items():
        os.makedirs(os.path.dirname(os.path.join(tree, rel)), exist_ok=True)
        open(os.path.join(tree, rel), 'w').write(text)
    if committed:
        git_commit(tree, 'wrong tree')
    rc = run(tree, '--only', check, base=base).returncode
    for rel, text in before.items():
        if text is None:
            os.rename(os.path.join(tree, rel), os.path.join(tree, rel + '.off'))
        else:
            open(os.path.join(tree, rel), 'w').write(text)
    for a, b in moves:
        os.rename(os.path.join(tree, b), os.path.join(tree, a))
    if committed:
        git_commit(tree, 'back')
    return rc


def clippy_sample(dest, expr):
    """A one-function crate (no dependencies, the toolchain file of mcu/) whose function is `expr` on a slice."""
    shutil.copy2(os.path.join(os.path.dirname(HERE), '..', 'mcu', 'rust-toolchain.toml'), dest)
    os.makedirs(os.path.join(dest, 'src'))
    open(os.path.join(dest, 'Cargo.toml'), 'w').write('[package]\nname = "gate_sample"\nversion = "0.0.0"\nedition = "2021"\n')
    open(os.path.join(dest, 'src', 'lib.rs'), 'w').write(f'pub fn gate_sample(v: &[u8]) -> bool {{\n    {expr}\n}}\n')
    return dest


def run(tree, *args, base='HEAD~1'):
    """code_gate.py on `tree` with GATE_BASE = base (None: not set)."""
    env = dict(os.environ, CODE_GATE_ROOT=tree, MANUAL_COVER_MANUAL=MANUAL)
    env.pop('GATE_BASE', None)
    if base is not None:
        env['GATE_BASE'] = base
    got = subprocess.run(['python3', '-I', os.path.join(HERE, 'code_gate.py'), *args], capture_output=True, text=True, env=env)
    if 'Traceback (most recent call last)' in got.stderr:
        got.returncode = CRASHED                         # a check that raises is no named FAIL
    return got


def merged_branch(repo, name, rel, text):
    """On branch `name` (made from master at HEAD) commit `text` appended to `rel`, merge it into
    master with --no-ff (the way main merges), check `name` out again: its tip is merged but not
    on the first-parent line of master."""
    git = ['git', '-C', repo, '-c', 'user.name=gate', '-c', 'user.email=gate@example.invalid']
    subprocess.run(git + ['checkout', '-q', '-b', name], check=True)
    subprocess.run(git + ['branch', '-f', 'master', 'HEAD'], check=True)
    with open(os.path.join(repo, rel), 'a') as f:
        f.write(text)
    subprocess.run(git + ['add', '--', rel], check=True)
    subprocess.run(git + ['commit', '-q', '-m', 'merged change'], check=True)
    subprocess.run(git + ['checkout', '-q', 'master'], check=True)
    subprocess.run(git + ['merge', '-q', '--no-ff', '-m', 'merge', name], check=True)
    subprocess.run(git + ['checkout', '-q', name], check=True)


def wrong_trees(tree):
    """The wrong trees of every check but style: exit 1."""
    top = os.path.dirname(tree)
    results = input_trees(tree) + lint_trees(tree) + edge_trees(tree) + structure_trees(tree) + missing_trees(tree) + pattern_trees(tree)
    results += name_trees(tree) + testdata_trees(tree) + sizes_row_trees(tree) + regdoc_trees(tree) + arch_line_trees(tree)
    return results + mcu_gate_trees(tree, top) + hot_list_trees(top)


def style_trees(tree):
    """The cases of check_style on `tree` = style_tree()."""
    small = open(os.path.join(tree, SMALL_RS)).read()
    fault = small + '// ' + 'x' * 120 + '\n'
    results = [('style: the small tree as it is passes', run(tree, '--only', 'style').returncode == 0),
               ('style: fault committed, base = commit before', wrong_tree(tree, 'style', {SMALL_RS: fault}, committed=True) == 1)]
    if published():
        # nothing to compare (base = HEAD, nothing uncommitted) is NOT RUN there, not a FAIL
        got = run(tree, '--only', 'style', base='HEAD')
        results.append(('style: base is HEAD, nothing changed: NOT RUN, exit 0', got.returncode == 0 and 'CHECK style: NOT RUN' in got.stdout))
        not_run('style: fault committed, base = HEAD', 'the published tree reads a clean base = HEAD as nothing to compare')
    else:
        results.append(('style: fault committed, base = HEAD', wrong_tree(tree, 'style', {SMALL_RS: fault}, base='HEAD', committed=True) == 1))
        results.append(('style: base is HEAD, nothing changed', wrong_tree(tree, 'style', {}, base='HEAD') == 1))
    results += [(f'style: folder {top}/ is missing', wrong_tree(tree, 'style', {}, moves=[(top, top + '_off')]) == 1) for top in ('mcu', 'fpga')]
    results += [style_case(tree, *case) for case in STYLE_CASES]
    return results + moved_trees(tree) + absolute_style_trees(tree) + dirty_style_trees(tree) + branch_style_trees(tree)


def style_case(tree, name, rel, text):
    """One row of STYLE_CASES as a new file: refused with that class and no other one, or passed."""
    path = os.path.join(tree, rel)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    open(path, 'w').write(text)
    got = run(tree, '--only', 'style')
    os.rename(path, path + '.off')
    good = got.returncode == (1 if name else 0) and set(re.findall(r'class "([^"]+)"', got.stdout)) == ({name} if name else set())
    return (f'style: {rel}: {name or "passes"}: {text[:60]!r}', good)


def regdoc_trees(tree):
    """regdoc: the register tables as they are pass; a changed row, and a generator that fails, do not."""
    doc, generator = open(os.path.join(tree, REGISTER_DOC)).read(), 'fpga/hds307s/regmap_v3.py'
    row = next(l for l in doc.split('\n') if re.match(r'\| `?0x', l))
    damaged = {REGISTER_DOC: doc.replace(row, row[:-1] + 'gate probe |', 1)}
    broken = {generator: 'raise SystemExit(1)\n' + open(os.path.join(tree, generator)).read()}
    silent = {generator: 'raise SystemExit(0)\n' + open(os.path.join(tree, generator)).read()}
    return [('regdoc: the tables as they are', wrong_tree(tree, 'regdoc', {}) == 0),
            ('regdoc: a table row changed by hand', wrong_tree(tree, 'regdoc', damaged) == 1),
            ('regdoc: the generator fails', wrong_tree(tree, 'regdoc', broken) == 1),
            ('regdoc: the generator compares nothing', wrong_tree(tree, 'regdoc', silent) == 1)]


def arch_line_trees(tree):
    """arch: mcu_arch.sh with a check left out, and with check 6 left out without its SKIP line, is no pass."""
    rel = 'toolchain/check/mcu_arch.sh'
    text = open(os.path.join(tree, rel)).read()
    fewer, silent = re.sub(r'(?m)^report 5 .*$', ':', text), text.replace('release ELF: SKIP (--no-elf', 'release ELF (--no-elf')
    return [('arch: mcu_arch.sh runs one check less', fewer != text and wrong_tree(tree, 'arch', {rel: fewer}) == 1),
            ('arch: mcu_arch.sh does not say that check 6 is left out', silent != text and wrong_tree(tree, 'arch', {rel: silent}) == 1)]


def name_trees(tree):
    """names: a test function that starts with a step id is refused, each letter of it, also below another attribute and a comment;
    the same letters in a helper, a constructor or product code, and a number inside a test name, are not."""
    small = open(os.path.join(tree, SMALL_RS)).read()
    between = '#[test]\n// a note\n#[should_panic(expected = "]")]\n#[cfg(all(test, unix))]\n'
    wrong = ['#[test]\nfn d11_gate_probe() {}\n', '#[test]\nfn f2_gate_probe() {}\n', '#[test] fn m3_gate_probe() {}\n',
             '#[test]\nfn uib4_gate_probe() {}\n', '#[test]\nfn s7_gate_probe() {}\n', between + 'fn t5_gate_probe() {}\n']
    clean = ('fn t0() -> f64 { 0.0 }\npub fn f2_gate_probe() {}\nfn f64_gate_probe() {}\n#[cfg(test)]\nfn d1_gate_probe() {}\n'
             '// #[test]\nfn m1_gate_probe() {}\n#[test]\nfn scale_of_ch1_s1_is_kept() { fn t1() {} t1(); }\n')
    return [('names: a test named by a step id', all(wrong_tree(tree, 'names', {SMALL_RS: small + w}) == 1 for w in wrong)),
            ('names: the same letters outside the start of a test name', wrong_tree(tree, 'names', {SMALL_RS: small + clean}) == 0)]


def testdata_trees(tree):
    """Production code of a crate pulls a file of mcu/testdata in; test code may."""
    prod = ('mcu/boot/src/chip.rs', '#[path = "../../testdata/drive.rs"]\nmod gate_drive;\n')
    test = ('mcu/boot/src/chip.rs', '#[cfg(test)]\n#[path = "../../testdata/drive.rs"]\nmod gate_drive;\n')
    ui = ('mcu/ui/src/lib.rs', 'static GATE_PROBE: &[u8] = include_bytes!("../../testdata/drive.rs");\n')
    out = []
    for label, (rel, add) in (('#[path] in the bootloader', prod), ('include_bytes! in ui', ui)):
        text = open(os.path.join(tree, rel)).read() + '\n' + add
        for check in ('paths', 'inputs'):
            if check == 'inputs' and rel.startswith('mcu/ui'):
                continue                                # ui is not linked into the bootloader image
            out.append((f'{check}: production code, {label}, target in mcu/testdata', wrong_tree(tree, check, {rel: text}) == 1))
    rel, add = test
    text = open(os.path.join(tree, rel)).read() + '\n' + add
    out += [(f'{check}: #[cfg(test)] #[path] to mcu/testdata is allowed', wrong_tree(tree, check, {rel: text}) == 0) for check in ('paths', 'inputs')]
    return out


def dirty_style_trees(tree):
    """Base = HEAD, a fault committed, one untracked file: not a pass without the hint."""
    small = open(os.path.join(tree, SMALL_RS)).read()
    git_commit(tree, 'fault before the dirty file')
    open(os.path.join(tree, SMALL_RS), 'w').write(small + '// ' + 'x' * 120 + '\n')
    git_commit(tree, 'fault')
    dirty = os.path.join(tree, 'mcu/dmm/src/gate_dirty.rs')
    open(dirty, 'w').write('fn gate_dirty() {}\n')
    got = run(tree, '--only', 'style', base='HEAD')
    os.rename(dirty, dirty + '.off')
    open(os.path.join(tree, SMALL_RS), 'w').write(small)
    git_commit(tree, 'back')
    return [('style: base is HEAD, fault committed, tree dirty', got.returncode == 1)]


def sizes_row_trees(tree):
    """A sizes.tsv row above the measured value, or of an item that is gone, fails."""
    rel = 'toolchain/check/sizes.tsv'
    text = open(os.path.join(tree, rel)).read()
    rows = text.split('\n')
    i = next(n for n, r in enumerate(rows) if r.startswith('params\t'))
    kind, path, item, number = rows[i].split('\t')[:4]
    high = rows[:i] + [f'{kind}\t{path}\t{item}\t{int(number) + 1}'] + rows[i + 1:]
    gone = text.rstrip('\n') + '\nfnlines\tmcu/dmm/src/lib.rs\tgate_no_such_fn\t120\n'
    return [('sizes: row one above the measured value', wrong_tree(tree, 'sizes', {rel: '\n'.join(high)}) == 1),
            ('sizes: row of an item that is gone', wrong_tree(tree, 'sizes', {rel: gone}) == 1)]


def mcu_gate_trees(tree, top):
    """mcu_gate.sh with BASE = HEAD (as argument) is a FAIL with the GATE_BASE hint, never SKIP:
    on a clean tree and with one untracked file;
    a GATE_ROOT that is no git tree is a FAIL that says so."""
    if published() and not os.path.exists(os.path.join(HERE, 'mcu_gate.sh')):
        not_run('mcu_gate: six cases', 'mcu_gate.sh is not published')
        return []
    clean = tempfile.mkdtemp(prefix='code_gate_clean_', dir=top)
    subprocess.run(['git', 'clone', '-q', tree, clean], check=True)
    export = tempfile.mkdtemp(prefix='code_gate_export_', dir=top)

    def gate(root, *args):
        env = dict(os.environ, GATE_ROOT=root, GIT_CEILING_DIRECTORIES=top)
        # the caller's: the rows give BASE as an argument
        env.pop('GATE_BASE', None)
        got = subprocess.run(['bash', os.path.join(HERE, 'mcu_gate.sh'), *args], capture_output=True, text=True, env=env)
        return got.returncode, got.stdout + got.stderr
    out = []
    rc, text = gate(clean, 'HEAD')
    out.append(('mcu_gate: BASE = HEAD, clean tree: FAIL with the GATE_BASE hint', rc == 1 and 'VERDICT mcu FAIL' in text and 'GATE_BASE' in text))
    open(os.path.join(clean, 'mcu/dmm/src/gate_untracked.rs'), 'w').write('fn gate_untracked() {}\n')
    rc, text = gate(clean, 'HEAD')
    out.append(('mcu_gate: BASE = HEAD, one untracked file: FAIL with the GATE_BASE hint', rc == 1 and 'VERDICT mcu FAIL' in text and 'GATE_BASE' in text))
    rc, text = gate(export, 'HEAD')
    out.append(('mcu_gate: GATE_ROOT is no git tree: FAIL that says so', rc == 1 and 'no git tree' in text))
    # no BASE argument, no GATE_BASE: a new branch (HEAD = master, on its first-parent line) with an
    # uncommitted file that does not touch the register map is judged on that file = SKIP; the same
    # state on a branch merged into master already is refused
    git = ['git', '-C', clean, '-c', 'user.name=gate', '-c', 'user.email=gate@example.invalid']
    subprocess.run(git + ['checkout', '-q', '-b', 'gate_new'], check=True)
    subprocess.run(git + ['branch', '-f', 'master', 'HEAD'], check=True)
    rc, text = gate(clean)
    out.append(('mcu_gate: new branch, no BASE, one untracked file: SKIP', rc == 0 and 'VERDICT mcu SKIP' in text))
    rc, text = gate(clean, 'master')
    out.append(('mcu_gate: new branch, BASE argument given: refused as BASE = HEAD', rc == 1 and 'GATE_BASE' in text))
    merged_branch(clean, 'gate_merged', SMALL_RS, '// merged\n')
    rc, text = gate(clean)
    out.append(('mcu_gate: merged branch, no BASE, one untracked file: FAIL with the GATE_BASE hint',
                rc == 1 and 'VERDICT mcu FAIL' in text and 'GATE_BASE' in text))
    return out


# the hot list of check 6 of the arch gate: (name, nm pattern of the lifted / removed symbols)
HOT_NAMES = [('TakeRunner::poll', '10TakeRunner4poll'), ('Sweep::step', '5Sweep(4step|N.*E4step)'), ('usb_device', '10usb_device'),
             ('main', 'cortex_m_rt_main'), ('fft SIN_Q', '10scope_core7fft_mcu5SIN_Q$'), ('pass_draw (the code of draw_screen)', '4pass6screen9pass_draw$'),
             ('pass_*', '3app.*pass_|4pass.*pass_')]       # the names the check prints


def release_elf():
    """(the release ELF of this tree, else of the main checkout (read only); the memory.x of the tree that built it); None when
    there is no ELF. The cold globs of that memory.x are the ones the ELF is placed by."""
    sub = 'mcu/target/thumbv7em-none-eabihf/release/hds307s-fw'
    for base in (os.path.join(HERE, '..', '..'), os.path.join(git_common(), '..', 'hds307s')):
        if os.path.exists(os.path.join(base, sub)):
            return os.path.normpath(os.path.join(base, sub)), os.path.normpath(os.path.join(base, 'mcu/fw/memory.x'))
    return None


def usb_cold():
    """The USB_COLD pattern of mcu_arch.sh check 6 (the symbols of USB enumeration, cold by design)."""
    return re.search(r"USB_COLD='([^']*)'", open(os.path.join(HERE, 'mcu_arch.sh')).read()).group(1)


def hot_list_trees(top):
    """mcu_arch.sh check 6 on the nm list of the release ELF with each hot-list name lifted above HOT_END or removed (ELF6 + SYMS6 +
    the memory.x of that ELF, MEMX6): exit 1 and the line of that fault; the list as it is: exit 0. Without a release ELF the
    samples cannot run: that is a FAIL, not a smaller count."""
    found = release_elf()
    if found is None and published():
        not_run('arch: check 6 samples', 'no release ELF of the firmware (build it: it is not published)')
        return []
    if found is None:
        return [('arch: check 6 samples: a release ELF to read (build fw, or the main checkout has one)', False)]
    elf, memx = found
    nm = subprocess.run(['arm-none-eabi-nm', elf], capture_output=True, text=True).stdout.split('\n')
    work = tempfile.mkdtemp(prefix='code_gate_nm_', dir=top)

    def run6(lines):
        """(exit code, the output) of check 6 on `lines`."""
        path = os.path.join(work, 'syms.txt')
        open(path, 'w').write('\n'.join(lines) + '\n')
        env = dict(os.environ, ELF6=elf, SYMS6=path, MEMX6=memx)
        got = subprocess.run(['bash', os.path.join(HERE, 'mcu_arch.sh')], capture_output=True, text=True, env=env)
        return got.returncode, got.stdout

    def hit(line, pattern):
        f = line.split()
        return len(f) == 3 and f[1] in ('t', 'T') and re.search(pattern, f[2]) is not None
    rc, text = run6(nm)
    out = [('arch: check 6 on the list as it is', rc == 0)]
    for name, pattern in HOT_NAMES:
        rc, text = run6(['0806f000 ' + l.split(' ', 1)[1] if hit(l, pattern) else l for l in nm])
        out.append((f'arch: check 6, {name} lifted above HOT_END', rc == 1 and 'hot symbol at or above' in text))
        rc, text = run6([l for l in nm if not hit(l, pattern)])
        out.append((f'arch: check 6, no symbol of {name}', rc == 1 and f'hot list: no symbol matches {name}' in text))
    cold = usb_cold()
    rc, text = run6([l for l in nm if not (hit(l, '10usb_device') and not re.search(cold, l.split()[2]))])
    out.append(('arch: check 6, no symbol of usb_device but the cold enumeration ones', rc == 1 and 'hot list: no symbol matches usb_device' in text))
    return out


def branch_style_trees(tree):
    """check_style on a branch with no commit of its own (GATE_BASE not set, `master` at HEAD): the uncommitted files are judged,
    good = exit 0, a wide comment line = that file named. On master itself and on a branch merged
    into master already it stays refused."""
    git = ['git', '-C', tree, '-c', 'user.name=gate', '-c', 'user.email=gate@example.invalid']
    first = subprocess.run(git + ['symbolic-ref', '--short', 'HEAD'], capture_output=True, text=True, check=True).stdout.strip()
    new = os.path.join(tree, 'mcu/dmm/src/gate_branch.rs')
    out = []
    subprocess.run(git + ['checkout', '-q', '-b', 'gate_work'], check=True)
    subprocess.run(git + ['branch', '-f', 'master', 'HEAD'], check=True)
    for what, text, rc, named in (('good change passes', 'fn gate_branch() {}\n', 0, False),
                                  ('a wide comment line names the file', 'fn gate_branch() {}\n// ' + 'x' * 120 + '\n', 1, True)):
        open(new, 'w').write(text)
        got = run(tree, '--only', 'style', base=None)
        out.append((f'style: branch without own commit, uncommitted file: {what}',
                    got.returncode == rc and ('gate_branch.rs' in got.stdout + got.stderr) == named))
    bad = os.path.join(tree, 'mcu/dmm/src/gate_branch_bad.rs')
    open(bad, 'w').write('fn gate_branch_bad() {}\n// ' + 'x' * 120 + '\n')
    open(new, 'w').write('fn gate_branch() {}\n')
    got = run(tree, '--only', 'style', base=None)
    out.append(('style: branch without own commit, one good and one bad uncommitted file: only the bad one is named',
                got.returncode == 1 and 'gate_branch_bad.rs' in got.stdout + got.stderr and 'gate_branch.rs' not in got.stdout + got.stderr))
    os.rename(bad, bad + '.off')
    subprocess.run(git + ['checkout', '-q', 'master'], check=True)
    out.append(('style: master at HEAD, no GATE_BASE, uncommitted good file: refused', run(tree, '--only', 'style', base=None).returncode == 1))
    os.rename(new, new + '.off')
    # a branch merged into master with --no-ff, a fault in its commit, one good untracked file:
    # refused (not the good file alone); in a clone, so that master of the tree under test stays put
    clone = tempfile.mkdtemp(prefix='code_gate_merged_', dir=os.path.dirname(tree))
    subprocess.run(['git', 'clone', '-q', tree, clone], check=True)
    merged_branch(clone, 'gate_merged', SMALL_RS, '// ' + 'x' * 120 + '\n')
    open(os.path.join(clone, 'mcu/dmm/src/gate_branch.rs'), 'w').write('fn gate_branch() {}\n')
    out.append(('style: merged branch with a fault, no GATE_BASE, one good untracked file: refused', run(clone, '--only', 'style', base=None).returncode == 1))
    subprocess.run(git + ['checkout', '-q', first], check=True)
    return out


def absolute_style_trees(tree):
    """Rust, and the past in Python, are judged absolutely (authors' tree, which has style_reasons.txt): a hit that the base
    commit has already fails, a line with a row in style_reasons.txt passes, the same class on another text fails; a header
    over the limit can have no row; a tool script is read only if it is exported."""
    if published():
        return []   # no style_reasons.txt there: the files are compared with the base
    small, reasons = open(os.path.join(tree, SMALL_RS)).read(), open(os.path.join(tree, KEPT_LINES)).read()
    old = []
    for rel, hit in ((SMALL_RS, '// ' + 'x' * 120 + '\n'), ('fpga/hds307s/gate_block.py', '# this was slower\n')):
        before = open(os.path.join(tree, rel)).read()
        open(os.path.join(tree, rel), 'w').write(before + hit)
        git_commit(tree, 'an old hit')
        # the base of the run is HEAD~1: it has the hit already
        git_commit(tree, 'after the old hit')
        old.append((f'style: a hit of the base commit in {rel} fails', run(tree, '--only', 'style').returncode == 1))
        open(os.path.join(tree, rel), 'w').write(before)
        git_commit(tree, 'old hit back')
        git_commit(tree, 'after the old hit is gone')
    kept = {SMALL_RS: small + '// run gate_kept.py\n', KEPT_LINES: reasons + 'script name | mcu/dmm/src/lib.rs | gate_kept.py | selftest\n'}
    other = {SMALL_RS: small + '// run gate_other.py\n', KEPT_LINES: kept[KEPT_LINES]}
    header = {KEPT_LINES: reasons + 'module header over 8 lines | mcu/dmm/src/lib.rs | - | selftest\n'}
    past = '# this was slower\n'
    old += [
        ('style: a kept line of the header class is refused', wrong_tree(tree, 'style', header) == 1),
        ('style: an exported tool script is read', wrong_tree(tree, 'style', {'toolchain/gate_tool.py': past}) == 1),
        ('style: a tool script that is not exported is not read', wrong_tree(tree, 'style', {'toolchain/gate_private.py': past}) == 0),
        ('style: an mcu Rust line with a row in style_reasons.txt passes', wrong_tree(tree, 'style', kept) == 0),
        ('style: the same class on a text without a row fails', wrong_tree(tree, 'style', other) == 1),
        ('style: the line without its row fails', wrong_tree(tree, 'style', {SMALL_RS: kept[SMALL_RS]}) == 1)]
    return old


def moved_trees(tree):
    """check_style on a moved file (git rename detection between the base and the working tree): the old wide lines
    do not count as new (Python below fpga/: the Rust of mcu/ is judged absolutely), one more does;
    a new file has no base. Gate code: toolchain/check/code_gate.py renamed_paths."""
    a, b, c = 'fpga/gate_wide_a.py', 'fpga/gate_wide_b.py', 'fpga/gate_wide_c.py'
    body = ''.join(f'def gate_wide_{i}(): pass\n# {"x" * 120} {i}\n' for i in range(4))
    open(os.path.join(tree, a), 'w').write(body)
    git_commit(tree, 'wide file')   # the base of the runs is HEAD~1: the file with 4 wide lines
    git_commit(tree, 'after the wide file')   # a base that is HEAD itself fails
    results = [
        ('style: moved file, wide lines unchanged', wrong_tree(tree, 'style', {}, base='HEAD~1', moves=[(a, b)]) == 0),
    ]
    os.rename(os.path.join(tree, a), os.path.join(tree, b))
    open(os.path.join(tree, b), 'a').write('# ' + 'y' * 120 + '\n')
    results.append(('style: moved file, one more wide line', run(tree, '--only', 'style', base='HEAD~1').returncode == 1))
    os.rename(os.path.join(tree, b), os.path.join(tree, a))
    open(os.path.join(tree, a), 'w').write(body)
    open(os.path.join(tree, c), 'w').write('def gate_other(): pass\n# ' + 'z' * 120 + '\n')
    results.append(('style: new file with a wide line', run(tree, '--only', 'style', base='HEAD~1').returncode == 1))
    for rel in (a, c):
        os.rename(os.path.join(tree, rel), os.path.join(tree, rel + '.off'))
    git_commit(tree, 'wide file back')
    return results


def pattern_trees(tree):
    """One pattern each that a check let through: paths (cfg_attr, include!), arch (pub(in ..) static, a dependency table),
    sizes (a second fn of a listed name, a .py that does not parse)."""
    read = lambda rel: open(os.path.join(tree, rel)).read()      # noqa: E731
    # run_boot of this file has a row in sizes.tsv; the second one below has none
    listed = 'toolchain/flash/boot_own_emu.py'
    clock = '"../../drivers/src/clock.rs"'
    wrong = [('paths', 'cfg_attr path leaves the crate', {SMALL_RS: read(SMALL_RS) + f'#[cfg_attr(not(test), path = {clock})]\nmod gate_probe;\n'}),
             ('paths', 'include! leaves the crate', {SMALL_RS: read(SMALL_RS) + f'include!({clock});\n'}),
             ('arch', 'static without a reason, pub(in crate::x)',
              {'mcu/fw/src/main.rs': read('mcu/fw/src/main.rs') + 'pub(in crate::gate) static GATE_PROBE: u8 = 0;\n'}),
             ('arch', 'fpga-model as a [dependencies.fpga-model] table',
              {'mcu/dmm/Cargo.toml': read('mcu/dmm/Cargo.toml') + '\n[dependencies.fpga-model]\npath = "../fpga-model"\n'}),
             ('sizes', 'second fn of a listed name over the limit',
              {listed: read(listed) + '\n\ndef run_boot(x):\n' + '    x = 0\n' * 103}),
             ('sizes', 'a .py that does not parse', {'toolchain/check/gate_probe.py': 'def (:\n'}),
             ('paths', 'include!(concat!(env!("CARGO_MANIFEST_DIR"), ..)) leaves the crate',
              {SMALL_RS: read(SMALL_RS) + 'include!(concat!(env!("CARGO_MANIFEST_DIR"), "/../drivers/src/clock.rs"));\n'}),
             ('arch', 'cortex-m in the manifest of mcu/dmm', {'mcu/dmm/Cargo.toml': read('mcu/dmm/Cargo.toml') + '\ncortex-m = "0.7"\n'}),
             ('arch', 'span-port-model enabled in the [dependencies] of mcu/dmm',
              {'mcu/dmm/Cargo.toml': read('mcu/dmm/Cargo.toml') + '\n[dependencies]\nfpgamap = { path = "../fpgamap", features = ["span-port-model"] }\n'}),
             ('arch', 'default = ["span-port-model"] in mcu/fpgamap',
              {'mcu/fpgamap/Cargo.toml': read('mcu/fpgamap/Cargo.toml') + '\n[features]\ndefault = ["span-port-model"]\n'}),
             ('inputs', 'a build script in mcu/fat', {'mcu/fat/build.rs': 'fn main() {}\n'}),
             ('sizes', 'an 850-line file in a folder named build', {'mcu/dmm/src/build/mod.rs': 'const GATE_PROBE: u8 = 0;\n' * 850})]
    return [(f'{check}: {what}', wrong_tree(tree, check, edits) == 1) for check, what, edits in wrong]


def missing_trees(tree):
    """A tree without a folder or a page the checks read: exit 1, never a pass on nothing."""
    out = [(f'{check}: folder {top}/ is missing', wrong_tree(tree, check, {}, moves=[(top, top + '_off')]) == 1)
           for check, top in [('sizes', 'mcu'), ('edges', 'mcu'), ('paths', 'mcu'), ('inputs', 'mcu'), ('allow', 'mcu'),
                              ('sizes', 'toolchain')]]
    out.append(('coding: CODING.md is missing', wrong_tree(tree, 'coding', {}, moves=[('CODING.md', 'CODING.md.off')]) == 1))
    return out


INPUT_PROBES = ('mcu/drivers/src/msc/mount.rs', 'mcu/fat/src/write.rs', 'mcu/memloops/src/lib.rs',
                'mcu/settings/src/loader_image.rs', 'mcu/usbd/src/bus.rs')


def input_trees(tree, probes=INPUT_PROBES):
    """inputs: an included binary in a subfolder of drivers/src, and in a crate the bootloader links."""
    out = []
    for rel in probes:
        if not os.path.exists(os.path.join(tree, rel)):
            out.append((f'inputs: probe file {rel} exists', False))   # moved: move the probe too
            continue
        text = open(os.path.join(tree, rel)).read() + '\nstatic GATE_PROBE: &[u8] = include_bytes!("gate_probe.bin");\n'
        out.append((f'inputs: include_bytes! in {rel}', wrong_tree(tree, 'inputs', {rel: text}) == 1))
    return out


def lint_trees(tree):
    """allow: lints switched off in a Cargo.toml or a cargo config, a crate that does not take the workspace lints."""
    read = lambda rel: open(os.path.join(tree, rel)).read()      # noqa: E731
    wrong = [('a workspace lint table with dead_code = "allow"',
              {'mcu/Cargo.toml': read('mcu/Cargo.toml') + '\n[workspace.lints.rust]\ndead_code = "allow"\n'}),
             ('a crate without [lints] workspace = true',
              {'mcu/dmm/Cargo.toml': read('mcu/dmm/Cargo.toml').replace('[lints]\nworkspace = true', '')}),
             ('cap-lints in .cargo/config.toml',
              {'mcu/.cargo/config.toml': read('mcu/.cargo/config.toml') + '\n[env]\nRUSTFLAGS = "--cap-lints allow"\n'}),
             ("-A in single quotes (a TOML literal string) in .cargo/config.toml",
              {'mcu/.cargo/config.toml': read('mcu/.cargo/config.toml') + "\n[target.x86_64-unknown-linux-gnu]\nrustflags = ['-A', 'dead_code']\n"})]
    return [(f'allow: {what}', wrong_tree(tree, 'allow', edits) == 1) for what, edits in wrong]


def edge_trees(tree):
    """edges: a path dependency of a crate below mcu/ that is no direct member folder, and one written as `workspace = true`."""
    read = lambda rel: open(os.path.join(tree, rel)).read()      # noqa: E731
    unix = "\n[target.'cfg(unix)'.dependencies]\n"
    recorded = read('mcu/testdata/recorded/Cargo.toml') + unix + 'fw = { path = "../../fw" }\n'
    wrong = [('testdata/recorded -> fw', {'mcu/testdata/recorded/Cargo.toml': recorded}),
             ('host -> fw', {'mcu/host/Cargo.toml': read('mcu/host/Cargo.toml') + unix + 'fw = { path = "../fw" }\n'}),
             ('dmm -> fw as workspace = true',
              {'mcu/Cargo.toml': read('mcu/Cargo.toml').replace('[workspace.dependencies]\n', '[workspace.dependencies]\nfw = { path = "fw" }\n', 1),
               'mcu/dmm/Cargo.toml': read('mcu/dmm/Cargo.toml') + unix + 'fw = { workspace = true }\n'})]
    return [(f'edges: {what}', wrong_tree(tree, 'edges', edits) == 1) for what, edits in wrong]


def structure_trees(tree):
    """structure: a product of two signals in a subfolder of fpga/hds307s (its README row is there: that is the only fault)."""
    readme = open(os.path.join(tree, 'fpga/README.md')).read().replace('|---|---|---|---|\n', '|---|---|---|---|\n| `x.py` | x | - | - |\n', 1)
    edits = {'fpga/hds307s/sub/x.py': 'from amaranth import *\nz = a * b\n', 'fpga/README.md': readme}
    return [('structure: a * b in fpga/hds307s/sub/x.py', wrong_tree(tree, 'structure', edits) == 1)]


def harness_rows(cg, tree):
    """The self-test's own parts: a missing probe file, a gate run that crashes, the manual path, the Rust text masking."""
    # the character literal '\'' followed by '{'
    src = "fn a() { let x = ['\\'','{']; }\nfn b() { 1 }\n"
    broken = wrong_tree(tree, 'allow', {'mcu/dmm/Cargo.toml': 'not = toml = at all\n'})
    rows = [('inputs: a probe file that is gone is a FAIL row', not all(ok for _, ok in input_trees(tree, ('mcu/gate_no_such.rs',)))),
            ('harness: a check that raises on its input is neither ok nor an expected exit 1', broken != 1),
            ('code_gate: a function after the character literal \'\\\'\' is counted', [f[0] for f in cg.rust_functions(src)[0]] == ['a', 'b'])]
    if not published():
        rows.append(('manual: the manual of the authors is found from this checkout (a worktree has no work/)', os.path.exists(MANUAL)))
    return rows


def selftest(cg):
    with tempfile.TemporaryDirectory(prefix='code_gate_') as top:
        return selftest_in(cg, top)


def selftest_in(cg, top):
    tree = tempfile.mkdtemp(dir=top)
    copy_tree(tree, cg)
    amaranth = next(f for f in cg.rel_files(['fpga/hds307s'], ('.py',)) if 'amaranth' in open(os.path.join(tree, f)).read())
    clean = run(tree)
    results = [('clean copy: every check but style passes', clean.returncode != CRASHED and clean.stdout.count('CHECK ') == len(cg.CHECKS)
                and set(re.findall(r'(?m)^CHECK (\S+): FAIL', clean.stdout)) <= {'style'}), ('unknown argument', run(tree, '--bogus').returncode == 2)]
    for check, text, rel in PROBES:
        if check == 'manual' and cg.manual_missing():
            not_run(f'manual: damaged {rel}', cg.manual_missing())
            continue
        rel = amaranth if rel == 'AMARANTH' else rel or SMALL_RS
        path = os.path.join(tree, rel)
        before = open(path).read()
        open(path, 'w').write(before + ('' if before.endswith('\n') else '\n') + text)
        got = run(tree, '--only', check)
        open(path, 'w').write(before)
        results.append((f'{check}: damaged {rel}', got.returncode == 1))
    results += wrong_trees(tree) + style_trees(style_tree(top))
    sample = clippy_sample(tempfile.mkdtemp(dir=top), 'v.is_empty()')
    damaged = clippy_sample(tempfile.mkdtemp(dir=top), 'v.len() == 0')
    results.append(('clippy: clean sample crate', not cg.cargo_findings(sample, [])))
    results.append(('clippy: damaged sample crate (len_zero)', len(cg.cargo_findings(damaged, [])) == 1))
    results.append(('clippy: damaged sample crate, CARGO_TERM_COLOR=always in the environment',
                    len(cg.cargo_findings(damaged, [], env={'CARGO_TERM_COLOR': 'always'})) == 1))
    results += harness_rows(cg, tree)
    results.append(('clippy: the test code of hds307s-fw is one of the runs',
                    any(a[:3] == ['-p', 'hds307s-fw', '--tests'] for _, _, a in cg.clippy_runs())))
    manifest = clippy_sample(tempfile.mkdtemp(dir=top), 'v.is_empty()')
    with open(os.path.join(manifest, 'Cargo.toml'), 'a') as f:
        f.write('gate_unknown_key = 1\n')
    results.append(('clippy: warning without a position (unused manifest key)', len(cg.cargo_findings(manifest, [])) == 1))
    broken = clippy_sample(tempfile.mkdtemp(dir=top), 'v.no_such_method()')
    results.append(('check: clean sample crate', not cg.cargo_findings(sample, [], command='check')))
    results.append(('check: sample crate that does not compile', bool(cg.cargo_findings(broken, [], command='check'))))
    for name, ok in results:
        print(f'{"ok  " if ok else "FAIL"} {name}')
    good = sum(ok for _, ok in results)
    print(f'SELFTEST {good}/{len(results)}' + (f', {len(NOT_RUN)} not run (files of the authors\' tree)' if NOT_RUN else ''))
    return 0 if good == len(results) else 1
