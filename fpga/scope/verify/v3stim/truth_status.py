"""The rows of truth.py for the row_* lists that read status, counters and events (none_rows)."""
from signs import s16
from truth_rows import ST_DONE_ANY, ST_TRIG_SEEN, fe_code, reads_of, reload_of, ring_elements, take_rows
from truth_text import list_regs

# EVENTS 0x0F, docs/developer/46-register-map.md, "status (0x0E), events (0x0F)"
EV_RECORD_DONE, EV_UNDERRUN, EV_OVERRUN = 0x01, 0x08, 0x10
STATS_WINDOW = 1 << 23        # docs/developer/37-stats.md counter: window = 2 ticks = 2^23 core clocks
# trig_mean integer part (8.8 high byte) of whole sawtooth periods (none_rows TRIGMEAN)
MEAN_RAMP = -1
# docs/developer/47-record-contract.md, "Record", state FILL; the number = LATENCY of the class
# Trigger of the trigger block
TRIG_LATENCY = 6


def cut_wait_us(text):
    """row_take_short: the list's 'D us' between the last restart (W 10) before the first stop
    request (W 14 0001) and it"""
    us = 0.0
    for p in (ln.split() for ln in text.splitlines()):
        if p[:2] == ["W", "10"]:
            us = 0.0
        elif p == ["W", "14", "0001"]:
            break
        elif p[:1] == ["D"]:
            us += float(p[1])
    return us


# The rows of none_rows, by list:
# row_status_events (base start, Auto, DUAL, ramp sh 11, one display take; window::ready = one
# STATUS read; three events::EventCounts::poll reads, each followed by a clear write of every
# defined bit):
#   DONEANY   STATUS [1] done_any = 1 after the take (a finished record exists).
#   TRIGWAIT  STATUS [2] = 1 (docs/developer/46-register-map.md, "status (0x0E), events (0x0F)": the ramp
#             crosses the level once per 4.2 ms period, inside the 0.537 s auto timeout).
#   EVRECDONE poll 1 [0] record done = 1.
#   EVUNDER   poll 2 [3] = 0 (no FIFO read since the clear), poll 3 [3] = 1 (one pop after the
#             release = an empty FIFO).
# row_trig_mean (base start, ramp sh 11, 80 ms > two blocks of 2^22 clocks, the mean
# bits of the trigger block; in the 0.4 s after the front-end write each block has its own mean):
#   TRIGMEAN  0x3D and 0x3E = 8.8 fixed point (docs/developer/46-register-map.md row 0x3D: codes x 256, mean
#             over 2^22 clocks; the low byte is the fraction, Acquire::read_trig_means takes the
#             integer part = the high byte, i16 >> 8). The mean window (2^22 clocks) holds 2^22 /
#             (256 << sh) whole ramp periods, each code 2^sh clocks, so total = 2^14 x S whatever
#             the phase, S = the sum of the front-end output over the 256 pad codes (fe_code:
#             offset, clamp, gain of the list's 0x24..0x2D rows; bofs / binv permute the codes),
#             and the 16-bit read = S exactly (list gains 0x3C3 / 0x3BB: S = -119 / -118 = 0xFF89
#             / 0xFF8A). Integer part (high byte) = -1 each.
#   TRIGWAIT  STATUS [2] = 1 (the read of Acquire::read_trig_state).
# row_cmd_force (Normal tb 3, '# ramp on 0' = flat input; the take is written before the force,
# 'P' pops it):
#   CMDFORCE  STATUS before acquire::force_trigger: done_any 0 and trig_seen [2] = 1
#             (docs/developer/33-trigger.md, "Contract", row trig_seen: the source CH1's enable until the 64th
#             auto tick after the last real event, and power-up counts as one: 2^26 clocks = 537
#             ms; the read is ~2 ms after power-up); after it: done_any 1 and trig_seen still 1
#             (forced events do not restart it, same row); the one pending take completes with
#             samples (no BAD take; judge()).
# row_ref_ptr (refwave::upload slot 3: span_ptr lane 6 + 300 words, the port wraps to lane 3):
#   REFPTR    poll 1 [4] stream overrun = 0 (a wrap by data words never sets it), poll 2 after
#             span_ptr lane 6 column 300 [4] = 1 (docs/developer/46-register-map.md, "status (0x0E), events
#             (0x0F)": a pointer row written beyond its stream).
# row_stats (base start DUAL, 400 ms: the second counter window after the first edge levels,
# 302-369 ms, docs/developer/37-stats.md; stats_regs snap + read_stats ch 0, 1 = 8 reads: events hi, lo,
# ticks hi, lo
# per channel):
#   STATS     per channel: events in {floor(2^23 / P) - 1, floor(2^23 / P)}, ticks = events x P
#             within 2 x (reload + 1) + 4 clocks (docs/developer/37-stats.md counter), P = the ramp period
#             256 << sh clocks.
# row_take_short (K32 DUAL deep, tb 18 = reload 249; start::stop 53 ms after the arm, then
# window::take, start::screen_part = R 0x5D, R 0x5A, R 0x5C while the record is taken, 'P' pops;
# then start::resume and the same for the next record):
#   TAKESHORT cut record (docs/developer/47-record-contract.md, stop request in the deep ring: the record
#             ends at once with what was written): stopped after its trigger element, so
#             take_triggered is 1 and take_ref does not move; elements after the trigger 0 < after
#             < post; elements before it in [pre, pre + TRIG_LATENCY + one ramp period in elements
#             + 1] (armed when the ring holds pre + TRIG_LATENCY elements, then the ramp crosses
#             the level once per 256 << sh clocks; + 1 = the element still being formed); take_len
#             = the list's own wait between the arm and the stop request in elements, - 3 (DROP:
#             SETTLE_CLOCKS, the one element after them, the one in flight at the stop) .. + 2
#             (the bus writes). EXTENT cannot judge the cut record's lengths.
#             Complete record after resume: triggered 1, the full ring, post elements after the
#             trigger (EXTENT too).
#             Both: the three reads = the 'P' take's own (they hold from the grant to the next
#             one).
def none_rows(report, name, d):
    """the rows of one row_* list; the rule of each row is in the comment above"""
    st, ev = reads_of(d, 0x0E), reads_of(d, 0x0F)
    if name == "row_status_events":
        if len(st) != 1 or len(ev) != 3:
            report.row("STATEV", name, False, "%d STATUS / %d events reads (want 1 / 3)" % (len(st), len(ev)))
            return
        s = st[0]
        evs = "events polls " + " ".join("0x%02x" % e for e in ev)
        report.row("DONEANY", name, s & ST_DONE_ANY != 0, "STATUS 0x%04x after the take" % s)
        report.row("TRIGWAIT", name, s & ST_TRIG_SEEN != 0, "STATUS 0x%04x after the take" % s)
        report.row("EVRECDONE", name, ev[0] & EV_RECORD_DONE != 0, evs)
        report.row("EVUNDER", name, ev[1] & EV_UNDERRUN == 0 and ev[2] & EV_UNDERRUN != 0, evs)
    elif name == "row_trig_mean":
        rd = reads_of(d, 0x3D) + reads_of(d, 0x3E)
        w = list_regs(d["list"])
        fe = [[fe_code(w, g, x) for x in range(-128, 128)] for g in ("a", "b")]
        # the 8.8 mean = S (docstring)
        want = [sum(c) if None not in c else None for c in fe]
        ok = len(rd) == 2 and None not in want and [s16(v) for v in rd] == want \
            and [s16(v) >> 8 for v in rd] == [MEAN_RAMP, MEAN_RAMP]
        report.row("TRIGMEAN", name, ok, "trig_mean ch1, ch2 %s = integer %s (want %s, integer %d each)"
            % (["0x%04x" % v for v in rd], [s16(v) >> 8 for v in rd],
               ["0x%04x" % (x & 0xFFFF) if x is not None else None for x in want], MEAN_RAMP))
        report.row("TRIGWAIT", name, len(st) == 1 and st[0] & ST_TRIG_SEEN != 0, "STATUS %s" % ["0x%04x" % s for s in st])
    elif name == "row_cmd_force":
        ok = len(st) == 2 and st[0] & (ST_DONE_ANY | ST_TRIG_SEEN) == ST_TRIG_SEEN \
            and st[1] & (ST_DONE_ANY | ST_TRIG_SEEN) == ST_DONE_ANY | ST_TRIG_SEEN \
            and len(d["takes"]) == 1 and d["takes"][0] is not None and all(d["takes"][0]["lanes"])
        report.row("CMDFORCE", name, ok, "STATUS before / after the force %s, takes %d" %
            (["0x%04x" % s for s in st], len(d["takes"])))
    elif name == "row_ref_ptr":
        ok = len(ev) == 2 and ev[0] & EV_OVERRUN == 0 and ev[1] & EV_OVERRUN != 0
        report.row("REFPTR", name, ok, "events after the upload / after span_ptr lane 6 column 300: %s" % ["0x%02x" % e for e in ev])
    elif name == "row_take_short":
        got = list(zip(reads_of(d, 0x5D), reads_of(d, 0x5A), reads_of(d, 0x5C)))
        rows = take_rows(d["list"])
        if len(got) != 2 or len(d["takes"]) != 2:
            report.row("TAKESHORT", name, False, "%d TAKE_REF / TAKE_LEN / TAKE_START groups, %d takes (want 2 / 2)" %
                (len(got), len(d["takes"])))
            return
        clocks = reload_of(d["list"]) + 1                        # core clocks per element (DUAL)
        per_el = -(-(256 << d["stim"].get("sh", 11)) // clocks)
        written = cut_wait_us(d["list"]) * 125 / clocks
        why, det = [], []
        for k, ((ref, n, start), t, r) in enumerate(zip(got, d["takes"], rows)):
            ring, pre, post = ring_elements(r[0x1B], t["fmt"]), r[0x16], r[0x18]
            before = ((ref & 0x7FFF) - start) % ring
            after = n - 1 - before
            det.append("%s: take_len %d = %d + trigger + %d" % (("cut", "complete")[k], n, before, after))
            if (ref & 0x7FFF, ref >> 15, n, start) != (t["take_ref"], t["triggered"], t["take_len"], t["take_start"]):
                why.append("record %d: the reads differ from the take's own" % k)
            if not ref >> 15:
                why.append("record %d not triggered" % k)
            if k == 0 and not (r["stop"] and 0 < after < post and pre <= before <= pre + TRIG_LATENCY + per_el + 1
                               and written - 3 <= n <= written + 2):
                why.append("cut: want %d..%d before, 1..%d after, take_len %.0f - 3 .. + 2, stop request %d" % (
                    pre, pre + TRIG_LATENCY + per_el + 1, post - 1, written, r["stop"]))
            if k == 1 and not (n == ring and after == post):
                why.append("complete: want take_len %d with %d after the trigger" % (ring, post))
        report.row("TAKESHORT", name, not why, "; ".join(det + why))
    elif name == "row_stats":
        rd = [r["value"] for r in d.get("reads", [])]
        w = list_regs(d["list"])
        rel = w.get(0x20, 0) | w.get(0x21, 0) << 16
        per = 256 << d["stim"].get("sh", 11)
        want = STATS_WINDOW // per
        tol = 2 * (rel + 1) + 4
        if len(rd) != 8:
            report.row("STATS", name, False, "%d stats reads (want 8)" % len(rd))
            return
        got, ok = [], True
        for ch in (0, 1):
            h = rd[4 * ch:4 * ch + 4]
            # low word first (docs/developer/46-register-map.md)
            events = (h[1] << 16 | h[0]) & ((1 << 26) - 1)
            ticks = (h[3] << 16 | h[2]) & ((1 << 27) - 1)
            ok = ok and events in (want - 1, want) and abs(ticks - events * per) <= tol
            got.append("ch%d events %d ticks %d" % (ch + 1, events, ticks))
        report.row("STATS", name, ok, "%s (want events %d or %d, ticks = events x %d +- %d)" %
            (", ".join(got), want - 1, want, per, tol))
    else:
        # a row_* list without a rule: no silent PASS
        report.row("ROWLIST", name, False, "no rule")
