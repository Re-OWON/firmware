#!/usr/bin/env python3
"""Clock crossings of the emitted chip: every flip-flop fed from a flip-flop of another clock domain
must be a flip-flop of a synchroniser cell of the design package (common.cdc) or a row of
cdc_cross.tsv (every board), cdc_cross_link.tsv (the boards with a serial link to the ADC) or
cdc_cross_<board>.tsv with its reason. HDS_BOARD = the board of the chip (fpga/boards/__init__.py):
its top module and its clock domains.
    python3 -I cdc_cross_check.py CHIP.v [TABLE ...]    exit 0 = PASS, 1 = FAIL
    AMARANTH_PY=<python with amaranth> python3 -I cdc_cross_check.py --selftest    damaged trees
How the Verilog text is read and what is not judged: chip/README.md."""
import collections
import os
import re
import shlex
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path[:0] = [HERE, os.path.join(HERE, "..", "..", "..")]
from boards import BOARD, NAME  # noqa: E402
from cdc_cross_cases import DAMAGES, TEXTS, TEXT_TOP, TOP  # noqa: E402

TOKEN = re.compile(r"\\\S+|[A-Za-z_][\w$]*|\d+'s?[hHbBdDoO][0-9a-fA-FxXzZ_?]+|\d+|<=|>=|==|!=|&&|\|\||<<|>>|[^\s]")
KEYWORDS = {"if", "else", "begin", "end", "case", "casez", "casex", "endcase", "default", "posedge", "negedge", "or", "always",
            "assign", "wire", "reg", "input", "output", "inout", "signed", "initial", "full_case", "parallel_case"}
# primitive: pin -> ("in"|"out"); a pin that is not listed (clock enable, reset, ...) is an input,
# so a net of another domain on it is a crossing
PRIMS = {
    "DFF": {"D": "in", "Q": "out"},
    "EG_LOGIC_ODDR": {"d0": "in", "d1": "in", "q": "out", "rst": "in"},
    "EG_LOGIC_IDDR": {"d": "in", "q0": "out", "q1": "out", "rst": "in"},
    # 1:4 input register: d is taken on sclk, everything else belongs to pclk
    "EG_LOGIC_IDDRx2": {"d": "in", "q0": "out", "q1": "out", "q2": "out", "q3": "out", "rst": "in"},
    "EG_PHY_MULT18": {"a": "in", "b": "in", "p": "out"},
    # BRAM32K: every pin other than clka/clkb is an output when it starts with do, else an input
    "EG_PHY_BRAM32K": None,
}
# clock pins of a primitive that has more than one: data pin -> clock pin, "" = every other pin
CLOCK_PINS = {"EG_LOGIC_IDDRx2": {"d": "sclk", "": "pclk"}}
# no clock: the output pin depends on every other pin (unit image: timing test bank)
COMB_PRIMS = {"LUT4": "F"}
# output pins that change at any time: a source of the domain ASYNC, which no flip-flop is in
ASYNC = "async"
ASYNC_PINS = {"EG_PHY_PLL": ("extlock", "psdone")}
# clock tree / async control: no data flow judged but the outputs of ASYNC_PINS
NO_DATA = {"EG_PHY_GCLK", "EG_PHY_PLL", "EG_LOGIC_MBOOT"}
TABLES = [os.path.join(HERE, name) for name in
          ("cdc_cross.tsv", *(["cdc_cross_link.tsv"] if BOARD.has_link else []), "cdc_cross_%s.tsv" % NAME)]
# clock net -> its domain, as the tables name it
DOMAIN_OF_NET = {net: domain for domain, net in {**BOARD.clock_params.DOMAIN_CLOCK, **BOARD.clock_params.LINK_CLOCK}.items()}


def strip(text):
    text = re.sub(r"/\*.*?\*/", " ", text, flags=re.S)
    text = re.sub(r"\(\*.*?\*\)", " ", text, flags=re.S)
    return re.sub(r"//[^\n]*", " ", text)


def ident(tok):
    return tok[1:] if tok.startswith("\\") else tok


def is_id(tok):
    return (tok[0] == "\\" or tok[0].isalpha() or tok[0] == "_") and tok not in KEYWORDS


def skip_stmt(t, i):
    """index after the statement that starts at t[i]"""
    if t[i] == "begin":
        d = 0
        while True:
            d += (t[i] == "begin") - (t[i] == "end")
            i += 1
            if d == 0:
                return i
    if t[i] == "if":
        i = skip_paren(t, i + 1)
        i = skip_stmt(t, i)
        return skip_stmt(t, i + 1) if i < len(t) and t[i] == "else" else i
    if t[i] in ("case", "casez", "casex"):
        d = 0
        while True:
            d += (t[i] in ("case", "casez", "casex")) - (t[i] == "endcase")
            i += 1
            if d == 0:
                return i
    while t[i] != ";":
        i += 1
    return i + 1


def skip_paren(t, i):
    d = 0
    while True:
        d += (t[i] == "(") - (t[i] == ")")
        i += 1
        if d == 0:
            return i


class Unparsed(Exception):
    """a statement whose assignment target has a form this parser does not know"""


def open_of(t, k):
    """index of the bracket that the closing bracket t[k] closes"""
    d = 0
    while True:
        d += (t[k] in (")", "]", "}")) - (t[k] in ("(", "[", "{"))
        if d == 0:
            return k
        k -= 1


def target_names(t, s, k):
    """names written by the assignment whose operator is t[k] in the statement that starts at t[s]:
    `name`, `name[..]` (any number of selects) or a concatenation `{ a, b[..], {..} }` (names
    outside any select); anything else raises Unparsed"""
    p = k - 1
    while p >= s and t[p] == "]":
        p = open_of(t, p) - 1
    if p >= s and is_id(t[p]):
        return [ident(t[p])]
    if p >= s and t[p] == "}":
        names, depth = [], 0
        for x in t[open_of(t, p) + 1:p]:
            depth += (x in ("(", "[")) - (x in (")", "]"))
            if depth == 0 and is_id(x):
                names.append(ident(x))
        if names:
            return names
    raise Unparsed("no known assignment target before `%s`: %s" % (t[k], " ".join(t[max(s, k - 10):k + 6])))


def block_info(t, s, e):
    """(targets, reads) of the statement tokens t[s:e]: the targets of an assignment (`=` or `<=`
    outside any bracket and not already right of an assignment of the statement: there `<=` is the
    unsigned compare); reads = every other name"""
    targets, reads, depth, rhs = set(), [], 0, False
    for k in range(s, e):
        x = t[k]
        if x in ("(", "[", "{"):
            depth += 1
        elif x in (")", "]", "}"):
            depth -= 1
        elif depth == 0 and x == ";":
            rhs = False
        elif depth == 0 and not rhs and x in ("<=", "="):
            targets.update(target_names(t, s, k))
            rhs = True
        if is_id(x):
            reads.append(ident(x))
    return targets, [r for r in reads if r not in targets and "verilog_backend" not in r]


def select_ref(t, k):
    """(name, lo, hi, next index) of the operand `name`, `name[n]` or `name[n:m]` (numbers) that
    starts at t[k], else None; lo = hi = None: the whole net"""
    if k >= len(t) or not is_id(t[k]):
        return None
    name = ident(t[k])
    if k + 1 < len(t) and t[k + 1] == "[":
        if k + 3 < len(t) and t[k + 2].isdigit() and t[k + 3] == "]":
            return name, int(t[k + 2]), int(t[k + 2]), k + 4
        if k + 5 < len(t) and t[k + 2].isdigit() and t[k + 3] == ":" and t[k + 4].isdigit() and t[k + 5] == "]":
            return name, int(t[k + 4]), int(t[k + 2]), k + 6
        return name, -1, -1, k + 1
    return name, None, None, k + 1


def read_masks(t, s, e, targets):
    """{name: bit mask} of the names read in t[s:e] (the targets excluded, as in block_info): a
    literal select reads those bits, any other read of the name (also a select by a signal) reads
    the whole net: -1"""
    masks = {}
    for k in range(s, e):
        ref = select_ref(t, k) if is_id(t[k]) else None
        if not ref or ref[0] in targets or "verilog_backend" in ref[0]:
            continue
        lo, hi = ref[1], ref[2]
        again = ref[3] < len(t) and t[ref[3]] == "["
        bits = -1 if lo is None or lo < 0 or again else ((1 << (hi - lo + 1)) - 1) << lo
        masks[ref[0]] = -1 if bits == -1 else masks.get(ref[0], 0) | bits
    return masks


def copy_assign(t, i, j):
    """(target, tlo, thi, source, slo, shi) of `assign target[sel] = source[sel];` (t[i] = assign,
    t[j] = the `;`), else None"""
    tg = select_ref(t, i + 1)
    if not tg or tg[3] >= len(t) or t[tg[3]] != "=":
        return None
    src = select_ref(t, tg[3] + 1)
    if not src or src[3] != j or tg[1] == -1 or src[1] == -1:
        return None
    return tg[0], tg[1], tg[2], src[0], src[1], src[2]


def read_port(t, s, e):
    """{register: memory} of the statement t[s:e] when it is `_<N>_ <= memory[..];`, plain or under
    one `if` without else (begin / end around it or not), else {}"""
    body = [x for x in t[s:e] if x not in ("begin", "end")]
    if body[0] == "if":
        body = body[skip_paren(body, 1):]
    if len(body) < 7 or not re.fullmatch(r"_\d+_", body[0]) or body[1] != "<=" or not is_id(body[2]) or body[3] != "[":
        return {}
    return {body[0]: ident(body[2])} if body[-1] == ";" and body[-2] == "]" and open_of(body, len(body) - 2) == 3 else {}


def parse_decls(t, i, mod):
    kind = t[i]
    i += 1
    if t[i] == "signed":
        i += 1
    width = 1
    if t[i] == "[":
        hi, lo = t[i + 1], t[i + 3]
        width = int(hi) - int(lo) + 1 if hi.isdigit() and lo.isdigit() and t[i + 2] == ":" else None
        while t[i] != "]":
            i += 1
        i += 1
    names, arrays = [], set()
    while t[i] != ";":
        if is_id(t[i]) and t[i - 1] in (kind, "]", ","):
            names.append(ident(t[i]))
            if t[i + 1] == "[":
                arrays.add(ident(t[i]))
        if t[i] == "=":
            while t[i] not in (",", ";"):
                i += 1
            continue
        i += 1
    for n in names:
        d = mod["decl"].setdefault(n, {"dir": None, "reg": False, "width": width, "array": n in arrays})
        if kind in ("input", "output", "inout"):
            d["dir"] = kind
        if kind == "reg":
            d["reg"] = True
    return i + 1


def parse_instance(t, i, mod):
    cell = ident(t[i])
    i += 1
    if t[i] == "#":
        i = skip_paren(t, i + 1)
    name = ident(t[i])
    i += 1
    end = skip_paren(t, i)
    conns, refs, k = {}, {}, i + 1
    while k < end - 1:
        if t[k] == "." and is_id(t[k + 1]):
            port = ident(t[k + 1])
            ex = skip_paren(t, k + 2)
            ids = [ident(x) for x in t[k + 3:ex - 1] if is_id(x)]
            plain = len(t[k + 3:ex - 1]) == 1 and len(ids) == 1
            conns[port] = (ids, plain)
            ref = select_ref(t, k + 3)
            if ref and ref[3] == ex - 1:
                refs[port] = ref[:3]
            k = ex
        else:
            k += 1
    mod["insts"].append((cell, name, conns, refs))
    return end + 1


def parse_module(t, i):
    mod = {"name": ident(t[i + 1]), "decl": {}, "assigns": [], "seq": [], "comb": [], "insts": [], "ports": {}}
    i = skip_paren(t, i + 2) + 1
    while t[i] != "endmodule":
        x = t[i]
        if x in ("input", "output", "inout", "wire", "reg"):
            i = parse_decls(t, i, mod)
        elif x == "assign":
            j = i
            while t[j] != ";":
                j += 1
            targets, reads = block_info(t, i + 1, j)
            plain = j - i == 4 and is_id(t[j - 1])
            mod["assigns"].append((targets, reads, plain, copy_assign(t, i, j), read_masks(t, i + 1, j, targets)))
            i = j + 1
        elif x == "always":
            j = i + 1
            clk = None
            if t[j + 2] in ("posedge", "negedge"):       # either edge: a register of that clock
                clk = ident(t[j + 3])
            k = skip_paren(t, j + 1) if t[j + 1] == "(" else j + 2
            e = skip_stmt(t, k)
            targets, reads = block_info(t, k, e)
            mod["seq" if clk else "comb"].append((clk, targets, reads, read_masks(t, k, e, targets)))
            mod["ports"].update(read_port(t, k, e) if clk else {})
            i = e
        elif x == "initial":
            i = skip_stmt(t, i + 1)
        elif is_id(x):
            i = parse_instance(t, i, mod)
        else:
            i += 1
    return mod


def parse(path):
    t = TOKEN.findall(strip(open(path).read()))
    mods, i = {}, 0
    while i < len(t):
        if t[i] == "module":
            m = parse_module(t, i)
            mods[m["name"]] = m
            while t[i] != "endmodule":
                i += 1
        i += 1
    return mods


class Flat:
    """flattened design: nodes are 'path/name'; drv[n] = what drives n (see add_copy / add_expr),
    alias[n] = driver of a plain copy, clock[n] = clock root. Bits are masks (python ints, -1 =
    every bit of the net)"""

    def __init__(self, mods, top):
        self.mods = mods
        self.drv = collections.defaultdict(list)
        self.alias, self.clock, self.sinks, self.pad = {}, {}, [], set()
        self.width = {}      # net -> bit width (None = not a plain number range)
        self.array = set()   # memories: a select is a word, not a bit
        self.state = {}      # state net -> clock net or ASYNC
        self.port = {}       # output register of a memory read port -> the memory
        self.walk(top, "")

    def add_copy(self, tg, tlo, thi, src, slo, shi):
        """tg[tlo..thi] = src[slo..shi] bit for bit (None = the whole net: the select of the other
        side decides the width)"""
        width = (thi - tlo + 1) if tlo is not None else (shi - slo + 1) if slo is not None else None
        tmask = -1 if width is None else ((1 << width) - 1) << (tlo or 0)
        self.drv[tg].append((tmask, tlo or 0, (src, slo or 0), None))

    def add_expr(self, tg, reads):
        """every bit of tg depends on reads = [(net, mask)]"""
        self.drv[tg].append((-1, 0, None, reads))

    def walk(self, modname, path):
        m = self.mods[modname]
        q = lambda n: path + "/" + n
        cell = bool(m["seq"]) and all(re.fullmatch(r"stage\d+", n) for _, tg, _, _ in m["seq"] for n in tg)
        arr = lambda n: m["decl"].get(n, {}).get("array")
        for n, d in m["decl"].items():
            self.width[q(n)] = d["width"]
            if d["dir"] == "inout":
                self.pad.add(q(n))
            if d["array"]:
                self.array.add(q(n))
        self.port.update((q(n), q(mem)) for n, mem in m["ports"].items() if arr(mem))
        for targets, reads, plain, copy, masks in m["assigns"]:
            if copy and not arr(copy[0]) and not arr(copy[3]):
                self.add_copy(q(copy[0]), copy[1], copy[2], q(copy[3]), copy[4], copy[5])
            else:
                for tg in targets:
                    self.add_expr(q(tg), [(q(r), masks.get(r, -1)) for r in reads])
            for tg in targets:
                if plain and len(reads) == 1:
                    self.alias[q(tg)] = q(reads[0])
        for _, targets, reads, masks in m["comb"]:
            for tg in targets:
                self.add_expr(q(tg), [(q(r), masks.get(r, -1)) for r in reads])
        for clk, targets, reads, masks in m["seq"]:
            for tg in targets:
                self.state[q(tg)] = q(clk)
                self.sinks.append((q(tg), q(clk), [q(r) for r in reads], cell, {q(r): masks.get(r, -1) for r in reads}))
        for cellname, inst, conns, refs in m["insts"]:
            if cellname in self.mods:
                self.child(cellname, path + "/" + inst, conns, q, refs)
            elif cellname in PRIMS:
                self.prim(cellname, path + "/" + inst, conns, q, refs)
            elif cellname in COMB_PRIMS:
                outp = COMB_PRIMS[cellname]
                for x in conns[outp][0]:
                    self.add_expr(q(x), [(q(y), -1) for p, (ids, _) in conns.items() if p != outp for y in ids])
            elif cellname not in NO_DATA:
                raise SystemExit("cdc_cross_check: unknown primitive %s (%s): add it to PRIMS or NO_DATA" % (cellname, inst))
            for pin in ASYNC_PINS.get(cellname, ()):
                self.state.update((q(x), ASYNC) for x in conns.get(pin, ((), False))[0])

    def child(self, cellname, cpath, conns, q, refs):
        cm = self.mods[cellname]
        self.walk(cellname, cpath)
        for port, (ids, plain) in conns.items():
            d = cm["decl"][port]["dir"]
            cn = cpath + "/" + port
            ref = refs.get(port)
            if d == "input":
                if ref:
                    self.add_copy(cn, None, None, q(ref[0]), ref[1], ref[2])
                else:
                    self.add_expr(cn, [(q(x), -1) for x in ids])
                if plain:
                    self.alias[cn] = q(ids[0])
            elif d == "output":
                for x in ids:
                    if ref:
                        self.add_copy(q(ref[0]), ref[1], ref[2], cn, None, None)
                    else:
                        self.add_expr(q(x), [(cn, -1)])
                if plain:
                    self.alias[q(ids[0])] = cn

    def prim(self, cellname, ipath, conns, q, refs):
        spec, pin_clock = PRIMS[cellname], CLOCK_PINS.get(cellname, {})
        is_clock = lambda p: p.lower().startswith("clk") or p in pin_clock.values()
        clks = {p: q(ids[0]) for p, (ids, _) in conns.items() if is_clock(p) and ids}
        ins = collections.defaultdict(dict)      # clock -> {net: mask of the bits on the pins}
        for port, (ids, _) in conns.items():
            if is_clock(port):
                continue
            if spec is None:
                direction, key = ("out" if port.startswith("do") else "in"), "clk" + port[-1]
            else:
                direction, key = spec.get(port, "in"), pin_clock.get(port, pin_clock.get("", "clk"))
            clk = clks.get(key) or clks.get("clk") or clks.get("CLK")
            if direction == "out":
                for x in ids:
                    self.state[q(x)] = clk
            elif direction == "in":
                _, lo, hi = refs.get(port, (None, None, None))
                mask = -1 if lo is None else ((1 << (hi - lo + 1)) - 1) << lo
                for x in ids:
                    ins[clk][q(x)] = ins[clk].get(q(x), 0) | mask
        for clk, reads in ins.items():
            self.sinks.append((ipath, clk, list(reads), False, reads))

    def reach(self, n0, mask0):
        """{state: bits} that feed the bits mask0 of net n0 through combinational logic, iterative;
        a copy `a[3:2] = b` or a port connection `.p(b[7:6])` passes the bits on, any other driver
        reads every bit of its inputs"""
        out, seen, todo = {}, {}, [(n0, mask0)]
        while todo:
            n, mask = todo.pop()
            mask = -1 if n in self.array else mask
            if n in self.pad:
                continue
            if n in self.state:
                out[n] = out.get(n, 0) | mask
                continue
            new = mask & ~seen.get(n, 0)
            if not new:
                continue
            seen[n] = seen.get(n, 0) | mask
            for tmask, tlo, copy, reads in self.drv.get(n, ()):
                if not tmask & new:
                    continue
                if copy:
                    todo.append((copy[0], ((new & tmask) >> tlo) << copy[1]))
                else:
                    todo.extend(reads)
        return out


def chain(flat, n):
    """the nets from n along plain copies (assign / port connection of one name) to the net that is
    not a copy"""
    nets = [n]
    while nets[-1] in flat.alias and flat.alias[nets[-1]] not in nets:
        nets.append(flat.alias[nets[-1]])
    return nets


def root(flat, n):
    return chain(flat, n)[-1]


def one_bit_register(flat, reads, foreign):
    """True when a flip-flop that reads `reads` takes one bit, copied as it is from one register
    (`foreign`) of another domain"""
    if len(reads) != 1 or len(foreign) != 1:
        return False
    nets = chain(flat, reads[0])
    return nets[-1] == foreign[0] and all(flat.width.get(n) == 1 for n in nets)


def judge(flat):
    """list of (sink, sink domain, [source states with another domain], kind, {state: bits read}):
    kind = "cell" for the first flip-flop of a synchroniser cell that takes one bit straight from a
    register, "wide" for a flip-flop of a synchroniser cell with any other input, "" for the rest"""
    def domain_of(s):
        return root(flat, flat.state[s]) if flat.state.get(s) else None

    result = []
    for sink, clk, reads, cell, rmask in flat.sinks:
        dom = root(flat, clk)
        src = {}
        for r in reads:
            mask = -1 if r in flat.array else rmask.get(r, -1)
            for st, bits in ({r: mask} if r in flat.state else flat.reach(r, mask)).items():
                src[st] = src.get(st, 0) | bits
        foreign = sorted(s for s in src if domain_of(s) not in (None, dom) and s != sink)
        if foreign:
            kind = ("cell" if one_bit_register(flat, reads, foreign) else "wide") if cell else ""
            result.append((sink, dom, foreign, kind, {s: src[s] for s in foreign}))
    return result


def source_text(flat, net, bits):
    """`net` (every bit, or a width the check does not know) or `net[b]`, `net[hi:lo]`, comma
    separated runs of the bits read"""
    width = flat.width.get(net)
    if bits == -1 or net in flat.array or not width:
        return net
    bits &= (1 << width) - 1
    if not bits or bits == (1 << width) - 1:
        return net
    runs, b = [], 0
    while b < width:
        if bits >> b & 1:
            e = b
            while e + 1 < width and bits >> (e + 1) & 1:
                e += 1
            runs.append("%s[%d]" % (net, b) if e == b else "%s[%d:%d]" % (net, e, b))
            b = e
        b += 1
    return ",".join(runs)


def short(dom):
    """the domain of the clock net `dom`; a domain that only one part of the chip has keeps the net
    name <domain>_clk; else the net itself (a pin of the bus)"""
    net = dom.rsplit("/", 1)[-1]
    return DOMAIN_OF_NET.get(net) or net.removesuffix("_clk")


PORT = "read port of "   # + memory = the name of the crossing at its read port


def load_tables(paths):
    return [row for path in paths for row in load_table(path)]


def load_table(path):
    """the rows [sink, sink domain, source domains, source registers, reason]; a `read port` row
    gives one row per memory, several sinks with commas between them one row each"""
    rows = []
    for ln in open(path):
        if ln.strip() and not ln.startswith("#"):
            f = ln.rstrip("\n").split("\t")
            if len(f) != 5 or not f[4].strip():
                raise SystemExit("cdc_cross_check: %s: a row is sink<TAB>sink domain<TAB>source domains<TAB>source registers<TAB>reason: %r"
                                 % (path, ln))
            if f[0] == "read port":
                rows.extend([PORT + mem, f[1], f[2], mem, f[4]] for mem in f[3].split(","))
            else:
                rows.extend([sink] + f[1:] for sink in f[0].split(","))
    return rows


def check(chip, tables, out=print, top=BOARD.top):
    try:
        flat = Flat(parse(chip), top)
    except Unparsed as ex:
        out("FAIL cannot parse %s: %s" % (chip, ex))
        out("CDC_CROSS FAIL cannot parse")
        return False
    found = judge(flat)
    rows, used, bad, cells = load_tables(tables), set(), [], 0
    for name, n in collections.Counter(r[0].lstrip("/") for r in rows).items():
        if n > 1:
            bad.append("%d rows for the same sink: %s" % (n, name))
    for sink, dom, foreign, kind, bits in found:
        if foreign == [flat.port.get(sink)]:
            sink = PORT + foreign[0]
            if sink in used:
                bad.append("more than one crossing at a %s" % sink)
        srcdoms = ",".join(sorted({short(root(flat, flat.state[s])) for s in foreign}))
        srcregs = ",".join(source_text(flat, s, bits[s]) for s in foreign)
        hit = [r for r in rows if r[0] == sink.lstrip("/") or r[0] == sink]
        if kind == "cell":
            cells += 1
        elif hit:
            used.add(hit[0][0])
            if hit[0][1] != short(dom) or hit[0][2] != srcdoms:
                bad.append("domains changed: %s %s <- %s, row says %s <- %s" % (sink, short(dom), srcdoms, hit[0][1], hit[0][2]))
            if hit[0][3] != srcregs:
                have, want = set(srcregs.split(",")), set(hit[0][3].split(","))
                bad.append("sources changed: %s reads %s, row says %s; not in the row: %s; in the row only: %s"
                           % (sink, srcregs, hit[0][3], ",".join(sorted(have - want)) or "-", ",".join(sorted(want - have)) or "-"))
        else:
            bad.append("%s: %s (%s) <- %s e.g. %s" % ("synchroniser cell without one bit straight from a register of the other domain, needs a row"
                                                     if kind else "crossing without a cdc.py cell and without a row", sink, short(dom), srcdoms, foreign[0]))
    for r in rows:
        if r[0] not in used:
            bad.append("stale row (no such crossing any more): %s" % r[0])
    for b in bad:
        out("FAIL " + b)
    out("CDC_CROSS %s judged=%d cells=%d listed=%d table_rows=%d" % ("FAIL" if bad else "PASS", len(found), cells, len(used), len(rows)))
    return not bad


def emit(tree, out):
    py = os.environ.get("AMARANTH_PY", "python3")
    r = subprocess.run([py, "-m", "scope.emit", "chip", out], cwd=os.path.join(tree, "fpga"), capture_output=True, text=True)
    if r.returncode:
        raise SystemExit("selftest: emit failed: " + r.stderr[-400:])
    return os.path.join(out, "chip.v")


def selftest():
    root_dir = os.path.abspath(os.path.join(HERE, "..", "..", "..", ".."))
    fails, n = 0, 0
    with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as d:
        good = emit(root_dir, os.path.join(d, "good"))
        lines = []
        n += 1
        if not check(good, TABLES, lines.append):
            fails += 1
            print("selftest: the undamaged chip FAILs:", *lines, sep="\n  ")
        stale = os.path.join(d, "stale.tsv")
        with open(stale, "w") as f:
            f.write("/u_core/no_such_net\tcore\tlcd\t/u_core/x\ta row that no longer has a crossing\n")
        lines = []
        n += 1
        if check(good, TABLES + [stale], lines.append) or not any("stale row" in x and "no_such_net" in x for x in lines):
            fails += 1
            print("selftest: the stale row is not refused:", *lines, sep="\n  ")
        for name, body, extra, want, *row in TEXTS:
            path = os.path.join(d, "text.v")
            with open(path, "w") as f:
                f.write(TOP % (body, extra))
            rows = os.path.join(d, "rows.tsv")
            open(rows, "w").write(row[0] if row else "# no rows\n")
            lines = []
            n += 1
            if check(path, [rows], lines.append, TEXT_TOP) != (want is None) or (want and not any(want in x for x in lines)):
                fails += 1
                print("selftest: '%s': %s:" % (name, "not refused with '%s'" % want if want else "refused"), *lines[-4:], sep="\n  ")
        for k, (name, fn, old, new, want) in enumerate(DAMAGES[NAME]):
            tree = os.path.join(d, "tree%d" % k)
            os.makedirs(tree)
            subprocess.run("cp --parents fpga/*/*.py fpga/boards/*/*.py fpga/boards/*/pins.csv toolchain/amaranth_pin.txt " + shlex.quote(tree), shell=True, cwd=root_dir, check=True)
            p = subprocess.run([sys.executable, "-I", os.path.join(root_dir, "fpga/common/verify/module_path.py"), os.path.join(tree, "fpga"), HERE, fn],
                               capture_output=True, text=True, check=True).stdout.strip()
            src = open(p).read()
            if src.count(old) != 1:
                raise SystemExit("selftest: anchor of '%s' not found once in %s" % (name, fn))
            open(p, "w").write(src.replace(old, new))
            lines = []
            n += 1
            if check(emit(tree, os.path.join(d, "dmg%d" % k)), TABLES, lines.append) or not any(want in x for x in lines):
                fails += 1
                print("selftest: '%s' not refused with '%s':" % (name, want), *lines[-4:], sep="\n  ")
    print("CDC_CROSS selftest %d/%d %s" % (n - fails, n, NAME))
    return not fails


def main(argv):
    if argv[1:] == ["--selftest"]:
        return 0 if selftest() else 1
    if len(argv) < 2 or argv[1].startswith("-"):
        print(__doc__.split("\n\n")[0])
        return 2
    return 0 if check(argv[1], argv[2:] or TABLES) else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv))
