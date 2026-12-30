#!/usr/bin/env python3
"""Compares the configuration bits of the IO sites of a board's pins (HDS_BOARD) between a built image and the reference.
    HDS_BOARD=lvds_pads pad_bits.py FRAMES REFERENCE_FRAMES
    pad_bits.py --check-reference REFERENCE_FRAMES
Reads two frames.bin of prjeagle.bitfile (build.sh says how to make the reference) and the pin list of the board; needs
PRJEAGLE_DB (toolchain/prjeagle_env.sh). A site is every bit whose meaning in the chip database names the IO logic cell of
the pad or one of its clock switches; an LVDS pair has two sites. Prints one row per site and one line per differing bit.
Three differences count as explained: a clock switch names another global IO clock line than the reference (router's choice);
the reset mode SRMODE of a pad that has no IO register in either image (it changes nothing at the ball); the output register
of the DAC data pads (dac_register_bits), which must be there. Without a fault every compared bit is flipped once in the
built image; each flip must be a fault, except one that only makes one of the first two differences (counted apart). The
copies of register_copies must be faults too.
Exit code 0 = no unexplained bit, 1 = a bit differs or a flip was missed, 2 = usage or a wrong reference."""
import csv
import hashlib
import os
import re
import sys

REFERENCE_SHA256 = "32a44a74ea2c325a6dc5f4abb73cd79d175025b56229a8230aaade23fb48910e"   # frames.bin of 6B9C037A
FRAME_BYTES = 488        # one configuration frame, 3904 bits
CLOCK_SWITCHES = ("ISCLKSWI", "IPCLKSWI", "OSCLKSWI", "OPCLKSWI")
REGISTER_TERMS = ("DFFMODE,", "DDRMODE,", "CLKSWI")   # a set bit with one of them = the pad uses an IO register,
DAC_DATA = re.compile(r"dac_d\d+")   # the DAC data pads by their name in the pin list, 14 on a board with a DAC
IDLE_LATCH = "TO_DFFMODE,LATCH"   # but not this one: 18 pads of the chip have it in every design, used or not


def check_reference(data):
    """refuses any file but the frames of the reference image; returns its sha256"""
    sha = hashlib.sha256(data).hexdigest()
    if sha != REFERENCE_SHA256:
        print("pad_bits: REFUSED, the reference has sha256 %s, frames.bin of 6B9C037A has %s" % (sha, REFERENCE_SHA256))
        raise SystemExit(2)
    return sha


def sites(board, side_xy):
    """(label, net, x, y, index of the IO logic cell) of every pin; the second leg of a pair is the next cell of the tile"""
    table = board.pins.pad_table()
    for r in csv.DictReader(open(board.pins_csv)):
        side, n, letter = re.fullmatch(r"P([LRTB])(\d+)([A-D])", r["pad"]).groups()
        x, y = side_xy[side.lower()](int(n))
        k = "ABCD".index(letter)
        yield r["ball"], r["net"], x, y, k
        if table[r["net"]]["IOTYPE"].startswith("LVDS"):
            yield r["ball"] + " second leg", r["net"], x, y, k + 1


def site_bits(db, positions, x, y, k):
    """(tile name, [(terms of the bit, bit name, frame, bit in the frame)]) of one IO logic cell with its clock switches"""
    tokens = ["IOL%d." % k] + ["(%s%d," % (s, k) for s in CLOCK_SWITCHES]
    for tile, t in db.tiles.items():
        if (t["x"], t["y"]) != (x, y) or not t["type"].startswith("iol"):
            continue
        entries = db.bits[t["type"]]
        terms = [" ".join(e["data"].values()) for e in entries]
        bits = [(terms[i], entries[i]["name"], f, p) for i, f, p in positions[tile] if any(t in terms[i] for t in tokens)]
        if bits:
            return tile, bits
    raise SystemExit("pad_bits: no tile with IOL%d at x%dy%d" % (k, x, y))


def switch_input(switch, bits, image):
    """the input that a clock switch selects: the one whose set of bits is exactly the set bits of the switch; "" = none
    set, None = no such input"""
    own = [b for b in bits if "(%s," % switch in b[0]]
    on = {b[1] for b in own if bit_value(image, b)}
    masks = {}
    for b in own:
        for source in re.findall(r"\(%s,(\w+)\)" % switch, b[0]):
            masks.setdefault(source, set()).add(b[1])
    return next((s for s, m in masks.items() if m == on), None) if on else ""


def bit_value(image, bit):
    _, _, f, p = bit
    return image[f * FRAME_BYTES + p // 8] >> (7 - p % 8) & 1


def idle_reset_bits(k, bits, images):
    """the bits of the reset mode of a pad that uses no IO register in any of the images"""
    register = [b for b in bits if any(t in b[0] for t in REGISTER_TERMS) and IDLE_LATCH not in b[0]]
    if any(bit_value(image, b) for b in register for image in images):
        return []
    return [b for b in bits if b[0] == "PROPERTY(IOL%d.SRMODE,ASYNC)" % k]


def register_names(k):
    """the bits that the flow sets for EG_LOGIC_ODDR in the IO logic cell k: output register for both clock edges, its reset,
    its clock from the clock input of the tile that this cell can take"""
    return {"MC1_DO_SEL_%d" % (2 * k + 1), "MC1_LATCHMD_N_%d" % (3 * k + 1), "MC1_OCK_IOCLK_%d" % (3 * k),
            "MC1_OUTRST_EN_%d" % k, "MC1_OX2_%d" % k}


def dac_register_bits(net, k, bits):
    """the bits that must be set in the built image and clear in the reference. The reference drives the DAC data pads
    without a register. The design has an ODDR there, with the same word for both edges and the clock of dac_clk (Pads in
    fpga/scope/pads.py); the register of dac_clk itself is in both images and gets no exception"""
    return [b for b in bits if b[1] in register_names(k)] if DAC_DATA.fullmatch(net) else []


def compare(all_sites, ours, reference, report):
    """(differing bits without a reason, differing bits with one)"""
    faults = explained = 0
    for label, tile, k, bits, dac_register in all_sites:
        inputs = {s: (switch_input(s, bits, ours), switch_input(s, bits, reference))
                  for s in ["%s%d" % (s, k) for s in CLOCK_SWITCHES]}
        idle_reset = idle_reset_bits(k, bits, (ours, reference))
        lines = []
        for b in bits:
            a, r = bit_value(ours, b), bit_value(reference, b)
            if b in dac_register and (a, r) == (1, 0):
                explained += 1
                lines.append("    %s: ours 1, reference 0, explained: output register of a DAC data pad" % b[1])
                continue
            if a == r and b not in dac_register:
                continue
            switch = next((s for s in inputs if "(%s," % s in b[0]), None)
            if switch and all(re.fullmatch(r"IOGCLK\d", i or "") for i in inputs[switch]):
                explained += 1
                reason = "explained: %s takes %s, reference %s (another global IO clock line)" % ((switch,) + inputs[switch])
            elif b in idle_reset:
                explained += 1
                reason = "explained: reset mode of the IO register, and the pad has none in either image"
            else:
                faults += 1
                others = sorted(set(re.findall(r"IOL\d", b[0])) - {"IOL%d" % k})
                reason = "FAULT" + (others and ", also set by " + " ".join(others) or "")
                if b in dac_register:
                    reason = "FAULT, a DAC data pad without a bit of its output register"
            lines.append("    %s: ours %d, reference %d, %s" % (b[1], a, r, reason))
        clocks = " ".join("%s=%s/%s" % ((s,) + i) for s, i in inputs.items() if any(i))
        report("%-14s %s IOL%d: %d bits, %d set in the reference, %d differ%s"
               % (label, tile, k, len(bits), sum(bit_value(reference, b) for b in bits), len(lines),
                  clocks and ", clock ours/reference " + clocks))
        for line in lines:
            report(line)
    return faults, explained


def missed_flips(all_sites, ours, reference):
    """(flips tried, flips to another clock line, flips of an idle reset mode, flips missed): each compared bit of the
    built image inverted alone; only the sites with that bit are compared, the others had no fault before"""
    sites_of = {}
    for s in all_sites:
        for b in s[3]:
            sites_of.setdefault(b[2:], []).append(s)
    clock_line = reset_mode = missed = 0
    switch_bits = {b[2:] for s in all_sites for b in s[3] if "CLKSWI" in b[0]}
    reset_bits = {b[2:] for _, _, k, bits, _ in all_sites for b in idle_reset_bits(k, bits, (ours, reference))}
    for (f, p), its_sites in sorted(sites_of.items()):
        damaged = bytearray(ours)
        damaged[f * FRAME_BYTES + p // 8] ^= 0x80 >> p % 8
        if not compare(its_sites, damaged, reference, lambda line: None)[0]:
            if (f, p) in switch_bits:
                clock_line += 1
            elif (f, p) in reset_bits:
                reset_mode += 1
            else:
                missed += 1
    return len(sites_of), clock_line, reset_mode, missed


def register_copies(all_sites, ours, reference):
    """(what is wrong, site, damaged copy of the built image): at every DAC data pad the register is missing or has the 4:1
    mode; at every other pad without a register the register of a DAC data pad is set"""
    def copy(bits, value):
        image = bytearray(ours)
        for _, _, f, p in bits:
            image[f * FRAME_BYTES + p // 8] = image[f * FRAME_BYTES + p // 8] & ~(0x80 >> p % 8) | value * (0x80 >> p % 8)
        return image
    for site in all_sites:
        label, _, k, bits, dac_register = site
        register = [b for b in bits if b[1] in register_names(k)]
        if dac_register:
            yield label + " without its register", site, copy(register, 0)
            yield label + " with a 4:1 register", site, copy([b for b in bits if b[1] == "MC1_OX4_%d" % k], 1)
        elif not any(bit_value(reference, b) for b in register):
            yield label + " with a register", site, copy(register, 1)


def main():
    if len(sys.argv) != 3 or sys.argv[2].startswith("-"):
        print(__doc__)
        return 2
    reference = open(sys.argv[2], "rb").read()
    sha = check_reference(reference)
    if sys.argv[1] == "--check-reference":
        return 0
    if sys.argv[1].startswith("-") or not os.environ.get("PRJEAGLE_DB"):
        print(__doc__)
        return 2
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "../.."))
    from boards import BOARD
    from prjeagle import chipdb, unpack_ref
    from prjeagle.padtable import SIDE_XY
    assert chipdb.FRAME_BITS == 8 * FRAME_BYTES
    ours = open(sys.argv[1], "rb").read()
    if len(ours) != len(reference):
        raise SystemExit("pad_bits: the images have %d and %d bytes" % (len(ours), len(reference)))
    db = chipdb.Database(os.environ["PRJEAGLE_DB"])
    positions = unpack_ref.tile_bit_positions(db, chipdb.DEFAULT_LAYOUT)
    all_sites = []
    for label, net, x, y, k in sites(BOARD, SIDE_XY):
        tile, bits = site_bits(db, positions, x, y, k)
        all_sites.append((label, tile, k, bits, dac_register_bits(net, k, bits)))
    dac_pads = [len(s[4]) for s in all_sites if s[4]]
    assert dac_pads in ([], 14 * [5]), "DAC data pads and their register bits: %s" % dac_pads
    count = len({b[2:] for s in all_sites for b in s[3]})
    faults, explained = compare(all_sites, ours, reference, print)
    if faults:
        print("PAD_BITS FAIL %d bits of %d, reference sha256 %s" % (faults, count, sha))
        return 1
    tried, clock_line, reset_mode, missed = missed_flips(all_sites, ours, reference)
    print("flipped bits: %d tried, %d refused, %d only name another global IO clock line, "
          "%d only change an idle reset mode, %d missed"
          % (tried, tried - clock_line - reset_mode - missed, clock_line, reset_mode, missed))
    copies = [(what, compare([site], image, reference, lambda line: None)[0])
              for what, site, image in register_copies(all_sites, ours, reference)]
    for what in [what for what, found in copies if not found]:
        print("    missed: " + what)
        missed += 1
    print("damaged registers: %d copies, %d of them at %d DAC data pads" % (len(copies), 2 * len(dac_pads), len(dac_pads)))
    print("PAD_BITS %s %d sites, %d bits, %d equal, %d explained, reference sha256 %s"
          % ("FAIL" if missed else "PASS", len(all_sites), count, count - explained, explained, sha))
    return 1 if missed else 0


if __name__ == "__main__":
    sys.exit(main())
