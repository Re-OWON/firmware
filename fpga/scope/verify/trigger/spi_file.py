# The hits in mcu/testdata/trigger_spi.txt (format: its head) against the pause rule of the
# reference model beside this file. Its rests of more than SPI_LONGEST clocks are too long for the
# rows of that model.
# Reads the file, writes nothing. Exit 0 = all vectors agree, 1 = not, 2 = an argument was given.
# Run with python3 -I from the tree root; needs no amaranth.
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))   # -I drops the script dir
from ref_model import SETTLE, SpiPause, word             # noqa: E402

TXT = "mcu/testdata/trigger_spi.txt"


def read_vectors():
    """per vector: [pattern, mask, cfg], hit beats, runs (data, clock, clocks)]"""
    vectors = []
    for f in map(str.split, open(TXT)):
        if f[0] == "V":
            vectors.append(([int(x, 16) for x in f[3:6]], [], []))
        elif f[0] == "H":
            vectors[-1][1].append(int(f[1]))
        elif f[0] == "R":
            vectors[-1][2].append([int(x) for x in f[1:]])
    return vectors


def hits_of(row, runs):
    """the beats of the last samples of the matching frames"""
    pattern, mask, cfg = row
    n, taken, pause = (cfg & 63) + 1, 1 - (cfg >> 8 & 1), SpiPause(SETTLE)
    beat, before, found = 0, 1 - taken, []
    bits = None                          # the samples of the running frame
    for data, clock, clocks in runs:
        if clock == taken != before:
            if pause.edge(beat):
                bits = []
            if bits is not None:
                bits.append(data)
                if len(bits) == n:
                    if not (word(bits) ^ pattern) & mask:
                        found.append(beat)
                    bits = None
        beat, before = beat + clocks, clock
    return found


if __name__ == "__main__":
    if len(sys.argv) > 1:
        sys.exit(2)
    vectors = read_vectors()
    bad = [i for i, (row, hits, runs) in enumerate(vectors, 1) if hits_of(row, runs) != hits]
    if bad or not vectors:
        sys.exit("BAD %s: SpiPause does not give the hits of the vectors %s" % (TXT, bad))
    print("spi_file: %d vectors, hits as SpiPause gives them" % len(vectors))
