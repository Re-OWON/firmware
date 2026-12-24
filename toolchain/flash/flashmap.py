#!/usr/bin/env python3
"""The GD32F303 flash map in one place.

APP_BASE, APP_MAX come from the FLASH line of mcu/fw/memory.x (the linker script is the source; its
header comment names the layout); STATUS_PAGE = the end of the app region = APP_BASE + APP_MAX + RECORD_BYTES. HOT_END is a chip fact with no executable statement in memory.x (GD32F303 zero-wait
flash = its first 256 KB), so it is a literal here, and so is ORIGINAL_APP_BASE (below). The Rust copy status_page.rs STATUS_PAGE stays a
literal; handover.rs takes the app base from the linker symbol __vector_table. flashmap_test.py holds the Rust copy equal to this module and
fails on any other spelling of the app base under mcu/ and toolchain/ (OWNBL-D6).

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
RECORD_BYTES = 16         # the own bootloader's app record (magic, length, CRC-32 + 1 word) closes the app region (mcu/boot layout.rs RECORD = APP_END - 16);
                          # the FLASH line ends at it, so the app can never link over it
CALIBRATION = 0x0807D800  # the factory identity + calibration pages up to FLASH_END: never written by our code (the original app and flasher write them); ties:
                          # mcu/boot layout.rs CALIBRATION.start, scope-core fe.rs MASTER_ADDR (flashmap_test.py)
ORIGINAL_APP_BASE = 0x0800C800   # stock-bootloader-app: where the STOCK V8.8.2 image and the stock bootloader's erase range start; a fact of the
                              # stock firmware the cosim rigs and the golden tests run on, NOT the base of our app (that is APP_BASE)


def parse_memory_x(path=MEMORY_X):
    """(ORIGIN, LENGTH) of the FLASH statement of a linker script; AssertionError when it is not exactly one."""
    text = open(path).read()
    m = re.findall(r'^[ \t]*FLASH[ \t]*:[ \t]*ORIGIN[ \t]*=[ \t]*(0x[0-9A-Fa-f_]+)[ \t]*,[ \t]*LENGTH[ \t]*=[ \t]*(0x[0-9A-Fa-f_]+)', text, re.M)
    assert len(m) == 1, f'{path}: expected exactly one `FLASH : ORIGIN = .., LENGTH = ..` line, found {len(m)}'
    return int(m[0][0].replace('_', ''), 16), int(m[0][1].replace('_', ''), 16)


APP_BASE, APP_MAX = parse_memory_x()   # memory.x FLASH ORIGIN / LENGTH
STATUS_PAGE = APP_BASE + APP_MAX + RECORD_BYTES   # the record, then the bootloader's status page (memory.x header)
assert FLASH_BASE < APP_BASE < HOT_END < STATUS_PAGE < FLASH_END and APP_BASE % PAGE_BYTES == 0 and STATUS_PAGE % PAGE_BYTES == 0, \
    'flash map inconsistent: memory.x FLASH line vs the chip constants of flashmap.py'
assert STATUS_PAGE + PAGE_BYTES == CALIBRATION < FLASH_END, 'the calibration pages do not follow the status page'


def swd_writable(lo, hi, installer=False):
    """May an SWD script erase or write lo..hi (hi exclusive)? Page-aligned and inside APP_BASE..STATUS_PAGE (below the status page: the
    record page ends there); only boot_own_install (installer=True) also the original bootloader pages from FLASH_BASE. Never the status
    page, never the calibration pages, never the option bytes (CAL-LOCK D5)."""
    first = FLASH_BASE if installer else APP_BASE
    return first <= lo < hi <= STATUS_PAGE and lo % PAGE_BYTES == 0 and hi % PAGE_BYTES == 0


def rust_lit(v):
    """0x0807D000 -> '0x0807_D000' (the spelling of the Rust constants)."""
    h = f'{v:08X}'
    return f'0x{h[:4]}_{h[4:]}'


NAMES = ('FLASH_BASE', 'FLASH_END', 'PAGE_BYTES', 'APP_BASE', 'APP_MAX', 'STATUS_PAGE', 'HOT_END', 'CALIBRATION')

if __name__ == '__main__':
    a = sys.argv[1:]
    if a == ['--sh']:
        for n in NAMES:
            print(f'{n}={globals()[n]}')
    elif len(a) == 1 and a[0] in NAMES:
        print(f'0x{globals()[a[0]]:08x}')
    else:
        sys.exit(f'usage: flashmap.py --sh | {" | ".join(NAMES)}')
