"""The container of the update file REOWON.UPP and the definition of its layout: `build` writes it, `parse` reads it back. The other
reader is parseUpdateFile of toolchain/flash/rl_session.js; the page test compares the two. A library: it opens no file."""
import os
import re
import struct
import sys
import zlib
from collections import namedtuple

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "flash"))
from flashmap import APP_BASE  # noqa: E402

MAGIC, VERSION = b"REOWONUP", 1
FIELDS = struct.Struct("<8sI20sIIIIIHH")    # every header field before the header's own CRC-32
HEADER = FIELDS.size + 4
Fpga = namedtuple("Fpga", "image image_id map_rev")
Package = namedtuple("Package", "commit load_address app fpga")     # fpga: Fpga or None


def build(app, commit, load_address=APP_BASE, fpga=None):
    """The file: header, app image, FPGA image. `commit` = 40 hex digits, `fpga` = Fpga or None."""
    assert re.fullmatch(r"[0-9a-f]{40}", commit), f"commit {commit!r} is not a full hash"
    assert app and (fpga is None or fpga.image), "empty image"
    image, image_id, map_rev = fpga or (b"", 0, 0)
    head = FIELDS.pack(MAGIC, VERSION, bytes.fromhex(commit), load_address, len(app), zlib.crc32(app),
                       len(image), zlib.crc32(image), image_id, map_rev)
    return head + struct.pack("<I", zlib.crc32(head)) + app + image


def parse(blob):
    """Package of a file made by `build`; ValueError on anything else."""
    if len(blob) < HEADER:
        raise ValueError("shorter than a header")
    magic, version, commit, load_address, app_len, app_crc, fpga_len, fpga_crc, image_id, map_rev = FIELDS.unpack_from(blob)
    if (magic, version) != (MAGIC, VERSION):
        raise ValueError("no update file of version %d" % VERSION)
    if struct.unpack_from("<I", blob, FIELDS.size)[0] != zlib.crc32(blob[:FIELDS.size]):
        raise ValueError("header CRC")
    if len(blob) != HEADER + app_len + fpga_len:
        raise ValueError("file length")
    app, image = blob[HEADER:HEADER + app_len], blob[HEADER + app_len:]
    if zlib.crc32(app) != app_crc or zlib.crc32(image) != fpga_crc:
        raise ValueError("image CRC")
    return Package(commit.hex(), load_address, app, Fpga(image, image_id, map_rev) if fpga_len else None)
