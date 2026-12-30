#!/usr/bin/env python3
"""The GD32F303 flash map in one place. APP_BASE, APP_MAX come from the FLASH line of mcu/fw/memory.x and HOT_END (the end of the
zero-wait flash) from its `_fast_flash_end` statement; STATUS_PAGE = the end of the app region = APP_BASE + APP_MAX + RECORD_BYTES.
handover.rs takes the app base from the linker symbol __vector_table. flashmap_test.py holds the Rust copies of the calibration pages equal
and fails on any other spelling of the app base under mcu/ and toolchain/; the RAM loader and its page test their copies on their side.
Import: `import flashmap` (toolchain/flash on sys.path). Shell: `eval "$(python3 flashmap.py --sh)"` defines the decimal
variables FLASH_BASE FLASH_END PAGE_BYTES APP_BASE APP_MAX STATUS_PAGE HOT_END; `python3 flashmap.py NAME` prints one as 0x%08x."""
import os
import re
import sys
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
MEMORY_X = os.path.join(HERE, '..', '..', 'mcu', 'fw', 'memory.x')
BOOT_LINK_X = os.path.join(HERE, '..', '..', 'mcu', 'boot', 'link.x')

# GD32F303 internal flash start (the own bootloader, mcu/boot, sits at FLASH_BASE..APP_BASE)
FLASH_BASE = 0x08000000
FLASH_END = 0x08080000    # 512 KB part
PAGE_BYTES = 0x800        # erase page
# the own bootloader's app record (magic, length, CRC-32 + 1 word) closes the app region (mcu/boot
# layout.rs RECORD = APP_END - 16); the FLASH line ends at it, so the app can never link over it
RECORD_BYTES = 16
# the factory identity + calibration pages up to FLASH_END: never written by our code (the original
# app and flasher write them); ties: mcu/boot layout.rs CALIBRATION.start, scope-core fe.rs
# MASTER_ADDR (flashmap_test.py)
CALIBRATION = 0x0807D800
# where the app of the original firmware and the erase range of its bootloader start: the rigs of
# the simulation and the golden tests run on it. NOT the base of our app (that is APP_BASE)
ORIGINAL_APP_BASE = 0x0800C800
# the code of the known original bootloaders from FLASH_BASE on and its CRC-32 of each; ties:
# installer/ramloader/src/formats.rs ORIGINAL_CODE_BYTES, ORIGINAL_CODE_CRCS (flashmap_copies_test.py)
ORIGINAL_CODE_BYTES, ORIGINAL_CODE_CRCS = 0x8004, (0xD859BAE6, 0xDD1252DB)


def parse_memory_x(path=MEMORY_X, region='FLASH'):
    """(ORIGIN, LENGTH) of the statement of one memory region of a linker script; AssertionError when it is not exactly one."""
    text = open(path).read()
    m = re.findall(rf'^[ \t]*{region}[ \t]*:[ \t]*ORIGIN[ \t]*=[ \t]*(0x[0-9A-Fa-f_]+)[ \t]*,[ \t]*LENGTH[ \t]*=[ \t]*(0x[0-9A-Fa-f_]+)', text, re.M)
    assert len(m) == 1, f'{path}: expected exactly one `{region} : ORIGIN = .., LENGTH = ..` line, found {len(m)}'
    return int(m[0][0].replace('_', ''), 16), int(m[0][1].replace('_', ''), 16)


def parse_fast_flash_end(path=MEMORY_X):
    """The value of the `_fast_flash_end` statement of a linker script; AssertionError when it is not exactly one."""
    m = re.findall(r'^[ \t]*_fast_flash_end[ \t]*=[ \t]*(0x[0-9A-Fa-f]+)[ \t]*;', open(path).read(), re.M)
    assert len(m) == 1, f'{path}: expected exactly one `_fast_flash_end = 0x..;` line, found {len(m)}'
    return int(m[0], 16)


APP_BASE, APP_MAX = parse_memory_x()   # memory.x FLASH ORIGIN / LENGTH
# zero-wait flash ends here; slower above (stack_frames.sh, hot_calls.py, mcu_arch.sh check 6)
HOT_END = parse_fast_flash_end()
# the record, then the bootloader's status page (memory.x header)
STATUS_PAGE = APP_BASE + APP_MAX + RECORD_BYTES
# the longest bootloader = LENGTH of the boot linker script;
# installer/ramloader/src/bootwrite.rs BOOTLOADER_MAX must agree
BOOTLOADER_MAX = int(re.search(r'^ *FLASH : .*LENGTH = (0x[0-9A-Fa-f]+)', open(BOOT_LINK_X).read(), re.M)[1], 16)
assert BOOTLOADER_MAX <= APP_BASE - FLASH_BASE
assert FLASH_BASE < APP_BASE < HOT_END < STATUS_PAGE < FLASH_END and APP_BASE % PAGE_BYTES == 0 and STATUS_PAGE % PAGE_BYTES == 0, \
    'flash map inconsistent: memory.x FLASH line or _fast_flash_end vs the chip constants of flashmap.py'
assert STATUS_PAGE + PAGE_BYTES == CALIBRATION < FLASH_END, 'the calibration pages do not follow the status page'


def swd_writable(lo, hi, installer=False):
    """May an SWD script erase or write lo..hi (hi exclusive)? Page-aligned and inside APP_BASE..STATUS_PAGE (below the status page: the
    record page ends there); only boot_own_install (installer=True) also the original bootloader pages from FLASH_BASE. Never the status
    page, never the calibration pages, never the option bytes."""
    first = FLASH_BASE if installer else APP_BASE
    return first <= lo < hi <= STATUS_PAGE and lo % PAGE_BYTES == 0 and hi % PAGE_BYTES == 0


def is_original_bootloader(flash):
    """`flash` (bytes from FLASH_BASE on) starts with a known original bootloader. The bytes behind its code are not judged."""
    return len(flash) >= ORIGINAL_CODE_BYTES and zlib.crc32(flash[:ORIGINAL_CODE_BYTES]) in ORIGINAL_CODE_CRCS


def rust_const(path, name):
    """The value of `const NAME: u32` in the Rust file `path`: a hex literal, or the name of another such constant of the file."""
    m = re.search(rf'^(?:pub )?const {name}: u32 = (?:(0x[0-9A-Fa-f_]+)|([A-Z_]+));', open(path).read(), re.M)
    assert m, f'{path}: no `const {name}: u32 = 0x..;` and no name of another constant there'
    return int(m.group(1).replace('_', ''), 16) if m.group(1) else rust_const(path, m.group(2))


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
