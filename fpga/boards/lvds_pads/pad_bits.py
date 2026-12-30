#!/usr/bin/env python3
"""Compares the configuration bits of the IO sites of a board's pins (HDS_BOARD) between two images.
    HDS_BOARD=lvds_pads pad_bits.py FRAMES REFERENCE_FRAMES
Reads two frames.bin of prjeagle.unpack and the pin list of the board; needs PRJEAGLE_DB (toolchain/prjeagle_env.sh).
A site is every bit whose meaning in the chip database names the IO logic cell of the pad; an LVDS pair has two sites.
Prints one row per site and one line per differing bit, with the other cells of the tile that can set the bit too: such a
bit also differs when only that neighbour is set up differently. Exit code 0 = no bit differs, 1 = a bit differs, 2 = usage."""
import csv
import os
import re
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "../.."))
from boards import BOARD  # noqa: E402
from prjeagle import chipdb, unpack_ref  # noqa: E402
from prjeagle.padtable import SIDE_XY  # noqa: E402


def sites():
    """(label, x, y, index of the IO logic cell) of every pin; the second leg of a pair is the next cell of the tile"""
    table = BOARD.pins.pad_table()
    for r in csv.DictReader(open(BOARD.pins_csv)):
        side, n, letter = re.fullmatch(r"P([LRTB])(\d+)([A-D])", r["pad"]).groups()
        x, y = SIDE_XY[side.lower()](int(n))
        k = "ABCD".index(letter)
        yield r["ball"], x, y, k
        if table[r["net"]]["IOTYPE"].startswith("LVDS"):
            yield r["ball"] + " second leg", x, y, k + 1


def site_bits(db, positions, x, y, k):
    """(tile name, [(bit name, other cells that set it, frame, bit in the frame)]) of one IO logic cell"""
    token = "IOL%d." % k
    for tile, t in db.tiles.items():
        if (t["x"], t["y"]) != (x, y) or not t["type"].startswith("iol"):
            continue
        entries = db.bits[t["type"]]
        cells = [set(re.findall(r"IOL\d\.", " ".join(e["data"].values()))) for e in entries]
        bits = [(entries[i]["name"], sorted(c[:-1] for c in cells[i] - {token}), f, p)
                for i, f, p in positions[tile] if token in cells[i]]
        if bits:
            return tile, bits
    raise SystemExit("pad_bits: no tile with %s at x%dy%d" % (token, x, y))


def main():
    if len(sys.argv) != 3 or not os.environ.get("PRJEAGLE_DB"):
        print(__doc__)
        return 2
    images = [open(p, "rb").read() for p in sys.argv[1:]]
    if len(images[0]) != len(images[1]):
        raise SystemExit("pad_bits: the images have %d and %d bytes" % (len(images[0]), len(images[1])))
    db = chipdb.Database(os.environ["PRJEAGLE_DB"])
    positions = unpack_ref.tile_bit_positions(db, chipdb.DEFAULT_LAYOUT)
    differing = 0
    for label, x, y, k in sites():
        tile, bits = site_bits(db, positions, x, y, k)
        rows = []
        for name, others, f, p in bits:
            ours, ref = (image[f * (chipdb.FRAME_BITS // 8) + p // 8] >> (7 - p % 8) & 1 for image in images)
            rows.append((name, ours, ref, others))
        diff = [r for r in rows if r[1] != r[2]]
        differing += len(diff)
        print("%-14s %s IOL%d: %d bits, %d set in the reference, %d differ"
              % (label, tile, k, len(rows), sum(r[2] for r in rows), len(diff)))
        for name, ours, ref, others in diff:
            print("    %s: ours %d, reference %d%s" % (name, ours, ref, others and ", also set by " + " ".join(others) or ""))
    print("PAD_BITS %s" % ("PASS" if not differing else "FAIL %d bits" % differing))
    return 1 if differing else 0


if __name__ == "__main__":
    sys.exit(main())
