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
 - a crossing = a state element with an input from a state element of another domain. Allowed without a row: its module is a
   synchroniser cell (all its regs are named stage<N>: the library FFSynchronizer that cdc.py builds). Every other crossing
   needs a row of the table: sink net (path/name), source domains, reason. A row that matches no crossing fails (stale).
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
# primitive: pin -> ("in"|"out"), clock pin chosen by clock_pin()
PRIMS = {
    "DFF": {"D": "in", "Q": "out"},
    "EG_LOGIC_ODDR": {"d0": "in", "d1": "in", "q": "out"},
    "EG_LOGIC_IDDR": {"d": "in", "q0": "out", "q1": "out"},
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


def block_info(t, s, e):
    """(targets, reads) of the statement tokens t[s:e]: a target is the name left of an assignment outside any bracket"""
    targets, reads, depth, last = set(), [], 0, None
    for k in range(s, e):
        x = t[k]
        if x in "([{":
            depth += 1
        elif x in ")]}":
            depth -= 1
        elif depth == 0 and x in ("<=", "=") and last:
            targets.add(last)
        if depth == 0 and is_id(x):
            last = ident(x)
        if is_id(x):
            reads.append(ident(x))
    return targets, [r for r in reads if r not in targets and "verilog_backend" not in r]


def parse_decls(t, i, mod):
    kind = t[i]
    i += 1
    if t[i] == "signed":
        i += 1
    if t[i] == "[":
        while t[i] != "]":
            i += 1
        i += 1
    names = []
    while t[i] != ";":
        if is_id(t[i]) and t[i - 1] in (kind, "]", ","):
            names.append(ident(t[i]))
        if t[i] == "=":
            while t[i] not in (",", ";"):
                i += 1
            continue
        i += 1
    for n in names:
        d = mod["decl"].setdefault(n, {"dir": None, "reg": False})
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
    conns, k = {}, i + 1
    while k < end - 1:
        if t[k] == "." and is_id(t[k + 1]):
            port = ident(t[k + 1])
            ex = skip_paren(t, k + 2)
            ids = [ident(x) for x in t[k + 3:ex - 1] if is_id(x)]
            plain = len(t[k + 3:ex - 1]) == 1 and len(ids) == 1
            conns[port] = (ids, plain)
            k = ex
        else:
            k += 1
    mod["insts"].append((cell, name, conns))
    return end + 1


def parse_module(t, i):
    mod = {"name": ident(t[i + 1]), "decl": {}, "assigns": [], "seq": [], "comb": [], "insts": []}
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
            plain = len(reads) == 1 and j - i == 4 and t[j - 1] == reads[0] or (j - i == 4 and is_id(t[j - 1]))
            mod["assigns"].append((targets, reads, plain))
            i = j + 1
        elif x == "always":
            j = i + 1
            clk = None
            if t[j + 2] == "posedge":
                clk = ident(t[j + 3])
            k = skip_paren(t, j + 1) if t[j + 1] == "(" else j + 2
            e = skip_stmt(t, k)
            targets, reads = block_info(t, k, e)
            mod["seq" if clk else "comb"].append((clk, targets, reads))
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
    """flattened design: nodes are 'path/name'; dep[n] = nets read, alias[n] = driver of a plain copy, dom[n] = clock root"""

    def __init__(self, mods, top):
        self.mods = mods
        self.dep = collections.defaultdict(set)
        self.alias, self.clock, self.sinks, self.pad = {}, {}, [], set()
        self.cells = set()   # sink nets that sit in a synchroniser cell
        self.state = {}      # state net -> clock net
        self.walk(top, "")

    def walk(self, modname, path):
        m = self.mods[modname]
        q = lambda n: path + "/" + n
        cell = bool(m["seq"]) and all(re.fullmatch(r"stage\d+", n) for _, tg, _ in m["seq"] for n in tg)
        for n, d in m["decl"].items():
            if d["dir"] == "inout":
                self.pad.add(q(n))
        for targets, reads, plain in m["assigns"]:
            for tg in targets:
                self.dep[q(tg)].update(q(r) for r in reads)
                if plain and len(reads) == 1:
                    self.alias[q(tg)] = q(reads[0])
        for targets, reads in ((tg, rd) for _, tg, rd in m["comb"]):
            for tg in targets:
                self.dep[q(tg)].update(q(r) for r in reads)
        for clk, targets, reads in m["seq"]:
            for tg in targets:
                self.state[q(tg)] = q(clk)
                self.sinks.append((q(tg), q(clk), [q(r) for r in reads], cell))
        for cellname, inst, conns in m["insts"]:
            if cellname in self.mods:
                self.child(cellname, path + "/" + inst, conns, q)
            elif cellname in PRIMS:
                self.prim(cellname, path + "/" + inst, conns, q)
            elif cellname in COMB_PRIMS:
                outp = COMB_PRIMS[cellname]
                for x in conns[outp][0]:
                    self.dep[q(x)].update(q(y) for p, (ids, _) in conns.items() if p != outp for y in ids)
            elif cellname not in NO_DATA:
                raise SystemExit("cdc_cross_check: unknown primitive %s (%s): add it to PRIMS or NO_DATA" % (cellname, inst))
            elif cellname == "EG_PHY_GCLK":
                self.pad.discard(q(inst))

    def child(self, cellname, cpath, conns, q):
        cm = self.mods[cellname]
        self.walk(cellname, cpath)
        for port, (ids, plain) in conns.items():
            d = cm["decl"][port]["dir"]
            cn = cpath + "/" + port
            if d == "input":
                self.dep[cn].update(q(x) for x in ids)
                if plain:
                    self.alias[cn] = q(ids[0])
            elif d == "output":
                for x in ids:
                    self.dep[q(x)].add(cn)
                if plain:
                    self.alias[q(ids[0])] = cn

    def prim(self, cellname, ipath, conns, q):
        spec = PRIMS[cellname]
        clks = {p: q(ids[0]) for p, (ids, _) in conns.items() if p.lower().startswith("clk") and ids}
        ins = collections.defaultdict(list)
        for port, (ids, _) in conns.items():
            if port.lower().startswith("clk") or port.lower() == "rst":
                continue
            if spec is None:
                direction, key = ("out" if port.startswith("do") else "in"), "clk" + port[-1]
            else:
                direction, key = spec.get(port), "clk"
            clk = clks.get(key) or clks.get("clk") or clks.get("CLK")
            if direction == "out":
                for x in ids:
                    self.state[q(x)] = clk
            elif direction == "in":
                ins[clk].extend(q(x) for x in ids)
        for clk, reads in ins.items():
            self.sinks.append((ipath, clk, reads, False))


def root(flat, n):
    seen = set()
    while n in flat.alias and n not in seen:
        seen.add(n)
        n = flat.alias[n]
    return n


def judge(flat):
    """list of (sink, sink domain, [source states with another domain], in_cell)"""
    mask = {}

    def domain_of(s):
        return root(flat, flat.state[s]) if flat.state.get(s) else None

    def reach(n0):
        """states that feed net n0 through combinational logic, iterative"""
        out, seen, todo = set(), {n0}, [n0]
        while todo:
            n = todo.pop()
            if n in flat.pad:
                continue
            if n in flat.state and n != n0:
                out.add(n)
                continue
            for x in flat.dep.get(n, ()):
                if x not in seen:
                    seen.add(x)
                    todo.append(x)
        return out
    result = []
    for sink, clk, reads, cell in flat.sinks:
        dom = root(flat, clk)
        src = set()
        for r in reads:
            src |= {r} if r in flat.state else reach(r)
        foreign = sorted(s for s in src if domain_of(s) not in (None, dom) and s != sink)
        if foreign:
            result.append((sink, dom, foreign, cell))
    return result


def short(dom):
    return dom.rsplit("/", 1)[-1]


def load_table(path):
    rows = []
    for ln in open(path):
        if ln.strip() and not ln.startswith("#"):
            f = ln.rstrip("\n").split("\t")
            if len(f) != 4 or not f[3].strip():
                raise SystemExit("cdc_cross_check: %s: a row is sink<TAB>sink domain<TAB>source domains<TAB>reason: %r" % (path, ln))
            rows.append(f)
    return rows


def check(chip, table, out=print):
    flat = Flat(parse(chip), "hds307s_fpga")
    found = judge(flat)
    rows, used, bad, cells = load_table(table), set(), [], 0
    for sink, dom, foreign, cell in found:
        srcdoms = ",".join(sorted({short(root(flat, flat.state[s])) for s in foreign}))
        hit = [r for r in rows if r[0] == sink.lstrip("/") or r[0] == sink]
        if cell:
            cells += 1
        elif hit:
            used.add(hit[0][0])
            if hit[0][1] != short(dom) or hit[0][2] != srcdoms:
                bad.append("domains changed: %s %s <- %s, row says %s <- %s" % (sink, short(dom), srcdoms, hit[0][1], hit[0][2]))
        else:
            bad.append("crossing without a cdc.py cell and without a row: %s (%s) <- %s e.g. %s" % (sink, short(dom), srcdoms, foreign[0]))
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
            f.write(open(table).read() + "/u_core/no_such_net\tcore\tlcd\ta row that no longer has a crossing\n")
        lines = []
        n += 1
        if check(good, stale, lines.append) or not any("stale row" in x and "no_such_net" in x for x in lines):
            fails += 1
            print("selftest: the stale row is not refused:", *lines, sep="\n  ")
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
