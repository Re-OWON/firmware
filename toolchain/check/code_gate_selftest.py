"""Self-test of code_gate: a copy of the sources in a fresh directory, damaged once per check; each damaged run must exit 1
(an unknown argument 2) and the clean copy 0. The copy is left in place (a directory of mktemp, never deleted)."""
import os
import shutil
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
SMALL_RS = 'mcu/dmm/src/lib.rs'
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


def clippy_sample(dest, expr):
    """A one-function crate (no dependencies, the toolchain file of mcu/) whose function is `expr` on a slice."""
    shutil.copy2(os.path.join(os.path.dirname(HERE), '..', 'mcu', 'rust-toolchain.toml'), dest)
    os.makedirs(os.path.join(dest, 'src'))
    open(os.path.join(dest, 'Cargo.toml'), 'w').write('[package]\nname = "gate_sample"\nversion = "0.0.0"\nedition = "2021"\n')
    open(os.path.join(dest, 'src', 'lib.rs'), 'w').write(f'pub fn gate_sample(v: &[u8]) -> bool {{\n    {expr}\n}}\n')
    return dest


def run(tree, *args):
    env = dict(os.environ, CODE_GATE_ROOT=tree, GATE_BASE='HEAD')
    return subprocess.run(['python3', '-I', os.path.join(HERE, 'code_gate.py'), *args], capture_output=True, text=True, env=env)


def selftest(cg):
    tree = tempfile.mkdtemp(prefix='code_gate_')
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
    sample = clippy_sample(tempfile.mkdtemp(prefix='code_gate_clippy_'), 'v.is_empty()')
    damaged = clippy_sample(tempfile.mkdtemp(prefix='code_gate_clippy_'), 'v.len() == 0')
    results.append(('clippy: clean sample crate', not cg.cargo_findings(sample, [])))
    results.append(('clippy: damaged sample crate (len_zero)', len(cg.cargo_findings(damaged, [])) == 1))
    broken = clippy_sample(tempfile.mkdtemp(prefix='code_gate_check_'), 'v.no_such_method()')
    results.append(('check: clean sample crate', not cg.cargo_findings(sample, [], command='check')))
    results.append(('check: sample crate that does not compile', bool(cg.cargo_findings(broken, [], command='check'))))
    for name, ok in results:
        print(f'{"ok  " if ok else "FAIL"} {name}')
    good = sum(ok for _, ok in results)
    print(f'SELFTEST {good}/{len(results)} (copy in {tree})')
    return 0 if good == len(results) else 1
