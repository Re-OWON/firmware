#!/usr/bin/env python3
"""Compares the configuration bits of the IO sites of a board's pins (HDS_BOARD) between a built image and the reference.
    HDS_BOARD=lvds_pads pad_bits.py FRAMES REFERENCE_FRAMES
    HDS_BOARD=hds2102_ls pad_bits.py restore FRAMES REFERENCE_FRAMES
    HDS_BOARD=lvds_pads pad_bits.py --check-reference REFERENCE_FRAMES
Reads two frames.bin of prjeagle.bitfile (build.sh says how to make the reference, pad_reference of the board package names
it) and the pin list of the board; needs
PRJEAGLE_DB (toolchain/prjeagle_env.sh). A site is every bit whose meaning in the chip database names the IO logic cell of
the pad or one of its clock switches; an LVDS pair has two sites. Prints one row per site and one line per differing bit.
Every other IO site of the chip (sites_outside) must not drive its pad and must have no IO register in the built image; one
that differs from the reference gets a line and is no fault for that.
Three differences count as explained: a clock switch names another global IO clock line than the reference (router's choice);
the reset mode SRMODE of a pad that has no IO register in either image (it changes nothing at the ball); the output register
of the DAC data pads (dac_register_bits), which must be there. Without a fault every compared bit is flipped once in the
built image; each flip must be a fault, except one that only makes one of the first two differences (counted apart). The
copies of register_copies and a copy with an output at a site outside of the pin list must be faults too.
`restore` is for the restore image (compare_restore): its pads have no IO register, so the register bits of the reference are
explained and one in the built image is a fault. The damage case is an output at an LVDS lane.
Exit code 0 = no fault, 1 = a bit differs, a site outside of the list is in use or a damage was missed, 2 = usage or a
wrong reference."""
import csv
import hashlib
import os
import re
import sys

FRAME_BYTES = 488        # one configuration frame, 3904 bits
CLOCK_SWITCHES = ("ISCLKSWI", "IPCLKSWI", "OSCLKSWI", "OPCLKSWI")
REGISTER_TERMS = ("DFFMODE,", "DDRMODE,", "CLKSWI")   # a set bit with one of them = the pad uses an IO register,
DAC_DATA = re.compile(r"dac_d\d+")   # the DAC data pads by their name in the pin list, 14 on a board with a DAC
REGISTER_MODES = {"SRMODE", "INRSTMUX", "OUTRSTMUX", "INCEMUX", "OUTCEMUX"}   # they change nothing without an IO register
IDLE_LATCH = "TO_DFFMODE,LATCH"   # but not this one: 18 pads of the chip have it in every design, used or not


def check_reference(board, data):
    """refuses any file but the frames of the original image of the board; returns its sha256"""
    wanted = board.pad_reference
    if wanted is None:
        print("pad_bits: REFUSED, the board %s has no original image to compare with" % board.top)
        raise SystemExit(2)
    sha = hashlib.sha256(data).hexdigest()
    if sha != wanted.sha256:
        print("pad_bits: REFUSED, the reference has sha256 %s, %s has %s" % (sha, wanted.path, wanted.sha256))
        raise SystemExit(2)
    return sha


def site_of(pad, side_xy):
    """(x, y, index of the IO logic cell) of a pad name of the chip, None = no IO pad"""
    name = re.fullmatch(r"P([LRTB])(\d+)([A-D])", pad.upper())
    return name and (*side_xy[name[1].lower()](int(name[2])), "ABCD".index(name[3]))


def sites(board, side_xy):
    """(label, net, x, y, index of the IO logic cell) of every pin; the second leg of a pair is the next cell of the tile"""
    table = board.pins.pad_table()
    for r in csv.DictReader(open(board.pins_csv)):
        x, y, k = site_of(r["pad"], side_xy)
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


def sites_outside(db, listed):
    """(tile name, x, y, index of the IO logic cell) of every IO site of the chip that is not in `listed`, a set of (x, y, k)"""
    for tile, t in db.tiles.items():
        if t["type"].startswith("iol"):
            cells = {int(k) for e in db.bits[t["type"]] for v in e["data"].values() for k in re.findall(r"IOL(\d)\.", v)}
            yield from ((tile, t["x"], t["y"], k) for k in sorted(cells) if (t["x"], t["y"], k) not in listed)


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


def flipped(image, bits):
    """a copy of the image with these bits inverted"""
    out = bytearray(image)
    for _, _, f, p in bits:
        out[f * FRAME_BYTES + p // 8] ^= 0x80 >> p % 8
    return out


def register_use(bits):
    """the bits of a site that are set only when the pad uses an IO register"""
    return [b for b in bits if any(t in b[0] for t in REGISTER_TERMS) and IDLE_LATCH not in b[0]]


def output_use(k, bits):
    """the bits of a site that an output or a bidirectional pad can set, and a plain input cannot"""
    return [b for b in bits if "PROPERTY(IOL%d.MODE,OUT)" % k in b[0]]


def idle_reset_bits(k, bits, images):
    """the bits of the reset mode of a pad that uses no IO register in any of the images"""
    if any(bit_value(image, b) for b in register_use(bits) for image in images):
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


def compare_restore(all_sites, ours, reference, report):
    """compare() for the restore image. All bits that set what a pad is at its ball (direction, level, drive, slew, pull,
    termination) must be equal, and no IO register may be in use; the bits of a register of the reference are explained"""
    faults = explained = 0
    for label, tile, k, bits, _ in all_sites:
        registers, outputs = register_use(bits), output_use(k, bits)
        reference_drives = any(bit_value(reference, b) for b in outputs)
        lines = []
        for b in bits:
            a, r = bit_value(ours, b), bit_value(reference, b)
            keys = set(re.findall(r"PROPERTY\(IOL\d\.(\w+),", b[0]))
            if b in registers and a:
                reason = "FAULT, an IO register in the restore image"
            elif a == r:
                continue
            elif b in registers:
                reason = "explained: part of an IO register, and the restore image has none"
            elif keys and keys <= REGISTER_MODES:
                reason = "explained: mode of an IO register, and the restore image has none"
            elif b in outputs and not reference_drives:
                reason = "FAULT, an output where the reference has none"
            else:
                reason = "FAULT"
            faults += reason.startswith("FAULT")
            explained += reason.startswith("explained")
            lines.append("    %s: ours %d, reference %d, %s" % (b[1], a, r, reason))
        report("%-14s %s IOL%d: %s in the reference, %d bits, %d differ"
               % (label, tile, k, "output" if reference_drives else "no output", len(bits), len(lines)))
        for line in lines:
            report(line)
    return faults, explained


def check_restore(all_sites, lane_ball, ours, reference):
    """(faults, 1 if the damage case was missed): the output that the damaged copy drives against the board is at `lane_ball`"""
    faults, explained = compare_restore(all_sites, ours, reference, print)
    lane = next(s for s in all_sites if s[0] == lane_ball)
    damaged = flipped(ours, output_use(lane[2], lane[3]))
    found = compare_restore([lane], damaged, reference, lambda line: None)[0]
    print("explained bits: %d; damaged copy with an output at the lane ball %s: %s"
          % (explained, lane_ball, "%d faults" % found if found else "missed"))
    return faults, not found


def compare_outside(outside, ours, reference, report):
    """(sites that differ from the reference, sites in use in the built image = faults) of the sites outside of the list"""
    differ = faults = 0
    for label, tile, k, bits in outside:
        on = [[b for b in bits if bit_value(image, b)] for image in (ours, reference)]
        used = [what for what, use in (("output", output_use(k, bits)), ("IO register", register_use(bits)))
                if any(b in use for b in on[0])]
        differ += on[0] != on[1]
        faults += bool(used)
        if used or on[0] != on[1]:
            names = [" ".join(b[1] for b in image) or "nothing" for image in on]
            report("outside of the pin list: %s %s IOL%d: ours %s; reference %s%s"
                   % (label, tile, k, *names, used and "; FAULT, %s in the built image" % " and ".join(used) or ""))
    return differ, faults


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
        if not compare(its_sites, flipped(ours, [(None, None, f, p)]), reference, lambda line: None)[0]:
            if (f, p) in switch_bits:
                clock_line += 1
            elif (f, p) in reset_bits:
                reset_mode += 1
            else:
                missed += 1
    return len(sites_of), clock_line, reset_mode, missed


def register_copies(all_sites, ours):
    """(what is wrong, site, damaged copy of the built image): at every DAC data pad the register is missing or has the 4:1
    mode"""
    for site in all_sites:
        label, _, k, bits, dac_register = site
        if dac_register:
            yield label + " without its register", site, flipped(ours, dac_register)
            yield label + " with a 4:1 register", site, flipped(ours, [b for b in bits if b[1] == "MC1_OX4_%d" % k])


def main():
    restore = sys.argv[1:2] == ["restore"]
    args = sys.argv[2 if restore else 1:]
    if len(args) != 2 or args[1].startswith("-"):
        print(__doc__)
        return 2
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "../.."))
    from boards import BOARD
    reference = open(args[1], "rb").read()
    sha = check_reference(BOARD, reference)
    if args[0] == "--check-reference" and not restore:
        return 0
    if args[0].startswith("-") or not os.environ.get("PRJEAGLE_DB"):
        print(__doc__)
        return 2
    from prjeagle import chipdb, unpack_ref
    from prjeagle.padtable import SIDE_XY, load_pads
    assert chipdb.FRAME_BITS == 8 * FRAME_BYTES
    ours = open(args[0], "rb").read()
    if len(ours) != len(reference):
        raise SystemExit("pad_bits: the images have %d and %d bytes" % (len(ours), len(reference)))
    db = chipdb.Database(os.environ["PRJEAGLE_DB"])
    positions = unpack_ref.tile_bit_positions(db, chipdb.DEFAULT_LAYOUT)
    all_sites = []
    pins = list(sites(BOARD, SIDE_XY))
    for label, net, x, y, k in pins:
        tile, bits = site_bits(db, positions, x, y, k)
        all_sites.append((label, tile, k, bits, dac_register_bits(net, k, bits)))
    dac_pads = [len(s[4]) for s in all_sites if s[4]]
    assert dac_pads in ([], 14 * [5]), "DAC data pads and their register bits: %s" % dac_pads
    balls = {site_of(p["pad"], SIDE_XY): p["ball"] for p in load_pads(os.path.join(os.environ["PRJEAGLE_DB"], "arch.txt"))}
    outside = [(balls.get((x, y, k), "-"), tile, k, site_bits(db, positions, x, y, k)[1])
               for tile, x, y, k in sites_outside(db, {pin[2:] for pin in pins})]
    count = len({b[2:] for s in all_sites for b in s[3]})
    if restore:
        lane_ball = next(pin[0] for pin in pins if pin[1] == BOARD.pins.LANE_NETS[0])
        faults, missed = check_restore(all_sites, lane_ball, ours, reference)
    else:
        faults, explained = compare(all_sites, ours, reference, print)
    differ, in_use = compare_outside(outside, ours, reference, print)
    print("sites outside of the pin list: %d, %d differ from the reference, %d in use" % (len(outside), differ, in_use))
    if faults or in_use:
        print("PAD_BITS FAIL %d bits of %d, %d sites outside of the pin list in use, reference sha256 %s" % (faults, count, in_use, sha))
        return 1
    if restore:
        print("PAD_BITS %s restore image, %d sites, %d bits, reference sha256 %s"
              % ("FAIL" if missed else "PASS", len(all_sites), count, sha))
        return int(missed)
    tried, clock_line, reset_mode, missed = missed_flips(all_sites, ours, reference)
    print("flipped bits: %d tried, %d refused, %d only name another global IO clock line, "
          "%d only change an idle reset mode, %d missed"
          % (tried, tried - clock_line - reset_mode - missed, clock_line, reset_mode, missed))
    copies = [(what, compare([site], image, reference, lambda line: None)[0])
              for what, site, image in register_copies(all_sites, ours)]
    label, tile, k, bits = outside[0]
    output = flipped(ours, output_use(k, bits))
    copies.append(("output at %s %s IOL%d, outside of the pin list" % (label, tile, k),
                   compare_outside(outside, output, reference, lambda line: None)[1]))
    for what in [what for what, found in copies if not found]:
        print("    missed: " + what)
        missed += 1
    print("damaged copies: %d, two for each of %d DAC data pads and an output outside of the pin list" % (len(copies), len(dac_pads)))
    print("PAD_BITS %s %d sites, %d bits, %d equal, %d explained, reference sha256 %s"
          % ("FAIL" if missed else "PASS", len(all_sites), count, count - explained, explained, sha))
    return 1 if missed else 0


if __name__ == "__main__":
    sys.exit(main())
