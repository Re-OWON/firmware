#!/usr/bin/env python3
"""link_cold.py: the fw linker (mcu/.cargo/config.toml `linker`), a two-pass wrapper around rust-lld (what it moves and why: `link`).

  link_cold.py [-flavor gnu] <ld.lld args...>          linker mode (rustc calls it; rust-lld = $LINK_COLD_LLD or the one of the sysroot);
                                                       writes the output and <out>.linkcold/
  link_cold.py --analyse PASS1_ELF PASS1_MAP [--list]  census of an --emit-relocs ELF + its map (no link); --list prints names
  link_cold.py --check-listed COLD_AUTO_X PASS2_MAP    the pass-2 check alone (exit 1 + names when one matches no section)
  link_cold.py --check-promoted ELF                    the check of the constants inside functions alone (`promoted_fault`; exit 1 = refused)"""
import bisect, glob, os, re, shutil, struct, subprocess, sys

COLD_OUT = '.text_fmt_slow'
# unlisted code: no hot-zone pattern matched it, so it does not keep a candidate hot
TEXT_OUT = '.text'
CAND_RE = re.compile(r'^(\.rodata\.\.Lanon\.|\.rodata\.\.Lswitch\.table\.|\.text\.OUTLINED_FUNCTION_)')
INCLUDE_NAME = 'cold_auto.x'
# set in pass 1 only: mcu/fw/memory.x then does not limit the fast block (unsorted literals)
FIRST_PASS_SYMBOL = '_link_cold_first_pass'
# fewer constants with an address inside functions than this = LLVM did not promote: about 680 in the
# firmware with the option, 1 without it
PROMOTED_MIN = 50

# ---------------------------------------------------------------------------------------------- map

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


# -------------------------------------------------------------------------------------------- ELF32

SHT_SYMTAB, SHT_REL, SHF_ALLOC, SHF_EXECINSTR = 2, 9, 2, 4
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

    def code_ends(self):
        """End addresses of the sections with code."""
        return {s['addr'] + s['size'] for s in self.sh if s['flags'] & SHF_EXECINSTR}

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
    """BL / B.W (encoding T4) / BLX target of the 32-bit Thumb branch at p (ARM ARM A7.7.18 / A7.7.12)."""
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
    """B<c>.W (encoding T3) target."""
    s = (hw1 >> 10) & 1
    imm = (s << 20) | (((hw2 >> 11) & 1) << 19) | (((hw2 >> 13) & 1) << 18) | ((hw1 & 0x3f) << 12) | ((hw2 & 0x7ff) << 1)
    if s:
        imm -= 1 << 21
    return p + 4 + imm


def thm_mov_imm16(hw1, hw2):
    """imm16 of a Thumb-2 MOVW / MOVT (encoding T3)."""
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
    # (referrer, sym) -> low half of a section-symbol MOVW, paired with the next MOVT of the same
    # symbol
    movw = {}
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
    unresolved_hot: True when a non-cold location holds a relocation whose target is unknown (then nothing moves).
    A candidate is a section of CAND_RE outside COLD_OUT whose name is unique in the map; literal tables that point at literals and outlined
    code that uses literals need the fixpoint. Unreferenced sections stay; named .rodata.* sections and ordinary functions never move."""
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


def folded_names(icf_text):
    """Input sections that the linker removed as identical to another one (its --print-icf-sections output)."""
    return set(re.findall(r'^\s+removing identical section .*:\((\S+)\)$', icf_text, re.M))


def drop_names(include_text, names):
    """cold_auto.x text without the lines of `names`."""
    return ''.join(ln for ln in include_text.splitlines(True) if not set(listed_names(ln)) & set(names))


# --------------------------------------------------------------------------------------------- link

# ------------------------------------------------------------------------------- promoted constants


def literal_uses(code, base):
    """Thumb code -> (addresses taken with adr, addresses read by a pc-relative load, starts of tbb / tbh tables)."""
    taken, read, tables = set(), set(), set()
    half = struct.unpack('<%dH' % (len(code) // 2), code[:len(code) & ~1])
    i = 0
    while i < len(half):
        h, at = half[i], base + 2 * i
        pc = (at + 4) & ~3
        if h >> 11 < 0x1d:  # 16 bit
            if h >> 11 == 0x14:
                taken.add(pc + (h & 0xff) * 4)
            elif h >> 11 == 9:
                read.add(pc + (h & 0xff) * 4)
            i += 1
            continue
        k = half[i + 1] if i + 1 < len(half) else 0
        i += 2
        if h & 0xfbff in (0xf20f, 0xf2af) and not k & 0x8000:  # adr.w after / before pc
            imm = (h >> 10 & 1) << 11 | (k >> 12 & 7) << 8 | k & 0xff
            taken.add(pc - imm if h & 0xa0 else pc + imm)
        elif h == 0xe8df and k & 0xffe0 == 0xf000:
            tables.add(at + 4)
        elif h & 0xfe1f == 0xf81f:  # ldr.w, ldrb.w, ldrh.w and the signed ones
            read.add(pc + (k & 0xfff) * (1 if h & 0x80 else -1))
        elif h & 0xff3f == 0xed1f or h & 0xfe5f == 0xe85f and h & 0x120:  # vldr, ldrd
            read.add(pc + (k & 0xff) * (4 if h & 0x80 else -4))
    return taken, read, tables


def promoted_constants(elf):
    """(number of constants inside functions whose address is taken, [(function, address, address of a second copy)]).

    With -arm-promote-constant (LLVM 23.1, ARMISelLowering.cpp promoteToConstantPool) a constant of at most 64 B that one
    function alone uses becomes an entry of the literal pool of that function, and each use takes its address with adr. adr
    reaches 1020 B or 4095 B; for a use farther away ARMConstantIslandPass.cpp makes a second entry. For a number that is
    harmless, here two uses of one address get different values: `p == q` is false, `end - begin` of one slice is wrong. It is
    the only place that does so: tail merging, tail duplication, if-conversion and rematerialization copy the adr and keep the
    entry (ARMBaseInstrInfo.cpp duplicateCPV makes new entries for position-independent loads only), the outliner refuses
    an instruction with a pool entry (TargetInstrInfo.cpp getOutliningType), and functions are inlined before the promotion.

    Read from the ELF, not from the assembly of rustc: rustc generates code a second time for `--emit asm`, and the two
    differ in some functions. An entry ends at the next one that is used or at the end of the data ($d). Two entries of one
    function whose addresses are taken are copies when the shorter one is the start of the longer one: that can name two
    different constants, but misses no copy. A copy that is only read is harmless and not counted."""
    symbols = elf.symbols()
    marks = sorted({(v, n[:2]) for n, v, _, sec in symbols if sec and re.match(r'\$[atd](\.|$)', n)})
    names = {v & ~1: n for n, v, typ, sec in symbols if typ == STT_FUNC and sec}
    edges = sorted({v for v, _ in marks} | set(names)
                   | elf.code_ends())
    kind, func, per_func = dict(marks), None, {}
    state = None
    for lo, hi in zip(edges, edges[1:]):
        state, func = kind.get(lo, state), lo if lo in names else func
        data = elf.read(lo, hi - lo)
        if data is None or func is None:
            continue
        uses, pools = per_func.setdefault(func, ([], []))
        if state == '$t':
            uses.append(literal_uses(data, lo))
        elif state == '$d':
            pools.append((lo, data))
    count, copies = 0, []
    for func, (uses, pools) in sorted(per_func.items()):
        taken, read, tables = (set().union(*(u[n] for u in uses)) for n in range(3))
        starts, entries = sorted(taken | read | tables), []
        for lo, data in pools:
            inside = [a for a in starts if lo <= a < lo + len(data)]
            for a, end in zip(inside, inside[1:] + [lo + len(data)]):
                if a in taken and a not in tables:
                    entries.append((a, data[a - lo:end - lo]))
        count += len(entries)
        for i, (a, x) in enumerate(entries):
            copies += [(names[func], a, b) for b, y in entries[i + 1:] if x.startswith(y) or y.startswith(x)]
    return count, copies


def promoted_fault(data):
    """Why the firmware ELF `data` must not be used, '' = good."""
    count, copies = promoted_constants(Elf(data))
    if copies:
        return ('LLVM stored a constant twice in one function, so two uses of its address differ: %s. Make the constant a '
                '`#[used] static` (it then stays outside the function) or split the function'
                % ', '.join('%s at 0x%08x and 0x%08x' % c for c in copies[:10]))
    if count < PROMOTED_MIN:
        return ('%d constants inside functions, at least %d expected: -arm-promote-constant had no effect. Look at rustflags of '
                '[profile.release.package.hds307s-fw] in mcu/.cargo/config.toml and at the LLVM of this nightly' % (count, PROMOTED_MIN))
    return ''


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
    # `core` built from source: no library of the sysroot is in the line; rustc puts its own tools first in the PATH of the linker
    found = shutil.which('rust-lld')
    if found:
        return found
    sys.exit('link_cold.py: rust-lld not found (no <sysroot>/lib/rustlib/<target>/lib path in the link line, none in the PATH); '
             'set LINK_COLD_LLD')


def output_path(args):
    for i, a in enumerate(args):
        if a == '-o' and i + 1 < len(args):
            return i + 1
    return None


def run(cmd, log, quiet_ok=False):
    """Runs the linker, its output goes to `log`; to stderr when it failed or (not quiet_ok) printed anything: a warning
    of a good link must be seen, an empty log prints nothing."""
    r = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    with open(log, 'wb') as f:
        f.write(r.stdout)
    if r.stdout and (r.returncode or not quiet_ok):
        sys.stderr.write(r.stdout.decode('utf-8', 'replace'))
    return r.returncode


def second_pass(p2, work, text, quiet_ok=False):
    """Links with `text` as cold_auto.x. Returns (exit code of the linker, listed names that are not in COLD_OUT)."""
    with open(os.path.join(work, 'p2', INCLUDE_NAME), 'w') as f:
        f.write(text)
    shutil.copyfile(os.path.join(work, 'p2', INCLUDE_NAME), os.path.join(work, INCLUDE_NAME))
    rc = run(p2, os.path.join(work, 'pass2.log'), quiet_ok)
    if rc:
        return rc, []
    with open(os.path.join(work, 'pass2.map')) as f:
        return 0, check_listed(text, f.read())


def folded_when_moved(p2, work, bad):
    """The names of `bad` that the linker reports as folded into an identical section: pass 2 again, its report in icf.log."""
    log = os.path.join(work, 'icf.log')
    if run(p2 + ['--print-icf-sections'], log, quiet_ok=True):
        return []
    with open(log, encoding='utf-8', errors='replace') as f:
        folded = folded_names(f.read())
    return [n for n in bad if n in folded]


def link(argv):
    """Why: memory.x fills the hot zone (.rodata_fast, zero-wait flash) by name pattern. Anonymous literals (`.rodata..Lanon.<hash>.N`) and
    LLVM-outlined code (`.text.OUTLINED_FUNCTION_N`) carry no module in their names and change with every source edit, so no hand-kept
    pattern can send the ones only cold code uses to the cold block. It is decided here from who references the bytes:
      pass 1: the rustc link line + `-Map` + `--emit-relocs` into <out>.linkcold/pass1.{elf,map}, with an empty cold_auto.x; the symbol
         _link_cold_first_pass is set: nothing is moved yet, so memory.x does not limit the fast block;
      analysis: `edges` and `cold_set`;
      pass 2: the unchanged link line with cold_auto.x = one `*(<exact name>)` per moved section (memory.x INCLUDEs it as the first
         statement of the .text_fmt_slow block) and `-Map` into <out>.linkcold/pass2.map; FAIL (exit 1, output removed) when a listed
         name is not an input section of .text_fmt_slow in pass 2.
    Same objects in both passes, so the list fits the build, but for one case: the linker folds identical sections (--icf) only inside
    one output section. A listed literal with a twin that memory.x puts into .text_fmt_slow by name is folded into it in pass 2, and its
    name is gone. Such a name (the linker reports it, `folded_when_moved`) leaves the list and pass 2 runs again: the literal stays in
    the fast block. Any other name without a section fails the link. A link whose pass-1 map has no .text_fmt_slow output section (the
    bootloader) gets pass 2 with an empty cold_auto.x (plain link). Any other output is the firmware: `promoted_fault` reads it and a
    fault fails the link (exit 1, output removed). Kept in <out>.linkcold/ beside the two maps: cold_auto.x, summary.txt (byte census)."""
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
    # pass 1: own output, map, relocations kept; -L first so its cold_auto.x wins over any other on
    # the search path
    p1 = list(args)
    p1[oi] = os.path.join(work, 'pass1.elf')
    p1 = [lld] + p1[:2] + ['-L', os.path.join(work, 'p1')] + p1[2:] + [
        '-Map', os.path.join(work, 'pass1.map'), '--emit-relocs',
        '--defsym=%s=1' % FIRST_PASS_SYMBOL]
    # pass 2 is the same link: its log shows the warnings
    rc = run(p1, os.path.join(work, 'pass1.log'), quiet_ok=True)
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
        # nothing moves then: the build still links, but the hot zone keeps every literal
        if hot_unres:
            u = hot_unres[0]
            sys.stderr.write('link_cold.py: WARNING %d relocation(s) outside the cold sections have an unknown target, no section '
                             'moves (first at %s type %d sym %s; summary.txt has more)\n'
                             % (len(hot_unres), hex(u[0]) if u[0] is not None else '?', u[1], u[2]))
    else:
        text, summary = head, ['no %s output section: plain link' % COLD_OUT]
    # pass 2: the rustc link line unchanged (+ the generated fragment's dir first, + a map for the
    # check)
    p2 = [lld] + args[:2] + ['-L', os.path.join(work, 'p2')] + args[2:] + ['-Map', os.path.join(work, 'pass2.map')]
    rc, bad = second_pass(p2, work, text)
    folded = folded_when_moved(p2, work, bad) if bad else []
    if folded:
        text = drop_names(text, folded)
        summary.append('identical to a section of %s, so not moved: %d sections: %s' % (COLD_OUT, len(folded), ' '.join(folded)))
        # the same line but for the list: its warnings are out already
        rc, bad = second_pass(p2, work, text, quiet_ok=True)
    with open(os.path.join(work, 'summary.txt'), 'w') as f:
        f.write('\n'.join(summary) + '\n')
    if rc:
        return rc
    if bad:
        os.remove(out)
        sys.stderr.write('link_cold.py: FAIL %d listed name(s) of %s match no input section of %s in pass 2: %s\n'
                         % (len(bad), INCLUDE_NAME, COLD_OUT, ' '.join(bad[:10])))
        return 1
    if COLD_OUT in outs:
        with open(out, 'rb') as f:
            fault = promoted_fault(f.read())
        if fault:
            os.remove(out)
            sys.stderr.write('link_cold.py: FAIL %s\n' % fault)
            return 1
    return 0


def main(argv):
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
    if argv[:1] == ['--check-promoted'] and len(argv) == 2:
        with open(argv[1], 'rb') as f:
            data = f.read()
        fault = promoted_fault(data)
        print('FAIL ' + fault if fault else 'PASS %d constants inside functions, none twice' % promoted_constants(Elf(data))[0])
        return 1 if fault else 0
    if not argv or argv[0] in ('-h', '--help'):
        print(__doc__)
        return 0 if argv else 2
    return link(argv)


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
