#!/usr/bin/env python3
"""What the packaging tools check before an image goes into a container, and the container of the stock bootloader. A library.

`check_vectors`, `check_fpga` and `check_bitstream` judge an app and an FPGA image, `fpga_of` reads the FPGA image of a bundle. `stock_package` builds
Scope.upp from literals; no vendor file is read. The release file REOWON.UPP is update_file.py; release.py writes it."""
import json
import os
import struct
import sys
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(HERE, '..', 'flash'))
sys.path.insert(0, os.path.join(HERE, '..', '..', 'installer', 'common'))
import upp  # noqa: E402
from flashmap import APP_BASE  # noqa: E402
from update_file import Fpga  # noqa: E402

PAGE, SLOT_A_END, SLOT_B_LENGTH = 0x100, 0xC0000, 0x100000      # configuration flash (mcu/fpgamap/src/image.rs)
STOCK_APP_MAX = 460800      # 225 pages of 2 KB: the stock flasher erases the app region of its layout whatever the size


def stock_package(app):
    """Plain Scope.upp (before upp.encode) for the stock bootloader: no FPGA section, `app` as the app section.
    Refused: an empty app (the stock flasher erases the whole app region and writes nothing) and one larger than
    STOCK_APP_MAX (the flasher has no size check: it would write past the app region into the status page)."""
    if not app:
        raise ValueError("empty app section: the stock flasher would erase the whole app region and write nothing")
    if len(app) > STOCK_APP_MAX:
        raise ValueError(f"app section of {len(app)} B > {STOCK_APP_MAX} B: the stock flasher has no size check")
    data = upp.MODEL + upp.MODEL_LEN
    head = bytearray(data)
    struct.pack_into("6s", head, 0x04, b"V8.8.2")
    struct.pack_into("11s", head, 0x14, b"UpgradePack")
    struct.pack_into("<IIII", head, upp.TABLE, 0, data, 0, 0)
    struct.pack_into("<IIII", head, upp.TABLE + upp.ENTRY, 1, data, len(app), zlib.crc32(app))
    struct.pack_into("10s", head, upp.MODEL, b"HDS272SE_1")
    plain = bytes(head) + app
    return struct.pack("<I", zlib.crc32(plain[4:])) + plain[4:]


def check_vectors(app):
    sp, reset = struct.unpack("<II", app[:8])
    assert 0x20000000 < sp <= 0x20010000 and APP_BASE < reset < APP_BASE + len(app) and reset & 1, "vector table not at APP_BASE (memory.x FLASH ORIGIN)"
    return reset


def check_fpga(fpga, app_ids):
    """What the app checks before it writes slot A (mcu/files/src/fpga_update.rs); `app_ids` = (image id, map revision)
    the app is compiled for."""
    assert tuple(fpga[1:]) == tuple(app_ids), (
        "the app is compiled for FPGA image id %04x map_rev %d, the image is id %04x map_rev %d" % (*app_ids, *fpga[1:]))
    check_bitstream(fpga.image, SLOT_A_END, "slot A")


def check_bitstream(image, room, slot):
    """What the RAM loader asks of an image for `slot` with `room` bytes (installer/ramloader/src/fpga_image.rs is_own_image)."""
    head = image[:0x40]
    assert PAGE < len(image) <= room, f"FPGA image of {len(image)} B does not fit {slot}"
    assert head[0x20:0x24] == b"\xCC\x55\xAA\x33" and head[0x38:0x3C] == b"\xC3\0\0\x06" and head[0x3F] & 1, "no bitstream with a multiboot trigger"


def fpga_of(bundle, elf):
    """The FPGA image of a bundle (bundle_build.py), refused when the app is compiled for another image."""
    import bundle_build
    manifest = json.load(open(os.path.join(bundle, "manifest.json")))
    fpga = Fpga(open(os.path.join(bundle, "fpga.bin"), "rb").read(), int(manifest["image_id"], 16), manifest["map_rev"])
    assert "%08x" % zlib.crc32(fpga.image) == manifest["fpga"]["crc32"], "fpga.bin is not the image of the manifest"
    check_fpga(fpga, bundle_build.elf_regs(elf))
    return fpga
