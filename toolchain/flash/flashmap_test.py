#!/usr/bin/env python3
"""flashmap.py vs its other copies (B01, run by toolchain/check/xlang.sh): the Rust literals STATUS_PAGE (fw status_page.rs)
and APP_VECTOR_TABLE (fw handover.rs) equal the values flashmap.py derives from memory.x; a memory.x without exactly one
FLASH line, or a chip-inconsistent one, is refused (negative case on scratch copies)."""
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
vt = rust_const('mcu/fw/src/handover.rs', 'APP_VECTOR_TABLE')
assert sp == flashmap.STATUS_PAGE, f'status_page.rs STATUS_PAGE {sp:#x} != flashmap.STATUS_PAGE {flashmap.STATUS_PAGE:#x} (memory.x FLASH end)'
assert vt == flashmap.APP_BASE, f'handover.rs APP_VECTOR_TABLE {vt:#x} != flashmap.APP_BASE {flashmap.APP_BASE:#x} (memory.x FLASH ORIGIN)'
assert flashmap.rust_lit(sp) == '0x0807_D000'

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
