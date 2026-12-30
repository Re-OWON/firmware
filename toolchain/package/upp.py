#!/usr/bin/env python3
"""Unpack / repack OWON HDS200/HDS300 "UpgradePack" (.upp) firmware files.

Format:
  - whole file is obfuscated: plain = (enc - KEY[i % 8]) & 0xff
  - 0x00  u32 LE  CRC32 of plain[4:]
  - 0x04  version string, e.g. "V8.8.2"
  - 0x14  "UpgradePack"
  - 0x20  section table, 0x40 bytes per entry: u32 type, u32 offset, u32 size, u32 crc32
  - 0xa0  model tag, e.g. "HDS272S_1" or "HDS272SE_1" (HDS307S); BOARDS has all
  - 0xc8  section data (FPGA bitstream, then MCU app)

Usage:
  upp.py unpack Scope.upp outdir/
  upp.py pack   outdir/ new.upp [--model TAG]
  upp.py info   Scope.upp
"""
import argparse
import json
import os
import struct
import sys
import zlib

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "flash"))
import board_tags  # noqa: E402

KEY = bytes.fromhex("949490a191899192")
TABLE = 0x20
ENTRY = 0x40
MODEL = 0xA0
MODEL_LEN = 0x28  # up to the first section at 0xc8
NAMES = ["fpga.bin", "mcu_app.bin"]
STOCK_APP_MAX = 460800      # 225 pages of 2 KB: the stock flasher erases the app region of its layout whatever the size
# Board of BOARDS -> the version text of its Scope.upp. The original bootloader takes a file whose first number is that of the scope and whose other
# two are not lower than those of the scope: the last version the vendor gave out for the board.
UPDATE_VERSIONS = {"parallel": "V8.8.2", "hds2102_ls": "V4.7.1", "hds2202_ls": "V2.5.1"}
# The boards of BOARDS for which a release holds a Scope.upp of ours: none today. A board comes in here when these conditions hold:
#  1 the RAM loader has a recorded run on a scope of that board: `tried: true` in MODELS of installer/common/rl_stock.js. scope_upp_boards asks for it;
#  2 row UPP-RESCUE-PIN is done: a new loader image with its pin, and one read run of it on a scope. It is open, so "parallel" is not here either;
#  3 the job `publish` of check.yml uploads the files of `loader_packages` in manifest.json too: today it takes `files` alone.
SCOPE_UPP_BOARDS = ()


def decode(buf):
    return bytes((b - KEY[i % 8]) & 0xFF for i, b in enumerate(buf))


def encode(buf):
    return bytes((b + KEY[i % 8]) & 0xFF for i, b in enumerate(buf))


def cstr(b):
    return b.split(b"\0", 1)[0].decode("ascii", "replace")


def parse(plain):
    hdr = {
        "crc32": struct.unpack_from("<I", plain, 0)[0],
        "crc32_ok": struct.unpack_from("<I", plain, 0)[0] == zlib.crc32(plain[4:]),
        "version": cstr(plain[4:0x14]),
        "magic": cstr(plain[0x14:0x20]),
        "model": cstr(plain[MODEL:MODEL + MODEL_LEN]),
        "sections": [],
    }
    for slot, off in enumerate(range(TABLE, MODEL, ENTRY)):
        typ, s_off, s_size, s_crc = struct.unpack_from("<IIII", plain, off)
        if typ == 0 and s_size == 0:
            continue        # unused entry; a package without an FPGA image has it before the app
        data = plain[s_off:s_off + s_size]
        hdr["sections"].append({
            "slot": slot, "type": typ, "offset": s_off, "size": s_size,
            "crc32": s_crc, "crc32_ok": zlib.crc32(data) == s_crc,
        })
    return hdr


def update_version(tag, table=None):
    """The version text of the Scope.upp for the scopes with the model tag `tag`. `table`: BOARDS (board_tags.py). ValueError: a tag that no board
    has, or a version whose first number is not the one of the tag (each scope with it would refuse the file)."""
    table = board_tags.boards() if table is None else table
    board = next((name for name, tags in table.items() if tag in tags), None)
    if board not in UPDATE_VERSIONS:
        raise ValueError(f"model tag {tag!r}: no board with a Scope.upp has it")
    version = UPDATE_VERSIONS[board]
    if not version.startswith(f"V{table[board][tag]}."):
        raise ValueError(f"version {version} for the model tag {tag}: its scopes take V{table[board][tag]} only")
    return version


def scope_upp_boards():
    """SCOPE_UPP_BOARDS; ValueError for a board there on whose scopes the loader never ran: the update would leave them with a loader that may not start."""
    for board in SCOPE_UPP_BOARDS:
        if not board_tags.tried_tags().intersection(board_tags.boards().get(board, ())):
            raise ValueError(f"SCOPE_UPP_BOARDS names the board {board}, and no model of it is `tried` in rl_stock.js")
    return SCOPE_UPP_BOARDS


def board_packages(app, board):
    """Model tag -> plain Scope.upp with `app`, one for each tag of a board of BOARDS: the original bootloader takes the file with its own tag only."""
    table = board_tags.boards()
    if board not in table:
        raise ValueError(f"board {board!r}: not in BOARDS")
    return {tag: stock_package(app, tag) for tag in table[board]}


def stock_package(app, tag="HDS272SE_1", table=None):
    """Plain Scope.upp (before encode()) for the stock bootloader of the scopes with the model tag `tag` (default: the HDS307S): no FPGA section,
    `app` as the app section. `table`, and the refusals of a tag: update_version.
    Refused: an empty app (the stock flasher erases the whole app region and writes nothing) and one larger than
    STOCK_APP_MAX (the flasher has no size check: it would write past the app region into the status page)."""
    if not app:
        raise ValueError("empty app section: the stock flasher would erase the whole app region and write nothing")
    if len(app) > STOCK_APP_MAX:
        raise ValueError(f"app section of {len(app)} B > {STOCK_APP_MAX} B: the stock flasher has no size check")
    version = update_version(tag, table).encode("ascii")
    data = MODEL + MODEL_LEN
    head = bytearray(data)
    struct.pack_into(f"{len(version)}s", head, 0x04, version)
    struct.pack_into("11s", head, 0x14, b"UpgradePack")
    struct.pack_into("<IIII", head, TABLE, 0, data, 0, 0)
    struct.pack_into("<IIII", head, TABLE + ENTRY, 1, data, len(app), zlib.crc32(app))
    struct.pack_into(f"{len(tag)}s", head, MODEL, tag.encode("ascii"))
    plain = bytes(head) + app
    return struct.pack("<I", zlib.crc32(plain[4:])) + plain[4:]


def cmd_info(a):
    """Header + section table as JSON; exit 1 when the header CRC fails = not an update package (decode() accepts any
    bytes, so a raw bitstream also "parses"; the timing gate tells package from raw image by this exit code)."""
    plain = decode(open(a.upp, "rb").read())
    hdr = parse(plain)
    print(json.dumps(hdr, indent=2))
    if not hdr["crc32_ok"]:
        sys.exit("upp.py info: header CRC mismatch: not an update package")


def cmd_unpack(a):
    plain = decode(open(a.upp, "rb").read())
    hdr = parse(plain)
    os.makedirs(a.outdir, exist_ok=True)
    open(os.path.join(a.outdir, "decoded.bin"), "wb").write(plain)
    open(os.path.join(a.outdir, "header.bin"), "wb").write(plain[:hdr["sections"][0]["offset"]])
    for s in hdr["sections"]:
        name = NAMES[s["slot"]]
        s["file"] = name
        open(os.path.join(a.outdir, name), "wb").write(plain[s["offset"]:s["offset"] + s["size"]])
    json.dump(hdr, open(os.path.join(a.outdir, "header.json"), "w"), indent=2)
    print(json.dumps(hdr, indent=2))
    if not hdr["crc32_ok"] or not all(s["crc32_ok"] for s in hdr["sections"]):
        # the files are written (to look at a damaged package), but the exit code says it is none: the timing gate must not judge it
        sys.exit("upp.py unpack: WARNING: CRC mismatch (header or section): not a good update package")


def cmd_pack(a):
    hdr = json.load(open(os.path.join(a.indir, "header.json")))
    head = bytearray(open(os.path.join(a.indir, "header.bin"), "rb").read())
    if a.model:
        tag = a.model.encode("ascii")
        if len(tag) >= MODEL_LEN:
            sys.exit("model tag too long")
        head[MODEL:MODEL + MODEL_LEN] = tag + b"\0" * (MODEL_LEN - len(tag))
    body = bytearray()
    pos = len(head)
    for i, s in enumerate(hdr["sections"]):     # a header.json of an older unpack has no slot
        data = open(os.path.join(a.indir, s["file"]), "rb").read()
        struct.pack_into("<IIII", head, TABLE + s.get("slot", i) * ENTRY, s["type"], pos, len(data), zlib.crc32(data))
        body += data
        pos += len(data)
    plain = head + body
    struct.pack_into("<I", plain, 0, zlib.crc32(bytes(plain[4:])))
    open(a.out, "wb").write(encode(bytes(plain)))
    print("wrote", a.out, len(plain), "bytes")


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sp = p.add_subparsers(dest="cmd", required=True)
    s = sp.add_parser("info"); s.add_argument("upp"); s.set_defaults(f=cmd_info)
    s = sp.add_parser("unpack"); s.add_argument("upp"); s.add_argument("outdir"); s.set_defaults(f=cmd_unpack)
    s = sp.add_parser("pack"); s.add_argument("indir"); s.add_argument("out")
    s.add_argument("--model", help="override model tag, e.g. HDS272SE_1"); s.set_defaults(f=cmd_pack)
    a = p.parse_args()
    a.f(a)


if __name__ == "__main__":
    main()
