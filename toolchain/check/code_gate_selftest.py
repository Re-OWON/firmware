"""Self-test of code_gate: a copy of the sources in a fresh directory, damaged once per check; each damaged run must exit 1
(an unknown argument 2) and the clean copy 0. The copy is left in place (a directory of mktemp, never deleted)."""
import os
import shutil
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
SMALL_RS = 'mcu/dmm/src/lib.rs'
# the copy has no work/ dir: the repo's manual
MANUAL = os.path.join(HERE, '..', '..', '..', 'work', 'manual', 'v3-additions.md')
CODING_FIXTURE = 'Fixture of the page: `mcu/dmm/src/lib.rs`, `toolchain/check/code_gate.sh`.\n'
# (check, text appended to a file, file or None = SMALL_RS): each breaks that check and no other one
PROBES = [
    ('sizes', 'fn gate_probe_long() {\n' + '    let _ = 0;\n' * 105 + '}\n', None),
    ('sizes', 'fn gate_probe_args(a: u8, b: u8, c: u8, d: u8, e: u8, f: u8, g: u8, h: u8) {}\n', None),
    ('sizes', 'const GATE_PROBE: u8 = 0;\n' * 850, None),
    ('sizes', '\n# ' + 'x' * 170 + '\n', 'toolchain/check/xlang.sh'),
    ('edges', "\n[target.'cfg(unix)'.dependencies]\nfw = { path = \"../fw\" }\n", 'mcu/dmm/Cargo.toml'),
    ('paths', '#[path = "../../drivers/src/clock.rs"]\nmod gate_probe;\n', None),
    ('inputs', 'static GATE_PROBE: &[u8] = include_bytes!("gate_probe.bin");\n', 'mcu/boot/src/lib.rs'),
    ('allow', '#[allow(dead_code)]\nfn gate_probe() {}\n', None),
    ('coding', '`mcu/nothing/src/gate_probe.rs`\n', 'CODING.md'),
    ('style', '// ' + 'x' * 120 + '\n', None),
    ('structure', 'def gate_probe(a, b):\n    return a * b\n', 'AMARANTH'),
    ('arch', 'use cortex_m::interrupt;\n', None),
    # a label that is not in the manual
    ('manual', 'const GATE_PROBE: &str = "Zzyzx gate label";\n', 'mcu/ui/src/softkeys.rs'),
    ('manual', 'const GATE_PROBE: &str = "Zzyzx gate/label";\n', 'mcu/ui/src/softkeys.rs'),
]


def copy_tree(dest, cg):
    files = cg.rel_files(['mcu'], ('.rs', '.toml', '.x', '.S')) + cg.rel_files(['fpga'], ('.py',))
    files += cg.rel_files(['toolchain'], ('.py', '.sh', '.tsv', '.txt'))
    files += ['fpga/README.md']   # the structure check reads its rows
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
    env = dict(os.environ, CODE_GATE_ROOT=tree, GATE_BASE=base, MANUAL_COVER_MANUAL=MANUAL)
    return subprocess.run(['python3', '-I', os.path.join(HERE, 'code_gate.py'), *args], capture_output=True, text=True, env=env)


def wrong_trees(tree):
    """The wrong trees of the 12-25 gate re-read (work/main/handback_1225_gate-reread.txt): exit 1."""
    small = open(os.path.join(tree, SMALL_RS)).read()
    fault = small + '// ' + 'x' * 120 + '\n'
    results = [
        ('style: fault committed, base = HEAD', wrong_tree(tree, 'style', {SMALL_RS: fault}, base='HEAD', committed=True) == 1),
        ('style: fault committed, base = commit before', wrong_tree(tree, 'style', {SMALL_RS: fault}, committed=True) == 1),
        ('style: base is HEAD, nothing changed', wrong_tree(tree, 'style', {}, base='HEAD') == 1),
    ]
    results += input_trees(tree) + lint_trees(tree) + edge_trees(tree) + structure_trees(tree) + missing_trees(tree) + pattern_trees(tree) + moved_trees(tree)
    return results


def moved_trees(tree):
    """check_style on a moved file (git rename detection between the base and the working tree): the old wide lines
    do not count as new, one more does; a new file has no base. Gate code: toolchain/check/code_gate.py renamed_paths."""
    a, b, c = 'mcu/dmm/src/gate_wide_a.rs', 'mcu/dmm/src/gate_wide_b.rs', 'mcu/dmm/src/gate_wide_c.rs'
    body = ''.join(f'fn gate_wide_{i}() {{}}\n// {"x" * 120} {i}\n' for i in range(4))
    open(os.path.join(tree, a), 'w').write(body)
    git_commit(tree, 'wide file')   # the base of the three runs is HEAD: the file with 4 wide lines
    results = [
        ('style: moved file, wide lines unchanged', wrong_tree(tree, 'style', {}, base='HEAD', moves=[(a, b)]) == 0),
    ]
    os.rename(os.path.join(tree, a), os.path.join(tree, b))
    open(os.path.join(tree, b), 'a').write('// ' + 'y' * 120 + '\n')
    results.append(('style: moved file, one more wide line', run(tree, '--only', 'style', base='HEAD').returncode == 1))
    os.rename(os.path.join(tree, b), os.path.join(tree, a))
    open(os.path.join(tree, a), 'w').write(body)
    open(os.path.join(tree, c), 'w').write('fn gate_other() { let v = [1, 2, 3]; drop(v); }\n// ' + 'z' * 120 + '\n')
    results.append(('style: new file with a wide line', run(tree, '--only', 'style', base='HEAD').returncode == 1))
    for rel in (a, c):
        os.rename(os.path.join(tree, rel), os.path.join(tree, rel + '.off'))
    git_commit(tree, 'wide file back')
    return results


def pattern_trees(tree):
    """One pattern each that a check let through: paths (cfg_attr, include!), arch (pub(in ..) static, a dependency table),
    sizes (a second fn of a listed name, a .py that does not parse)."""
    read = lambda rel: open(os.path.join(tree, rel)).read()      # noqa: E731
    # the fn below is listed in sizes.tsv at 143 lines
    listed = 'mcu/boot/src/tests_garbage.rs'
    clock = '"../../drivers/src/clock.rs"'
    wrong = [('paths', 'cfg_attr path leaves the crate', {SMALL_RS: read(SMALL_RS) + f'#[cfg_attr(not(test), path = {clock})]\nmod gate_probe;\n'}),
             ('paths', 'include! leaves the crate', {SMALL_RS: read(SMALL_RS) + f'include!({clock});\n'}),
             ('arch', 'static without a reason, pub(in crate::x)',
              {'mcu/fw/src/main.rs': read('mcu/fw/src/main.rs') + 'pub(in crate::gate) static GATE_PROBE: u8 = 0;\n'}),
             ('arch', 'fpga-model as a [dependencies.fpga-model] table',
              {'mcu/dmm/Cargo.toml': read('mcu/dmm/Cargo.toml') + '\n[dependencies.fpga-model]\npath = "../fpga-model"\n'}),
             ('sizes', 'second fn of a listed name over the limit',
              {listed: read(listed) + '\nfn update_package_mutated_and_random() {\n' + '    let _ = 0;\n' * 103 + '}\n'}),
             ('sizes', 'a .py that does not parse', {'toolchain/check/gate_probe.py': 'def (:\n'})]
    return [(f'{check}: {what}', wrong_tree(tree, check, edits) == 1) for check, what, edits in wrong]


def missing_trees(tree):
    """A tree without a folder or a page the checks read: exit 1, never a pass on nothing."""
    out = [(f'{check}: folder {top}/ is missing', wrong_tree(tree, check, {}, moves=[(top, top + '_off')]) == 1)
           for check, top in [('sizes', 'mcu'), ('edges', 'mcu'), ('paths', 'mcu'), ('inputs', 'mcu'), ('allow', 'mcu'),
                              ('style', 'mcu'), ('style', 'fpga'), ('sizes', 'toolchain')]]
    out.append(('coding: CODING.md is missing', wrong_tree(tree, 'coding', {}, moves=[('CODING.md', 'CODING.md.off')]) == 1))
    return out


def input_trees(tree):
    """inputs: an included binary in a subfolder of drivers/src, and in a crate the bootloader links."""
    out = []
    for rel in ('mcu/drivers/src/msc/mount.rs', 'mcu/fat/src/write.rs', 'mcu/usbmsc/src/transport/bbb.rs'):
        if not os.path.exists(os.path.join(tree, rel)):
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
              {'mcu/.cargo/config.toml': read('mcu/.cargo/config.toml') + '\n[env]\nRUSTFLAGS = "--cap-lints allow"\n'})]
    return [(f'allow: {what}', wrong_tree(tree, 'allow', edits) == 1) for what, edits in wrong]


def edge_trees(tree):
    """edges: a path dependency of a crate below mcu/ that is no direct member folder, and one written as `workspace = true`."""
    read = lambda rel: open(os.path.join(tree, rel)).read()      # noqa: E731
    unix = "\n[target.'cfg(unix)'.dependencies]\n"
    recorded = read('mcu/testdata/recorded/Cargo.toml') + unix + 'fw = { path = "../../fw" }\n'
    wrong = [('testdata/recorded -> fw', {'mcu/testdata/recorded/Cargo.toml': recorded}),
             ('host -> fw', {'mcu/host/Cargo.toml': read('mcu/host/Cargo.toml') + unix + 'fw = { path = "../fw" }\n'}),
             ('dmm -> fw as workspace = true',
              {'mcu/Cargo.toml': read('mcu/Cargo.toml') + '\n[workspace.dependencies]\nfw = { path = "fw" }\n',
               'mcu/dmm/Cargo.toml': read('mcu/dmm/Cargo.toml') + unix + 'fw = { workspace = true }\n'})]
    return [(f'edges: {what}', wrong_tree(tree, 'edges', edits) == 1) for what, edits in wrong]


def structure_trees(tree):
    """structure: a product of two signals in a subfolder of fpga/hds307s (its README row is there: that is the only fault)."""
    readme = open(os.path.join(tree, 'fpga/README.md')).read().replace('|---|---|---|---|\n', '|---|---|---|---|\n| `x.py` | x | - | - |\n', 1)
    edits = {'fpga/hds307s/sub/x.py': 'from amaranth import *\nz = a * b\n', 'fpga/README.md': readme}
    return [('structure: a * b in fpga/hds307s/sub/x.py', wrong_tree(tree, 'structure', edits) == 1)]


def selftest(cg):
    with tempfile.TemporaryDirectory(prefix='code_gate_') as top:     # removed at the end, on PASS and on FAIL
        return selftest_in(cg, top)


def selftest_in(cg, top):
    tree = tempfile.mkdtemp(dir=top)
    copy_tree(tree, cg)
    amaranth = next(f for f in cg.rel_files(['fpga/hds307s'], ('.py',)) if 'amaranth' in open(os.path.join(tree, f)).read())
    results = [('clean copy', run(tree).returncode == 0), ('unknown argument', run(tree, '--bogus').returncode == 2)]
    for check, text, rel in PROBES:
        rel = amaranth if rel == 'AMARANTH' else rel or SMALL_RS
        path = os.path.join(tree, rel)
        before = open(path).read()
        open(path, 'w').write(before + ('' if before.endswith('\n') else '\n') + text)
        got = run(tree, '--only', check)
        open(path, 'w').write(before)
        results.append((f'{check}: damaged {rel}', got.returncode == 1))
    results += wrong_trees(tree)
    sample = clippy_sample(tempfile.mkdtemp(dir=top), 'v.is_empty()')
    damaged = clippy_sample(tempfile.mkdtemp(dir=top), 'v.len() == 0')
    results.append(('clippy: clean sample crate', not cg.cargo_findings(sample, [])))
    results.append(('clippy: damaged sample crate (len_zero)', len(cg.cargo_findings(damaged, [])) == 1))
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
    print(f'SELFTEST {good}/{len(results)}')
    return 0 if good == len(results) else 1
