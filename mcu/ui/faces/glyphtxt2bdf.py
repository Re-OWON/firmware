#!/usr/bin/env python3
"""Hand-drawn glyph text file -> 1 bpp BDF + design checks (own drawing).

Glyph text format (one file per face, `# ` (hash + space) starts a comment line):
    FACE <name> cap=<n> xh=<n> desc=<n>
    U+0048 H 8                      <- code point, the character (or a name), advance in px
    .#....#.                        <- one row per pixel row, '#' = ink, '.' = empty; row width = advance
    ...
    .#....#. <                      <- '<' after the row marks the row that sits on the baseline
    ........                        <- rows after the marked one are below the baseline (descender)
A block ends at the next `U+` line, a blank line or the end of file. Every glyph of a face uses the same row count.

Usage: glyphtxt2bdf.py [--png <dir>] [--dump] <face.txt> ...
  writes <face>.bdf beside each text file and prints one FACE-DRAW line per face:
  glyph count, missing characters, cap / xh / descender, stem, digit ink / advance, counter of n o u 0,
  asym (A H I M O T U V W X Y o v w x 0 8 not mirror-symmetric), touch_all (8-adjacent ink over all 95x95 ASCII pairs),
  rhythm (ink gap of HH nn ll oo 00), widths (ink width of a e n o u), table bytes (face_clean::parse_bdf formula).
  --png writes <face>_check_x4.png (the two check strings at x4, plus x1) and <face>_chart_x4.png (every glyph + test
  words), --dump prints the check strings as ASCII art.
"""
import sys
import os
import zlib
import struct
import unicodedata

CHARSET = [chr(c) for c in range(0x20, 0x7F)] + list("ΩμΔ±°")
SYM = "AHIMOTUVWXYovwx08"
CHART_WORDS = ["Auto M:1.0ms T:0.000ps 1.00 V 250KSa/s CH1:DC 0.00pV", "Trig'd Slope Rising {a|b} [x_y] <=> @#$%&*? ~^`",
               "minimum illicit wavy jinx quiz BOWL FAQ XYZ JW"]
CHECK = ["Hamburgefonstiv 0123456789 RKMQGS agtfry 147", "Pk-pk:-999.9mV 500μs 50Ω ΔT ±25.0°C"]


class Glyph:
    def __init__(self, ch, adv, ink):
        self.ch, self.adv, self.ink = ch, adv, ink  # ink: set of (x, y), y = rows above baseline (1 = on baseline)

    def rows(self):
        return sorted({y for _, y in self.ink})

    def xs(self, y):
        return [x for x, yy in self.ink if yy == y]

    def box(self):
        if not self.ink:
            return None
        xs = [x for x, _ in self.ink]
        ys = [y for _, y in self.ink]
        return min(xs), max(xs), min(ys), max(ys)


def parse(path):
    face, glyphs, cur, nrows = {}, {}, None, None
    lines = open(path, encoding="utf-8").read().splitlines()

    def close():
        nonlocal cur, nrows
        if cur is None:
            return
        cp, ch, adv, rows, ln = cur
        base = [i for i, r in enumerate(rows) if r.rstrip().endswith("<")]
        if len(base) != 1:
            sys.exit(f"{path}:{ln}: U+{cp:04X} needs exactly one '<' baseline row")
        grid = [r.rstrip().rstrip("<").rstrip() for r in rows]
        if nrows is None:
            nrows = (len(grid), base[0])
        if (len(grid), base[0]) != nrows:
            sys.exit(f"{path}:{ln}: U+{cp:04X} has {len(grid)} rows / baseline {base[0]}, face uses {nrows}")
        ink = set()
        for i, r in enumerate(grid):
            if len(r) != adv or set(r) - set(".#"):
                sys.exit(f"{path}:{ln}: U+{cp:04X} row {i} '{r}' is not {adv} chars of . #")
            for x, c in enumerate(r):
                if c == "#":
                    ink.add((x, base[0] - i + 1))
        if chr(cp) in glyphs:
            sys.exit(f"{path}:{ln}: U+{cp:04X} twice")
        glyphs[chr(cp)] = Glyph(chr(cp), adv, ink)
        cur = None

    for n, line in enumerate(lines, 1):
        s = line.strip()
        if s == "#" or (s.startswith("# ") and s != "# <"):
            continue
        if not s:
            close()
            continue
        if s.startswith("FACE "):
            w = s.split()
            face["name"] = w[1]
            for kv in w[2:]:
                k, v = kv.split("=")
                face[k] = int(v)
            continue
        if s.startswith("U+"):
            close()
            w = s.split()
            cur = (int(w[0][2:], 16), w[1], int(w[2]), [], n)
            continue
        if cur is None:
            sys.exit(f"{path}:{n}: row outside a glyph block")
        cur[3].append(s)
    close()
    return face, glyphs


def bdf(face, glyphs):
    out = ["STARTFONT 2.1", f"FONT -owonre-{face['name']}-Medium-R-Normal--{face['cap'] + face['desc'] + 2}-0-0-0-P-0-ISO10646-1",
           "SIZE 8 75 75"]
    boxes = [g.box() for g in glyphs.values() if g.box()]
    x0, x1 = min(b[0] for b in boxes), max(b[1] for b in boxes)
    y0, y1 = min(b[2] for b in boxes), max(b[3] for b in boxes)
    out.append(f"FONTBOUNDINGBOX {x1 - x0 + 1} {y1 - y0 + 1} {x0} {y0 - 1}")
    out.append("COMMENT Hand-drawn on the stock pixel grid (own drawing); source: the .txt beside this file.")
    out.append("STARTPROPERTIES 4")
    out.append(f"FONT_ASCENT {y1}")
    out.append(f"FONT_DESCENT {1 - y0}")
    out.append(f"CAP_HEIGHT {face['cap']}")
    out.append(f"X_HEIGHT {face['xh']}")
    out.append("ENDPROPERTIES")
    out.append(f"CHARS {len(glyphs)}")
    for ch, g in sorted(glyphs.items(), key=lambda kv: ord(kv[0])):
        out.append(f"STARTCHAR U+{ord(ch):04X}")
        out.append(f"ENCODING {ord(ch)}")
        out.append(f"SWIDTH {g.adv * 1000 // (face['cap'] + face['desc'] + 2)} 0")
        out.append(f"DWIDTH {g.adv} 0")
        b = g.box()
        if b is None:
            out += ["BBX 0 0 0 0", "BITMAP", "ENDCHAR"]
            continue
        w, h = b[1] - b[0] + 1, b[3] - b[2] + 1
        out.append(f"BBX {w} {h} {b[0]} {b[2] - 1}")
        out.append("BITMAP")
        nb = (w + 7) // 8
        for y in range(b[3], b[2] - 1, -1):
            v = 0
            for x in range(b[0], b[1] + 1):
                if (x, y) in g.ink:
                    v |= 1 << (nb * 8 - 1 - (x - b[0]))
            out.append(f"{v:0{nb * 2}X}")
        out.append("ENDCHAR")
    out.append("ENDFONT")
    return "\n".join(out) + "\n"


def table_bytes(glyphs):
    bits, last, extras = 0, 0x20, 0
    for ch in CHARSET:
        g = glyphs.get(ch)
        if g is None:
            continue
        b = g.box()
        n = 0 if b is None else (b[1] - b[0] + 1) * (b[3] - b[2] + 1)
        bits += (n + 7) // 8
        if ord(ch) < 0x7F:
            last = ord(ch)
        else:
            extras += 1
    return bits + (last - 0x20 + 1) * 8 + extras * 10


def touches(l, r):
    return any(abs(ax - (bx + l.adv)) <= 1 and abs(ay - by) <= 1 for ax, ay in l.ink for bx, by in r.ink)


def gap(l, r):
    """Smallest count of empty columns between the ink of l and r on a shared row (None without a shared row)."""
    best = None
    for y in set(l.rows()) & set(r.rows()):
        d = (min(r.xs(y)) + l.adv) - max(l.xs(y)) - 1
        best = d if best is None else min(best, d)
    return best


def stem(g):
    count = {}
    for y in g.rows():
        xs = sorted(g.xs(y))
        run = 1
        for a, b in zip(xs, xs[1:] + [None]):
            if b == a + 1:
                run += 1
            else:
                count[run] = count.get(run, 0) + 1
                run = 1
    return max(sorted(count.items()), key=lambda kv: kv[1])[0] if count else 0


def counter(g):
    b = g.box()
    y = (b[2] + b[3]) // 2
    xs = sorted(g.xs(y))
    return xs[-1] - xs[0] + 1 - len(xs)


def symmetric(g):
    b = g.box()
    return all((b[0] + b[1] - x, y) in g.ink for x, y in g.ink)


def one(vals):
    return str(vals[0]) if len(set(vals)) == 1 else "mixed(" + ",".join(map(str, vals)) + ")"


def width(glyphs, s):
    return sum(glyphs[c].adv if c in glyphs else glyphs[" "].adv for c in s)


def render(glyphs, s):
    """Pixel rows of string s: list of strings, top = highest ink row of the face."""
    allb = [g.box() for g in glyphs.values() if g.box()]
    top, bot = max(b[3] for b in allb), min(b[2] for b in allb)
    w = width(glyphs, s)
    grid = [["."] * w for _ in range(top - bot + 1)]
    pen = 0
    for c in s:
        g = glyphs.get(c, glyphs[" "])
        for x, y in g.ink:
            grid[top - y][pen + x] = "#"
        pen += g.adv
    return ["".join(r) for r in grid]


def png(path, rowsets, scale):
    gapr = 4
    w = max(len(r[0]) for r in rowsets) * scale + 8
    pix = []
    for rows in rowsets:
        for r in rows:
            line = [(30, 30, 30)] * 4 + [(235, 235, 235) if c == "#" else (30, 30, 30) for c in r for _ in range(scale)]
            line += [(30, 30, 30)] * (w - len(line))
            pix += [line] * scale
        pix += [[(30, 30, 30)] * w] * (gapr * scale)
    raw = b"".join(b"\x00" + bytes(v for p in line for v in p) for line in pix)

    def chunk(t, d):
        return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)

    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, len(pix), 8, 2, 0, 0, 0))
                + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))


def report(face, glyphs):
    name = face["name"]
    miss = [c for c in CHARSET if c not in glyphs]
    missn = [unicodedata.name(c, f"U+{ord(c):04X}") for c in miss]
    cap = glyphs["H"].box()[3] if "H" in glyphs else 0
    xh = glyphs["x"].box()[3] if "x" in glyphs else 0
    desc = max((1 - glyphs[c].box()[2] for c in "gjpqy" if c in glyphs), default=0)
    stems = [stem(glyphs[c]) for c in "lIHn1" if c in glyphs]
    digs = [glyphs[c] for c in "0123456789" if c in glyphs]
    dink = [g.box()[1] - g.box()[0] + 1 for g in digs if g.ch != "1"]  # the flag-only 1 is narrower by design
    dadv = [g.adv for g in digs]
    cnt = [counter(glyphs[c]) for c in "nou0" if c in glyphs]
    asym = [c for c in SYM if c in glyphs and not symmetric(glyphs[c])]
    ascii_g = [glyphs[chr(c)] for c in range(0x20, 0x7F) if chr(c) in glyphs]
    hits = [(l.ch, r.ch) for l in ascii_g for r in ascii_g if touches(l, r)]
    allg = list(glyphs.values())
    hits_ext = [(l.ch, r.ch) for l in allg for r in allg if touches(l, r)]
    rh = {p: gap(glyphs[p[0]], glyphs[p[1]]) for p in ["HH", "nn", "ll", "oo", "00"] if p[0] in glyphs}
    wid = [glyphs[c].box()[1] - glyphs[c].box()[0] + 1 for c in "aenou" if c in glyphs]
    print(f"FACE-DRAW {name} glyphs={len(glyphs)} missing={len(miss)}{'(' + ';'.join(missn) + ')' if miss else ''} "
          f"cap={cap} xh={xh} desc={desc} stem={one(stems)} digit_ink(0,2-9)={one(dink)} one_ink={glyphs["1"].box()[1] - glyphs["1"].box()[0] + 1 if "1" in glyphs else 0} digit_adv={one(dadv)} "
          f"counter_nou0={','.join(map(str, cnt))} asym={len(asym)}{'(' + ''.join(asym) + ')' if asym else ''} "
          f"touch_all={len(hits)} touch_ext={len(hits_ext)} "
          f"rhythm={' '.join(f'{k}={v}' for k, v in rh.items())} widths_aenou={one(wid)} bytes={table_bytes(glyphs)}")
    if hits:
        print(f"  TOUCH {name}: " + " ".join(l + r for l, r in hits[:60]))
    if hits_ext and not hits:
        print(f"  TOUCH-EXT {name}: " + " ".join(l + r for l, r in hits_ext[:60]))
    for s in CHECK:
        print(f"  WIDTH {name} {width(glyphs, s)} {s}")


def main(argv):
    pngdir, dump, files = None, False, []
    it = iter(argv)
    for a in it:
        if a == "--png":
            pngdir = next(it)
        elif a == "--dump":
            dump = True
        else:
            files.append(a)
    for path in files:
        face, glyphs = parse(path)
        out = os.path.splitext(path)[0] + ".bdf"
        with open(out, "w") as f:
            f.write(bdf(face, glyphs))
        report(face, glyphs)
        sets = [render(glyphs, s) for s in CHECK]
        if dump:
            for rows in sets:
                print("\n".join("  " + r for r in rows))
                print()
        if pngdir:
            png(os.path.join(pngdir, face["name"] + "_check_x4.png"), sets, 4)
            png(os.path.join(pngdir, face["name"] + "_check_x1.png"), sets, 1)
            chart = [render(glyphs, " ".join(CHARSET[i:i + 25])) for i in range(0, len(CHARSET), 25)]
            chart += [render(glyphs, s) for s in CHART_WORDS]
            png(os.path.join(pngdir, face["name"] + "_chart_x4.png"), chart, 4)


if __name__ == "__main__":
    main(sys.argv[1:])
