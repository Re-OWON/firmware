#!/usr/bin/env python3
"""link_cold.py: the fw linker (mcu/.cargo/config.toml `linker`), a two-pass wrapper around rust-lld.

Why: memory.x fills the hot zone (.rodata_fast, zero-wait flash) by name pattern. Anonymous literals
(`.rodata..Lanon.<hash>.N`) and LLVM-outlined code (`.text.OUTLINED_FUNCTION_N`) carry no module in their names and change
with every source edit, so no hand-kept pattern can send the ones only cold code uses to the cold block. This script decides
it at link time from who references the bytes:
  pass 1: the rustc link line + `-Map` + `--emit-relocs` into <out>.linkcold/pass1.{elf,map}, with an empty cold_auto.x;
     the symbol _link_cold_first_pass is set: nothing is moved yet, so memory.x does not limit
     the fast block;
  analysis: every relocation of an allocated section is an edge (input section holding the location -> input section holding
     the target). Cold = the input sections placed in .text_fmt_slow. A candidate (`.rodata..Lanon.*`,
     `.rodata..Lswitch.table.*`, `.text.OUTLINED_FUNCTION_*`, outside .text_fmt_slow, name unique in the map) moves when it
     has at least one referrer and every referrer is in .text_fmt_slow, already moved, or in the output section .text (no
     address test); repeated to a fixpoint (literal tables pointing at literals, outlined code using literals). Rule: it
     moves unless a referrer lies in the hot zone, the vector table or .data; unlisted .text does not keep it hot.
     Unreferenced sections stay; named .rodata.* sections and ordinary functions are never candidates.
  pass 2: the unchanged link line with cold_auto.x = one `*(<exact name>)` per moved section (memory.x INCLUDEs it as the
     first statement of the .text_fmt_slow block) and `-Map` into <out>.linkcold/pass2.map; FAIL (exit 1, output removed)
     when a listed name is not an input section of .text_fmt_slow in pass 2.
Same objects in both passes, so the list always fits the build. A link whose pass-1 map has no .text_fmt_slow output section
gets pass 2 with an empty cold_auto.x (plain link). Kept per link in <out>.linkcold/: pass1.elf, pass1.map, cold_auto.x,
pass2.map, summary.txt (byte census of the moves).

Usage:
  link_cold.py [-flavor gnu] <ld.lld args...>       linker mode (rustc calls it; rust-lld = $LINK_COLD_LLD or the sysroot's
                                                    rustlib/<host>/bin/rust-lld found from rustc's `-L .../lib/rustlib/<t>/lib`)
  link_cold.py --analyse PASS1_ELF PASS1_MAP [--list] census of an --emit-relocs ELF + its map (no link); --list prints names
  link_cold.py --check-listed COLD_AUTO_X PASS2_MAP the pass-2 check alone (exit 1 + names when one matches no section)
  link_cold.py --selftest                           synthetic map / ELF tests of parser, decoder, fixpoint and check
"""
import bisect, glob, os, re, shutil, struct, subprocess, sys

COLD_OUT = '.text_fmt_slow'
TEXT_OUT = '.text'  # unlisted code: no hot-zone pattern matched it, so it does not keep a candidate hot
CAND_RE = re.compile(r'^(\.rodata\.\.Lanon\.|\.rodata\.\.Lswitch\.table\.|\.text\.OUTLINED_FUNCTION_)')
INCLUDE_NAME = 'cold_auto.x'
# set in pass 1 only: mcu/fw/memory.x then does not limit the fast block (unsorted literals)
FIRST_PASS_SYMBOL = '_link_cold_first_pass'

# ---------------------------------------------------------------------------------------------------------------- map

MAP_LINE = re.compile(r'^\s*([0-9a-f]+)\s+([0-9a-f]+)\s+([0-9a-f]+)\s+(\d+) (.*)$')


class InSec:
    __slots__ = ('out', 'addr', 'size', 'file', 'name')

    def __init__(self, out, addr, size, file, name):
        self.out, self.addr, self.size, self.file, self.name = out, addr, size, file, name


def parse_map(text):
    """ld.lld -Map: columns VMA LMA Size Align, then Out (no indent) / In (8 spaces) / Symbol (16 spaces).
    Returns ([InSec], {output section name: (vma, size)})."""
    secs, outs, out = [], {}, None
    for line in text.splitlines():
        m = MAP_LINE.match(line)
        if not m:
            continue
        rest = m.group(5)
        ind = len(rest) - len(rest.lstrip(' '))
        t = rest.strip()
        if ind == 0:
            out = t if (t.startswith('.') and ' ' not in t) else None
            if out is not None:
                outs[out] = (int(m.group(1), 16), int(m.group(3), 16))
        elif ind == 8 and out is not None and t.endswith(')') and ':(' in t:
            k = t.rfind(':(')
            secs.append(InSec(out, int(m.group(1), 16), int(m.group(3), 16), t[:k], t[k + 2:-1]))
    return secs, outs


# ---------------------------------------------------------------------------------------------------------------- ELF32

SHT_SYMTAB, SHT_REL, SHF_ALLOC = 2, 9, 2
STT_FUNC, STT_SECTION = 2, 3
R_ARM_ABS32, R_ARM_THM_CALL, R_ARM_THM_JUMP24 = 2, 10, 30
R_ARM_THM_JUMP19, R_ARM_THM_MOVW_ABS_NC, R_ARM_THM_MOVT_ABS = 51, 47, 48
R_ARM_NONE, R_ARM_V4BX = 0, 40


class Elf:
    """Minimal little-endian ELF32 reader: sections, symtab, REL entries of allocated sections."""

    def __init__(self, data):
        if data[:4] != b'\x7fELF' or data[4] != 1 or data[5] != 1:
            raise ValueError('not a little-endian ELF32 file')
        self.data = data
        shoff, = struct.unpack_from('<I', data, 0x20)
        shentsize, shnum, shstrndx = struct.unpack_from('<HHH', data, 0x2e)
        self.sh = []
        for i in range(shnum):
            name, typ, flags, addr, off, size, link, info, align, entsize = struct.unpack_from(
                '<IIIIIIIIII', data, shoff + i * shentsize)
            self.sh.append(dict(name=name, type=typ, flags=flags, addr=addr, off=off, size=size, link=link, info=info,
                                entsize=entsize))
        strtab = self.sh[shstrndx]
        for s in self.sh:
            s['name'] = self._str(strtab, s['name'])

    def _str(self, sec, off):
        b = self.data[sec['off'] + off:self.data.index(b'\0', sec['off'] + off)]
        return b.decode('latin-1')

    def symbols(self):
        """[(name, value, type, shndx)] of the (one) SHT_SYMTAB."""
        for s in self.sh:
            if s['type'] == SHT_SYMTAB:
                strs = self.sh[s['link']]
                out = []
                for i in range(s['size'] // 16):
                    nm, val, size, info, other, shndx = struct.unpack_from('<IIIBBH', self.data, s['off'] + i * 16)
                    out.append((self._str(strs, nm), val, info & 15, shndx))
                return out
        raise ValueError('no symbol table (link with --emit-relocs keeps it; strip removed it?)')

    def read(self, addr, n):
        """n bytes at virtual address addr from the allocated PROGBITS section holding it, None when unmapped."""
        for s in self.sh:
            if s['flags'] & SHF_ALLOC and s['type'] == 1 and s['addr'] <= addr and addr + n <= s['addr'] + s['size']:
                o = s['off'] + addr - s['addr']
                return self.data[o:o + n]
        return None

    def relocs(self):
        """[(r_offset VA, type, symbol index)] of every REL section that applies to an allocated section."""
        out = []
        for s in self.sh:
            if s['type'] != SHT_REL or not (self.sh[s['info']]['flags'] & SHF_ALLOC):
                continue
            for i in range(s['size'] // 8):
                off, info = struct.unpack_from('<II', self.data, s['off'] + i * 8)
                out.append((off, info & 0xff, info >> 8))
        return out


def thm_branch_target(p, hw1, hw2):
    """BL / B.W (T4) / BLX target of the 32-bit Thumb branch at p (ARM ARM A7.7.18 / A7.7.12)."""
    s = (hw1 >> 10) & 1
    i1 = 1 - (((hw2 >> 13) & 1) ^ s)
    i2 = 1 - (((hw2 >> 11) & 1) ^ s)
    imm = (s << 24) | (i1 << 23) | (i2 << 22) | ((hw1 & 0x3ff) << 12) | ((hw2 & 0x7ff) << 1)
    if s:
        imm -= 1 << 25
    base = p + 4
    if not (hw2 >> 12) & 1:  # BLX: target ARM state, PC aligned to 4
        base &= ~3
    return base + imm


def thm_b19_target(p, hw1, hw2):
    """B<c>.W (T3) target."""
    s = (hw1 >> 10) & 1
    imm = (s << 20) | (((hw2 >> 11) & 1) << 19) | (((hw2 >> 13) & 1) << 18) | ((hw1 & 0x3f) << 12) | ((hw2 & 0x7ff) << 1)
    if s:
        imm -= 1 << 21
    return p + 4 + imm


def thm_mov_imm16(hw1, hw2):
    """imm16 of a Thumb-2 MOVW / MOVT (T3)."""
    return ((hw1 & 0xf) << 12) | (((hw1 >> 10) & 1) << 11) | (((hw2 >> 12) & 7) << 8) | (hw2 & 0xff)


class Index:
    """Address -> input section lookup over the map (allocated, non-empty input sections)."""

    def __init__(self, secs):
        self.secs = sorted((s for s in secs if s.size > 0 and s.addr != 0), key=lambda s: (s.addr, s.size))
        self.starts = [s.addr for s in self.secs]

    def at(self, a):
        """Index of the input section holding address a, None outside all of them."""
        i = bisect.bisect_right(self.starts, a) - 1
        return i if i >= 0 and a < self.secs[i].addr + self.secs[i].size else None


def edges(elf, idx):
    """{target input-section index: set(referrer input-section indexes)} from the relocations of an --emit-relocs ELF.
    Named symbols give the target by value (thumb bit cleared for code); section symbols by decoding the linked bytes.
    Returns (refs, unresolved list of (location, type, symbol, referrer index))."""
    syms = elf.symbols()
    rels = elf.relocs()
    refs, unresolved = {}, []
    movw = {}  # (referrer, sym) -> low half of a section-symbol MOVW, paired with the next MOVT of the same symbol
    for p, typ, si in sorted(rels):
        if typ in (R_ARM_NONE, R_ARM_V4BX):
            continue
        src = idx.at(p)
        name, val, stt, shndx = syms[si]
        tgt_addr = None
        if stt != STT_SECTION and shndx != 0:
            tgt_addr = val & ~1 if stt == STT_FUNC else val
        else:
            b = elf.read(p, 4)
            if b is not None:
                hw1, hw2 = struct.unpack('<HH', b)
                if typ == R_ARM_ABS32:
                    tgt_addr = struct.unpack('<I', b)[0]
                elif typ in (R_ARM_THM_CALL, R_ARM_THM_JUMP24):
                    tgt_addr = thm_branch_target(p, hw1, hw2)
                elif typ == R_ARM_THM_JUMP19:
                    tgt_addr = thm_b19_target(p, hw1, hw2)
                elif typ == R_ARM_THM_MOVW_ABS_NC:
                    movw[(src, si)] = thm_mov_imm16(hw1, hw2)
                    continue
                elif typ == R_ARM_THM_MOVT_ABS and (src, si) in movw:
                    tgt_addr = (thm_mov_imm16(hw1, hw2) << 16) | movw.pop((src, si))
        if tgt_addr is None:
            unresolved.append((p, typ, name, src))
            continue
        tgt = idx.at(tgt_addr)
        if tgt is None and tgt_addr & 1:  # function pointer to a section symbol: thumb bit set
            tgt = idx.at(tgt_addr & ~1)
        if tgt is None or tgt == src:
            continue
        refs.setdefault(tgt, set()).add(src)
    for (src, si), _ in movw.items():
        unresolved.append((None, R_ARM_THM_MOVW_ABS_NC, syms[si][0], src))
    return refs, unresolved


def cold_set(secs, refs, unresolved_hot):
    """Fixpoint: indexes of candidate input sections with >= 1 referrer, every referrer cold (in COLD_OUT or moved) or in
    the output section TEXT_OUT (unlisted .text; a referrer in the hot zone, the vector table or .data, or unknown, keeps it).
    unresolved_hot: True when a non-cold location holds a relocation whose target is unknown (then nothing moves)."""
    names = {}
    for s in secs:
        names[s.name] = names.get(s.name, 0) + 1
    cold = {i for i, s in enumerate(secs) if s.out == COLD_OUT}
    cand = [i for i, s in enumerate(secs)
            if s.out != COLD_OUT and CAND_RE.match(s.name) and names[s.name] == 1 and s.size > 0]
    if unresolved_hot:
        return set(), cand
    moved = set()
    changed = True
    while changed:
        changed = False
        for i in cand:
            if i in moved:
                continue
            r = refs.get(i)
            if r and all(j is not None and (j in cold or j in moved or secs[j].out == TEXT_OUT) for j in r):
                moved.add(i)
                changed = True
    return moved, cand


def analyse(elf_bytes, map_text):
    secs, outs = parse_map(map_text)
    idx = Index(secs)
    # Index renumbers: work on idx.secs from here
    secs = idx.secs
    refs, unresolved = edges(Elf(elf_bytes), idx)
    hot_unres = [u for u in unresolved if u[3] is None or secs[u[3]].out != COLD_OUT]
    moved, cand = cold_set(secs, refs, bool(hot_unres))
    return secs, outs, refs, unresolved, hot_unres, moved, cand


def census(secs, refs, unresolved, hot_unres, moved, cand):
    def total(ix, pfx):
        ix = [i for i in ix if secs[i].name.startswith(pfx)]
        return len(ix), sum(secs[i].size for i in ix)
    lines = []
    for pfx, tag in (('.rodata..Lanon.', 'anonymous literals'), ('.text.OUTLINED_FUNCTION_', 'outlined functions'),
                     ('.rodata..Lswitch.table.', 'switch tables')):
        n, b = total(cand, pfx)
        nm, bm = total(moved, pfx)
        unref = [i for i in cand if secs[i].name.startswith(pfx) and not refs.get(i)]
        lines.append('%s: %d candidate sections %d B; moved to %s %d sections %d B; unreferenced (stay) %d sections %d B'
                     % (tag, n, b, COLD_OUT, nm, bm, len(unref), sum(secs[i].size for i in unref)))
    lines.append('relocations with unresolved target: %d (in non-cold sections: %d)' % (len(unresolved), len(hot_unres)))
    for u in hot_unres[:10]:
        lines.append('  unresolved at %s type %d sym %s' % (hex(u[0]) if u[0] is not None else '?', u[1], u[2]))
    return lines


def render_include(secs, moved):
    """cold_auto.x text: one exact input-section name per line, in pass-1 address order (deterministic)."""
    out = ['/* generated by toolchain/flash/link_cold.py (pass 1 of this link): input sections whose every referrer is cold */']
    for i in sorted(moved, key=lambda i: (secs[i].addr, secs[i].name)):
        out.append('    *(%s)' % secs[i].name)
    return '\n'.join(out) + '\n'


def listed_names(text):
    return re.findall(r'^\s*\*\(([^)\s]+)\)\s*$', text, re.M)


def check_listed(include_text, map2_text):
    """Names of cold_auto.x that are not an input section of COLD_OUT in the pass-2 map."""
    secs, _ = parse_map(map2_text)
    cold = {s.name for s in secs if s.out == COLD_OUT}
    return [n for n in listed_names(include_text) if n not in cold]


# ---------------------------------------------------------------------------------------------------------------- link

def expand_args(args):
    """rustc response files (@path): one argument per line, backslash escapes."""
    out = []
    for a in args:
        if a.startswith('@') and os.path.isfile(a[1:]):
            for line in open(a[1:], encoding='utf-8').read().splitlines():
                out.append(re.sub(r'\\(.)', r'\1', line))
        else:
            out.append(a)
    return out


def find_lld(args):
    env = os.environ.get('LINK_COLD_LLD')
    if env:
        return env
    for a in args:  # -L <sysroot>/lib/rustlib/<t>/lib or the compiler_builtins rlib path below it
        m = re.match(r'^(?:-L)?(/.*)/lib/rustlib/[^/]+/lib(?:/|$)', a)
        if m:
            hits = sorted(glob.glob(os.path.join(m.group(1), 'lib', 'rustlib', '*', 'bin', 'rust-lld')))
            if hits:
                return hits[0]
    sys.exit('link_cold.py: rust-lld not found (no <sysroot>/lib/rustlib/<target>/lib path in the link line); set LINK_COLD_LLD')


def output_path(args):
    for i, a in enumerate(args):
        if a == '-o' and i + 1 < len(args):
            return i + 1
        if a.startswith('-o') and len(a) > 2:
            return None
    return None


def run(cmd, log):
    r = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    with open(log, 'wb') as f:
        f.write(r.stdout)
    if r.returncode:
        sys.stderr.write(r.stdout.decode('utf-8', 'replace'))
    return r.returncode


def link(argv):
    args = expand_args(argv)
    if args[:1] != ['-flavor']:
        args = ['-flavor', 'gnu'] + args
    lld = find_lld(args)
    oi = output_path(args)
    if oi is None:
        sys.exit('link_cold.py: no `-o OUTPUT` in the link line')
    out = args[oi]
    work = out + '.linkcold'
    for sub in ('p1', 'p2'):
        os.makedirs(os.path.join(work, sub), exist_ok=True)
    head = '/* link_cold.py pass 1: empty */\n'
    with open(os.path.join(work, 'p1', INCLUDE_NAME), 'w') as f:
        f.write(head)
    # pass 1: own output, map, relocations kept; -L first so its cold_auto.x wins over any other on the search path
    p1 = list(args)
    p1[oi] = os.path.join(work, 'pass1.elf')
    p1 = [lld] + p1[:2] + ['-L', os.path.join(work, 'p1')] + p1[2:] + [
        '-Map', os.path.join(work, 'pass1.map'), '--emit-relocs',
        '--defsym=%s=1' % FIRST_PASS_SYMBOL]
    rc = run(p1, os.path.join(work, 'pass1.log'))
    if rc:
        return rc
    with open(os.path.join(work, 'pass1.map')) as f:
        map1 = f.read()
    with open(os.path.join(work, 'pass1.elf'), 'rb') as f:
        elf1 = f.read()
    _, outs = parse_map(map1)
    if COLD_OUT in outs:
        secs, outs, refs, unres, hot_unres, moved, cand = analyse(elf1, map1)
        text = render_include(secs, moved)
        summary = census(secs, refs, unres, hot_unres, moved, cand)
    else:
        text, summary = head, ['no %s output section: plain link' % COLD_OUT]
    with open(os.path.join(work, 'p2', INCLUDE_NAME), 'w') as f:
        f.write(text)
    shutil.copyfile(os.path.join(work, 'p2', INCLUDE_NAME), os.path.join(work, INCLUDE_NAME))
    with open(os.path.join(work, 'summary.txt'), 'w') as f:
        f.write('\n'.join(summary) + '\n')
    # pass 2: the rustc link line unchanged (+ the generated fragment's dir first, + a map for the check)
    p2 = [lld] + args[:2] + ['-L', os.path.join(work, 'p2')] + args[2:] + ['-Map', os.path.join(work, 'pass2.map')]
    rc = run(p2, os.path.join(work, 'pass2.log'))
    if rc:
        return rc
    with open(os.path.join(work, 'pass2.map')) as f:
        bad = check_listed(text, f.read())
    if bad:
        os.remove(out)
        sys.stderr.write('link_cold.py: FAIL %d listed name(s) of %s match no input section of %s in pass 2: %s\n'
                         % (len(bad), INCLUDE_NAME, COLD_OUT, ' '.join(bad[:10])))
        return 1
    return 0


# ---------------------------------------------------------------------------------------------------------------- selftest

def _thm_bl(p, target, blx=False):
    off = target - ((p + 4) & ~3 if blx else p + 4)
    s = (off >> 24) & 1
    i1, i2 = (off >> 23) & 1, (off >> 22) & 1
    j1, j2 = (1 - i1) ^ s, (1 - i2) ^ s
    hw1 = 0xf000 | (s << 10) | ((off >> 12) & 0x3ff)
    hw2 = 0xc000 | (0 if blx else 0x1000) | (j1 << 13) | (j2 << 11) | ((off >> 1) & 0x7ff)
    return hw1, hw2


def _thm_mov(imm, movt):
    hw1 = (0xf2c0 if movt else 0xf240) | ((imm >> 12) & 0xf) | (((imm >> 11) & 1) << 10)
    hw2 = (((imm >> 8) & 7) << 12) | (imm & 0xff)
    return hw1, hw2


def _mk_elf(base, blob, syms, rels):
    """ELF32 with one allocated PROGBITS section `.t` at base (blob), symtab (name, value, type), REL for `.t`."""
    shstr = b'\0.t\0.symtab\0.strtab\0.rel.t\0.shstrtab\0'
    strtab, symb = b'\0', b''  # syms[0] is the null symbol
    for nm, val, typ in syms:
        symb += struct.pack('<IIIBBH', len(strtab), val, 0, typ, 0, 1 if typ != 0 or val else 0)
        strtab += nm.encode() + b'\0'
    relb = b''.join(struct.pack('<II', off, (si << 8) | typ) for off, typ, si in rels)
    parts, off = [], 0x34
    for b in (blob, symb, strtab, relb, shstr):
        parts.append((off, b))
        off += len(b) + (-len(b) % 4)
    shoff = off
    body = bytearray(b'\0' * shoff)
    for o, b in parts:
        body[o:o + len(b)] = b
    sh = [struct.pack('<10I', *([0] * 10))]
    sh.append(struct.pack('<10I', 1, 1, SHF_ALLOC | 4, base, parts[0][0], len(blob), 0, 0, 4, 0))
    sh.append(struct.pack('<10I', 4, SHT_SYMTAB, 0, 0, parts[1][0], len(symb), 3, 1, 4, 16))
    sh.append(struct.pack('<10I', 12, 3, 0, 0, parts[2][0], len(strtab), 0, 0, 1, 0))
    sh.append(struct.pack('<10I', 20, SHT_REL, 0, 0, parts[3][0], len(relb), 2, 1, 4, 8))
    sh.append(struct.pack('<10I', 27, 3, 0, 0, parts[4][0], len(shstr), 0, 0, 1, 0))
    hdr = b'\x7fELF\x01\x01\x01' + b'\0' * 9 + struct.pack('<HHIIIIIHHHHHH', 2, 40, 1, 0, 0, shoff, 0x5000400,
                                                                     0x34, 0, 0, 40, len(sh), 5)
    body[:0x34] = hdr
    return bytes(body) + b''.join(sh)


def selftest():
    fails = []

    def ok(cond, what):
        if not cond:
            fails.append(what)

    # decoders round-trip
    for p, t in ((0x8000000, 0x8000100), (0x8050000, 0x800c930), (0x8001000, 0x8001000 - 0x3ffffe), (0x80, 0x80 + 0x3ffffe)):
        ok(thm_branch_target(p, *_thm_bl(p, t)) == t, 'BL decode %x->%x' % (p, t))
    ok(thm_branch_target(0x8000002, *_thm_bl(0x8000002, 0x8000400, blx=True)) == 0x8000400, 'BLX decode')
    for imm in (0, 0xffff, 0x0800, 0xc930, 0x1234):
        ok(thm_mov_imm16(*_thm_mov(imm, False)) == imm and thm_mov_imm16(*_thm_mov(imm, True)) == imm, 'MOV imm %x' % imm)
    # map parser on the ld.lld -Map layout (recorded pass-1 map lines)
    m = '\n'.join([
        '     VMA      LMA     Size Align Out     In      Symbol',
        '       0        0        0     1 _stack_guard_size = 1024',
        ' 1000000  1000000      100     8 .rodata_fast',
        ' 1000000  1000000       10     1         /x/a.o:(.rodata..Lanon.aa.1)',
        ' 1000000  1000000       10     1                 .Lanon.aa.1',
        ' 1000010  1000010       10     1         /x/a.o:(.rodata..Lanon.aa.2)',
        ' 1000020  1000020       10     4         /x/a.o:(.rodata..Lanon.aa.3)',
        ' 1000030  1000030       10     4         /x/a.o:(.rodata..Lanon.aa.4)',
        ' 1000040  1000040       10     2         /x/a.o:(.text.OUTLINED_FUNCTION_7)',
        ' 1000050  1000050       10     4         /x/lib.rlib(b.o):(.rodata..Lanon.aa.5)',
        ' 1000060  1000060       20     2         /x/a.o:(.text.hot)',
        ' 1000080  1000080       10     4         /x/a.o:(.rodata..Lanon.aa.6)',
        ' 1000090  1000090       10     4         /x/a.o:(.rodata..Lanon.aa.7)',
        ' 10000a0  10000a0       10     4         /x/a.o:(.rodata..Lanon.aa.8)',
        ' 10000a0  10000a0       10     4         /x/c.o:(.rodata..Lanon.aa.8)',
        ' 10000b0  10000b0       50     8 .text_fmt_slow',
        ' 10000b0  10000b0       40     2         /x/a.o:(.text.cold)',
        ' 10000f0  10000f0       10     4         /x/a.o:(.rodata.named_cold)',
        ' 10000f8  10000f8        0     1                 . = ALIGN ( 8 )',
        '20000000  1000100        4     4 .data',
        '20000000  1000100        4     4         /x/a.o:(.data.p)',
        ' 1000100  1000100       50     4 .text',
        ' 1000100  1000100       10     2         /x/a.o:(.text.unlisted)',
        ' 1000110  1000110       10     4         /x/a.o:(.rodata..Lanon.bb.1)',
        ' 1000120  1000120       10     4         /x/a.o:(.rodata..Lanon.bb.2)',
        ' 1000130  1000130       10     4         /x/a.o:(.rodata..Lanon.bb.3)',
        ' 1000140  1000140       10     4         /x/a.o:(.rodata..Lswitch.table.f)',
        '       0        0       20     1 .debug_info',
        '       0        0       20     1         /x/a.o:(.debug_info)'])
    secs, outs = parse_map(m)
    ok(outs.get('.text_fmt_slow') == (0x10000b0, 0x50) and outs.get('.data') == (0x20000000, 4), 'map outs %r' % outs)
    ok([s.name for s in secs][:2] == ['.rodata..Lanon.aa.1', '.rodata..Lanon.aa.2'], 'map names')
    ok(any(s.file == '/x/lib.rlib(b.o)' and s.name == '.rodata..Lanon.aa.5' for s in secs), 'archive member file')
    ok(sum(1 for s in secs if s.out == '.text_fmt_slow') == 2, 'map cold count')
    # synthetic linked image: hot code at 0x1000060, cold code at 0x10000b0, cold named rodata 0x10000f0
    base, blob = 0x1000000, bytearray(0x150)
    syms = [('', 0, 0), ('.rodata_fast', base, STT_SECTION), ('.Lanon.aa.1', 0x1000000, 1),
            ('OUTLINED_FUNCTION_7', 0x1000041, STT_FUNC), ('.Lanon.aa.4', 0x1000030, 1), ('.Lanon.aa.6', 0x1000080, 1),
            ('.Lanon.aa.8', 0x10000a0, 1), ('.Lanon.bb.1', 0x1000110, 1), ('.Lanon.bb.2', 0x1000120, 1),
            ('.Lanon.bb.3', 0x1000130, 1), ('.Lswitch.table.f', 0x1000140, 1)]
    rels = []

    def put(at, hw):
        struct.pack_into('<HH', blob, at - base, *hw)
    # cold code: BL OUTLINED_FUNCTION_7 (named), MOVW/MOVT of Lanon.2 via the section symbol, ABS32 Lanon.1 (named)
    put(0x10000b0, _thm_bl(0x10000b0, 0x1000040)); rels.append((0x10000b0, R_ARM_THM_CALL, 3))
    put(0x10000b4, _thm_mov(0x0010, False)); rels.append((0x10000b4, R_ARM_THM_MOVW_ABS_NC, 1))
    put(0x10000b8, _thm_mov(0x0100, True)); rels.append((0x10000b8, R_ARM_THM_MOVT_ABS, 1))
    struct.pack_into('<I', blob, 0x10000bc - base, 0x1000000); rels.append((0x10000bc, R_ARM_ABS32, 2))
    # cold code references Lanon.4 and hot code references Lanon.4 too -> stays
    struct.pack_into('<I', blob, 0x10000c0 - base, 0x1000030); rels.append((0x10000c0, R_ARM_ABS32, 4))
    struct.pack_into('<I', blob, 0x1000064 - base, 0x1000030); rels.append((0x1000064, R_ARM_ABS32, 4))
    # outlined function (moves) references Lanon.3 via section symbol -> Lanon.3 moves in round 2
    struct.pack_into('<I', blob, 0x1000048 - base, 0x1000020); rels.append((0x1000048, R_ARM_ABS32, 1))
    # cold named rodata table points at Lanon.6 (moves); Lanon.7 is unreferenced (stays); Lanon.6 -> Lanon.5 (chain)
    struct.pack_into('<I', blob, 0x10000f0 - base, 0x1000080); rels.append((0x10000f0, R_ARM_ABS32, 5))
    struct.pack_into('<I', blob, 0x1000084 - base, 0x1000050); rels.append((0x1000084, R_ARM_ABS32, 1))
    # .data-style pointer is outside the image here: a hot ABS32 into Lanon.aa.8 (duplicate name -> never a candidate)
    struct.pack_into('<I', blob, 0x10000c4 - base, 0x10000a0); rels.append((0x10000c4, R_ARM_ABS32, 6))
    # Rule: moves unless a referrer lies in the hot zone, the vector table or .data): bb.1 <- {cold code, .text} moves;
    # bb.2 <- {.text, .rodata_fast (.text.hot)} stays; bb.3 <- {.data} stays; switch table <- {.text} moves
    for at, tgt in ((0x10000c8, 0x1000110), (0x1000104, 0x1000110), (0x1000108, 0x1000120), (0x1000070, 0x1000120),
                    (0x20000000, 0x1000130), (0x100010c, 0x1000140)):
        sym = {0x1000110: 7, 0x1000120: 8, 0x1000130: 9, 0x1000140: 10}[tgt]
        if at < base + len(blob):  # the .data location lies outside the synthetic image (named symbol: no bytes read)
            struct.pack_into('<I', blob, at - base, tgt)
        rels.append((at, R_ARM_ABS32, sym))
    elf = _mk_elf(base, bytes(blob), syms, rels)
    secs2, outs2, refs, unres, hot_unres, moved, cand = analyse(elf, m)
    got = sorted(secs2[i].name for i in moved)
    want = ['.rodata..Lanon.aa.1', '.rodata..Lanon.aa.2', '.rodata..Lanon.aa.3', '.rodata..Lanon.aa.5',
            '.rodata..Lanon.aa.6', '.rodata..Lanon.bb.1', '.rodata..Lswitch.table.f', '.text.OUTLINED_FUNCTION_7']
    ok(got == want, 'fixpoint moved %r' % got)
    ok(not unres, 'unresolved %r' % unres)
    ok('.rodata..Lanon.aa.8' not in [secs2[i].name for i in cand], 'duplicate name is not a candidate')
    # a hot relocation with an unknown target freezes the list (nothing moves)
    rels_u = rels + [(0x1000068, R_ARM_THM_MOVW_ABS_NC, 1)]
    put(0x1000068, _thm_mov(0x30, False))
    r = analyse(_mk_elf(base, bytes(blob), syms, rels_u), m)
    ok(r[4] and not r[5], 'unpaired hot MOVW must stop all moves')
    # include text and the pass-2 check
    inc = render_include(secs2, moved)
    ok(listed_names(inc) == ['.rodata..Lanon.aa.1', '.rodata..Lanon.aa.2', '.rodata..Lanon.aa.3', '.text.OUTLINED_FUNCTION_7',
                             '.rodata..Lanon.aa.5', '.rodata..Lanon.aa.6', '.rodata..Lanon.bb.1', '.rodata..Lswitch.table.f'], 'include order %r' % listed_names(inc))
    m2 = m.replace('/x/a.o:(.rodata..Lanon.aa.1)', '/x/a.o:(.rodata..Lanon.aa.9)')
    cold2 = '\n'.join(' 10000b0  10000b0       10     1         /x/a.o:(%s)' % n for n in listed_names(inc))
    m2ok = m.replace(' 10000b0  10000b0       40     2         /x/a.o:(.text.cold)', cold2)
    ok(check_listed(inc, m2ok) == [], 'check passes when all listed are cold: %r' % check_listed(inc, m2ok))
    ok(check_listed(inc + '    *(.rodata..Lanon.zz.1)\n', m2ok) == ['.rodata..Lanon.zz.1'], 'check flags a stale name')
    ok(check_listed(inc, m2) != [], 'check flags names left hot')
    for f in fails:
        print('FAIL', f)
    print('%s link_cold.py selftest (%d failure(s))' % ('FAIL' if fails else 'PASS', len(fails)))
    return 1 if fails else 0


def main(argv):
    if argv[:1] == ['--selftest']:
        return selftest()
    if argv[:1] == ['--analyse'] and len(argv) >= 3:
        with open(argv[1], 'rb') as f:
            e = f.read()
        with open(argv[2]) as f:
            mt = f.read()
        secs, outs, refs, unres, hot_unres, moved, cand = analyse(e, mt)
        print('\n'.join(census(secs, refs, unres, hot_unres, moved, cand)))
        if '--list' in argv:
            sys.stdout.write(render_include(secs, moved))
        return 0
    if argv[:1] == ['--check-listed'] and len(argv) == 3:
        bad = check_listed(open(argv[1]).read(), open(argv[2]).read())
        for n in bad:
            print('unmatched', n)
        print('%s %d listed name(s) match no input section of %s' % ('FAIL' if bad else 'PASS', len(bad), COLD_OUT))
        return 1 if bad else 0
    if not argv or argv[0] in ('-h', '--help'):
        print(__doc__)
        return 0 if argv else 2
    return link(argv)


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
