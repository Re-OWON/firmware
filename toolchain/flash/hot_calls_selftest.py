"""Self-tests of hot_calls.py (hot_calls.py --selftest runs them): the names, calls and roots tests, and
the walks on crafted ELF texts (craft, which hot_pass.py's self-test uses too). Reads no ELF; writes one
small source tree into a fresh temp dir."""
import os
import tempfile

import hot_pass
from hot_calls import (INLINED_INTO, SLOW, Elf, call_target, cut_lines, dead_names, diff_hot, find_roots, hot_keys,
                       hot_set, out_of_line, reach, walk_plain)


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


def selftest():
    return (names_selftest() | calls_selftest() | roots_selftest() | same_hot_selftest()
            | same_hot_elf_selftest() | inline_slow_root_selftest() | hot_pass.pass_selftest())
