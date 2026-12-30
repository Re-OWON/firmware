"""Self-test cases of truth_status.py: the row_* lists that read status and counter registers
(DONEANY ... TAKESHORT)."""
from truth_bench import fmt_of, lst, make_takes, run_dir, write_pkl
from truth_rows import reload_of, take_rows
from truth_status import cut_wait_us


def none_rows_cases(bench):
    """row_* lists (none_rows): the list's R reads with made-up values (values in list order), the
    list's own takes (P / T ops: 4 samples per lane, only the take count matters here)"""
    def case(name, values, takes=None, over=None):
        text = lst(name)
        regs = [int(ln.split()[1], 16) for ln in text.splitlines() if ln.startswith("R ")]
        assert len(regs) == len(values), (name, regs)
        nt = len([1 for ln in text.splitlines() if ln[:2] in ("T ", "P ")])
        k = nt if takes is None else takes
        rd = [dict(reg=r, value=v, after_write_ns=100, after_takes=k) for r, v in zip(regs, values)]
        # one lane in SINGLE
        lanes = [[0] * 4] if nt and fmt_of(take_rows(text)[0]) == "SINGLE" else [[0] * 4, [0] * 4]
        specs = {name: (text, [lanes], dict(reads=rd, over=over))}
        dd = bench.new_dir("none")
        for nm, (tx, lbt, kw) in specs.items():
            kw = dict(kw)
            tks = make_takes(tx, lbt, kw.pop("over"))[:k]
            write_pkl(dd, nm, tx, tks, **kw)
        return run_dir(dd)[0]
    out = []
    se = [0x06, 0x01, 0x01, 0x0000, 0x09]        # STATUS, events polls 0x0F x 2, pop 0x5E, poll
    r = case("row_status_events", se)
    out.append(all(bench.good(x, "status / events", r) for x in ("DONEANY", "TRIGWAIT", "EVRECDONE", "EVUNDER")))
    out.append(bench.damaged("DONEANY", "done_any 0", case("row_status_events", [0x04] + se[1:])))
    out.append(bench.damaged("EVUNDER", "the pop sets no underrun", case("row_status_events", se[:4] + [0x01])))
    out.append(bench.damaged("EVRECDONE", "no record done", case("row_status_events", [0x06, 0x00] + se[2:])))
    out.append(bench.damaged("TRIGWAIT", "trig_seen 0", case("row_status_events", [0x02] + se[1:])))
    # 0xFF89 / 0xFF8A: the sums of the front-end codes over the 256 pad codes of the list's gains
    # 0x3C3 / 0x3BB (fe_code) at 2^14 x S, the integer part (high byte) -1
    out.append(bench.good("TRIGMEAN", "S = 0xFF89 / 0xFF8A", case("row_trig_mean", [0xFF89, 0xFF8A, 0x04])))
    out.append(bench.damaged("TRIGMEAN", "low byte -1 (integer 0)", case("row_trig_mean", [0x00FF, 0x00FF, 0x04])))
    out.append(bench.damaged("TRIGMEAN", "clean ramp, front end ignored", case("row_trig_mean", [0xFF80, 0xFF80, 0x04])))
    out.append(bench.damaged("TRIGMEAN", "ch1 / ch2 swapped", case("row_trig_mean", [0xFF8A, 0xFF89, 0x04])))
    # STATUS before / after the force: 0x04 = trig_seen inside the power-up timeout, 0x06 = +
    # done_any (docs/developer/46-register-map.md, "status (0x0E), events (0x0F)")
    out.append(bench.good("CMDFORCE", "0x04 -> 0x06, one take", case("row_cmd_force", [0x04, 0x06])))
    out.append(bench.damaged("CMDFORCE", "force without effect", case("row_cmd_force", [0x04, 0x04])))
    out.append(bench.damaged("CMDFORCE", "trig_seen 0 at power-up", case("row_cmd_force", [0x00, 0x02])))
    out.append(bench.damaged("CMDFORCE", "the pending take never READY", case("row_cmd_force", [0x04, 0x06], takes=0)))
    out.append(bench.good("REFPTR", "overrun after span_ptr lane 6 column 300", case("row_ref_ptr", [0x00, 0x10])))
    out.append(bench.damaged("REFPTR", "overrun of a REF lane not wired", case("row_ref_ptr", [0x00, 0x00])))
    # 16 periods of 2^19 clocks per 2^23 window; ticks = 15 x 2^19 + 3 (low word first,
    # docs/developer/46-register-map.md rows 0xF2..0xF9)
    stv = [16, 0, 0, 0x80, 15, 0, 3, 0x78]
    out.append(bench.good("STATS", "events 16 / 15, ticks x period + 3", case("row_stats", stv)))
    out.append(bench.damaged("STATS", "high word first", case("row_stats", [0, 16, 0x80, 0, 0, 15, 0x78, 3])))
    out.append(bench.damaged("STATS", "counter dead", case("row_stats", [0] * 8)))
    out.append(bench.damaged("STATS", "ticks off by 1024", case("row_stats", stv[:6] + [0x403, 0x78])))
    # row_take_short: record 0 = cut deep record (stop request): triggered, before the trigger in
    # pre .. pre + TRIG_LATENCY + one ramp period in elements + 1, 0 < after < post, take_len = the
    # list's wait (cut_wait_us) in elements -3 .. +2; record 1 = complete: the whole ring (32768)
    # with post elements after the trigger, start 100 (ref 16484 = start + pre)
    text = lst("row_take_short")
    written = cut_wait_us(text) * 125 / (reload_of(text) + 1)
    n0 = round(written)
    cut = dict(take_start=0, take_ref=17000, take_len=n0, triggered=1)
    full = dict(take_start=100, take_ref=16484, take_len=32768, triggered=1)

    def ts(a, b, reads=None):
        rd = reads or [a["take_ref"] | a["triggered"] << 15, a["take_len"], a["take_start"],
                       b["take_ref"] | b["triggered"] << 15, b["take_len"], b["take_start"]]
        return case("row_take_short", rd, over=lambda i, r: (a, b)[i])
    out.append(bench.good("TAKESHORT", "cut record + complete record", ts(cut, full)))
    out.append(bench.damaged("TAKESHORT", "cut record not triggered", ts(dict(cut, triggered=0), full)))
    out.append(bench.damaged("TAKESHORT", "cut record 50 elements too long", ts(dict(cut, take_len=n0 + 50), full)))
    out.append(bench.damaged("TAKESHORT", "cut record 4 elements too short", ts(dict(cut, take_len=n0 - 4), full)))
    out.append(bench.damaged("TAKESHORT", "record 0 not cut (nothing after the trigger)", ts(dict(cut, take_len=17001), full)))
    out.append(bench.damaged("TAKESHORT", "complete record 64 short", ts(cut, dict(full, take_len=32768 - 64, take_start=164))))
    rd = [17000 | 0x8000, n0, 0, 16484 | 0x8000, 32768, 100]
    out.append(bench.damaged("TAKESHORT", "TAKE_LEN read differs from the take", ts(cut, full, reads=rd[:1] + [n0 + 5] + rd[2:])))
    return all(out)
