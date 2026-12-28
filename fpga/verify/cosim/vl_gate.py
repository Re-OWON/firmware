#!/usr/bin/env python3
"""Activity-gated copy of the emitted top for the Verilated co-simulation model: it runs faster, the
product RTL is not touched. Usage: vl_gate FLAT.json COSIM_TOP.v OUT.v [--groups GROUPS.json]
[--trace] [--damage REGISTER]. FLAT.json = the flat netlist of `top` (vl_flat); GROUPS.json = lists
of item names, made from a change trace of real runs (an unknown name is ignored, an item that is
not listed goes to group 0). OUT.v = a module `top` with the same ports. --damage inverts bit 0 of
the value that REGISTER loads (a name of the lists, e.g. facade_record_fifo_data_q): a wrong model
on purpose. How the gating works: see generate."""
import collections
import json
import re
import sys

SEQ = {"$dff", "$dffe", "$sdff", "$sdffe", "$sdffce"}
sys.setrecursionlimit(100000)


def val(s):
    return int(s.replace("x", "0").replace("z", "0"), 2) if isinstance(s, str) else int(s)


class Net:
    """The flat netlist: comb cells, state items (registers, memory write ports), sources of every
    bit."""

    def __init__(self, path):
        mods = json.load(open(path))["modules"]
        m = self.m = mods["top"]
        self.cells = {n: c for n, c in m["cells"].items() if c["type"] != "$scopeinfo"}
        self.ports = m["ports"]
        self.drv = {}                       # bit -> (kind, name, index)   kind: pin, ff, comb, rd
        self.width = {}                     # (kind, name) -> bits
        for n, p in self.ports.items():
            if p["direction"] == "input":
                self.width["pin", n] = len(p["bits"])
                for i, b in enumerate(p["bits"]):
                    self.drv[b] = ("pin", n, i)
        init, names = {}, {}
        for n, w in m["netnames"].items():
            iv = w["attributes"].get("init")
            if iv:
                for i, b in enumerate(w["bits"]):
                    c = iv[len(iv) - 1 - i] if i < len(iv) else "0"
                    if c in "01":
                        init[b] = int(c)
            key = tuple(w["bits"])
            if key not in names or (w["hide_name"], len(n)) < names[key][0]:
                names[key] = ((w["hide_name"], len(n)), n)
        self.ffs, self.mems, self.items = {}, {}, {}
        used = set()

        def uniq(s):
            s = re.sub(r"[\W_]+", "_", s).strip("_")  # no double underscore: Verilator rewrites it
            t, k = s, 1
            while t in used:
                k += 1
                t = "%s_%d" % (s, k)
            used.add(t)
            return t

        for n, c in self.cells.items():
            t, cn = c["type"], c["connections"]
            if t in SEQ:
                q = cn["Q"]
                nm = uniq(names[tuple(q)][1] if tuple(q) in names else self.part_name(m, q))
                self.ffs[nm] = dict(cell=c, q=q, clk=cn["CLK"][0], init=sum(init.get(b, 0) << i for i, b in enumerate(q)), damaged=False)
                assert val(c["parameters"]["CLK_POLARITY"]) == 1, n
                self.width["ff", nm] = len(q)
                for i, b in enumerate(q):
                    self.drv[b] = ("ff", nm, i)
            elif t == "$mem_v2":
                p = c["parameters"]
                nm = uniq(p["MEMID"].lstrip("\\"))
                assert val(p["RD_CLK_ENABLE"]) == 0 and val(p["OFFSET"]) == 0 and val(p["WR_WIDE_CONTINUATION"]) == 0, n
                w, ab = val(p["WIDTH"]), val(p["ABITS"])
                nr, nw = val(p["RD_PORTS"]), val(p["WR_PORTS"])
                self.mems[nm] = dict(w=w, size=val(p["SIZE"]), init=p["INIT"], rd=[cn["RD_ADDR"][i * ab:(i + 1) * ab] for i in range(nr)],
                                     wr=[(cn["WR_ADDR"][i * ab:(i + 1) * ab], cn["WR_DATA"][i * w:(i + 1) * w], cn["WR_EN"][i * w:(i + 1) * w],
                                          cn["WR_CLK"][i]) for i in range(nw)])
                for r in range(nr):
                    self.width["rd", (nm, r)] = w
                    for i, b in enumerate(cn["RD_DATA"][r * w:(r + 1) * w]):
                        self.drv[b] = ("rd", (nm, r), i)
            else:
                y = cn["Y"]
                self.width["comb", n] = len(y)
                for i, b in enumerate(y):
                    self.drv[b] = ("comb", n, i)
        # an undriven bit (open cell pin) reads 0, as in the Verilated model without this pass
        for c in self.cells.values():
            for p, v in c["connections"].items():
                if c["port_directions"][p] == "input":
                    v[:] = [b if isinstance(b, str) or b in self.drv else "0" for b in v]
        for mm in self.mems.values():
            tie = lambda v: [b if isinstance(b, str) or b in self.drv else "0" for b in v]
            mm["rd"] = [tie(v) for v in mm["rd"]]
            mm["wr"] = [(tie(a), tie(d), [self.enable(b) for b in tie(e)], ck) for a, d, e, ck in mm["wr"]]
        for nm, f in self.ffs.items():
            cn = f["cell"]["connections"]
            self.items["ff", nm] = dict(clk=self.clock(f["clk"]), roots=[cn[p] for p in ("D", "EN", "SRST") if p in cn])
        for nm, mm in self.mems.items():
            for i, (a, d, e, ck) in enumerate(mm["wr"]):
                if any(b != "0" for b in e):
                    self.items["wr", (nm, i)] = dict(clk=self.clock(ck), roots=[a, d, e])
        self._cone = {}

    def enable(self, b):
        """the select bit behind `s ? 1 : 0` (a write enable spread over the data bits), else the
        bit itself"""
        while not isinstance(b, str) and self.drv[b][0] == "comb":
            c, i = self.cells[self.drv[b][1]], self.drv[b][2]
            if c["type"] != "$mux" or c["connections"]["A"][i] != "0" or c["connections"]["B"][i] != "1":
                break
            b = c["connections"]["S"][0]
        return b

    @staticmethod
    def part_name(m, q):
        for n, w in m["netnames"].items():
            if q[0] in w["bits"] and not w["hide_name"]:
                return "%s_b%d" % (n, w["bits"].index(q[0]))
        return "ff"

    def clock(self, b):
        k, n, i = self.drv[b]
        assert (k, n) == ("pin", "clk"), (k, n)
        return i

    def inputs(self, node):
        k, n = node
        if k == "rd":
            return [self.mems[n[0]]["rd"][n[1]]]
        c = self.cells[n]
        return [v for p, v in c["connections"].items() if p != "Y"]

    def cone(self, node):
        """(comb nodes, sources) of one comb node, itself included; sources = ('ff'|'pin'|'mem',
        name)"""
        if node in self._cone:
            return self._cone[node]
        assert node[0] in ("comb", "rd")
        self._cone[node] = None             # a comb loop would show as None below
        nodes, src = {node}, set()
        if node[0] == "rd":
            src.add(("mem", node[1][0]))
        for v in self.inputs(node):
            n2, s2 = self.cone_of(v)
            nodes |= n2
            src |= s2
        self._cone[node] = (frozenset(nodes), frozenset(src))
        return self._cone[node]

    def cone_of(self, bits):
        nodes, src = set(), set()
        for nd in {self.drv[b][:2] for b in bits if not isinstance(b, str)}:
            if nd[0] in ("ff", "pin"):
                src.add(nd)
            else:
                r = self.cone(nd)
                assert r is not None, "comb loop at %s" % (nd,)
                nodes |= r[0]
                src |= r[1]
        return nodes, src

    def item_cone(self, it):
        nodes, src = set(), set()
        for v in self.items[it]["roots"]:
            n2, s2 = self.cone_of(v)
            nodes |= n2
            src |= s2
        return nodes, src


class Emit:
    """Verilog text of comb logic: a value used once and whole is written in place (so an unselected
    mux arm costs nothing), else a variable."""

    def __init__(self, net, prefix, ffname):
        self.net, self.prefix, self.ffname = net, prefix, ffname
        self.var, self.lines, self.decl, self.uses = {}, [], [], collections.Counter()
        self.part = set()

    def count(self, roots, nodes):
        def see(bits):
            for kind, name, lo, n in self.chunks(bits):
                if kind in ("comb", "rd"):
                    self.uses[kind, name] += 1
                    if n != self.net.width[kind, name]:
                        self.part.add((kind, name))
        for r in roots:
            see(r)
        for nd in nodes:
            for v in self.net.inputs(nd):
                see(v)

    def chunks(self, bits):
        """LSB-first list of (kind, name, lowest index, count); constants: ('const', value, 0,
        count)"""
        out = []
        for b in bits:
            if isinstance(b, str):
                k, n, i = "const", None, 0
                b = 1 if b == "1" else 0
                if out and out[-1][0] == "const":
                    out[-1][1] |= b << out[-1][3]
                    out[-1][3] += 1
                else:
                    out.append(["const", b, 0, 1])
                continue
            k, n, i = self.net.drv[b]
            if out and out[-1][0] == k and out[-1][1] == n and out[-1][2] + out[-1][3] == i:
                out[-1][3] += 1
            else:
                out.append([k, n, i, 1])
        return out

    def ref(self, kind, name, lo, n):
        w = self.net.width[kind, name]
        if kind in ("comb", "rd"):
            e = self.node((kind, name))
        elif kind == "ff":
            e = self.ffname(name)
        else:
            e = pin(name)
        return e if n == w else "%s[%d]" % (e, lo) if n == 1 else "%s[%d:%d]" % (e, lo + n - 1, lo)

    def sig(self, bits):
        """self-determined expression of exactly len(bits) bits"""
        ch = self.chunks(bits)
        # sign extension or replication: the same single bit n times
        out = []
        for k, v, lo, n in ch:
            if k == "const":
                out.append(["%d'h%x" % (n, v), None, 1])
            else:
                key = (k, v, lo) if n == 1 else None
                if key and out and out[-1][1] == key:
                    out[-1][2] += 1
                else:
                    out.append([self.ref(k, v, lo, n), key, 1])
        parts = [e if r == 1 else "{%d{%s}}" % (r, e) for e, _, r in reversed(out)]
        return parts[0] if len(parts) == 1 else "{%s}" % ", ".join(parts)

    def ext(self, bits, w, signed):
        bits = list(bits[:w])
        return self.sig(bits + [bits[-1] if signed else "0"] * (w - len(bits)))

    def node(self, nd):
        if nd in self.var:
            return self.var[nd]
        e = self.expr(nd)
        if self.uses[nd] <= 1 and nd not in self.part and len(e) < 4000:
            self.var[nd] = e                # never read again
            return e
        v = "%s%d" % (self.prefix, len(self.decl))
        self.decl.append((v, self.net.width[nd]))
        self.lines.append("%s = %s;" % (v, e))
        self.var[nd] = v
        return v

    def expr(self, nd):
        kind, name = nd
        if kind == "rd":
            m = self.net.mems[name[0]]
            return "m_%s[%s]" % (name[0], self.sig(m["rd"][name[1]]))
        c = self.net.cells[name]
        t, p, cn = c["type"], c["parameters"], c["connections"]
        y = len(cn["Y"])
        sa, sb = val(p.get("A_SIGNED", "0")), val(p.get("B_SIGNED", "0"))
        A, B, S = cn.get("A"), cn.get("B"), cn.get("S")
        pad = (lambda e: e) if y == 1 else (lambda e: "{%d'h0, %s}" % (y - 1, e))
        if t in ("$and", "$or", "$xor", "$xnor", "$add", "$sub", "$mul"):
            op = {"$and": "&", "$or": "|", "$xor": "^", "$xnor": "~^", "$add": "+", "$sub": "-", "$mul": "*"}[t]
            s = sa and sb
            return "{%s %s %s}" % (self.ext(A, y, s), op, self.ext(B, y, s))
        if t in ("$eq", "$ne", "$lt", "$le", "$gt", "$ge"):
            op = {"$eq": "==", "$ne": "!=", "$lt": "<", "$le": "<=", "$gt": ">", "$ge": ">="}[t]
            s = sa and sb
            w = max(len(A), len(B))
            a, b = self.ext(A, w, s), self.ext(B, w, s)
            if s and t not in ("$eq", "$ne"):
                a, b = "$signed(%s)" % a, "$signed(%s)" % b
            return pad("(%s %s %s)" % (a, op, b))
        if t in ("$not", "$neg", "$pos"):
            return "{%s%s}" % ({"$not": "~", "$neg": "-", "$pos": ""}[t], self.ext(A, y, sa))
        if t in ("$reduce_and", "$reduce_or", "$reduce_bool", "$reduce_xor", "$logic_not"):
            a = self.sig(A)
            return pad({"$reduce_and": "(&%s)", "$reduce_xor": "(^%s)", "$logic_not": "(!%s)"}.get(t, "(|%s)") % a)
        if t in ("$logic_and", "$logic_or"):
            return pad("((|%s) %s (|%s))" % (self.sig(A), "&&" if t == "$logic_and" else "||", self.sig(B)))
        if t == "$mux":
            return "(%s ? %s : %s)" % (self.sig(S), self.sig(B), self.sig(A))
        if t == "$pmux":
            e = "%s" % self.sig(A)
            for i in reversed(range(len(S))):
                e = "(%s ? %s : %s)" % (self.sig(S[i:i + 1]), self.sig(B[i * y:(i + 1) * y]), e)
            return e
        if t in ("$shl", "$shr", "$sshl", "$sshr"):
            assert not sb
            w = max(y, len(A))
            arith = t == "$sshr" and sa
            e = "%s %s %s" % (self.ext(A, w, sa), {"$shl": "<<", "$sshl": "<<", "$shr": ">>", "$sshr": ">>>"}[t], self.sig(B))
            if arith:
                e = "$signed(%s) >>> %s" % (self.ext(A, w, sa), self.sig(B))
            if w == y:
                return "{%s}" % e
            v = "%s%d" % (self.prefix, len(self.decl))
            self.decl.append((v, w))
            self.lines.append("%s = %s;" % (v, e))
            return "%s[%d:0]" % (v, y - 1)
        raise SystemExit("vl_gate: cell type %s (%s) not known" % (t, name))


def pin(n):
    return n if re.fullmatch(r"\w+", n) else "\\%s " % n


def rng(w):
    return "" if w == 1 else "[%d:0] " % (w - 1)


def next_value(em, f, hold):
    c = f["cell"]
    p, cn = c["parameters"], c["connections"]
    en = srst = None
    if "EN" in cn:
        en = em.sig(cn["EN"]) if val(p["EN_POLARITY"]) else "!%s" % em.sig(cn["EN"])
    if "SRST" in cn:
        srst = em.sig(cn["SRST"]) if val(p["SRST_POLARITY"]) else "!%s" % em.sig(cn["SRST"])
    d = em.sig(cn["D"])
    if f["damaged"]:
        d = "{%s ^ %d'h1}" % (d, len(f["q"]))
    rv = "%d'h%x" % (len(f["q"]), val(p["SRST_VALUE"])) if srst else None
    t = c["type"]
    if t == "$sdffce":
        return "(%s ? (%s ? %s : %s) : %s)" % (en, srst, rv, d, hold)
    if en:
        d = "(%s ? %s : %s)" % (en, d, hold)
    return "(%s ? %s : %s)" % (srst, rv, d) if srst else d


def live_items(net, outs):
    """state items that reach a used output"""
    live, todo = set(), []
    wr_of = collections.defaultdict(list)
    for it in net.items:
        if it[0] == "wr":
            wr_of[it[1][0]].append(it)

    def add(src):
        for k, n in src:
            for it in ([("ff", n)] if k == "ff" else wr_of[n] if k == "mem" else []):
                if it not in live:
                    live.add(it)
                    todo.append(it)
    for o in outs:
        add(net.cone_of(net.ports[o]["bits"])[1])
    while todo:
        add(net.item_cone(todo.pop())[1])
    return live


def generate(net, outs, groups, trace=False):
    """The Verilog text of the gated top. groups: list of item lists for the core clock, group 0 not
    gated.

    Verilator runs the whole clocked code on every edge, although most registers of this design hold
    for thousands of clocks. Here the registers and memory write ports are split into groups. A
    group is evaluated at a core clock only when something it reads (a register, a memory, a pin;
    found by tracing its next-state logic back) changed at the clock before. If nothing it reads
    changed, its next state is the one it computed last time, which is the state it already holds,
    so skipping it changes nothing, whatever the split; the split only decides the speed.
      wake    = one bit per group: evaluate at this clock. A commit sets the bits of all readers of
                a register whose value changed.
      phase 1 : every awake group computes the next values t_* from the old q_*.
      phase 2 : every awake group commits t_* to q_*.
    All in one always block with blocking assignments, so the order is as written. The lcd clock
    domain is one block without gating and with nonblocking assignments; it reads core registers
    through nonblocking copies x_*, so a simultaneous edge sees the old values."""
    live = live_items(net, outs)
    lcd = [it for it in net.items if it in live and net.items[it]["clk"] == 1]
    lcdset = set(lcd)
    G = [[it for it in g if it in live] for g in groups]
    G = [G[0]] + [g for g in G[1:] if g]
    assert sorted(map(str, (it for g in G for it in g))) == sorted(str(it) for it in live if it not in lcdset)
    n = len(G)
    readers = collections.defaultdict(set)          # source -> gated groups that read it
    for k, g in enumerate(G):
        for it in g:
            if k:
                for s in net.item_cone(it)[1]:
                    readers[s].add(k)
    lcd_src = set()
    for it in lcd:
        lcd_src |= net.item_cone(it)[1]
    # core registers the lcd block reads
    copies = {s[1] for s in lcd_src if s[0] == "ff" and s not in lcdset}
    lcd_mem = {s[1] for s in lcd_src if s[0] == "mem"}
    mask = lambda ks: "%d'h%x" % (n, sum(1 << k for k in ks))
    out, decl = [], []
    L = out.append
    qn = lambda f: "q_" + f
    decls = lambda em: decl.extend("  reg %s%s;" % (rng(w), v) for v, w in em.decl)
    L("  always @(posedge clk[0]) begin : core")
    L("    w = wake;")
    # pins and lcd registers: other processes write them, so their change is found by comparing with
    # the last value seen here
    for s, ks in sorted(readers.items(), key=str):
        if s[0] == "pin" or s in lcdset:
            nm, w = (pin(s[1]), net.width[s]) if s[0] == "pin" else (qn(s[1]), net.width[s])
            decl.append("  reg %sseen_%s_%s = 0;" % (rng(w), s[0], s[1]))
            L("    if (%s != seen_%s_%s) begin seen_%s_%s = %s; w = w | %s; end" % (nm, s[0], s[1], s[0], s[1], nm, mask(ks)))
    lcd_wr = {it[1][0] for it in lcd if it[0] == "wr"} & {s[1] for s, ks in readers.items() if s[0] == "mem" and ks}
    for nm in sorted(lcd_wr):           # a memory the lcd domain writes: turn_* flips at each write
        decl.append("  reg turn_%s = 0, seen_turn_%s = 0;" % (nm, nm))
        L("    if (turn_%s != seen_turn_%s) begin seen_turn_%s = turn_%s; w = w | %s; end" % (nm, nm, nm, nm, mask(readers["mem", nm])))
    commit = []
    for k, g in enumerate(G):
        em = Emit(net, "g%d_" % k, qn)
        nodes = set()
        for it in g:
            nodes |= net.item_cone(it)[0]
        em.count([r for it in g for r in net.items[it]["roots"]], nodes)
        body, cm = [], []
        for it in g:
            if it[0] == "ff":
                f, w = net.ffs[it[1]], net.width[it]
                ks = readers[it]
                e = next_value(em, f, qn(it[1]))
                em.lines.append("t_%s = %s;" % (it[1], e))
                decl.append("  reg %st_%s;" % (rng(w), it[1]))
                extra = " x_%s <= t_%s;" % (it[1], it[1]) if it[1] in copies else ""
                if it[1] in copies:
                    decl.append("  reg %sx_%s = %d'h%x;" % (rng(w), it[1], w, f["init"]))
                if ks:
                    cm.append("if (t_%s != q_%s) begin q_%s = t_%s; wn = wn | %s;%s end" % (it[1], it[1], it[1], it[1], mask(ks), extra))
                else:
                    cm.append("q_%s = t_%s;%s" % (it[1], it[1], extra))
            else:
                (nm, i) = it[1]
                a, d, e, _ = net.mems[nm]["wr"][i]
                tg = "%s_%d" % (nm, i)
                w = len(d)
                lanes = []                  # runs of data bits with one enable
                for b in range(w):
                    if lanes and lanes[-1][0] == e[b]:
                        lanes[-1][2] = b
                    else:
                        lanes.append([e[b], b, b])
                decl.append("  reg %swa_%s; reg %swd_%s; reg %swe_%s%s;" % (
                    rng(len(a)), tg, rng(w), tg, rng(len(lanes)), tg, " /*verilator public_flat_rd*/" if trace else ""))
                ens = em.sig([x[0] for x in lanes])
                em.lines.append("we_%s = %s; wa_%s = %s; wd_%s = %s;" % (tg, ens, tg, em.sig(a), tg, em.sig(d)))
                op = "<=" if nm in lcd_mem else "="
                ks = readers["mem", nm] | ({k} if k else set())
                wk = " wn = wn | %s;" % mask(ks) if ks else ""
                for j, (_, lo, hi) in enumerate(lanes):
                    sl = "" if len(lanes) == 1 else "[%d:%d]" % (hi, lo)
                    en = "we_%s%s" % (tg, "" if len(lanes) == 1 else "[%d]" % j)
                    cm.append("if (%s) begin m_%s[wa_%s]%s %s wd_%s%s;%s end" % (en, nm, tg, sl, op, tg, sl, wk))
        decls(em)
        if k:
            L("    if (w[%d]) begin" % k)
            out.extend("      " + x for x in em.lines)
            L("    end")
            commit.append("    if (w[%d]) begin" % k)
            commit.extend("      " + x for x in cm)
            commit.append("    end")
        else:
            out.extend("    " + x for x in em.lines)
            commit.extend("    " + x for x in cm)
    L("    wn = 0;")
    out.extend(commit)
    L("    wake = wn;")
    L("  end")
    decl.append("  reg [%d:0] wake = ~%d'h0; reg [%d:0] w, wn;" % (n - 1, n, n - 1))
    L("  always @(posedge clk[1]) begin : lcd")
    em = Emit(net, "l_", lambda f: ("x_" if f in copies else "q_") + f)
    nodes = set()
    for it in lcd:
        nodes |= net.item_cone(it)[0]
    em.count([r for it in lcd for r in net.items[it]["roots"]], nodes)
    for it in lcd:
        if it[0] == "ff":
            em.lines.append("q_%s <= %s;" % (it[1], next_value(em, net.ffs[it[1]], "q_" + it[1])))
            continue
        (nm, i) = it[1]
        a, d, e, _ = net.mems[nm]["wr"][i]
        assert len(set(e)) == 1, "memory %s: lcd write with byte lanes" % nm
        t = " turn_%s <= ~turn_%s;" % (nm, nm) if nm in lcd_wr else ""
        em.lines.append("if (%s) begin m_%s[%s] <= %s;%s end" % (em.sig(e[:1]), nm, em.sig(a), em.sig(d), t))
    decls(em)
    out.extend("    " + x for x in em.lines)
    L("  end")
    em = Emit(net, "o_", qn)
    nodes = set()
    for o in outs:
        nodes |= net.cone_of(net.ports[o]["bits"])[0]
    em.count([net.ports[o]["bits"] for o in outs], nodes)
    asg = ["  assign %s = %s;" % (pin(o), em.sig(net.ports[o]["bits"])) for o in outs]
    decl.extend("  wire %s%s;" % (rng(w), v) for v, w in em.decl)
    out.extend("  assign " + x for x in em.lines)
    out.extend(asg)
    for it in sorted(live, key=str):
        if it[0] == "ff":
            w = net.width[it]
            decl.append("  reg %sq_%s%s = %d'h%x;" % (rng(w), it[1], " /*verilator public_flat_rd*/" if trace else "", w, net.ffs[it[1]]["init"]))
    srcs = set(lcd_src)
    for it in live:
        srcs |= net.item_cone(it)[1]
    for nm in sorted({s[1] for s in srcs if s[0] == "mem"}):
        m = net.mems[nm]
        decl.append("  reg %sm_%s [0:%d];" % (rng(m["w"]), nm, m["size"] - 1))
        ini = m["init"]
        if "1" in ini:
            words = [ini[max(0, len(ini) - (i + 1) * m["w"]):len(ini) - i * m["w"]] for i in range(m["size"])]
            decl.append("  initial begin")
            decl.extend("    m_%s[%d] = %d'h%x;" % (nm, i, m["w"], val(x)) for i, x in enumerate(words) if "1" in x)
            decl.append("  end")
    ports = "  " + ",\n  ".join("%s %s%s" % (p["direction"], rng(len(p["bits"])), pin(nm)) for nm, p in net.ports.items())
    return "`timescale 1ns/1ps\n// written by vl_gate.py: %d state items in %d groups\nmodule top (\n%s\n);\n%s\n%s\nendmodule\n" % (
        len(live), n, ports, "\n".join(decl), "\n".join(out))


def used_outputs(net, wrapper):
    inst = re.search(r"\n  top d \((.*?)\);\n", open(wrapper).read(), re.S).group(1)
    con = {m[1]: m[2].strip() for m in re.finditer(r"\.(\w+)\(([^)]*)\)", inst)}
    return [n for n, p in net.ports.items() if p["direction"] == "output" and con.get(n)]


def main():
    net = Net(sys.argv[1])
    outs = used_outputs(net, sys.argv[2])
    live = live_items(net, outs)
    if "--damage" in sys.argv:
        name = sys.argv[sys.argv.index("--damage") + 1]
        if ("ff", name) not in live:
            raise SystemExit("vl_gate: --damage: no register %s in the gated top" % name)
        net.ffs[name]["damaged"] = True
    core = [it for it in net.items if it in live and net.items[it]["clk"] == 0]
    if "--groups" in sys.argv:
        spec = json.load(open(sys.argv[sys.argv.index("--groups") + 1]))
        of = {x: k for k, g in enumerate(spec) for x in g}
        groups, new = [[] for _ in spec], 0
        for it in core:
            nm = it[1] if it[0] == "ff" else "%s:%d" % it[1]
            new += nm not in of
            groups[of.get(nm, 0)].append(it)
        print("vl_gate: %d of %d items are not in the group file: evaluated at every clock (right, but slower)" % (new, len(core)))
    else:
        groups = [core]
    text = generate(net, outs, groups, "--trace" in sys.argv)
    open(sys.argv[3], "w").write(text)
    print("vl_gate: %d registers, %d memories, %d comb cells; %s" % (len(net.ffs), len(net.mems), len(net.cells) - len(net.ffs), text.split("\n")[1][3:]))


if __name__ == "__main__":
    main()
