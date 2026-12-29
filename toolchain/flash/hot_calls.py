#!/usr/bin/env python3
"""Hot-path slow-flash check: FAIL on a function that the per-band and per-pass code reaches at or above HOT_END (flashmap.py: slow flash).
Usage: hot_calls.py <ELF> [--list] [--reachable] [--inline] [--memx FILE [--write]]
         --reachable: every reachable hot-path function, for #[optimize(speed)] picks; --inline: MUST_INLINE helpers called out of line;
         --memx: the allow-list block of memory.x equals the walk (memx_list), --write writes the block
       hot_calls.py --same-hot BASE NEW [--list]   (exit 1 = a hot function differs; --list: the indirect call sites, what the pointer edges added)
       hot_calls.py --selftest | --names
Reads the ELF (nm, objdump), its link record (link_sites.py) and mcu/; writes only with --write.
Exit 0 = pass, 1 = FAIL, 2 = usage. The walk: walk_plain; the main pass: hot_pass.py."""
import os
import re
import subprocess
import sys
import tempfile

# -I drops the script dir from sys.path
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from flashmap import HOT_END as SLOW  # noqa: E402
from link_sites import linked_of  # noqa: E402
# The fw per-pass screen helpers called from pass_draw: draw_screen (-> overlay inputs) and
# sweep_track (-> Sweep::track), and pass_draw itself (it sits in the memory.x hot line with every
# pass_*): its per-pass callees held_refresh, TakeRunner::fft_peak (screen_view!) and Dma::run
# (every band push) are hot too; its conditional callees scope_check and seg_sync are in ALLOW (slow
# on purpose).
ROOTS = (r'ui::screen::draw$', r'ui::sweep::Sweep<.*>>::step(::)?<', r'pass::screen::hot::draw_screen$',
         r'pass::screen::hot::sweep_track$', r'pass::screen::pass_draw$')
# A root whose function is inlined into another one has no symbol of its own: the pattern then
# names the function that holds its body, and that one must match instead. The holder's direct
# callees are roots, so a slow call added to the inlined body is found. draw_screen only makes the
# closure that every band calls through a pointer; that closure is one call, ui::screen::draw (a
# root too).
INLINED_INTO = {
    r'pass::screen::hot::draw_screen$': r'pass::screen::hot::draw_screen::\{closure#0\}$',
}
# Slow callees allowed on the hot path, each with its reason (panic paths never return to a band).
ALLOW = {
    r'core::panicking::': 'panic path',
    r'core::slice::index::': 'bounds-check panic path',
    r'core::option::unwrap_failed|core::option::expect_failed|core::result::unwrap_failed': 'panic path',
    r'core::panic::': 'panic path',
    r'core::cell::panic_already': 'panic path',
    r'rust_begin_unwind': 'panic path',
    r'ui::screen::cold::draw_(dmm|gen)(::<|$)|dmm_screen::|gen_screen::|(^|<)dmm::|(fpgamap|scope_core)::gen(_mod)?::': 'DMM / GEN mode screens: cold by design (memory.x cold block), no scope trace load',
    r'ui::screen::cold::fft_table$|scope_core::fft_peaks::': 'FFT peak table: built only with the Peaks item On, once per FFT screen update (cold by design, memory.x)',
    r'ui::screen::cold::fft_label_table$|fft_label::cold::draw_table': 'FFT peak table label / drawing: entered only when fft_table built a table (Peaks item On; cold by design, memory.x)',
    r'scope_core::decode::text::cold::entry_text_cold::': 'bus row of DMX512 / 1-Wire / NEC / Modbus / WS2812 / DALI: box text of these protocols, entered only while one is selected (cold by design, memory.x)',
    # pass_draw's conditional callees (slow on purpose): each runs only on its own event, the
    # per-pass part is a compare.
    r'acquire::scope_check': 'progress bar: the image check runs only when ProgressBar::due (a self-cal / file task shows a percent)',
    r'pass::screen::seg_sync': 'idle draw passes only; returns at once unless segments are in use or HOR page 3 shows (cold by design, memory.x)',
    r'^ui::event_list::|decode::job::(key::Key>::listing_part|Page>::pages|DecodeJob>::page|DecodeJob>::set_page)\b': 'decode event list: the table draws only while Decode > List is On; view / drawn_key / page / set_page / listing_part are a few compares per pass or per decode start (memory.x cold block)',
    # Crate + function name, any module path in between: a pure module move (B42 menu.rs ->
    # menu/draw.rs) keeps matching.
    r'^ui::(\w+::)*((about|fpga_image)::cold::draw|cold::(selfcal_panel|panel_draw))$': 'modal screens (About, FPGA image, self-cal and confirm panel): drawn only while shown',
}


# Rate diagnosis (fftrate 0.87/0.90x): `#[inline]` helpers of the per-step / per-sample / per-pass
# path that an image with hds307s-fw at opt-level s inlines and one with hds307s-fw at opt-level z
# calls out of line: the fw crate is the fat-LTO root, so the generics and `#[inline]` items it
# instantiates (TakeRunner::poll<FifoIo>, the pass_* fns) carry `minsize`, where LLVM ignores the
# inline hint. StepStats / bin_of then even run from slow flash (app::diag is no hot-zone module).
# `--inline` walks from INLINE_ROOTS and FAILs on any reachable MUST_INLINE function.
INLINE_ROOTS = ROOTS + (r'fpgamap::take_run::TakeRunner>::poll::<', r'pass::\w+::pass_\w+')
MUST_INLINE = {
    r'^scope_core::interp::(point|phase)$': 'per interpolated sample (TakeRunner::poll, spans::math::display_math_interp)',
    r'^<app::diag::StepStats>::record$': 'per take_run step (pass_take_run: step time record)',
    r'^<app::take_loop::StepCosts>::(ran|est_us)$': 'per take_run step (pass_take_run: the scheduler\'s expected cost of the next step)',
    r'^console::loop_stat::bin_of$': 'per pass (the LOOP? pass-time histogram)',
}


def demangle_all(names):
    out = subprocess.run(['arm-none-eabi-c++filt'], input='\n'.join(names), capture_output=True, text=True).stdout.split('\n')
    return dict(zip(names, out))


def strip_hash(n):
    return re.sub(r'\[[0-9a-f]+\]', '', n)


def find_roots(patterns, name_of, starts, inlined=INLINED_INTO, calls=None):
    """([root addresses], [FAIL lines]): every pattern of `patterns` must match a symbol of `starts`
    (address -> symbol), by name_of(address); a pattern in `inlined` with none needs a symbol for the
    function that holds its body instead: the holder is not a root, its direct callees (`calls`:
    address -> set of callee addresses) are. A pattern with no symbol, at all or in the holder, is
    a FAIL line of its own: its callees would go unchecked."""
    roots, fails = [], []
    for pat in patterns:
        hit = [a for a in starts if re.search(pat, name_of(a))]
        if not hit and pat in inlined:
            holders = [a for a in starts if re.search(inlined[pat], name_of(a))]
            roots += [t for h in holders for t in (calls or {}).get(h, ())]
            if not holders:
                fails.append('FAIL hot-path root %s: no symbol, and its holder %s matches none'
                             % (pat, inlined[pat]))
        elif not hit:
            fails.append('FAIL hot-path root %s: no symbol (renamed, or inlined: name the function '
                         'that holds its body in INLINED_INTO)' % pat)
        roots += hit
    return sorted(set(roots)), fails


def pattern_fns(pat):
    """[(module, fn name)] a symbol pattern of ROOTS / MUST_INLINE / INLINE_ROOTS names: its last path segment (`(a|b)` = both)
    and the last plain module before it; a segment that is a regex (`\\w+`) is not named."""
    tail = pat.lstrip('^')
    while True:
        new = re.sub(r'(\(::\)\?<|::<|<|\$)$', '', tail)
        if new == tail:
            break
        tail = new
    head, _, last = tail.rpartition('::')
    names = re.fullmatch(r'\((\w+(?:\|\w+)*)\)', last) and last[1:-1].split('|') or re.fullmatch(r'\w+', last) and [last] or []
    modules = [i for i in re.findall(r'[A-Za-z_]\w*', head) if not i[0].isupper()]
    return [(modules[-1] if modules else None, n) for n in names]


def dead_names(mcu, patterns):
    """The patterns whose fn is no `fn` of a .rs below MCU, or not in a file / `mod` of the module named before it (a moved fn)."""
    files = {}
    for d, ds, fs in os.walk(mcu):
        ds[:] = [x for x in ds if x not in ('target', 'vendor')]
        for f in fs:
            if f.endswith('.rs') and not (f.endswith('tests.rs') or f.startswith('tests') or 'tests' in d.split(os.sep)):
                files[os.path.join(d, f)] = None
    bad = []
    for pat in patterns:
        for module, fn in pattern_fns(pat):
            found = False
            for path in files:
                if files[path] is None:
                    files[path] = open(path, encoding='utf-8', errors='replace').read()
                if re.search(r'\bfn\s+%s\b' % fn, files[path]):
                    parts = os.path.relpath(path, mcu).replace('.rs', '').split(os.sep)
                    found = found or module is None or module in parts or re.search(r'\bmod\s+%s\b' % module, files[path])
            if not found:
                bad.append('%s: no `fn %s` in module %s below mcu/' % (pat, fn, module))
    return bad


# A call or tail call to the start of a function, with a condition (blne, beq.w) or without;
# `<name+0x..>` = a branch inside one.
CONDITION = r'(?:eq|ne|cs|hs|cc|lo|mi|pl|vs|vc|hi|ls|ge|lt|gt|le|al)?'
CALL_RE = re.compile(r'\t(?:bl|b)' + CONDITION + r'(?:\.[wn])?\s+([0-9a-f]+) <[^>+]+>')


def call_target(line):
    m = CALL_RE.search(line)
    return int(m.group(1), 16) if m else None


def calls_selftest():
    ops = ['bl', 'blne', 'bleq', 'b', 'b.w', 'b.n', 'beq.w', 'bne.w', 'bcs.w', 'bls.n', 'ble.w', 'blt']
    bad = [o for o in ops if call_target(' 802f538:\t%s\t805b3b0 <cold_fn>' % o) != 0x805b3b0]
    other = ['bl\t805b3b0 <f+0x10>', 'blx\tr3', 'bic.w\tr0, r1, #4', 'ldr\tr0, [pc, #8]\t@ (805b3b0 <f>)']
    bad += [o for o in other if call_target(' 802f538:\t' + o) is not None]
    print('SELFTEST calls %d/%d' % (len(ops) + len(other) - len(bad), len(ops) + len(other)), *bad)
    return 1 if bad else 0


def names_selftest():
    """The moved fn: a pattern of the old module fails, one of the new module and an unknown fn."""
    mcu = tempfile.mkdtemp(prefix='hot_calls_names_')
    os.makedirs(os.path.join(mcu, 'console', 'src'))
    open(os.path.join(mcu, 'console', 'src', 'loop_stat.rs'), 'w').write('pub fn bin_of(us: u32) -> usize { 0 }\n')
    cases = [(r'^console::loop_stat::bin_of$', 0), (r'^app::diag::bin_of$', 1), (r'^console::loop_stat::no_such_fn$', 1),
             (r'^console::loop_stat::(bin_of|gone)$', 1), (r'pass::\w+::pass_\w+', 0)]
    good = 0
    for pat, want in cases:
        ok = len(dead_names(mcu, [pat])) == want
        good += ok
        print('%s  names: %s -> %d dead' % ('ok  ' if ok else 'FAIL', pat, want))
    print('SELFTEST hot_calls names %d/%d (tree %s)' % (good, len(cases), mcu))
    return 0 if good == len(cases) else 1


def roots_selftest():
    """find_roots on a symbol table of three functions: the old walks took any one matching pattern,
    so a lone unmatched pattern passed; here each unmatched pattern is one FAIL line, an inlined one
    is judged by its holder."""
    holder = 'pass::screen::hot::draw_screen::{closure#0}'
    starts = {0x100: 'ui::screen::draw', 0x200: 'pass::screen::pass_draw', 0x300: holder,
              0x400: 'ui::slow_callee'}
    name = lambda a: starts[a]
    ds = r'pass::screen::hot::draw_screen$'
    inlined = INLINED_INTO
    callees = {0x300: {0x400}}   # a slow call added to the inlined body
    cases = [
        ('all matched', (r'ui::screen::draw$', r'pass::screen::pass_draw$'), {}, 2, 0),
        ('one unmatched of two', (r'ui::screen::draw$', r'pass::screen::gone$'), {}, 1, 1),
        ('two unmatched', (r'a::b$', r'c::d$'), {}, 0, 2),
        ('inlined, holder matches (not a root, its callees are)', (ds,), inlined, 1, 0),
        ('inlined, holder renamed', (ds,), {ds: r'no::holder$'}, 0, 1),
        ('inlined, no mark', (ds,), {}, 0, 1),
    ]
    good = 0
    for what, pats, mark, n_roots, n_fail in cases:
        roots, fails = find_roots(pats, name, starts, mark, callees)
        ok = (len(roots), len(fails)) == (n_roots, n_fail)
        good += ok
        print('%s  roots: %s -> %d root(s), %d FAIL line(s)'
              % ('ok  ' if ok else 'FAIL', what, len(roots), len(fails)))
    print('SELFTEST hot_calls roots %d/%d' % (good, len(cases)))
    return 0 if good == len(cases) else 1


KNOWN = ('--list', '--reachable', '--inline', '--memx', '--write', '--names', '--selftest', '--same-hot')
# An indirect call: `blx rN` / `bx rN` (not `bx lr`, the return).
INDIRECT_RE = re.compile(r'\t(?:blx|bx)\s+(?!lr\b)(?:r\d+|ip|sl|fp)\b')
POOL_RE = re.compile(r'\t\.word\t0x([0-9a-f]{8})\s*$')
# `movw r1, #29420` / `movt r1, #2048` (with a condition: movweq, movtpl): the two halves of an
# address; objdump prints the decimal.
MOVHALF_RE = re.compile(r'\tmov([wt])' + CONDITION + r'\s+(\w+), #(\d+)')


def usage():
    print(__doc__)
    return 2


class Elf:
    """A release ELF read through nm and objdump. starts: address -> symbol of every function; sizes: address ->
    bytes (nm -S); dem: symbol -> demangled name without hash; calls: address -> direct callee addresses;
    mnem: address -> mnemonic sequence of the body (operands left out: addresses and registers differ between
    builds; the call of an OUTLINED_FUNCTION carries that function's mnemonics, since its number is not stable);
    indirect: address -> number of `blx rN` / `bx rN` sites; taken: address -> functions whose address
    is a literal-pool word of the body or an address built by a `movw` / `movt` pair (a function
    pointer or a vtable loaded there); vectors: the exception and interrupt handlers of the vector
    table (entered by hardware, called by no function). `texts` (the self-test) = (nm, objdump -d,
    {section: objdump -s}) texts instead of the tools' output for `elf`. `linked`: address -> did
    the linker fill in the word or instruction there (link_sites.py); a number that equals the
    address of a function is no pointer. Without a link record every such number counts as one."""

    def __init__(self, elf, texts=None, linked=None):
        self.starts, self.sizes, self.objects, self.cut = {}, {}, {}, {}
        if texts is None:
            linked = linked_of(elf)
            if linked is None:
                print('NOTE no link record of %s: a number that equals the address of a function counts as a pointer' % elf)
            run = lambda *c: subprocess.run(c, capture_output=True, text=True, check=True).stdout
            nm = run('arm-none-eabi-nm', '-S', elf)
            dis = run('arm-none-eabi-objdump', '-d', '--no-show-raw-insn', elf)
            dumps = {s: self.section_dump(elf, s) for s in ('.vector_table', '.rodata_fast')}
        else:
            nm, dis, dumps = texts
        self.linked = linked or (lambda a: True)
        for line in nm.splitlines():
            p = line.split()
            if len(p) in (3, 4) and p[-2] in 'tT' and not p[-1].startswith('.L') and not p[-1].startswith('$'):
                self.starts[int(p[0], 16) & ~1] = p[-1]
                self.sizes[int(p[0], 16) & ~1] = int(p[1], 16) if len(p) == 4 else 0
            elif len(p) == 4 and p[2] in 'tTrRdD':   # a data object (vtable, table): its extent
                self.objects[int(p[0], 16)] = (int(p[1], 16), p[3])
        self.dem = {k: strip_hash(v) for k, v in demangle_all(sorted(set(self.starts.values()))).items()}
        self.calls, self.mnem, self.indirect, self.taken, self.pool, self.outlined_at = {}, {}, {}, {}, {}, {}
        cur, fn_re, low = None, re.compile(r'^([0-9a-f]{8}) <(.+)>:$'), {}
        for line in dis.splitlines():
            m = fn_re.match(line)
            if m:
                a = int(m.group(1), 16)
                cur = a if a in self.starts else cur
                for d in (self.calls, self.taken):
                    d.setdefault(cur, set())
                self.mnem.setdefault(cur, [])
                self.indirect.setdefault(cur, 0)
                low = {}
                continue
            at = re.match(r'\s*([0-9a-f]+):\t', line)
            if cur is None or not at:
                continue
            at = int(at.group(1), 16)
            if self.sizes[cur] and not cur <= at < cur + self.sizes[cur]:
                continue   # objdump runs a body on into the bytes after the symbol
            self.mnem[cur].append(line.split('\t')[1].strip())
            t = call_target(line)
            if t is not None and t in self.starts and t != cur:
                self.calls[cur].add(t)
                if self.starts[t].startswith('OUTLINED_FUNCTION'):
                    self.outlined_at.setdefault(cur, []).append((len(self.mnem[cur]) - 1, t))
            self.indirect[cur] += bool(INDIRECT_RE.search(line))
            w = POOL_RE.search(line)
            if w and self.linked(at):
                self.pool.setdefault(cur, set()).add(int(w.group(1), 16))
            h = MOVHALF_RE.search(line)
            if h and h.group(1) == 'w':
                low.setdefault(h.group(2), set()).add(int(h.group(3)))
            elif h:   # the movt completes the movw of its register; other registers may sit between
                halves = low.pop(h.group(2), ())
                if self.linked(at):
                    self.pool.setdefault(cur, set()).update(int(h.group(3)) << 16 | v for v in halves)
        for a, sites in self.outlined_at.items():
            for i, t in sites:
                self.mnem[a][i] += '[%s]' % ' '.join(self.mnem[t])
        self.vectors = self.vector_table(dumps['.vector_table'])
        self.words = self.read_words(dumps['.rodata_fast'])
        self.pointed = set().union(*self.pool.values())      # every address a body loads
        for a, pool in self.pool.items():
            for w in pool:
                self.taken[a] |= self.pointee(w)

    @staticmethod
    def section_dump(elf, section):
        cmd = ['arm-none-eabi-objdump', '-s', '-j', section, elf]
        return subprocess.run(cmd, capture_output=True, text=True).stdout

    @staticmethod
    def read_words(dump):
        """address -> 32-bit word of a section (the text of objdump -s)."""
        out = {}
        for l in dump.splitlines()[4:]:
            p = l.split()
            for i, w in enumerate(p[1:5] if len(p) > 1 else []):
                if len(w) == 8 and re.fullmatch(r'[0-9a-f]+', w):
                    out[int(p[0], 16) + 4 * i] = int.from_bytes(bytes.fromhex(w), 'little')
        return out

    def vector_table(self, dump):
        """Handler addresses of the .vector_table words after the initial stack pointer (thumb bit set)."""
        words = list(self.read_words(dump).values())
        return sorted({(w & ~1) for w in words[1:] if w & 1 and (w & ~1) in self.starts})

    def pointee(self, w):
        """The functions a pool word `w` can call: itself when it is a function address (thumb bit set), or
        the entries of the table in .rodata_fast it points at (a vtable: drop fn, size, align,
        methods; read to the first word that is none of function address, 0 or <= 64, to the end
        of its symbol, or to the end of the section: no cap on the length). In a table that reads
        as a vtable (vtable_header) the size and align words may have any value (a type larger
        than 64 bytes); a table of another shape ends at its first word > 64 that is no function
        address, and what is behind that word is not followed. Most vtables have no
        sized symbol: one of those ends at the header of the next vtable (next_vtable). A table
        whose symbol has a size and which the first such word ends before its end, with a function
        address behind it, is recorded in `cut` (table address -> (name, function words left)):
        its later methods are not followed."""
        if w & 1 and (w & ~1) in self.starts:
            return {w & ~1}
        out, a, shaped = set(), w, self.vtable_header(w)
        size, name = self.objects.get(w, (0, ''))
        while a in self.words and not (a >= w + size if size else self.next_vtable(w, a)):
            v = self.words[a]
            if self.is_fn(a):
                out.add(v & ~1)
            elif v > 64 and not (shaped and a in (w + 4, w + 8)):
                break
            a += 4
        left = sum(self.is_fn(x) for x in range(a + 4, w + size, 4))
        if left and a < w + size:
            self.cut[w] = (name, left)
        elif not size and a in self.words and a not in self.pointed and self.next_vtable(w, a):
            # ended by a header no pool word points at: another vtable of dead code, or a record
            # of a table that reads like vtables; its function words are not followed (the size word
            # may be > 64: count the drop word, then from the first method on)
            left = self.is_fn(a) + self.fn_words_from(a + 12)
            if left:
                self.cut[w] = (name, left)
        return out

    def fn_words_from(self, a):
        """The function addresses from `a` to the first word that is no function address, 0 or <= 64."""
        n = 0
        while a in self.words and (self.is_fn(a) or self.words[a] <= 64):
            n += self.is_fn(a)
            a += 4
        return n

    def is_fn(self, a):
        v = self.words.get(a, 0)
        return bool(v & 1) and (v & ~1) in self.starts and self.linked(a)

    def vtable_header(self, a):
        """Do the words at `a` read as the start of a vtable: drop fn or 0, a size that is a
        multiple of align (a Rust layout size always is), align a power of two, and a method?"""
        drop, size, align = (self.words.get(a + 4 * i) for i in range(3))
        return ((drop == 0 or self.is_fn(a)) and size is not None
                and bool(align) and align & (align - 1) == 0 and size % align == 0
                and self.is_fn(a + 12))

    def next_vtable(self, w, a):
        """Is `a` the header of another vtable behind the vtable at `w`? A table of another shape
        (function and number pairs) has no such end."""
        return a >= w + 16 and self.vtable_header(w) and self.vtable_header(a)

    def name(self, a):
        return self.dem.get(self.starts[a], self.starts[a])


def pointer_edges(e):
    """The one edge function of every walk: a function's direct callees and the functions whose
    address its body loads (a function pointer, the methods of a vtable: Elf.taken)."""
    return lambda a: e.calls.get(a, set()) | e.taken.get(a, set())


def cut_lines(e):
    """One line per table that Elf.pointee read only in part (a function address behind a word that
    is none: the later methods are not followed)."""
    return ['CUT table %s at 0x%08x: %d function address(es) behind the end it was read to'
            % (n[:60] or '?', w, k) for w, (n, k) in sorted(e.cut.items())]


def walk_plain(e, roots):
    """(seen, via) of the plain walk (no mode flag, --list, --reachable, --memx): reach over the
    pointer edges, the same as the hot set's.
    The roots are ROOTS: the per-band `ui::screen::draw` and `ui::Sweep::step`, the per-pass helpers `pass::screen::hot::draw_screen`
    and `sweep_track`. A hot function in slow flash costs every band of every pass (examples: ui::face::text, Rectangle::intersection);
    FAIL on any such callee that ALLOW does not name. Edges: `bl` / `b.w` / `b` to a function start, and the functions whose address a
    body loads. A pointer that arrives as an argument or a RAM word is not seen (`--same-hot --list` counts the `blx rN` sites). The
    callees of a slow callee are not followed: they count as reached through it."""
    return reach(roots, pointer_edges(e), e.name)


def reach(roots, edges, name, allow=ALLOW):
    """(seen, via): every function reachable from `roots` through edges(a); not below a slow callee
    (address >= SLOW), nor below an `allow` function (cold by design wherever it was placed).
    via[t] = the function that first reached t."""
    seen, via, todo = set(roots), {}, list(roots)
    while todo:
        a = todo.pop()
        if a >= SLOW or any(re.search(r, name(a)) for r in allow):
            continue
        for t in edges(a):
            if t not in seen:
                seen.add(t)
                via[t] = a
                todo.append(t)
    return seen, via


def hot_keys(e, seen):
    """name -> (size, mnemonics, in slow flash) of the hot set `seen`; ALLOW functions (cold by
    design) and the outliner's functions (named by number, compared inside their callers) are left
    out; the second function of a name gets `#2` and so on, in address order."""
    out, count = {}, {}
    for a in sorted(seen):
        n = e.name(a)
        if any(re.search(r, n) for r in ALLOW) or n.startswith('OUTLINED_FUNCTION'):
            continue
        count[n] = count.get(n, 0) + 1
        key = n if count[n] == 1 else '%s #%d' % (n, count[n])
        out[key] = (e.sizes[a], tuple(e.mnem[a]), a >= SLOW)
    return out


def diff_hot(base, new):
    """The lines that tell how the hot sets `base` and `new` (name -> (size, mnemonics, in slow
    flash)) differ: a function that appears or disappears, one with another size, one with the same
    size and other mnemonics, one that moved over HOT_END (a line of its own: every call then waits
    for the slow flash)."""
    lines = []
    for n in sorted(set(base) | set(new)):
        if n not in new:
            lines.append('  GONE     %s (%d B in base)' % (n[:130], base[n][0]))
        elif n not in base:
            lines.append('  APPEARS  %s (%d B in new)' % (n[:130], new[n][0]))
        elif base[n][0] != new[n][0]:
            lines.append('  SIZE     %s: %d B -> %d B' % (n[:130], base[n][0], new[n][0]))
        elif base[n][1] != new[n][1]:
            x, y = base[n][1], new[n][1]
            i = next((k for k, (p, q) in enumerate(zip(x, y)) if p != q), min(len(x), len(y)))
            lines.append('  MNEMONIC %s: same size %d B, from instruction %d `%s` -> `%s`'
                         % (n[:130], base[n][0], i, x[i] if i < len(x) else 'end', y[i] if i < len(y) else 'end'))
        if n in base and n in new and base[n][2] != new[n][2]:
            zone = ['slow flash (>= HOT_END)' if z else 'fast flash'
                    for z in (base[n][2], new[n][2])]
            lines.append('  ZONE     %s: %s -> %s' % (n[:130], *zone))
    return lines


def hot_set(e, lists=False):
    """(seen, report): the hot set of one ELF. Roots: INLINE_ROOTS, `main` and every vector table handler;
    edges: direct calls and the functions whose address a body loads (literal-pool word or `movw` /
    `movt` pair: a function pointer, or the methods of a vtable in .rodata_fast). Not found: see
    the `blx rN` count and Elf.pointee."""
    roots, fails = find_roots(INLINE_ROOTS, e.name, e.starts, calls=e.calls)
    main = [a for a in e.starts if e.starts[a] == 'main']
    seen, _ = reach(roots + main + e.vectors, pointer_edges(e), e.name)
    direct, _ = reach(roots + main, lambda a: e.calls.get(a, set()), e.name)
    sites = sorted((a for a in seen if e.indirect.get(a)), key=e.name)
    report = ['hot set %d functions: %d by direct calls from %d roots and main, %d more by %d vector handlers and function pointers; '
              '%d indirect call sites (blx / bx register) in %d of them' % (len(seen), len(direct), len(roots), len(seen - direct), len(e.vectors),
                                                                           sum(e.indirect[a] for a in sites), len(sites))]
    if lists:
        report += ['  only by pointer / vector: %s' % e.name(a)[:120] for a in sorted(seen - direct)]
        report += ['  indirect site x%d: %s' % (e.indirect[a], e.name(a)[:120]) for a in sites]
    return seen, report + cut_lines(e) + fails


def same_hot(paths, lists):
    """--same-hot BASE NEW: exit 1 when a function of the hot set (hot_set) differs between two ELFs
    in size, mnemonic sequence or zone (fast flash / at or above HOT_END), or is in one set only;
    each is named.
    Proves a size change leaves the speed path as it was."""
    elfs = [Elf(p) for p in paths]
    sets = [hot_set(e, lists) for e in elfs]
    for _, rep in sets:
        print('\n'.join(rep))
    if any(l.startswith('FAIL') for _, rep in sets for l in rep):
        return 1
    lines = diff_hot(*[hot_keys(e, s) for e, (s, _) in zip(elfs, sets)])
    print('\n'.join(lines))
    print('%s same-hot: %d of %d hot functions differ (%s -> %s)' % ('FAIL' if lines else 'PASS', len(lines), len(sets[0][0]), paths[0], paths[1]))
    return 1 if lines else 0


def same_hot_selftest():
    """diff_hot on two small hot sets: one function per way to differ (size, mnemonics, zone, gone,
    new), and an equal one."""
    base = {'f_same': (10, ('push', 'bl', 'pop'), False), 'f_size': (10, ('push', 'pop'), False),
            'f_ops': (6, ('push', 'add', 'pop'), False), 'f_gone': (4, ('bx',), False),
            'f_zone': (4, ('bx',), False)}
    new = {'f_same': (10, ('push', 'bl', 'pop'), False),
           'f_size': (12, ('push', 'nop', 'pop'), False),
           'f_ops': (6, ('push', 'sub', 'pop'), False), 'f_new': (8, ('bx',), False),
           'f_zone': (4, ('bx',), True)}
    want = {'f_size': 'SIZE', 'f_ops': 'MNEMONIC', 'f_gone': 'GONE', 'f_new': 'APPEARS',
            'f_zone': 'ZONE'}
    got = diff_hot(base, new)
    ok = [any(l.startswith('  ' + kind) and ' %s' % n in l for l in got) for n, kind in want.items()]
    good = sum(ok) + (len(got) == len(want)) + (diff_hot(base, base) == [])
    for (n, kind), k in zip(want.items(), ok):
        print('%s  same-hot: %s -> %s' % ('ok  ' if k else 'FAIL', n, kind))
    print('SELFTEST hot_calls same-hot %d/%d' % (good, len(want) + 2))
    return 0 if good == len(want) + 2 else 1


def craft(main_body, leaf_at=0x8000300, method_at=0x8000200, table=None, objects=()):
    """(nm, objdump -d, {section: objdump -s}) texts of a tiny firmware for Elf(texts=): `main` with
    the given body lines, the method `vt_method` of a vtable in .rodata_fast (72ec above the flash start), and
    `leaf` at `leaf_at`; `vt_method` is at `method_at`; `table` = the words from the vtable address
    on (default: drop 0, size 4, align 4, the method, 0); `objects` = nm lines of data objects.
    Formats are the tools' own: nm -S and objdump -d lines of a release ELF
    (TakeRunner::poll: `movw r1, #29420 @ 0x72ec`, `movt r1, #2048 @ 0x800`), the vtable words
    `0, size, align, fn` of its `.rodata_fast` dump (`04000000 04000000 85540108`)."""
    ret = ['bx\tlr']
    fns = [(0x8000100, 'main', main_body), (method_at, 'vt_method', ret), (leaf_at, 'leaf', ret)]
    nm, dis = list(objects), []
    for base, name, body in fns:
        nm.append('%08x %08x T %s' % (base, 4 * len(body), name))
        dis.append('%08x <%s>:' % (base, name))
        for i, ins in enumerate(body):
            dis.append(' %x:\t%s' % (base + 4 * i, ins.replace('LEAF', '%x' % leaf_at)))

    def dump(section, base, words):
        head = ['', 'x.elf:     file format elf32-littlearm', '',
                'Contents of section %s:' % section]
        for i in range(0, len(words), 4):
            row = ' '.join(w.to_bytes(4, 'little').hex() for w in words[i:i + 4])
            head.append(' %x %s  ....' % (base + 4 * i, row))
        return '\n'.join(head)
    rodata = [0x2d63b7b5, 0xe4fbde17, 0xf7b9d39c] + (table or [0, 4, 4, method_at | 1, 0])
    return ('\n'.join(nm), '\n'.join(dis),
            {'.vector_table': dump('.vector_table', 0x8000000, [0x20002000, 0, 0, 0]),
             '.rodata_fast': dump('.rodata_fast', 0x80072e0, rodata)})


# main bodies for craft: its vtable by a movw / movt pair (a movw of r2 between), by a
# literal-pool word, and a call of `leaf` (LEAF = its address).
VT_PAIR = ['movw\tr1, #29420\t@ 0x72ec', 'movw\tr2, #7\t@ 0x7', 'movt\tr1, #2048\t@ 0x800',
           'ldr\tr3, [r1, #12]', 'blx\tr3']
VT_POOL = ['ldr\tr1, [pc, #8]\t@ (8000110 <main+0x10>)', 'ldr\tr3, [r1, #12]', 'blx\tr3', 'bx\tlr',
           '.word\t0x080072ec']
# the pins 5, 6, 7, 8 of mcu/fw/src/dmm_link.rs as one word, which can equal a function address
NUMBER_POOL = ['ldr\tr1, [pc, #0]\t@ (8000104 <main+0x4>)', '.word\t0x08070605']
NUMBER_PAIR = ['movw\tr1, #1541\t@ 0x605', 'movt\tr1, #2055\t@ 0x807', 'bx\tlr']
CALL_LEAF = ['bl\tLEAF <leaf>', 'bx\tlr']


def inline_slow_root_selftest():
    """out_of_line from a root in slow flash with a MUST_INLINE callee: the root is a finding of
    its own (the walk does not enter it); the same graph with the root in fast flash is clean."""
    helper = 0x8000300
    good = 0
    for what, root, want in (('root in slow flash', SLOW + 0x100, ['SLOW root']),
                             ('root in fast flash', 0x8000100, ['CALL'])):
        nm = '%08x 00000008 T the_root\n%08x 00000004 T helper' % (root, helper)
        dis = '\n'.join(['%08x <the_root>:' % root, ' %x:\tbl\t%x <helper>' % (root, helper),
                         ' %x:\tbx\tlr' % (root + 4), '%08x <helper>:' % helper, ' %x:\tbx\tlr' % helper])
        e = Elf(None, (nm, dis, craft(CALL_LEAF)[2]))
        lines = out_of_line(e, [root], {r'^helper$': 'per sample'})[1]
        ok = [l.split()[0] + (' ' + l.split()[1] if l.split()[0] == 'SLOW' else '') for l in lines] == want
        good += ok
        print('%s  inline: %s -> %s' % ('ok  ' if ok else 'FAIL', what, ' / '.join(want)))
    print('SELFTEST hot_calls inline %d/2' % good)
    return 0 if good == 2 else 1


def method_slow(e, roots, direct=False):
    """Is `vt_method`, put in slow flash by craft(method_at=), in the plain walk from `roots`?"""
    calls = lambda a: e.calls.get(a, ())
    seen = reach(roots, calls, e.name)[0] if direct else walk_plain(e, roots)[0]
    return any(e.starts[a] == 'vt_method' and a >= SLOW for a in seen)


def same_hot_elf_selftest():
    """Elf + hot_set + hot_keys + diff_hot on crafted ELF texts (craft): a vtable loaded by a movw /
    movt pair (another register between the two), one loaded from the literal pool, two pairs that
    make no vtable address, and a leaf moved over HOT_END with the same body."""
    method = 0x8000200
    hot = lambda body: hot_set(Elf(None, craft(body)))[0]

    def keys(at):
        e = Elf(None, craft(CALL_LEAF, leaf_at=at))
        return hot_keys(e, hot_set(e)[0])
    long_table = [0, 4, 4] + [0x8000301] * 36 + [method | 1, 0]   # 40 words to the method
    cut_table = [0, 4, 4, 0x8000301, 0x12345678, method | 1, 0, 0]
    cut_nm = ['080072ec 00000020 t .Lanon.8b2a95868273fccfb8ef613141667948.316']
    cut_rep = hot_set(Elf(None, craft(VT_PAIR, table=cut_table, objects=cut_nm)))[1]
    e2 = Elf(None, craft(VT_PAIR, method_at=SLOW + 0x100))
    root = [a for a in e2.starts if e2.starts[a] == 'main']
    no_movw = ['movt\tr1, #2048', 'movw\tr2, #29420', 'bx\tlr']
    movw_only = ['movw\tr1, #29420\t@ 0x72ec', 'bx\tlr']
    zone = diff_hot(keys(0x8000300), keys(SLOW + 0x100))
    leaf = 0x8000301
    two = lambda drop: hot_set(Elf(None, craft(VT_PAIR, table=[0, 8, 4, leaf, leaf, drop, 4, 4,
                                                               method | 1, 0])))[0]
    pairs = [leaf, 3, leaf, 4, leaf, 4, method | 1, 5]   # function and number pairs, no vtable
    at = 0x8000104   # the word of NUMBER_POOL, the movt of NUMBER_PAIR
    slow_leaf = lambda numbers, body=NUMBER_POOL: 0x8070604 in walk_plain(
        Elf(None, craft(body, leaf_at=0x8070604), lambda a: a not in numbers), [0x8000100])[0]
    records = lambda number, align: [leaf, number, align, leaf] * 2 + [leaf, 5, align, method | 1, 0]
    rec_elf = lambda number, align: Elf(None, craft(VT_PAIR, table=records(number, align)))
    sized = ['080072ec 00000010 t .Lanon.8b2a95868273fccfb8ef613141667948.316']
    past = [0, 4, 4, leaf, method | 1, 0]
    cases = [('two vtables without a sized symbol: the methods of the second are not followed',
              (method in two(0), method in two(leaf), 0x8000300 in two(0)), (False, False, True)),
             ('a table of function and number pairs is read to its end',
              method in hot_set(Elf(None, craft(VT_PAIR, table=pairs)))[0], True),
             ('records {fn, 3, 16 | 32 | 64, fn}: no size multiple of align, read to the end',
              [method in hot_set(rec_elf(3, al))[0] for al in (16, 32, 64)], [True] * 3),
             ('records {fn, 32, 16, fn} read like vtables: a CUT line, its words not followed',
              (method in hot_set(rec_elf(32, 16))[0], [l[:28] for l in cut_lines(rec_elf(32, 16))]),
              (False, ['CUT table ? at 0x080072ec: 4'])),
             ('the unreferenced header behind it has a size word > 64: a CUT line too',
              [l[:28] for l in cut_lines(Elf(None, craft(VT_PAIR, table=[
                  0, 8, 4, leaf, 0, 0x90, 8, method | 1, 0])))], ['CUT table ? at 0x080072ec: 1']),
             ('vtable of a type of 0x90 bytes (size word 0x90, align 8): its method is followed',
              method in hot_set(Elf(None, craft(VT_PAIR, table=[0, 0x90, 8, method | 1, 0])))[0], True),
             ('a table of another shape (align 3) ends at its size word as before',
              method in hot_set(Elf(None, craft(VT_PAIR, table=[0, 0x90, 3, method | 1, 0])))[0], False),
             ('a table with a sized symbol ends there',
              method in hot_set(Elf(None, craft(VT_PAIR, table=past, objects=sized)))[0], False),
             ('vtable by movw / movt, a movw of another register between',
              method in hot(VT_PAIR), True),
             ('vtable by .word', method in hot(VT_POOL), True),
             ('movt of a register with no movw of its own', method in hot(no_movw), False),
             ('movw alone', method in hot(movw_only), False),
             ('a number in the pool without a relocation that equals the address of a function',
              slow_leaf([at]), False),
             ('the same number built by movw / movt', slow_leaf([at], NUMBER_PAIR), False),
             ('the same word with a relocation: a function pointer', slow_leaf([]), True),
             ('a number in a table equals the address of a method: not followed',
              method in hot_set(Elf(None, craft(VT_PAIR), lambda a: a != 0x80072f8))[0], False),
             ('leaf moved from fast flash over HOT_END: one ZONE line',
              len(zone) == 1 and zone[0].startswith('  ZONE ') and ' leaf:' in zone[0], True),
             ('leaf at the same place: no line', diff_hot(keys(0x8000300), keys(0x8000300)), []),
             ('vtable of 40 words: the method at word 40 is followed (old cap: 32 words)',
              method in hot_set(Elf(None, craft(VT_PAIR, table=long_table)))[0], True),
             ('table cut by a non-function word inside its sized object: one CUT line',
              [l[:10] for l in cut_rep if l.startswith('CUT')], ['CUT table ']),
             ('plain walk: a method in slow flash behind a vtable is reached',
              method_slow(e2, root), True),
             ('plain walk by direct calls only (the old edges) does not reach it',
              method_slow(e2, root, direct=True), False),
             ('--inline: a must-inline helper behind a vtable is one line with its caller',
              [l.split(' (')[1] for l in out_of_line(e2, root, {'^vt_method$': 'test'})[1]],
              ['test) <- main'])]
    for what, got, want in cases:
        print('%s  same-hot elf: %s' % ('ok  ' if got == want else 'FAIL', what))
    good = sum(got == want for _, got, want in cases)
    print('SELFTEST hot_calls same-hot-elf %d/%d' % (good, len(cases)))
    return 0 if good == len(cases) else 1


def main():
    import hot_pass   # it takes Elf and the walk from this module
    if sys.argv[1:] == ['--selftest']:
        return (names_selftest() | calls_selftest() | roots_selftest() | same_hot_selftest()
                | same_hot_elf_selftest() | inline_slow_root_selftest() | hot_pass.pass_selftest())
    bad = dead_names(os.path.join(os.path.dirname(os.path.abspath(__file__)), '..', '..', 'mcu'),
                     list(ROOTS) + list(INLINE_ROOTS) + [r'main_pass$'] + list(MUST_INLINE))
    for b in bad:
        print('FAIL hot-path pattern names nothing in the source: ' + b)
    if bad or sys.argv[1:] == ['--names']:
        return 1 if bad else 0
    if sys.argv[1:2] == ['--same-hot']:
        return same_hot(sys.argv[2:4], '--list' in sys.argv) if len(sys.argv) >= 4 else usage()
    if len(sys.argv) < 2 or sys.argv[1].startswith('-') or any(a not in KNOWN for a in sys.argv[2:] if a.startswith('--')):
        return usage()
    e = Elf(sys.argv[1])
    starts, dem, calls = e.starts, e.dem, e.calls
    if '--inline' in sys.argv:
        return inline_check(e)
    roots, fails = find_roots(ROOTS, lambda a: dem.get(starts[a], starts[a]), starts, calls=calls)
    for f in fails:
        print(f)
    if fails:
        return 1
    edges = pointer_edges(e)
    for l in cut_lines(e):
        print(l)
    seen, via = walk_plain(e, roots)
    if '--reachable' in sys.argv:
        for a in sorted(seen):
            print('  reach 0x%08x %s' % (a, dem.get(starts[a], starts[a])[:140]))
    bad = allowed = 0
    allowed_names = []
    for a in sorted(x for x in seen if x >= SLOW):
        n = dem.get(starts[a], starts[a])
        why = next((w for r, w in ALLOW.items() if re.search(r, n)), None)
        if why:
            allowed += 1
            allowed_names.append(n)
            if '--list' in sys.argv:
                print('  allowed 0x%08x %s (%s)' % (a, n[:110], why))
            continue
        bad += 1
        # Every reachable fast caller, not only the first found: one fix pass per gate run.
        callers = sorted(dem.get(starts[c], starts[c])[:80]
                         + ('' if a in calls.get(c, ()) else ' (pointer)')
                         for c in seen if c < SLOW and a in edges(c))
        print('  SLOW 0x%08x %s <- %s' % (a, n[:110], ' | '.join(callers) or '?'))
    print('%s hot-path calls: %d reachable from %d root(s), %d slow (%d allowed)' % ('FAIL' if bad else 'PASS', len(seen), len(roots), bad + allowed, allowed))
    rc, lines = hot_pass.pass_check(e, '--list' in sys.argv)
    for l in lines:
        print(l)
    rc |= 1 if bad else 0
    if '--memx' in sys.argv:
        rc |= memx_list(sys.argv[sys.argv.index('--memx') + 1], sorted(set(allowed_names)), '--write' in sys.argv)
    return rc


MEMX_BEGIN = 'HOT-ALLOWLIST-BEGIN'
MEMX_END = 'HOT-ALLOWLIST-END'


def memx_list(path, names, write):
    """The memory.x allow-list block (one name per line between the markers) against the walk's allowed slow calls.
    The block lies between MEMX_BEGIN and MEMX_END, one demangled name per line, sorted; `write` generates it. stack_frames.sh runs the
    compare: it FAILs, naming the memory.x line, when a callee became allowed or slow or left the slow zone; the list is then generated
    again and reviewed with the placement change. Comment only: no byte of flash."""
    assert not any('*/' in n or '/*' in n for n in names), 'a name would end the linker-script comment'
    lines = open(path).read().split('\n')
    b = next((i for i, l in enumerate(lines) if MEMX_BEGIN in l), None)
    e = next((i for i, l in enumerate(lines) if MEMX_END in l), None)
    if b is None or e is None or e <= b:
        print('FAIL hot allow-list: %s has no %s / %s block' % (path, MEMX_BEGIN, MEMX_END))
        return 1
    have = [l.strip() for l in lines[b + 1:e]]
    if have == names:
        print('PASS hot allow-list: %s lines %d-%d list the %d allowed slow calls of the walk' % (path, b + 2, e, len(names)))
        return 0
    if write:
        lines[b + 1:e] = ['   ' + n for n in names]
        open(path, 'w').write('\n'.join(lines))
        print('WROTE hot allow-list: %s (%d names)' % (path, len(names)))
        return 0
    miss = [n for n in names if n not in have]
    gone = [n for n in have if n not in names]
    for n in miss:
        print('  walk allows, %s:%d-%d lacks: %s' % (path, b + 2, e, n[:140]))
    for n in gone:
        print('  %s:%d lists, walk does not allow: %s' % (path, b + 2 + have.index(n), n[:140]))
    print('FAIL hot allow-list STALE: %s:%d-%d differs from the walk (%d missing, %d stale); regenerate: python3 toolchain/flash/hot_calls.py ELF --memx %s --write'
          % (path, b + 2, e, len(miss), len(gone), path))
    return 1


def out_of_line(e, roots, must):
    """(seen, lines): the functions of the plain walk from `roots`, one line with the callers per
    function that a pattern of `must` names."""
    seen, _ = walk_plain(e, roots)
    edges = pointer_edges(e)
    # reach() does not enter a function in slow flash: a root there would hide every callee of it
    lines = ['  SLOW root 0x%08x %s (its callees are not walked)' % (a, e.name(a)[:80])
             for a in sorted(roots) if a >= SLOW]
    for a in sorted(seen):
        why = next((w for r, w in must.items() if re.search(r, e.name(a))), None)
        if why:
            callers = sorted({e.name(c)[:70] for c in seen if a in edges(c)})
            lines.append('  CALL 0x%08x %s%s (%s) <- %s' % (
                a, e.name(a)[:80], ' [slow flash]' if a >= SLOW else '', why, ' | '.join(callers)))
    return seen, lines


def inline_check(e):
    """--inline: MUST_INLINE functions reachable (out of line) from INLINE_ROOTS, each with its callers."""
    roots, fails = find_roots(INLINE_ROOTS, e.name, e.starts, calls=e.calls)
    for f in fails:
        print(f)
    if fails:
        return 1
    seen, lines = out_of_line(e, roots, MUST_INLINE)
    for l in lines:
        print(l)
    print('%s hot-path inline: %d reachable from %d root(s), %d finding(s) (slow root or must-inline helper called out of line)'
          % ('FAIL' if lines else 'PASS', len(seen), len(roots), len(lines)))
    return 1 if lines else 0


if __name__ == '__main__':
    sys.exit(main())
