#!/usr/bin/env python3
"""flashmap.py vs its other copies: the Rust literals STATUS_PAGE (fw status_page.rs)
equals the value flashmap.py derives from memory.x; a memory.x without exactly one FLASH line, or a chip-inconsistent one,
is refused (negative case on scratch copies). OWNBL-D6: the app base is set only by the FLASH line of memory.x: any other
spelling of it (0x0800C800, 0x0800_C800, 0xC800, the region length 0x70800) in a file under mcu/ or toolchain/ fails, comments
included. Excluded: history and docs (*.md, logs, toolchain/ext), toolchain/flash/blpatch/ (the stock bootloader's own
facts), build output (target, vendor), and the lines of flashmap.py and the boot crate that define
ORIGINAL_APP_BASE (the base of the stock firmware, where the installer runs)."""
import os
import re
import sys
import tempfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import flashmap  # noqa: E402

ROOT = os.path.join(flashmap.HERE, '..', '..')


def rust_const(rel, name):
    m = re.search(rf'^(?:pub )?const {name}: u32 = (0x[0-9A-Fa-f_]+);', open(os.path.join(ROOT, rel)).read(), re.M)
    assert m, f'{rel}: no `const {name}: u32 = 0x..;`'
    return int(m.group(1).replace('_', ''), 16)


sp = rust_const('mcu/fw/src/status_page.rs', 'STATUS_PAGE')
assert sp == flashmap.STATUS_PAGE, f'status_page.rs STATUS_PAGE {sp:#x} != flashmap.STATUS_PAGE {flashmap.STATUS_PAGE:#x} (memory.x FLASH end)'
assert flashmap.rust_lit(sp) == '0x0807_D000'

# The app base has one place. Spellings of 0x0800C800 / 0xC800 / the 0x70800 region length of the stock layout (any case, any `_`).
SPELLING = re.compile(r'(?i)\b0x0?800_?c800\b|\b0x_?c800\b|\b0x0?70_?800\b')
SKIP_DIRS = {'target', 'vendor', '.git', '__pycache__', 'blpatch', 'logs', 'ext'}
SKIP_SUFFIX = {'.md', '.bin', '.elf', '.png', '.upp', '.gz', '.pyc', '.o', '.a', '.rlib', '.rmeta', '.d', '.lock'}
STOCK_BASE_LINES = {'toolchain/flash/flashmap.py': re.compile('^ORIGINAL_APP_BASE = '), 'mcu/boot/src/layout.rs': re.compile('^pub const ORIGINAL_APP_BASE: u32 = '),
                    'mcu/boot/build.rs': re.compile('// ORIGINAL_APP_BASE$')}
FLASH_LINE = re.compile(r'^[ \t]*FLASH[ \t]*:[ \t]*ORIGIN[ \t]*=')


def spelling_hits(root):
    """[(relative path, line number, line)] of every excluded-nowhere spelling of the app base under root/mcu and root/toolchain."""
    hits = []
    for top in ('mcu', 'toolchain'):
        for dirpath, dirs, files in os.walk(os.path.join(root, top)):
            dirs[:] = [d for d in dirs if d not in SKIP_DIRS]
            for name in files:
                path = os.path.join(dirpath, name)
                if os.path.splitext(name)[1] in SKIP_SUFFIX or os.path.islink(path):
                    continue
                try:
                    text = open(path, encoding='utf-8').read()
                except (UnicodeDecodeError, OSError):
                    continue    # binary file
                rel = os.path.relpath(path, root)
                for n, line in enumerate(text.splitlines(), 1):
                    if not SPELLING.search(line):
                        continue
                    if rel == 'mcu/fw/memory.x' and FLASH_LINE.match(line):
                        continue
                    if rel in STOCK_BASE_LINES and STOCK_BASE_LINES[rel].search(line):
                        continue
                    if rel == 'toolchain/flash/flashmap_test.py':
                        continue    # this file spells the pattern
                    hits.append((rel, n, line.strip()[:100]))
    return hits


real = spelling_hits(os.path.abspath(ROOT))
assert not real, 'app base spelled outside memory.x FLASH line (OWNBL-D6): ' + '; '.join(f'{r}:{n}: {l}' for r, n, l in real[:8])
with tempfile.TemporaryDirectory() as d:    # one damage per case on a scratch tree: the check must fail
    for k, (rel, line) in enumerate((('mcu/fw/src/x.rs', 'const A: u32 = 0x0800_C800;'), ('toolchain/y.py', 'B = 0x0800c800'),
                                     ('toolchain/z.sh', '# 0xC800 + 4'), ('mcu/w.toml', 'len = 0x70800'), ('mcu/boot/src/layout.rs', 'pub const APP_BASE: u32 = 0x0800_C800;'))):
        p = os.path.join(d, f'bad{k}', rel); os.makedirs(os.path.dirname(p), exist_ok=True); open(p, 'w').write(line + '\n')
        assert spelling_hits(os.path.join(d, f'bad{k}')), f'negative case accepted: {rel}: {line}'
    for rel, line in (('mcu/boot/build.rs', 'let a = "0x0800C800"; // ORIGINAL_APP_BASE'), ('toolchain/flash/blpatch/b.py', 'L = 0xC800'), ('mcu/README.md', '0x0800C800'),
                      ('mcu/fw/memory.x', '  FLASH : ORIGIN = 0x0800C800, LENGTH = 0x70800')):
        p = os.path.join(d, 'ok', rel); os.makedirs(os.path.dirname(p), exist_ok=True); open(p, 'w').write(line + '\n')
    assert not spelling_hits(os.path.join(d, 'ok')), 'an excluded place was reported'

src = open(flashmap.MEMORY_X).read()
with tempfile.TemporaryDirectory() as d:
    for tag, text in (('no FLASH line', src.replace('FLASH : ORIGIN', 'ROM : ORIGIN')),
                      ('two FLASH lines', src + '\nFLASH : ORIGIN = 0x08000000, LENGTH = 0x1000\n')):
        p = os.path.join(d, 'memory.x'); open(p, 'w').write(text)
        try:
            flashmap.parse_memory_x(p)
        except AssertionError:
            continue
        sys.exit(f'FAIL negative case accepted: {tag}')
print(f'flashmap_test PASS APP_BASE {flashmap.APP_BASE:#010x} APP_MAX {flashmap.APP_MAX:#x} STATUS_PAGE {flashmap.STATUS_PAGE:#010x} HOT_END {flashmap.HOT_END:#010x}')
