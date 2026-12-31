#!/usr/bin/env python3
"""size_diff.py BASE_ELF NEW_ELF [--top N] [--expect-change CRATE[:BYTES][,CRATE...]] | --crates ELF | --inlined ELF [--top N | --callee TEXT] | --selftest

BASE NEW: the hot-end and image-end deltas (end_lines), the N (default 30) largest flash symbol growths and shrinks between two release fw
ELFs with their zone (parse_nm), and the per-crate sum. A growth of 100 B or more also shows how often the function builds a RAM address,
base>new (ram_pairs): many more = the compiler rebuilds a constant address at each use, not new code. --expect-change: exit 3 REFUSE when a named crate did not change (unchanged).
--crates ELF: the flash bytes of one ELF per crate (symbol sizes, fast / slow / total), largest first, and the sum.
--inlined ELF: the functions inlined into two or more cold callers, largest total first (inlined_table); --callee TEXT lists the cold copies
of the callees named like TEXT. Reads the ELFs (nm, objdump, readelf, llvm-dwarfdump), writes nothing."""
import os, re, subprocess, sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import flashmap

NM = 'arm-none-eabi-nm'
RAM_COLUMN_FROM = 100   # bytes of growth from which the report shows the RAM addresses a function builds
DIS_HEAD = re.compile(r'^[0-9a-f]{8} <(.*)>:$')
DIS_MOVT = re.compile(r'\tmovt[a-z]*\t\w+, #(\d+)')   # with the condition of an IT block: movtne


def norm(name):
    """Strip toolchain hashes / counters so the same symbol matches across two builds."""
    name = re.sub(r'::h[0-9a-f]{16}$', '', name)
    name = re.sub(r'^(\.L(?:anon|switch\.table|str|__unnamed))[.\w$]*$', r'\1', name)
    name = re.sub(r'^(OUTLINED_FUNCTION)(?:_\d+)+$', r'\1', name)
    return name


def crate(name):
    m = re.match(r'[<&\[\(\s]*(?:dyn |mut |const )?([A-Za-z_][A-Za-z0-9_]*)::', name)
    return m.group(1) if m else '(local)'


def parse_nm(text, hot_end, flash_base, flash_end):
    """nm -C -S lines `ADDR SIZE TYPE NAME`; returns {(name, zone): bytes}. Mapping symbols have no size column: skipped.
    Names at one address with one size (aliases: __aeabi_memmove and __aeabi_memmove4) are one object, counted once under
    the smallest name (the same in every ELF, whatever order nm printed them).
    Zones: fast = below HOT_END (flashmap.py: zero-wait flash), slow = HOT_END .. FLASH_END; RAM symbols (address outside flash) are skipped.
    A symbol is keyed by (demangled name, zone), so a move between zones shows as growth in one and shrink in the other. Other names that
    are equal after `norm` (generics, .Lanon.<hash>.N, OUTLINED_FUNCTION_N) are summed."""
    at = {}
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
        at[addr, size] = min(norm(p[3]), at.get((addr, size), norm(p[3])))
    out = {}
    for (addr, size), name in at.items():
        key = (name, 'fast' if addr < hot_end else 'slow')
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


def ram_pairs(lines):
    """`objdump -d -C --no-show-raw-insn` lines -> {name: movw/movt pairs that build a RAM address (0x2.......)}; names as in parse_nm.
    Only the movt is counted: it holds the upper half of the address, and each pair has one."""
    out, name = {}, None
    for line in lines:
        m = DIS_HEAD.match(line)
        if m:
            name = norm(m.group(1))
        elif name and (m := DIS_MOVT.search(line)) and int(m.group(1)) >> 12 == 2:
            out[name] = out.get(name, 0) + 1
    return out


def elf_ram_pairs(elf):
    txt = subprocess.run(['arm-none-eabi-objdump', '-d', '-C', '--no-show-raw-insn', elf], check=True, capture_output=True, text=True).stdout
    return ram_pairs(txt.splitlines())


def report(deltas, top, base_ram, new_ram):
    lines = ['%d largest symbol growths (bytes, zone = symbol address vs 0x08040000, RAM addresses built base>new from +%d B, symbol):'
             % (top, RAM_COLUMN_FROM)]
    for (name, zone), v in sorted(deltas.items(), key=lambda kv: (-kv[1], kv[0]))[:top]:
        if v <= 0:
            break
        ram = '%d>%d' % (base_ram.get(name, 0), new_ram.get(name, 0)) if v >= RAM_COLUMN_FROM else ''
        lines.append('%+8d  %-4s  %7s  %s' % (v, zone, ram, name[:140]))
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
    """Specs 'crate' or 'crate:bytes' whose changed bytes (sum |delta|) are below the floor: [(crate, changed, floor)].
    The default floor is 1 % of the crate's bytes in BASE; a trial of one function gives its own (`ui:32`). A named crate below its floor is a
    stale reflinked build (example: a trial of ui at another opt-level that changed one ui symbol of 8 B): touch the crate's src/lib.rs, build
    again, run again. Quoted size trials use it."""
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
    """The two lines on the ELF section headers: these ends move the fast and total margins of stack_frames.sh; the symbol tables do not."""
    (bh, bi), (nh, ni) = ends(base_sec), ends(new_sec)
    return ['hot-end delta   %+d B (.rodata_fast end 0x%08x -> 0x%08x; fast margin changes by the opposite)' % (nh - bh, bh, nh),
            'image-end delta %+d B (.rodata end + .data size 0x%08x -> 0x%08x; total margin changes by the opposite)' % (ni - bi, bi, ni)]


def sections(elf):
    return parse_sections(subprocess.run(['arm-none-eabi-readelf', '-SW', elf], check=True, capture_output=True, text=True).stdout)


def nm_symbols(elf):
    txt = subprocess.run([NM, '-C', '-S', '--defined-only', elf], check=True, capture_output=True, text=True).stdout
    return parse_nm(txt, flashmap.HOT_END, flashmap.FLASH_BASE, flashmap.FLASH_END)


INL_DIE = re.compile(r'^0x[0-9a-f]+:(\s+)DW_TAG_(\w+)')
INL_RANGE = re.compile(r'^\s*\[0x([0-9a-f]+), 0x([0-9a-f]+)\)')
NAME_RANK = {'DW_AT_name': 1, 'DW_AT_specification': 2, 'DW_AT_linkage_name': 3, 'DW_AT_abstract_origin': 4}
INL_ATTR = re.compile(r'^\s+(DW_AT_\w+)\t\((.*)$')


def inlined_sites(lines, hot_end):
    """`llvm-dwarfdump --debug-info` text -> [(callee, caller, bytes, 'file:line' of the call)]: one row per inlined_subroutine whose code starts at or
    above hot_end. Names are the (mangled) names llvm-dwarfdump prints after an abstract_origin / linkage name. bytes = the ranges
    of the inline minus the ranges of the inlines directly inside it. caller = the enclosing concrete subprogram."""
    stack, out, cur = [], [], None   # stack entries: dict(depth, tag, name, rng, kids)
    attr = None

    def close(d):
        if d['tag'] != 'inlined_subroutine' or not d['rng']:
            return
        own = sum(b - a for a, b in d['rng'])
        inl = next((e for e in reversed(d['up']) if e['tag'] == 'inlined_subroutine'), None)
        if inl:
            inl['kids'] += own
        sub = next((e for e in reversed(d['up']) if e['tag'] == 'subprogram'), None)
        if sub and d['rng'][0][0] >= hot_end and own - d['kids'] > 0:
            out.append((d['name'], sub['name'], own - d['kids'], '%s:%s' % (d['file'], d['line'])))

    for line in lines:
        m = INL_DIE.match(line)
        if m:
            depth = len(m.group(1))
            while stack and stack[-1]['depth'] >= depth:
                close(stack.pop())
            cur = {'depth': depth, 'tag': m.group(2), 'name': '?', 'rng': [], 'kids': 0, 'up': list(stack), 'lo': None, 'rank': 0, 'file': '', 'line': ''}
            stack.append(cur)
            attr = None
            continue
        if cur is None:
            continue
        a = INL_ATTR.match(line)
        if a:
            attr = a.group(1)
            val = a.group(2)
            q = re.search(r'"([^"]*)"', val)
            if q and attr in NAME_RANK and NAME_RANK[attr] > cur['rank']:
                cur['name'], cur['rank'] = q.group(1), NAME_RANK[attr]
            elif attr == 'DW_AT_call_file' and q:
                cur['file'] = q.group(1).rsplit('/mcu/', 1)[-1]
            elif attr == 'DW_AT_call_line':
                cur['line'] = val.split(')')[0]
            elif attr == 'DW_AT_low_pc':
                cur['lo'] = int(val.split(')')[0], 16)
            elif attr == 'DW_AT_high_pc' and cur['lo'] is not None:
                hi = int(val.split(')')[0], 16)
                cur['rng'].append((cur['lo'], hi if hi > cur['lo'] else cur['lo'] + hi))
            continue
        r = INL_RANGE.match(line)
        if r and attr == 'DW_AT_ranges':
            cur['rng'].append((int(r.group(1), 16), int(r.group(2), 16)))
    while stack:
        close(stack.pop())
    return out


def demangle(names):
    """{mangled: demangled} through arm-none-eabi-c++filt (the -C of nm)."""
    names = sorted(set(names))
    if not names:
        return {}
    txt = subprocess.run(['arm-none-eabi-c++filt'], input='\n'.join(names) + '\n', check=True, capture_output=True, text=True).stdout
    return dict(zip(names, (re.sub(r'\[[0-9a-f]{12,16}\]', '', n) for n in txt.splitlines())))


def inlined_table(sites, top):
    """[(callee, caller, bytes, call site)] -> lines of the --inlined report (callees with >= 2 different cold callers).
    Cold = the inlined code lies at or above HOT_END (the .text_fmt_slow zone). Columns: total bytes of all cold copies (without nested
    inlines), copies (cold sites), cold callers, bytes of the largest copy, the callee. The ceiling of outlining the callee is
    total - largest - 4 B x copies (one body kept, a `bl` per site)."""
    dm = demangle([x[0] for x in sites] + [x[1] for x in sites])
    by = {}
    for callee, caller, size, _ in sites:
        by.setdefault(dm[callee], []).append((dm[caller], size))
    rows = []
    for callee, v in by.items():
        callers = {c for c, _ in v}
        if len(callers) < 2:
            continue
        total, big = sum(s for _, s in v), max(s for _, s in v)
        rows.append((total, len(v), len(callers), big, total - big - 4 * len(v), callee))
    rows.sort(key=lambda r: (-r[0], r[5]))
    lines = ['%7s %6s %7s %7s %8s  %s' % ('total', 'copies', 'callers', 'largest', 'ceiling', 'callee (cold copies only, bytes)')]
    lines += ['%7d %6d %7d %7d %8d  %s' % (r[:5] + (r[5][:150],)) for r in rows[:top]]
    return lines


def inlined_where(sites, text):
    """The cold copies of the callees whose demangled name holds `text`: bytes, call site file:line, caller."""
    dm = demangle([x[0] for x in sites] + [x[1] for x in sites])
    return ['%5d  %-40s  %s' % (size, at[-40:], dm[caller][:100]) for callee, caller, size, at in sorted(sites, key=lambda x: (x[3], x[1]))
            if text in dm[callee]]


def dwarf_lines(elf):
    p = subprocess.Popen(['llvm-dwarfdump', '--debug-info', elf], stdout=subprocess.PIPE, text=True, errors='replace')
    yield from p.stdout
    if p.wait():
        sys.exit('llvm-dwarfdump failed on ' + elf)


def inlined_selftest():
    """A small ELF built here: three cold functions inline `big` (a loop with a store that stays one body), one inlines `once`;
    GCC DWARF, linked at 0x08050000 (above HOT_END). Known content: big is inlined into f1 f2 f3 (3 callers), once into f1 only."""
    import tempfile
    d = tempfile.mkdtemp(prefix='size_diff_inl.')
    src = os.path.join(d, 't.c')
    with open(src, 'w') as f:
        f.write('volatile int g;\n'
                'static inline __attribute__((always_inline)) void big(int n) { for (int i = 0; i < n; i++) { g = g * 3 + i; g ^= n; } }\n'
                'static inline __attribute__((always_inline)) void once(int n) { g = n; g += 7; g *= 5; }\n'
                '__attribute__((noinline)) void f1(int n) { big(n); once(n); }\n'
                '__attribute__((noinline)) void f2(int n) { big(n + 1); }\n'
                '__attribute__((noinline)) void f3(int n) { big(n + 2); }\n'
                'void _start(void) { f1(1); f2(2); f3(3); }\n')
    elf = os.path.join(d, 't.elf')
    subprocess.run(['arm-none-eabi-gcc', '-mcpu=cortex-m4', '-mthumb', '-O2', '-g', '-nostdlib', '-nostartfiles', '-Wl,-Ttext=0x08050000',
                    '-o', elf, src], check=True, capture_output=True, text=True)
    sites = inlined_sites(dwarf_lines(elf), flashmap.HOT_END)
    dm = demangle([s[0] for s in sites] + [s[1] for s in sites])
    cal = {}
    line_of = {'f1': 4, 'f2': 5, 'f3': 6}     # the source line of each caller, which holds the call
    for callee, caller, size, at in sites:
        assert size > 0 and at.endswith('t.c:%d' % line_of[dm[caller]]), (callee, caller, at)
        cal.setdefault(dm[callee], set()).add(dm[caller])
    assert cal == {'big': {'f1', 'f2', 'f3'}, 'once': {'f1'}}, cal
    lines = inlined_table(sites, 10)
    assert len(lines) == 2 and lines[1].split()[1:3] == ['3', '3'] and lines[1].split()[-1] == 'big', lines
    # hot_end above the code: nothing is cold
    hi = inlined_sites(dwarf_lines(elf), 0x08060000)
    assert hi == [], hi


def selftest():
    # Fake nm text in the format of `arm-none-eabi-nm -C -S --defined-only hds307s-fw` on a release
    # ELF: address, size, type letter, demangled name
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
        # moved, same size
        '08044600 0000047a t settings::fixed_file::open::<hds307s_fw::drive::Drive>',
        '08041108 0000024e t <files::arb::Parser>::run::<x>',
        '0803ff10 00000030 t .Lanon.77777.9',                        # +32 (hash and counter differ)
        '08031000 00000020 t OUTLINED_FUNCTION_70',
        '08031020 00000020 t OUTLINED_FUNCTION_2_8',
        '08050000 00000800 t hds307s_fw::new_feature',              # +2048 slow
        '08031100 00000040 t <ui::X as core::fmt::Debug>::fmt',     # +64 fast
        '20006e9a 00008000 b hds307s_fw::pass::state::ARENA',       # RAM: ignored
    ])
    b, n = parse_nm(base, hot, fb, fe), parse_nm(new, hot, fb, fe)
    names = ['__aeabi_memmove8', '__aeabi_memmove', '__aeabi_memmove4']
    alias = '\n'.join('08031140 00000004 T ' + name for name in names)
    assert parse_nm(alias, hot, fb, fe) == {('__aeabi_memmove', 'fast'): 4}   # one size, not three
    other = alias + '\n08031140 00000008 T x'              # same address, another size: own symbol
    assert parse_nm(other, hot, fb, fe)[('x', 'fast')] == 8
    d = diff(b, n)
    assert d[('hds307s_fw::new_feature', 'slow')] == 0x800
    assert d[('ui::tray::cell', 'fast')] == 0x100
    assert d[('.Lanon', 'fast')] == 0x20 and d[('gone::fn', 'fast')] == -0x100
    # same total, hash counters normalised
    assert ('OUTLINED_FUNCTION', 'fast') not in d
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
    # lines of `pass_take_run` in a release ELF; the peripheral address (movt 16384) is no RAM address
    ram = ram_pairs(['080300e4 <ui::tray::cell>:', ' 80300e8:\tmovw\tr0, #19136\t@ 0x4ac0', ' 80300ec:\tmovt\tr0, #8192\t@ 0x2000',
                     ' 80300f0:\tmovt\tr1, #16384\t@ 0x4000', '08031000 <OUTLINED_FUNCTION_7>:', ' 8031000:\tmovt\tr2, #8193\t@ 0x2001'])
    assert ram == {'ui::tray::cell': 1, 'OUTLINED_FUNCTION': 1}, ram
    r = report(d, 4, {}, ram).splitlines()
    assert r[3].split()[2:] == ['0>1', 'ui::tray::cell'] and r[4].split()[2:] == ['<ui::X', 'as', 'core::fmt::Debug>::fmt'], r
    assert r[1].split()[0] == '+2048' and r[1].split()[1] == 'slow' and r[2].split()[:2] == ['+1146', 'slow'] and r[3].split()[0] == '+256', r
    rs = '\n'.join(['  [ 2] .rodata_fast      PROGBITS        0800c930 00c930 032600 00 AXMS  0   0  8',
                    '  [ 5] .rodata           PROGBITS        0807b888 07b888 000000 00   A  0   0  4',
                    '  [ 7] .data             PROGBITS        20004210 084210 00001c 00  WA  0   0  4'])
    sec = parse_sections(rs)
    assert ends(sec) == (0x0800c930 + 0x32600, 0x0807b888 + 0x1c), ends(sec)
    sec2 = dict(sec, **{'.rodata_fast': (0x0800c930, 0x32600 + 1448), '.rodata': (0x0807b888 - 4224, 0)})
    el = end_lines(sec, sec2)
    assert el[0].split()[2] == '+1448' and el[1].split()[2] == '-4224', el
    sh = r[r.index('4 largest symbol shrinks (bytes, zone, symbol):') + 1].split()
    # settings::fixed_file::open moved out of fast (zone move)
    assert sh[:2] == ['-1146', 'fast'], sh
    inlined_selftest()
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
    if argv[1:2] == ['--inlined'] and len(argv) == 5 and argv[3] == '--callee':
        return print('\n'.join(inlined_where(inlined_sites(dwarf_lines(argv[2]), flashmap.HOT_END), argv[4])))
    if argv[1:2] == ['--inlined'] and len(argv) == 3:
        return print('\n'.join(inlined_table(inlined_sites(dwarf_lines(argv[2]), flashmap.HOT_END), top)))
    if argv[1:2] == ['--crates'] and len(argv) == 3:
        return crate_table(nm_symbols(argv[2]))
    if len(argv) != 3 or argv[1].startswith('-'):
        sys.exit(__doc__)
    print('\n'.join(end_lines(sections(argv[1]), sections(argv[2]))))
    base = nm_symbols(argv[1])
    d = diff(base, nm_symbols(argv[2]))
    print(report(d, top, elf_ram_pairs(argv[1]), elf_ram_pairs(argv[2])))
    stale = unchanged(base, d, expect)
    for c, changed, floor in stale:
        print('REFUSE: crate %s changed %d B < %d B: stale build? (touch its src/lib.rs, rebuild, re-run)' % (c, changed, floor))
    if stale:
        sys.exit(3)


if __name__ == '__main__':
    main(sys.argv)
