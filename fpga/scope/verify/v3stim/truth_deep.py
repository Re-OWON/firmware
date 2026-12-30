"""The rows of truth.py for the roll list (ROLL) and the deep records deep32 / deep64 (DEEP)."""
from signs import s8
from truth_fit import zip_wraps
from truth_rows import (fe_code, reload_of, ring_elements, take_phases, take_rows, trigger_index, trigger_phases)
from truth_text import list_regs

# 16 core clocks: the STATUS read after stop()'s RUN 0 write must see STOPPED
STOP_READ_NS = 128
ROLL_PAIRS = 5                # whole pairs in every roll take but the just started 0 and 4


def roll_snapshot(d, k, r):
    """faults of take k of the roll pickle d, made with the rows r, against the LIVE snapshot rules
    (ROLL, roll_row)"""
    take = d["takes"][k]
    ring = ring_elements(r[0x1B], take["fmt"])
    why = []
    if not r[0x13] & 1:
        why.append("take %d: roll not applied" % k)
    if take["triggered"] or not 1 <= take["take_len"] <= ring \
            or (take["take_start"] + take["take_len"] - take["take_ref"]) % ring:
        why.append("take %d: start %d + len %d, ref %d of ring %d, triggered %d" % (
            k, take["take_start"], take["take_len"], take["take_ref"], ring, take["triggered"]))
    group = r[0x51] + 1           # samples per pair; the pairs start at window sample 0
    end = trigger_index(r)        # window index of take_ref = one past the newest sample
    begin = max(0, end - take["take_len"] * (2 if take["fmt"] == "SINGLE" else 1))
    first, last = -(-begin // group), end // group            # the pairs wholly inside the record
    if last - first < ROLL_PAIRS and k not in (0, 4):
        why.append("take %d: %d whole pairs in the record (want >= %d)" % (k, last - first, ROLL_PAIRS))
    elif last > first:
        fault = take_phases(d, k, (first, last))[0]
        why += ["take %d: %s" % (k, fault)] if fault else []
    return why


def roll_row(report, d):
    """ROLL: roll (tests.rs; not a MONO / TRIG list: the window part before the record's oldest
    element is stale): every take is a LIVE snapshot of the endless record
    (docs/developer/47-record-contract.md, "Record" and "Host commands"): READY < 1 ms (it waits for no
    finish), take_triggered 0, take_ref = the position after the newest element = take_start +
    take_len modulo the ring; takes 0 -> 1: take_len grows; the STATUS read right after stop()'s
    writes stop_req 1, run 0 (<= 16 clocks = 128 ns after the last) has STOPPED [0]; the two held
    takes 2, 3 (3 ms apart): equal take_len and data, take_len >= take 1; resume() = stop release:
    take 4 < take 2 (a new roll record), take 5 > take 4; roll 0 written without an APPLY event:
    take 6 > take 5 (same record). Data: every (max, min) pair wholly inside the record (take_len
    back from take_ref) equals the ramp model at one phase per take (take_phases), >= 5 such pairs
    in every take but 0 and 4 (a record just started). The phase of one take is not compared with
    the next one's."""
    t, why = d["takes"], []
    if len(t) != 7:
        report.row("ROLL", "roll", False, "takes %d != 7" % len(t))
        return
    for k, r in enumerate(take_rows(d["list"])):
        why += roll_snapshot(d, k, r)
    n = [x["take_len"] for x in t]
    slow = [k for k, x in enumerate(t) if x["t_ready_ns"] >= 1e6]
    if slow:
        why.append("READY >= 1 ms at takes %s" % slow)
    if not n[1] > n[0]:
        why.append("filling: take_len %d -> %d does not grow" % (n[0], n[1]))
    st = [r for r in d.get("reads", []) if r["reg"] == 0x0E and r["after_takes"] == 2]
    if len(st) != 1 or not st[0]["value"] & 1 or st[0]["after_write_ns"] > STOP_READ_NS:
        why.append("STATUS after stop %s" % ["0x%04x %.0f ns" % (r["value"], r["after_write_ns"]) for r in st])
    if n[2] != n[3] or t[2]["lanes"] != t[3]["lanes"] or n[2] < n[1]:
        why.append("held takes %d / %d (data %s, take 1 %d)" % (n[2], n[3], "equal" if t[2]["lanes"] == t[3]["lanes"]
                                                                  else "differ", n[1]))
    if not n[4] < n[2]:
        why.append("stop release: take_len %d not below the held %d" % (n[4], n[2]))
    if not n[5] > n[4]:
        why.append("after resume: take_len %d -> %d does not grow" % (n[4], n[5]))
    if not n[6] > n[5]:
        why.append("roll 0 without an APPLY event: take_len %d -> %d (restarted or stopped)" % (n[5], n[6]))
    report.row("ROLL", "roll", not why, "; ".join(why) if why else "take_len %s, STATUS 0x%04x %.0f ns after RUN 0"
        % (n, st[0]["value"], st[0]["after_write_ns"]))


def deep_rows(report, name, d):
    """DEEP: deep32 / deep64 (tests.rs; not MONO / RATE / TRIG lists): the deep ring (ring_log2 0,
    docs/developer/47-record-contract.md, "Store layout") in DUAL, 32768 samples per channel, and in SINGLE,
    65536 samples of CH1 (reload 24: one sample per interval). Take 0 = display window over the
    record, take 1 = 2048 raw samples in its middle: every pair and every sample equals the ramp
    model at one phase per take, the same in both lanes (take_phases); in take 0 consecutive wraps
    lie one ramp period / zip apart within 1 pair (>= 2 wraps). So a record made of two parts of the
    ring that do not join fails. The ring positions of a window are not the list's choice (an
    element is at idx modulo the ring), so no row names a position."""
    if len(d["takes"]) != 2:
        report.row("DEEP", name, False, "takes %d (want 2)" % len(d["takes"]))
        return
    r, fits = take_rows(d["list"])[0], [take_phases(d, k) for k in (0, 1)]
    # the ramp period in pairs of take 0
    want = (256 << d["stim"]["sh"]) / ((reload_of(d["list"]) + 1) * (r[0x51] + 1))
    wraps = [zip_wraps(v) for v in d["takes"][0]["lanes"]]
    far = [[b - a for a, b in zip(ks, ks[1:])] for ks in wraps]
    ok = not any(f for f, _, _ in fits) and all(g and all(abs(x - want) <= 1 for x in g) for g in far)
    phase = [deep_trigger(d, k, fits[k][2]) for k in (0, 1)]
    report.row("DEEP", name, ok and all(p[0] for p in phase), "%s; t0 wraps at pairs %s, distance want %.1f +-1; %s" % (
        "; ".join("t%d %s" % (k, f or text) for k, (f, text, _) in enumerate(fits)), wraps, want,
        "; ".join("t%d %s" % (k, p[1]) for k, p in enumerate(phase))))


def deep_trigger(d, k, phases):
    """(ok, text) of the trigger phase of take k of the deep pickle d at its fitting phases: the
    trigger sample t (trigger_index) starts at S = phase + t x I clocks (I = reload + 1); the event
    E = ramp code << sh of trigger_phases on the group a table (CH1; packed SINGLE records group a
    only): every fitting phase gives (S - E) mod 256 << sh in 0..I-1 (docs/developer/47-record-contract.md,
    "Window and FIFO"), both takes, DUAL and packed SINGLE, no tolerance beyond that."""
    r, w, sh = take_rows(d["list"])[k], list_regs(d["list"]), d["stim"]["sh"]
    a = [fe_code(w, "a", u - 128) for u in range(256)]
    ev = trigger_phases(a, s8(w.get(0x35, 0)), s8(w.get(0x36, 0)), w.get(0x32, 0) & 1)
    clocks = (r[0x20] | (r[0x21] & 0x3FFF) << 16) + 1
    if not phases or len(ev) != 1 or w.get(0x31, 0) & 1 or w.get(0x34, 0) & 1:
        return False, "trigger phase: no rule (phases %d, events %s)" % (len(phases), ev)
    got = [(p + trigger_index(r) * clocks - (ev[0] << sh)) % (256 << sh) for p in phases]
    return all(g < clocks for g in got), "trigger sample %s clocks after the event (want 0..%d)" % (
        sorted(set(got)), clocks - 1)
