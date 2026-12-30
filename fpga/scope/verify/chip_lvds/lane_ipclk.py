#!/usr/bin/env python3
"""Shows that no 1:4 lane pad of a built image takes its word clock from the clock switch IPCLKSWI.
    HDS_BOARD=hds2102_ls lane_ipclk.py FRAMES
Reads frames.bin of prjeagle.bitfile and the pins of the board; needs PRJEAGLE_DB (toolchain/prjeagle_env.sh). A lane is
an LVDS input with an IO register in the pad table; it has two legs. Wanted: the positive leg has IDDRMODE,DDRX2 and an
IO clock line at its switch ISCLKSWI, neither leg has a term of IPCLKSWI. Only the bits of the two legs are decoded:
decode_tile searches the whole tile for each bit without a term, and takes seconds per damaged copy there. In a good image every input of IPCLKSWI is then
set in a copy of every leg, and IDDRMODE is cleared in a copy of every lane; each copy must be a fault. Writes no file.
Exit code 0 = PASS, 1 = a lane is wrong or a damaged copy was missed, 2 = usage."""
import csv
import os
import re
import sys

LANE_COUNT = 16


def lane_balls(board):
    """the balls of the positive legs of the lanes"""
    table = board.pins.pad_table()
    rows = [(r["ball"], table[r["net"]]) for r in csv.DictReader(open(board.pins_csv))]
    return {ball for ball, pad in rows if pad["IOTYPE"].startswith("LVDS") and (pad["MODE"], pad["SRMODE"]) == ("IN", "ASYNC")}


def leg_entries(entries, k):
    """the numbers of the entries of a tile whose bits name the IO logic cells k and k + 1 or one of their clock switches"""
    legs = re.compile(r"IOL[%d%d]\.|CLKSWI[%d%d]," % (k, k + 1, k, k + 1))
    return [i for i, e in enumerate(entries) if any(legs.search(term) for term in e["data"].values())]


def lane_faults(terms, k):
    """what is wrong at the lane whose positive leg is the IO logic cell k"""
    out = []
    if "PROPERTY(IOL%d.IDDRMODE,DDRX2)" % k not in terms:
        out.append("no IDDRMODE,DDRX2")
    if not any(re.fullmatch(r"ARCVAL\(ISCLKSWI%d,IOGCLK\d\)" % k, t) for t in terms):
        out.append("no IO clock line at ISCLKSWI%d" % k)
    return out + sorted(t for t in terms if re.match(r"ARCVAL\(IPCLKSWI[%d%d]," % (k, k + 1), t))


def damaged_copies(tile_type, bits, k):
    """(term, bits of the tile) of every damaged copy of one lane"""
    for term, entries in sorted(tile_type.or_bits.items()):
        switch = re.match(r"ARCVAL\(IPCLKSWI[%d%d]," % (k, k + 1), term)
        if switch or term == "PROPERTY(IOL%d.IDDRMODE,DDRX2)" % k:
            yield term, [int(bool(switch)) if i in entries else b for i, b in enumerate(bits)]


def main():
    if len(sys.argv) != 2 or sys.argv[1].startswith("-") or not os.environ.get("PRJEAGLE_DB"):
        print(__doc__)
        return 2
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../.."))
    from boards import BOARD, NAME
    from boards.lvds_pads import pad_bits
    from prjeagle import chipdb, unpack_ref
    from prjeagle.padtable import SIDE_XY
    image = open(sys.argv[1], "rb").read()
    db = chipdb.Database(os.environ["PRJEAGLE_DB"])
    positions = unpack_ref.tile_bit_positions(db, chipdb.DEFAULT_LAYOUT)
    balls = lane_balls(BOARD)
    lanes = faults = tried = missed = 0
    for ball, _, x, y, k in pad_bits.sites(BOARD, SIDE_XY):
        if ball not in balls:   # no lane, or the second leg, which is judged with the first
            continue
        tile = pad_bits.site_bits(db, positions, x, y, k)[0]
        entries = db.bits[db.tiles[tile]["type"]]
        legs = leg_entries(entries, k)
        tile_type = unpack_ref.TileType(tile, [entries[i] for i in legs])
        value = {i: pad_bits.bit_value(image, (None, None, f, p)) for i, f, p in positions[tile]}
        bits = [value.get(i, 0) for i in legs]
        terms, unexplained, _ = unpack_ref.decode_tile(tile_type, bits)
        wrong = lane_faults(terms, k) + ["%d bits without a term" % len(unexplained)] * bool(unexplained)
        lanes += 1
        faults += bool(wrong)
        clocks = " ".join(sorted(t for t in terms if re.match(r"ARCVAL\(I[SP]CLKSWI[%d%d]," % (k, k + 1), t)))
        print("%-3s %s IOL%d and IOL%d: %s %s" % (ball, tile, k, k + 1, clocks, "FAULT: " + ", ".join(wrong) if wrong else "ok"))
        for term, damaged in () if wrong else damaged_copies(tile_type, bits, k):
            tried += 1
            if not lane_faults(unpack_ref.decode_tile(tile_type, damaged)[0], k):
                missed += 1
                print("    MISSED: the copy with %s changed" % term)
    good = lanes == LANE_COUNT and not faults and not missed and tried
    print("LANE_IPCLK %s board %s: %d lanes, %d with a fault, %d damaged copies, %d missed"
          % ("PASS" if good else "FAIL", NAME, lanes, faults, tried, missed))
    return 0 if good else 1


if __name__ == "__main__":
    sys.exit(main())
