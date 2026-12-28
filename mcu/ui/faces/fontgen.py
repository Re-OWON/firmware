#!/usr/bin/env python3
"""Font tables of the device: the glyph text files of this directory -> `src/face_tables.rs`.

Regenerate (the one place of the recipe), from the hds307s directory:
    python3 -I mcu/ui/faces/fontgen.py
The faces are read from this directory alone and the file is written beside `face.rs`; `--faces` and
`--out` name other places. The file is in the form `cargo fmt` keeps: over unchanged glyph files the
run gives the committed file byte for byte. Exit 0 = written, 1 = a malformed glyph file (its
`file:line: reason` on stderr), 2 = an unknown argument.

Glyph text format (one file per face, `# ` = hash and space starts a comment line, and a lone `#`
outside a glyph block is an empty one; in a block it is a row of a glyph 1 pixel wide):
    FACE <name> cap=<n> xh=<n> desc=<n>
    U+0048 H 8       code point, the character (or a name), advance in pixels
    .#....#.         one row per pixel row, '#' = ink, '.' = empty; the row width = the advance
    .#....#. <       a '<' after a row marks the row that sits on the baseline
    ........         rows after the marked one are below the baseline
A block ends at the next `U+` line, a blank line or the end of the file; every glyph of a face has
the same row count and baseline row.

Device record = `src/face.rs` `Glyph`: per glyph 8 B (advance, dx, dy, w, h, 16-bit byte offset) of
the ink box, and the packed 1 bpp bits (row-major, MSB first) of the ink box.
"""
import argparse
import os
import sys
import textwrap
from typing import NamedTuple

HERE = os.path.dirname(os.path.abspath(__file__))
TEXT = [chr(c) for c in range(0x20, 0x7F)] + ['Ω', 'μ', 'Δ', '±', '°']
# The faces: static name, glyph text file, charset (None = every glyph of the file, by code point;
# the charset order is the order of the bits), dense code range `first..=last` (the rest are the
# `extras` of `PFont`, src/face.rs).
FACES = [
    ('FACE_S', 'H1_S.txt', TEXT, (0x20, 0x7E)),
    ('FACE_M', 'H1_M.txt', TEXT, (0x20, 0x7E)),
    ('FACE_XL', 'H1_XL.txt', None, (0x2D, 0x39)),
]
ABSENT = (0, 0, 0, 0, 0, 0)
RUST_COLUMNS = 100    # max_width of mcu/rustfmt.toml
ARRAY_COLUMNS = 99    # the widest line `cargo fmt` fills with array elements


class Glyph(NamedTuple):
    """The ink box of a glyph: advance, dx = left of the box from the pen, dy = its top from the
    baseline (negative = above), w, h, rows = h ints of w bits (MSB = leftmost pixel)."""
    adv: int
    dx: int
    dy: int
    w: int
    h: int
    rows: list


def parse_txt(path):
    """A glyph text file -> {code point: Glyph}; exits with `file:line: reason` on a malformed one."""
    glyphs, cur, shape = {}, None, None
    with open(path, encoding='utf-8') as f:
        lines = f.read().splitlines()

    def close():
        nonlocal cur, shape
        if cur is None:
            return
        cp, adv, rows, ln = cur
        cur = None
        base = [i for i, r in enumerate(rows) if r.rstrip().endswith('<')]
        if len(base) != 1:
            sys.exit(f"{path}:{ln}: U+{cp:04X} needs exactly one '<' baseline row")
        grid = [r.rstrip().rstrip('<').rstrip() for r in rows]
        if shape is None:
            shape = (len(grid), base[0])
        if (len(grid), base[0]) != shape:
            sys.exit(f"{path}:{ln}: U+{cp:04X} has {len(grid)} rows / baseline {base[0]},"
                     f" the face uses {shape}")
        for i, r in enumerate(grid):
            if len(r) != adv or set(r) - set('.#'):
                sys.exit(f"{path}:{ln}: U+{cp:04X} row {i} '{r}' is not {adv} chars of . #")
        if cp in glyphs:
            sys.exit(f"{path}:{ln}: U+{cp:04X} twice")
        glyphs[cp] = box(adv, grid, base[0])

    for n, line in enumerate(lines, 1):
        s = line.strip()
        if (s == '#' and cur is None) or (s.startswith('# ') and s != '# <'):
            continue
        if not s:
            close()
        elif s.startswith('FACE '):
            continue
        elif s.startswith('U+'):
            close()
            cur = (*code_and_advance(s, f'{path}:{n}'), [], n)
        elif cur is None:
            sys.exit(f'{path}:{n}: row outside a glyph block')
        else:
            cur[2].append(s)
    close()
    return glyphs


def code_and_advance(line, at):
    """The code point and the advance of a `U+0048 H 8` line (the rest of it is a comment); `at` = its
    `file:line`."""
    try:
        code, _, advance = line.split()[:3]
        return int(code[2:], 16), int(advance)
    except ValueError:
        sys.exit(f"{at}: '{line}' is not `U+<hex> <character> <advance>`")


def box(adv, grid, base):
    """The ink box of a glyph drawn as `grid` rows (the '<' marks cut off), `base` = the index of
    its baseline row (that row is dy -1)."""
    inked = [(x, y) for y, r in enumerate(grid) for x, c in enumerate(r) if c == '#']
    if not inked:
        return Glyph(adv, 0, 0, 0, 0, [])
    x0, x1 = min(x for x, _ in inked), max(x for x, _ in inked)
    y0, y1 = min(y for _, y in inked), max(y for _, y in inked)
    rows = [sum(1 << (x1 - x) for x in range(x0, x1 + 1) if grid[y][x] == '#')
            for y in range(y0, y1 + 1)]
    return Glyph(adv, x0, y0 - base - 1, x1 - x0 + 1, y1 - y0 + 1, rows)


def pack_bits(rows, w):
    """The ink rows -> 1 bpp bytes, row-major, MSB first, the last byte padded with zeros."""
    bits = [(r >> (w - 1 - x)) & 1 for r in rows for x in range(w)]
    bits += [0] * (-len(bits) % 8)
    return [int(''.join(map(str, bits[i:i + 8])), 2) for i in range(0, len(bits), 8)]


def rust_glyph(g):
    adv, dx, dy, w, h, off = g
    assert (0 < adv < 256 or g == ABSENT) and -128 <= dx < 128 and -128 <= dy < 128
    assert w < 256 and h < 256 and off < 65536, g
    return f'Glyph {{ adv: {adv}, dx: {dx}, dy: {dy}, w: {w}, h: {h}, off: {off} }}'


def rust_bytes(values, indent):
    """The elements of a Rust byte array as indented lines, broken where `cargo fmt` breaks them."""
    lines = textwrap.wrap(', '.join(map(str, values)) + ',', ARRAY_COLUMNS - indent - 4)
    return [f'    {line}' for line in lines]


def rust_struct(head, name, fields):
    """`<head> = <name> { <fields> };` as `cargo fmt` breaks it: on one line, the value on a line of
    its own, or a line per field."""
    value = f"{name} {{ {', '.join(fields)} }};"
    if len(head) + 3 + len(value) <= RUST_COLUMNS:
        return [f'{head} = {value}']
    if 4 + len(value) <= RUST_COLUMNS:
        return [f'{head} =', f'    {value}']
    return [f'{head} = {name} {{', *(f'    {field},' for field in fields), '};']


def face_tables(name, glyphs, charset, lo, hi):
    """The Rust lines of one face: bits, dense records `lo..=hi`, extras, the `PFont`."""
    codes = [ord(c) for c in charset] if charset else sorted(glyphs)
    missing = [f'U+{c:04X}' for c in codes if c not in glyphs]
    if missing:
        sys.exit(f"{name}: no glyph for {' '.join(missing)}")
    bits, rec = [], {}
    for c in codes:
        g = glyphs[c]
        rec[c] = (g.adv, g.dx, g.dy, g.w, g.h, len(bits))
        bits += pack_bits(g.rows, g.w)
    dense = [rec.get(c, ABSENT) for c in range(lo, hi + 1)]
    extras = [(c, rec[c]) for c in codes if not lo <= c <= hi]
    cap = -rec[ord('H') if ord('H') in rec else ord('0')][2]
    cold = name in COLD
    vis = 'pub ' if cold else ''
    out = [f'{vis}static {name}_BITS: [u8; {len(bits)}] = [', *rust_bytes(bits, 4 if cold else 0), '];',
           f'{vis}static {name}_GLYPHS: [Glyph; {len(dense)}] = [',
           f'    // code points {lo:#04x}..={hi:#04x}; adv 0 = absent']
    out += [f'    {rust_glyph(g)},' for g in dense]
    out += ['];']
    if cold:
        out = ['mod cold {', '    use super::Glyph;', '', *(f'    {line}' for line in out), '}',
               f'use cold::{{{name}_BITS, {name}_GLYPHS}};']
    out += [f'static {name}_EXTRAS: [(u16, Glyph); {len(extras)}] = [']
    out += [f'    ({c}, {rust_glyph(g)}),' for c, g in extras]
    out += ['];',
            *rust_struct(f'pub static {name}: PFont', 'PFont',
                         [f'cap: {cap}', f'first: {lo}', f'glyphs: &{name}_GLYPHS',
                          f'extras: &{name}_EXTRAS', f'bits: &{name}_BITS']),
            '']
    size = len(bits) + 8 * len(dense) + 10 * len(extras)
    print(name, 'glyphs', len(dense), 'extras', len(extras), 'bits', len(bits), 'bytes', size)
    return out


# Faces whose large tables (glyphs, bits) lie in a module `cold`, the slow flash (mcu/fw/memory.x): only
# a page outside the scope screen draws them (XL: the DMM page), never a pass of the trace.
COLD = ('FACE_XL',)

HEADER = [
    '//! GENERATED by mcu/ui/faces/fontgen.py from the glyph text files beside it (do not edit;',
    '//! edit a glyph of H1_S.txt / H1_M.txt / H1_XL.txt there and rerun, see mcu/ui/faces/README.md):',
    '//! FACE_S / FACE_M / FACE_XL = the S / M / XL faces of the fresh look, one compact device',
    '//! record `crate::face::Glyph` per glyph, 1 bpp bits packed row-major MSB first. Per face: the',
    '//! dense range `first..=last` (adv 0 = absent) and the extras by code point; the bits are in',
    '//! the order of the face charset.',
    'use crate::face::{Glyph, PFont};',
    '',
]


def main():
    ap = argparse.ArgumentParser(description='Glyph text files -> the face tables of the ui crate.')
    ap.add_argument('--faces', default=HERE, help='directory of the H1_*.txt files (default: here)')
    ap.add_argument('--out', default=os.path.join(HERE, '..', 'src', 'face_tables.rs'),
                    help='the Rust file to write (default: ../src/face_tables.rs)')
    args = ap.parse_args()
    rs = list(HEADER)
    for name, txt, charset, (lo, hi) in FACES:
        rs += face_tables(name, parse_txt(os.path.join(args.faces, txt)), charset, lo, hi)
    with open(args.out, 'w', encoding='utf-8') as f:
        f.write('\n'.join(rs))


if __name__ == '__main__':
    main()
