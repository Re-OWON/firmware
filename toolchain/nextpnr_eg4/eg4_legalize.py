#!/usr/bin/env python3
"""Map the yosys output (`synth_anlogic -eg4`, eg4_synthopt.sh) to the cells the nextpnr eg4 uarch places (run between yosys and nextpnr):
  AL_MAP_ADDER chains (yosys anlogic arith_map.v)  -> EG_PHY_MSLICE in MODE RIPPLE, 2 adder bits per slice,
                                                     fco -> fci between slices (placed as a carry-chain cluster)
                                                     (EG4_RIPPLE_SLICE=l: EG_PHY_LSLICE RIPPLE, 4 bits per slice)
  $lut with 5 inputs                               -> EG_PHY_LSLICE half 0 in FUNC5 mode (f = e ? LUTG : LUTF)
LUT4 / DFF cells (eg4_cells_map.v of the yosys fork) are left alone.

MSLICE ripple semantics (toolchain/sim/eg4_prims.v): per half l = LUT[{d,c,b,a}] (propagate), g = LUT[{0,0,b,a}]
(generate when l = 0); f = l ^ cin, cout = l ? cin : g. c and d stay unconnected (read 1), so the propagate
function sits in INIT[15:12] and the generate function in INIT[3:0]; constant operands are folded into INIT.
  ADD        p = A ^ B, g = A & B, sum = f
  ADD_CARRY  p = 0, g = A (injects the carry-in), no sum
A chain whose carry-out is used gets a pass-through half (p = 0, g = 0: f = cin).

Usage: eg4_legalize.py IN.json OUT.json
"""
import collections
import json
import os
import sys


# LSLICE RIPPLE slice FF config classes with a used FF in the stock design toolchain/ext/stock307 (+) or a TD build of
# our design (*): (FFs, CLKMUX INV, ce routed, CEMUX INV, sr routed, SRMUX INV, SRMODE SYNC,
# REGSET per FF R|S). A const ce / sr = CEMUX 1 / SRMUX 0 (TD's open ce has other bits: not ours, not listed).
RIPLS_FF_SEEN = {
    (2, 0, 0, 0, 0, 0, 0, "RR"), (2, 0, 1, 0, 0, 0, 0, "RR"), (1, 0, 1, 0, 0, 0, 0, "R"), (1, 0, 0, 0, 0, 0, 0, "R"),  # + / +* / +* / +
    (2, 0, 0, 0, 0, 0, 0, "RS"), (2, 0, 0, 0, 1, 0, 1, "RR"), (2, 0, 0, 0, 1, 0, 1, "SS"),                             # + / + / +
    (2, 0, 1, 0, 1, 0, 1, "RR"), (1, 0, 1, 0, 1, 0, 1, "R"), (2, 0, 1, 0, 1, 1, 1, "RR"), (2, 0, 1, 1, 1, 0, 1, "RR")}  # * / * / * / *


def ripls_ff_class(folds, cells, ps):
    """RIPLS_FF_SEEN class of an LSLICE slice holding the DFFs of folds (one control-set key, ripple_ffs)."""
    key = folds[0][2]
    routed = lambda bits: int(any(isinstance(b, int) for b in bits))
    return (len(folds), int(key[3] == "INV"), routed(key[1]), int(key[4] == "INV"), routed(key[2]), int(key[5] == "INV"),
            int(key[6] == "SYNC"), "".join(ps(cells[f[1]], "REGSET", "RESET")[0] for f in folds))


def ripple_ffs(top, cells, top_bits, ripple):
    """A DFF whose D is a RIPPLE half's sum f and nothing else reads that sum moves into the slice's
    FF of that half (REG<k>_SD F: f -> ffd inside the slice), as TD does (stock: 445 of 892 MSLICE ripple slices).
    The two FFs of a slice share clk / ce / sr and CLKMUX / CEMUX / SRMUX / SRMODE / DFFMODE (eg4_cells_map.v); the
    second DFF of a slice moves only with the same control set. Not moved: latches, a sum that is a top port bit,
    a DFF whose Q net is marked keep (a structure under test, e.g. a TDC capture of the carry chain).
    Slice settings as eg4_bitgen.py writes them for a DFF on an FF bel (eg4_prims.v defaults: REGSET SET, CEMUX CE).
    LSLICE ripples: up to 2 of the 4 sums (f, fx) into FF 0 / 1 via mi (REG<k>_SD MI), as TD.
    ripple = names of the RIPPLE cells legalize made itself (never stock / TD-form slices)."""
    def ps(c, k, dflt):
        v = c["parameters"].get(k, dflt)
        return v.strip() if isinstance(v, str) else dflt
    users = collections.defaultdict(list)
    for cn, c in cells.items():
        for p, bits in c["connections"].items():
            if c.get("port_directions", {}).get(p) != "output":
                for b in bits:
                    if isinstance(b, int):
                        users[b].append((cn, p))
    keep_bits = {b for n in top["netnames"].values() if n.get("attributes", {}).get("keep")
                 for b in n["bits"] if isinstance(b, int)}
    n = 0
    for rn in ripple:
        r = cells[rn]
        folds = []                                   # (half, DFF name, its control-set key, sum net)
        # an LSLICE ripple has 4 sums (f, fx per half) and no sum -> ffd path; TD (a TD build of our design: 134 of
        # 777 LSLICE ripples) feeds its FFs through mi (REG<k>_SD MI): up to 2 sums, the sum stays on f / fx
        ls = r["type"] == "EG_PHY_LSLICE"
        sums = [(r["connections"][p][h], h) for h in (0, 1) for p in (("f", "fx") if ls else ("f",))]
        for s, h in sums:
            if len(folds) == 2 or not isinstance(s, int) or s in top_bits or len(users[s]) != 1:
                continue
            fn, fp = users[s][0]
            ff = cells[fn]
            if ff["type"] != "DFF" or fp != "D" or ps(ff, "DFFMODE", "FF") != "FF" or ff["connections"]["Q"][0] in keep_bits:
                continue
            fc = ff["connections"]
            key = (tuple(fc["CLK"]), tuple(fc.get("CE", ())), tuple(fc.get("SR", ())), ps(ff, "CLKMUX", "CLK"),
                   ps(ff, "CEMUX", "CE") if "CE" in fc else "1", ps(ff, "SRMUX", "SR") if "SR" in fc else "0",
                   ps(ff, "SRMODE", "ASYNC"))
            if not folds or key == folds[0][2]:
                folds.append((h, fn, key, s))
        # as TD: an external sum next to a fold is fine (SRMODE SYNC keys carry the base a[0] -> f[*] arcs; stock
        # 6/781); a half-1-only fold keeps routed a[0] / b[0] (TD never times a[0] / b[0] -> carry -> FF1, stock
        # x9y52_s1 / x11y50_s1).
        # an LSLICE fold only with a slice config class stock / TD use (RIPLS_FF_SEEN);
        # two FFs outside -> the first alone if that class is seen, else no fold
        while ls and folds and ripls_ff_class(folds, cells, ps) not in RIPLS_FF_SEEN:
            folds = folds[:-1]
        if not folds:
            continue
        for k, (h, fn, key, s) in enumerate(folds):
            ff = cells[fn]
            fc = ff["connections"]
            rc, par, dirs = r["connections"], r["parameters"], r["port_directions"]
            if ls:
                rc.setdefault("mi", ["z", "z"])[k] = s      # REG<k>_SD MI = the bit-less default
                dirs["mi"] = "input"
                h = k
            else:
                rc["f"][h] = "z"
                par["REG%d_SD" % h] = "F"
            rc.setdefault("q", ["z", "z"])[h] = fc["Q"][0]
            if ps(ff, "REGSET", "RESET") == "RESET":
                par["REG%d_REGSET" % h] = "RESET"
            rc["clk"] = list(fc["CLK"])
            for pin, port, mux, dflt in (("ce", "CE", "CEMUX", "1"), ("sr", "SR", "SRMUX", "0")):
                if port in fc:
                    rc[pin] = list(fc[port])
                    if ps(ff, mux, "") == "INV":
                        par[mux] = "INV"
                else:
                    par[mux] = dflt
            for pk, v, dv in (("CLKMUX", key[3], "CLK"), ("SRMODE", key[6], "ASYNC")):
                if v != dv:
                    par[pk] = v
            dirs.update({"q": "output", "clk": "input", "ce": "input", "sr": "input"})
            for pin in ("ce", "sr"):
                if pin not in rc:
                    del dirs[pin]
            del cells[fn]
            n += 1
    return n


# every stock/TD LSLICE ripple half has LUTF a55a / LUTG c33c (chain start LUTF
# 000a for carry-in 0, 0005 for carry-in 1) and sets the operands by pin ties only (r = routed, 0 = GND, - = open; pins
# A..E). This set = the 17 stock combinations (toolchain/ext/stock307, 954 halves) + TD 16-bit subtract 'r--r-'; a chain
# with any other half stays MSLICE (no TD case: carry-in net or 1 with add, mid-chain carry taps, taps in sub chains).
RIPLS_SEEN = {(p, "a55a") for p in ("rr0rr", "rr000", "rr-00", "--0--", "000rr", "r-00-", "r-0r-", "-----", "00-rr",
                                    "r--0-", "0-0r-", "-0-rr", "rr-rr", "r--r-")} | \
    {("0r0--", "000a"), ("0r0-r", "000a"), ("0-0-r", "000a"), ("0r---", "0005"), ("00--r", "0005"), ("0r--r", "0005")}


def ripple_lslice(name0, halves, newbit, inv_src):
    """Adder bits (a, b, alutype, sum) -> EG_PHY_LSLICE cells in MODE RIPPLE in the stock/TD template, 4 bits per
    slice in chain order F0, G0, F1, G1 (toolchain/sim/eg4_prims.v); None if a half falls outside RIPLS_SEEN. Half h: F bit
    p = LUTF[{d,c,b,a}], G bit p = LUTG[{c,e,b,a}], generate g = INIT[{0,0,b,a}] (a55a: g = a, c33c: g = b). With c = GND
    (add) a55a gives p = a ^ d, c33c p = b ^ e; with c open (reads 1, sub) p = ~(a ^ d) / ~(b ^ e). So the F bit's x
    operand goes to a, y to d; the G bit's x to b, y to e; c is shared by the half. Constant operand 0 = GND tie, 1 =
    open pin. Chain start halves[0] = ADD_CARRY with a = 0 (LUTF 000a, carry-in 0, c GND) or 1 (0005, carry-in 1, c
    open = subtract: every y must be the output of a yosys inverter, inv_src[bit] = its input, which goes on the pin
    un-inverted). End tap (ADD 0 0, f = cin) = idle bit with p = 0. Each bit lists its equivalent pin encodings (add:
    operands swapped; constant bits: same p class); per half the first combination in RIPLS_SEEN is taken. Sums: F -> f[h], G -> fx[h] (LSFXMUX<h>
    SUM, set on both halves as in all stock LSLICE ripples)."""
    a0, b0, t0, s0 = halves[0]
    if t0 != "ADD_CARRY" or a0 not in ("0", "1"):
        return None
    sub = a0 == "1"
    bits = []                                     # ([(x pin, y pin) encodings], sum): int net, "0" GND, "z" open
    for i, (a, b, t, s) in enumerate(halves[1:]):
        last = i == len(halves) - 2
        if t == "ADD" and a == "0" and b == "0" and last:
            # end tap, f = cin: p = 0 (add: x == y, sub: x != y pin), generate unused
            bits.append(([("z", "0"), ("0", "z")] if sub else [("z", "z"), ("0", "0")], s))
            continue
        if t != "ADD":
            return None
        if sub:
            if isinstance(b, int) and b in inv_src:
                b = inv_src[b]
            elif b in ("0", "1"):
                b = "1" if b == "0" else "0"
            else:
                return None
        x, y = ({"0": "0", "1": "z"}.get(v, v) for v in (a, b))
        if not isinstance(x, int) and x not in ("0", "z") or not isinstance(y, int) and y not in ("0", "z"):
            return None
        enc = [(x, y)]
        if not sub:                                   # add: p = x ^ y, and g = x only matters when x == y
            enc.insert(0 if isinstance(y, int) and not isinstance(x, int) else 1, (y, x))   # TD: the net on x (TD counter build)
        if not isinstance(x, int) and not isinstance(y, int) and ((x == y) == sub or last):
            # constant bit: the class x == y / x != y fixes p; g = x only matters when p = 0 and a later bit reads the carry
            enc += [e for e in ((("z", "z"), ("0", "0")) if x == y else (("z", "0"), ("0", "z"))) if e not in enc]
        bits.append((enc, s))
    out = {}
    prev_fco = None
    seq = [([("0", "z")], None)] + bits           # start: a GND, d open
    seq += [([("z", "z"), ("0", "0"), ("0", "z"), ("z", "0")], None)] * (-len(seq) % 4)   # unused bits: any tie
    for k in range(0, len(seq), 4):
        name = "%s_rls%d" % (name0, k // 4)
        conn = {p: ["z", "z"] for p in ("a", "b", "c", "d", "e", "f", "fx")}
        par = {"MODE": "RIPPLE", "LSFXMUX0": "SUM", "LSFXMUX1": "SUM"}
        for h in (0, 1):
            conn["c"][h] = "z" if sub else "0"
            initf = (0x0005 if sub else 0x000a) if k == 0 and h == 0 else 0xa55a
            par["INIT_LUTF%d" % h] = format(initf, "016b")
            par["INIT_LUTG%d" % h] = format(0xc33c, "016b")
            (fe, fs), (ge, gs) = seq[k + 2 * h], seq[k + 2 * h + 1]
            cl = lambda v: "r" if isinstance(v, int) else "-" if v == "z" else "0"
            pick = next(((f, g) for f in fe for g in ge
                         if (cl(f[0]) + cl(g[0]) + cl(conn["c"][h]) + cl(f[1]) + cl(g[1]), "%04x" % initf) in RIPLS_SEEN), None)
            if pick is None:
                return None
            (conn["a"][h], conn["d"][h]), (conn["b"][h], conn["e"][h]) = pick
            if isinstance(fs, int):
                conn["f"][h] = fs
            if isinstance(gs, int):
                conn["fx"][h] = gs
        if prev_fco is not None:
            conn["fci"] = [prev_fco]
        if k + 4 < len(seq):
            prev_fco = newbit()
            conn["fco"] = [prev_fco]
        out[name] = {"hide_name": 0, "type": "EG_PHY_LSLICE", "parameters": par, "attributes": {},
                     "port_directions": {p: ("output" if p in ("f", "fx", "fco") else "input") for p in conn},
                     "connections": conn}
    return out


def main():
    src, dst = sys.argv[1:3]
    d = json.load(open(src))
    top = [m for m in d["modules"].values() if m.get("attributes", {}).get("top")][0]
    cells = top["cells"]
    nbit = [max([b for n in top["netnames"].values() for b in n["bits"] if isinstance(b, int)] + [1]) + 1]

    def newbit():
        nbit[0] += 1
        return nbit[0]
    users = collections.defaultdict(list)       # bit -> [(cell, port, index)]
    driver = {}
    for cn, c in cells.items():
        for p, bits in c["connections"].items():
            out = c.get("port_directions", {}).get(p) == "output"
            for i, b in enumerate(bits):
                if isinstance(b, int):
                    (driver.__setitem__(b, (cn, p, i)) if out else users[b].append((cn, p, i)))
    top_bits = {b for n in top["ports"].values() for b in n["bits"] if isinstance(b, int)}
    # ---- carry chains
    adders = {cn: c for cn, c in cells.items() if c["type"] == "AL_MAP_ADDER"}
    def is_tap(c):          # adder_cout of arith_map.v: a = b = 0, reads the carry c into o[0]
        return c["parameters"].get("ALUTYPE", "ADD").strip() == "ADD" and \
            c["connections"]["a"][0] == "0" and c["connections"]["b"][0] == "0"
    taps = collections.defaultdict(list)          # carry bit -> [tap adder]
    nxt = {}
    for cn, c in adders.items():
        if is_tap(c):
            taps[c["connections"]["c"][0]].append(cn)
            continue
        co = c["connections"]["o"][1]
        for u, p, i in users.get(co, []) if isinstance(co, int) else []:
            if u in adders and p == "c" and not is_tap(adders[u]):
                nxt[cn] = u
    has_prev = set(nxt.values())
    new_cells = {}
    n_chains = n_bits = n_taps = n_ls = 0
    # EG4_RIPPLE_SLICE=l -> chains as LSLICE ripples (4 adder bits per slice; TD: 477 of 1369
    # stock ripple slices); default m = MSLICE only. A chain touching a keep net (e.g. a TDC) stays MSLICE.
    # EG4_RIPPLE_SLICE=mix[:N] -> chains of >= N adder bits (default 16) as LSLICE ripples, shorter
    # ones MSLICE (TD pack.v of a TD build of our design: 147 LSLICE chains 4-13 slices = 16-52 bits, 298 MSLICE chains 2-7 slices = 4-14 bits)
    rmode = os.environ.get("EG4_RIPPLE_SLICE", "m")
    ripple_ls = rmode == "l"
    ripple_mix = int(rmode.split(":")[1]) if rmode.startswith("mix:") else 16 if rmode == "mix" else None
    keep_bits = {b for n in top["netnames"].values() if n.get("attributes", {}).get("keep")
                 for b in n["bits"] if isinstance(b, int)}
    inverters = []                                # (input bit, output bit)
    # yosys subtract = b through a LUT4 inverter (eg4_cells_map.v WIDTH 1: INIT 5555 on I0): output bit -> input bit
    inv_src = {c["connections"]["F"][0]: c["connections"]["I0"][0] for c in cells.values()
               if c["type"] == "LUT4" and int(c["parameters"]["INIT"], 2) == 0x5555 and set(c["connections"]) == {"I0", "F"}
               and isinstance(c["connections"]["I0"][0], int) and isinstance(c["connections"]["F"][0], int)}
    used_taps = set()
    for start in sorted(adders):
        if start in has_prev or is_tap(adders[start]):
            continue
        chain = [start]
        while chain[-1] in nxt:
            chain.append(nxt[chain[-1]])
        halves = []                               # (a, b, alutype, sum bit or None)
        first = adders[chain[0]]
        cin = first["connections"]["c"][0]
        if first["parameters"].get("ALUTYPE", "ADD").strip() != "ADD_CARRY" and cin not in ("0", "x", "z"):
            halves.append((cin if isinstance(cin, int) else "1", "0", "ADD_CARRY", None))
        for i, cn in enumerate(chain):
            c = adders[cn]
            t = c["parameters"].get("ALUTYPE", "ADD").strip()
            a, b = c["connections"]["a"][0], c["connections"]["b"][0]
            s = c["connections"]["o"][0]
            halves.append((a, b, t, s if t != "ADD_CARRY" else None))
            co = c["connections"]["o"][1]
            last = i == len(chain) - 1
            tl = taps.get(co, [])
            ext = [u for u in users.get(co, []) if u[0] not in adders] if isinstance(co, int) else []
            if last:
                if tl or ext:
                    out = adders[tl[0]]["connections"]["o"][0] if tl else co
                    halves.append(("0", "0", "ADD", out))       # pass-through: p = 0, f = cin
                    for tn in tl[1:]:
                        inverters.append((out, adders[tn]["connections"]["o"][0], False))
            else:
                if tl or ext:
                    nb = newbit()
                    halves.append(("0", "0", "PROP", nb))       # p = 1: f = ~cin, carry passes on
                    for tn in tl:
                        inverters.append((nb, adders[tn]["connections"]["o"][0], True))
                    if ext:
                        inverters.append((nb, co, True))
            for tn in tl:
                used_taps.add(tn)
                n_taps += 1
        for tn in used_taps:
            cells.pop(tn, None)
        for cn in chain:
            del cells[cn]
        rls = None
        if (ripple_ls or ripple_mix is not None and len(halves) >= ripple_mix) and not any(isinstance(b, int) and b in keep_bits for (a, b2, t, s) in halves for b in (a, b2, s)):
            rls = ripple_lslice(chain[0], halves if halves[0][2] == "ADD_CARRY" else [("0", "0", "ADD_CARRY", None)] + halves,
                                newbit, inv_src)
        if rls is not None:
            new_cells.update(rls)
            n_chains += 1
            n_ls += 1
            n_bits += len(halves)
            continue
        prev_fco = None
        for k in range(0, len(halves), 2):
            pair = halves[k:k + 2]
            name = "%s_rip%d" % (chain[0], k // 2)
            conn = {"a": ["z", "z"], "b": ["z", "z"], "f": ["z", "z"]}
            par = {"MODE": "RIPPLE"}
            for h, (a, b, t, s) in enumerate(pair):
                init = 0
                for idx in range(16):
                    av = idx & 1 if isinstance(a, int) else int(a == "1")
                    bv = idx >> 1 & 1 if isinstance(b, int) else int(b == "1")
                    hi = idx >> 2 & 3
                    if t == "ADD_CARRY":
                        p, g = 0, av
                    elif t == "PROP":
                        p, g = 1, 0
                    else:
                        p, g = av ^ bv, av & bv
                    v = p if hi == 3 else (g if hi == 0 else 0)
                    init |= v << idx
                par["INIT_LUT%d" % h] = format(init, "016b")
                if isinstance(a, int):
                    conn["a"][h] = a
                if isinstance(b, int):
                    conn["b"][h] = b
                if s is not None and isinstance(s, int):
                    conn["f"][h] = s
            if prev_fco is not None:
                conn["fci"] = [prev_fco]
            if k + 2 < len(halves):
                prev_fco = newbit()
                conn["fco"] = [prev_fco]
            dirs = {"a": "input", "b": "input", "f": "output", "fci": "input", "fco": "output"}
            new_cells[name] = {"hide_name": 0, "type": "EG_PHY_MSLICE", "parameters": par, "attributes": {},
                               "port_directions": {p: dirs[p] for p in conn}, "connections": conn}
        n_chains += 1
        n_bits += len(halves)
    for k, (i, o, inv) in enumerate(inverters):
        new_cells["$eg4_carrytap%d" % k] = {"hide_name": 0, "type": "LUT4", "attributes": {},
                                            "parameters": {"INIT": format(0x5555 if inv else 0xAAAA, "016b")},
                                            "port_directions": {"I0": "input", "F": "output"},
                                            "connections": {"I0": [i], "F": [o]}}
    left_taps = [k for k, c in adders.items() if k in cells and is_tap(c)]
    for k in left_taps:                       # tap on a carry that is not from a chain: buffer
        c = cells.pop(k)
        new_cells[k + "_buf"] = {"hide_name": 0, "type": "LUT4", "attributes": {},
                                 "parameters": {"INIT": format(0xAAAA, "016b")},
                                 "port_directions": {"I0": "input", "F": "output"},
                                 "connections": {"I0": [c["connections"]["c"][0]], "F": [c["connections"]["o"][0]]}}
    # ---- 5-input LUTs
    n5 = 0
    for cn in [k for k, c in cells.items() if c["type"] == "$lut" and int(c["parameters"]["WIDTH"], 2) == 5]:
        c = cells.pop(cn)
        lut = int(c["parameters"]["LUT"], 2)
        A = c["connections"]["A"]
        conn = {p: [A[i], "z"] for i, p in enumerate("abcde")}
        conn["f"] = [c["connections"]["Y"][0], "z"]
        new_cells[cn + "_l5"] = {"hide_name": 0, "type": "EG_PHY_LSLICE", "attributes": {},
                                 "parameters": {"LSFMUX0": "FUNC5", "INIT_LUTF0": format(lut & 0xFFFF, "016b"),
                                                "INIT_LUTG0": format(lut >> 16, "016b")},
                                 "port_directions": {p: ("output" if p == "f" else "input") for p in conn},
                                 "connections": conn}
        n5 += 1
    # ---- 6-input LUTs (abc -lut 4:6, EG4_LUT6=1 of old-tree nextpnr_eg4/eg4_flow.sh (removed 12-15, git history)) -> one LSLICE in FUNC6 mode: both halves
    #      FUNC5 on a..e (half 0 = A5 0, half 1 = A5 1), fx0 = mi0 ? half 1 : half 0 (TD oracle ../tools/sim/tests/t_lut6.v)
    n6 = 0
    for cn in [k for k, c in cells.items() if c["type"] == "$lut" and int(c["parameters"]["WIDTH"], 2) == 6]:
        c = cells.pop(cn)
        lut = int(c["parameters"]["LUT"], 2)
        A = c["connections"]["A"]
        conn = {p: [A[i], A[i]] for i, p in enumerate("abcde")}
        conn["mi"] = [A[5], "z"]
        conn["fx"] = [c["connections"]["Y"][0], "z"]
        new_cells[cn + "_l6"] = {"hide_name": 0, "type": "EG_PHY_LSLICE", "attributes": {},
                                 "parameters": {"LSFMUX0": "FUNC5", "LSFMUX1": "FUNC5", "LSFXMUX0": "FUNC6",
                                                "INIT_LUTF0": format(lut & 0xFFFF, "016b"),
                                                "INIT_LUTG0": format(lut >> 16 & 0xFFFF, "016b"),
                                                "INIT_LUTF1": format(lut >> 32 & 0xFFFF, "016b"),
                                                "INIT_LUTG1": format(lut >> 48 & 0xFFFF, "016b")},
                                 "port_directions": {p: ("output" if p == "fx" else "input") for p in conn},
                                 "connections": conn}
        n6 += 1
    if n6:
        print("legalize: %d LUT6 -> LSLICE FUNC6" % n6)
    # ---- LUT4 pairs with the same inputs -> one LSLICE half (f = LUTF, fx = LUTG): the LUTG halves of the
    #      fabric, which fine-grained LUT4 bels do not use (optional: EG4_LUTG=1)
    npair = 0
    if os.environ.get("EG4_LUTG") == "1":
        by_in = collections.defaultdict(list)
        for cn, c in cells.items():
            if c["type"] == "LUT4":
                key = tuple(tuple(c["connections"].get("I%d" % i, ["z"])) for i in range(4))
                if all(len(k) == 1 for k in key) and any(isinstance(k[0], int) for k in key):
                    by_in[key].append(cn)
        for key, lst in by_in.items():
            while len(lst) >= 2:
                a, b = cells.pop(lst.pop()), cells.pop(lst.pop())
                conn = {p: [key[i][0], "z"] for i, p in enumerate("abcd")}
                conn["f"] = [a["connections"]["F"][0], "z"]
                conn["fx"] = [b["connections"]["F"][0], "z"]
                ia = int(a["parameters"]["INIT"], 2) if isinstance(a["parameters"]["INIT"], str) else a["parameters"]["INIT"]
                ib = int(b["parameters"]["INIT"], 2) if isinstance(b["parameters"]["INIT"], str) else b["parameters"]["INIT"]
                new_cells["$eg4_lutg%d" % npair] = {
                    "hide_name": 0, "type": "EG_PHY_LSLICE", "attributes": {},
                    "parameters": {"INIT_LUTF0": format(ia, "016b"), "INIT_LUTG0": format(ib, "016b")},
                    "port_directions": {p: ("output" if p in ("f", "fx") else "input") for p in conn},
                    "connections": conn}
                npair += 1
    left = collections.Counter(c["type"] for c in cells.values() if c["type"] not in ("LUT4", "DFF", "$_TBUF_")
                               and not c["type"].startswith(("EG_PHY_", "EG_LOGIC_")))
    if left:
        raise SystemExit("unmapped cell types: %s" % dict(left))
    cells.update(new_cells)
    # inverters whose every user was a subtract chain now in LSLICE (b on the pin un-inverted) are dead
    live = top_bits | keep_bits | {b for c in cells.values() for p, bs in c["connections"].items()
                                   if c.get("port_directions", {}).get(p, "output" if p in ("F", "Q") else "input") != "output"
                                   for b in bs if isinstance(b, int)}
    n_inv = 0
    for cn in [cn for cn, c in cells.items() if c["type"] == "LUT4" and c["connections"].get("F", [None])[0] in inv_src
               and c["connections"]["F"][0] not in live]:
        del cells[cn]
        n_inv += 1
    n_ripff = 0 if os.environ.get("EG4_NO_RIPPLE_FF") else ripple_ffs(top, cells, top_bits, [
        cn for cn, c in new_cells.items() if c["type"] in ("EG_PHY_MSLICE", "EG_PHY_LSLICE")
        and c["parameters"].get("MODE") == "RIPPLE"])   # env: damaged check
    json.dump(d, open(dst, "w"))
    print("legalize: %d sum flip-flops -> RIPPLE slice FFs (MSLICE REG_SD F, LSLICE REG_SD MI)" % n_ripff)
    print("legalize: %d carry chains (%d adder halves, %d carry taps) -> MSLICE ripple (%d as LSLICE ripple), %d LUT5 -> "
          "LSLICE FUNC5, %d LUT4 pairs -> LSLICE LUTF/LUTG" % (n_chains, n_bits, n_taps, n_ls, n5, npair))
    print("legalize: %d subtract inverters dropped (LSLICE ripple, b un-inverted on the pin)" % n_inv)


if __name__ == "__main__":
    sys.exit(main())
