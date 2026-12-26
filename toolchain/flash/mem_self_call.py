#!/usr/bin/env python3
"""Memory-function recursion check of an ELF: no memory function reaches itself.

The compiler turns a plain copy / fill loop into a call of memcpy, memmove, memset or memclr. Inside
the function that implements it, such a call is an endless recursion: the image builds, fits and
hangs at the first use. This check walks the direct call graph (`bl`, `b`, `b.w` and conditional
forms to the start of a function; a branch to a place inside a function, or a conditional branch
to the start of its own function, is a loop and no edge) and
FAILs when a memory function reaches its own start again, directly or through other functions
(tail jumps count). Aliases at one address (memmove = __aeabi_memmove) are one function. A name
that is absent is no failure; an ELF with none of the names is one, the check would prove nothing.
Indirect calls (blx rN, loads into pc) are not followed.

Reads: the ELF argument (arm-none-eabi-nm, arm-none-eabi-objdump -d). Writes: stdout, one line
per memory function that reaches itself plus one PASS / FAIL summary line.
Usage: mem_self_call.py <ELF>        Exit: 0 = pass, 1 = a memory function reaches itself or none
found, 2 = usage error or a tool failed.
"""
import os
import re
import subprocess
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))   # -I drops the script dir from sys.path
from hot_calls import call_target  # noqa: E402  (the call / tail-call pattern of the hot-path walk)

# A plain name, or the last path component of a mangled one (`..compiler_builtins3mem7memmove`).
MEMORY_NAME_RE = re.compile(r"(?:^|[0-9]_?)(?:(?:__aeabi_)?(?:memmove|memcpy|memset|memclr|memcmp)[48]?|bcmp)$")
HEADER_RE = re.compile(r"^([0-9a-f]{8}) <(.+)>:$")
# a conditional branch without link (bne, ble.w): to its own function's start it is a loop head
LOOP_BRANCH_RE = re.compile(
    r"\tb(?:eq|ne|cs|hs|cc|lo|mi|pl|vs|vc|hi|ls|ge|lt|gt|le)(?:\.[wn])?\s")


def tool(cmd):
    r = subprocess.run(cmd, capture_output=True, text=True)
    if r.returncode != 0:
        print("FAIL %s: %s" % (cmd[0], r.stderr.strip()[:200]))
        sys.exit(2)
    return r.stdout


def symbol_names(nm_text):
    """address -> sorted names of the code symbols there (thumb bit cleared)"""
    names = {}
    for line in nm_text.splitlines():
        p = line.split()
        if len(p) == 3 and p[1] in "tTwW" and not p[2].startswith((".L", "$")):
            names.setdefault(int(p[0], 16) & ~1, set()).add(p[2])
    return {a: sorted(n) for a, n in names.items()}


def call_graph(dis_text):
    """function start address -> set of function start addresses it calls or jumps to"""
    starts, edges, cur = set(), {}, None
    lines = dis_text.splitlines()
    for line in lines:
        m = HEADER_RE.match(line)
        if m:
            starts.add(int(m.group(1), 16))
    for line in lines:
        m = HEADER_RE.match(line)
        if m:
            cur = int(m.group(1), 16)
            edges.setdefault(cur, set())
            continue
        t = call_target(line)
        if t is not None and cur is not None and t in starts and not (t == cur and LOOP_BRANCH_RE.search(line)):
            edges[cur].add(t)
    return edges


def cycle_through(edges, start):
    """the shortest call path from `start` back to `start`, or None"""
    seen = {}
    todo = [start]
    while todo:
        nxt = []
        for a in todo:
            for t in sorted(edges.get(a, ())):
                if t == start:
                    path = [a]
                    while path[-1] != start:
                        path.append(seen[path[-1]])
                    return path[::-1] + [start]
                if t not in seen:
                    seen[t] = a
                    nxt.append(t)
        todo = nxt
    return None


def judge(nm_text, dis_text):
    """(lines to print, exit code)"""
    names = symbol_names(nm_text)
    memory = {a: [n for n in ns if MEMORY_NAME_RE.search(n)] for a, ns in names.items()}
    memory = {a: ns for a, ns in memory.items() if ns}
    if not memory:
        return ["FAIL no memory function in the ELF (the check would prove nothing)"], 1
    edges = call_graph(dis_text)
    out, hits = [], 0
    for addr in sorted(memory):
        path = cycle_through(edges, addr)
        if path:
            hits += 1
            out.append("FAIL %s reaches itself: %s" % (
                "/".join(memory[addr]), " -> ".join("0x%08x %s" % (a, (names.get(a) or ["?"])[0]) for a in path)))
    found = ", ".join("/".join(ns) for _, ns in sorted(memory.items()))
    out.append("%s %d memory functions, %d reach themselves (%s)" % (
        "FAIL" if hits else "PASS", len(memory), hits, found))
    return out, 1 if hits else 0


def main(argv):
    if len(argv) != 2 or argv[1].startswith("-") or not os.path.isfile(argv[1]):
        print("usage: mem_self_call.py <ELF>")
        return 2
    lines, rc = judge(tool(["arm-none-eabi-nm", argv[1]]),
                      tool(["arm-none-eabi-objdump", "-d", "--no-show-raw-insn", argv[1]]))
    print("\n".join(lines))
    return rc


if __name__ == "__main__":
    sys.exit(main(sys.argv))
