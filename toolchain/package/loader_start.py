#!/usr/bin/env python3
"""The app section of our Scope.upp: a start code, then the RAM loader. The original bootloader writes the section to ORIGINAL_APP_BASE and
jumps to it at every power-on; the start code puts the loader at its link address in the RAM and branches into it.
Imported by release_pack.py; reads and writes nothing."""
import os
import struct
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "flash"))
from boot_own_images import LOADER_LINK, LOADER_MAX  # noqa: E402
from flashmap import ORIGINAL_APP_BASE  # noqa: E402

APP_BYTES = 0x10000                                # the section; behind the loader it is 0xFF, the erased state of the flash

# Two vectors, the code (two instructions a word, the first in the low half), its constants. The bootloader may enter it with interrupts on, and
# their handlers use the RAM the image goes to: they are off before the first write. It uses no stack and writes no flash. The image has to be
# a multiple of 4 bytes long. The link address and the entry are not judged on their own: the CRC-32 covers the header.
# r0 image in the flash, r1 link address, r4 offset, r5 CRC, r6 length
START_CODE = (
    LOADER_LINK,             # stack pointer: the stack of the loader ends where its image begins
    ORIGINAL_APP_BASE + 8 + 1,   # reset: the next word, in Thumb state
    0xA01DB672,              # cpsid i                    adr r0, image
    0xE8904917,              # ldr r1, [link address]     ldmia.w r0, {r2, r3, r4, r6}: magic, format, link address
    0x4F17005C,              #   (second half)            ldr r7, [magic]
    0xD12542BA,              # cmp r2, r7                 bne fail
    0x42BB4F16,              # ldr r7, [format]           cmp r3, r7
    0x428CD122,              # bne fail                   cmp r4, r1: linked for this address
    0x6906D120,              # bne fail                   ldr r6, [r0, #16]: length
    0x4FC0F5B6,              # cmp.w r6, #LOADER_MAX
    0x4B13D81C,              # bhi fail                   ldr r3, [polynomial]
    0x43E52400,              # movs r4, #0                mvns r5, r4
    0x510A5902,              # word: ldr r2, [r0, r4]     str r2, [r1, r4]
    0x2C1C590A,              # ldr r2, [r1, r4]           cmp r4, #28: the CRC is over what the RAM holds,
    0x4055BF18,              # it ne                      eorne r5, r2: with its own word read as zero
    0x086D2720,              # movs r7, #32               bit: lsrs r5, r5, #1
    0x405DBF28,              # it cs                      eorcs r5, r3
    0xD1FA3F01,              # subs r7, #1                bne bit
    0x42B43404,              # adds r4, #4                cmp r4, r6
    0x43EDD3F0,              # blo word                   mvns r5, r5
    0x429569C2,              # ldr r2, [r0, #28]          cmp r5, r2
    0x68C2D106,              # bne fail                   ldr r2, [r0, #12]: entry offset, with the Thumb bit
    0xF3BF1889,              # adds r1, r1, r2            dsb
    0xF3BF8F4F,              #   (second half)            isb
    0x47088F6F,              #   (second half)            bx r1
    0x21024805,              # fail: ldr r0, [port A]     movs r1, #2 (PA1)
    0xE7FE6001,              # str r1, [r0]: power off    b . (a charger or the held power key keeps the chip on)
    LOADER_LINK,             # link address
    0xD2444C52,              # magic of the image header
    0x00200001,              # its format 1 and header length 32
    0xEDB88320,              # CRC-32 polynomial, reflected
    0x40010814,              # GPIOA BC: a 1 clears the output
)
# The offset of the loader image in the app section; installer/common/rl_restore.js has a copy (flashmap_copies_test.py).
START_CODE_BYTES = 4 * len(START_CODE)


def app_section(image):
    """The app section with the loader `image`. ValueError for a length the start code refuses: the scope would hold no program that runs."""
    if len(image) % 4 or not 0 < len(image) <= LOADER_MAX:
        raise ValueError(f"a loader image of {len(image)} B: the start code takes a multiple of 4 up to {LOADER_MAX}")
    return (struct.pack(f"<{len(START_CODE)}I", *START_CODE) + image).ljust(APP_BYTES, b"\xFF")
