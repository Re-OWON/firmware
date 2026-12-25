#!/usr/bin/env python3
"""size_diff.py BASE_ELF NEW_ELF [--top N] [--expect-change CRATE[,CRATE]] | --crates ELF | --selftest

--crates ELF: the flash bytes of one ELF per crate (symbol sizes, fast / slow / total), largest first, and the sum.

--expect-change CRATE[:BYTES]: a size trial names the crate(s) it changed; exit 3 REFUSE when a
named crate's changed bytes (sum of |symbol delta|) are below BYTES, default 1 % of the crate's BASE bytes (example: a trial
of ui opt z->s that changed one 8 B ui symbol of 63976 B = stale reflinked ui build). A one-function trial gives an explicit
floor (e.g. ui:32). On REFUSE: touch the crate's src/lib.rs, rebuild, re-run. Quoted size trials use it.

First two lines: the hot-end and image-end deltas from the ELF section headers (.rodata_fast end; .rodata end + .data
size): these move the stack_frames.sh fast / total margins; the symbol tables below are NOT margins.
Prints the N (default 30) largest flash symbol growths and shrinks between two release fw ELFs with fast / slow zone and the
per-crate sum. Run it on every feature merge and quote the top 5 lines.
Zones: fast = below HOT_END (flashmap.py, 0x08040000: GD32F303 zero-wait flash), slow = HOT_END .. FLASH_END; RAM symbols
(address outside flash) are skipped. Symbols come from `arm-none-eabi-nm -C -S --defined-only` (same tool and -C
demangling as stack_frames.sh); a symbol is keyed by (demangled name, zone), so a move between zones shows as growth
in one zone and shrink in the other. Duplicate names (generics, .Lanon.<hash>.N, OUTLINED_FUNCTION_N) are summed.
Crate = first path segment of the demangled name ("<ui::X as core::T>::f" -> ui; names without "::" -> (local)).
"""
import os, re, subprocess, sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import flashmap

NM = 'arm-none-eabi-nm'


def norm(name):
    """Strip toolchain hashes / counters so the same symbol matches across two builds."""
    name = re.sub(r'::h[0-9a-f]{16}$', '', name)
    name = re.sub(r'^(\.L(?:anon|switch\.table|str|__unnamed))[.\w$]*$', r'\1', name)
    name = re.sub(r'^(OUTLINED_FUNCTION)_\d+$', r'\1', name)
    return name


def crate(name):
    m = re.match(r'[<&\[\(\s]*(?:dyn |mut |const )?([A-Za-z_][A-Za-z0-9_]*)::', name)
    return m.group(1) if m else '(local)'


def parse_nm(text, hot_end, flash_base, flash_end):
    """nm -C -S lines `ADDR SIZE TYPE NAME`; returns {(name, zone): bytes}. Mapping symbols have no size column: skipped."""
    out = {}
    for line in text.splitlines():
        p = line.split(None, 3)
        if len(p) < 4:
            continue
        try:
            addr, size = int(p[0], 16), int(p[1], 16)
        except ValueError:
            continue
        if not (flash_base <= addr < flash_end) or size == 0:
            continue
        key = (norm(p[3]), 'fast' if addr < hot_end else 'slow')
        out[key] = out.get(key, 0) + size
    return out


def diff(base, new):
    """Per-symbol delta {(name, zone): new - base} over the union, zero deltas dropped."""
    d = {k: new.get(k, 0) - base.get(k, 0) for k in set(base) | set(new)}
    return {k: v for k, v in d.items() if v}


def per_crate(deltas):
    c = {}
    for (name, zone), v in deltas.items():
        row = c.setdefault(crate(name), {'fast': 0, 'slow': 0})
        row[zone] += v
    return c


def report(deltas, top):
    lines = ['%d largest symbol growths (bytes, zone = symbol address vs 0x08040000, symbol):' % top]
    for (name, zone), v in sorted(deltas.items(), key=lambda kv: (-kv[1], kv[0]))[:top]:
        if v <= 0:
            break
        lines.append('%+8d  %-4s  %s' % (v, zone, name[:140]))
    lines.append('')
    lines.append('%d largest symbol shrinks (bytes, zone, symbol):' % top)
    for (name, zone), v in sorted(deltas.items(), key=lambda kv: (kv[1], kv[0]))[:top]:
        if v >= 0:
            break
        lines.append('%+8d  %-4s  %s' % (v, zone, name[:140]))
    lines.append('')
    lines.append('per-crate sum (bytes, all symbol deltas incl. shrinks): fast / slow / total, crate'
                 ' (fast / slow = symbols below / above 0x08040000, not a margin)')
    cr = per_crate(deltas)
    for c, r in sorted(cr.items(), key=lambda kv: (-(kv[1]['fast'] + kv[1]['slow']), kv[0])):
        lines.append('%+8d %+8d %+8d  %s' % (r['fast'], r['slow'], r['fast'] + r['slow'], c))
    f = sum(r['fast'] for r in cr.values())
    s = sum(r['slow'] for r in cr.values())
    lines.append('%+8d %+8d %+8d  (all symbols; symbols below 0x08040000, not a margin)' % (f, s, f + s))
    return '\n'.join(lines)


def unchanged(base, deltas, specs):
    """Specs 'crate' or 'crate:bytes' whose changed bytes (sum |delta|) are below the floor: [(crate, changed, floor)]."""
    out = []
    for spec in specs:
        c, _, floor = spec.partition(':')
        if floor:
            floor = int(floor)
        else:
            floor = max(1, sum(v for k, v in base.items() if crate(k[0]) == c) // 100)
        changed = sum(abs(v) for k, v in deltas.items() if crate(k[0]) == c)
        if changed < floor:
            out.append((c, changed, floor))
    return out


def parse_sections(text):
    """`readelf -SW` lines -> {name: (addr, size)}"""
    out = {}
    for line in text.splitlines():
        m = re.match(r'\s*\[\s*\d+\]\s+(\S+)\s+\S+\s+([0-9a-f]{8})\s+[0-9a-f]+\s+([0-9a-f]+)\s', line)
        if m:
            out[m.group(1)] = (int(m.group(2), 16), int(m.group(3), 16))
    return out


def ends(sec):
    """(hot end, image end): hot end = .rodata_fast end; image end = .rodata end + .data size (the .data load image
    follows .rodata in flash). These ends set the stack_frames.sh fast / total margins."""
    a, n = sec['.rodata_fast']
    r, rn = sec['.rodata']
    return a + n, r + rn + sec['.data'][1]


def end_lines(base_sec, new_sec):
    (bh, bi), (nh, ni) = ends(base_sec), ends(new_sec)
    return ['hot-end delta   %+d B (.rodata_fast end 0x%08x -> 0x%08x; fast margin changes by the opposite)' % (nh - bh, bh, nh),
            'image-end delta %+d B (.rodata end + .data size 0x%08x -> 0x%08x; total margin changes by the opposite)' % (ni - bi, bi, ni)]


def sections(elf):
    return parse_sections(subprocess.run(['arm-none-eabi-readelf', '-SW', elf], check=True, capture_output=True, text=True).stdout)


def nm_symbols(elf):
    txt = subprocess.run([NM, '-C', '-S', '--defined-only', elf], check=True, capture_output=True, text=True).stdout
    return parse_nm(txt, flashmap.HOT_END, flashmap.FLASH_BASE, flashmap.FLASH_END)


def selftest():
    # Fake nm text models the real `arm-none-eabi-nm -C -S --defined-only hds307s-fw` format (a release ELF of master), e.g.
    # `080445ee 0000047a t settings::fixed_file::open::<hds307s_fw::drive::Drive>`, `20006e9a 00004000 b hds307s_fw::pass::state::ARENA`
    hot, fb, fe = 0x08040000, 0x08000000, 0x08080000
    base = '\n'.join([
        '080300e4 00000122 t ui::tray::cell',
        '08035000 0000047a t settings::fixed_file::open::<hds307s_fw::drive::Drive>',
        '08041108 0000024e t <files::arb::Parser>::run::<x>',
        '0803ff00 00000010 t .Lanon.c9ae1.3',
        '08031000 00000020 t OUTLINED_FUNCTION_7',
        '08031020 00000020 t OUTLINED_FUNCTION_8',
        '08032000 00000100 t gone::fn',
        '08033000 00000000 t zero::size',
        '08033100 t $t.1',
        '20006e9a 00004000 b hds307s_fw::pass::state::ARENA',
    ])
    new = '\n'.join([
        '080300e4 00000222 t ui::tray::cell',                       # +256 fast
        '08044600 0000047a t settings::fixed_file::open::<hds307s_fw::drive::Drive>',   # moved, same size
        '08041108 0000024e t <files::arb::Parser>::run::<x>',
        '0803ff10 00000030 t .Lanon.77777.9',                        # +32 (hash and counter differ)
        '08031000 00000020 t OUTLINED_FUNCTION_70',
        '08031020 00000020 t OUTLINED_FUNCTION_81',
        '08050000 00000800 t hds307s_fw::new_feature',              # +2048 slow
        '08031100 00000040 t <ui::X as core::fmt::Debug>::fmt',     # +64 fast
        '20006e9a 00008000 b hds307s_fw::pass::state::ARENA',       # RAM: ignored
    ])
    b, n = parse_nm(base, hot, fb, fe), parse_nm(new, hot, fb, fe)
    d = diff(b, n)
    assert d[('hds307s_fw::new_feature', 'slow')] == 0x800
    assert d[('ui::tray::cell', 'fast')] == 0x100
    assert d[('.Lanon', 'fast')] == 0x20 and d[('gone::fn', 'fast')] == -0x100
    assert ('OUTLINED_FUNCTION', 'fast') not in d                    # same total, hash counters normalised
    k = ('settings::fixed_file::open::<hds307s_fw::drive::Drive>', )
    assert d[k + ('fast',)] == -0x47a and d[k + ('slow',)] == 0x47a  # zone move
    assert not any('ARENA' in x[0] or 'zero::size' in x[0] for x in d)
    assert crate('<ui::X as core::fmt::Debug>::fmt') == 'ui' and crate('<&mut core::fmt::W>::f') == 'core'
    assert crate('OUTLINED_FUNCTION') == '(local)' and crate('hds307s_fw::a::b') == 'hds307s_fw'
    c = per_crate(d)
    assert c['ui'] == {'fast': 0x100 + 0x40, 'slow': 0} and c['hds307s_fw'] == {'fast': 0, 'slow': 0x800}
    assert c['settings'] == {'fast': -0x47a, 'slow': 0x47a}
    assert unchanged(b, d, ['ui:256', 'files', 'settings']) == [('files', 0, 5)]
    assert unchanged(b, d, ['ui']) == [] and unchanged(b, d, ['ui:400']) == [('ui', 320, 400)]
    assert unchanged(b, diff(b, b), ['ui']) == [('ui', 0, 2)]
    r = report(d, 3).splitlines()
    assert r[1].split()[0] == '+2048' and r[1].split()[1] == 'slow' and r[2].split()[:2] == ['+1146', 'slow'] and r[3].split()[0] == '+256', r
    rs = '\n'.join(['  [ 2] .rodata_fast      PROGBITS        0800c930 00c930 032600 00 AXMS  0   0  8',
                    '  [ 5] .rodata           PROGBITS        0807b888 07b888 000000 00   A  0   0  4',
                    '  [ 7] .data             PROGBITS        20004210 084210 00001c 00  WA  0   0  4'])
    sec = parse_sections(rs)
    assert ends(sec) == (0x0800c930 + 0x32600, 0x0807b888 + 0x1c), ends(sec)
    sec2 = dict(sec, **{'.rodata_fast': (0x0800c930, 0x32600 + 1448), '.rodata': (0x0807b888 - 4224, 0)})
    el = end_lines(sec, sec2)
    assert el[0].split()[2] == '+1448' and el[1].split()[2] == '-4224', el
    sh = r[r.index('3 largest symbol shrinks (bytes, zone, symbol):') + 1].split()
    assert sh[:2] == ['-1146', 'fast'], sh   # settings::fixed_file::open moved out of fast (zone move)
    print('selftest ok')


def crate_table(symbols):
    """Print the flash bytes per crate of one ELF (symbols = nm_symbols), largest first, then the sum."""
    rows = per_crate(symbols)
    print('fast + slow = total, crate (symbol bytes; the sections also hold padding and unnamed data)')
    for name, r in sorted(rows.items(), key=lambda kv: -(kv[1]['fast'] + kv[1]['slow'])):
        print('%8d + %8d = %8d  %s' % (r['fast'], r['slow'], r['fast'] + r['slow'], name))
    fast, slow = sum(r['fast'] for r in rows.values()), sum(r['slow'] for r in rows.values())
    print('%8d + %8d = %8d  (sum)' % (fast, slow, fast + slow))


def main(argv):
    if argv[1:] == ['--selftest']:
        return selftest()
    top = 30
    if '--top' in argv:
        i = argv.index('--top')
        top = int(argv[i + 1])
        del argv[i:i + 2]
    expect = []
    if '--expect-change' in argv:
        i = argv.index('--expect-change')
        expect = [c for c in argv[i + 1].split(',') if c]
        del argv[i:i + 2]
    if argv[1:2] == ['--crates'] and len(argv) == 3:
        return crate_table(nm_symbols(argv[2]))
    if len(argv) != 3 or argv[1].startswith('-'):
        sys.exit(__doc__)
    print('\n'.join(end_lines(sections(argv[1]), sections(argv[2]))))
    base = nm_symbols(argv[1])
    d = diff(base, nm_symbols(argv[2]))
    print(report(d, top))
    stale = unchanged(base, d, expect)
    for c, changed, floor in stale:
        print('REFUSE: crate %s changed %d B < %d B: stale build? (touch its src/lib.rs, rebuild, re-run)' % (c, changed, floor))
    if stale:
        sys.exit(3)


if __name__ == '__main__':
    main(sys.argv)
