#!/usr/bin/env python3
"""CONST-REG-CHECK: every clocked register named in the emitted top has a flip-flop
in the synth netlist. Catches a register that synthesis removed because its D collapsed to a constant (`destuff & Cat(a, b)`
zero-extends destuff). Host only, reads two files, writes nothing.
Inputs: EMITTED.v = the Verilog of `python -m scope.emit chip DIR` (module names are the hierarchy path, one module per
Amaranth fragment); SYNTH0.json = a yosys JSON of the flow (fpga/build/pnr/runs/*/synth0.json, flat top module hds307s_fpga).
A clocked register = a `reg` of a module (not a memory array) that is the target of a non-blocking `<=` (the emit writes
every sequential assignment as `name <= ...;` and every combinational one as assign / `=`). Its synth name = the module
path without the top module name + '.' + the register name (the netname 'u_core.trigger.serial$116.ser_stuff_pend',
yosys attribute hdlname = the same path space-joined). It has a FF when at least one bit of that net is the Q of a FF cell
(type DFF*, EG_LOGIC_FF-like; BRAM / DSP / SLICE registers are not counted: a register absorbed there is allow-listed;
a register written only from a memory array read `r <= mem[addr]` is the BRAM output register and a register written only with constant literals is constant by
the source and a register nothing reads is dead: all three are left out, counted).
Names: yosys keeps one name per signal, so a register copied by plain assigns / port connections to another module
(r_depth -> recorder.settings) carries the name of the last one: the check joins the signals of the emitted Verilog
(bit-level union over `assign a[..] = b[..]` and `.port(wire)` connections, down the instance tree) and asks for a FF
on any name of the class.
No net, a net of constants only, or a net no FF drives = no FF. A register with some bits without FF (a counter's top bit
never set) is not flagged; `--bits` lists them as information.
A register without any FF that synthesis merged as a whole into an equal one passes when a register of the same instance has
the same clock, the same always block apart from its name (input, enable, reset), the same width and start value, and has FFs;
the report prints `merged  A: ... as B`. A partner without FF does not count, so a register really lost still fails.
ALLOW (below) = reg path -> why no FF is correct; fnmatch patterns (* ?) allowed. An entry that matches no emitted
register fails too (stale); an entry whose registers all have a FF prints a note.
Usage: python3 -I toolchain/check/const_reg_check.py EMITTED.v SYNTH0.json [--bits]
       python3 -I toolchain/check/const_reg_check.py --init EMITTED.v SYNTH.json
       python3 -I toolchain/check/const_reg_check.py --selftest
--init = FF-INIT-CHECK: the power-up value of every flip-flop (REGSET SET = 1, RESET = 0; also REG<k>_REGSET of the slices
eg4_legalize folds flip-flops into) equals the start value of its register in EMITTED.v. SYNTH.json = the legalized synth.json
(synth0.json works too). fpga/common/flow/flow_build.sh runs it once per synthesis. A register bit driven by logic, a block RAM
or a DSP instead of a flip-flop fails as NOT COMPARABLE (the EG4 maps of yosys invert no flip-flop and move no register with a
start value into a RAM or DSP); bits not compared are listed with the reason. The registers inside pad cells (IDDR / ODDR), PLL,
BRAM and MULT18 cells the source instantiates are settings of those cells, no flip-flops: not covered.
HDS_BOARD (as pnr.sh exports it) adds the entries of that board (BOARD_ALLOW, BOARD_CONST_BITS).
HDS_BUILD (hex, the environment of pnr.sh, as the emit reads it) = the build word: the constant bits of rd_group_0 follow it (CONST_BITS).
HDS_IMAGE=restore or pads (the same environment) = the restore image or the pad test design (fpga/boards/lvds_pads), which have none of
the registers of CONST_BITS: their list is empty.
Last line: CONST-REG-CHECK PASS n registers | FAIL k without FF; exit 0 | 1 (selftest: SELFTEST PASS | FAIL, 0 | 1)."""
import collections
import fnmatch
import json
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
FIX = os.path.join(HERE, 'fixtures')

# reg path (module path without the top module + '.' + reg name) -> why synthesis legitimately has no FF. Triaged 12-21
# (CONST-REG-TRIAGE) on the emit of the trees of ni11 (3e5f9cb00) and takeok8 (d48f87466) against both synth0.json
# (gf s7_pnr_ni11 s8, s7_pnr_takeok8 s1). "dup" = the same D / enable / clock as the named register, yosys opt_merge keeps one FF
# (the net bit shared by two names in the netlist, or the surviving name below with its FF); the surviving name differs per run.
# Source lines = hds307s/fpga/<package>/.
ALLOW = {
    'u_core.compose.colour_rgb':
        'dup of compose.span_data_q (compose.py: both `.eq(ws.data)`, no enable, no reset)',
    'u_core.gen.ramp.ramp_start':
        'dup of gen.gate_stop (gen.py: gate_stop `.eq(load)`; gen_core.py Ramp: `.eq(self.load)` = taking = load; no enable)',
    'u_core.recorder.writer.newest_idx':
        'port trace.last of the writer, read by the benches only: no RTL reader in the chip',
    'u_core.recorder.writer.event_idx':
        'port trace.trig of the writer, read by the benches only: no RTL reader in the chip',
    'u_core.store.waddr_c0': 'dup of store.waddr_c3 (store.py:34: waddr_c0..c3 all `.eq(addr1[2:14])`, no enable); net '
                                      'store.waddr_c3 12 of 12 FF in both runs',
    'u_core.store.waddr_c1': 'dup of store.waddr_c3 (store.py:34, see waddr_c0)',
    'u_core.store.waddr_c2': 'dup of store.waddr_c3 (store.py:34, see waddr_c0)',
    'u_core.trigger.debug__forced':
        'no RTL reader, kept (IFACE-DEAD-BITS): Trigger._event writes debug.forced for the testbenches; '
        'tb_trigger (force rows, holdoff) and tb_trigger_ref (per event vs ref_model.py) check it, the trigger block '
        'observable of the real / forced decision (iface.py TriggerDebug)',
}

# rd_group_0 (facade.py: the group_word registers of the read mux, here group 0 = the OR of the read words
# 0x00-0x0F): map_rev 0x0405 (the map_rev row of rows_base.py), image_kind 1..3 (its image_kind row), the
# status bits 0 1 2 4 6 and events 0..4 (its events row) set the bits 0..4, 6 and 10; the build word
# `Const(build, 16)` (own_reads in facade.py) = HDS_BUILD (pnr.sh:22-24, the first 4 hex digits of the
# image commit; build_word() in netlist.py reads it as hex, 0 when unset) sets what it has. The other
# bits are constant 0 exactly when the build word has them 0 (the ni16 emit: terms 0x0401, 0x0001,
# 16'hf4fb, status ORs, v3_events).
RD0_BUILD_ONLY = (5, 7, 8, 9, 11, 12, 13, 14, 15)


def rd0_constant(build):
    return tuple(i for i in RD0_BUILD_ONLY if not build >> i & 1)


# FF-INIT-CHECK (--init): registers that kept some flip-flops and have other bits constant in the netlist: reg path (fnmatch) ->
# (the constant bits or a function of the build word -> bits, why). Any other register with constant bits fails (ni11 kind: a constant
# D loses part of a register), and an
# entry for which the netlist has no such register fails too (STALE ENTRY, const_bit_failures: the list cannot get old). List
# of the netlist ni16 (gf s7_pnr296 s7pnr_s4, 12-25), each entry with the line of the source that keeps the bits at 0 (CONST-BITS).
# Source paths: hds307s/fpga/<package>/.
CONST_BITS = {
    'u_core.compose.hw_hold': (range(12, 16), 'cdc.py:64,72 `hold_w` 16 bits loaded with `word`; compose.py:77,149 the word '
        'is Cat(ref_show 4, progress 8) = 12 bits'),
    'u_core.compose.hw_lcd_0': (range(12, 16), 'cdc.py:66,74 `copy` 16 bits written from hold_w; compose.py:150 reads copy[:12] only'),
    'u_core.compose.xy_row_addr': ((0, 1), 'compose.py:393: `xy_row_addr + XY_ROW_BITS` from 0, the step is a multiple of 4: bits 0, 1 stay 0'),
    'u_core.facade.rd_group_0': (rd0_constant, 'facade.py:238-245 and facade.py:209 `build` = HDS_BUILD: the bits of RD0_BUILD_ONLY '
        'that the build word has 0 (a function of the build number: rd0_constant)'),
    'u_core.facade.rd_group_1': (range(5, 16), 'facade.py:238-245: OR of the read words of 0x10-0x1F; the only readable row there is seg_count 0x1C, 5 bits '
                                               '(rows_recorder.py:36-38, 0..16): bits 5..15 never set'),
    'u_core.readout.kind': ((0,), 'readout.py:90: `Mux(roll, TakeKind.LIVE, TakeKind.NEXT)` = 2 or 0 (iface.py:130,132): bit 0 stays 0'),
    'u_core.readout.prefetch.fetch.base': (range(0, 10), 'reader.py:32-34 `base` = ring_geometry(n, ring, 14).base: Cat(0 x (14-k), ring[:k]) with k <= '
        'SEG_LOG2_MAX = 4 (iface.py:60,69-70): only bits 10..13 can be set'),
    'u_core.recorder.writer.store_wr__addr': ((0,), 'record_writer.py:122: `(elem.idx << 2 or << 1) & byte_mask | ring_base`: '
                                             'the index is shifted by at least 1 and ring_base (iface.py:66-72 ring_geometry) is a multiple of a '
                                             'power of two above 1: bit 0 stays 0'),
    'u_core.store.addr1': ((0,), 'store.py:31,33 `addr1` takes self.wr.addr, which record_writer.py:122 drives (bit 0 stays 0, see store_wr__addr); '
                                 'store.py:34 waddr_c0..c3 take addr1[2:14]'),
    'u_core.xy.fetch.base': (range(0, 10), 'xy.py:117 WordFetch: the same `base` as readout.prefetch.fetch.base (reader.py:32-34, iface.py:60,69-70)'),
    'u_core.xy.sn': ((0, 1), 'xy.py:119 `sn` 3 bits, set only to 0 (:130) or 4 (:133): bits 0, 1 never set'),
    'u_core.xy.xy_a': ((0, 1, 2, 3, 4, 15), 'xy.py:181: `(xy_row << 6) + (xy_row << 5)` = 96 * row: a multiple of 32 (bits 0..4 = 0), below 2^15'),
    'u_core.xy.xy_b': (range(11, 16), 'xy.py:182: `(xy_row << 2) + xy_c1[1:8]`: below 2^11, bits 11..15 never set'),
}
# the same two lists for the registers that only one board has: value of HDS_BOARD -> its own entries, added to the lists above
NO_PIN = 'fectl.py:136-137 writes it on every board; boards/hds2102_ls/board_pins.py has no pin for the field: no reader in this chip'
LANE_0 = ((0,), 'lvds_capture.py lane_check(): bit k = lane k against lane 0, so bit 0 is `Const(0, 1)`')
BOARD_ALLOW = {'hds2102_ls': {'u_core.fectl.board__adc_mux': NO_PIN, 'u_core.fectl.board__adc_clk0_inv': NO_PIN}}
BOARD_CONST_BITS = {'hds2102_ls': {'u_link.capture.' + reg: LANE_0 for reg in (
    'check_a_sync.stage0', 'check_a_sync.stage1', 'check_b_sync.stage0', 'check_b_sync.stage1', 'lane_align_a', 'lane_align_b')}}
BOARD_CONST_BITS['hds2102_ls']['u_core.facade.rd_group_0'] = (
    lambda build: tuple(i for i in rd0_constant(build) if i != 8),
    'as above; bit 8 is also the board code 1 in image_kind [15:8] (boards/hds2102_ls/__init__.py), so it is never constant')

# the HDS2202 board: the same pins and link block, board code 2 = bit 9
BOARD_ALLOW['hds2202_ls'] = BOARD_ALLOW['hds2102_ls']
BOARD_CONST_BITS['hds2202_ls'] = {**BOARD_CONST_BITS['hds2102_ls'], 'u_core.facade.rd_group_0': (
    lambda build: tuple(i for i in rd0_constant(build) if i != 9),
    'as above; bit 9 is also the board code 2 in image_kind [15:8] (boards/hds2202_ls/__init__.py), so it is never constant')}


def of_board(common, own, env):
    """the list of the board that the environment names (HDS_BOARD, as boards/__init__.py reads it)"""
    return {**common, **own.get(env.get('HDS_BOARD'), {})}


FF_TYPES = ('DFF', 'EG_LOGIC_FF', 'EG_LOGIC_DFF', 'AL_DFF')
SLICE_TYPES = ('EG_PHY_MSLICE', 'EG_PHY_LSLICE')


def clean(name):
    """a Verilog identifier as written by the emit: `\\name ` (escaped, trailing space) -> name"""
    name = name.strip()
    return name[1:] if name.startswith('\\') else name


ID = r'(?:\\\S+|[A-Za-z_][\w$]*)'
KEYWORDS = {'assign', 'always', 'wire', 'reg', 'input', 'output', 'inout', 'module', 'endmodule', 'initial', 'function',
            'endfunction', 'if', 'else', 'begin', 'end', 'case', 'endcase', 'parameter', 'localparam', 'default'}


class Mod:
    """one module of the emitted Verilog: widths of its wires / ports / regs, clocked registers, pure wire copies
    (assign a[..] = b[..]; port connections are in `insts`)"""
    def __init__(self, name):
        self.name, self.width, self.clocked, self.assigns, self.insts = name, {}, set(), [], []
        self.init = {}          # name -> start value of its declaration `reg [..] name = <literal>;`; None = none (or not a literal)
        self.cells = {}         # DFF cell written in the source: instance name -> (Q expression, power-up value)
        self.notmem = set()
        self.unread = set()     # clocked registers no line of the module reads (synthesis removes them, right)
        self.lit = {}           # clocked register -> True while every assignment is a constant literal
        self.const = set()      # registers written only with constant literals: constant by the source, no FF is right
        self.memread = set()    # clocked registers whose only assignments read a memory array (BRAM output register)
        self.proc = {}          # clocked register that is the only target of its always block -> (clock, body with its name masked)


def bits_of(expr, width):
    """LSB-first list of (name, bit) of a plain reference `n`, `n[i]`, `n[h:l]` or a concatenation of them; None for
    anything else (constants give None entries, an operator expression gives None as a whole)"""
    expr = expr.strip()
    if expr.startswith('{') and expr.endswith('}'):
        out = []
        for part in reversed(split_top(expr[1:-1])):
            p = bits_of(part, width)
            if p is None:
                return None
            out += p
        return out
    m = re.fullmatch(r'(%s)\s*(?:\[\s*(\d+)\s*(?::\s*(\d+)\s*)?\])?' % ID, expr)
    if m:
        n = clean(m.group(1))
        if n not in width:
            return None
        if m.group(2) is None:
            return [(n, i) for i in range(width[n])]
        hi = int(m.group(2))
        lo = int(m.group(3)) if m.group(3) is not None else hi
        return [(n, i) for i in range(lo, hi + 1)]
    m = re.fullmatch(r"\d+'[bhdo][0-9a-fA-FxXzZ_]+|\d+", expr)
    if m:
        w = int(expr.split("'")[0]) if "'" in expr else 32
        return [None] * w
    return None


def literal(s):
    """value of a Verilog literal (12'h0ff, 4'd3, 0); None for anything else (x / z digits, an expression)"""
    m = re.fullmatch(r"(?:\d*'s?([bhdo]))?([0-9a-fA-F_]+)", s.strip())
    try:
        return int(m.group(2).replace('_', ''), {'b': 2, 'o': 8, 'h': 16}.get(m.group(1), 10)) if m else None
    except ValueError:
        return None


def split_top(s):
    """split on commas outside braces"""
    out, depth, cur = [], 0, ''
    for ch in s:
        if ch == '{':
            depth += 1
        elif ch == '}':
            depth -= 1
        if ch == ',' and depth == 0:
            out.append(cur)
            cur = ''
        else:
            cur += ch
    return out + [cur]


def parse(text):
    """({module name: Mod}, top module name) of the emitted Verilog"""
    mods, top = {}, None
    for chunk in re.split(r'^(?=module )', text, flags=re.M):
        mm = re.match(r'module\s+(%s)\s*\(' % ID, chunk)
        if not mm:
            continue
        mod = Mod(clean(mm.group(1)))
        top = top or mod.name
        mods[mod.name] = mod
        arrays = set()
        for d in re.finditer(r'^\s*(?:input|output|inout|wire|reg)\s+(?:signed\s+)?(?:\[(\d+):(\d+)\]\s*)?(%s)\s*(\[[^\]]*\])?'
                             r'(?:\s*=\s*([^;\n]*);)?' % ID, chunk, re.M):
            n = clean(d.group(3))
            if d.group(5):
                mod.init[n] = literal(d.group(5))
            if d.group(4):
                arrays.add(n)       # memory array: no register
            elif d.group(1) is not None:
                mod.width[n] = int(d.group(1)) - int(d.group(2)) + 1
            else:
                mod.width[n] = 1
        for a in re.finditer(r'^\s*(%s)\s*(?:\[[^\]]*\])?\s*<=\s*(.*?);' % ID, chunk, re.M):
            n = clean(a.group(1))
            if n in mod.width and n not in arrays and re.search(r'^\s*reg\s+(?:signed\s+)?(?:\[[^\]]*\]\s*)?%s\b' % re.escape(a.group(1).strip()),
                                                                chunk, re.M):
                mod.clocked.add(n)
                lit = bool(re.fullmatch(r"\d+'[bhdo][0-9a-fA-F_]+", a.group(2).strip()))
                mod.lit[n] = mod.lit.get(n, True) and lit
                rhs = re.match(r'(%s)\s*\[' % ID, a.group(2).strip())
                (mod.memread if rhs and clean(rhs.group(1)) in arrays else mod.notmem).add(n)
        mod.memread -= mod.notmem
        mod.const = {n for n, v in mod.lit.items() if v}
        for blk in re.finditer(r'^  always @\((posedge [^)]*)\)[ \t]*(?:begin)?[ \t]*\n((?:   +[^\n]*\n)*)', chunk, re.M):
            targets = {clean(t) for t in re.findall(r'^\s*(%s)\s*(?:\[[^\]]*\])?\s*<=' % ID, blk.group(2), re.M)}
            if len(targets) == 1 and targets <= mod.clocked:
                n = targets.pop()
                mod.proc[n] = (blk.group(1), re.sub(r'(?<![\w$])\\?' + re.escape(n) + r'(?![\w$])', '@@', blk.group(2)))
        for n in mod.clocked:
            ident = r'(?<![\w$])\\?' + re.escape(n) + r'(?![\w$])'
            reads = [ln for ln in chunk.split('\n') if re.search(ident, ln)
                     and not re.match(r'\s*(reg|wire)\s', ln) and not re.match(r'\s*\\?' + re.escape(n) + r'\s*(\[[^\]]*\]\s*)?<=', ln)]
            if not reads:
                mod.unread.add(n)
        for a in re.finditer(r'^\s*assign\s+(.+?)\s*=\s*(.+?);\s*$', chunk, re.M):
            l, r = bits_of(a.group(1), mod.width), bits_of(a.group(2), mod.width)
            if l and r:
                mod.assigns.append((l, r))
        for i in re.finditer(r'^\s*DFF\s*(?:#\(([^()]*(?:\([^()]*\)[^()]*)*)\)\s*)?(%s)\s*\((.*?)\n\s*\);' % ID, chunk, re.M | re.S):
            par = dict(re.findall(r'\.(\w+)\("(\w+)"\)', i.group(1) or ''))
            pin = re.search(r'^\s*\.Q\s*\((.*)\)\s*,?\s*$', i.group(3), re.M)
            if pin:
                mod.cells[clean(i.group(2))] = (pin.group(1), regset({'parameters': par}, 'REGSET', 'RESET'))
        for i in re.finditer(r'^\s*(%s)\s+(%s)\s*\(\s*\n(.*?)\n\s*\);' % (ID, ID), chunk, re.M | re.S):
            if clean(i.group(1)) in KEYWORDS:
                continue
            conns = []
            for c in re.finditer(r'^\s*\.(%s)\s*\((.*)\)\s*,?\s*$' % ID, i.group(3), re.M):
                conns.append((clean(c.group(1)), c.group(2)))
            mod.insts.append((clean(i.group(1)), clean(i.group(2)), conns))
    return mods, top


def instances(mods, top):
    """every instance of the design as (instance path, module); the top's path is ''"""
    out, stack = [], [('', top)]
    while stack:
        path, mname = stack.pop()
        out.append((path, mname))
        for cm, iname, _ in mods[mname].insts:
            if cm in mods:
                stack.append((path + '.' + iname if path else iname, cm))
    return out


def emitted_regs(text):
    """{instance path: [clocked register names]} of the emitted Verilog (the top's path is '')"""
    mods, top = parse(text)
    return {p: sorted(mods[m].clocked) for p, m in instances(mods, top) if mods[m].clocked}


def regset(cell, key, default):
    """1 / 0 of the setting `key` = SET / RESET of a cell (a slice FF powers up at it: silicon test si1, eg4_prims.v)"""
    return {'SET': 1, 'RESET': 0}[cell.get('parameters', {}).get(key, default).strip()]


def synth_ffs(js):
    """(netname -> bits, {FF Q bit: power-up value}, {bit: type of the cell that drives it}) of the synth top module; the
    netname = hdlname path joined by '.'. FF = a DFF cell or, after eg4_legalize, FF k of a slice (pin q[k], REG<k>_REGSET).
    A setting that is absent counts as the default of the cell (eg4_prims.v: DFF RESET, slice SET)."""
    mods = js['modules']
    top = [k for k, m in mods.items() if m.get('attributes', {}).get('top')]
    m = mods[top[0]] if top else next(iter(mods.values()))
    q, driver = {}, {}
    for c in m['cells'].values():
        for port, bits in c['connections'].items():
            if c.get('port_directions', {}).get(port) == 'output':
                driver.update((b, c['type']) for b in bits if isinstance(b, int))
        if c['type'].startswith(FF_TYPES):
            q.update((b, regset(c, 'REGSET', 'RESET')) for b in c['connections'].get('Q', []) if isinstance(b, int))
        elif c['type'] in SLICE_TYPES:
            q.update((b, regset(c, 'REG%d_REGSET' % k, 'SET')) for k, b in enumerate(c['connections'].get('q', []))
                     if isinstance(b, int))
    nets = {}
    for key, n in m['netnames'].items():
        path = n.get('attributes', {}).get('hdlname', '').replace(' ', '.') or key
        nets[path] = n['bits']
    return nets, q, driver


class Classes:
    """union-find over bits (instance path, wire name, bit): two bits are one signal when a plain assign or a port
    connection joins them (yosys keeps one name per signal after flatten, so a register copied to another module's port
    carries the name of the last one)"""
    def __init__(self):
        self.up = {}

    def find(self, x):
        self.up.setdefault(x, x)
        while self.up[x] != x:
            self.up[x] = self.up[self.up[x]]
            x = self.up[x]
        return x

    def union(self, a, b):
        self.up[self.find(a)] = self.find(b)


def signal_classes(text):
    """(modules, instances, Classes) of the emitted Verilog: every signal bit in the class of the bits it is a plain copy of"""
    mods, top = parse(text)
    cl, insts = Classes(), instances(mods, top)
    for path, mname in insts:
        mod = mods[mname]
        for l, r in mod.assigns:
            for x, y in zip(l, r):
                if x and y:
                    cl.union((path, x[0], x[1]), (path, y[0], y[1]))
        for cm, iname, conns in mod.insts:
            if cm not in mods:
                continue
            cpath = path + '.' + iname if path else iname
            for port, expr in conns:
                pb = bits_of(expr, mod.width)
                if pb and port in mods[cm].width:
                    for i, x in enumerate(pb[:mods[cm].width[port]]):
                        if x:
                            cl.union((cpath, port, i), (path, x[0], x[1]))
    for path, mname in insts:
        for n in mods[mname].clocked:
            for i in range(mods[mname].width[n]):
                cl.find((path, n, i))
        for expr, _ in mods[mname].cells.values():
            for x in bits_of(expr, mods[mname].width) or []:
                if x:
                    cl.find((path,) + x)
    return mods, insts, cl


def reg_ff_bits(text, nets, q):
    """{register path: (bits with FF, width)} for every clocked register of every instance"""
    mods, insts, cl = signal_classes(text)
    ff = set()
    for (path, name, bit) in list(cl.up):
        bits = nets.get(path + '.' + name if path else name)
        if bits and bit < len(bits) and bits[bit] in q:
            ff.add(cl.find((path, name, bit)))
    out, mem, const, unread = {}, [], [], []
    for path, mname in insts:
        mem += [path + '.' + n if path else n for n in mods[mname].memread]
        const += [path + '.' + n if path else n for n in mods[mname].const]
        unread += [path + '.' + n if path else n for n in mods[mname].unread - mods[mname].const]
        for n in mods[mname].clocked - mods[mname].memread - mods[mname].const - mods[mname].unread:
            w = mods[mname].width[n]
            out[path + '.' + n if path else n] = (sum(1 for i in range(w) if cl.find((path, n, i)) in ff), w)
    return out, sorted(mem), sorted(const), sorted(unread)


def merge_partners(text, have, allow):
    """{register without any flip-flop: register that replaces it}. Synthesis merges registers with equal inputs (opt_merge) and
    keeps the flip-flops under the name of one of them, a different one from build to build. A register without flip-flop, not
    allow-listed, has a partner when a register of the same instance has the same clock, the same always block apart from its
    own name (input, enable, reset), the same width and the same start value, and has flip-flops itself. The partner that also
    lost its flip-flops does not count."""
    mods, insts, _ = signal_classes(text)
    keys = {}
    for path, mname in insts:
        mod = mods[mname]
        for n, (clk, body) in mod.proc.items():
            keys.setdefault((path, clk, body, mod.width[n], mod.init.get(n)), []).append(path + '.' + n if path else n)
    group = {r: k for k, rs in keys.items() for r in rs}
    out = {}
    for r, (h, w) in have.items():
        if h or r not in group or any(fnmatch.fnmatchcase(r, a) for a in allow):
            continue
        same = [x for x in keys[group[r]] if x != r and have.get(x, (0, 0))[0]]
        if same:
            out[r] = sorted(same)[0]
    return out


def check(have, allow, merged=None):
    """([registers without FF not allow-listed], [allowed registers without FF], [stale allow patterns],
    {pattern: allowed registers that have a FF}, register count, [(reg, bits with FF, width) partial]);
    merged = merge_partners(): registers without FF that pass"""
    regs = sorted(have)
    merged = merged or {}
    bad, ok_missing, partial, with_ff = [], [], [], {}
    for r in regs:
        h, w = have[r]
        pat = next((k for k in allow if fnmatch.fnmatchcase(r, k)), None)
        if h == 0:
            if r not in merged:
                (ok_missing if pat else bad).append(r)
        else:
            if pat:
                with_ff.setdefault(pat, []).append(r)
            if h < w:
                partial.append((r, h, w))
    stale = [k for k in allow if not any(fnmatch.fnmatchcase(r, k) for r in regs)]
    return bad, ok_missing, stale, with_ff, len(regs), partial


def report_left_out(mem, const, unread, out):
    """The registers left out of the run without --init, counted and named (a source change that cuts the only reader of a register
    moves it into the third list: the name shows it)."""
    for names, what in ((mem, 'memory read-data registers not counted (written only from a memory array read: the FF is the BRAM output register)'),
                        (const, 'registers written only with constant literals in the source not counted (no FF is the design)'),
                        (unread, 'registers no line reads (dead, synthesis removes them) not counted')):
        out('%d %s' % (len(names), what))
        if names:
            out('  ' + ' '.join(names))


def run(emitted_path, synth_path, bits=False, allow=None, out=print):
    allow = of_board(ALLOW, BOARD_ALLOW, os.environ) if allow is None else allow
    with open(emitted_path) as f:
        text = f.read()
    with open(synth_path) as f:
        nets, q, _ = synth_ffs(json.load(f))
    have, mem, const, unread = reg_ff_bits(text, nets, q)
    merged = merge_partners(text, have, allow)
    bad, ok_missing, stale, with_ff, n, partial = check(have, allow, merged)
    for r in bad:
        out('NO FF  %s' % r)
    for r, p in sorted(merged.items()):
        out('merged  %s: no flip-flop of its own, same clock / input / enable / reset / start value as %s, which has' % (r, p))
    for r in ok_missing:
        out('allowed no FF  %s: %s' % (r, allow[next(k for k in allow if fnmatch.fnmatchcase(r, k))]))
    for k, rs in sorted(with_ff.items()):
        out('note: allow %r has a FF now (%d registers)' % (k, len(rs)))
    for k in stale:
        out('STALE allow entry (no emitted register matches)  %s' % k)
    if bits:
        for r, h, w in partial:
            out('bits   %s: %d of %d bits with FF' % (r, h, w))
    fail = len(bad) + len(stale)
    report_left_out(mem, const, unread, out)
    out('CONST-REG-CHECK %s %d registers%s' % ('PASS' if not fail else 'FAIL', n,
                                                 '' if not fail else ' | %d without FF, %d stale allow' % (len(bad), len(stale))))
    return 0 if not fail else 1


def init_check(text, js):
    """FF-INIT-CHECK of one netlist: ([failure lines], {reason: {register: bits}} of the bits not
    compared, [flip-flops yosys made without a register of the source], counts, {register: constant bits}). Every flip-flop bit a source register or a DFF
    cell of the source names is compared with the start value of the source. The 5th value: {register: bits that are constant} of the registers with
    flip-flops left."""
    nets, q, driver = synth_ffs(js)
    top = next((m for m in js['modules'].values() if m.get('attributes', {}).get('top')), next(iter(js['modules'].values())))
    read = {b for c in top['cells'].values() for p, bits in c['connections'].items()
            if c.get('port_directions', {}).get(p) != 'output' for b in bits}
    read |= {b for p in top.get('ports', {}).values() if p['direction'] != 'input' for b in p['bits']}
    mods, insts, cl = signal_classes(text)
    netbits = {}                # class -> netlist bits of all its names
    for path, name, bit in list(cl.up):
        bits = nets.get(path + '.' + name if path else name)
        if bits and bit < len(bits):
            netbits.setdefault(cl.find((path, name, bit)), set()).add(bits[bit])
    todo = []                   # (register, class of each bit, start value or None, read from a memory array only)
    for path, mname in insts:
        mod, pre = mods[mname], path + '.' if path else ''
        todo += [(pre + n, [cl.find((path, n, i)) for i in range(mod.width[n])], mod.init.get(n), n in mod.memread)
                 for n in mod.clocked]
        todo += [(pre + n, [cl.find((path,) + x) for x in bits_of(expr, mod.width) or [] if x], value, False)
                 for n, (expr, value) in mod.cells.items()]
    fails, rest, seen, checked, n_regs, n_bits, consts = [], {}, set(), set(), 0, 0, {}
    for reg, classes, init, memread in sorted(todo):
        compared, constant = 0, []
        for i, k in enumerate(classes):
            have = netbits.get(k, set())
            ffs = have & q.keys()
            seen |= ffs
            why = None
            if init is None:
                if ffs and not memread:
                    fails.append('NO START VALUE  %s[%d]: the source gives none, the flip-flop starts at %d' % (reg, i, q[min(ffs)]))
                elif memread:
                    why = 'read from a memory only, no start value in the source (data register of the memory cell)'
            elif ffs:
                compared += 1
                checked |= ffs
                fails += ['WRONG START VALUE  %s[%d]: source %d, flip-flop %d' % (reg, i, init >> i & 1, q[b])
                          for b in ffs if q[b] != init >> i & 1]
            elif have & {'0', '1'}:
                fails += ['WRONG START VALUE  %s[%d]: source %d, constant %s in the netlist' % (reg, i, init >> i & 1, b)
                          for b in have & {'0', '1'} if int(b) != init >> i & 1]
                why = 'constant in the netlist, equal to the start value'
                constant.append(i)
            elif have & driver.keys():
                fails.append('NOT COMPARABLE  %s[%d]: driven by %s, not by a flip-flop (inverted, or moved into that cell)'
                             % (reg, i, '/'.join(sorted({driver[b] for b in have & driver.keys()}))))
            elif any(isinstance(b, int) and b in read for b in have):
                fails.append('NOT COMPARABLE  %s[%d]: read, but no cell drives it' % (reg, i))
            else:
                why = 'removed: nothing in the netlist reads it, or merged into a register with the same input'
            if why:
                rest.setdefault(why, collections.Counter())[reg] += 1
        n_regs += compared > 0
        n_bits += compared
        if compared and constant:           # a register that kept some flip-flops and lost others to a constant D (ni11 kind)
            consts[reg] = constant
    names = {}
    for name, bits in nets.items():
        for i, b in enumerate(bits):
            if b in q and b not in seen and (b not in names or names[b].startswith('$')):
                names[b] = '%s[%d]' % (name, i)
    orphans = [(names.get(b, '$bit%d' % b), v) for b, v in q.items() if b not in seen]
    fails += ['NO REGISTER  %s: a named flip-flop, but no register or DFF cell of the source' % n
              for n, _ in sorted(orphans) if not n.startswith('$')]
    made = sorted('%s starts at %d' % x for x in orphans if x[0].startswith('$'))
    return fails, rest, made, {'regs': n_regs, 'bits': n_bits, 'ffs': len(checked), 'total': len(q)}, consts


def const_bit_failures(consts, known, build=0):
    """Failure lines for the registers that kept a flip-flop but have constant bits in the netlist: a register not in CONST_BITS
    (new), or with other bits than listed; and every CONST_BITS entry that no register with constant bits matches (STALE ENTRY: the
    register is gone from the netlist, or has no constant bit any more), so the list cannot get old. An entry is a tuple (bits, why) with
    bits a sequence, or a function of the build word (int) -> bits (rd_group_0); an entry whose bits are none for this build word needs
    no register."""
    def bits_of_entry(entry):
        return sorted(entry[0](build) if callable(entry[0]) else entry[0])
    fails = []
    for reg, bits in sorted(consts.items()):
        want = next((v for k, v in known.items() if fnmatch.fnmatchcase(reg, k)), None)
        if want is None:
            fails.append('CONSTANT BITS  %s: bits %s are constant in the netlist, the other bits have a flip-flop; no CONST_BITS entry'
                         % (reg, bits))
        elif bits_of_entry(want) != bits:
            fails.append('CONSTANT BITS  %s: bits %s are constant, CONST_BITS has %s' % (reg, bits, bits_of_entry(want)))
    fails += ['STALE ENTRY  %s: CONST_BITS names it, the netlist has no such register with constant bits' % k
              for k in sorted(known) if bits_of_entry(known[k]) and not any(fnmatch.fnmatchcase(r, k) for r in consts)]
    return fails


def build_word(text, env):
    """(build word, failure lines): HDS_BUILD of the environment as the emit reads it (build_word() in netlist.py: hex, 0 when unset), when the emitted
    Verilog has the facade (rd_group_0): the word as the 16'h literal of the read term (facade.py:209) must be in the text, so a word
    that is not the one of this emit fails and is not taken for the build. Unset with a facade of a non-zero word cannot be told apart."""
    try:
        word = int(env.get('HDS_BUILD', '0'), 16)
    except ValueError:
        return 0, ['BUILD WORD  HDS_BUILD=%r is not hex' % env.get('HDS_BUILD')]
    if word and 'rd_group_0' in text and "16'h%04x" % word not in text:
        return word, ["BUILD WORD  HDS_BUILD=%x: no 16'h%04x term in the emitted Verilog (facade.py:209 Const(build, 16))" % (word, word)]
    return word, []


def run_init(text, js, out=print, const_bits=None, env=None):
    """FF-INIT-CHECK report. A register that lost its flip-flops as a whole fails unless ALLOW has it (check(), as without --init);
    a stale ALLOW entry is the business of the run without --init."""
    nets, q, _ = synth_ffs(js)
    fails, rest, made, n, consts = init_check(text, js)
    have = reg_ff_bits(text, nets, q)[0]
    env = os.environ if env is None else env
    allow = of_board(ALLOW, BOARD_ALLOW, env)
    merged = merge_partners(text, have, allow)
    fails += ['NO FLIP-FLOP  %s' % r for r in check(have, allow, merged)[0]]
    if const_bits is None and env.get('HDS_IMAGE') in ('restore', 'pads'):
        const_bits = {}
        out('check not asked of the ' + env['HDS_IMAGE'] + ' image: STALE ENTRY of CONST_BITS (registers of the product image); no constant bit is allowed')
    const_bits = of_board(CONST_BITS, BOARD_CONST_BITS, env) if const_bits is None else const_bits
    build, bad = build_word(text, env)
    fails += bad + const_bit_failures(consts, const_bits, build)
    for line in fails:
        out(line)
    for r, p in sorted(merged.items()):
        out('merged  %s: no flip-flop of its own, same clock / input / enable / reset / start value as %s, which has' % (r, p))
    for why, regs in sorted(rest.items()):
        out('not compared, %s: %d bits of %d registers' % (why, sum(regs.values()), len(regs)))
        out('  ' + ' '.join('%s(%d)' % x for x in sorted(regs.items())))
    if made:
        out('not compared, flip-flops of yosys without a register of the source (known kind: bank select of a memory read, start value free): %d'
            % len(made))
        for line in made:
            out('  ' + line)
    out('FF-INIT-CHECK %s %d of %d flip-flops compared (%d registers, %d bits), %d failures, %d flip-flops without a register'
        % ('FAIL' if fails or not n['ffs'] else 'PASS', n['ffs'], n['total'], n['regs'], n['bits'], len(fails), len(made)))
    return 1 if fails or not n['ffs'] else 0


def init_selftest(expect):
    """FF-INIT-CHECK on a cut of the fr2-m7 emit and its legalized netlist (pll0_reset starts at 1 in a DFF cell, ps_pos is signed,
    head_plus1 = 1 sits in ripple slices, one DFF cell of the source, two memory reads), good and with one damage each"""
    with open(os.path.join(FIX, 'ff_init_emit.v')) as f:
        text = f.read()
    with open(os.path.join(FIX, 'ff_init_synth.json')) as f:
        good = f.read()

    def case(label, want, net=None, src=text, known=None):
        """damage the netlist by net(cell of a net bit, netnames); the failure lines must be exactly those that start with want"""
        js = json.loads(good)
        m = js['modules']['hds307s_fpga']

        def ff(name, bit):
            b = m['netnames'][name]['bits'][bit]
            for c in m['cells'].values():
                for port, key in (('Q', 'REGSET'), ('q', 'REG%d_REGSET')):
                    if b in c['connections'].get(port, []):
                        return c, key % c['connections'][port].index(b) if '%' in key else key
        if net:
            net(ff, m)
        got = []
        rc = run_init(src, js, out=got.append, const_bits={} if known is None else known)
        fails = [ln for ln in got if re.match(r'(WRONG|NO|NOT|CONSTANT|STALE) [A-Z]', ln) or ln.startswith('NO FLIP-FLOP')]
        expect('init: ' + label, rc == (1 if want else 0) and len(fails) == len(want)
               and all(a.startswith(b) for a, b in zip(sorted(fails), sorted(want))))

    def flip(name, bit, value):
        def net(ff, m):
            c, key = ff(name, bit)
            c['parameters'][key] = value
        return net

    def drop(name, bit):
        def net(ff, m):
            c, key = ff(name, bit)
            del c['parameters'][key]
        return net

    def lut(ff, m):
        c, _ = ff('u_clocks.pll0_reset', 0)
        c.update(type='LUT4', connections={'F': c['connections']['Q']}, port_directions={'F': 'output'})

    def const(ff, m):
        m['netnames']['u_clocks.pll0_reset']['bits'] = ['0']
        del m['cells'][next(k for k, c in m['cells'].items() if c['type'] == 'DFF' and c['parameters']['REGSET'] == 'SET')]
    store = 'u_core.readout.prefetch.store.head_plus1'
    case('good netlist passes', [])

    def lose_bits(keep):
        """8 of the 9 bits of ps_pos constant 0 (one flip-flop left, the D of the others collapsed: ni11 kind)"""
        def net(ff, m):
            bits = m['netnames']['u_clocks.ps_pos']['bits']
            lost = {b for i, b in enumerate(bits) if i != keep}
            for k in [k for k, c in m['cells'].items() if lost & set(c['connections'].get('q', []))]:
                del m['cells'][k]               # the ripple slices of bits 1..8 (two flip-flops each; the one of bit 0 stays)
            bits[:] = [b if i == keep else '0' for i, b in enumerate(bits)]
        return net
    case('8 of 9 bits of a register constant 0 fails, not in CONST_BITS', ['CONSTANT BITS  u_clocks.ps_pos'], lose_bits(0))
    case('the same, listed with exactly these bits, passes', [], lose_bits(0), known={'u_clocks.ps_*': ((1, 2, 3, 4, 5, 6, 7, 8), 'x')})
    case('the same, listed with other bits, fails', ['CONSTANT BITS  u_clocks.ps_pos'], lose_bits(0),
         known={'u_clocks.ps_pos': ((1, 2, 3, 4, 5, 6, 7), 'x')})
    case('a listed register the netlist does not have fails (STALE ENTRY)', ['STALE ENTRY  u_clocks.gone'], known={'u_clocks.gone': ((0,), 'x')})
    case('REGSET of a DFF cell flipped', ['WRONG START VALUE  u_clocks.pll0_reset[0]: source 1, flip-flop 0'],
         flip('u_clocks.pll0_reset', 0, 'RESET'))
    case('REGSET of a ripple slice flipped', ['WRONG START VALUE  %s[0]: source 1, flip-flop 0' % store], flip(store, 0, 'RESET'))
    case('REGSET of a ripple slice dropped (= SET)', ['WRONG START VALUE  %s[3]: source 0, flip-flop 1' % store], drop(store, 3))
    case('REGSET of a DFF cell of the source flipped', ['WRONG START VALUE  u_core.facade_released$229[0]'],
         flip('u_core.facade_released', 0, 'SET'))
    case('start value of a source register dropped', ['NO START VALUE  u_clocks.pll0_reset[0]'],
         src=text.replace("reg pll0_reset = 1'h1;", 'reg pll0_reset;'))
    case('register driven by a LUT', ['NOT COMPARABLE  u_clocks.pll0_reset[0]: driven by LUT4', 'NO FLIP-FLOP  u_clocks.pll0_reset'], lut)
    case('register constant at the other value', ['WRONG START VALUE  u_clocks.pll0_reset[0]: source 1, constant 0',
                                                  'NO FLIP-FLOP  u_clocks.pll0_reset'], const)
    def twin(start="1'h1", rhs='\\$31 ', clk='ref_clk', body=None):
        """the source with a second register next to pll0_reset (read by one assign, no flip-flop in the netlist)"""
        always = body or 'always @(posedge %s)\n    pll0_twin <= %s;' % (clk, rhs)
        return text.replace('  reg signed [8:0] ps_pos', "  reg pll0_twin = %s;\n  assign \\$99  = ~ pll0_twin;\n  %s\n  reg signed [8:0] ps_pos"
                            % (start, always), 1)
    case('merged pair: twin of pll0_reset passes', [], src=twin())
    case('twin with another start value fails', ['NO FLIP-FLOP  u_clocks.pll0_twin'], src=twin(start="1'h0"))
    case('twin with another input fails', ['NO FLIP-FLOP  u_clocks.pll0_twin'], src=twin(rhs='\\$32 '))
    case('twin on another clock fails', ['NO FLIP-FLOP  u_clocks.pll0_twin'], src=twin(clk='core_clk'))
    case('twin with an enable fails', ['NO FLIP-FLOP  u_clocks.pll0_twin'],
         src=twin(body='always @(posedge ref_clk) begin\n    if (pll0_locked)\n      pll0_twin <= \\$31 ;\n  end'))
    case('twin and partner both without flip-flop fail',
         ['NOT COMPARABLE  u_clocks.pll0_reset[0]: driven by LUT4', 'NO FLIP-FLOP  u_clocks.pll0_reset', 'NO FLIP-FLOP  u_clocks.pll0_twin'],
         lut, src=twin())
    got = []
    run_init(twin(), json.loads(good), out=got.append, const_bits={})
    expect('init: the merged pair is printed with its partner',
           any(l.startswith('merged  u_clocks.pll0_twin') and 'as u_clocks.pll0_reset,' in l for l in got))
    case('flip-flop of a register the parser misses', ['NO REGISTER  u_clocks.ps_pos[%d]' % i for i in range(9)],
         src=text.replace('reg signed [8:0] ps_pos', 'wire signed [8:0] ps_pos').replace('ps_pos <=', 'other <='))


def rd0_selftest(expect):
    """rd_group_0: its constant bits follow the build word (HDS_BUILD), a bit outside the word that is stuck fails"""
    rd0 = {'u_core.facade.rd_group_0': CONST_BITS['u_core.facade.rd_group_0']}

    def rd0_case(label, build, bits, ok):
        fails = const_bit_failures({'u_core.facade.rd_group_0': list(bits)}, rd0, build)
        bad = [f for f in fails if f.startswith('CONSTANT BITS  u_core.facade.rd_group_0')]
        expect('init: rd_group_0 ' + label, (not fails) if ok else bool(bad))
    rd0_case('build f4fb (ni16), bits 8 9 11: passes', 0xf4fb, (8, 9, 11), True)
    rd0_case('build 1234, its own bits 7 8 11 13 14 15: passes', 0x1234, (7, 8, 11, 13, 14, 15), True)
    rd0_case('build 1234 against the bits of f4fb: fails', 0x1234, (8, 9, 11), False)
    rd0_case('build f4fb, bit 2 (set by a status row) stuck as well: fails', 0xf4fb, (2, 8, 9, 11), False)
    rd0_case('build f4fb, bit 12 (1 in the word) reported constant: fails', 0xf4fb, (8, 9, 11, 12), False)
    rd0_case('build f4fb, bit 8 lost its constant: fails', 0xf4fb, (9, 11), False)
    rd0 = {'u_core.facade.rd_group_0': BOARD_CONST_BITS['hds2102_ls']['u_core.facade.rd_group_0']}
    rd0_case('board code 1, build ac04 (lvds_trial3), bit 8 not constant: passes', 0xac04, (5, 7, 9, 12, 14), True)
    rd0_case('board code 1, build ac04, bit 8 constant: fails', 0xac04, (5, 7, 8, 9, 12, 14), False)
    face = "reg [15:0] rd_group_0 = 16'h0000;\nassign \\$47 = x ? 16'hf4fb : 16'h0000;\n"
    expect('init: build word f4fb in the emit: taken', build_word(face, {'HDS_BUILD': 'f4fb'}) == (0xf4fb, []))
    expect('init: build word 1234 not in the emit: BUILD WORD fails', build_word(face, {'HDS_BUILD': '1234'})[1][0].startswith('BUILD WORD'))
    expect('init: HDS_BUILD not hex: BUILD WORD fails', build_word(face, {'HDS_BUILD': 'zz'})[1][0].startswith('BUILD WORD'))


def selftest():
    """ni11 fixture: the registers of the trigger serial module cut from the ni11 netlist (gf s7_pnr_ni11 s8 synth0.json:
    ser_stuff_pend has no net); fixed fixture: the same cut of a synth0.json of a tree with 66656978d (gf s7_pnr_takeok8 s1).
    Both against the same emitted fragment (emit of the tree with the fix, module chain down to serial$116 cut to the
    lines naming the five registers)."""
    emit = os.path.join(FIX, 'const_reg_emit.v')
    lines, bad = [], []

    def expect(label, cond):
        lines.append('  %-58s %s' % (label, 'ok' if cond else 'FAIL'))
        if not cond:
            bad.append(label)
    old, new = [], []
    rc_old = run(emit, os.path.join(FIX, 'const_reg_synth_ni11.json'), allow={}, out=old.append)
    rc_new = run(emit, os.path.join(FIX, 'const_reg_synth_fixed.json'), allow={}, out=new.append)
    expect('ni11 cut: rc 1', rc_old == 1)
    expect('ni11 cut: reports ser_stuff_pend', any(l.startswith('NO FF') and l.endswith('.ser_stuff_pend') for l in old))
    expect('ni11 cut: reports only ser_stuff_pend', sum(l.startswith('NO FF') for l in old) == 1)
    expect('fixed cut: rc 0, no NO FF line', rc_new == 0 and not any(l.startswith('NO FF') for l in new))
    allow = {'*.ser_stuff_pend': 'selftest reason'}
    al = []
    expect('allow-listed: rc 0 and the reason printed',
           run(emit, os.path.join(FIX, 'const_reg_synth_ni11.json'), allow=allow, out=al.append) == 0
           and any('selftest reason' in l for l in al))
    st = []
    expect('stale allow entry: rc 1',
           run(emit, os.path.join(FIX, 'const_reg_synth_fixed.json'), allow={'no.such.reg': 'x'}, out=st.append) == 1
           and any(l.startswith('STALE') for l in st))
    mem = emitted_regs('module top (clk);\n  reg [7:0] m [0:3];\n  reg x = 1\'h0;\n  reg y;\n  always @(posedge clk)\n'
                       '    m[1] <= 8\'h1;\n  always @(posedge clk)\n    x <= y;\n  always @*\n    y = 1\'h1;\nendmodule\n')
    expect('parser: memory array and comb reg are no clocked register', mem == {'': ['x']})
    dead = ('module top (clk);\n  reg x = 1\'h0;\n  reg dead = 1\'h0;\n  reg y;\n  always @(posedge clk)\n    x <= y;\n'
            '  always @(posedge clk)\n    dead <= y;\n  assign y = x;\nendmodule\n')
    names = []
    report_left_out(*reg_ff_bits(dead, {}, {})[1:], out=names.append)
    expect('the registers left out of the run are printed with their names', '  top.dead' in names or '  dead' in names)
    init_selftest(expect)
    rd0_selftest(expect)
    print('\n'.join(lines))
    print('--- ni11 cut output:\n' + '\n'.join(old))
    print('SELFTEST PASS' if not bad else 'SELFTEST FAIL: ' + ', '.join(bad))
    return 0 if not bad else 1


def main(argv):
    if argv == ['--selftest']:
        return selftest()
    if len(argv) == 3 and argv[0] == '--init':
        with open(argv[1]) as fv, open(argv[2]) as fj:
            return run_init(fv.read(), json.load(fj))
    bits = '--bits' in argv
    args = [a for a in argv if a != '--bits']
    if len(args) != 2 or any(a.startswith('-') for a in args):
        print(__doc__.split('Usage:')[1].split('Last line')[0].rstrip())
        return 2
    return run(args[0], args[1], bits=bits)


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
