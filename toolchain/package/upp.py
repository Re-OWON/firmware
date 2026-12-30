#!/usr/bin/env python3
"""Unpack / repack OWON HDS200/HDS300 "UpgradePack" (.upp) firmware files.

Format (see ../docs/02-update-package.md):
  - whole file is obfuscated: plain = (enc - KEY[i % 8]) & 0xff
  - 0x00  u32 LE  CRC32 of plain[4:]
  - 0x04  version string, e.g. "V8.8.2"
  - 0x14  "UpgradePack"
  - 0x20  section table, 0x40 bytes per entry: u32 type, u32 offset, u32 size, u32 crc32
  - 0xa0  model tag, e.g. "HDS272S_1" or "HDS272SE_1" (HDS307S)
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

KEY = bytes.fromhex("949490a191899192")
TABLE = 0x20
ENTRY = 0x40
MODEL = 0xA0
MODEL_LEN = 0x28  # up to the first section at 0xc8
NAMES = ["fpga.bin", "mcu_app.bin"]
STOCK_APP_MAX = 460800      # 225 pages of 2 KB: the stock flasher erases the app region of its layout whatever the size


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


def stock_package(app):
    """Plain Scope.upp (before encode()) for the stock bootloader: no FPGA section, `app` as the app section.
    Refused: an empty app (the stock flasher erases the whole app region and writes nothing) and one larger than
    STOCK_APP_MAX (the flasher has no size check: it would write past the app region into the status page)."""
    if not app:
        raise ValueError("empty app section: the stock flasher would erase the whole app region and write nothing")
    if len(app) > STOCK_APP_MAX:
        raise ValueError(f"app section of {len(app)} B > {STOCK_APP_MAX} B: the stock flasher has no size check")
    data = MODEL + MODEL_LEN
    head = bytearray(data)
    struct.pack_into("6s", head, 0x04, b"V8.8.2")
    struct.pack_into("11s", head, 0x14, b"UpgradePack")
    struct.pack_into("<IIII", head, TABLE, 0, data, 0, 0)
    struct.pack_into("<IIII", head, TABLE + ENTRY, 1, data, len(app), zlib.crc32(app))
    struct.pack_into("10s", head, MODEL, b"HDS272SE_1")
    plain = bytes(head) + app
    return struct.pack("<I", zlib.crc32(plain[4:])) + plain[4:]


def cmd_info(a):
    """Header + section table as JSON; exit 1 when the header CRC fails = not an update package (decode() accepts any
    bytes, so a raw bitstream also "parses"; preflash_sta.sh tells package from raw image by this exit code)."""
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
        # the files are written (to look at a damaged package), but the exit code says it is none: preflash_sta.sh must not judge it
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
