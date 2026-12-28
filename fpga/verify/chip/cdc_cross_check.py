#!/usr/bin/env python3
"""Clock crossings of the emitted chip: every flip-flop whose data input depends on a flip-flop of another clock domain
must be a flip-flop of a synchroniser cell (fpga/hds307s/cdc.py) or be listed in cdc_cross.tsv with its reason.

    python3 -I cdc_cross_check.py CHIP.v [cdc_cross.tsv]       the check (exit 0 = PASS, 1 = FAIL)
    AMARANTH_PY=<python with amaranth> python3 -I cdc_cross_check.py --selftest     the check on damaged trees

Model of the text (the Verilog of `python -m hds307s.emit chip`, hierarchical, one module per block):
 - a state element is a reg written in `always @(posedge clk)`, a memory written there, a DFF instance and the outputs of the
   clocked primitives (EG_LOGIC_IDDR/ODDR, EG_PHY_MULT18, EG_PHY_BRAM32K; BRAM pins ending in a/b follow clka/clkb);
 - its domain is the root of the clock net: followed backwards through plain assigns and plain port connections up to the net
   that a primitive (EG_PHY_GCLK) drives or that has no driver; pins of the board and the PLL have no domain;
 - the data input of a state element is every net read in its always block (conditions, address and enable too) or on a pin
   of the primitive, followed through assigns, always @* blocks and ports back to state elements (signal granularity: a
   vector counts as one signal); inout nets are pads and carry no domain;
 - an assignment target is `name`, `name[..]` or a concatenation `{ a, b }` left of `=` / `<=` outside any bracket; a `<=` right
   of an assignment is the unsigned compare (both operands are read); a target of any other form fails the check with the tokens;
 - a crossing = a state element with an input from a state element of another domain. Allowed without a row: the first flip-flop
   of a synchroniser cell (all regs of its module are named stage<N>: the library FFSynchronizer that cdc.py builds) that takes
   exactly one bit, copied through plain assigns / port connections of one bit nets from one register of the other domain. Every
   other crossing, a cell with a bus or logic on its input included, needs a row of the table: sink net (path/name), sink domain,
   source domains, source registers, reason. The source registers are compared exactly with the registers the sink reads from the
   other domains; a register read in part is written with its bits (`reg[3]`, `reg[9:8]`, runs comma separated). The bits follow
   a copy `a[3:2] = b`, `assign a = b[7:6]` and a port connection `.p(b[7:6])`; any other logic reads every bit of its inputs.
   A row that matches no crossing fails (stale), a row whose domains or registers differ fails with the registers named;
 - the output register of a synchronous memory read port is the register `_<N>_` that is assigned one word of the memory and
   nothing else. N is the emit order, so when the memory is its only source of another domain the crossing is named
   `read port of <memory>`; a table row with the sink `read port` stands for that crossing of every memory in its source field;
 - a pin of a primitive that PRIMS does not list is an input (clock enable, reset, ...): a net of another domain on it is a crossing.
Not judged: the unit image (its timing test bank crosses the domains on purpose), the clock pins
themselves, the async inputs of the PLL / MBOOT, pins of the board (no domain)."""
import collections
import os
import re
import subprocess
import sys
import tempfile

TOKEN = re.compile(r"\\\S+|[A-Za-z_][\w$]*|\d+'s?[hHbBdDoO][0-9a-fA-FxXzZ_?]+|\d+|<=|>=|==|!=|&&|\|\||<<|>>|[^\s]")
KEYWORDS = {"if", "else", "begin", "end", "case", "casez", "casex", "endcase", "default", "posedge", "negedge", "or", "always",
            "assign", "wire", "reg", "input", "output", "inout", "signed", "initial", "full_case", "parallel_case"}
# primitive: pin -> ("in"|"out"); a pin that is not listed (clock enable, reset, ...) is an input,
# so a net of another domain on it is a crossing
PRIMS = {
    "DFF": {"D": "in", "Q": "out"},
    "EG_LOGIC_ODDR": {"d0": "in", "d1": "in", "q": "out", "rst": "in"},
    "EG_LOGIC_IDDR": {"d": "in", "q0": "out", "q1": "out", "rst": "in"},
    "EG_PHY_MULT18": {"a": "in", "b": "in", "p": "out"},
    # BRAM32K: every pin other than clka/clkb is an output when it starts with do, else an input
    "EG_PHY_BRAM32K": None,
}
# no clock: the output pin depends on every other pin (unit image: timing test bank)
COMB_PRIMS = {"LUT4": "F"}
# clock tree / async control: no data flow judged
NO_DATA = {"EG_PHY_GCLK", "EG_PHY_PLL", "EG_LOGIC_MBOOT"}
HERE = os.path.dirname(os.path.abspath(__file__))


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
    """names written by the assignment whose operator is t[k] in the statement that starts at t[s]: `name`, `name[..]` (any
    number of selects) or a concatenation `{ a, b[..], {..} }` (names outside any select); anything else raises Unparsed"""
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
    """(targets, reads) of the statement tokens t[s:e]: the targets of an assignment (`=` or `<=` outside any bracket and not
    already right of an assignment of the statement: there `<=` is the unsigned compare); reads = every other name"""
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
    """(name, lo, hi, next index) of the operand `name`, `name[n]` or `name[n:m]` (numbers) that starts at t[k], else None; lo = hi = None:
    the whole net"""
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
    """{name: bit mask} of the names read in t[s:e] (the targets excluded, as in block_info): a literal select reads those bits, any
    other read of the name (also a select by a signal) reads the whole net: -1"""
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
    """(target, tlo, thi, source, slo, shi) of `assign target[sel] = source[sel];` (t[i] = assign, t[j] = the `;`), else None"""
    tg = select_ref(t, i + 1)
    if not tg or tg[3] >= len(t) or t[tg[3]] != "=":
        return None
    src = select_ref(t, tg[3] + 1)
    if not src or src[3] != j or tg[1] == -1 or src[1] == -1:
        return None
    return tg[0], tg[1], tg[2], src[0], src[1], src[2]


def read_port(t, s, e):
    """{register: memory} of the statement t[s:e] when it is `_<N>_ <= memory[..];`, plain or under one `if` without else
    (begin / end around it or not), else {}"""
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
    """flattened design: nodes are 'path/name'; drv[n] = what drives n (see add_copy / add_expr), alias[n] = driver of a plain copy,
    clock[n] = clock root. Bits are masks (python ints, -1 = every bit of the net)"""

    def __init__(self, mods, top):
        self.mods = mods
        self.drv = collections.defaultdict(list)
        self.alias, self.clock, self.sinks, self.pad = {}, {}, [], set()
        self.width = {}      # net -> bit width (None = not a plain number range)
        self.array = set()   # memories: a select is a word, not a bit
        self.state = {}      # state net -> clock net
        self.port = {}       # output register of a memory read port -> the memory
        self.walk(top, "")

    def add_copy(self, tg, tlo, thi, src, slo, shi):
        """tg[tlo..thi] = src[slo..shi] bit for bit (None = the whole net: the select of the other side decides the width)"""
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
                self.prim(cellname, path + "/" + inst, conns, q)
            elif cellname in COMB_PRIMS:
                outp = COMB_PRIMS[cellname]
                for x in conns[outp][0]:
                    self.add_expr(q(x), [(q(y), -1) for p, (ids, _) in conns.items() if p != outp for y in ids])
            elif cellname not in NO_DATA:
                raise SystemExit("cdc_cross_check: unknown primitive %s (%s): add it to PRIMS or NO_DATA" % (cellname, inst))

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

    def prim(self, cellname, ipath, conns, q):
        spec = PRIMS[cellname]
        clks = {p: q(ids[0]) for p, (ids, _) in conns.items() if p.lower().startswith("clk") and ids}
        ins = collections.defaultdict(list)
        for port, (ids, _) in conns.items():
            if port.lower().startswith("clk"):
                continue
            if spec is None:
                direction, key = ("out" if port.startswith("do") else "in"), "clk" + port[-1]
            else:
                direction, key = spec.get(port, "in"), "clk"
            clk = clks.get(key) or clks.get("clk") or clks.get("CLK")
            if direction == "out":
                for x in ids:
                    self.state[q(x)] = clk
            elif direction == "in":
                ins[clk].extend(q(x) for x in ids)
        for clk, reads in ins.items():
            self.sinks.append((ipath, clk, reads, False, {}))

    def reach(self, n0, mask0):
        """{state: bits} that feed the bits mask0 of net n0 through combinational logic, iterative; a copy `a[3:2] = b` or a port
        connection `.p(b[7:6])` passes the bits on, any other driver reads every bit of its inputs"""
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
    """the nets from n along plain copies (assign / port connection of one name) to the net that is not a copy"""
    nets = [n]
    while nets[-1] in flat.alias and flat.alias[nets[-1]] not in nets:
        nets.append(flat.alias[nets[-1]])
    return nets


def root(flat, n):
    return chain(flat, n)[-1]


def one_bit_register(flat, reads, foreign):
    """True when a flip-flop that reads `reads` takes one bit, copied as it is from one register (`foreign`) of another domain"""
    if len(reads) != 1 or len(foreign) != 1:
        return False
    nets = chain(flat, reads[0])
    return nets[-1] == foreign[0] and all(flat.width.get(n) == 1 for n in nets)


def judge(flat):
    """list of (sink, sink domain, [source states with another domain], kind, {state: bits read}): kind = "cell" for the first
    flip-flop of a synchroniser cell that takes one bit straight from a register, "wide" for a flip-flop of a synchroniser cell
    with any other input, "" for the rest"""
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
    """`net` (every bit, or a width the check does not know) or `net[b]`, `net[hi:lo]`, comma separated runs of the bits read"""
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
    return dom.rsplit("/", 1)[-1]


PORT = "read port of "   # + memory = the name of the crossing at its read port


def load_table(path):
    """the rows [sink, sink domain, source domains, source registers, reason]; a `read port` row gives one row per memory"""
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
                rows.append(f)
    return rows


def check(chip, table, out=print):
    try:
        flat = Flat(parse(chip), "hds307s_fpga")
    except Unparsed as ex:
        out("FAIL cannot parse %s: %s" % (chip, ex))
        out("CDC_CROSS FAIL cannot parse")
        return False
    found = judge(flat)
    rows, used, bad, cells = load_table(table), set(), [], 0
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


DAMAGES = [   # (name, file, old, new, expected text of the failure)
    ("core signal read in an m.d.lcd statement of compose.py", "compose.py",
     "m.d.lcd += hpos.eq(Mux(line_end, 0, hpos + 1))",
     "m.d.lcd += hpos.eq(Mux(line_end, 0, hpos + 1) ^ self.settings.ref_show[0])", "without a cdc.py cell and without a row: /u_core/compose/hpos"),
    ("core signal left of an unsigned compare in an m.d.lcd statement of compose.py", "compose.py",
     "m.d.lcd += hpos.eq(Mux(line_end, 0, hpos + 1))",
     "m.d.lcd += hpos.eq(Mux(line_end, 0, hpos + 1) ^ (self.settings.shot_start <= 2))", "without a cdc.py cell and without a row: /u_core/compose/hpos"),
    ("XOR of the two sleep bits of the facade into the input of adc_sleep_sync", "pads.py",
     "cross_flag(m, self.sleep.sleep_adc, adc_asleep,", "cross_flag(m, self.sleep.sleep_adc ^ self.sleep.sleep_dac, adc_asleep,",
     "sources changed: /u_pads/adc_sleep_sync/stage0 reads /u_core/facade/r_sleep, row says /u_core/facade/r_sleep[0]"),
    ("a second register of the same domain in the lcd statement of a listed sink (capturing)", "compose.py",
     "m.d.lcd += [capturing.eq(1), count.eq(count + 1)]", "m.d.lcd += [capturing.eq(1 ^ self.settings.ref_show[0]), count.eq(count + 1)]",
     "sources changed: /u_core/compose/capturing reads "),
]

# Texts of small chips in the form of the emit (chip.v: clocked blocks `always @(posedge clk)`,
# `assign \$n  = a <= 2'h2;` as in the compose lcd statements, a synchroniser module as
# `ps_load_sync.ff_sync`, a primitive as `EG_LOGIC_ODDR ... dacq_d0`, a DFF as `DFF ...
# \compose_released$225`). clk_a and clk_b are pins without a driver = two clock domains; the table
# is empty, so every crossing that is not a synchroniser cell of one bit must be reported. TEXTS
# rows: (name, text between the declarations and endmodule, modules after the top, expected text of
# a failure or None = the chip passes, optional: the table, default no rows)
TOP = """module \\hds307s_fpga (clk_a, clk_b, x);
  input clk_a;
  wire clk_a;
  input clk_b;
  wire clk_b;
  input x;
  wire x;
  reg [3:0] ra = 4'h0;
  reg [3:0] rb = 4'h0;
  reg rf = 1'h0;
  reg rg = 1'h0;
  reg rc = 1'h0;
  reg rd = 1'h0;
  wire \\$n ;
  wire w1;
  wire w2;
  always @(posedge clk_a)
    ra <= { x, x, x, x };
  always @(posedge clk_a)
    rf <= x;
  always @(posedge clk_a)
    rg <= ~x;
%s
endmodule
%s"""
SYNC = """
(* generator = "Amaranth" *)
module \\hds307s_fpga.bus_sync (clk, i, stage1);
  input clk;
  wire clk;
  input %(w)s i;
  wire %(w)s i;
  output %(w)s stage1;
  reg %(w)s stage1 = %(z)s;
  reg %(w)s stage0 = %(z)s;
  always @(posedge clk)
    stage0 <= i;
  always @(posedge clk)
    stage1 <= stage0;
endmodule
"""
SYNC1, SYNC4 = SYNC % {"w": "", "z": "1'h0"}, SYNC % {"w": "[3:0]", "z": "4'h0"}
SYNCSEL = """
(* generator = "Amaranth" *)
module \\hds307s_fpga.sel_sync (clk, i, stage1);
  input clk;
  wire clk;
  input [1:0] i;
  wire [1:0] i;
  output stage1;
  reg stage1 = 1'h0;
  reg stage0 = 1'h0;
  always @(posedge clk)
    stage0 <= i[0];
  always @(posedge clk)
    stage1 <= stage0;
endmodule
"""
ROW = "/rc\tclk_b\tclk_a\t%s\ta row of the text cases\n"
ROWU = "/u/stage0\tclk_b\tclk_a\t%s\ta row of the text cases\n"
ROWP = "read port\tclk_b\tclk_a\t%s\ta row of the text cases\n"
MEM = """  reg [3:0] mem [1:0];
  reg [3:0] _0_;
  reg [3:0] _7_;
  always @(posedge clk_a)
    mem[x] <= ra;
  always @(posedge clk_b) begin
    %s
  end"""
SELINST = "  \\hds307s_fpga.sel_sync  u (\n    .clk(clk_b),\n    .i(%s),\n    .stage1(w1)\n  );"
TEXTS = [
    ("a register read in another clock (the sample every case below departs from)", "  always @(posedge clk_b)\n    rc <= rf;", "",
     "crossing without a cdc.py cell and without a row: /rc"),
    ("a register of the negative edge of another clock", "  always @(negedge clk_b)\n    rc <= rf;", "",
     "crossing without a cdc.py cell and without a row: /rc"),
    ("a register of the same clock passes", "  always @(posedge clk_b)\n    rc <= rd;\n  always @(posedge clk_b)\n    rd <= x;", "", None),
    ("unsigned compare, register on the left of <= in an assign", "  assign \\$n  = ra <= 4'h2;\n  always @(posedge clk_b)\n    rc <= \\$n ;", "",
     "crossing without a cdc.py cell and without a row: /rc"),
    ("unsigned compare, register on the right of <= in an assign", "  assign \\$n  = 4'h2 <= ra;\n  always @(posedge clk_b)\n    rc <= \\$n ;", "",
     "crossing without a cdc.py cell and without a row: /rc"),
    ("unsigned compare after the nonblocking assignment", "  always @(posedge clk_b)\n    rc <= ra <= 4'h2;", "",
     "crossing without a cdc.py cell and without a row: /rc"),
    ("concatenation on the left of an assign", "  assign { w1, w2 } = rf;\n  always @(posedge clk_b)\n    rc <= w1;", "",
     "crossing without a cdc.py cell and without a row: /rc"),
    ("concatenation on the left of <=", "  always @(posedge clk_b)\n    { rc, rd } <= { rf, rg };", "",
     "crossing without a cdc.py cell and without a row: /rc"),
    ("an assignment target of a form the parser does not know", "  always @(posedge clk_b)\n    ( rc ) <= rf;", "", "cannot parse"),
    ("a one bit register of the other clock into a synchroniser cell", "  \\hds307s_fpga.bus_sync  u (\n    .clk(clk_b),\n    .i(rf),\n    .stage1(w1)\n  );",
     SYNC1, None),
    ("a bus into a synchroniser cell", "  \\hds307s_fpga.bus_sync  u (\n    .clk(clk_b),\n    .i(ra),\n    .stage1(w1)\n  );", SYNC4,
     "needs a row: /u/stage0"),
    ("logic of two registers into a synchroniser cell", "  \\hds307s_fpga.bus_sync  u (\n    .clk(clk_b),\n    .i(rf | rg),\n    .stage1(w1)\n  );",
     SYNC1, "needs a row: /u/stage0"),
    ("a net of the other clock on the reset pin of a DDR output", "  EG_LOGIC_ODDR #(\n    .ASYNCRST(\"ENABLE\")\n  ) dacq_d0 (\n    .clk(clk_b),\n"
     "    .d0(1'h0),\n    .d1(1'h0),\n    .q(w1),\n    .rst(rf)\n  );", "", "crossing without a cdc.py cell and without a row: /dacq_d0"),
    ("a net of the other clock on the enable pin of a DFF", "  (* keep = 1 *)\n  DFF #(\n    .CLKMUX(\"CLK\"),\n    .REGSET(\"RESET\")\n  ) ffce  (\n"
     "    .CE(rf),\n    .CLK(clk_b),\n    .D(rd),\n    .Q(w1)\n  );", "", "crossing without a cdc.py cell and without a row: /ffce"),
    ("a net of the same clock on the reset pin of a DDR output", "  EG_LOGIC_ODDR #(\n    .ASYNCRST(\"ENABLE\")\n  ) dacq_d0 (\n    .clk(clk_b),\n"
     "    .d0(1'h0),\n    .d1(1'h0),\n    .q(w1),\n    .rst(rd)\n  );\n  always @(posedge clk_b)\n    rd <= x;", "", None),
    ("a row with the register of its crossing", "  always @(posedge clk_b)\n    rc <= rf;", "", None, ROW % "/rf"),
    ("a second register of the same clock in the crossing of a row", "  always @(posedge clk_b)\n    rc <= rf ^ rg;", "",
     "sources changed: /rc reads /rf,/rg, row says /rf; not in the row: /rg", ROW % "/rf"),
    ("another register than the row names", "  always @(posedge clk_b)\n    rc <= rg;", "",
     "sources changed: /rc reads /rg, row says /rf; not in the row: /rg; in the row only: /rf", ROW % "/rf"),
    ("a row with the bit of its crossing", "  always @(posedge clk_b)\n    rc <= ra[1];", "", None, ROW % "/ra[1]"),
    ("a second bit of the register in the crossing of a row", "  always @(posedge clk_b)\n    rc <= ra[1] ^ ra[2];", "",
     "sources changed: /rc reads /ra[2:1], row says /ra[1]", ROW % "/ra[1]"),
    ("the row says the whole register, the sink reads one bit", "  always @(posedge clk_b)\n    rc <= ra[1];", "",
     "sources changed: /rc reads /ra[1], row says /ra", ROW % "/ra"),
    ("the bit through a copy of a slice and a port select", "  assign w2 = ra[3:2];\n" + SELINST % "w2", SYNCSEL, None, ROWU % "/ra[2]"),
    ("a port select of a slice", SELINST % "ra[3:1]", SYNCSEL,
     "sources changed: /u/stage0 reads /ra[1], row says /ra", ROWU % "/ra"),
    ("two rows for the same sink", "  always @(posedge clk_b)\n    rc <= rf;", "", "2 rows for the same sink: rc", ROW % "/rf" * 2),
    ("a memory read port with the row of its memory", MEM % "_0_ <= mem[x];", "", None, ROWP % "/mem"),
    ("the same read port with another emit number and an enable", MEM % "if (rd) _7_ <= mem[x];", "", None, ROWP % "/mem"),
    ("a memory read port without a row", MEM % "_0_ <= mem[x];", "", "without a row: read port of /mem"),
    ("a row by the emit number of the read port", MEM % "_0_ <= mem[x];", "", "without a row: read port of /mem",
     (ROW % "/mem").replace("/rc", "/_0_")),
    ("logic behind the memory in the read register", MEM % "_0_ <= mem[x] ^ 4'h1;", "", "without a row: /_0_", ROWP % "/mem"),
    ("another register of the other clock at the read port", MEM % "_0_ <= mem[rf];", "", "without a row: /_0_", ROWP % "/mem"),
    ("a named register that reads the memory", MEM % "rc <= mem[x];", "", "without a row: /rc", ROWP % "/mem"),
    ("a second read port of the memory of a row", MEM % "_0_ <= mem[x];" + "\n  always @(posedge clk_b)\n    _7_ <= mem[rd];", "",
     "more than one crossing at a read port of /mem", ROWP % "/mem"),
    ("a memory in two read port rows", MEM % "_0_ <= mem[x];", "", "2 rows for the same sink: read port of /mem", ROWP % "/mem" * 2),
    ("a memory in a row without a crossing", MEM % "_0_ <= mem[x];", "", "stale row (no such crossing any more): read port of /rom",
     ROWP % "/mem,/rom"),
]


def emit(tree, out):
    py = os.environ.get("AMARANTH_PY", "python3")
    r = subprocess.run([py, "-m", "hds307s.emit", "chip", out], cwd=os.path.join(tree, "fpga"), capture_output=True, text=True)
    if r.returncode:
        raise SystemExit("selftest: emit failed: " + r.stderr[-400:])
    return os.path.join(out, "chip.v")


def selftest():
    root_dir = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
    table = os.path.join(HERE, "cdc_cross.tsv")
    fails, n = 0, 0
    with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as d:
        good = emit(root_dir, os.path.join(d, "good"))
        lines = []
        n += 1
        if not check(good, table, lines.append):
            fails += 1
            print("selftest: the undamaged chip FAILs:", *lines, sep="\n  ")
        stale = os.path.join(d, "stale.tsv")
        with open(stale, "w") as f:
            f.write(open(table).read() + "/u_core/no_such_net\tcore\tlcd\t/u_core/x\ta row that no longer has a crossing\n")
        lines = []
        n += 1
        if check(good, stale, lines.append) or not any("stale row" in x and "no_such_net" in x for x in lines):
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
            if check(path, rows, lines.append) != (want is None) or (want and not any(want in x for x in lines)):
                fails += 1
                print("selftest: '%s': %s:" % (name, "not refused with '%s'" % want if want else "refused"), *lines[-4:], sep="\n  ")
        for k, (name, fn, old, new, want) in enumerate(DAMAGES):
            tree = os.path.join(d, "tree%d" % k)
            os.makedirs(os.path.join(tree, "fpga"))
            os.makedirs(os.path.join(tree, "toolchain"))
            subprocess.run(["cp", "-r", os.path.join(root_dir, "fpga", "hds307s"), os.path.join(tree, "fpga")], check=True)
            subprocess.run(["cp", os.path.join(root_dir, "toolchain", "amaranth_pin.txt"), os.path.join(tree, "toolchain")], check=True)
            p = os.path.join(tree, "fpga", "hds307s", fn)
            src = open(p).read()
            if src.count(old) != 1:
                raise SystemExit("selftest: anchor of '%s' not found once in %s" % (name, fn))
            open(p, "w").write(src.replace(old, new))
            lines = []
            n += 1
            if check(emit(tree, os.path.join(d, "dmg%d" % k)), table, lines.append) or not any(want in x for x in lines):
                fails += 1
                print("selftest: '%s' not refused with '%s':" % (name, want), *lines[-4:], sep="\n  ")
    print("CDC_CROSS selftest %d/%d" % (n - fails, n))
    return not fails


def main(argv):
    if argv[1:] == ["--selftest"]:
        return 0 if selftest() else 1
    if len(argv) not in (2, 3) or argv[1].startswith("-"):
        print(__doc__.split("\n\n")[0])
        return 2
    return 0 if check(argv[1], argv[2] if len(argv) == 3 else os.path.join(HERE, "cdc_cross.tsv")) else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv))
