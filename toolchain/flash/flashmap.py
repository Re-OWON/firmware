#!/usr/bin/env python3
"""The GD32F303 flash map in one place (CODE-AUDIT B01: X2-06, X2-15, T3-14, T3-04, X2-20).

APP_BASE, APP_MAX, STATUS_PAGE come from the FLASH line of mcu/fw/memory.x (the linker script is the source; its
header comment names the layout). HOT_END is a chip fact with no executable statement in memory.x (GD32F303 zero-wait
flash = its first 256 KB), so it is the one literal here. The Rust copies (status_page.rs STATUS_PAGE, handover.rs
APP_VECTOR_TABLE) stay literals; flashmap_test.py (run by toolchain/check/xlang.sh) holds them equal to this module.

Import: `import flashmap` (toolchain/flash on sys.path). Shell: `eval "$(python3 flashmap.py --sh)"` defines the decimal
variables FLASH_BASE FLASH_END PAGE_BYTES APP_BASE APP_MAX STATUS_PAGE HOT_END; `python3 flashmap.py NAME` prints one as 0x%08x.
"""
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
MEMORY_X = os.path.join(HERE, '..', '..', 'mcu', 'fw', 'memory.x')

FLASH_BASE = 0x08000000   # GD32F303 internal flash start (the stock bootloader sits at FLASH_BASE..APP_BASE)
FLASH_END = 0x08080000    # 512 KB part
PAGE_BYTES = 0x800        # erase page
HOT_END = 0x08040000      # zero-wait flash ends here; slower above (stack_frames.sh, hot_calls.py, mcu_arch.sh check 6)


def parse_memory_x(path=MEMORY_X):
    """(ORIGIN, LENGTH) of the FLASH statement of a linker script; AssertionError when it is not exactly one."""
    text = open(path).read()
    m = re.findall(r'^[ \t]*FLASH[ \t]*:[ \t]*ORIGIN[ \t]*=[ \t]*(0x[0-9A-Fa-f_]+)[ \t]*,[ \t]*LENGTH[ \t]*=[ \t]*(0x[0-9A-Fa-f_]+)', text, re.M)
    assert len(m) == 1, f'{path}: expected exactly one `FLASH : ORIGIN = .., LENGTH = ..` line, found {len(m)}'
    return int(m[0][0].replace('_', ''), 16), int(m[0][1].replace('_', ''), 16)


APP_BASE, APP_MAX = parse_memory_x()   # memory.x FLASH ORIGIN / LENGTH
STATUS_PAGE = APP_BASE + APP_MAX       # the app region ends where the bootloader's status page starts (memory.x header)
assert FLASH_BASE < APP_BASE < HOT_END < STATUS_PAGE < FLASH_END and APP_BASE % PAGE_BYTES == 0 and STATUS_PAGE % PAGE_BYTES == 0, \
    'flash map inconsistent: memory.x FLASH line vs the chip constants of flashmap.py'


def rust_lit(v):
    """0x0807D000 -> '0x0807_D000' (the spelling of the Rust constants)."""
    h = f'{v:08X}'
    return f'0x{h[:4]}_{h[4:]}'


NAMES = ('FLASH_BASE', 'FLASH_END', 'PAGE_BYTES', 'APP_BASE', 'APP_MAX', 'STATUS_PAGE', 'HOT_END')

if __name__ == '__main__':
    a = sys.argv[1:]
    if a == ['--sh']:
        for n in NAMES:
            print(f'{n}={globals()[n]}')
    elif len(a) == 1 and a[0] in NAMES:
        print(f'0x{globals()[a[0]]:08x}')
    else:
        sys.exit(f'usage: flashmap.py --sh | {" | ".join(NAMES)}')
