#!/usr/bin/env python3
"""Damages the lane pads of a netlist of the LVDS chip: python3 -I netlist_damage.py lanes|bits NETLIST OUT
    lanes  lane_a2 and lane_a5 change places at the inputs of their pads
    bits   samples 1 and 2 change places at the outputs of the pad of lane_b3
Reads a netlist after synthesis (cells EG_LOGIC_IDDRx2) or one decoded from an image (cells EG_PHY_PAD with IDDRMODE
DDRX2), writes OUT. Exit code 0 = written, 1 = a pad is not there in either form, 2 = usage."""
import re
import sys

LANES, BITS_OF = ("lane_a2", "lane_a5"), "lane_b3"


def pads(text):
    """(start, end) of every 1:4 lane pad: cell name to the closing `);`"""
    for m in re.finditer(r"^[ ]*(EG_LOGIC_IDDRx2|EG_PHY_PAD)\b.*?\);[ ]*$", text, re.M | re.S):
        if m[1] == "EG_LOGIC_IDDRx2" or '.IDDRMODE("DDRX2")' in m[0]:
            yield m.span()


def pad_of(text, lane):
    found = [(a, b) for a, b in pads(text) if re.search(r"\.(d|ipad)\(\s*%s\s*\)" % lane, text[a:b])]
    if len(found) != 1:
        sys.exit("netlist_damage: %d lane pads on %s" % (len(found), lane))
    return found[0]


def lanes(text):
    first, second = LANES
    for lane, other in ((first, "\0"), (second, first), ("\0", second)):
        a, b = pad_of(text, lane)
        text = text[:a] + re.sub(r"(\.(?:d|ipad)\(\s*)%s(\s*\))" % lane, lambda m: m[1] + other + m[2], text[a:b]) + text[b:]
    return text


def bits(text):
    a, b = pad_of(text, BITS_OF)
    pad = text[a:b]
    outs = re.search(r"\.diq\(\{([^{}]*)\}\)", pad)
    if outs:
        q3, q2, q1, q0 = (n.strip() for n in outs[1].split(","))
        changed = pad[:outs.start(1)] + ", ".join((q3, q1, q2, q0)) + pad[outs.end(1):]
    else:
        changed = re.sub(r"\.q([12])\(", lambda m: ".q%d(" % (3 - int(m[1])), pad)
    if changed == pad:
        sys.exit("netlist_damage: the pad of %s has no outputs to exchange" % BITS_OF)
    return text[:a] + changed + text[b:]


def main(argv):
    if len(argv) != 3 or argv[0] not in ("lanes", "bits"):
        print(__doc__)
        return 2
    text = open(argv[1], encoding="utf-8").read()
    with open(argv[2], "w", encoding="utf-8") as f:
        f.write({"lanes": lanes, "bits": bits}[argv[0]](text))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
