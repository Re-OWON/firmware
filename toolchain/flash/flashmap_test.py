#!/usr/bin/env python3
"""flashmap.py vs its other copies: STATUS_PAGE of the RAM loader (ramloader/src/layout.rs)
equals the value flashmap.py derives from memory.x; a layout.rs with another value and a memory.x
without exactly one FLASH line or exactly one _fast_flash_end line are refused (scratch copies).
OWNBL-D6: the app base is set only by the FLASH line of memory.x: any other
spelling of it (0x0800C800, 0x0800_C800, 0xC800, the region length 0x70800) in a file under mcu/ or toolchain/ fails, comments
included. Excluded: history and docs (*.md, logs, toolchain/ext), toolchain/flash/blpatch/ (the stock bootloader's own
facts), build output (target, vendor), and the lines of flashmap.py, the boot crate and rl_restore.js that define
ORIGINAL_APP_BASE (the base of the stock firmware, where the installer runs)."""
import os
import re
import sys
import tempfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import flashmap  # noqa: E402

ROOT = os.path.join(flashmap.HERE, '..', '..')


def rust_const(rel, name, root=ROOT):
    """The value of `const NAME: u32` in the file REL: a hex literal, or the name of another such constant of the file."""
    m = re.search(rf'^(?:pub )?const {name}: u32 = (?:(0x[0-9A-Fa-f_]+)|([A-Z_]+));', open(os.path.join(root, rel)).read(), re.M)
    assert m, f'{rel}: no `const {name}: u32 = 0x..;` and no name of another constant there'
    return int(m.group(1).replace('_', ''), 16) if m.group(1) else rust_const(rel, m.group(2), root)


LAYOUT = 'ramloader/src/layout.rs'


def status_page_refusal(root):
    """Why STATUS_PAGE of the RAM loader's layout below ROOT is not the end of the app region of memory.x (None = it is)."""
    sp = rust_const(LAYOUT, 'STATUS_PAGE', root)
    if sp == flashmap.STATUS_PAGE:
        return None
    return f'{LAYOUT} STATUS_PAGE {sp:#x} != flashmap.STATUS_PAGE {flashmap.STATUS_PAGE:#x} (memory.x FLASH end)'


assert not (why := status_page_refusal(ROOT)), why
assert flashmap.rust_lit(flashmap.STATUS_PAGE) == '0x0807_D000'
# a changed value, in the literal or in place of the name, is refused
with tempfile.TemporaryDirectory() as d:
    os.makedirs(os.path.join(d, os.path.dirname(LAYOUT)))
    text = open(os.path.join(ROOT, LAYOUT)).read()
    for old, new in (('APP_END: u32 = 0x0807_D000;', 'APP_END: u32 = 0x0807_C800;'), ('STATUS_PAGE: u32 = APP_END;', 'STATUS_PAGE: u32 = 0x0807_D800;')):
        assert text.count(old) == 1, f'{LAYOUT}: {old}'
        open(os.path.join(d, LAYOUT), 'w').write(text.replace(old, new))
        assert status_page_refusal(d), f'negative case accepted: {new}'

# the start of the calibration pages has three spellings, tied here; and swd_writable never lets an
# SWD write reach them.
layout_rs = open(os.path.join(ROOT, 'mcu/boot/src/layout.rs')).read()
m = re.search(r'^pub const CALIBRATION: Range<u32> = (0x[0-9A-Fa-f_]+)\.\.(0x[0-9A-Fa-f_]+);', layout_rs, re.M)
assert m, 'mcu/boot/src/layout.rs: no `pub const CALIBRATION: Range<u32> = 0x..0x..;`'
boot_cal = (int(m.group(1).replace('_', ''), 16), int(m.group(2).replace('_', ''), 16))
master = rust_const('mcu/scope-core/src/fe.rs', 'MASTER_ADDR')
assert boot_cal == (flashmap.CALIBRATION, flashmap.FLASH_END), f'boot layout.rs CALIBRATION {boot_cal} != flashmap CALIBRATION..FLASH_END'
assert master == flashmap.CALIBRATION, f'fe.rs MASTER_ADDR {master:#x} != flashmap.CALIBRATION {flashmap.CALIBRATION:#x}'
assert flashmap.rust_lit(master) == '0x0807_D800'
W = flashmap.swd_writable
P, A, S, C, E = flashmap.PAGE_BYTES, flashmap.APP_BASE, flashmap.STATUS_PAGE, flashmap.CALIBRATION, flashmap.FLASH_END
for lo, hi, installer, want in ((A, S, False, True), (S - P, S, False, True), (A, S + P, False, False), (S, S + P, False, False), (S - P, C + P, False, False),
                                (C - P, C + P, True, False), (C, C + P, False, False), (C, C + P, True, False), (E - P, E, True, False), (E - P, E, False, False),
                                (flashmap.FLASH_BASE, E, True, False), (A - P, A, False, False), (flashmap.FLASH_BASE, A, False, False), (flashmap.FLASH_BASE, A, True, True),
                                (flashmap.FLASH_BASE, S, True, True), (A + 4, S, False, False), (A, A, False, False)):
    assert W(lo, hi, installer) == want, f'swd_writable({lo:#x}, {hi:#x}, installer={installer}) is not {want}'
# every calibration page, and every word of the last one: no range with a byte in it is writable
for page_start in range(C, E, P):
    for lo in (page_start, E - 4):
        assert not W(lo - P if lo - P >= 0 else 0, page_start + P, True) and not W(page_start, page_start + P, False)

# rl_restore.js runs in the browser and cannot import flashmap.py: its copy of the stock app base equals ORIGINAL_APP_BASE.
m = re.search(r'^const ORIGINAL = \{.*\bappAt: (0x[0-9A-Fa-f]+)\b', open(os.path.join(ROOT, 'toolchain/flash/rl_restore.js')).read(), re.M)
assert m and int(m.group(1), 16) == flashmap.ORIGINAL_APP_BASE - flashmap.FLASH_BASE, 'rl_restore.js ORIGINAL.appAt != flashmap.ORIGINAL_APP_BASE'

# The app base has one place. Spellings of 0x0800C800 / 0xC800 / the 0x70800 region length of the
# stock layout (any case, any `_`).
SPELLING = re.compile(r'(?i)\b0x0?800_?c800\b|\b0x_?c800\b|\b0x0?70_?800\b')
SKIP_DIRS = {'target', 'vendor', '.git', '__pycache__', 'blpatch', 'logs', 'ext'}
SKIP_SUFFIX = {'.md', '.bin', '.elf', '.png', '.upp', '.gz', '.pyc', '.o', '.a', '.rlib', '.rmeta', '.d', '.lock'}
STOCK_BASE_LINES = {'toolchain/flash/flashmap.py': re.compile('^ORIGINAL_APP_BASE = '), 'mcu/boot/src/layout.rs': re.compile('^pub const ORIGINAL_APP_BASE: u32 = '),
                    'mcu/boot/build.rs': re.compile('// ORIGINAL_APP_BASE$'),
                    'toolchain/flash/rl_restore.js': re.compile(r'^const ORIGINAL = \{.*\bappAt: 0x')}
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
# one damage per case on a scratch tree: the check must fail
with tempfile.TemporaryDirectory() as d:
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
    for tag, parse, text in (('no FLASH line', flashmap.parse_memory_x, src.replace('FLASH : ORIGIN', 'ROM : ORIGIN')),
                             ('two FLASH lines', flashmap.parse_memory_x, src + '\nFLASH : ORIGIN = 0x08000000, LENGTH = 0x1000\n'),
                             ('no _fast_flash_end', flashmap.parse_fast_flash_end, src.replace('_fast_flash_end = ', '_fast_end = ')),
                             ('two _fast_flash_end', flashmap.parse_fast_flash_end, src + '\n_fast_flash_end = 0x08020000;\n')):
        p = os.path.join(d, 'memory.x'); open(p, 'w').write(text)
        try:
            parse(p)
        except AssertionError:
            continue
        sys.exit(f'FAIL negative case accepted: {tag}')
print(f'flashmap_test PASS APP_BASE {flashmap.APP_BASE:#010x} APP_MAX {flashmap.APP_MAX:#x} STATUS_PAGE {flashmap.STATUS_PAGE:#010x} HOT_END {flashmap.HOT_END:#010x}')
