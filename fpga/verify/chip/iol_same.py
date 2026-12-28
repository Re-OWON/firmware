# Compares the IO tile parameters (terms PROPERTY(IOL..): pad electrical keys, output mux, IO
# register modes) of two term lists; they come from the pin list and the netlist, not from the seed.
# Reads two term lists of the bitgen (decoded.json directly in a run directory). The decode of
# fpga.bin (same name, in tiles/ below it) has no PULLUP term: a lost pull-up is not seen in it.
#   python3 -I iol_same.py A_JSON B_JSON
# Prints the counts and the first 8 tiles that differ, writes no file; last line IOL_SAME PASS or
# IOL_SAME FAIL. Exit 0 = equal, 1 = different or an input is not readable, 2 = wrong arguments.
import json
import sys


def iol_terms(path):
    """tile name -> sorted IOL terms of the IO tiles; ValueError if the file is no term list"""
    try:
        with open(path, encoding="utf-8") as file:
            tiles = {name: sorted(term for term in tile["terms"] if term.startswith("PROPERTY(IOL"))
                     for name, tile in json.load(file).items() if tile["type"].startswith("iol_")}
    except (OSError, ValueError, KeyError, TypeError, AttributeError) as error:
        raise ValueError(f"{path} is no term list: {type(error).__name__} {error}") from error
    if not any(tiles.values()):
        raise ValueError(f"{path} has no IOL term")
    return tiles


def main(argv):
    if len(argv) != 2 or any(arg.startswith("-") for arg in argv):
        print("usage: iol_same.py A_JSON B_JSON", file=sys.stderr)
        return 2
    try:
        a, b = map(iol_terms, argv)
    except ValueError as error:
        print(error)
        print("IOL_SAME FAIL")
        return 1
    diff = [tile for tile in sorted(a.keys() | b.keys()) if a.get(tile) != b.get(tile)]
    print(f"IOL tiles {len(a)} / {len(b)}, terms {sum(map(len, a.values()))} / {sum(map(len, b.values()))}, "
          f"differing tiles {len(diff)}")
    for tile in diff[:8]:
        in_a, in_b = set(a.get(tile, [])), set(b.get(tile, []))
        print(tile, "only A:", sorted(in_a - in_b)[:6], "only B:", sorted(in_b - in_a)[:6])
    print("IOL_SAME FAIL" if diff else "IOL_SAME PASS")
    return 1 if diff else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
